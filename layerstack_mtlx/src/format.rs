// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`layerstack_io::FileFormat`] integration for `.mtlx` documents.
//!
//! Register [`MtlxFileFormat`] in [`layerstack_io::FileFormats`] to open
//! `.mtlx` files directly as [`layerstack_io::StageDocument`]s or compose
//! `.mtlx` assets referenced/sublayered from `.usda`, `.usdc`, or `.usdz`
//! stages.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use hashbrown::{HashMap, HashSet};
use layerstack::{Layer, Path, PathId, PathInterner, asset::FormatArgs};
use layerstack_io::{AssetAnchor, FileFormat, FormatSource, FormatTarget, IoError, IoErrorKind};

use crate::{
    IncludeRequest, Included, MtlxDocument, MtlxError, MtlxErrorKind, MtlxOptions,
    MtlxWriteOptions, parse_mtlx_with_includes, parse_mtlx_with_options, resolve_includes_with,
    sanitize_usd_identifier, translate_document, write_mtlx,
    writer::write_document,
    xml::{each_name, retain_named},
};

/// Host-registered [`FileFormat`] that reads `MaterialX` (`.mtlx`) files as
/// USD `UsdShade` layers, and writes them back.
///
/// A document's `<xi:include href="..." />`s are read into it, as
/// [`parse_mtlx_with_includes`] reads them and as OpenUSD's `usdMtlx` reads
/// a document (`UsdMtlxReadDocument`, `pxr/usd/usdMtlx/utils.cpp`): the
/// included elements are part of the one layer, ahead of the document's
/// own, the first element of a name winning; a 1.38 document's upgrade
/// sees them, and its nodes match the definitions they declare. Each is
/// read through the document's [`layerstack_io::Storage`]
/// ([`FormatSource::read_asset`]) and found as `MaterialX` finds a loose
/// file, which is how `usdMtlx` reads a document on disk
/// (`mx::readFromXmlFile`): an include of the document in the directory of
/// the document, a nested one in that of the include of the document it
/// is nested in, then in that of the document
/// ([`IncludeRequest::top`]). Each read is recorded as a dependency of the
/// layer ([`layerstack_io::StageDocument::external_asset_dependencies`]),
/// so a reload reads the layer again when an included file changes or a
/// path finds another. Includes storage cannot supply yet are asked for
/// together, as the document is
/// ([`layerstack_io::StageDocument::unavailable_assets`]); one that is not
/// found, or a cycle, fails the read, as `usdMtlx` fails it.
///
/// A relative `filename` value is kept as written wherever the element
/// authoring it was read from, as `usdMtlx` keeps it: `flattenFilenames`
/// with no search path only applies the active `fileprefix`, which an
/// included element without one of its own or its document's takes from
/// the including document.
///
/// Writing a layer read from a document with includes writes the
/// `<xi:include>`s the document authors, in order, and leaves out what
/// they brought in, so that the document read again gives the layer
/// again ([`FormatTarget::source`]). A layer whose included content was
/// changed, or removed, is not written: the change belongs to the
/// included file. Nor is one whose document names an element as an
/// include does, which the include shadows, or whose includes bring in
/// collections or variant sets, which are written as part of the
/// document's own.
///
/// The document's [`MtlxDocument::source_uri`](crate::MtlxDocument::source_uri)
/// is the layer's identifier without format arguments, the counterpart of the
/// resolved path OpenUSD's `UsdMtlxFileFormat::Read` reads the document from
/// (`pxr/usd/usdMtlx/fileFormat.cpp`); local custom nodes author it as their
/// source asset.
#[derive(Clone, Debug, Default)]
pub struct MtlxFileFormat {
    options: MtlxOptions,
}

impl MtlxFileFormat {
    /// Creates a `.mtlx` file format using default [`MtlxOptions`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a `.mtlx` file format with custom [`MtlxOptions`].
    #[must_use]
    pub const fn with_options(options: MtlxOptions) -> Self {
        Self { options }
    }

    /// Returns the configured [`MtlxOptions`].
    #[must_use]
    pub const fn options(&self) -> &MtlxOptions {
        &self.options
    }
}

impl FileFormat for MtlxFileFormat {
    fn name(&self) -> &str {
        "mtlx"
    }

    fn extensions(&self) -> &[&str] {
        &["mtlx"]
    }

    fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
        let document = self.parse(source, source_text(source)?)?;
        self.translate(source, &document)
    }

    fn write(&self, target: &FormatTarget<'_>) -> Result<Vec<u8>, IoError> {
        let xml = match target.source {
            Some(source) => self.write_with_includes(target, source)?,
            None => write_mtlx(target.layer, target.tokens, target.paths)
                .map_err(|err| IoError::new(IoErrorKind::Rejected, err.to_string()))?,
        };
        Ok(xml.into_bytes())
    }
}

impl MtlxFileFormat {
    /// The document `xml`, the text of `source`, with its includes.
    fn parse(&self, source: &FormatSource<'_>, xml: &str) -> Result<MtlxDocument, IoError> {
        let mut loader = Loader::new(source);
        let read = parse_mtlx_with_includes(xml, &self.options, |include| loader.load(include));
        let mut document = loader.finish(read)?;
        document.source_uri = Some(FormatArgs::strip(source.identifier).into());
        Ok(document)
    }

    /// The layer `document`, read from `source`, translates to.
    fn translate(
        &self,
        source: &FormatSource<'_>,
        document: &MtlxDocument,
    ) -> Result<Layer, IoError> {
        let result = translate_document(
            document,
            source.layer,
            source.tokens,
            source.paths,
            &self.options,
        )
        .map_err(|err| source.rejected(err.to_string()))?;
        Ok(result.layer)
    }

    /// Writes `target.layer`, read from `source`: the includes the source
    /// authors, and the layer without the prims they bring in, which must
    /// be as the source reads now.
    fn write_with_includes(
        &self,
        target: &FormatTarget<'_>,
        source: &FormatSource<'_>,
    ) -> Result<String, IoError> {
        let xml = source_text(source)?;
        let own = parse_mtlx_with_options(xml, &self.options)
            .map_err(|err| source.rejected(err.to_string()))?;
        let hrefs: Vec<&str> = own.includes.iter().map(|i| i.href.as_str()).collect();
        let write = |omit: &HashSet<PathId>| {
            write_document(
                target.layer,
                target.tokens,
                target.paths,
                &MtlxWriteOptions::default(),
                &hrefs,
                omit,
            )
            .map_err(|err| source.rejected(err.to_string()))
        };
        if hrefs.is_empty() {
            return write(&HashSet::new());
        }
        // What the includes bring in, alone, and the document with them.
        let mut included = own.clone();
        retain_named(&mut included, &|_| false);
        let mut loader = Loader::new(source);
        let read =
            resolve_includes_with(&mut included, &self.options, |include| loader.load(include));
        loader.finish(read)?;
        let document = self.parse(source, xml)?;
        let refuse = |why: String| {
            Err(IoError::new(
                IoErrorKind::Rejected,
                format!("cannot write `{}`: {why}", source.identifier),
            ))
        };
        let mut names = HashSet::new();
        each_name(&included, &mut |name| {
            names.insert(String::from(name));
        });
        let mut shadowed = None;
        each_name(&own, &mut |name| {
            if shadowed.is_none() && names.contains(name) {
                shadowed = Some(String::from(name));
            }
        });
        if let Some(name) = shadowed {
            return refuse(format!(
                "its `{name}` is shadowed by the element of that name an include brings in, \
                 and would be lost"
            ));
        }
        if !included.collections.is_empty() || !included.variant_sets.is_empty() {
            return refuse(String::from(
                "its includes bring in collections or variant sets, which would be written \
                 into the document",
            ));
        }
        let from_includes = self.translate(source, &included)?;
        let read = self.translate(source, &document)?;
        let root = Path::root().join(&[target
            .tokens
            .intern(sanitize_usd_identifier(&self.options.root_prim_name))]);
        let mut omit = HashSet::new();
        for scope in ["NodeGraphs", "Materials", "Shaders", "Looks"] {
            let Some(scope) = target.tokens.lookup(scope).map(|t| root.join(&[t])) else {
                continue;
            };
            let Some(spec) = target
                .paths
                .lookup(&scope)
                .and_then(|id| from_includes.prim(id))
            else {
                continue;
            };
            for &name in &spec.authored_children {
                let Some(path) = target.paths.lookup(&scope.join(&[name])) else {
                    continue;
                };
                if read.prim(path).is_none() {
                    continue;
                }
                if !same_subtree(target.layer, &read, target.paths, path) {
                    return refuse(format!(
                        "`{}` comes from an include, and was {}; change the included file",
                        target.paths.resolve(path).display(target.tokens),
                        if target.layer.prim(path).is_some() {
                            "changed"
                        } else {
                            "removed"
                        }
                    ));
                }
                omit.insert(path);
            }
        }
        write(&omit)
    }
}

/// Whether `layer` holds the prim `path` and its descendants as `read`
/// does.
fn same_subtree(layer: &Layer, read: &Layer, paths: &PathInterner, path: PathId) -> bool {
    let mut pending = Vec::from([path]);
    while let Some(path) = pending.pop() {
        let (Some(ours), Some(theirs)) = (layer.prim(path), read.prim(path)) else {
            return false;
        };
        if ours != theirs {
            return false;
        }
        let parent = paths.resolve(path);
        for &name in &theirs.authored_children {
            match paths.lookup(&parent.join(&[name])) {
                Some(child) => pending.push(child),
                None => return false,
            }
        }
    }
    true
}

/// The text of `source`.
fn source_text<'s>(source: &'s FormatSource<'_>) -> Result<&'s str, IoError> {
    let Some(bytes) = source.bytes else {
        return Err(source.rejected("mtlx format requires source bytes"));
    };
    core::str::from_utf8(bytes)
        .map_err(|err| source.rejected(format!("invalid UTF-8 in .mtlx file: {err}")))
}

/// Reads the includes of a document from `source`'s storage, as
/// `MaterialX` searches for a loose file ([`IncludeRequest::top`]).
struct Loader<'s, 'f> {
    source: &'s FormatSource<'f>,
    /// Where each document read came from, to anchor the includes nested
    /// in it.
    anchors: HashMap<String, AssetAnchor>,
    /// The first include storage cannot supply yet, after which the read
    /// goes on, to ask for every one; or the failure that stopped it.
    failure: Option<IoError>,
}

impl<'s, 'f> Loader<'s, 'f> {
    fn new(source: &'s FormatSource<'f>) -> Self {
        Self {
            source,
            anchors: HashMap::new(),
            failure: None,
        }
    }

    fn load(&mut self, include: IncludeRequest<'_>) -> Result<Option<Included>, MtlxError> {
        let top = include.top.map(|top| self.anchors.get(top).copied());
        let candidates = match top {
            None => [Some(None), None],
            Some(top) => [Some(top), Some(None)],
        };
        let mut missing = None;
        for anchor in candidates.into_iter().flatten() {
            let error = match self.source.read_asset(include.href, anchor) {
                Ok(asset) => match String::from_utf8(asset.bytes.to_vec()) {
                    Ok(text) => {
                        self.anchors
                            .entry(asset.identifier.clone())
                            .or_insert(asset.anchor);
                        return Ok(Some(Included::new(asset.identifier, text)));
                    }
                    Err(err) => IoError::new(
                        IoErrorKind::Rejected,
                        format!("invalid UTF-8 in .mtlx file: {err}"),
                    )
                    .at(&asset.identifier),
                },
                Err(error) => error,
            };
            match error.kind {
                // Not here: look in the next place.
                IoErrorKind::NotFound => {
                    missing.get_or_insert(error);
                }
                // Not yet: ask for it, and go on to ask for the rest.
                IoErrorKind::Unavailable => {
                    if self.failure.is_none() {
                        self.failure = Some(self.named(include.href, error));
                    }
                    return Ok(None);
                }
                _ => return Err(self.fail(include.href, error)),
            }
        }
        let error = missing.unwrap_or_else(|| IoError::new(IoErrorKind::NotFound, "not found"));
        Err(self.fail(include.href, error))
    }

    fn named(&self, href: &str, mut error: IoError) -> IoError {
        error.message = format!("`xi:include` of `{href}`: {}", error.message);
        error
    }

    /// Stops the read with `error`.
    fn fail(&mut self, href: &str, error: IoError) -> MtlxError {
        let error = self.named(href, error);
        if self
            .failure
            .as_ref()
            .is_none_or(|failure| failure.kind == IoErrorKind::Unavailable)
        {
            self.failure = Some(error);
        }
        MtlxError::new(MtlxErrorKind::InvalidIdentifier, "unread include")
    }

    /// What the read gave: the failure that stopped it, or an include not
    /// supplied yet, before its own result.
    fn finish<T>(self, read: Result<T, MtlxError>) -> Result<T, IoError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        read.map_err(|err| self.source.rejected(err.to_string()))
    }
}

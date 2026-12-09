// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Host-registered file formats: layers a document reads through code the
//! host supplies, such as procedural generators, from a source file's bytes
//! and the format arguments of the asset path naming it.
//!
//! A [`FileFormat`] claims file extensions and builds a [`Layer`] from a
//! [`FormatSource`]. Formats are registered explicitly in a [`FileFormats`]
//! set passed through [`LoadOptions::formats`](crate::LoadOptions::formats);
//! there is no global registry or plugin discovery. USDA, USDC and USDZ are
//! built in and cannot be claimed.
//!
//! An asset path may carry format arguments after `:SDF_FORMAT_ARGS:`, as
//! `terrain.grid:SDF_FORMAT_ARGS:rows=4&seed=7`. They are part of the layer's
//! identity: the same file read with different arguments is a different
//! layer, read once per distinct set. The identity drops `target` and every
//! argument equal to the format's default, so `rows=4` and no `rows` name one
//! layer when the default is `4`.
//!
//! ```
//! use layerstack::{Layer, PrimSpec};
//! use layerstack_io::{FileFormat, FileFormats, FormatSource, IoError};
//!
//! /// One prim per row named by the `rows` argument.
//! #[derive(Debug)]
//! struct Grid;
//! impl FileFormat for Grid {
//!     fn name(&self) -> &str {
//!         "grid"
//!     }
//!     fn extensions(&self) -> &[&str] {
//!         &["grid"]
//!     }
//!     fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
//!         let rows: usize = source.args.get("rows").unwrap_or("1").parse().map_err(|_| {
//!             source.rejected("`rows` must be a count")
//!         })?;
//!         let mut layer = Layer::new(source.layer);
//!         for row in 0..rows {
//!             let path = source.path(&format!("/Row{row}"))?;
//!             layer.define_prim(path, PrimSpec::def(), source.paths);
//!         }
//!         Ok(layer)
//!     }
//! }
//! let formats = FileFormats::default().with(std::sync::Arc::new(Grid)).unwrap();
//! assert_eq!(formats.for_identifier("fields/a.grid").map(|f| f.name()), Some("grid"));
//! ```
//!
//! A format whose source names other files it is built from, such as the
//! files a document includes, reads them through the document with
//! [`FormatSource::read_asset`], anchored to the source or to the file
//! naming them; the document records them as the layer's dependencies
//! ([`crate::StageDocument::external_asset_dependencies`]).
//!
//! OpenUSD: `SdfFileFormat` (`pxr/usd/sdf/fileFormat.h`), format arguments
//! and identifiers (`Sdf_SplitIdentifier`, `Sdf_CreateIdentifier` in
//! `pxr/usd/sdf/assetPathResolver.cpp`; `_CanonicalizeFileFormatArguments` in
//! `pxr/usd/sdf/layer.cpp`). AOUSD Core §9 (asset resolution).

use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::{cell::RefCell, fmt};

use layerstack::{
    DynamicArgs, DynamicFileFormat, DynamicFormatContext, Layer, LayerId, Path, PathId,
    PathInterner, TokenId, TokenInterner, Value, encoded_bytes::EncodedBytes,
};

use crate::freshness::{self, Freshness};
use crate::{IoError, IoErrorKind, Storage};

pub use layerstack::asset::{FORMAT_ARGS_DELIMITER, FormatArgs, FormatArgsError};

/// The `target` argument, which selects a format among those claiming an
/// extension. Every format here is the only one for its extensions, so the
/// argument never takes part in a layer's identity.
const TARGET: &str = "target";

/// Splits `asset` into its path and format arguments ([`FormatArgs::split`]).
///
/// # Errors
///
/// [`IoErrorKind::Rejected`] when an argument has no `=`.
pub(crate) fn split_args(asset: &str) -> Result<(&str, FormatArgs), IoError> {
    FormatArgs::split(asset).map_err(|error| IoError::new(IoErrorKind::Rejected, error.to_string()))
}

/// `args` without `target` and without those equal to `format`'s defaults:
/// the arguments that name a distinct layer.
///
/// OpenUSD: `_CanonicalizeFileFormatArguments` (`pxr/usd/sdf/layer.cpp`).
#[must_use]
pub(crate) fn canonical_args(mut args: FormatArgs, format: Option<&dyn FileFormat>) -> FormatArgs {
    args.remove(TARGET);
    if let Some(format) = format {
        let defaults = format.default_args();
        args.retain(|key, value| defaults.get(key) != Some(value));
    }
    args
}

/// The longest chain of assets one read may anchor to one another
/// ([`FormatSource::read_asset`]): an asset the source names is at depth
/// 1, an asset that one names at depth 2, and so on. A read past it fails
/// with [`IoErrorKind::LimitExceeded`].
pub const MAX_ASSET_DEPTH: usize = 32;

/// What a [`FileFormat`] reads a layer from.
///
/// A source is valid for the one [`FileFormat::read`] it is given to, on
/// the thread making it.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct FormatSource<'a> {
    /// The layer's identifier: the source's storage identifier, followed by
    /// its arguments when it has any ([`FormatArgs::identifier`]).
    pub identifier: &'a str,
    /// The id the layer must have ([`Layer::new`]).
    pub layer: LayerId,
    /// The source's bytes; `None` when the format does not read them
    /// ([`FileFormat::reads_source`]).
    pub bytes: Option<&'a [u8]>,
    /// The layer's arguments, without `target` or defaults.
    pub args: &'a FormatArgs,
    /// The document's token interner, for the layer's names.
    pub tokens: &'a TokenInterner,
    /// The document's path interner, for the layer's paths.
    pub paths: &'a PathInterner,
    /// The other assets the read reads ([`Self::read_asset`]).
    pub(crate) assets: &'a FormatAssets<'a>,
}

impl fmt::Debug for FormatSource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormatSource")
            .field("identifier", &self.identifier)
            .field("layer", &self.layer)
            .field("bytes", &self.bytes.map(<[u8]>::len))
            .field("args", &self.args)
            .finish_non_exhaustive()
    }
}

impl FormatSource<'_> {
    /// The id of the absolute prim path `path`, as `/Grid/Row0`.
    ///
    /// # Errors
    ///
    /// [`FormatSource::rejected`] when `path` is not an absolute path.
    pub fn path(&self, path: &str) -> Result<PathId, IoError> {
        let parsed = Path::parse_absolute(path, self.tokens)
            .map_err(|error| self.rejected(alloc::format!("`{path}`: {error}")))?;
        Ok(self.paths.intern(parsed))
    }

    /// The id of the token `name`.
    #[must_use]
    pub fn token(&self, name: &str) -> TokenId {
        self.tokens.intern(name)
    }

    /// An error rejecting this source, naming it: for a read that cannot
    /// build a layer from what it was given.
    #[must_use]
    pub fn rejected(&self, reason: impl fmt::Display) -> IoError {
        IoError::new(IoErrorKind::Rejected, alloc::format!("{reason}")).at(self.identifier)
    }

    /// Reads another asset the source names, such as a file it includes,
    /// through the document's storage: `asset_path` as authored, anchored
    /// to `anchor`, an asset this read returned ([`FormatAsset::anchor`]),
    /// or with `None` to the source itself. Anchor a path an included file
    /// names to that file, or to whichever file the format's own rules
    /// search: `MaterialX` searches the directory of the outermost include
    /// for a nested one.
    ///
    /// The document records each call, whatever its outcome, as a
    /// dependency of the layer: the path and the identifier of its anchor,
    /// where storage resolved them ([`crate::Storage::identify`]), and the
    /// version or digest of what it read
    /// ([`crate::StageDocument::external_asset_dependencies`]). A reload
    /// resolves each path again and reads the layer again when one now
    /// resolves elsewhere, changed, appeared or went away, even when its
    /// source did not. An asset two calls resolve to is read from storage
    /// once in a read; each call returns its own anchor.
    ///
    /// Return its errors as they are (`?`) to have the document treat the
    /// asset as it treats the source:
    ///
    /// - [`IoErrorKind::Unavailable`]: storage cannot supply the asset
    ///   yet, as a host fetching sources asynchronously has not received
    ///   it. The read is not final whatever the format makes of it: the
    ///   document keeps the layer it had, or none, and asks for every asset
    ///   the read found unavailable
    ///   ([`crate::StageDocument::unavailable_assets`], under each asset's
    ///   identifier), then reads the layer again once they are supplied.
    ///   A format that reads independent assets, such as the includes of
    ///   one document, keeps reading after one is unavailable, so that the
    ///   host fetches them together. A read never waits for storage.
    /// - [`IoErrorKind::NotFound`]: the asset is missing. Returned, the
    ///   layer is missing too, which composition reports where an arc names
    ///   it; a format that builds its layer without the asset instead
    ///   still depends on it, and a reload reads the layer again once it
    ///   exists.
    ///
    /// # Errors
    ///
    /// Storage's errors, naming the asset's identifier
    /// ([`IoError::identifier`]); [`IoErrorKind::Rejected`] for an anchor
    /// this read did not return, an asset path with format arguments, or
    /// an asset its chain of anchors already holds (a cycle);
    /// [`IoErrorKind::Unsupported`] for a member of a package
    /// (`package.usdz[file]`): a registered format reads loose assets;
    /// [`IoErrorKind::LimitExceeded`] for an asset anchored more than
    /// [`MAX_ASSET_DEPTH`] deep.
    ///
    /// OpenUSD: the `ArResolver::CreateIdentifier`, `Resolve` and
    /// `OpenAsset` calls a format's `SdfFileFormat::Read` makes, as
    /// `usdMtlx` reads a document's `<xi:include>`s
    /// (`pxr/usd/usdMtlx/utils.cpp`); the record is
    /// `SdfLayer::GetExternalAssetDependencies`, which `SdfLayer::Reload`
    /// consults (`pxr/usd/sdf/layer.cpp`). AOUSD Core §9 (asset
    /// resolution).
    #[doc(alias = "OpenAsset")]
    pub fn read_asset(
        &self,
        asset_path: &str,
        anchor: Option<AssetAnchor>,
    ) -> Result<FormatAsset, IoError> {
        self.assets.read(asset_path, anchor)
    }
}

/// What a [`FileFormat`] writes ([`FileFormat::write`]): the layer, and,
/// for a layer the format read from a source that named other assets
/// ([`FormatSource::read_asset`]), that source to read again.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct FormatTarget<'a> {
    /// The layer to write.
    pub layer: &'a Layer,
    /// The document's token interner, which the layer's tokens are in.
    pub tokens: &'a TokenInterner,
    /// The document's path interner, which the layer's paths are in.
    pub paths: &'a PathInterner,
    /// The source the document read the layer from with this format, as
    /// storage holds it now, when the read asked for other assets
    /// ([`crate::StageDocument::external_asset_dependencies`]); `None` for
    /// any other layer. Reading it again tells the layer's own content
    /// from what those assets brought in, which a format that writes the
    /// directives naming them, rather than their content, leaves out, or
    /// refuses to write when the layer changed it.
    pub source: Option<&'a FormatSource<'a>>,
}

impl fmt::Debug for FormatTarget<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormatTarget")
            .field("layer", &self.layer.id())
            .field("source", &self.source.map(|source| source.identifier))
            .finish_non_exhaustive()
    }
}

impl<'a> FormatTarget<'a> {
    /// The target writing `layer` alone, with no source to read again.
    #[must_use]
    pub fn new(layer: &'a Layer, tokens: &'a TokenInterner, paths: &'a PathInterner) -> Self {
        Self {
            layer,
            tokens,
            paths,
            source: None,
        }
    }
}

/// Where a [`FormatAsset`] was read, to anchor the asset paths it names
/// to it ([`FormatSource::read_asset`]): one call's result, carrying the
/// chain of anchors that led to it, by which a read finds cycles and
/// bounds depth. Valid only in the read that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AssetAnchor(usize);

/// An asset a [`FileFormat`] read besides its source
/// ([`FormatSource::read_asset`]).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FormatAsset {
    /// Where storage read it from ([`crate::Storage::identify`]).
    pub identifier: String,
    /// Its bytes.
    pub bytes: EncodedBytes,
    /// The anchor of the asset paths it names in turn.
    pub anchor: AssetAnchor,
}

/// An asset a [`FileFormat`] asked for while it built a layer, besides
/// the layer's source ([`FormatSource::read_asset`]): a dependency of the
/// layer a reload checks ([`crate::StageDocument::external_asset_dependencies`]).
/// Each path and anchor the format asked for is one, whether storage read
/// it or not.
///
/// OpenUSD: an entry of `SdfLayer::GetExternalAssetDependencies`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExternalAssetDependency {
    /// Where storage resolved it ([`crate::Storage::identify`]); `None`
    /// when storage could not resolve the path.
    pub identifier: Option<String>,
    /// The asset path the format asked for, as authored.
    pub asset_path: String,
    /// The identifier of the asset it was anchored to; `None` for the
    /// layer's source.
    pub anchor: Option<String>,
    /// Why it was not read: [`IoErrorKind::NotFound`] when storage found
    /// no such asset ([`Self::is_missing`]), another kind for one that
    /// failed to resolve or read, or was refused (a cycle); `None` when it
    /// was read. The format built the layer without it.
    pub error: Option<IoErrorKind>,
    /// How a reload tells whether it changed; `None` unless it was read.
    pub(crate) freshness: Option<Freshness>,
}

impl ExternalAssetDependency {
    /// Whether storage found no such asset ([`IoErrorKind::NotFound`]).
    #[must_use]
    pub fn is_missing(&self) -> bool {
        self.error == Some(IoErrorKind::NotFound)
    }
}

/// An asset a read returned: the anchor of the asset paths it names.
struct Occurrence {
    identifier: String,
    /// The occurrence it is anchored to; `None` for the source.
    parent: Option<usize>,
    /// Its depth in the chain of anchors (see [`MAX_ASSET_DEPTH`]).
    depth: usize,
}

/// What storage gave for one identifier, read once per read.
struct CachedBytes {
    identifier: String,
    outcome: Result<EncodedBytes, IoError>,
    freshness: Option<Freshness>,
}

/// The assets one [`FileFormat::read`] reads besides its source, through
/// the document's storage, in the order it asks for them.
pub(crate) struct FormatAssets<'a> {
    storage: &'a dyn Storage,
    /// The source's storage identifier, without format arguments.
    source: &'a str,
    occurrences: RefCell<Vec<Occurrence>>,
    bytes: RefCell<Vec<CachedBytes>>,
    dependencies: RefCell<Vec<ExternalAssetDependency>>,
    /// The identifiers storage could not supply yet, each once, in the
    /// order they were asked for: the read's outcome, whatever the format
    /// made of it.
    wanted: RefCell<Vec<String>>,
}

/// What a read asked for besides its source ([`FormatAssets::finish`]).
pub(crate) struct AssetReads {
    pub(crate) dependencies: Vec<ExternalAssetDependency>,
    /// The identifiers storage could not supply yet; when any, the read
    /// is not final.
    pub(crate) wanted: Vec<String>,
}

impl<'a> FormatAssets<'a> {
    /// A read of the source `identifier` (with or without its format
    /// arguments) from `storage`, which has read no other asset yet.
    pub(crate) fn new(storage: &'a dyn Storage, identifier: &'a str) -> Self {
        Self {
            storage,
            source: FormatArgs::strip(identifier),
            occurrences: RefCell::new(Vec::new()),
            bytes: RefCell::new(Vec::new()),
            dependencies: RefCell::new(Vec::new()),
            wanted: RefCell::new(Vec::new()),
        }
    }

    /// The layer's dependencies, in the order the read asked for them, and
    /// what storage could not supply yet.
    pub(crate) fn finish(self) -> AssetReads {
        AssetReads {
            dependencies: self.dependencies.into_inner(),
            wanted: self.wanted.into_inner(),
        }
    }

    /// Records the call for `asset_path` anchored to `anchor` (an
    /// identifier, `None` for the source), once per path and anchor.
    fn record(&self, dependency: ExternalAssetDependency) {
        let mut dependencies = self.dependencies.borrow_mut();
        if !dependencies.iter().any(|recorded| {
            recorded.asset_path == dependency.asset_path && recorded.anchor == dependency.anchor
        }) {
            dependencies.push(dependency);
        }
    }

    fn want(&self, identifier: &str) {
        let mut wanted = self.wanted.borrow_mut();
        if !wanted.iter().any(|held| held == identifier) {
            wanted.push(identifier.into());
        }
    }

    fn read(&self, asset_path: &str, anchor: Option<AssetAnchor>) -> Result<FormatAsset, IoError> {
        let rejected =
            |reason: String| Err(IoError::new(IoErrorKind::Rejected, reason).at(asset_path));
        if asset_path.contains(FORMAT_ARGS_DELIMITER) {
            return rejected(alloc::format!(
                "`{asset_path}` has format arguments, which name a layer, not an asset"
            ));
        }
        let path = layerstack::asset::PackagePath::parse(asset_path, 32)
            .map_err(|reason| IoError::new(IoErrorKind::Rejected, reason).at(asset_path))?;
        if !path.members().is_empty() {
            return Err(IoError::new(
                IoErrorKind::Unsupported,
                alloc::format!(
                    "`{asset_path}` is a package member; a file format reads loose assets"
                ),
            )
            .at(asset_path));
        }
        let (parent, depth, anchor_identifier) = {
            let occurrences = self.occurrences.borrow();
            match anchor {
                None => (None, 1, None),
                Some(AssetAnchor(at)) => match occurrences.get(at) {
                    Some(occurrence) => (
                        Some(at),
                        occurrence.depth + 1,
                        Some(occurrence.identifier.clone()),
                    ),
                    None => {
                        return rejected(String::from(
                            "the anchor is not an asset this read returned",
                        ));
                    }
                },
            }
        };
        if depth > MAX_ASSET_DEPTH {
            return Err(IoError::new(
                IoErrorKind::LimitExceeded,
                alloc::format!("assets nest deeper than {MAX_ASSET_DEPTH}"),
            )
            .at(asset_path));
        }
        let dependency =
            |identifier: Option<&str>, error: Option<IoErrorKind>| ExternalAssetDependency {
                identifier: identifier.map(String::from),
                asset_path: asset_path.into(),
                anchor: anchor_identifier.clone(),
                error,
                freshness: None,
            };
        let identifier = match self.storage.identify(
            path.outer(),
            Some(anchor_identifier.as_deref().unwrap_or(self.source)),
        ) {
            Ok(identifier) => identifier,
            Err(error) => {
                self.record(dependency(None, Some(error.kind)));
                if error.kind == IoErrorKind::Unavailable {
                    self.want(error.identifier.as_deref().unwrap_or(asset_path));
                }
                return Err(error.at(asset_path));
            }
        };
        // An asset its chain of anchors holds is read through itself.
        let cycle = {
            let occurrences = self.occurrences.borrow();
            let mut chain = Vec::new();
            let mut at = parent;
            while let Some(index) = at {
                chain.push(occurrences[index].identifier.as_str());
                at = occurrences[index].parent;
            }
            chain.push(self.source);
            chain.contains(&identifier.as_str()).then(|| {
                chain.reverse();
                chain.push(&identifier);
                alloc::format!(
                    "`{identifier}` is read through itself: {}",
                    chain
                        .iter()
                        .map(|identifier| alloc::format!("`{identifier}`"))
                        .collect::<Vec<_>>()
                        .join(" -> ")
                )
            })
        };
        if let Some(reason) = cycle {
            self.record(dependency(Some(&identifier), Some(IoErrorKind::Rejected)));
            return Err(IoError::new(IoErrorKind::Rejected, reason).at(&identifier));
        }
        let (outcome, freshness) = {
            let mut bytes = self.bytes.borrow_mut();
            let at = match bytes.iter().position(|held| held.identifier == identifier) {
                Some(at) => at,
                None => {
                    // The version before the bytes, as for a layer's
                    // source: a change between the two reads again at the
                    // next reload.
                    let version = freshness::version_of(self.storage, &identifier);
                    let outcome = self
                        .storage
                        .read_encoded(&identifier)
                        .map_err(|error| error.at(&identifier));
                    let freshness = outcome
                        .as_ref()
                        .ok()
                        .map(|bytes| Freshness::of(version, bytes));
                    bytes.push(CachedBytes {
                        identifier: identifier.clone(),
                        outcome,
                        freshness,
                    });
                    bytes.len() - 1
                }
            };
            (bytes[at].outcome.clone(), bytes[at].freshness.clone())
        };
        let mut recorded = dependency(Some(&identifier), outcome.as_ref().err().map(|e| e.kind));
        recorded.freshness = freshness;
        self.record(recorded);
        match outcome {
            Ok(bytes) => {
                let mut occurrences = self.occurrences.borrow_mut();
                occurrences.push(Occurrence {
                    identifier: identifier.clone(),
                    parent,
                    depth,
                });
                Ok(FormatAsset {
                    identifier,
                    bytes,
                    anchor: AssetAnchor(occurrences.len() - 1),
                })
            }
            Err(error) => {
                if error.kind == IoErrorKind::Unavailable {
                    self.want(&identifier);
                }
                Err(error)
            }
        }
    }
}

/// A file format a host supplies: code that builds layers from sources with
/// the extensions it claims.
///
/// Build the layer's prims with [`Layer::define_prim`], which lists each
/// among its parent's children, so the layer can be saved or exported.
/// The layer a read returns may author arcs by asset path, anchored to it:
/// sublayers as [`SublayerEntry::unresolved`](layerstack::SublayerEntry::unresolved),
/// which the document resolves as it reads the layer, and references and
/// payloads as [`Reference::deferred`](layerstack::Reference::deferred) with
/// [`FormatSource::layer`], which composition asks for and the document loads
/// ([`layerstack::Stage::asset_requests`]). Paths and tokens must come from
/// the source's interners.
///
/// A source that names other files the layer is built from, such as the
/// files it includes, reads them with [`FormatSource::read_asset`], through
/// the storage and identifiers the document reads every other asset with.
/// The document records what each read read
/// ([`crate::StageDocument::external_asset_dependencies`]), reads the layer
/// again on reload when one of them changed, and turns one storage cannot
/// supply yet into a demand for it, as for the source itself. Such files
/// are part of the one layer; arcs to other layers stay arcs.
///
/// Reads may run on several threads at once when a stage opens on several
/// ([`layerstack::StageOptions::threads`]), and must be deterministic: the
/// document reads a source again when it reloads it, or when an asset it
/// read was not supplied yet.
///
/// OpenUSD: `SdfFileFormat` (`pxr/usd/sdf/fileFormat.h`).
pub trait FileFormat: fmt::Debug + Send + Sync {
    /// The format's name, for diagnostics.
    fn name(&self) -> &str;

    /// The file extensions it reads, without the dot, in lowercase.
    fn extensions(&self) -> &[&str];

    /// Arguments a source is read with when its asset path does not name
    /// them. An argument equal to its default does not distinguish a layer.
    fn default_args(&self) -> FormatArgs {
        FormatArgs::new()
    }

    /// Whether reading needs the source's bytes. A format that builds its
    /// layers from their arguments alone returns `false`, and the document
    /// identifies the source but does not read it.
    fn reads_source(&self) -> bool {
        true
    }

    /// Builds the layer `source` names.
    ///
    /// # Errors
    ///
    /// An error for a source it cannot read, typically
    /// [`FormatSource::rejected`]; the document reports it as it reports a
    /// malformed USDA layer.
    fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError>;

    /// The format's dynamic side, when the payloads to it compose the
    /// arguments its layers are read with (see [`layerstack::dynamic_format`]);
    /// `None`, the default, for a format read with its asset paths'
    /// arguments alone.
    ///
    /// Registering the format registers its dynamic side too: the document
    /// composes its stage with it ([`layerstack::StageOptions::dynamic_formats`]),
    /// under this format's name and extensions, and reads the layers it
    /// authors leaving payloads to the format for composition
    /// ([`layerstack::AssetResolver::defers_payload`]). A format implementing
    /// both traits returns `Some(self)`.
    ///
    /// OpenUSD: an `SdfFileFormat` that is also a
    /// `PcpDynamicFileFormatInterface`.
    fn dynamic(&self) -> Option<&dyn DynamicFileFormat> {
        None
    }

    /// Serializes `target.layer` for saving or exporting to this format.
    ///
    /// # Errors
    ///
    /// The default rejects with [`IoErrorKind::Unsupported`]: formats are
    /// read-only unless they write.
    fn write(&self, target: &FormatTarget<'_>) -> Result<Vec<u8>, IoError> {
        let _ = target;
        Err(IoError::new(
            IoErrorKind::Unsupported,
            alloc::format!("the {} format does not write layers", self.name()),
        ))
    }
}

/// Why a format could not be registered.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormatRegistrationError {
    /// The format claims no extension.
    NoExtensions {
        /// The format's name.
        format: String,
    },
    /// A built-in format (`usda`, `usdc`, `usd`, `usdz`) already reads the
    /// extension.
    BuiltinExtension {
        /// The format's name.
        format: String,
        /// The extension.
        extension: String,
    },
    /// Another registered format already reads the extension.
    DuplicateExtension {
        /// The format's name.
        format: String,
        /// The extension.
        extension: String,
        /// The format registered for it first.
        registered: String,
    },
    /// An extension is empty, has a dot, or has uppercase letters.
    InvalidExtension {
        /// The format's name.
        format: String,
        /// The extension.
        extension: String,
    },
}

impl fmt::Display for FormatRegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoExtensions { format } => write!(f, "format {format} claims no extension"),
            Self::BuiltinExtension { format, extension } => {
                write!(f, "format {format} claims built-in extension .{extension}")
            }
            Self::DuplicateExtension {
                format,
                extension,
                registered,
            } => write!(
                f,
                "format {format} claims .{extension}, which {registered} reads"
            ),
            Self::InvalidExtension { format, extension } => write!(
                f,
                "format {format} claims `{extension}`, which is not a lowercase extension"
            ),
        }
    }
}

impl core::error::Error for FormatRegistrationError {}

/// The file formats a document reads beyond USDA, USDC and USDZ, by
/// extension. Cloning shares the formats.
#[derive(Clone, Debug, Default)]
pub struct FileFormats {
    formats: Vec<Arc<dyn FileFormat>>,
    /// The dynamic sides of the formats that have one, in registration
    /// order.
    dynamic: Vec<Arc<dyn DynamicFileFormat>>,
}

/// The dynamic side of a registered [`FileFormat`], under its name and
/// extensions.
#[derive(Debug)]
struct DynamicSide(Arc<dyn FileFormat>);

impl DynamicSide {
    fn side(&self) -> &dyn DynamicFileFormat {
        self.0.dynamic().expect("registered for its dynamic side")
    }
}

impl DynamicFileFormat for DynamicSide {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn extensions(&self) -> &[&str] {
        self.0.extensions()
    }
    fn compose_args(
        &self,
        asset_path: &str,
        context: &mut DynamicFormatContext<'_>,
    ) -> DynamicArgs {
        self.side().compose_args(asset_path, context)
    }
    fn can_field_change_affect_args(
        &self,
        field: &str,
        old: Option<&Value>,
        new: Option<&Value>,
        dependency: &Value,
    ) -> bool {
        self.side()
            .can_field_change_affect_args(field, old, new, dependency)
    }
    fn can_attribute_default_change_affect_args(
        &self,
        attribute: &str,
        old: Option<&Value>,
        new: Option<&Value>,
        dependency: &Value,
    ) -> bool {
        self.side()
            .can_attribute_default_change_affect_args(attribute, old, new, dependency)
    }
}

impl FileFormats {
    /// Registers `format` for its extensions.
    ///
    /// # Errors
    ///
    /// When it claims no extension, an invalid one, a built-in one, or one
    /// another registered format reads; nothing is registered then.
    pub fn add(&mut self, format: Arc<dyn FileFormat>) -> Result<(), FormatRegistrationError> {
        let name = || format.name().to_string();
        if format.extensions().is_empty() {
            return Err(FormatRegistrationError::NoExtensions { format: name() });
        }
        for &extension in format.extensions() {
            if extension.is_empty()
                || extension.contains('.')
                || extension.chars().any(char::is_uppercase)
            {
                return Err(FormatRegistrationError::InvalidExtension {
                    format: name(),
                    extension: extension.into(),
                });
            }
            if matches!(extension, "usda" | "usdc" | "usd" | "usdz") {
                return Err(FormatRegistrationError::BuiltinExtension {
                    format: name(),
                    extension: extension.into(),
                });
            }
            if let Some(registered) = self.for_extension(extension) {
                return Err(FormatRegistrationError::DuplicateExtension {
                    format: name(),
                    extension: extension.into(),
                    registered: registered.name().into(),
                });
            }
        }
        if format.dynamic().is_some() {
            self.dynamic
                .push(Arc::new(DynamicSide(Arc::clone(&format))));
        }
        self.formats.push(format);
        Ok(())
    }

    /// The dynamic sides of the registered formats that have one
    /// ([`FileFormat::dynamic`]), in registration order, as the document
    /// adds them to [`layerstack::StageOptions::dynamic_formats`].
    pub fn dynamic_formats(&self) -> impl ExactSizeIterator<Item = &Arc<dyn DynamicFileFormat>> {
        self.dynamic.iter()
    }

    /// Whether the asset `asset_path` names is read by a format with a
    /// dynamic side, whose payloads composition resolves.
    pub(crate) fn is_dynamic(&self, asset_path: &str) -> bool {
        !self.dynamic.is_empty()
            && self
                .for_identifier(asset_path)
                .is_some_and(|format| format.dynamic().is_some())
    }

    /// These formats and `format` (see [`Self::add`]).
    ///
    /// # Errors
    ///
    /// As [`Self::add`].
    pub fn with(mut self, format: Arc<dyn FileFormat>) -> Result<Self, FormatRegistrationError> {
        self.add(format)?;
        Ok(self)
    }

    /// The registered formats, in registration order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &dyn FileFormat> + '_ {
        self.formats.iter().map(|format| &**format)
    }

    /// The format reading `extension` (without the dot, any case).
    #[must_use]
    pub fn for_extension(&self, extension: &str) -> Option<&dyn FileFormat> {
        self.position(extension).map(|at| &*self.formats[at])
    }

    /// The format reading the layer `identifier` names, by the extension of
    /// its path without format arguments; `None` for a built-in format, a
    /// package member, or an extension no format claims.
    #[must_use]
    pub fn for_identifier(&self, identifier: &str) -> Option<&dyn FileFormat> {
        self.index_for(identifier).map(|at| &*self.formats[at])
    }

    pub(crate) fn index_for(&self, identifier: &str) -> Option<usize> {
        if self.formats.is_empty() {
            return None;
        }
        let path = FormatArgs::strip(identifier);
        if path.ends_with(']') {
            return None;
        }
        let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let (_, extension) = leaf.rsplit_once('.')?;
        self.position(extension)
    }

    pub(crate) fn get(&self, index: usize) -> &dyn FileFormat {
        &*self.formats[index]
    }

    fn position(&self, extension: &str) -> Option<usize> {
        self.formats.iter().position(|format| {
            format
                .extensions()
                .iter()
                .any(|claimed| claimed.eq_ignore_ascii_case(extension))
        })
    }
}

impl PartialEq for FileFormats {
    /// The same formats, by identity, in the same order.
    fn eq(&self, other: &Self) -> bool {
        self.formats.len() == other.formats.len()
            && self
                .formats
                .iter()
                .zip(&other.formats)
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

impl Eq for FileFormats {}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Named(&'static str, &'static [&'static str]);
    impl FileFormat for Named {
        fn name(&self) -> &str {
            self.0
        }
        fn extensions(&self) -> &[&str] {
            self.1
        }
        fn default_args(&self) -> FormatArgs {
            FormatArgs::new().with("rows", "4")
        }
        fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
            Ok(Layer::new(source.layer))
        }
    }

    #[test]
    fn malformed_arguments_reject_the_asset() {
        assert_eq!(
            split_args("a.grid:SDF_FORMAT_ARGS:k").unwrap_err().kind,
            IoErrorKind::Rejected
        );
    }

    #[test]
    fn identity_drops_target_and_defaults() {
        let format = Named("grid", &["grid"]);
        let args = FormatArgs::new()
            .with("target", "usd")
            .with("rows", "4")
            .with("seed", "7");
        let canonical = canonical_args(args, Some(&format));
        assert_eq!(canonical.iter().collect::<Vec<_>>(), [("seed", "7")]);
        let builtin = canonical_args(FormatArgs::new().with("target", "usd"), None);
        assert!(builtin.is_empty());
    }

    #[test]
    fn registration_is_explicit_and_exclusive() {
        let mut formats = FileFormats::default();
        formats
            .add(Arc::new(Named("grid", &["grid", "grd"])))
            .unwrap();
        assert!(matches!(
            formats.add(Arc::new(Named("other", &["grd"]))),
            Err(FormatRegistrationError::DuplicateExtension { registered, .. }) if registered == "grid"
        ));
        assert!(matches!(
            formats.add(Arc::new(Named("text", &["usda"]))),
            Err(FormatRegistrationError::BuiltinExtension { .. })
        ));
        assert!(matches!(
            formats.add(Arc::new(Named("dotted", &[".x"]))),
            Err(FormatRegistrationError::InvalidExtension { .. })
        ));
        assert!(matches!(
            formats.add(Arc::new(Named("none", &[]))),
            Err(FormatRegistrationError::NoExtensions { .. })
        ));
        assert_eq!(formats.iter().len(), 1);
        let name = |id: &str| formats.for_identifier(id).map(FileFormat::name);
        assert_eq!(name("/x/y.GRD:SDF_FORMAT_ARGS:rows=2"), Some("grid"));
        assert_eq!(name("/x/y.usda"), None);
        assert_eq!(name("/x/p.usdz[y.grid]"), None);
        assert_eq!(name("/x.grid/y"), None);
    }
}

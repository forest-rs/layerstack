// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Package-scoped asset resolver for USDZ archives.
//!
//! Internal asset paths (e.g., sublayer references, texture paths) resolve
//! within the package before delegating to an outer resolver. This
//! implements packaged resource resolution per AOUSD Core §9.7.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use layerstack::doc::{Layer, LayerId};
use layerstack::interner::TokenInterner;
use layerstack::parallel::Threads;
use layerstack::path::PathInterner;
use layerstack::{AssetResolveError, AssetResolver, ResolvedAsset};

use crate::LayerReadError;
use crate::usdz::access::PackageAccess;
use crate::usdz::diagnostic::{ImportDiagnostic, MemberDiagnostic};
use crate::usdz::error::UsdzError;
use layerstack::{asset::PackagePath, encoded_bytes::EncodedBytes};

/// USDC magic bytes used for format sniffing.
const USDC_MAGIC: &[u8; 8] = b"PXR-USDC";

/// Resolves asset paths within a USDZ package.
///
/// A relative asset path authored in a package member names another member,
/// following OpenUSD's `SdfComputeAssetPathRelativeToLayer` search order
/// with explicit directory navigation kept in the package:
///
/// - a path relative to its layer (`./asset.usda`, `../asset.usda`, any
///   path starting with `.` or containing a `.` or `..` component) is
///   anchored to the directory of the member
///   that authors it, and nowhere else;
/// - any other relative path (`asset.usda`, `models/asset.usda`) is a search
///   path: it is anchored to the authoring member's directory, then to the
///   directory of the package's root layer, and if neither names a member
///   it goes to the outer resolver as authored.
///
/// An absolute path goes to the outer resolver. A member is identified by
/// its normalized path inside the package, so a member reached by
/// different asset paths (`asset.usda` from the root, `../asset.usda` from
/// `models/`) is the same layer, and loads once.
///
/// Every layer it loads reaches the caller of [`read_usdz`] exactly once. A
/// layer that [`AssetResolver::resolve`] loads goes back to the parser that
/// asked for it, which keeps it among its own resolved layers. The layers
/// that layer's own parser resolved in turn come back to this resolver,
/// which keeps them in `descendants` until [`read_usdz`] returns them
/// alongside the ones the root layer resolved.
///
/// [`read_usdz`]: crate::usdz::read_usdz
pub(crate) struct UsdzResolver<'a, P: PackageAccess> {
    archive: &'a mut P,
    /// The package's root layer, which stands for the package itself when
    /// a path goes to the outer resolver.
    root: LayerId,
    /// The layer of each member loaded so far, by its path in the package.
    by_member: BTreeMap<Arc<str>, LayerId>,
    /// The path in the package of each member loaded so far.
    member_paths: BTreeMap<LayerId, Arc<str>>,
    member_formats: BTreeMap<LayerId, crate::Format>,
    /// The layers resolved while parsing a layer this resolver loaded.
    descendants: Vec<Layer>,
    /// Why the package cannot be read, which a failed resolution cannot
    /// report itself: parsers keep an unresolvable arc and carry on.
    failure: Option<P::Error>,
    /// Diagnostics from members loaded beneath the root.
    diagnostics: Vec<MemberDiagnostic>,
    /// Resolves paths outside the package, and allocates the layer IDs of
    /// members, so that they share one ID space with the layers it loads.
    outer: &'a mut dyn AssetResolver,
    options: crate::usdc::UsdcReadOptions,
    #[cfg(feature = "std")]
    retained_values: BTreeMap<LayerId, crate::usdc::RetainedValues>,
}

impl<'a, P: PackageAccess> UsdzResolver<'a, P> {
    /// Creates a resolver scoped to `archive`, whose root layer is the
    /// member `root_member`, loaded as `root`. Members it loads get layer
    /// IDs from `outer`.
    pub(crate) fn new(
        archive: &'a mut P,
        root_member: Arc<str>,
        root: LayerId,
        outer: &'a mut dyn AssetResolver,
        options: crate::usdc::UsdcReadOptions,
    ) -> Self {
        let distinct_member = outer
            .existing_package_layer_id(root, &root_member)
            .is_some_and(|id| id != root);
        // Inserts, not `BTreeMap::from`, which sorts and bulk-builds
        // through code compiled for these maps alone.
        let mut by_member = BTreeMap::new();
        if !distinct_member {
            by_member.insert(root_member.clone(), root);
        }
        let mut member_paths = BTreeMap::new();
        member_paths.insert(root, root_member);
        Self {
            archive,
            root,
            by_member,
            member_paths,
            member_formats: BTreeMap::new(),
            descendants: Vec::new(),
            failure: None,
            diagnostics: Vec::new(),
            outer,
            options,
            #[cfg(feature = "std")]
            retained_values: BTreeMap::new(),
        }
    }

    pub(crate) fn load_selected_member(
        &mut self,
        member: &str,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<(), P::Error> {
        let resolved =
            self.load_member(member, tokens, paths)
                .ok_or_else(|| UsdzError::MissingMember {
                    member: Arc::from(member),
                })?;
        match resolved {
            Ok(resolved) => {
                if let Some(layer) = resolved.layer {
                    self.descendants.push(layer);
                }
                Ok(())
            }
            Err(_) => Err(self.failure.take().unwrap_or_else(|| {
                UsdzError::MissingMember {
                    member: Arc::from(member),
                }
                .into()
            })),
        }
    }

    /// Returns what this resolver loaded, or why the package cannot be
    /// read.
    pub(crate) fn finish(self) -> Result<Loaded, P::Error> {
        match self.failure {
            Some(failure) => Err(failure),
            None => Ok(Loaded {
                descendants: self.descendants,
                member_paths: self.member_paths,
                member_formats: self.member_formats,
                diagnostics: self.diagnostics,
                #[cfg(feature = "std")]
                retained_values: self.retained_values,
            }),
        }
    }

    fn loaded_member(&self, member: &str) -> Option<ResolvedAsset> {
        let &id = self.by_member.get(member)?;
        Some(ResolvedAsset {
            layer_id: id,
            resolved_path: self.member_paths[&id].clone(),
            layer: None,
        })
    }

    /// Loads the member at `member`, a normalized path in the package, or
    /// returns the layer it was already loaded as; `None` when the package
    /// has no such member.
    fn load_member(
        &mut self,
        member: &str,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Option<Result<ResolvedAsset, AssetResolveError>> {
        // A fixed source and an imported layer already establish this identity.
        // Repeated arcs must not spend transport/CRC budget on the same payload.
        // AOUSD Core §9.7 (canonical package-member identity).
        if let Some(resolved) = self.loaded_member(member) {
            return Some(Ok(resolved));
        }
        let selected = match self.archive.layer(member) {
            Ok(selected) => selected,
            Err(error) if P::is_missing(&error) => return None,
            Err(error) => {
                let resolve = resolve_failure::<P>(&error);
                self.failure.get_or_insert(error);
                return Some(Err(resolve));
            }
        };
        if let Some(resolved) = self.loaded_member(&selected.path) {
            self.by_member.insert(Arc::from(member), resolved.layer_id);
            return Some(Ok(resolved));
        }
        let data = selected.bytes;
        let name: Arc<str> = Arc::from(selected.path);

        // The outer resolver owns the ID space the members share with the
        // layers it loads.
        let Some(layer_id) = self.outer.allocate_package_layer_id(self.root, &name) else {
            let failure = UsdzError::LayerIdUnavailable {
                member: name.clone(),
            };
            let error = crate::package_resolve_error(&failure);
            self.failure.get_or_insert(failure.into());
            return Some(Err(error));
        };
        // Registered before parsing, so a member that it loads in turn and
        // that references it back finds it.
        self.by_member.insert(name.clone(), layer_id);
        if member != name.as_ref() {
            self.by_member.insert(Arc::from(member), layer_id);
        }
        self.member_paths.insert(layer_id, name.clone());

        let options = self.options;
        let parsed = match parse_layer_data(data, &name, layer_id, tokens, paths, self, options) {
            Ok(parsed) => parsed,
            Err(e) => {
                let resolve = crate::package_resolve_error(&e);
                // Parsers preserve unresolved arcs and continue, but a found
                // member's decoding failure must reach the package caller.
                // AOUSD Core §9.7: the member is part of this package read.
                self.failure.get_or_insert(e.into());
                return Some(Err(resolve));
            }
        };

        // The layer goes back to the parser that asked for it; the layers
        // its own parser resolved have no other way back to the caller.
        #[cfg(feature = "std")]
        if let Some(handle) = parsed.retained_values {
            self.retained_values.insert(layer_id, handle);
        }
        self.member_formats.insert(layer_id, parsed.format);
        self.descendants.extend(parsed.resolved_layers);
        self.diagnostics.extend(parsed.diagnostics);

        Some(Ok(ResolvedAsset {
            layer_id,
            resolved_path: name,
            layer: Some(parsed.layer),
        }))
    }
}

/// What a [`UsdzResolver`] loaded, beyond the layers it handed to parsers.
pub(crate) struct Loaded {
    /// The layers resolved while parsing the layers the resolver loaded,
    /// which the caller must keep.
    pub(crate) descendants: Vec<Layer>,
    /// The path in the package of each member loaded, the root layer's
    /// included.
    pub(crate) member_paths: BTreeMap<LayerId, Arc<str>>,
    pub(crate) member_formats: BTreeMap<LayerId, crate::Format>,
    /// Diagnostics retained from each member parsed by the resolver.
    pub(crate) diagnostics: Vec<MemberDiagnostic>,
    #[cfg(feature = "std")]
    pub(crate) retained_values: BTreeMap<LayerId, crate::usdc::RetainedValues>,
}

impl<P: PackageAccess> AssetResolver for UsdzResolver<'_, P> {
    /// Resolves `asset_path`, authored in the layer `anchor` (the root layer
    /// when `None`), as described on [`UsdzResolver`].
    ///
    /// Spec: AOUSD Core §9.4 (relative asset paths), §9.7 (packaged
    /// resource resolution). OpenUSD: `SdfComputeAssetPathRelativeToLayer`
    /// in `pxr/usd/sdf/layerUtils.cpp`.
    fn resolve(
        &mut self,
        asset_path: &str,
        anchor: Option<LayerId>,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError> {
        // A layer the outer resolver loaded resolves its paths there.
        let Some(authoring) = self.member_paths.get(&anchor.unwrap_or(self.root)).cloned() else {
            return self.outer.resolve(asset_path, anchor, tokens, paths);
        };
        let path = asset_path.replace('\\', "/");
        if is_absolute(&path) {
            return self
                .outer
                .resolve(asset_path, Some(self.root), tokens, paths);
        }

        let layer_relative = crate::asset_bytes::package_relative(&path);
        if let Some(member) = member_path(&path, &authoring)
            && let Some(resolved) = self.load_member(&member, tokens, paths)
        {
            return resolved;
        }
        if layer_relative {
            // Parsers retain unresolved arcs; keep member-scoped evidence so
            // strict consumers can reject them. AOUSD Core §9.4, §9.7.
            self.diagnostics.push(MemberDiagnostic {
                member: authoring,
                layer: anchor.unwrap_or(self.root),
                diagnostic: ImportDiagnostic::AssetResolve {
                    asset_path: Arc::from(asset_path),
                    error: AssetResolveError::NotFound,
                },
            });
            return Err(AssetResolveError::NotFound);
        }
        let root = match self.archive.search_root(&authoring) {
            Ok(root) => root,
            Err(error) => {
                let resolve = resolve_failure::<P>(&error);
                self.failure.get_or_insert(error);
                return Err(resolve);
            }
        };
        let root = root.as_deref().unwrap_or(&self.member_paths[&self.root]);
        if let Some(member) = member_path(&path, root)
            && let Some(resolved) = self.load_member(&member, tokens, paths)
        {
            return resolved;
        }
        self.outer
            .resolve(asset_path, Some(self.root), tokens, paths)
    }

    fn resolved_path(&self, id: LayerId) -> Option<&str> {
        self.member_paths.get(&id).map(|s| &**s)
    }

    fn allocate_layer_id(&mut self) -> Option<LayerId> {
        self.outer.allocate_layer_id()
    }

    fn existing_package_layer_id(&self, package: LayerId, member: &str) -> Option<LayerId> {
        self.outer.existing_package_layer_id(package, member)
    }

    fn allocate_package_layer_id(&mut self, package: LayerId, member: &str) -> Option<LayerId> {
        self.outer.allocate_package_layer_id(package, member)
    }

    fn defers_references_and_payloads(&self) -> bool {
        self.outer.defers_references_and_payloads()
    }

    fn defers_variant_arcs(&self) -> bool {
        self.outer.defers_variant_arcs()
    }

    fn defers_payload(&self, asset_path: &str) -> bool {
        self.outer.defers_payload(asset_path)
    }
}

/// Whether `path` (with `/` separators) is absolute: from the root, or from
/// a drive (`C:/`).
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":/")
}

/// The member `path`, a relative asset path with `/` separators, names when
/// anchored to the directory of the member `anchor`: the two joined and
/// normalized (`models/./a/../asset.usda` is `models/asset.usda`). `None`
/// when it leaves the package (`../asset.usda` authored in a member at the
/// package's top).
///
/// OpenUSD: `_AnchorRelativePath` in `pxr/usd/sdf/layerUtils.cpp`.
fn member_path(path: &str, anchor: &str) -> Option<String> {
    PackagePath::anchor_member(path, anchor)
}

/// A layer parsed from a package member.
pub(crate) struct ParsedLayer {
    pub(crate) format: crate::Format,
    /// The assembled layer.
    pub(crate) layer: Layer,
    /// The layers its parser was handed as [`ResolvedAsset::layer`] while
    /// resolving its sublayers, references and payloads. Nothing else keeps
    /// them: the caller must.
    pub(crate) resolved_layers: Vec<Layer>,
    /// Diagnostics reported by this layer's format pipeline.
    pub(crate) diagnostics: Vec<MemberDiagnostic>,
    #[cfg(feature = "std")]
    pub(crate) retained_values: Option<crate::usdc::RetainedValues>,
}

/// Parses a USD layer from raw bytes, dispatching by extension and magic.
pub(crate) fn parse_layer_data(
    data: EncodedBytes,
    name: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    options: crate::usdc::UsdcReadOptions,
) -> Result<ParsedLayer, UsdzError> {
    let identifier =
        PackagePath::parse(name, 32).map_err(|reason| UsdzError::InvalidSelection {
            path: Arc::from(name),
            reason,
        })?;
    let ext = identifier.leaf().rsplit('.').next().unwrap_or("");

    match ext {
        "usdc" => parse_usdc(data, name, layer_id, tokens, paths, resolver, options),
        "usda" => parse_usda(&data, name, layer_id, tokens, paths, resolver),
        "usd" => {
            // Probe magic bytes to determine format.
            if data.len() >= 8 && &data[..8] == USDC_MAGIC {
                parse_usdc(data, name, layer_id, tokens, paths, resolver, options)
            } else {
                parse_usda(&data, name, layer_id, tokens, paths, resolver)
            }
        }
        _ => Err(UsdzError::LayerRead {
            member: Arc::from(name),
            layer: layer_id,
            cause: LayerReadError::UnsupportedFormat,
        }),
    }
}

/// Parses a USDC binary layer.
fn parse_usdc(
    data: EncodedBytes,
    name: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    options: crate::usdc::UsdcReadOptions,
) -> Result<ParsedLayer, UsdzError> {
    let mut budget = options.budget(data.len());
    #[cfg(feature = "std")]
    let (result, retained_values) = match options.arrays {
        crate::usdc::UsdcArrayLoading::Retained => {
            let result = crate::usdc::read_usdc_lazy_within(
                data.clone(),
                layer_id,
                tokens,
                paths,
                resolver,
                budget,
                &Threads::new(1),
            );
            match result {
                Ok(result) => (Ok(result.assembled), Some(result.values)),
                Err(error) => (Err(error), None),
            }
        }
        crate::usdc::UsdcArrayLoading::Eager => (
            crate::usdc::read_usdc_within(
                &data,
                layer_id,
                tokens,
                paths,
                resolver,
                &mut budget,
                &Threads::new(1),
            ),
            None,
        ),
    };
    #[cfg(not(feature = "std"))]
    let result = crate::usdc::read_usdc_within(
        &data,
        layer_id,
        tokens,
        paths,
        resolver,
        &mut budget,
        &Threads::new(1),
    );
    let result = result.map_err(|cause| UsdzError::LayerRead {
        member: Arc::from(name),
        layer: layer_id,
        cause: LayerReadError::Usdc(cause),
    })?;
    Ok(ParsedLayer {
        format: crate::Format::Usdc,
        #[cfg(feature = "std")]
        retained_values,
        layer: result.layer,
        resolved_layers: result.resolved_layers,
        diagnostics: member_diagnostics(
            name,
            layer_id,
            result
                .diagnostics
                .into_iter()
                .map(ImportDiagnostic::UsdcAssemble),
        ),
    })
}

/// Parses a USDA text layer.
fn parse_usda(
    data: &[u8],
    name: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
) -> Result<ParsedLayer, UsdzError> {
    // Spec: AOUSD Core §16.2 (USDA is UTF-8); OpenUSD 26.11 refuses a
    // `.usda` asset that begins with a byte order mark before parsing it
    // (`SdfUsdaFileFormat::_ReadFromAsset`, `pxr/usd/sdf/usdaFileFormat.cpp`).
    if crate::usda::too_large(data.len()) {
        return Err(UsdzError::LayerRead {
            member: Arc::from(name),
            layer: layer_id,
            cause: crate::usda::too_large_error(data.len()),
        });
    }
    if let Some(mark) = crate::usda::ByteOrderMark::find(data) {
        return Err(UsdzError::LayerRead {
            member: Arc::from(name),
            layer: layer_id,
            cause: LayerReadError::ByteOrderMark(mark),
        });
    }
    let source = core::str::from_utf8(data).map_err(|error| UsdzError::LayerRead {
        member: Arc::from(name),
        layer: layer_id,
        cause: LayerReadError::InvalidUtf8(error),
    })?;

    let result = crate::usda::read_usda(source, layer_id, tokens, paths, resolver);
    let emit_result = result.emitted;
    Ok(ParsedLayer {
        format: crate::Format::Usda,
        #[cfg(feature = "std")]
        retained_values: None,
        layer: emit_result.layer,
        resolved_layers: emit_result.resolved_layers,
        // Keep every phase's evidence. Successful recovery is not a clean
        // import (AOUSD Core §16.2: USDA syntax and authored values).
        diagnostics: member_diagnostics(
            name,
            layer_id,
            result
                .parse_diagnostics
                .into_iter()
                .map(ImportDiagnostic::UsdaParse)
                .chain(
                    result
                        .lower_diagnostics
                        .into_iter()
                        .map(ImportDiagnostic::UsdaLower),
                )
                .chain(
                    emit_result
                        .diagnostics
                        .into_iter()
                        .map(ImportDiagnostic::UsdaEmit),
                ),
        ),
    })
}

fn member_diagnostics(
    name: &str,
    layer_id: LayerId,
    diagnostics: impl Iterator<Item = ImportDiagnostic>,
) -> Vec<MemberDiagnostic> {
    let mut diagnostics = diagnostics.peekable();
    if diagnostics.peek().is_none() {
        return Vec::new();
    }
    let member: Arc<str> = Arc::from(name);
    diagnostics
        .map(|diagnostic| MemberDiagnostic {
            member: member.clone(),
            layer: layer_id,
            diagnostic,
        })
        .collect()
}

/// The resolve error of a package access failure: by the package's own
/// error, or [`AssetResolveError::Failed`] for the source's.
fn resolve_failure<P: PackageAccess>(error: &P::Error) -> AssetResolveError {
    match P::format_error(error) {
        Some(error) => crate::package_resolve_error(error),
        None => AssetResolveError::Failed(Arc::from(alloc::format!("{error}"))),
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec;

    use super::*;
    use crate::usdz::{PackageFile, UsdzResult, write_usdz};

    /// An outer resolver that finds the empty layers named in `files`, and
    /// records what it was asked. It hands out the IDs from `next_id` on,
    /// both for the layers it finds and for package members; with
    /// `next_id` at `None` it allocates none for members, and with
    /// `reuse` it hands out the ID of every layer it finds twice.
    #[derive(Clone)]
    struct Outside {
        files: &'static [&'static str],
        next_id: Option<u64>,
        reuse: bool,
        found: BTreeMap<String, LayerId>,
        asked: Vec<String>,
    }

    impl Outside {
        fn new(files: &'static [&'static str]) -> Self {
            Self {
                files,
                // The package's root layer is `LayerId(1)`.
                next_id: Some(2),
                reuse: false,
                found: BTreeMap::new(),
                asked: Vec::new(),
            }
        }

        fn next(&mut self) -> Option<LayerId> {
            let id = self.next_id?;
            self.next_id = Some(id + 1);
            Some(LayerId(id))
        }
    }

    impl AssetResolver for Outside {
        fn resolve(
            &mut self,
            asset_path: &str,
            _anchor: Option<LayerId>,
            _tokens: &TokenInterner,
            _paths: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            self.asked.push(String::from(asset_path));
            if !self.files.contains(&asset_path) {
                return Err(AssetResolveError::NotFound);
            }
            if let Some(&layer_id) = self.found.get(asset_path) {
                return Ok(ResolvedAsset {
                    layer_id,
                    resolved_path: Arc::from(asset_path),
                    layer: None,
                });
            }
            let layer_id = self.next().unwrap_or(LayerId(2));
            if self.reuse {
                self.next_id = Some(layer_id.0);
            }
            self.found.insert(String::from(asset_path), layer_id);
            Ok(ResolvedAsset {
                layer_id,
                resolved_path: Arc::from(asset_path),
                layer: Some(Layer::new(layer_id)),
            })
        }

        fn resolved_path(&self, id: LayerId) -> Option<&str> {
            self.found
                .iter()
                .find(|(_, found)| **found == id)
                .map(|(path, _)| path.as_str())
        }

        fn allocate_layer_id(&mut self) -> Option<LayerId> {
            self.next()
        }
    }

    fn try_read(files: &[(&str, &str)], outside: &mut Outside) -> Result<UsdzResult, UsdzError> {
        let files: Vec<PackageFile<'_>> = files
            .iter()
            .map(|(path, text)| PackageFile::new(path, text.as_bytes()))
            .collect();
        let package = write_usdz(&files).expect("package");
        try_read_selected(&package, None, outside)
    }

    fn try_read_selected(
        package: &[u8],
        selected: Option<&str>,
        outside: &mut Outside,
    ) -> Result<UsdzResult, UsdzError> {
        let mut range_outside = outside.clone();
        let mut ranges = crate::usdz::range::RangePackage::open(
            EncodedBytes::from(package.to_vec()),
            crate::usdz::range::RangeLimits::default(),
        )
        .unwrap();
        let ranged = crate::usdz::read_usdz_ranges(
            &mut ranges,
            selected,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut range_outside,
            &[],
            crate::usdc::UsdcReadOptions::default(),
        );
        let archive = crate::usdz::snapshot::PackageSnapshot::new(
            package.to_vec().into(),
            crate::usdz::snapshot::PackageLimits::default(),
        )?;
        let complete = crate::usdz::read_usdz_snapshot(
            &archive,
            selected,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            outside,
            &[],
            crate::usdc::UsdcReadOptions::default(),
        );
        match (&complete, &ranged) {
            (Ok(a), Ok(b)) => {
                assert_eq!(a.layer, b.layer);
                assert_eq!(a.resolved_layers, b.resolved_layers);
                assert_eq!(a.member_paths, b.member_paths);
                assert_eq!(a.diagnostics.len(), b.diagnostics.len());
                assert_eq!(a.has_errors(), b.has_errors());
            }
            (Err(a), Err(crate::usdz::range::RangeError::Format(b))) => assert_eq!(a, b),
            _ => panic!("complete/range import differ: {complete:?} / {ranged:?}"),
        }
        assert_eq!(outside.asked, range_outside.asked);
        complete
    }

    fn read(files: &[(&str, &str)]) -> (UsdzResult, Outside) {
        let mut outside = Outside::new(&[]);
        let result = try_read(files, &mut outside).expect("read");
        (result, outside)
    }

    /// The layer IDs of `result`, the root's first, which must all differ.
    fn layer_ids(result: &UsdzResult) -> Vec<LayerId> {
        let mut ids = vec![result.layer.id()];
        ids.extend(result.resolved_layers.iter().map(|layer| layer.id()));
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "layer IDs repeat: {ids:?}");
        ids
    }

    const MEMBER_AND_OUTSIDE: &[(&str, &str)] = &[
        (
            "root.usda",
            "#usda 1.0\ndef \"P\" (references = [@member.usda@</M>, \
             @outside.usda@</O>]) {}\n",
        ),
        (
            "member.usda",
            "#usda 1.0\ndef \"M\" (references = @further.usda@</F>) {}\n",
        ),
    ];

    #[test]
    fn members_and_outside_layers_share_one_id_space() {
        let mut outside = Outside::new(&["outside.usda", "further.usda"]);
        let result = try_read(MEMBER_AND_OUTSIDE, &mut outside).expect("read");
        let mut ids = layer_ids(&result);
        ids.sort_unstable();
        assert_eq!(ids, [LayerId(1), LayerId(2), LayerId(3), LayerId(4)]);
        assert_eq!(result.member_paths.len(), 2);
        assert_eq!(outside.asked, ["further.usda", "outside.usda"]);
    }

    #[test]
    fn a_resolver_that_allocates_no_ids_fails_the_read() {
        let mut outside = Outside::new(&[]);
        outside.next_id = None;
        assert_eq!(
            try_read(MEMBER_AND_OUTSIDE, &mut outside).unwrap_err(),
            UsdzError::LayerIdUnavailable {
                member: Arc::from("member.usda")
            }
        );
        // A package that loads no other member needs no IDs.
        let mut outside = Outside::new(&[]);
        outside.next_id = None;
        let root_only = [("root.usda", "#usda 1.0\ndef \"P\" {}\n")];
        assert!(try_read(&root_only, &mut outside).is_ok());
    }

    #[test]
    fn an_id_handed_out_twice_fails_the_read() {
        // The layer the resolver finds and the member it then allocates for
        // share an ID.
        let mut outside = Outside::new(&["outside.usda"]);
        outside.reuse = true;
        let files = [
            (
                "root.usda",
                "#usda 1.0\ndef \"P\" (references = [@outside.usda@</O>, \
                 @member.usda@</M>]) {}\n",
            ),
            ("member.usda", "#usda 1.0\ndef \"M\" {}\n"),
        ];
        assert_eq!(
            try_read(&files, &mut outside).unwrap_err(),
            UsdzError::DuplicateLayerId { id: LayerId(2) }
        );
    }

    /// The package path of every layer returned, the root's first and the
    /// rest sorted, after checking that each is returned once.
    fn returned(result: &UsdzResult) -> Vec<&str> {
        let mut ids: Vec<LayerId> = result.resolved_layers.iter().map(|l| l.id()).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "a layer returned twice");
        assert!(
            !ids.contains(&result.layer.id()),
            "root layer returned again"
        );
        let mut paths = vec![&*result.member_paths[&result.layer.id()]];
        let mut others: Vec<&str> = ids.iter().map(|id| &*result.member_paths[id]).collect();
        others.sort_unstable();
        paths.extend(others);
        assert_eq!(paths.len(), result.member_paths.len(), "unreturned member");
        paths
    }

    #[test]
    fn layers_loaded_beneath_members_are_returned_once() {
        let (result, outside) = read(&[
            (
                "root.usda",
                "#usda 1.0\n(\n subLayers = [@over.usda@]\n)\n\
                 def \"A\" (references = @a.usda@</A>) {}\n\
                 def \"B\" (payload = @a.usda@</A>) {}\n",
            ),
            (
                "over.usda",
                "#usda 1.0\ndef \"C\" (references = @c.usda@</C>) {}\n",
            ),
            (
                "a.usda",
                "#usda 1.0\ndef \"A\" (references = [@b.usda@</B>, @c.usda@</C>]) {}\n",
            ),
            (
                "b.usda",
                "#usda 1.0\n(\n subLayers = [@c.usda@]\n)\n\
                 def \"B\" (references = @a.usda@</Z>) {}\n",
            ),
            ("c.usda", "#usda 1.0\ndef \"C\" {}\n"),
        ]);
        assert_eq!(
            returned(&result),
            ["root.usda", "a.usda", "b.usda", "c.usda", "over.usda"]
        );
        assert!(outside.asked.is_empty(), "{:?}", outside.asked);
    }

    #[test]
    fn member_paths_anchor_to_the_authoring_members_directory() {
        for (path, anchor, member) in [
            ("asset.usda", "root.usda", Some("asset.usda")),
            ("./asset.usda", "root.usda", Some("asset.usda")),
            (
                "./asset.usda",
                "models/parent.usda",
                Some("models/asset.usda"),
            ),
            (
                "asset.usda",
                "models/parent.usda",
                Some("models/asset.usda"),
            ),
            ("../asset.usda", "models/parent.usda", Some("asset.usda")),
            (
                "./sub/../deep/./asset.usda",
                "models/parent.usda",
                Some("models/deep/asset.usda"),
            ),
            ("../../shared/a.usda", "a/b/c.usda", Some("shared/a.usda")),
            ("../asset.usda", "root.usda", None),
            ("sub/../../asset.usda", "root.usda", None),
        ] {
            assert_eq!(
                member_path(path, anchor).as_deref(),
                member,
                "{path} in {anchor}"
            );
        }
    }

    #[test]
    fn a_member_reached_by_different_paths_loads_once() {
        let (result, outside) = read(&[
            (
                "root.usda",
                "#usda 1.0\ndef \"A\" (references = [@shared/asset.usda@</A>, \
                 @models/parent.usda@</P>]) {}\n",
            ),
            (
                "models/parent.usda",
                "#usda 1.0\ndef \"P\" (references = [@../shared/asset.usda@</A>, \
                 @./sub/../../shared/asset.usda@</A>, @..\\shared\\asset.usda@</A>, \
                 @../root.usda@</A>]) {}\n",
            ),
            ("shared/asset.usda", "#usda 1.0\ndef \"A\" {}\n"),
        ]);
        assert_eq!(
            returned(&result),
            ["root.usda", "models/parent.usda", "shared/asset.usda"]
        );
        assert!(outside.asked.is_empty(), "{:?}", outside.asked);
    }

    #[test]
    fn a_layer_relative_path_never_searches() {
        // `./asset.usda` in `models/` is `models/asset.usda`, which is not
        // in the package: neither the root's `asset.usda` nor the outer
        // resolver stands in for it.
        let (result, outside) = read(&[
            (
                "root.usda",
                "#usda 1.0\ndef \"A\" (references = @models/parent.usda@</P>) {}\n",
            ),
            (
                "models/parent.usda",
                "#usda 1.0\ndef \"P\" (references = @./asset.usda@</A>) {}\n",
            ),
            ("asset.usda", "#usda 1.0\ndef \"A\" {}\n"),
        ]);
        assert_eq!(returned(&result), ["root.usda", "models/parent.usda"]);
        assert!(outside.asked.is_empty(), "{:?}", outside.asked);
    }

    #[test]
    fn a_search_path_finds_the_nested_default_layers_directory() {
        // The first physical entries lead through two archives to scene/root.usda.
        // views/model.usda references x.usda and local.usda. Both exist beside
        // the default layer, but local.usda also exists beside the authoring layer.
        let package = include_bytes!("../../tests/fixtures/nested-root.usdz");
        let mut outside = Outside::new(&[]);
        let root = try_read_selected(package, None, &mut outside).unwrap();
        assert_eq!(
            returned(&root),
            ["middle.usdz[inner.usdz[scene/root.usda]]"]
        );
        for files in [&[][..], &["x.usda", "local.usda"][..]] {
            let mut outside = Outside::new(files);
            let selected =
                try_read_selected(package, Some("views/model.usda"), &mut outside).unwrap();
            assert_eq!(
                returned(&selected),
                [
                    "views/model.usda",
                    "middle.usdz[inner.usdz[scene/x.usda]]",
                    "views/local.usda",
                ]
            );
            assert!(outside.asked.is_empty(), "{:?}", outside.asked);
        }
    }

    #[test]
    fn a_search_path_falls_back_to_the_root_layer_then_the_outer_resolver() {
        let (result, outside) = read(&[
            (
                "scene/root.usda",
                "#usda 1.0\ndef \"A\" (references = @models/parent.usda@</P>) {}\n",
            ),
            (
                "scene/models/parent.usda",
                "#usda 1.0\ndef \"P\" (references = [@common.usda@</C>, \
                 @elsewhere.usda@</E>, @/abs/outside.usda@</O>]) {}\n",
            ),
            ("scene/common.usda", "#usda 1.0\ndef \"C\" {}\n"),
        ]);
        assert_eq!(
            returned(&result),
            [
                "scene/root.usda",
                "scene/common.usda",
                "scene/models/parent.usda"
            ]
        );
        assert_eq!(outside.asked, ["elsewhere.usda", "/abs/outside.usda"]);
    }
    #[test]
    fn malformed_referenced_member_is_not_silent_success() {
        let mut outside = Outside::new(&[]);
        let result = try_read(
            &[
                (
                    "root.usda",
                    "#usda 1.0\ndef \"P\" (references = @broken.usdc@</Rock>) {}\n",
                ),
                ("broken.usdc", "not a crate"),
            ],
            &mut outside,
        );
        assert!(
            result.is_err(),
            "a found member that cannot decode must fail the package read"
        );
    }
}

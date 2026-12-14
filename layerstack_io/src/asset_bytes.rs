// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Arbitrary asset transport using the document's layer and package provenance.

use super::*;
use layerstack::asset::{UdimPattern, UdimTile};

/// Where resolved asset bytes came from; no format decoding is implied.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetByteSource {
    /// Bytes supplied by the host storage backend.
    Storage,
    /// Bytes selected from a USDZ archive.
    PackageMember {
        /// Canonical identifier of the containing archive.
        package: String,
        /// Normalized archive-relative member path.
        member: String,
    },
}

/// Resolved identity and complete bytes for an arbitrary asset.
///
/// Keeps image/environment assets independent of any renderer or image decoder.
/// Package members use the same `package[member]` identity as imported layers.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AssetBytes {
    /// Canonical resolved identity, suitable for host cache keys.
    pub identifier: String,
    /// Complete immutable bytes. Cloning this result shares this allocation.
    pub bytes: EncodedBytes,
    /// Transport/package provenance of these bytes.
    pub source: AssetByteSource,
    /// Layer relative to which the authored asset was resolved, if supplied.
    pub anchor: Option<LayerId>,
}

/// Explicit allocation limits for resource and nonresident archive transport.
///
/// Build it as a struct literal; it has no default, so a literal names
/// every field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetReadLimits {
    /// Maximum returned resource bytes, checked before returning a shared package view.
    pub bytes: u64,
    /// Maximum archive bytes when an explicit package is not already resident.
    /// Resident source snapshots need no transport allocation and bypass this limit.
    pub package_bytes: u64,
}

impl<B: Storage> StageDocument<B> {
    /// Qualifies an asset path in the resident USDZ that authored it,
    /// without reading payloads or consulting host storage. A file-relative
    /// path stays in the archive. Search paths check beside the authoring
    /// layer and beside its archive's root layer. A bare UDIM pattern
    /// follows its first packaged tile.
    ///
    /// Spec: AOUSD Core §9.4 and §9.7; OpenUSD's `UsdShadeUdimUtils`.
    #[must_use]
    pub fn anchor_package_asset_path(&self, asset: &str, anchor: LayerId) -> Option<String> {
        if asset.is_empty() || asset.starts_with(['/', '`']) || asset.contains(':') {
            return None;
        }
        let package = self.catalog.source(anchor)?.package?;
        let archive = self.catalog.package_bytes(package)?;
        let asset = asset.replace('\\', "/");
        // A dot-prefixed name still needs a member or tile lookup.
        // Only path navigation can be anchored without one.
        if has_navigation(&asset) {
            let identifier = self.layer_locations().anchor_asset_path(&asset, anchor)?;
            return Some(match identifier.strip_prefix("./") {
                Some(path) => String::from(path),
                None => identifier,
            });
        }
        let qualify = |path: &str| {
            let member = self
                .catalog
                .package_member(archive, path, anchor, package)
                .ok()??;
            let outer = self.catalog.package_identifier(package);
            Some(alloc::format!("{outer}[{member}]"))
        };
        let Some(pattern) = UdimPattern::parse(&asset) else {
            return qualify(&asset);
        };
        for tile in UdimTile::all() {
            if let Some(identifier) = qualify(&pattern.tile_path(tile)) {
                return udim::Spelled::split(&identifier, tile, pattern.suffix())
                    .map(|spelling| spelling.tile_text(UdimPattern::MARKER));
            }
        }
        None
    }

    /// Resolves and reads arbitrary bytes relative to their authoring layer.
    ///
    /// Uses resident USDZ snapshots before host transport. Explicit `./` or `../`
    /// package paths never fall through to external storage; search paths try the
    /// authoring member, package root, then the outer resolver. Explicit
    /// `package.usdz[member]` identifiers support nested archives.
    /// Unknown/anonymous anchors fail rather than silently resolve elsewhere.
    /// No layers are imported and no bindings or dirty generations are changed.
    /// AOUSD Core §9.4, §9.7; OpenUSD `ArResolver::OpenAsset` and package resolution.
    pub fn read_asset_bytes(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
    ) -> Result<AssetBytes, IoError> {
        read(
            &mut self.storage,
            &mut self.catalog,
            asset,
            anchor,
            None,
            self.package_limits,
        )
    }
    /// Resolves opaque bytes with limits checked before payload allocation.
    /// Loose resources require `Storage::read_bounded`; resident package members
    /// check their existing slice length before returning a shared view.
    /// Nonresident explicit packages also obey `limits.package_bytes`.
    /// No unbounded fallback occurs. AOUSD Core §9.4, §9.7.
    pub fn read_asset_bytes_bounded(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
        limits: AssetReadLimits,
    ) -> Result<AssetBytes, IoError> {
        read(
            &mut self.storage,
            &mut self.catalog,
            asset,
            anchor,
            Some(limits),
            self.package_limits,
        )
    }
}

impl<B: Storage> PreparedReload<'_, B> {
    /// Resolves arbitrary bytes using the candidate's source provenance.
    ///
    /// In particular, USDZ reads see the candidate archive, not the previously
    /// published package. Retain the returned bytes for the renderer publication;
    /// commit never rereads them. Loose external assets are read at call time.
    pub fn read_asset_bytes(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
    ) -> Result<AssetBytes, IoError> {
        read(
            &mut self.document.storage,
            &mut self.catalog,
            asset,
            anchor,
            None,
            self.document.package_limits,
        )
    }
    /// Resolves opaque bytes with limits checked before payload allocation.
    /// Loose resources require `Storage::read_bounded`; resident package members
    /// check their existing slice length before returning a shared view.
    /// Nonresident explicit packages also obey `limits.package_bytes`.
    /// No unbounded fallback occurs. AOUSD Core §9.4, §9.7.
    pub fn read_asset_bytes_bounded(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
        limits: AssetReadLimits,
    ) -> Result<AssetBytes, IoError> {
        read(
            &mut self.document.storage,
            &mut self.catalog,
            asset,
            anchor,
            Some(limits),
            self.document.package_limits,
        )
    }
}

/// Same member selection as layer import, without importing or allocating layer IDs.
impl Catalog {
    /// Describe a package-relative path the package could not anchor.
    /// Keep the rejected path in package syntax for diagnostics only.
    /// AOUSD Core §9.4 and §9.7 keep file-relative paths in their package.
    pub(super) fn rejected_package_path(&self, anchor: LayerId, asset: &str) -> Option<String> {
        let path = asset.replace('\\', "/");
        if !package_relative(&path) {
            return None;
        }
        let source = self.source(anchor)?;
        let package = source.package?;
        let authoring = if anchor == package {
            String::from(self.package_root(package)?)
        } else {
            package_member_path(&source.identifier)?
        };
        if PackagePath::anchor_member(&path, &authoring).is_some()
            || PackagePath::parse(&path, 32).is_err()
        {
            return None;
        }
        let authoring = PackagePath::parse(&authoring, 32).ok()?;
        let attempt = authoring.leaf().rsplit_once('/').map_or_else(
            || path.clone(),
            |(directory, _)| alloc::format!("{directory}/{path}"),
        );
        let mut levels = alloc::vec![String::from(authoring.outer())];
        levels.extend_from_slice(authoring.members());
        *levels.last_mut()? = attempt;
        Some(PackagePath::join(self.package_identifier(package), &levels))
    }

    pub(super) fn package_member(
        &self,
        archive: &PackageSnapshot,
        asset: &str,
        anchor: LayerId,
        package: LayerId,
    ) -> Result<Option<String>, IoError> {
        let authoring = if anchor == package {
            String::from(self.package_root(package).expect("package root"))
        } else {
            package_member_path(&self.source(anchor).expect("package source").identifier)
                .expect("package source")
        };
        let root = archive.containing_root(&authoring).ok_or_else(|| {
            IoError::new(
                IoErrorKind::Rejected,
                "package anchor has no containing default layer",
            )
        })?;
        let path = asset.replace('\\', "/");
        let mut valid = false;
        for anchor in core::iter::once(authoring.as_str())
            .chain((!package_relative(&path)).then_some(root.as_str()))
        {
            if let Some(member) = PackagePath::anchor_member(&path, anchor) {
                valid = true;
                if archive.member(&member).is_ok() {
                    return Ok(Some(member));
                }
            }
        }
        if !valid {
            PackagePath::parse(&path, 32)
                .map_err(|reason| IoError::new(IoErrorKind::Rejected, reason))?;
            return Err(IoError::new(IoErrorKind::PackageEscape, PACKAGE_ESCAPE));
        }
        Ok(None)
    }
}

pub(super) const PACKAGE_ESCAPE: &str = "asset path escapes its containing package";

/// Package-local navigation must be recognized before normalization can
/// turn it into a bare search path (AOUSD Core §9.4 and §9.7).
pub(super) fn package_relative(path: &str) -> bool {
    path.starts_with('.') || has_navigation(path)
}

fn has_navigation(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|part| matches!(part, "." | ".."))
}

pub(super) fn read<B: Storage>(
    storage: &mut B,
    catalog: &mut Catalog,
    asset: &str,
    anchor: Option<LayerId>,
    limits: Option<AssetReadLimits>,
    package_limits: PackageLimits,
) -> Result<AssetBytes, IoError> {
    let source = anchor
        .map(|id| {
            catalog.source(id).ok_or_else(|| {
                IoError::new(
                    IoErrorKind::MissingLayer,
                    "asset anchor has no source identifier",
                )
            })
        })
        .transpose()?;
    let package = source.and_then(|s| s.package);
    let outer_anchor = package
        .map(|id| catalog.package_identifier(id))
        .or_else(|| source.map(|s| &*s.identifier))
        .map(ToString::to_string);
    if let Some(package) = package
        && !asset.starts_with('/')
        && !asset.contains(':')
    {
        catalog.cache_work.index_hits += 1;
        let archive = catalog.package_bytes(package).expect("package bytes");
        if let Some(member) =
            catalog.package_member(archive, asset, anchor.expect("package anchor"), package)?
        {
            return package_entry(
                archive,
                catalog.package_identifier(package),
                &member,
                anchor,
                limits,
            );
        }
        if package_relative(asset) {
            return Err(IoError::new(
                IoErrorKind::NotFound,
                alloc::format!("missing package-relative asset {asset}"),
            ));
        }
    }
    let path = PackagePath::parse(asset, 32)
        .map_err(|reason| IoError::new(IoErrorKind::Rejected, reason))?;
    let identifier = storage
        .identify(path.outer(), outer_anchor.as_deref())
        .map_err(|e| e.at(path.outer()))?;
    if let Some((first, rest)) = path.members().split_first() {
        let member = PackagePath::join(first, rest);
        let resident = catalog
            .ids
            .get(identifier.as_str())
            .and_then(|id| catalog.package_bytes(*id))
            .cloned();
        let archive = match resident {
            Some(archive) => {
                catalog.cache_work.index_hits += 1;
                archive
            }
            None => {
                let bytes = match limits {
                    Some(limits) => {
                        storage.read_encoded_bounded(&identifier, limits.package_bytes)?
                    }
                    None => storage
                        .read_encoded(&identifier)
                        .map_err(|e| e.at(&identifier))?,
                };
                let archive =
                    Arc::new(PackageSnapshot::new(bytes, package_limits).map_err(package_error)?);
                catalog.cache_work.opens += 1;
                catalog.cache_work.index_parses += archive.stats().index_parses;
                archive
            }
        };
        return package_entry(&archive, &identifier, &member, anchor, limits);
    }
    let bytes = match limits {
        Some(limits) => storage.read_encoded_bounded(&identifier, limits.bytes)?,
        None => storage
            .read_encoded(&identifier)
            .map_err(|e| e.at(&identifier))?,
    };
    Ok(AssetBytes {
        bytes,
        identifier,
        source: AssetByteSource::Storage,
        anchor,
    })
}

pub(super) fn package_entry(
    archive: &PackageSnapshot,
    package: &str,
    member: &str,
    anchor: Option<LayerId>,
    limits: Option<AssetReadLimits>,
) -> Result<AssetBytes, IoError> {
    let selected = archive.member(member).map_err(package_error)?;
    if limits.is_some_and(|limits| selected.bytes.len() as u64 > limits.bytes) {
        return Err(IoError::new(
            IoErrorKind::LimitExceeded,
            "resource exceeds encoded byte budget",
        ));
    }
    Ok(AssetBytes {
        identifier: alloc::format!("{package}[{}]", selected.path),
        bytes: selected.bytes,
        source: AssetByteSource::PackageMember {
            package: package.into(),
            member: selected.path,
        },
        anchor,
    })
}

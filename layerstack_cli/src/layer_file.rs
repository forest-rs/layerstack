// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Detached layer I/O for commands operating on authored opinions.

use std::{collections::BTreeMap, path::Path};

use layerstack::{
    InMemoryStore, Layer, LayerId, NoAssets,
    asset::{FormatArgs, PackagePath, create_identifier},
    encoded_bytes::EncodedBytes,
};
use layerstack_io::{
    Filesystem, Storage,
    usda::{read_usda, save::save_usda},
    usdc::{read_usdc, save_usdc},
    usdz::{
        UsdzError,
        snapshot::{PackageLimits, PackageSnapshot},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Usda,
    Usdc,
}

impl Format {
    pub(super) fn from_path(path: &Path) -> Result<Self, String> {
        match path.extension().and_then(|ext| ext.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("usda") => Ok(Self::Usda),
            Some(ext) if ext.eq_ignore_ascii_case("usdc") || ext.eq_ignore_ascii_case("usd") => {
                Ok(Self::Usdc)
            }
            _ => Err(format!(
                "{}: expected a .usd, .usda or .usdc output path",
                path.display()
            )),
        }
    }

    pub(super) fn encode(self, layer: &Layer, store: &InMemoryStore) -> Result<Vec<u8>, String> {
        match self {
            Self::Usda => save_usda(layer, store.tokens(), store.paths())
                .map(String::into_bytes)
                .map_err(|e| format!("writing USDA: {e}")),
            Self::Usdc => save_usdc(layer, store.tokens(), store.paths())
                .map_err(|e| format!("writing USDC: {e}")),
        }
    }
}

pub(super) fn write(path: &str, bytes: &[u8]) -> Result<(), String> {
    Filesystem::new(".", [])
        .and_then(|mut fs| fs.write(path, bytes))
        .map_err(|e| format!("writing {path}: {e}"))
}

pub(super) fn utf8_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("{}: USD identifiers require UTF-8 paths", path.display()))
}

pub(super) struct Sources {
    fs: Filesystem,
    packages: BTreeMap<String, PackageSnapshot>,
}

impl Sources {
    pub(super) fn new() -> Result<Self, String> {
        Ok(Self {
            fs: Filesystem::new(".", []).map_err(|e| e.to_string())?,
            packages: BTreeMap::new(),
        })
    }

    fn package(&mut self, file: &str) -> Result<&PackageSnapshot, String> {
        use std::collections::btree_map::Entry;

        Ok(match self.packages.entry(file.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let bytes = self
                    .fs
                    .read_encoded(file)
                    .map_err(|e| format!("{file}: {e}"))?;
                let package = PackageSnapshot::new(bytes, PackageLimits::default())
                    .map_err(|e| format!("{file}: {e}"))?;
                entry.insert(package)
            }
        })
    }

    /// Resolve a loose file or an entry relative to the authoring layer.
    /// Package roots are represented by their selected physical layer.
    pub(super) fn identify(&mut self, asset: &str, anchor: Option<&str>) -> Result<String, String> {
        let path = parse_path(asset)?;
        let anchor = anchor.map(parse_path).transpose()?;
        if let Some(anchor) = &anchor
            && let Some(member) = self.package_location(asset, anchor)?
        {
            return Ok(member);
        }

        let file = self
            .fs
            .identify(path.outer(), anchor.as_ref().map(PackagePath::outer))
            .map_err(|e| format!("{asset}: {e}"))?;
        if path.members().is_empty()
            && !Path::new(&file)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("usdz"))
        {
            return Ok(file);
        }
        let package = self.package(&file)?;
        let member = if let Some((first, rest)) = path.members().split_first() {
            PackagePath::join(first, rest)
        } else {
            package
                .root_member()
                .ok_or_else(|| format!("{file}: no default layer"))?
                .to_owned()
        };
        let selected = package
            .layer(&member)
            .map_err(|e| format!("{file}[{member}]: {e}"))?;
        Ok(format!("{file}[{}]", selected.path))
    }

    /// Find an asset beside the authoring member or the containing package's
    /// default layer (AOUSD Core §9.7). A missing search path may fall back to
    /// the filesystem. An explicitly relative member remains inside its package.
    fn package_location(
        &mut self,
        asset: &str,
        anchor: &PackagePath,
    ) -> Result<Option<String>, String> {
        let Some((first, rest)) = anchor.members().split_first() else {
            return Ok(None);
        };
        let path = parse_path(asset)?;
        if Path::new(path.outer()).is_absolute() || path.outer().contains(':') {
            return Ok(None);
        }
        let authoring = PackagePath::join(first, rest);
        let file = anchor.outer();
        let package = self.package(file)?;
        let relative = asset.starts_with("./") || asset.starts_with("../");
        let beside = PackagePath::anchor_member(asset, &authoring);
        let fallback = (!relative)
            .then(|| package.containing_root(&authoring))
            .flatten()
            .and_then(|root| PackagePath::anchor_member(asset, &root));
        for member in [beside, fallback].into_iter().flatten() {
            match package.layer(&member) {
                Ok(found) => return Ok(Some(format!("{file}[{}]", found.path))),
                Err(UsdzError::MissingMember { .. }) if !relative => {}
                Err(error) => return Err(format!("{file}[{member}]: {error}")),
            }
        }
        if relative {
            return Err(format!(
                "{file}[{authoring}]: invalid relative member {asset}"
            ));
        }
        Ok(None)
    }

    pub(super) fn read(
        &mut self,
        identifier: &str,
        id: LayerId,
        store: &InMemoryStore,
    ) -> Result<Layer, String> {
        let path = parse_path(identifier)?;
        let bytes = if let Some((first, rest)) = path.members().split_first() {
            self.package(path.outer())?
                .layer(&PackagePath::join(first, rest))
                .map_err(|e| format!("{identifier}: {e}"))?
                .bytes
        } else {
            self.fs
                .read_encoded(identifier)
                .map_err(|e| format!("{identifier}: {e}"))?
        };
        read_layer(bytes, identifier, id, store)
    }

    /// Preserve the target of a relative authored asset when moving a layer.
    /// Search paths remain search paths unless their anchored target exists.
    pub(super) fn anchor(&mut self, asset: &str, location: &str) -> Option<String> {
        let bare = FormatArgs::strip(asset);
        if !bare.starts_with("./")
            && !bare.starts_with("../")
            && !bare.starts_with('`')
            && let Ok(location) = parse_path(location)
            && let Ok(Some(resolved)) = self.package_location(bare, &location)
        {
            return Some(resolved + &asset[bare.len()..]);
        }
        create_identifier(asset, location, |candidate| {
            if candidate.contains('[') {
                let Ok(path) = parse_path(candidate) else {
                    return false;
                };
                let Some((first, rest)) = path.members().split_first() else {
                    return false;
                };
                self.package(path.outer())
                    .is_ok_and(|package| package.member(&PackagePath::join(first, rest)).is_ok())
            } else {
                self.fs.exists(candidate).unwrap_or(false)
            }
        })
    }
}

fn parse_path(identifier: &str) -> Result<PackagePath, String> {
    PackagePath::parse(identifier, 32).map_err(|e| format!("{identifier}: {e}"))
}

fn read_layer(
    bytes: EncodedBytes,
    label: &str,
    id: LayerId,
    store: &InMemoryStore,
) -> Result<Layer, String> {
    if bytes.starts_with(b"PXR-USDC") {
        let read = read_usdc(&bytes, id, store.tokens(), store.paths(), &mut NoAssets)
            .map_err(|e| format!("{label}: {e}"))?;
        if let Some(diag) = read.diagnostics.first() {
            return Err(format!("{label}: {diag}"));
        }
        return Ok(read.layer);
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| format!("{label}: {e}"))?;
    let read = read_usda(text, id, store.tokens(), store.paths(), &mut NoAssets);
    if read.has_errors() || read.is_rejected() {
        let detail = read.diagnostics().next().map_or_else(
            || String::from("rejected USDA layer"),
            |diagnostic| diagnostic.to_string(),
        );
        return Err(format!("{label}: {detail}"));
    }
    Ok(read.emitted.layer)
}

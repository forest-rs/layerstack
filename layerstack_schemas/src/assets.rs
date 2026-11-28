// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Owned asset values and their authoring anchors; hosts own lookup and loading.
use crate::Scene;
use crate::diagnostic::{Describe, Names, with_store};
use alloc::string::{String, ToString};
use layerstack::Time;
use layerstack::{AssetResolver, PropertyKind, PropertyPath, Provenance, Value};

/// A composed asset spelling with its winning authored source. IDs belong to
/// the originating store; retain the resolver's layer-location mapping too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetReference {
    /// The composed asset path, before host resolution: an expression
    /// authored in its place is evaluated with the expression variables
    /// of the layer stack that authors it, and is kept as authored when it
    /// evaluates to no path (OpenUSD's `SdfAssetPath::GetAssetPath`). The
    /// authored text stays in the source layer `source` names.
    pub asset_path: String,
    /// Winning authored source, or None for a schema fallback.
    pub source: Option<Provenance>,
}
/// An asset identifier anchored by the host's resolver, without loading it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnchoredAsset {
    /// Original spelling, retained for diagnostics.
    pub asset_path: String,
    /// Host-created identifier. This does not prove that an asset exists or
    /// identify a decoded texture/profile or GPU resource.
    pub identifier: String,
    /// Winning authored source, when present.
    pub source: Option<Provenance>,
}
/// Why an attribute cannot be read as an asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetReadError {
    /// No authored or schema attribute exists at this identity.
    MissingAttribute(PropertyPath),
    /// A selected authored value is not an asset.
    InvalidValue(PropertyPath),
}
impl AssetReadError {
    /// The error in words, the attribute written as its path with `store`,
    /// the store the stage was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(
        &'a self,
        store: &'a dyn layerstack::LayerStore,
    ) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}
impl Describe for AssetReadError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("cannot read the asset: ")?;
        match self {
            Self::MissingAttribute(property) => {
                write!(f, "no attribute is at {}", names.property(*property))
            }
            Self::InvalidValue(property) => write!(
                f,
                "the value of {} is not an asset",
                names.property(*property)
            ),
        }
    }
}
impl core::fmt::Display for AssetReadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for AssetReadError {}
/// Why a captured asset cannot be anchored without guessing host context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetAnchorError {
    /// An empty asset path does not request a resource.
    EmptyPath,
    /// The path is still a variable expression: the stage evaluates asset
    /// path expressions as it composes, and this one evaluated to an empty
    /// string or to no value, or failed to evaluate (a
    /// `VariableExpressionError` composition error says why). OpenUSD
    /// resolves such a path to nothing.
    UnevaluatedExpression,
    /// Relative identifiers require a winning authored layer.
    MissingSource,
    /// The resolver could not create an identifier (for example, an unknown
    /// authoring-layer location or unsupported package syntax).
    CannotAnchor,
}
impl core::fmt::Display for AssetAnchorError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::EmptyPath => "cannot anchor the asset path: it is empty, so it names no asset",
            Self::UnevaluatedExpression => {
                "cannot anchor the asset path: it is a variable expression that evaluated to \
                 nothing (a `VariableExpressionError` composition error says why)"
            }
            Self::MissingSource => {
                "cannot anchor the asset path: it is relative, and no authored layer is known \
                 to anchor it to"
            }
            Self::CannotAnchor => {
                "cannot anchor the asset path: the resolver made no identifier for it"
            }
        })
    }
}
impl core::error::Error for AssetAnchorError {}
impl AssetReference {
    /// Captures an asset attribute and its winning source, independently of
    /// `StageOptions::with_provenance`. No connections are traced: pass a
    /// value-producing attribute, or use a light input's captured provider value.
    /// No value (including a default-time block) returns `None`; incompatible
    /// selected storage returns an explicit error. Default-time typed reads skip
    /// incompatible stronger opinions as `UsdAttribute::Get<SdfAssetPath>` does.
    /// AOUSD Core §9.4, §12.3, §13.3.2.4.
    pub fn read(
        scene: &Scene<'_>,
        property: PropertyPath,
        time: Time,
    ) -> Result<Option<Self>, AssetReadError> {
        let Some(attribute) = scene.attribute(property).filter(|attribute| {
            attribute
                .declaration()
                .is_none_or(|declared| declared.kind == PropertyKind::Attribute)
        }) else {
            return Err(AssetReadError::MissingAttribute(property));
        };
        if time == Time::Default {
            for value in attribute
                .opinions()
                .iter()
                .filter_map(|o| o.value().default_value())
            {
                if matches!(value, Value::Blocked) {
                    return Ok(None);
                }
                if matches!(value, Value::Asset(_)) {
                    break;
                }
            }
        }
        let resolved = attribute.read_with_provenance(time, |value| match value {
            Value::Asset(path) => Some(path.to_string()),
            _ => None,
        });
        if let Some(resolved) = resolved {
            return Ok(Some(Self {
                asset_path: resolved.value,
                source: resolved.provenance,
            }));
        }
        if attribute.get(time).is_some() {
            return Err(AssetReadError::InvalidValue(property));
        }
        Ok(None)
    }
    /// Captures already-resolved asset storage with source evidence. Returns
    /// None for other types; useful with owned input/provider values.
    #[must_use]
    pub fn from_value(value: &Value, source: Option<&Provenance>) -> Option<Self> {
        match value {
            Value::Asset(path) => Some(Self {
                asset_path: path.to_string(),
                source: source.cloned(),
            }),
            _ => None,
        }
    }
    /// Asks the host resolver to create an anchored identifier, retaining its
    /// authoring evidence. Search-path policy belongs to that resolver. Absolute
    /// paths and URIs without an authored source can be normalized directly.
    /// A path still an expression is reported explicitly
    /// ([`AssetAnchorError::UnevaluatedExpression`]); this operation performs no loading,
    /// decoding, color conversion or persistent resource allocation.
    /// AOUSD Core §9.2, §9.4–9.7.
    pub fn anchor(&self, resolver: &dyn AssetResolver) -> Result<AnchoredAsset, AssetAnchorError> {
        if self.asset_path.is_empty() {
            return Err(AssetAnchorError::EmptyPath);
        }
        if self.asset_path.starts_with('`') {
            return Err(AssetAnchorError::UnevaluatedExpression);
        }
        let identifier = if let Some(source) = &self.source {
            resolver.anchor_asset_path(&self.asset_path, source.layer)
        } else {
            // A source-free relative fallback cannot invent an authoring layer.
            let path = self.asset_path.replace('\\', "/");
            if !path.starts_with('/') && !path.contains(':') {
                return Err(AssetAnchorError::MissingSource);
            }
            layerstack::asset::anchor_asset_path(&path, "")
        }
        .ok_or(AssetAnchorError::CannotAnchor)?;
        Ok(AnchoredAsset {
            asset_path: self.asset_path.clone(),
            identifier,
            source: self.source.clone(),
        })
    }
}

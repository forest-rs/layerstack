// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An asset's default thumbnails, read and authored as OpenUSD's
//! `UsdMediaAssetPreviewsAPI` keeps them: the `defaultImage` asset of the
//! `assetInfo` dictionary entry `previews:thumbnails:default`.
//!
//! [`asset_default_previews`] reads them from a layer's default prim
//! without composing the rest of the asset, for asset browsers and pickers.

use crate::diagnostic::{Describe, Names, with_store};
use crate::{
    MetadataError, PrimView, Scene, SchemaEdit,
    assets::AssetReference,
    usd_media::{AssetPreviewsApi, AssetPreviewsApiEdit},
};
use alloc::{string::String, sync::Arc, vec::Vec};
use layerstack::{
    FieldValue, LayerId, LayerStore, OpinionValue, PathId, PopulationMask, Provenance, Stage,
    StageOptions, Value,
};

const ASSET_INFO: &str = "assetInfo";
const DEFAULT_THUMBNAILS: &str = "previews:thumbnails:default";
const DEFAULT_IMAGE: &str = "defaultImage";

/// A prim's default thumbnails.
///
/// OpenUSD: `UsdMediaAssetPreviewsAPI::Thumbnails`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Thumbnails {
    /// The `defaultImage` asset, with the layer whose `assetInfo` opinion
    /// authors it, to anchor it by ([`AssetReference::anchor`]).
    pub default_image: AssetReference,
}

impl AssetPreviewsApi<'_> {
    /// The prim's default thumbnails: the composed `assetInfo` entry
    /// `previews:thumbnails:default:defaultImage`, when the prim has the
    /// schema applied and the entry is an asset path (a `string` reads as
    /// none). The entry's source is the strongest opinion that authors it,
    /// so a weaker layer's thumbnail anchors at that layer.
    ///
    /// OpenUSD: `UsdMediaAssetPreviewsAPI::GetDefaultThumbnails`.
    #[doc(alias = "GetDefaultThumbnails")]
    #[must_use]
    pub fn default_thumbnails(&self) -> Option<Thumbnails> {
        let scene = self.scene();
        if !scene.has_api(self.path(), Self::SCHEMA, None) {
            return None;
        }
        let key_path = [DEFAULT_THUMBNAILS, DEFAULT_IMAGE].join(":");
        let Some(Value::Asset(path)) = self
            .metadata()
            .value_by_key(ASSET_INFO, &key_path)?
            .into_value()
        else {
            return None;
        };
        let source = self.prim().and_then(|prim| {
            prim.metadata_opinions(ASSET_INFO)
                .iter()
                .find_map(|opinion| {
                    let OpinionValue::Field(FieldValue::Value(dictionary)) = opinion.value() else {
                        return None;
                    };
                    crate::metadata::dictionary_entry(dictionary, &key_path)?;
                    Some(Provenance {
                        layer: opinion.layer(),
                        spec_path: opinion.spec_path(),
                        field: opinion.field(),
                    })
                })
        });
        Some(Thumbnails {
            default_image: AssetReference {
                asset_path: String::from(&*path),
                source,
            },
        })
    }
}

impl AssetPreviewsApiEdit {
    /// Authors `default_image` as the prim's default thumbnail: the edit
    /// target's `assetInfo` entry `previews:thumbnails:default` becomes the
    /// dictionary `{defaultImage: default_image}` as a whole, so a key a
    /// weaker layer authors beside it still composes in. The schema need not
    /// be applied, as in C++.
    ///
    /// OpenUSD: `UsdMediaAssetPreviewsAPI::SetDefaultThumbnails`.
    ///
    /// # Errors
    ///
    /// As [`crate::PrimEdit::write_metadata_by_key`]: no prim, or one that
    /// cannot be edited; nothing is authored.
    #[doc(alias = "SetDefaultThumbnails")]
    pub fn set_default_thumbnails(
        &self,
        edit: &mut SchemaEdit<'_>,
        default_image: &str,
    ) -> Result<&Self, MetadataError> {
        let thumbnails =
            Value::dictionary([(DEFAULT_IMAGE, Value::Asset(Arc::from(default_image)))]);
        self.write_metadata_by_key(edit, ASSET_INFO, DEFAULT_THUMBNAILS, thumbnails)?;
        Ok(self)
    }

    /// Erases the edit target's `previews:thumbnails:default` entry of
    /// `assetInfo`, so a weaker layer's thumbnail shows through; an
    /// `assetInfo` left empty is cleared.
    ///
    /// OpenUSD: `UsdMediaAssetPreviewsAPI::ClearDefaultThumbnails`.
    ///
    /// # Errors
    ///
    /// As [`Self::set_default_thumbnails`].
    #[doc(alias = "ClearDefaultThumbnails")]
    pub fn clear_default_thumbnails(
        &self,
        edit: &mut SchemaEdit<'_>,
    ) -> Result<&Self, MetadataError> {
        self.clear_metadata_by_key(edit, ASSET_INFO, DEFAULT_THUMBNAILS)?;
        Ok(self)
    }
}

/// A layer's default prim on a stage composed only that deep, from
/// [`asset_default_previews`].
#[derive(Debug)]
pub struct AssetDefaultPreviews {
    stage: Stage,
    prim: PathId,
}

impl AssetDefaultPreviews {
    /// The stage, masked to the default prim: its children, references
    /// and payloads below it are not composed. Its
    /// [`Stage::composition_errors`] are those of the default prim and its
    /// ancestors.
    #[must_use]
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// The layer's default prim.
    #[must_use]
    pub fn prim(&self) -> PathId {
        self.prim
    }

    /// The default prim's thumbnails ([`AssetPreviewsApi::default_thumbnails`]).
    #[must_use]
    pub fn default_thumbnails(&self, store: &dyn LayerStore) -> Option<Thumbnails> {
        let scene = Scene::new(&self.stage, store);
        AssetPreviewsApi::from_prim_unchecked(PrimView::new(scene, self.prim)).default_thumbnails()
    }
}

/// Why [`asset_default_previews`] found no default prim to read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetPreviewsError {
    /// The store holds no layer with this id.
    NoSuchLayer(LayerId),
    /// The layer authors no `defaultPrim`.
    NoDefaultPrim,
    /// The layer's `defaultPrim` names no prim path: it is empty, or not a
    /// prim path, absolute or relative to the pseudo-root, of identifiers
    /// (see [`layerstack::Layer::default_prim_path`]).
    InvalidDefaultPrim(String),
}

impl AssetPreviewsError {
    /// The error in words, the layer written with its identifier when
    /// `store` names it. `Display` writes the same with the layer's id.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}
impl Describe for AssetPreviewsError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("cannot read the default previews: ")?;
        match self {
            Self::NoSuchLayer(layer) => {
                write!(f, "the store holds no {}", names.layer(*layer))
            }
            Self::NoDefaultPrim => f.write_str("the layer authors no `defaultPrim`"),
            Self::InvalidDefaultPrim(text) => {
                write!(f, "the layer's `defaultPrim` `{text}` is not a prim path")
            }
        }
    }
}
impl core::fmt::Display for AssetPreviewsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for AssetPreviewsError {}

/// The default previews of the asset whose root layer is `layer`: its
/// default prim (`defaultPrim`, a prim path, absolute or relative to the
/// pseudo-root, as [`layerstack::Layer::default_prim_path`] reads it) on a
/// stage masked to `<defaultPrim>/__No_Such_Prim__`, so only the
/// default prim and its ancestors are populated, not the asset's contents.
/// A `defaultPrim` of `.` names the pseudo-root, whose previews populate
/// no prim and have no thumbnails.
///
/// The stage composes with `options`, the caller's executor, threads,
/// limits and variant fallbacks included, except that its population mask
/// is the one above. Its `schemas` must be built on `store`'s tokens, as
/// for any stage; without them no prim has the previews schema and there
/// are no thumbnails.
///
/// OpenUSD: `UsdMediaAssetPreviewsAPI::GetAssetDefaultPreviews`.
///
/// # Errors
///
/// Why there is no default prim to read: no such layer, no `defaultPrim`,
/// or one that names no prim path.
#[doc(alias = "GetAssetDefaultPreviews")]
pub fn asset_default_previews(
    store: &mut dyn LayerStore,
    layer: LayerId,
    options: StageOptions,
) -> Result<AssetDefaultPreviews, AssetPreviewsError> {
    let root = store
        .layer(layer)
        .ok_or(AssetPreviewsError::NoSuchLayer(layer))?;
    let name = root
        .default_prim()
        .ok_or(AssetPreviewsError::NoDefaultPrim)?;
    // OpenUSD: `SdfLayer::GetDefaultPrimAsPath`.
    let path = root.default_prim_path(store.tokens()).ok_or_else(|| {
        AssetPreviewsError::InvalidDefaultPrim(String::from(store.tokens().resolve(name)))
    })?;
    let no_such_prim = store.tokens().intern("__No_Such_Prim__");
    let mask = store.paths().intern(path.join(&[no_such_prim]));
    let prim = store.paths().intern(path);
    let stage = Stage::compose(
        store,
        layer,
        StageOptions {
            mask: Some(PopulationMask {
                include: Vec::from([mask]),
            }),
            ..options
        },
    );
    Ok(AssetDefaultPreviews { stage, prim })
}

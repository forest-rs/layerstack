// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A composed stage bound to the store it was composed from: the canonical
//! way to read a stage.

use alloc::{string::String, sync::Arc, vec::Vec};

use super::{Attribute, Prim, PrimPredicate, Property, Relationship, Stage};
use crate::{
    EditTarget, LayerHandle, LayerId, SpecPath, TypedArray, Value,
    doc::LayerStore,
    interner::{TokenId, TokenInterner},
    path::{PathError, PathId, PathInterner, PropertyPath, Segments},
};

/// A composed [`Stage`] bound to the [`LayerStore`] it was composed from.
///
/// Every query of a view takes paths as text (`"/World/Arm"`) or as ids,
/// and hands out handles ([`Prim`], [`Attribute`], [`Relationship`]) bound
/// to the same stage and store, so no call needs the store passed again. A
/// view borrows both and is `Copy`; make one wherever a stage and its store
/// are at hand ([`crate::LiveStage::view`], or `StageDocument::view` in
/// `layerstack_io`).
///
/// A path names nothing when the stage does not compose it, including when
/// its text is not a well-formed absolute path; queries then return
/// `None`. Looking a path up never interns it.
///
/// OpenUSD: a `UsdStage`, whose `GetPrimAtPath`, `GetAttributeAtPath`,
/// `GetRelationshipAtPath` and `Traverse` these mirror.
///
/// ```
/// use layerstack::{InMemoryStore, Layer, LayerId, PrimSpec, Stage, StageOptions};
///
/// let mut store = InMemoryStore::default();
/// let world = store.path("/World");
/// let mut layer = Layer::new(LayerId(1));
/// layer.insert_prim(world, PrimSpec::def());
/// store.insert_layer(layer);
/// let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
///
/// let view = stage.view(&store);
/// assert_eq!(view.prim("/World").map(|prim| prim.path()), Some(world));
/// assert!(view.prim("/Missing").is_none());
/// assert_eq!(view.traverse().count(), 1);
/// ```
#[derive(Clone, Copy)]
#[doc(alias = "UsdStage")]
pub struct StageView<'a> {
    stage: &'a Stage,
    store: &'a dyn LayerStore,
}

impl core::fmt::Debug for StageView<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StageView").finish_non_exhaustive()
    }
}

impl Stage {
    /// This stage bound to `store`, which holds the layers it was composed
    /// from (see [`StageView`]).
    ///
    /// # Panics
    ///
    /// When `store` does not hold the token and path interners the stage
    /// was composed with ([`Stage::store_identity`]): the stage's ids would
    /// name other names and paths there, so every answer read through it
    /// would be wrong. The check is of the interners, not the store: a
    /// store that shares both, such as an adapter over the store the stage
    /// was composed from, passes, and its layers are not checked. Every
    /// read that takes a store checks this, in every build, by comparing
    /// pointers; a few that return a `Result` or `Option` report a foreign
    /// store through it instead of panicking.
    #[must_use]
    #[track_caller]
    #[inline]
    pub fn view<'a>(&'a self, store: &'a dyn LayerStore) -> StageView<'a> {
        self.assert_store(store, "Stage::view");
        StageView { stage: self, store }
    }

    /// Panics, naming `method`, when `store` does not hold the token and
    /// path domains the stage was composed with.
    #[track_caller]
    #[inline]
    pub(crate) fn assert_store(&self, store: &dyn LayerStore, method: &str) {
        if let Some(identity) = self.store_identity()
            && !identity.is_of(store)
        {
            foreign_store(identity, store, method);
        }
    }
}

#[cold]
#[track_caller]
fn foreign_store(identity: &crate::StoreIdentity, store: &dyn LayerStore, method: &str) -> ! {
    panic!(
        "{method}: the store is not the one the stage was composed from ({})",
        identity.differing_domains(&store.identity())
    )
}

/// Keeps the argument traits closed: their implementations are the ones
/// listed with each trait, so a later release can add methods to them.
mod sealed {
    /// Implemented for the types the argument traits accept.
    #[expect(
        unnameable_types,
        reason = "a sealed trait is reachable through the bound only, so no other crate implements it"
    )]
    pub trait Sealed {}
    impl Sealed for crate::PathId {}
    impl Sealed for crate::TokenId {}
    impl Sealed for crate::PropertyPath {}
    impl Sealed for &str {}
    impl Sealed for &alloc::string::String {}

    /// The text of a [`super::NameArg`], for a query that also answers
    /// for names the store has not interned, such as a built-in metadata
    /// field's fallback.
    #[expect(
        unnameable_types,
        reason = "a sealed trait is reachable through the bound only, so no other crate implements it"
    )]
    pub trait NameText {
        /// The name as text.
        fn text<'a>(&'a self, tokens: &'a crate::TokenInterner) -> &'a str;
    }
    impl NameText for crate::TokenId {
        fn text<'a>(&'a self, tokens: &'a crate::TokenInterner) -> &'a str {
            tokens.resolve(*self)
        }
    }
    impl NameText for &str {
        fn text<'a>(&'a self, _: &'a crate::TokenInterner) -> &'a str {
            self
        }
    }
    impl NameText for &alloc::string::String {
        fn text<'a>(&'a self, _: &'a crate::TokenInterner) -> &'a str {
            self
        }
    }
}

/// A prim path given to a [`StageView`] query or an authoring operation:
/// text (`"/World/Arm"`) or an ID interned in the operation's store.
///
/// Implemented for `PathId`, `&str`, and `&String`.
pub trait PrimPathArg: sealed::Sealed {
    /// The interned path this names, if the store has interned it.
    fn prim_path(&self, paths: &PathInterner, tokens: &TokenInterner) -> Option<PathId>;

    /// The interned prim path this names. Authoring can intern a path before
    /// any prim exists there. A `PathId` must already belong to `paths`.
    ///
    /// # Errors
    ///
    /// Rejects invalid absolute prim path text before interning any segments
    /// (AOUSD Core §7.3.3 and §8.5).
    fn intern_prim_path(
        &self,
        paths: &PathInterner,
        tokens: &TokenInterner,
    ) -> Result<PathId, PathError>;
}

impl PrimPathArg for PathId {
    fn prim_path(&self, _: &PathInterner, _: &TokenInterner) -> Option<PathId> {
        Some(*self)
    }

    fn intern_prim_path(&self, _: &PathInterner, _: &TokenInterner) -> Result<PathId, PathError> {
        Ok(*self)
    }
}

impl PrimPathArg for &str {
    fn prim_path(&self, paths: &PathInterner, tokens: &TokenInterner) -> Option<PathId> {
        lookup_prim(self, paths, tokens)
    }

    fn intern_prim_path(
        &self,
        paths: &PathInterner,
        tokens: &TokenInterner,
    ) -> Result<PathId, PathError> {
        crate::path::intern_prim_path(self, paths, tokens)
    }
}

impl PrimPathArg for &String {
    fn prim_path(&self, paths: &PathInterner, tokens: &TokenInterner) -> Option<PathId> {
        lookup_prim(self, paths, tokens)
    }

    fn intern_prim_path(
        &self,
        paths: &PathInterner,
        tokens: &TokenInterner,
    ) -> Result<PathId, PathError> {
        self.as_str().intern_prim_path(paths, tokens)
    }
}

/// A name given to a handle query, such as a property name or a metadata
/// key: text (`"radius"`) or an interned token.
///
/// Looking text up never interns it; text the store has never interned
/// names nothing authored, so the query answers `None`, except that the
/// layer metadata reads still answer a built-in field's fallback
/// ([`Stage::layer_metadata`](crate::Stage::layer_metadata)).
///
/// The trait is sealed: these are its only implementations.
pub trait NameArg: sealed::Sealed + sealed::NameText {
    /// The interned token this names, if the store has interned it.
    fn token(&self, tokens: &TokenInterner) -> Option<TokenId>;
}

impl NameArg for TokenId {
    fn token(&self, _: &TokenInterner) -> Option<TokenId> {
        Some(*self)
    }
}

impl NameArg for &str {
    fn token(&self, tokens: &TokenInterner) -> Option<TokenId> {
        tokens.lookup(self)
    }
}

impl NameArg for &String {
    fn token(&self, tokens: &TokenInterner) -> Option<TokenId> {
        tokens.lookup(self)
    }
}

/// A property path given to a [`StageView`] query: text
/// (`"/World/Arm.points"`) or an interned property path.
///
/// The trait is sealed: these are its only implementations.
pub trait PropertyPathArg: sealed::Sealed {
    /// The property path this names, if the store has interned its parts.
    fn property_path(&self, paths: &PathInterner, tokens: &TokenInterner) -> Option<PropertyPath>;
}

impl PropertyPathArg for PropertyPath {
    fn property_path(&self, _: &PathInterner, _: &TokenInterner) -> Option<PropertyPath> {
        Some(*self)
    }
}

impl PropertyPathArg for &str {
    fn property_path(&self, paths: &PathInterner, tokens: &TokenInterner) -> Option<PropertyPath> {
        lookup_property(self, paths, tokens)
    }
}

impl PropertyPathArg for &String {
    fn property_path(&self, paths: &PathInterner, tokens: &TokenInterner) -> Option<PropertyPath> {
        lookup_property(self, paths, tokens)
    }
}

/// The interned absolute prim path `text`, without interning anything.
fn lookup_prim(text: &str, paths: &PathInterner, tokens: &TokenInterner) -> Option<PathId> {
    lookup_names(text.strip_prefix('/')?, paths, tokens)
}

/// Resolve the prim names after the leading slash. A defaultPrim may omit it.
fn lookup_names(rest: &str, paths: &PathInterner, tokens: &TokenInterner) -> Option<PathId> {
    let mut names = Segments::new();
    if !rest.is_empty() {
        for name in rest.split('/') {
            if name.is_empty() {
                return None;
            }
            names.push(tokens.lookup(name)?);
        }
    }
    paths.lookup_segments(&names)
}

/// The interned property path `text` (`/Prim.name`, the name possibly
/// namespaced with `:`), without interning anything.
fn lookup_property(
    text: &str,
    paths: &PathInterner,
    tokens: &TokenInterner,
) -> Option<PropertyPath> {
    let last_slash = text.rfind('/')?;
    let dot = last_slash + text[last_slash..].find('.')?;
    let prim = lookup_prim(&text[..dot.max(1)], paths, tokens)?;
    let name = &text[dot + 1..];
    if name.is_empty() {
        return None;
    }
    Some(PropertyPath::new(prim, tokens.lookup(name)?))
}

impl<'a> StageView<'a> {
    /// The composed stage.
    #[must_use]
    pub fn stage(self) -> &'a Stage {
        self.stage
    }

    /// The store the stage was composed from.
    #[must_use]
    pub fn store(self) -> &'a dyn LayerStore {
        self.store
    }

    /// A handle to a layer resident in the stage's store. The layer can be
    /// local, reached through an arc, or held for later use.
    pub fn layer(self, id: LayerId) -> Option<LayerHandle> {
        LayerHandle::new(self.store, id)
    }

    /// The stage's root layer, if resident.
    #[doc(alias = "UsdStage::GetRootLayer")]
    pub fn root_layer(self) -> Option<LayerHandle> {
        self.layer(self.stage.root_layer()?)
    }

    /// The stage's session layer, if configured and resident.
    #[doc(alias = "UsdStage::GetSessionLayer")]
    pub fn session_layer(self) -> Option<LayerHandle> {
        self.layer(self.stage.session_layer()?)
    }

    /// Resident local layers in strongest-to-weakest occurrence order,
    /// including the session stack. Muted layers and reference and payload
    /// stacks are outside this list.
    #[doc(alias = "UsdStage::GetLayerStack")]
    pub fn layer_stack(self) -> impl Iterator<Item = LayerHandle> + 'a {
        self.stage
            .layer_stack()
            .iter()
            .filter_map(move |&id| self.layer(id))
    }

    /// Selects a resident local layer for stage-space authoring, including
    /// the offset at which the stage reads it.
    /// Returns `None` if the handle is foreign or the layer is absent,
    /// muted, or reached only through composition arcs. To author through
    /// an arc, use [`Prim::edit_target_for_source`].
    ///
    /// Spec: AOUSD Core §10.3.1.1 and §12.3.2.1 (layer offsets).
    #[doc(alias = "UsdStage::GetEditTargetForLocalLayer")]
    pub fn edit_target_for_layer(self, layer: &LayerHandle) -> Option<EditTarget> {
        EditTarget::for_local_layer(self.stage, self.store, layer)
    }

    /// Selects an explicit variant branch in a resident local layer.
    /// This uses the layer's time domain, as OpenUSD's direct variant
    /// target does. To use an active variant's composed time offset, select
    /// its source through [`Prim::edit_target_for_source`].
    ///
    /// Returns `None` if the layer cannot be targeted locally or the path
    /// has no variant selection. The branch can be created by the edit.
    #[doc(alias = "UsdEditTarget::ForLocalDirectVariant")]
    pub fn edit_target_for_variant(
        self,
        layer: &LayerHandle,
        variant: &SpecPath,
    ) -> Option<EditTarget> {
        EditTarget::for_stage_variant(self.stage, self.store, layer, variant)
    }

    /// The pseudo-root, the parent of the stage's root prims.
    #[doc(alias = "UsdStage::GetPseudoRoot")]
    pub fn pseudo_root(self) -> Option<Prim<'a>> {
        self.prim("/")
    }

    /// The composed prim at `path`, active or not.
    ///
    /// `None` when the stage composes no prim there, and also when the text
    /// is not a well-formed absolute prim path (`"World"`, `"/World/"`):
    /// a lookup does not say which. To tell them apart, parse the text
    /// first ([`Path::parse_absolute`](crate::Path::parse_absolute), or
    /// [`InMemoryStore::try_path`](crate::InMemoryStore::try_path), which
    /// returns the [`PathError`]).
    #[doc(alias = "UsdStage::GetPrimAtPath")]
    #[inline]
    pub fn prim(self, path: impl PrimPathArg) -> Option<Prim<'a>> {
        let id = path.prim_path(self.store.paths(), self.store.tokens())?;
        self.stage.prim(id, self.store)
    }

    /// The composed attribute at `path` (`"/World/Arm.points"`).
    #[doc(alias = "UsdStage::GetAttributeAtPath")]
    #[inline]
    pub fn attribute(self, path: impl PropertyPathArg) -> Option<Attribute<'a>> {
        self.property(path)?.as_attribute()
    }

    /// The composed relationship at `path`.
    #[doc(alias = "UsdStage::GetRelationshipAtPath")]
    #[inline]
    pub fn relationship(self, path: impl PropertyPathArg) -> Option<Relationship<'a>> {
        self.property(path)?.as_relationship()
    }

    /// The composed attribute or relationship at `path`.
    #[doc(alias = "UsdStage::GetPropertyAtPath")]
    #[inline]
    pub fn property(self, path: impl PropertyPathArg) -> Option<Property<'a>> {
        let path = path.property_path(self.store.paths(), self.store.tokens())?;
        self.stage.property(path, self.store)
    }

    /// The composed prim the root layer's `defaultPrim` names (a root
    /// prim's name, or an absolute path).
    ///
    /// Spec: AOUSD Core §7.6.1 (`defaultPrim`).
    #[doc(alias = "UsdStage::GetDefaultPrim")]
    pub fn default_prim(self) -> Option<Prim<'a>> {
        let tokens = self.store.tokens();
        let token = self.store.layer(self.stage.root_layer()?)?.default_prim()?;
        let text = tokens.resolve(token);
        let paths = self.store.paths();
        let id = if !text.is_empty() && !text.contains('/') {
            paths.lookup_segments(&[token])
        } else {
            lookup_names(text.strip_prefix('/').unwrap_or(text), paths, tokens)
        }?;
        self.stage.prim(id, self.store)
    }

    /// The stage's prims in depth-first order, children in composed order,
    /// beneath the pseudo-root: active, loaded, defined and non-abstract prims, as
    /// OpenUSD's default traversal visits them.
    #[doc(alias = "UsdStage::Traverse")]
    pub fn traverse(self) -> impl Iterator<Item = Prim<'a>> + 'a {
        self.traverse_with(PrimPredicate::default())
    }

    /// The prims `predicate` admits, in depth-first order (children in
    /// composed order) beneath the pseudo-root; a prim it rejects is skipped with its descendants.
    #[doc(alias = "UsdStage::Traverse")]
    pub fn traverse_with(self, predicate: PrimPredicate) -> impl Iterator<Item = Prim<'a>> + 'a {
        let root = self.store.paths().lookup(&crate::Path::root());
        let (stage, store) = (self.stage, self.store);
        root.into_iter().flat_map(move |root| {
            stage
                .prim_range(root, store, predicate)
                .filter(move |path| *path != root)
                .filter_map(move |path| stage.prim(path, store))
        })
    }
}

/// A Rust value an attribute value converts to: the target of
/// [`Attribute::value`].
///
/// Conversion is strict, as OpenUSD's typed `UsdAttribute::Get<T>` is: a
/// value of another type does not convert (an `f32` attribute does not read
/// as `f64`). Which opinion is converted depends on the time, as in OpenUSD
/// 26.11: at [`Time::Default`](crate::Time::Default) a default that does
/// not convert is skipped for a weaker one (or the schema fallback) that
/// does, while at a time code the strongest source is selected first and a
/// value that does not convert reads as nothing. The
/// `layerstack_conformance` `typed_reads` oracle records both from a
/// program built against OpenUSD. To see the opinion a read skipped, use
/// [`Attribute::explain`],
/// which marks it incompatible.
///
/// Spec: AOUSD Core §6 (value types), §12.3 (value resolution).
pub trait FromValue: Sized {
    /// Converts `value`, or returns `None` when it is of another type.
    /// `tokens` resolves token values.
    fn from_value(value: &Value, tokens: &TokenInterner) -> Option<Self>;

    /// Converts every element of a nonempty native array, or returns `None`
    /// when they are of another type; `Vec<Self>` reads arrays with it.
    ///
    /// The default converts each element as [`Self::from_value`] converts a
    /// scalar. The library's element types copy the borrowed buffer instead,
    /// without making a [`Value`] per element.
    fn from_array(array: &TypedArray, tokens: &TokenInterner) -> Option<Vec<Self>> {
        // Sized up front: collecting an `Option` iterator would grow the
        // vector by reallocating, the element count being unknown to it.
        let mut out = Vec::with_capacity(array.len());
        for item in array.values() {
            out.push(Self::from_value(&item, tokens)?);
        }
        Some(out)
    }
}

macro_rules! scalar_from_value {
    ($($ty:ty => $variant:ident, $slice:ident),* $(,)?) => {$(
        impl FromValue for $ty {
            fn from_value(value: &Value, _: &TokenInterner) -> Option<Self> {
                match value {
                    Value::$variant(v) => Some(*v),
                    _ => None,
                }
            }

            fn from_array(array: &TypedArray, _: &TokenInterner) -> Option<Vec<Self>> {
                array.$slice().map(<[Self]>::to_vec)
            }
        }
    )*};
}

scalar_from_value! {
    bool => Bool, as_bool,
    u8 => UChar, as_uchar,
    i32 => Int, as_int,
    u32 => UInt, as_uint,
    i64 => Int64, as_int64,
    u64 => UInt64, as_uint64,
    f32 => Float, as_float,
    f64 => Double, as_double,
    [f32; 2] => Vec2f, as_vec2f,
    [f32; 3] => Vec3f, as_vec3f,
    [f32; 4] => Vec4f, as_vec4f,
    [f64; 2] => Vec2d, as_vec2d,
    [f64; 3] => Vec3d, as_vec3d,
    [f64; 4] => Vec4d, as_vec4d,
    [i32; 2] => Vec2i, as_vec2i,
    [i32; 3] => Vec3i, as_vec3i,
    [i32; 4] => Vec4i, as_vec4i,
}

impl FromValue for [f64; 16] {
    fn from_value(value: &Value, _: &TokenInterner) -> Option<Self> {
        match value {
            Value::Matrix4d(m) => Some(**m),
            _ => None,
        }
    }

    fn from_array(array: &TypedArray, _: &TokenInterner) -> Option<Vec<Self>> {
        array.as_matrix4d().map(<[Self]>::to_vec)
    }
}

/// A `string` value. Tokens and asset paths are other types: read them as
/// [`TokenId`] or with [`Attribute::get`].
impl FromValue for String {
    fn from_value(value: &Value, _: &TokenInterner) -> Option<Self> {
        match value {
            Value::String(text) => Some(Self::from(&**text)),
            _ => None,
        }
    }

    fn from_array(array: &TypedArray, _: &TokenInterner) -> Option<Vec<Self>> {
        Some(array.as_string()?.iter().map(Self::from).collect())
    }
}

/// A `token` value, as an id; resolve it with the store's tokens.
impl FromValue for TokenId {
    fn from_value(value: &Value, _: &TokenInterner) -> Option<Self> {
        match value {
            Value::Token(token) => Some(*token),
            _ => None,
        }
    }

    fn from_array(array: &TypedArray, _: &TokenInterner) -> Option<Vec<Self>> {
        array.as_token().map(<[Self]>::to_vec)
    }
}

/// An array of any element type that converts: a typed array or a
/// generic one, every element converting.
impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(value: &Value, tokens: &TokenInterner) -> Option<Self> {
        // Sized up front: collecting an `Option` iterator would grow the
        // vector by reallocating, the element count being unknown to it.
        let mut out = Self::new();
        match value {
            Value::Array(items) => {
                out.reserve_exact(items.len());
                for item in items {
                    out.push(T::from_value(item, tokens)?);
                }
            }
            // A retained array that does not decode converts to nothing,
            // not to an empty array; an empty array of any element type
            // converts, as a generic one does.
            Value::TypedArray(array) => {
                let array = array.try_materialize().ok()?;
                if !array.is_empty() {
                    return T::from_array(array, tokens);
                }
            }
            _ => return None,
        }
        Some(out)
    }
}

/// Shared text, as `string` values are held.
impl FromValue for Arc<str> {
    fn from_value(value: &Value, _: &TokenInterner) -> Option<Self> {
        match value {
            Value::String(text) => Some(text.clone()),
            _ => None,
        }
    }

    fn from_array(array: &TypedArray, _: &TokenInterner) -> Option<Vec<Self>> {
        Some(array.as_string()?.iter().map(Self::from).collect())
    }
}

#[cfg(test)]
mod tests {
    use alloc::{
        string::{String, ToString},
        sync::Arc,
        vec,
        vec::Vec,
    };

    use crate::{
        InMemoryStore, Layer, LayerId, LayerOffset, PrimSpec, PropertySpec, PropertyType, Stage,
        StageOptions, Time, TokenId, Value, spec_path::VariantSelectionSite,
    };

    fn double(value: f64) -> PropertySpec {
        PropertySpec::typed_attribute(PropertyType::parse("double").unwrap())
            .with_default(Value::Double(value))
    }

    /// `/World` (the default prim) with `/World/Arm` and `/World/Leg`,
    /// `/World.radius = 2.5`, `/World.name = "w"` and `/World.kind:tag =
    /// token "x"`.
    fn scene() -> (InMemoryStore, Stage) {
        let mut store = InMemoryStore::default();
        let (world, arm, leg) = (
            store.path("/World"),
            store.path("/World/Arm"),
            store.path("/World/Leg"),
        );
        let names = vec![store.tokens.intern("Arm"), store.tokens.intern("Leg")];
        let (radius, name, tag, x) = (
            store.tokens.intern("radius"),
            store.tokens.intern("name"),
            store.tokens.intern("kind:tag"),
            store.tokens.intern("x"),
        );
        let string = PropertyType::parse("string").unwrap();
        let token = PropertyType::parse("token").unwrap();
        let mut layer = Layer::new(LayerId(1));
        layer.set_default_prim(Some(store.tokens.intern("World")));
        layer.insert_prim(
            world,
            PrimSpec::def()
                .with_children(names)
                .with_property(radius, double(2.5))
                .with_property(
                    name,
                    PropertySpec::typed_attribute(string).with_default(Value::string("w")),
                )
                .with_property(
                    tag,
                    PropertySpec::typed_attribute(token).with_default(Value::Token(x)),
                ),
        );
        layer.insert_prim(arm, PrimSpec::def());
        layer.insert_prim(leg, PrimSpec::def());
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        (store, stage)
    }

    #[test]
    fn layer_handles_follow_residency_and_keep_store_affinity() {
        let root = LayerId(1);
        let session = LayerId(2);
        let sublayer = LayerId(3);
        let mut store = InMemoryStore::default();
        let mut layer = Layer::new(root);
        layer.sublayers.push(crate::SublayerEntry::with_offset(
            sublayer,
            LayerOffset {
                offset: 10.,
                scale: 2.,
            },
        ));
        store.insert_layer(layer);
        store.insert_layer(Layer::new(session));
        store.insert_layer(Layer::new(sublayer));
        store.set_layer_identifier(root, "root.usda");
        let stage = Stage::compose(
            &mut store,
            root,
            StageOptions {
                session_layer: Some(session),
                ..StageOptions::default()
            },
        );
        let view = stage.view(&store);
        let root_handle = view.root_layer().unwrap();
        let sublayer_handle = view.layer(sublayer).unwrap();
        assert_eq!(root_handle.id(), root);
        assert_eq!(root_handle.identifier(), Some("root.usda"));
        assert_eq!(view.session_layer().unwrap().id(), session);
        assert_eq!(
            view.layer_stack()
                .map(|layer| layer.id())
                .collect::<Vec<_>>(),
            [session, root, sublayer]
        );
        assert_eq!(
            view.edit_target_for_layer(&sublayer_handle)
                .unwrap()
                .map_to_spec_time(14.),
            2.
        );
        assert!(view.layer(LayerId(4)).is_none());

        let mut foreign = store.snapshot();
        let foreign_stage = Stage::compose(&mut foreign, root, StageOptions::default());
        let foreign_view = foreign_stage.view(&foreign);
        assert_ne!(foreign_view.root_layer().unwrap(), root_handle);
        assert!(root_handle.resolve(&foreign).is_none());
        assert!(foreign_view.edit_target_for_layer(&root_handle).is_none());

        let removed = store.remove_layer(sublayer).unwrap();
        assert!(sublayer_handle.resolve(&store).is_none());
        store.insert_layer(removed);
        assert!(sublayer_handle.resolve(&store).is_some());
    }

    #[test]
    fn paths_are_looked_up_without_interning() {
        let (store, stage) = scene();
        let view = stage.view(&store);
        let before = (store.paths.len(), store.tokens.len());
        assert!(view.prim("/World/Arm").is_some());
        assert!(view.pseudo_root().is_some());
        for missing in [
            "/World/Hand",
            "World",
            "",
            "//World",
            "/World/",
            "/Nowhere/Deep",
        ] {
            assert!(view.prim(missing).is_none(), "{missing:?}");
        }
        assert!(view.attribute("/World.radius").is_some());
        assert!(view.attribute("/World.kind:tag").is_some());
        for missing in [
            "/World.",
            "/World.missing",
            "/World/Arm.radius",
            ".radius",
            "/World",
        ] {
            assert!(view.attribute(missing).is_none(), "{missing:?}");
        }
        assert_eq!(
            (store.paths.len(), store.tokens.len()),
            before,
            "lookups intern nothing"
        );
    }

    #[test]
    fn traversal_and_default_prim() {
        let (store, stage) = scene();
        let view = stage.view(&store);
        let names: Vec<String> = view
            .traverse()
            .map(|prim| store.paths.display(prim.path(), &store.tokens))
            .collect();
        assert_eq!(names, ["/World", "/World/Arm", "/World/Leg"]);
        assert_eq!(
            view.default_prim().map(|prim| prim.path()),
            store
                .paths
                .lookup(&crate::Path::parse_absolute("/World", &store.tokens).unwrap())
        );
    }

    #[test]
    fn deep_text_and_default_paths_lookup_without_interning() {
        for prefix in ["", "/"] {
            let mut store = InMemoryStore::default();
            let mut layer = Layer::new(LayerId(1));
            let mut text = String::new();
            for _ in 0..17 {
                text.push_str("/P");
                layer.insert_prim(store.path(&text), PrimSpec::def());
            }
            let name = alloc::format!("{prefix}{}", &text[1..]);
            layer.set_default_prim(Some(store.tokens().intern(name)));
            store.insert_layer(layer);
            let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
            let view = stage.view(&store);
            let before = (store.paths.len(), store.tokens.len());
            let path = view.prim(&text).unwrap().path();
            assert_eq!(view.default_prim().unwrap().path(), path);
            text.push_str("/P");
            assert!(view.prim(&text).is_none());
            assert_eq!((store.paths.len(), store.tokens.len()), before);
        }
    }

    #[test]
    fn values_convert_strictly() {
        let (store, stage) = scene();
        let view = stage.view(&store);
        let radius = view.attribute("/World.radius").unwrap();
        assert_eq!(radius.value::<f64>(Time::Default), Some(2.5));
        assert_eq!(radius.value::<f32>(Time::Default), None);
        assert_eq!(radius.value::<String>(Time::Default), None);
        let name = view.attribute("/World.name").unwrap();
        assert_eq!(name.value::<String>(Time::Default).as_deref(), Some("w"));
        assert_eq!(name.value::<TokenId>(Time::Default), None);
        let tag = view.attribute("/World.kind:tag").unwrap();
        let token = tag.value::<TokenId>(Time::Default).unwrap();
        assert_eq!(store.tokens.resolve(token), "x");
    }

    /// The schema's declaration wins over an authored one, as in OpenUSD;
    /// without a schema, the strongest type and the weakest variability.
    #[test]
    fn attribute_types_and_variability() {
        use crate::{PropertyDefinition, SchemaDefinition, SchemaRegistry, Variability};
        let (store, stage) = scene();
        let view = stage.view(&store);
        let radius = view.attribute("/World.radius").unwrap();
        assert_eq!(radius.type_name(), Some("double"));
        assert_eq!(radius.variability(), Variability::Varying);
        assert_eq!(
            view.attribute("/World.name").unwrap().type_name(),
            Some("string")
        );

        let mut store = InMemoryStore::default();
        let (shape, size, rank) = (
            store.tokens.intern("Shape"),
            store.tokens.intern("size"),
            store.tokens.intern("rank"),
        );
        let world = store.path("/World");
        let mut builder = SchemaRegistry::builder();
        builder.register(
            SchemaDefinition::typed(shape).with_property(
                PropertyDefinition::attribute(size)
                    .with_type(PropertyType::parse("float").unwrap())
                    .uniform(),
            ),
        );
        let options = StageOptions {
            schemas: Some(Arc::new(builder.build(&store.tokens))),
            ..StageOptions::default()
        };
        let mut top = Layer::new(LayerId(1));
        top.sublayers_mut()
            .push(crate::SublayerEntry::new(LayerId(2)));
        let mut uniform_rank = PropertySpec::typed_attribute(PropertyType::parse("int").unwrap());
        uniform_rank.variability = Variability::Uniform;
        top.insert_prim(
            world,
            PrimSpec::def()
                .with_type_name(shape)
                .with_property(size, double(1.0))
                .with_property(
                    rank,
                    PropertySpec::typed_attribute(PropertyType::parse("int").unwrap()),
                ),
        );
        let mut weaker = Layer::new(LayerId(2));
        weaker.insert_prim(world, PrimSpec::over().with_property(rank, uniform_rank));
        store.insert_layer(top);
        store.insert_layer(weaker);
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let view = stage.view(&store);
        let size = view.attribute("/World.size").unwrap();
        assert_eq!(size.type_name(), Some("float"), "the schema's type");
        assert_eq!(size.variability(), Variability::Uniform);
        let rank = view.attribute("/World.rank").unwrap();
        assert_eq!(rank.type_name(), Some("int"));
        assert_eq!(
            rank.variability(),
            Variability::Uniform,
            "the weakest opinion's"
        );
    }

    #[test]
    fn arrays_convert_element_by_element() {
        let tokens = crate::TokenInterner::default();
        let ints = Value::Array(vec![Value::Int(1), Value::Int(2)]);
        assert_eq!(
            super::FromValue::from_value(&ints, &tokens),
            Some(vec![1_i32, 2])
        );
        assert_eq!(
            <Vec<i64> as super::FromValue>::from_value(&ints, &tokens),
            None,
            "an array of another element type does not convert"
        );
    }

    /// Native arrays read as the vectors their generic forms read as.
    #[test]
    fn native_arrays_convert_as_generic_ones() {
        use super::FromValue;
        let tokens = crate::TokenInterner::default();
        let ids = vec![tokens.intern("a"), tokens.intern("b")];
        let native = Value::from(ids.clone());
        let generic = Value::Array(ids.iter().copied().map(Value::Token).collect());
        for value in [&native, &generic] {
            assert_eq!(
                Vec::<TokenId>::from_value(value, &tokens),
                Some(ids.clone())
            );
            assert_eq!(Vec::<String>::from_value(value, &tokens), None);
        }
        let texts: crate::StringArray = ["x", "", "y z"].into_iter().collect();
        let native = Value::from(texts.clone());
        let generic = Value::Array(texts.iter().map(Value::string).collect());
        for value in [&native, &generic] {
            assert_eq!(
                Vec::<String>::from_value(value, &tokens),
                Some(vec!["x".to_string(), String::new(), "y z".to_string()])
            );
            assert_eq!(
                Vec::<Arc<str>>::from_value(value, &tokens)
                    .unwrap()
                    .iter()
                    .map(|text| &**text)
                    .collect::<Vec<_>>(),
                ["x", "", "y z"]
            );
            assert_eq!(Vec::<TokenId>::from_value(value, &tokens), None);
        }
        let floats = Value::from(vec![1.5_f32, -0.0]);
        assert_eq!(
            Vec::<f32>::from_value(&floats, &tokens),
            Some(vec![1.5, -0.0])
        );
        assert_eq!(Vec::<f64>::from_value(&floats, &tokens), None);
        // An empty array converts whatever its element type, as a generic one.
        let empty = Value::from(Vec::<f32>::new());
        assert_eq!(
            Vec::<TokenId>::from_value(&empty, &tokens),
            Some(Vec::new())
        );
    }

    /// A retained array converts as the array it decodes to, and one that
    /// does not decode converts to nothing, not to an empty vector.
    #[test]
    fn retained_arrays_convert_as_they_decode() {
        use super::FromValue;
        use crate::{ArrayReadError, DeferredArraySource, TypedArray};

        #[derive(Debug)]
        struct Retained(Result<TypedArray, ArrayReadError>);
        impl DeferredArraySource for Retained {
            fn materialize(&self) -> Result<&TypedArray, &ArrayReadError> {
                self.0.as_ref()
            }
            fn element_kind(&self) -> Value {
                Value::Float(0.0)
            }
        }
        let retained = |array| Value::TypedArray(TypedArray::Deferred(Arc::new(Retained(array))));
        let tokens = crate::TokenInterner::default();
        let floats = retained(Ok(TypedArray::Float(Arc::new(vec![1.5]))));
        assert_eq!(Vec::<f32>::from_value(&floats, &tokens), Some(vec![1.5]));
        assert_eq!(Vec::<TokenId>::from_value(&floats, &tokens), None);
        let empty = retained(Ok(TypedArray::Float(Arc::default())));
        assert_eq!(
            Vec::<TokenId>::from_value(&empty, &tokens),
            Some(Vec::new())
        );
        let broken = retained(Err(ArrayReadError::InvalidData("broken".into())));
        assert_eq!(Vec::<f32>::from_value(&broken, &tokens), None);
        assert_eq!(Vec::<TokenId>::from_value(&broken, &tokens), None);
    }

    #[test]
    fn handles_name_and_display_themselves() {
        let (store, stage) = scene();
        let view = stage.view(&store);
        let world = view.prim("/World").unwrap();
        assert_eq!(world.to_string(), "/World");
        assert_eq!(view.pseudo_root().unwrap().to_string(), "/");
        assert_eq!(world.property_names(), ["kind:tag", "name", "radius"]);
        let tag = world.attribute("kind:tag").unwrap();
        assert_eq!(
            (tag.name(), tag.to_string().as_str()),
            ("kind:tag", "/World.kind:tag")
        );
        let object = view.property("/World.radius").unwrap();
        assert_eq!(object.to_string(), "/World.radius");
    }

    /// The prim, property and attribute handles answer the queries that
    /// used to take a `(prim, name)` pair on the stage.
    #[test]
    fn handles_answer_prim_and_property_queries() {
        use crate::{
            PrimPredicate, PropertyDefinition, ResolvedValue, SchemaDefinition, SchemaRegistry,
            Specifier,
        };
        let mut store = InMemoryStore::default();
        let (world, arm, gone, base) = (
            store.path("/World"),
            store.path("/World/Arm"),
            store.path("/World/Gone"),
            store.path("/Base"),
        );
        let (shape, size, note, kind, tag) = (
            store.tokens.intern("Shape"),
            store.tokens.intern("size"),
            store.tokens.intern("note"),
            store.tokens.intern("kind"),
            store.tokens.intern("prop"),
        );
        let mut builder = SchemaRegistry::builder();
        builder.register(
            SchemaDefinition::typed(shape)
                .with_property(PropertyDefinition::attribute(size).with_fallback(1.5_f64)),
        );
        let options = StageOptions {
            schemas: Some(Arc::new(builder.build(&store.tokens))),
            ..StageOptions::default()
        };
        let mut custom = double(4.0);
        custom.custom = true;
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(
            world,
            PrimSpec::def()
                .with_type_name(shape)
                .with_field(kind, Value::Token(tag))
                .with_children(vec![
                    store.tokens.intern("Arm"),
                    store.tokens.intern("Gone"),
                ])
                .with_property(note, custom),
        );
        layer.insert_prim(arm, PrimSpec::over());
        layer.insert_prim(gone, PrimSpec::def().with_active(false));
        layer.insert_prim(base, PrimSpec::class());
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let view = stage.view(&store);

        let world = view.prim("/World").unwrap();
        assert_eq!((world.name(), world.specifier()), ("World", Specifier::Def));
        assert_eq!(world.type_name(), Some("Shape"));
        assert_eq!(world.type_name_token(), Some(shape));
        assert!(world.definition().unwrap().is_a(shape));
        assert!(world.is_defined() && world.is_active() && world.is_loaded());
        assert!(!world.is_abstract() && !world.is_instance() && !world.is_instance_proxy());
        assert_eq!(world.parent().map(|p| p.to_string()).as_deref(), Some("/"));
        assert!(view.pseudo_root().unwrap().parent().is_none());
        assert!(view.prim("/Base").unwrap().is_abstract());
        let arm = view.prim("/World/Arm").unwrap();
        assert_eq!(arm.specifier(), Specifier::Over);
        assert!(!arm.is_defined());

        // Metadata, by name or token, with its explanation and opinions.
        assert_eq!(
            world.metadata("kind").map(|r| r.value),
            Some(ResolvedValue::Scalar(Value::Token(tag)))
        );
        assert_eq!(world.metadata(kind), world.metadata("kind"));
        assert!(world.metadata("unheard-of").is_none());
        let explained = world.explain_metadata("kind").unwrap();
        assert_eq!(explained.contributors().count(), 1);
        assert_eq!(world.metadata_opinions("kind").len(), 1);
        assert!(
            world.metadata_opinions("note").is_empty(),
            "a property is not metadata"
        );

        // Children: active ones, all of them, or as a predicate admits.
        let names = |children: Vec<crate::Prim<'_>>| -> Vec<String> {
            children.iter().map(ToString::to_string).collect()
        };
        assert_eq!(names(world.children().collect()), ["/World/Arm"]);
        assert_eq!(
            names(world.all_children().collect()),
            ["/World/Arm", "/World/Gone"]
        );
        assert!(
            world
                .filtered_children(PrimPredicate::DEFAULT)
                .next()
                .is_none(),
            "the over is not defined"
        );
        assert_eq!(world.children().len(), 1);

        // Properties: authored, schema-defined, and their declarations.
        assert_eq!(world.property_names(), ["note", "size"]);
        assert_eq!(world.authored_property_names(), ["note"]);
        let paths: Vec<String> = world.properties().iter().map(ToString::to_string).collect();
        assert_eq!(paths, ["/World.note", "/World.size"]);
        assert_eq!(world.authored_properties().len(), 1);
        let mut authored = world.authored_properties_unordered();
        assert_eq!(authored.next().unwrap().name(), "note");
        assert!(authored.next().is_none());
        let note = world.property("note").unwrap();
        assert!(note.is_custom() && note.is_authored());
        assert_eq!(note.prim().path(), world.path());
        assert!(note.definition().is_none());
        assert_eq!(note.opinions().len(), 1);
        let size = world.attribute("size").unwrap();
        assert!(!size.is_custom() && !size.is_authored());
        assert!(size.declaration().is_none() && size.definition().is_some());
        assert_eq!(size.value::<f64>(Time::Default), Some(1.5), "the fallback");
        assert!(
            size.authored_value(Time::Default).is_none(),
            "nothing is authored"
        );
        assert!(world.relationship("size").is_none());
        assert_eq!(
            world.prim_stack().len(),
            world.sources().len(),
            "one site, reached once"
        );
        assert_eq!(world.composition_graph().nodes().count(), 1);
        assert!(world.variant_sets().is_empty() && world.variant_selections().is_empty());
        assert!(world.prototype().is_none() && world.dynamic_dependency().is_none());
        assert_eq!(
            world.can_apply("NoSuchAPI", None),
            Err(crate::CannotApply::NotAnAppliedSchema)
        );
    }

    /// A namespace holds the names inside it, not its own name, as OpenUSD
    /// 26.11's `UsdPrim::GetAuthoredPropertiesInNamespace` returns
    /// `material:binding:collection:a` and `material:binding:preview` for
    /// `material:binding`, and not `material:binding` or
    /// `material:bindingFoo`.
    #[test]
    fn namespaces_hold_the_names_inside_them() {
        let mut store = InMemoryStore::default();
        let prim = store.path("/P");
        let mut spec = PrimSpec::def();
        for name in [
            "material:binding",
            "material:binding:preview",
            "material:bindingFoo",
            "material:binding:collection:a",
            "other",
        ] {
            spec = spec.with_property(store.tokens.intern(name), PropertySpec::relationship());
        }
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(prim, spec);
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        let prim = stage.view(&store).prim("/P").unwrap();
        let inside = |namespace: &str| -> Vec<&str> {
            prim.authored_properties_in_namespace(namespace)
                .into_iter()
                .map(|property| property.name())
                .collect()
        };
        let expected = ["material:binding:collection:a", "material:binding:preview"];
        assert_eq!(inside("material:binding"), expected);
        assert_eq!(inside("material:binding:"), expected);
        assert_eq!(inside("").len(), 5);
    }

    #[test]
    fn wide_namespace_queries_follow_order_and_live_property_edits() {
        use crate::{
            LiveStage, SpecPath,
            edit::{Address, Transaction},
        };

        let layer_id = LayerId(1);
        let mut store = InMemoryStore::default();
        let path = store.path("/P");
        let spec_path = SpecPath::from_prim_path(path);
        let mut spec = PrimSpec::def();
        let fillers: Vec<_> = (0..251)
            .map(|at| {
                store
                    .tokens()
                    .intern(alloc::format!("fallback:property{at}"))
            })
            .collect();
        let named = [
            "rows:label10",
            "rows",
            "rows:label2",
            "rows:Label3",
            "rowsSibling:label",
            "rows:nested:label",
            "räws:label",
        ];
        for name in fillers
            .iter()
            .copied()
            .chain(named.iter().map(|name| store.tokens().intern(*name)))
        {
            spec = spec.with_property(name, PropertySpec::relationship());
        }
        let mut layer = Layer::new(layer_id);
        layer.insert_prim(path, spec);
        store.insert_layer(layer);
        let moved = store.tokens().intern("rows:nested:label");
        let mut order = Transaction::new();
        order.set_property_order(Address::spec(layer_id, spec_path.clone()), vec![moved]);
        order.apply(&mut store).unwrap();

        let options = StageOptions::default();
        let mut live = LiveStage::compose(&mut store, layer_id, options.clone());
        let retained = Stage::compose(&mut store, layer_id, options.clone());
        let read = |stage: &Stage, store: &InMemoryStore, namespace: &str| {
            let prim = stage.view(store).prim(path).unwrap();
            let ordered = prim.authored_properties_in_namespace(namespace);
            let namespace = namespace.trim_end_matches(':');
            let expected: Vec<_> = prim
                .authored_properties()
                .into_iter()
                .filter(|property| {
                    namespace.is_empty()
                        || property
                            .name()
                            .strip_prefix(namespace)
                            .is_some_and(|suffix| suffix.starts_with(':'))
                })
                .map(|property| property.path())
                .collect();
            assert_eq!(
                ordered
                    .iter()
                    .map(|property| property.path())
                    .collect::<Vec<_>>(),
                expected
            );
            ordered
                .iter()
                .map(|property| property.name().to_string())
                .collect::<Vec<_>>()
        };
        for namespace in [
            "rows",
            "rows:",
            "rows:nested",
            "räws",
            "missing",
            "fallback",
            "",
        ] {
            read(live.stage(), &store, namespace);
        }
        assert_eq!(
            read(live.stage(), &store, "rows"),
            [
                "rows:nested:label",
                "rows:label2",
                "rows:Label3",
                "rows:label10"
            ]
        );

        let removed = store.tokens().intern("rows:label2");
        let mut narrow = Transaction::new();
        for name in [removed, fillers[0], fillers[1]] {
            narrow.remove_spec(Address::spec(layer_id, spec_path.with_property(name)));
        }
        live.apply(&mut store, &narrow).unwrap();
        let fresh = Stage::compose(&mut store, layer_id, options.clone());
        assert_eq!(
            read(live.stage(), &store, "rows"),
            read(&fresh, &store, "rows")
        );
        assert_eq!(read(live.stage(), &store, "rows").len(), 3);
        assert_eq!(read(&retained, &store, "rows").len(), 4);

        let added = store.tokens().intern("rows:label1");
        let mut wide = Transaction::new();
        for name in [added, fillers[0], fillers[1]] {
            wide.create_property(
                Address::spec(layer_id, spec_path.with_property(name)),
                PropertySpec::relationship(),
            );
        }
        live.apply(&mut store, &wide).unwrap();
        let fresh = Stage::compose(&mut store, layer_id, options);
        assert_eq!(
            read(live.stage(), &store, "rows"),
            read(&fresh, &store, "rows")
        );
        assert_eq!(
            read(live.stage(), &store, "rows"),
            [
                "rows:nested:label",
                "rows:label1",
                "rows:Label3",
                "rows:label10"
            ]
        );
    }

    /// A relationship spec where the schema defines an attribute authors no
    /// value: the attribute reads the fallback, and its explanation says
    /// so, as OpenUSD 26.11's `UsdAttribute::Get` and `GetResolveInfo` do.
    #[test]
    fn a_relationship_spec_on_a_schema_attribute_explains_the_fallback() {
        use crate::{PropertyDefinition, SchemaDefinition, SchemaRegistry, ValueSource};
        let mut store = InMemoryStore::default();
        let (shape, size) = (store.tokens.intern("Shape"), store.tokens.intern("size"));
        let world = store.path("/World");
        let mut builder = SchemaRegistry::builder();
        builder.register(
            SchemaDefinition::typed(shape)
                .with_property(PropertyDefinition::attribute(size).with_fallback(1.5_f64)),
        );
        let options = StageOptions {
            schemas: Some(Arc::new(builder.build(&store.tokens))),
            ..StageOptions::default()
        };
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(
            world,
            PrimSpec::def()
                .with_type_name(shape)
                .with_property(size, PropertySpec::relationship()),
        );
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let size = stage.view(&store).attribute("/World.size").unwrap();
        assert_eq!(size.value::<f64>(Time::Default), Some(1.5));
        let explained = size.explain(Time::Default).unwrap();
        assert_eq!(explained.value, Some(Value::Double(1.5)));
        assert_eq!(explained.source, ValueSource::Fallback);
    }

    /// An explanation's value is the value the handle reads, at every time.
    #[test]
    fn explanations_explain_what_handles_read() {
        let mut store = overlays();
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        let price = stage.view(&store).attribute("/Item.price").unwrap();
        for time in [
            Time::Default,
            Time::at(5.0),
            Time::held(5.0),
            Time::at(10.0),
            Time::at(25.0),
        ] {
            let explained = price.explain(time).unwrap();
            assert_eq!(
                explained.value,
                price.get(time).map(|resolved| resolved.value),
                "{time:?}"
            );
        }
        let held = price.explain(Time::held(5.0)).unwrap();
        assert!(matches!(
            held.source,
            crate::ValueSource::TimeSamples {
                interpolation: crate::InterpolationType::Held,
                ..
            }
        ));
        assert_eq!(
            price.explain(Time::Default).unwrap().source,
            crate::ValueSource::Default
        );
    }

    /// `/Item.price` in a stack of `overlay` (2) over `basis` (3), with a
    /// session-like `top` (1) above both: `top` authors nothing for the
    /// price, `overlay` a default of 12 and a sample at 10 of 14, `basis` a
    /// default of 10 and samples at 0 and 20.
    fn overlays() -> InMemoryStore {
        let mut store = InMemoryStore::default();
        let item = store.path("/Item");
        let (price, note) = (store.tokens.intern("price"), store.tokens.intern("note"));
        let typed = |value: Option<f64>, samples: Vec<(f64, f64)>| {
            let mut spec = PropertySpec::typed_attribute(PropertyType::parse("double").unwrap());
            spec.default = value.map(Value::Double);
            if !samples.is_empty() {
                spec = spec.with_time_samples(
                    samples
                        .into_iter()
                        .map(|(t, v)| (t, Value::Double(v)))
                        .collect(),
                );
            }
            spec
        };
        let mut top = Layer::new(LayerId(1));
        top.sublayers_mut().extend([
            crate::SublayerEntry::new(LayerId(2)),
            crate::SublayerEntry::new(LayerId(3)),
        ]);
        top.insert_prim(item, PrimSpec::over().with_property(note, double(1.0)));
        let mut overlay = Layer::new(LayerId(2));
        overlay.insert_prim(
            item,
            PrimSpec::over().with_property(price, typed(Some(12.0), vec![(10.0, 14.0)])),
        );
        let mut basis = Layer::new(LayerId(3));
        basis.insert_prim(
            item,
            PrimSpec::def().with_property(price, typed(Some(10.0), vec![(0.0, 0.0), (20.0, 20.0)])),
        );
        for layer in [top, overlay, basis] {
            store.insert_layer(layer);
        }
        store
    }

    #[test]
    fn values_beneath_a_layer_are_those_without_it() {
        let mut store = overlays();
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        let mut muted = StageOptions::default();
        muted.muted_layers.insert(LayerId(2));
        let without = Stage::compose(&mut store, LayerId(1), muted);
        let view = stage.view(&store);
        let price = view.attribute("/Item.price").unwrap();
        let unmuted = without.view(&store).attribute("/Item.price").unwrap();
        for time in [
            Time::Default,
            Time::at(5.0),
            Time::at(10.0),
            Time::held(15.0),
        ] {
            let below = price.value_below::<f64>(LayerId(2), time).unwrap();
            assert_eq!(Some(below.value), unmuted.value::<f64>(time), "{time:?}");
            assert_eq!(
                below.provenance.map(|p| p.layer),
                Some(LayerId(3)),
                "the basis supplies it"
            );
        }
        assert_eq!(price.value::<f64>(Time::Default), Some(12.0));
        // `top` authors no price: beneath it is everything weaker, so the
        // overlay's own value.
        let below_top = price.value_below::<f64>(LayerId(1), Time::Default).unwrap();
        assert_eq!(below_top.value, 12.0);
        assert_eq!(below_top.provenance.map(|p| p.layer), Some(LayerId(2)));
        // Beneath the basis there is only the fallback, which has none.
        assert!(
            price
                .value_below::<f64>(LayerId(3), Time::Default)
                .is_none()
        );
    }

    #[test]
    fn layer_specs_iterate_in_namespace_order() {
        let store = InMemoryStore::default();
        let (b, a, a_child) = (store.path("/B"), store.path("/A"), store.path("/A/Child"));
        let (set, x) = (store.tokens.intern("v"), store.tokens.intern("x"));
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(b, PrimSpec::def());
        layer.insert_prim(a_child, PrimSpec::def());
        let mut branch = PrimSpec::def();
        branch.rare_mut().outer_variant_sites = vec![VariantSelectionSite {
            host_path: a,
            set,
            variant: x,
        }];
        layer.insert_prim(a_child, branch);
        layer.insert_prim(a, PrimSpec::def());
        let order: Vec<(String, usize)> = layer
            .prim_specs_in_order(&store.paths, &store.tokens)
            .into_iter()
            .map(|(path, spec)| {
                (
                    store.paths.display(path, &store.tokens),
                    spec.outer_variant_sites().len(),
                )
            })
            .collect();
        assert_eq!(
            order,
            [
                ("/A".into(), 0),
                ("/A/Child".into(), 0),
                ("/A/Child".into(), 1),
                ("/B".into(), 0),
            ]
        );
    }
}

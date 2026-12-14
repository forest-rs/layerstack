// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What every schema view reads and every schema edit handle writes.
//!
//! A view reads a composed prim through a [`Scene`]: the [`Stage`] and the
//! store it was composed from, which together resolve values (schema
//! fallbacks included) and name tokens. Views of typed schemas deref to the
//! view of the schema they inherit from, down to [`PrimView`]; views of API
//! schemas deref to [`PrimView`] directly.
//!
//! Default-time getters skip incompatible dense opinions and read the first
//! compatible value or schema fallback, as OpenUSD's typed `Get<T>` does.
//! Numeric-time getters convert the selected source without retrying weaker
//! opinions. They return `None` when no compatible value resolves. For
//! anything a view does not offer, use the generic handle
//! ([`PrimView::prim`]) and the property's USD name:
//! [`Attribute::get`](layerstack::Attribute::get) returns the raw
//! `Resolved<Value>` with its provenance, and
//! [`Attribute::explain`](layerstack::Attribute::explain) says why.

use core::fmt;
use layerstack::sort;

use alloc::{string::String, vec::Vec};

use layerstack::schema::INSTANCE_NAME_PLACEHOLDER;
use layerstack::{
    FieldValue, LayerStore, ListPosition, PathId, PrimPathArg, PropertyPath, Stage, StageView,
    TargetPath, Time, TokenId, TokenInterner, Value,
};

use crate::edit::{AttributeWriteError, CannotEdit, SchemaEdit};
use crate::kind::KindRegistry;

/// A composed stage and the store it was composed from: what every schema
/// view reads.
///
/// The stage must be composed with this crate's schemas
/// ([`crate::openusd`] or [`crate::registry`], as
/// `StageOptions::schemas`); without schemas no prim is of any schema, so
/// every typed or API view's `get` answers `None` and no fallback is read.
/// [`Self::has_schemas`] tells that case apart from a prim that is not of
/// the schema.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    stage: &'a Stage,
    store: &'a dyn LayerStore,
    kinds: &'a KindRegistry,
}

impl fmt::Debug for Scene<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scene").finish_non_exhaustive()
    }
}

impl<'a> Scene<'a> {
    /// The scene of `stage`, composed from `store`, with OpenUSD's kinds
    /// ([`KindRegistry::openusd`]).
    ///
    /// # Panics
    ///
    /// When `store` is not the store `stage` was composed from, as
    /// [`Stage::view`] does.
    #[must_use]
    #[track_caller]
    pub fn new(stage: &'a Stage, store: &'a dyn LayerStore) -> Self {
        // Checks the store, once for every read through the scene.
        let _ = stage.view(store);
        Self {
            stage,
            store,
            kinds: KindRegistry::openusd(),
        }
    }

    /// Whether the stage was composed with a schema registry
    /// (`StageOptions::schemas`). Without one, no prim is of any schema and
    /// every view's `get` answers `None`.
    #[must_use]
    pub fn has_schemas(&self) -> bool {
        self.stage.schemas().is_some()
    }

    /// The scene with the kinds `kinds` instead.
    #[must_use]
    pub fn with_kinds(self, kinds: &'a KindRegistry) -> Self {
        Self { kinds, ..self }
    }

    /// The kinds the scene reads `kind` metadata with.
    #[must_use]
    pub fn kinds(&self) -> &'a KindRegistry {
        self.kinds
    }

    /// The prim's composed `kind` metadata, if authored and not empty.
    ///
    /// Spec: AOUSD Core §7.6.2.4.4.
    #[must_use]
    pub fn kind(&self, path: PathId) -> Option<&'a str> {
        let resolved = self.prim(path)?.metadata("kind")?.into_value()?;
        let tokens = self.store.tokens();
        let kind = match resolved.value {
            Value::Token(token) => tokens.resolve(token),
            Value::String(kind) => tokens.resolve(tokens.lookup(&kind)?),
            _ => return None,
        };
        (!kind.is_empty()).then_some(kind)
    }

    /// The prim's place in the model hierarchy: whether it is a group
    /// (`group`, `assembly`) and whether it is a model (a group, or
    /// `component` or `model`), each only under a group. The pseudo-root is
    /// both. An instance proxy takes its place in its prototype, whose
    /// root is both: the walk stops at the nearest instance above it.
    fn model_flags(&self, path: PathId) -> (bool, bool) {
        let Some(parent) = self.parent(path) else {
            return (true, true);
        };
        // AOUSD Core §11.4–11.5: every proper ancestor below the
        // pseudo-root must be a group. Walk iteratively for deep namespaces.
        // An instance proxy has its prototype prim's flags (OpenUSD
        // `Usd_PrimData::_ComposeAndCacheFlags` composes a prototype as a
        // root prim that is a model and a group), so the walk ends at an
        // instance as it does at the pseudo-root.
        let mut at = parent;
        while let Some(above) = self.parent(at) {
            if self.prim(at).is_some_and(layerstack::Prim::is_instance) {
                break;
            }
            if !self
                .kind(at)
                .is_some_and(|kind| self.kinds.is_a(kind, crate::kind::GROUP))
            {
                return (false, false);
            }
            at = above;
        }
        let Some(kind) = self.kind(path) else {
            return (false, false);
        };
        let kinds = self.kinds;
        let group = kinds.is_a(kind, crate::kind::GROUP);
        let model = group
            || kinds.is_a(kind, crate::kind::COMPONENT)
            || kinds.is_a(kind, crate::kind::MODEL);
        (group, model)
    }

    /// Whether the prim is a model: its kind is a kind of `model` and its
    /// parent is a group.
    ///
    /// OpenUSD: `UsdPrim::IsModel` (`Usd_PrimData::_ComposeAndCacheFlags`).
    ///
    /// Spec: AOUSD Core §11.4, §11.5 (model hierarchy).
    #[must_use]
    pub fn is_model(&self, path: PathId) -> bool {
        self.model_flags(path).1
    }

    /// Whether the prim is a group: its kind is a kind of `group` and its
    /// parent is a group.
    ///
    /// OpenUSD: `UsdPrim::IsGroup`.
    ///
    /// Spec: AOUSD Core §11.4.
    #[must_use]
    pub fn is_group(&self, path: PathId) -> bool {
        self.model_flags(path).0
    }

    /// The composed stage.
    #[must_use]
    pub fn stage(&self) -> &'a Stage {
        self.stage
    }

    /// The scene's stage and store as a [`StageView`], whose generic
    /// handles explain values and report types
    /// ([`Attribute::explain`](layerstack::Attribute::explain),
    /// [`Attribute::type_name`](layerstack::Attribute::type_name)).
    #[must_use]
    pub fn view(&self) -> StageView<'a> {
        self.stage.view(self.store)
    }

    /// The interned prim path `path` names: text (`"/World/Rock"`) or an
    /// id, as a [`StageView`] query takes it. `None` for text that is not a
    /// well-formed absolute prim path, or names no interned path. Looking a
    /// path up never interns it.
    #[must_use]
    pub fn prim_path(&self, path: impl PrimPathArg) -> Option<PathId> {
        path.prim_path(self.store.paths(), self.store.tokens())
    }

    /// The store the stage was composed from.
    #[must_use]
    pub fn store(&self) -> &'a dyn LayerStore {
        self.store
    }

    fn token(&self, name: &str) -> Option<TokenId> {
        self.store.tokens().lookup(name)
    }

    /// Whether the prim at `path` is of the typed schema `schema` or a
    /// schema derived from it (`IsA`).
    ///
    /// Spec: AOUSD Core §13.3.1.
    #[must_use]
    pub fn is_a(&self, path: PathId, schema: &str) -> bool {
        self.token(schema).is_some_and(|schema| {
            self.definition(path)
                .is_some_and(|definition| definition.is_a(schema))
        })
    }

    /// Whether the applied schema `schema` is applied to the prim at
    /// `path`, with `instance` for a multiple-apply schema (`HasAPI`).
    ///
    /// Spec: AOUSD Core §13.3.2.
    #[must_use]
    pub fn has_api(&self, path: PathId, schema: &str, instance: Option<&str>) -> bool {
        let Some(schema) = self.token(schema) else {
            return false;
        };
        let Some(definition) = self.definition(path) else {
            return false;
        };
        match instance {
            None => definition.has_api(schema),
            Some(instance) => self
                .token(instance)
                .is_some_and(|instance| definition.has_api_instance(schema, instance)),
        }
    }

    /// The applied schemas of the prim at `path`, strongest first, by
    /// their applied names (`MaterialBindingAPI`, `CollectionAPI:lightLink`):
    /// its type's built-ins and auto-applies, then each authored one with
    /// its own built-ins. Empty when no prim is at `path`.
    ///
    /// Spec: AOUSD Core §13.3.2. OpenUSD: `UsdPrim::GetAppliedSchemas`.
    #[must_use]
    pub fn applied_schemas(&self, path: PathId) -> Vec<&'a str> {
        let Some(definition) = self.definition(path) else {
            return Vec::new();
        };
        let tokens = self.store.tokens();
        definition
            .applied_schemas()
            .iter()
            .map(|applied| tokens.resolve(applied.name))
            .collect()
    }

    /// The instance names with which the multiple-apply schema `schema` is
    /// applied to the prim at `path`, in the order the prim's definition
    /// applies them.
    #[must_use]
    pub fn instances(&self, path: PathId, schema: &str) -> Vec<&'a str> {
        let (Some(schema), Some(definition)) = (self.token(schema), self.definition(path)) else {
            return Vec::new();
        };
        let tokens = self.store.tokens();
        definition
            .applied_schemas()
            .iter()
            .filter(|applied| applied.schema == schema)
            .filter_map(|applied| applied.instance.map(|instance| tokens.resolve(instance)))
            .collect()
    }

    /// The composed prim at `path`.
    pub(crate) fn prim(&self, path: PathId) -> Option<layerstack::Prim<'a>> {
        self.stage.prim(path, self.store)
    }

    /// The prim definition of the composed prim at `path`.
    pub(crate) fn definition(&self, path: PathId) -> Option<&'a layerstack::PrimDefinition> {
        self.prim(path)?.definition()
    }

    /// The composed property at `path`, attribute or relationship.
    pub(crate) fn property(&self, path: PropertyPath) -> Option<layerstack::Property<'a>> {
        self.view().property(path)
    }

    /// The composed attribute at `path`.
    pub(crate) fn attribute(&self, path: PropertyPath) -> Option<layerstack::Attribute<'a>> {
        self.view().attribute(path)
    }

    /// The composed relationship at `path`.
    pub(crate) fn relationship(&self, path: PropertyPath) -> Option<layerstack::Relationship<'a>> {
        self.view().relationship(path)
    }

    /// The parent of the prim at `path` (`/` for a root prim), if `path` is
    /// not the pseudo-root.
    pub(crate) fn parent(&self, path: PathId) -> Option<PathId> {
        self.store.paths().parent(path)
    }

    /// The pseudo-root, `/`.
    pub(crate) fn root(&self) -> Option<PathId> {
        self.store.paths().lookup(&layerstack::Path::root())
    }
}

/// A [`StageView`]'s stage and store, with OpenUSD's kinds
/// ([`Scene::new`]). A scene is a view and the kind registry it reads
/// `kind` metadata with, so the two are not one type.
impl<'a> From<StageView<'a>> for Scene<'a> {
    fn from(view: StageView<'a>) -> Self {
        Self::new(view.stage(), view.store())
    }
}

/// A composed prim, which every schema view reads through.
#[derive(Clone, Copy, Debug)]
pub struct PrimView<'a> {
    scene: Scene<'a>,
    path: PathId,
}

impl<'a> PrimView<'a> {
    /// A view of the prim at `path`, of no particular schema.
    #[must_use]
    pub fn new(scene: Scene<'a>, path: PathId) -> Self {
        Self { scene, path }
    }

    /// The scene the prim is read from.
    #[must_use]
    pub fn scene(&self) -> Scene<'a> {
        self.scene
    }

    /// The prim's path.
    #[must_use]
    pub fn path(&self) -> PathId {
        self.path
    }

    /// The generic handle of the prim, through which its attributes
    /// explain their values and report their types; `None` when the stage
    /// does not compose the prim.
    #[must_use]
    pub fn prim(&self) -> Option<layerstack::Prim<'a>> {
        self.scene.view().prim(self.path)
    }

    /// The prim's attribute named `name` (its USD name), if the stage
    /// composes one.
    pub(crate) fn attribute(&self, name: &str) -> Option<layerstack::Attribute<'a>> {
        // Straight to the property: a composed property implies its prim.
        self.scene
            .attribute(PropertyPath::new(self.path, self.scene.token(name)?))
    }

    /// The prim's property named `name` (its USD name), if the store holds
    /// that name.
    #[must_use]
    pub fn property_path(&self, name: &str) -> Option<PropertyPath> {
        Some(PropertyPath::new(self.path, self.scene.token(name)?))
    }

    /// The first compatible default value of the property `name`, schema
    /// fallback included, converted by `read`.
    ///
    /// OpenUSD: `UsdAttribute::Get<T>` at default time uses the typed
    /// `MetadataValueComposer`; incompatible dense defaults are skipped.
    ///
    /// Spec: AOUSD Core §12.3 (value resolution), §13.3.2.4 (fallbacks).
    pub fn read_value<T>(
        &self,
        name: &str,
        read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    ) -> Option<T> {
        let tokens = self.scene.store.tokens();
        self.attribute(name)?
            .read(Time::Default, |value| read(value, tokens))
            .map(|resolved| resolved.value)
    }

    /// [`PrimView::read_value`] at `time`: at a time code, the strongest
    /// source's value converted, without retrying weaker opinions; at
    /// [`Time::Default`], exactly [`PrimView::read_value`].
    ///
    /// Spec: AOUSD Core §12.3.2 (time-based resolution), §12.5
    /// (interpolation).
    pub fn read_value_at<T>(
        &self,
        name: &str,
        time: Time,
        read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    ) -> Option<T> {
        let tokens = self.scene.store.tokens();
        self.attribute(name)?
            .read(time, |value| read(value, tokens))
            .map(|resolved| resolved.value)
    }

    /// Reads a typed attribute at `time`, preserving deferred decode failures.
    /// `Ok(None)` means missing, blocked or incompatible; `Err` means corrupt
    /// numeric storage. Schema fallbacks and typed source selection match the
    /// ordinary getters. Prefer generated `try_*` array getters when available.
    /// Spec: AOUSD Core §12.3–12.5 (attribute values and interpolation).
    pub fn try_read_value<T>(
        &self,
        name: &str,
        time: Time,
        read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    ) -> Result<Option<T>, layerstack::ArrayReadError> {
        let Some(attribute) = self.attribute(name) else {
            return Ok(None);
        };
        let tokens = self.scene.store.tokens();
        attribute
            .try_read(time, |value| read(value, tokens))
            .map(|result| result.map(|resolved| resolved.value))
    }

    /// The resolved value of the attribute `name` at `time`, schema
    /// fallback included, as the stage holds it.
    pub(crate) fn raw_value(&self, name: &str, time: Time) -> Option<Value> {
        self.attribute(name)?
            .get(time)
            .map(|resolved| resolved.value)
    }

    // Conservative temporal dependency, not a competing value resolver.
    // Include masked samples, splines and single samples: default time can
    // differ even when all numeric times agree (AOUSD Core §12.3, §12.5).
    pub(crate) fn property_might_vary(&self, name: &str) -> bool {
        let Some(attribute) = self.attribute(name) else {
            return false;
        };
        let has_authored_animation = attribute.opinions().iter().any(|opinion| {
            opinion.value().as_property().is_some_and(|spec| {
                spec.spline.is_some()
                    || spec
                        .time_samples
                        .get()
                        .is_some_and(|samples| !samples.is_empty())
            })
        });
        has_authored_animation || attribute.value_source_might_be_time_varying()
    }

    /// Whether an attribute has a resolved value source, including a schema
    /// fallback or animation-only source. A block without a fallback has none.
    /// OpenUSD: `UsdAttribute::HasValue`; AOUSD Core §12.3.
    #[must_use]
    pub fn has_value(&self, name: &str) -> bool {
        self.has_attribute(name)
            && (self.has_authored_value(name) || self.raw_value(name, Time::Default).is_some())
    }
    /// Declared attributes whose names equal `namespace` or start with that
    /// namespace followed by `:`. An empty namespace selects all attributes.
    /// A trailing `:` is accepted; partial token prefixes do not match.
    /// Includes schema-only declarations, sorted by name.
    #[must_use]
    pub fn attributes_in_namespace(&self, namespace: &str) -> Vec<PropertyPath> {
        self.namespace_attributes(namespace, false)
    }
    /// Authored attributes in a namespace, excluding schema-only declarations.
    /// Matching follows `attributes_in_namespace`, with results sorted by name.
    #[must_use]
    pub fn authored_attributes_in_namespace(&self, namespace: &str) -> Vec<PropertyPath> {
        self.namespace_attributes(namespace, true)
    }
    fn namespace_attributes(&self, namespace: &str, authored: bool) -> Vec<PropertyPath> {
        let namespace = namespace.trim_end_matches(':');
        let Some(prim) = self.prim() else {
            return Vec::new();
        };
        let mut names = if authored {
            prim.authored_property_names()
        } else {
            prim.property_names()
        };
        names.retain(|name| {
            namespace.is_empty()
                || *name == namespace
                || name
                    .strip_prefix(namespace)
                    .is_some_and(|tail| tail.starts_with(':'))
        });
        sort::sort_unstable(&mut names);
        names
            .into_iter()
            .filter_map(|name| prim.attribute(name).map(|attribute| attribute.path()))
            .collect()
    }

    /// Whether an opinion authors a value for the attribute `name`, at any
    /// time. A value block stops the search. An animation block skips
    /// weaker animation sources and still allows weaker defaults. Attribute
    /// reads resolve the value at the requested time: an attribute with only
    /// time samples still reads its fallback at the default time.
    ///
    /// OpenUSD: `UsdAttribute::HasAuthoredValue` (`UsdResolveInfo` with no
    /// time).
    ///
    /// Spec: AOUSD Core §12.3 (value resolution), §12.3.6 (blocks).
    pub fn has_authored_value(&self, name: &str) -> bool {
        let Some(property) = self.prim().and_then(|prim| prim.property(name)) else {
            return false;
        };
        if property
            .as_attribute()
            .is_some_and(|attribute| attribute.clip_source(Time::held(0.0)).is_some())
        {
            return true;
        }
        let mut animation_blocked = false;
        for opinion in property.opinions().iter().map(|opinion| opinion.value()) {
            if !animation_blocked
                && (opinion.spline().is_some() || opinion.time_samples().is_some())
            {
                return true;
            }
            match opinion.as_property().and_then(|spec| spec.default.as_ref()) {
                Some(Value::AnimationBlock) => animation_blocked = true,
                Some(Value::Blocked) => return false,
                Some(_) => return true,
                None => {}
            }
        }
        false
    }

    /// Whether the prim has an attribute `name`: one an opinion declares or
    /// its schemas define.
    ///
    /// OpenUSD: `UsdPrim::GetAttribute(name)` is valid.
    pub fn has_attribute(&self, name: &str) -> bool {
        self.attribute(name).is_some()
    }

    /// The composed targets of the relationship `name` (its USD name);
    /// empty when it has none.
    ///
    /// Spec: AOUSD Core §12.4.
    #[must_use]
    pub fn read_targets(&self, name: &str) -> Vec<TargetPath> {
        self.scene
            .token(name)
            .and_then(|token| self.scene.relationship(PropertyPath::new(self.path, token)))
            .map(layerstack::Relationship::targets)
            .unwrap_or_default()
    }
}

/// A prim a schema edit handle authors: the root every edit handle derefs
/// to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PrimEdit {
    path: PathId,
}

impl PrimEdit {
    /// A handle authoring the prim at `path` through `edit`, if the prim
    /// exists: on the edit's stage, or defined earlier in `edit`. `Ok(None)`
    /// when no prim is there, or for text the store has not interned. The
    /// handle's setters are infallible for instancing: it is checked here,
    /// once, with [`SchemaEdit::can_edit`].
    ///
    /// # Errors
    ///
    /// [`CannotEdit`] for a path beneath an instance or in a prototype,
    /// through a local layer that maps it to itself, as OpenUSD refuses
    /// every authoring call there; checked before the prim's existence.
    pub fn new(edit: &SchemaEdit<'_>, path: impl PrimPathArg) -> Result<Option<Self>, CannotEdit> {
        let Some(path) = edit.prim_path(path) else {
            return Ok(None);
        };
        edit.can_edit(path)?;
        Ok(edit.exists(path).then_some(Self { path }))
    }

    /// A handle authoring the prim at `path`, checking neither that it
    /// exists nor that the edit may author it ([`SchemaEdit::can_edit`]):
    /// a setter on a prim that does not exist authors an `over` for it, and
    /// one on an instance proxy an opinion the stage does not compose,
    /// which [`Self::new`] never lets happen. For a prim the caller has
    /// already checked.
    #[must_use]
    pub fn from_path_unchecked(path: PathId) -> Self {
        Self { path }
    }

    /// Returns the prim authored by this generated handle, including through
    /// inherited and multiple-apply schemas. Pass it to another handle's
    /// `from_prim` to address the same prim without walking the base types.
    /// This copies only the path ID and does not apply a schema.
    #[must_use]
    pub const fn as_prim(&self) -> Self {
        *self
    }

    /// The prim's path.
    #[must_use]
    pub fn path(&self) -> PathId {
        self.path
    }

    /// Authors `value` as the default of the attribute `name` (its USD
    /// name). An attribute no layer authors yet is created as the prim's
    /// schemas define it. To write a new custom attribute, first give it
    /// a type with [`SchemaEdit::declare_property`].
    ///
    /// OpenUSD: `UsdAttribute::Set` at the default time, after
    /// `UsdPrim::CreateAttribute` for a schema attribute.
    ///
    /// Spec: AOUSD Core §7.6.4.1.3 (`default`), §12.3 (attribute values).
    ///
    /// # Errors
    ///
    /// [`AttributeWriteError`] if the name denotes a relationship or lacks
    /// an attribute type. A refusal collects no edit.
    pub fn write_value(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        value: Value,
    ) -> Result<(), AttributeWriteError> {
        edit.write_value(self.path, name, None, value)
    }

    /// [`Self::write_value`] as a time sample at the time code `time`,
    /// mapped through the edit target.
    ///
    /// OpenUSD: `UsdAttribute::Set` at a time code.
    ///
    /// Spec: AOUSD Core §7.6.4.1.4 (`timeSamples`), §12.3.2 (time-based
    /// resolution).
    ///
    /// # Errors
    ///
    /// The same declaration errors as [`Self::write_value`].
    pub fn write_value_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        time: f64,
        value: Value,
    ) -> Result<(), AttributeWriteError> {
        edit.write_value(self.path, name, Some(time), value)
    }

    /// Generated setter for a property declared by its schema.
    #[doc(hidden)]
    pub fn write_schema_value(&self, edit: &mut SchemaEdit<'_>, name: &str, value: Value) {
        edit.set_value(self.path, name, None, value);
    }

    /// Generated time-sampled setter for a property declared by its schema.
    #[doc(hidden)]
    pub fn write_schema_value_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        time: f64,
        value: Value,
    ) {
        edit.set_value(self.path, name, Some(time), value);
    }

    /// Authors `targets`, stage paths, as the explicit targets of the
    /// relationship `name` (its USD name), mapped through the edit target.
    /// A relationship no layer authors and no schema defines is created
    /// `custom`, as C++ creates it; a schema's own edits, such as
    /// `MaterialBindingApiEdit::bind`, create theirs not `custom`.
    ///
    /// OpenUSD: `UsdRelationship::SetTargets`.
    ///
    /// Spec: AOUSD Core §12.4 (relationships).
    pub fn write_targets(&self, edit: &mut SchemaEdit<'_>, name: &str, targets: &[TargetPath]) {
        edit.set_targets(self.path, name, targets);
    }

    /// Adds `target`, a stage path mapped through the edit target, to the
    /// targets of the relationship `name` (its USD name) at `position`. It
    /// edits the list op the edit target's spec authors, where
    /// [`Self::write_targets`] replaces it with an explicit list, so the
    /// targets weaker layers author stay.
    ///
    /// OpenUSD: `UsdRelationship::AddTarget`.
    ///
    /// Spec: AOUSD Core §7.6.5.1.1 (`targetPaths`), §12.4 (list ops).
    pub fn add_target(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        target: TargetPath,
        position: ListPosition,
    ) {
        edit.add_target(self.path, name, target, position);
    }

    /// Removes `target`, a stage path mapped through the edit target, from
    /// the targets of the relationship `name` (its USD name): the edit
    /// target's list op deletes it, which removes it from the targets
    /// weaker layers author too, or an explicit list drops it.
    ///
    /// OpenUSD: `UsdRelationship::RemoveTarget`.
    ///
    /// Spec: AOUSD Core §7.6.5.1.1 (`targetPaths`), §12.4 (list ops).
    pub fn remove_target(&self, edit: &mut SchemaEdit<'_>, name: &str, target: TargetPath) {
        edit.remove_target(self.path, name, target);
    }

    /// Authors `value` as the metadata field `field` of the property `property`
    /// (both USD names), such as `documentation` (USDA `doc`),
    /// `displayName`, `customData`, `bindMaterialAs` on a binding
    /// relationship, `connectability` on a shading input, `weight` on a
    /// blend-shape inbetween, or a field a custom schema's plugin registers.
    /// A schema-defined property no layer authors yet gets a spec from its
    /// definition, as C++ creates one. Read it back with
    /// [`PrimView::property_metadata`].
    ///
    /// The field must be registered for the property's kind, built in or
    /// by a plugin's `SdfMetadata` in the stage's schema registry, and
    /// `value` must be of its registered type: a `token` field takes
    /// [`Value::Token`], a `string` field [`Value::String`], a `float` field
    /// [`Value::Float`], a list-op field the [`FieldValue`] list op of its
    /// items ([`layerstack::MetadataField::check_edit`]). Fields of the
    /// spec itself (`typeName`, `custom`, `default`, …) have their own
    /// edits and are refused. A refusal collects nothing.
    ///
    /// OpenUSD: `UsdObject::SetMetadata`.
    ///
    /// Spec: AOUSD Core §7.4 (metadata), §12.2 (metadata resolution).
    ///
    /// # Errors
    ///
    /// Why the field cannot be authored on that property.
    ///
    /// [`FieldValue`]: FieldValue
    #[doc(alias = "SetMetadata")]
    #[doc(alias = "UsdObject::SetMetadata")]
    pub fn write_property_metadata(
        &self,
        edit: &mut SchemaEdit<'_>,
        property: &str,
        field: &str,
        value: impl Into<FieldValue>,
    ) -> Result<&Self, crate::MetadataError> {
        edit.author_property_metadata(self.path, property, field, Some(value.into()))?;
        Ok(self)
    }

    /// Authors the attribute's USD `colorSpace` metadata token. Custom names are
    /// allowed. An empty name explicitly suppresses inherited color space.
    ///
    /// Spec: AOUSD Core §12.3 (attribute resolution), §13.3.2 (schemas).
    ///
    /// # Errors
    ///
    /// Returns a metadata error if the property is missing or is a relationship.
    #[doc(alias = "SetColorSpace")]
    pub fn set_attribute_color_space(
        &self,
        edit: &mut SchemaEdit<'_>,
        attribute: &str,
        name: &str,
    ) -> Result<&Self, crate::MetadataError> {
        let token = edit.tokens().intern(name);
        self.write_property_metadata(edit, attribute, "colorSpace", Value::Token(token))
    }

    /// Clears this edit target's attribute color space so weaker opinions can resolve.
    ///
    /// # Errors
    ///
    /// Returns a metadata error if the property is missing or is a relationship.
    #[doc(alias = "ClearColorSpace")]
    pub fn clear_attribute_color_space(
        &self,
        edit: &mut SchemaEdit<'_>,
        attribute: &str,
    ) -> Result<&Self, crate::MetadataError> {
        self.clear_property_metadata(edit, attribute, "colorSpace")
    }

    /// Clears the metadata field `field` of the property `property` in the edit
    /// target, so weaker opinions or the field's fallback show through. The
    /// field is checked as [`Self::write_property_metadata`] checks it; a
    /// property with no spec in the edit target has nothing to clear.
    ///
    /// OpenUSD: `UsdObject::ClearMetadata`.
    ///
    /// # Errors
    ///
    /// Why the field cannot be authored on that property.
    #[doc(alias = "ClearMetadata")]
    #[doc(alias = "UsdObject::ClearMetadata")]
    pub fn clear_property_metadata(
        &self,
        edit: &mut SchemaEdit<'_>,
        property: &str,
        field: &str,
    ) -> Result<&Self, crate::MetadataError> {
        edit.author_property_metadata(self.path, property, field, None)?;
        Ok(self)
    }

    /// Authors `value` at the colon-separated `key_path` of the property
    /// `property`'s dictionary field `field` (`customData`, or a dictionary
    /// field a plugin registers) in the edit target: `"a:b"` sets the entry
    /// `b` of the dictionary `a`, creating `a` if needed. The other entries
    /// the edit target authors stay, and a weaker layer's dictionary keeps
    /// composing under it: the composed dictionary is never copied in.
    /// A schema-defined property no layer authors yet gets a spec, as
    /// [`Self::write_property_metadata`] gives it one. Read it back with
    /// [`crate::PropertyMetadata::value_by_key`].
    ///
    /// The `uiHints` dictionary has its own helpers (the `ui_hints` module);
    /// do not mix them with by-key edits of it in one [`SchemaEdit`].
    ///
    /// OpenUSD: `UsdObject::SetMetadataByDictKey`,
    /// `UsdObject::SetCustomDataByKey`.
    ///
    /// Spec: AOUSD Core §7.4 (metadata), §12.2.5 (dictionary combining).
    ///
    /// # Errors
    ///
    /// Why nothing was authored: no such property
    /// ([`crate::MetadataError::NoSuchProperty`]), an empty part in
    /// `key_path` ([`crate::MetadataError::InvalidKeyPath`]), or a field
    /// that is not a dictionary registered for the property's kind
    /// ([`crate::MetadataError::Field`]).
    #[doc(alias = "SetMetadataByDictKey")]
    #[doc(alias = "SetCustomDataByKey")]
    pub fn write_property_metadata_by_key(
        &self,
        edit: &mut SchemaEdit<'_>,
        property: &str,
        field: &str,
        key_path: &str,
        value: impl Into<FieldValue>,
    ) -> Result<&Self, crate::MetadataError> {
        let property = PropertyPath::new(self.path, edit.tokens().intern(property));
        let value = Some(value.into());
        edit.author_metadata_by_key(TargetPath::Property(property), field, key_path, value)?;
        Ok(self)
    }

    /// Erases the entry at `key_path` of the property `property`'s dictionary
    /// field `field` in the edit target, keeping its other entries and
    /// removing the dictionaries the erase leaves empty; erasing the last
    /// entry clears the field, so weaker opinions show through. Erasing an
    /// entry the edit target does not author authors nothing.
    ///
    /// OpenUSD: `UsdObject::ClearMetadataByDictKey`,
    /// `UsdObject::ClearCustomDataByKey`.
    ///
    /// # Errors
    ///
    /// As [`Self::write_property_metadata_by_key`].
    #[doc(alias = "ClearMetadataByDictKey")]
    #[doc(alias = "ClearCustomDataByKey")]
    pub fn clear_property_metadata_by_key(
        &self,
        edit: &mut SchemaEdit<'_>,
        property: &str,
        field: &str,
        key_path: &str,
    ) -> Result<&Self, crate::MetadataError> {
        let property = PropertyPath::new(self.path, edit.tokens().intern(property));
        edit.author_metadata_by_key(TargetPath::Property(property), field, key_path, None)?;
        Ok(self)
    }

    /// Authors `value` at the colon-separated `key_path` of the prim's
    /// dictionary field `field` (`customData`, `assetInfo`, or a dictionary
    /// field a plugin registers) in the edit target, as
    /// [`Self::write_property_metadata_by_key`] authors a property's. Read
    /// it back with [`crate::PrimMetadata::value_by_key`].
    ///
    /// OpenUSD: `UsdObject::SetMetadataByDictKey`,
    /// `UsdObject::SetCustomDataByKey`, `UsdObject::SetAssetInfoByKey`.
    ///
    /// Spec: AOUSD Core §7.4 (metadata), §12.2.5 (dictionary combining).
    ///
    /// # Errors
    ///
    /// Why nothing was authored: no prim, one that cannot be edited, an
    /// empty part in `key_path`, or a field that is not a dictionary
    /// registered for prims.
    #[doc(alias = "SetMetadataByDictKey")]
    #[doc(alias = "SetCustomDataByKey")]
    #[doc(alias = "SetAssetInfoByKey")]
    pub fn write_metadata_by_key(
        &self,
        edit: &mut SchemaEdit<'_>,
        field: &str,
        key_path: &str,
        value: impl Into<FieldValue>,
    ) -> Result<&Self, crate::MetadataError> {
        let value = Some(value.into());
        edit.author_metadata_by_key(TargetPath::Prim(self.path), field, key_path, value)?;
        Ok(self)
    }

    /// Erases the entry at `key_path` of the prim's dictionary field `field`
    /// in the edit target, as [`Self::clear_property_metadata_by_key`]
    /// erases a property's.
    ///
    /// OpenUSD: `UsdObject::ClearMetadataByDictKey`,
    /// `UsdObject::ClearCustomDataByKey`, `UsdObject::ClearAssetInfoByKey`.
    ///
    /// # Errors
    ///
    /// As [`Self::write_metadata_by_key`].
    #[doc(alias = "ClearMetadataByDictKey")]
    #[doc(alias = "ClearCustomDataByKey")]
    #[doc(alias = "ClearAssetInfoByKey")]
    pub fn clear_metadata_by_key(
        &self,
        edit: &mut SchemaEdit<'_>,
        field: &str,
        key_path: &str,
    ) -> Result<&Self, crate::MetadataError> {
        edit.author_metadata_by_key(TargetPath::Prim(self.path), field, key_path, None)?;
        Ok(self)
    }

    /// Authors `value` as the prim's metadata field `field` in the edit
    /// target: a field registered for prims, built in (`kind`,
    /// `customData`, `hidden`, …) or by a plugin's `SdfMetadata` in the
    /// stage's schema registry, with a value of its type, checked as
    /// [`Self::write_property_metadata`] checks a property's. Read it back
    /// with [`crate::PrimMetadata::value`].
    ///
    /// OpenUSD: `UsdObject::SetMetadata` on a `UsdPrim`.
    ///
    /// Spec: AOUSD Core §7.4 (metadata), §7.6.2 (prim fields).
    ///
    /// # Errors
    ///
    /// Why the field cannot be authored on the prim: there is no prim, it
    /// cannot be edited, or the field or value is refused.
    #[doc(alias = "SetMetadata")]
    pub fn write_metadata(
        &self,
        edit: &mut SchemaEdit<'_>,
        field: &str,
        value: impl Into<FieldValue>,
    ) -> Result<&Self, crate::MetadataError> {
        edit.author_prim_metadata(self.path, field, Some(value.into()))?;
        Ok(self)
    }

    /// Clears the prim's metadata field `field` in the edit target, checked
    /// as [`Self::write_metadata`] checks it.
    ///
    /// OpenUSD: `UsdObject::ClearMetadata` on a `UsdPrim`.
    ///
    /// # Errors
    ///
    /// As [`Self::write_metadata`].
    #[doc(alias = "ClearMetadata")]
    pub fn clear_metadata(
        &self,
        edit: &mut SchemaEdit<'_>,
        field: &str,
    ) -> Result<&Self, crate::MetadataError> {
        edit.author_prim_metadata(self.path, field, None)?;
        Ok(self)
    }
}

/// One instance of a multiple-apply schema on a composed prim: the root
/// every multiple-apply view derefs to. Its properties are named for the
/// instance (`collection:<instance>:includes`).
///
/// Spec: AOUSD Core §13.3.2 (instance names form property names).
#[derive(Clone, Copy, Debug)]
pub struct InstanceView<'a> {
    prim: PrimView<'a>,
    instance: &'a str,
}

impl<'a> core::ops::Deref for InstanceView<'a> {
    type Target = PrimView<'a>;

    fn deref(&self) -> &Self::Target {
        &self.prim
    }
}

impl<'a> InstanceView<'a> {
    /// A view of the instance `instance` of a multiple-apply schema on
    /// `prim`, of no particular schema, as [`PrimView::new`] is.
    #[must_use]
    pub fn new(prim: PrimView<'a>, instance: &'a str) -> Self {
        Self { prim, instance }
    }

    /// The instance name.
    #[must_use]
    pub fn instance(&self) -> &'a str {
        self.instance
    }

    /// [`PrimView::read_value`] of the instance's property `template`: a
    /// multiple-apply schema's property name, whose `__INSTANCE_NAME__`
    /// segment is the instance name (`collection:__INSTANCE_NAME__:includes`
    /// reads `collection:<instance>:includes`); a name without that segment
    /// is read as it is.
    pub fn read_value<T>(
        &self,
        template: &str,
        read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    ) -> Option<T> {
        self.prim
            .read_value(&instance_name(template, self.instance), read)
    }

    /// [`PrimView::read_value_at`] of the instance's property `template`
    /// (see [`Self::read_value`]).
    pub fn read_value_at<T>(
        &self,
        template: &str,
        time: Time,
        read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    ) -> Option<T> {
        self.prim
            .read_value_at(&instance_name(template, self.instance), time, read)
    }

    /// Checked typed read of this instance's namespaced attribute.
    /// Missing, blocked or incompatible values return `Ok(None)`; deferred
    /// numeric decode errors are returned unchanged.
    pub fn try_read_value<T>(
        &self,
        template: &str,
        time: Time,
        read: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
    ) -> Result<Option<T>, layerstack::ArrayReadError> {
        self.prim
            .try_read_value(&instance_name(template, self.instance), time, read)
    }

    /// [`PrimView::read_targets`] of the instance's relationship `template`
    /// (see [`Self::read_value`]).
    #[must_use]
    pub fn read_targets(&self, template: &str) -> Vec<TargetPath> {
        self.prim
            .read_targets(&instance_name(template, self.instance))
    }
}

/// One instance of a multiple-apply schema a handle authors: the root every
/// multiple-apply edit handle derefs to.
///
/// The handle owns its instance name, so callers can reuse a scratch string
/// immediately after creating the handle. Short names fit inside the handle.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct InstanceEdit(InstanceData);

// Keeping the path in both variants lets the short name use the space
// that would otherwise hold the shared string and its alignment padding.
// On 32-bit targets only one word remains for the length and bytes.
const INLINE_BYTES: usize = if cfg!(target_pointer_width = "64") {
    16
} else {
    3
};

#[derive(Clone, PartialEq, Eq, Hash)]
enum InstanceData {
    Inline(PrimEdit, u8, [u8; INLINE_BYTES]),
    Shared(PrimEdit, alloc::sync::Arc<str>),
}

impl fmt::Debug for InstanceEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceEdit")
            .field("prim", &self.as_prim())
            .field("instance", &self.instance())
            .finish()
    }
}

impl core::ops::Deref for InstanceEdit {
    type Target = PrimEdit;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            InstanceData::Inline(prim, ..) | InstanceData::Shared(prim, _) => prim,
        }
    }
}

impl InstanceEdit {
    /// A handle authoring the instance `instance` of a multiple-apply
    /// schema on the prim `prim` authors.
    #[must_use]
    #[inline]
    pub fn new(prim: PrimEdit, instance: &str) -> Self {
        let mut bytes = [0; INLINE_BYTES];
        if let Some(dst) = bytes.get_mut(..instance.len()) {
            dst.copy_from_slice(instance.as_bytes());
            let len = u8::try_from(instance.len()).expect("inline length fits in a byte");
            Self(InstanceData::Inline(prim, len, bytes))
        } else {
            Self(InstanceData::Shared(prim, instance.into()))
        }
    }

    /// The instance name.
    #[must_use]
    #[inline]
    pub fn instance(&self) -> &str {
        match &self.0 {
            InstanceData::Inline(_, len, bytes) => {
                core::str::from_utf8(&bytes[..usize::from(*len)])
                    .expect("copied from a complete string")
            }
            InstanceData::Shared(_, text) => text,
        }
    }

    fn with_name<R>(
        &self,
        edit: &mut SchemaEdit<'_>,
        template: &str,
        write: impl FnOnce(&mut SchemaEdit<'_>, &str) -> R,
    ) -> R {
        let Some((prefix, suffix)) = template_parts(template) else {
            return write(edit, template);
        };
        let mut name = core::mem::take(&mut edit.name_buffer);
        name.clear();
        name.push_str(prefix);
        name.push_str(self.instance());
        name.push_str(suffix);
        let result = write(edit, &name);
        edit.name_buffer = name;
        result
    }

    /// [`PrimEdit::write_value`] of the instance's attribute `template`:
    /// a multiple-apply schema's property name, whose `__INSTANCE_NAME__`
    /// segment is the instance name (see [`InstanceView::read_value`]).
    ///
    /// # Errors
    ///
    /// The same declaration errors as [`PrimEdit::write_value`], for the
    /// expanded name.
    pub fn write_value(
        &self,
        edit: &mut SchemaEdit<'_>,
        template: &str,
        value: Value,
    ) -> Result<(), AttributeWriteError> {
        self.with_name(edit, template, |edit, name| {
            self.as_prim().write_value(edit, name, value)
        })
    }

    /// [`PrimEdit::write_value_at`] of the instance's attribute `template`
    /// (see [`Self::write_value`]).
    ///
    /// # Errors
    ///
    /// The same declaration errors as [`Self::write_value`].
    pub fn write_value_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        template: &str,
        time: f64,
        value: Value,
    ) -> Result<(), AttributeWriteError> {
        self.with_name(edit, template, |edit, name| {
            self.as_prim().write_value_at(edit, name, time, value)
        })
    }

    /// Generated setter for a property declared by this instance's schema.
    #[doc(hidden)]
    pub fn write_schema_value(&self, edit: &mut SchemaEdit<'_>, template: &str, value: Value) {
        self.with_name(edit, template, |edit, name| {
            self.as_prim().write_schema_value(edit, name, value);
        });
    }

    /// Generated time-sampled setter for a property declared by this instance's schema.
    #[doc(hidden)]
    pub fn write_schema_value_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        template: &str,
        time: f64,
        value: Value,
    ) {
        self.with_name(edit, template, |edit, name| {
            self.as_prim()
                .write_schema_value_at(edit, name, time, value);
        });
    }

    /// [`PrimEdit::write_targets`] of the instance's relationship
    /// `template` (see [`Self::write_value`]).
    pub fn write_targets(&self, edit: &mut SchemaEdit<'_>, template: &str, targets: &[TargetPath]) {
        self.with_name(edit, template, |edit, name| {
            self.as_prim().write_targets(edit, name, targets);
        });
    }

    /// [`PrimEdit::add_target`] of the instance's relationship `template`
    /// (see [`Self::write_value`]).
    pub fn add_target(
        &self,
        edit: &mut SchemaEdit<'_>,
        template: &str,
        target: TargetPath,
        position: ListPosition,
    ) {
        self.with_name(edit, template, |edit, name| {
            self.as_prim().add_target(edit, name, target, position);
        });
    }

    /// [`PrimEdit::remove_target`] of the instance's relationship
    /// `template` (see [`Self::write_value`]).
    pub fn remove_target(&self, edit: &mut SchemaEdit<'_>, template: &str, target: TargetPath) {
        self.with_name(edit, template, |edit, name| {
            self.as_prim().remove_target(edit, name, target);
        });
    }
}

/// The name a multiple-apply schema's property `template` has for
/// `instance`.
pub(crate) fn instance_name(template: &str, instance: &str) -> String {
    match template_parts(template) {
        Some((prefix, suffix)) => [prefix, instance, suffix].concat(),
        None => template.into(),
    }
}

/// Two single-segment instances cannot declare the same property when
/// every template puts the instance immediately after the same prefix.
/// Check the composed definition, including properties from built-in APIs.
pub(crate) fn disjoint_instances(
    definition: &layerstack::PrimDefinition,
    tokens: &TokenInterner,
) -> bool {
    let mut prefixes = definition
        .properties()
        .iter()
        .map(|property| template_parts(tokens.resolve(property.name)).map(|(prefix, _)| prefix));
    let Some(Some(prefix)) = prefixes.next() else {
        return false;
    };
    prefixes.all(|other| other == Some(prefix))
}

/// Split at the first complete placeholder segment, preserving namespace
/// separators on both sides.
pub(crate) fn template_parts(template: &str) -> Option<(&str, &str)> {
    let mut offset = 0;
    for segment in template.split(':') {
        if segment == INSTANCE_NAME_PLACEHOLDER {
            return Some((&template[..offset], &template[offset + segment.len()..]));
        }
        offset += segment.len() + 1;
    }
    None
}

/// Whether an authored declaration or schema defines a relationship on an existing prim.
#[cfg(any(
    feature = "usd-shade",
    feature = "usd-render",
    feature = "usd-skel",
    feature = "usd-vol",
    feature = "usd-lod"
))]
pub(crate) fn is_relationship(scene: &Scene<'_>, path: PropertyPath) -> bool {
    scene.relationship(path).is_some()
}

/// The forwarded targets of `root`, whatever target path errors were met:
/// the list `UsdRelationship::GetForwardedTargets` fills, for the schemas
/// whose OpenUSD reads ignore its `bool` result (material and collection
/// bindings, render settings, products and vars, light lists and light
/// relationships). Empty when `root` is not a relationship.
///
/// OpenUSD: `UsdRelationship::GetForwardedTargets`; AOUSD Core §12.4.
#[cfg(any(
    feature = "usd-shade",
    feature = "usd-render",
    feature = "usd-skel",
    feature = "usd-vol",
    feature = "usd-lod"
))]
pub(crate) fn forwarded_targets(scene: &Scene<'_>, root: PropertyPath) -> Vec<TargetPath> {
    scene
        .relationship(root)
        .map(layerstack::Relationship::forwarded_targets)
        .unwrap_or_default()
}

/// The targets of `relationship`, read without forwarding, for the schemas
/// whose OpenUSD reads check `UsdRelationship::GetTargets`'s `bool` result:
/// `None` when that result is `false` (see
/// [`layerstack::RelationshipTargets::is_ok`]): a target path error, or no
/// authored targets. `None` too when `relationship` is not a relationship.
/// Point instancers read their prototypes so.
///
/// OpenUSD: `UsdRelationship::GetTargets`; AOUSD Core §12.4.
#[cfg(feature = "usd-geom")]
pub(crate) fn checked_targets(
    scene: &Scene<'_>,
    relationship: PropertyPath,
) -> Option<Vec<TargetPath>> {
    let read = scene.relationship(relationship)?.resolve_targets();
    read.is_ok().then_some(read.targets)
}

/// The forwarded targets of `root` for the schemas whose OpenUSD reads
/// check `UsdRelationship::GetForwardedTargets`'s `bool` result: `None`
/// when that result is `false` (see
/// [`layerstack::RelationshipTargets::is_ok`]): a target path error met in
/// any relationship forwarded through, or no authored targets. Those reads
/// then bind nothing from `root` (coordinate-system, skeleton and
/// animation bindings, level-of-detail bounding volumes, volume fields,
/// string primvars read from targets). `None` too when `root` is not a
/// relationship.
///
/// OpenUSD: `UsdRelationship::GetForwardedTargets`; AOUSD Core §12.4.
#[cfg(any(feature = "usd-geom", feature = "usd-shade", feature = "usd-lod"))]
pub(crate) fn checked_forwarded_targets(
    scene: &Scene<'_>,
    root: PropertyPath,
) -> Option<Vec<TargetPath>> {
    let read = scene.relationship(root)?.resolve_forwarded_targets();
    read.is_ok().then_some(read.targets)
}

#[cfg(all(test, feature = "usd-geom"))]
mod handle_tests {
    use alloc::{string::ToString, sync::Arc};

    use layerstack::{InMemoryStore, Layer, LayerId, PrimSpec, Stage, StageOptions, Time};

    use crate::usd_geom::{Sphere, Xform};

    use super::{INLINE_BYTES, InstanceEdit, PrimEdit, Scene, String};

    #[test]
    fn short_names_fit_in_the_space_of_a_shared_handle() {
        assert!(size_of::<InstanceEdit>() <= size_of::<(PrimEdit, Arc<str>)>());
    }

    #[test]
    fn instance_handles_own_complete_names_across_scratch_reuse() {
        let store = InMemoryStore::default();
        let prim = PrimEdit::from_path_unchecked(store.path("/Scope"));
        let mut scratch = String::new();
        for length in [INLINE_BYTES - 1, INLINE_BYTES, INLINE_BYTES + 1, 64] {
            let name = "a".repeat(length - "é".len()) + "é";
            scratch.push_str(&name);
            let handle = InstanceEdit::new(prim, &scratch);
            scratch.clear();
            assert_eq!(handle.as_prim(), prim);
            assert_eq!(handle.instance(), name);
            assert_eq!(handle.clone(), InstanceEdit::new(prim, &name));
        }
        assert_eq!(InstanceEdit::new(prim, "a\0b").instance(), "a\0b");
    }

    /// Views take text paths or ids, and reach the generic handles.
    #[test]
    fn views_take_text_paths_and_reach_generic_handles() {
        let mut store = InMemoryStore::default();
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let ball = store.path("/Ball");
        let sphere = store.tokens().intern("Sphere");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(ball, PrimSpec::def().with_type_name(sphere));
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::from(stage.view(&store));
        let by_text = Sphere::get(&scene, "/Ball").expect("a sphere");
        assert_eq!(by_text.path(), ball);
        assert!(Sphere::get(&scene, ball).is_some());
        assert!(Xform::get(&scene, "/Ball").is_none(), "not an Xform");
        for absent in ["/Nowhere", "Ball", "/Ball/"] {
            assert!(Sphere::get(&scene, absent).is_none(), "{absent:?}");
        }
        let radius = by_text
            .prim()
            .and_then(|prim| prim.attribute("radius"))
            .expect("the schema's radius");
        assert_eq!(radius.type_name(), Some("double"));
        assert_eq!(radius.to_string(), "/Ball.radius");
        let explained = radius.explain(Time::Default).expect("a fallback");
        assert_eq!(explained.source, layerstack::ValueSource::Fallback);
        assert_eq!(explained.value, Some(layerstack::Value::Double(1.0)));
        assert_eq!(by_text.radius(), Some(1.0));
    }

    /// Applied schemas list by applied name, in the definition's order.
    #[test]
    fn applied_schemas_list_authored_names_with_instances() {
        let mut store = InMemoryStore::default();
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let ball = store.path("/Ball");
        let bare = store.path("/Bare");
        let sphere = store.tokens().intern("Sphere");
        let api_schemas = store.tokens().intern("apiSchemas");
        let binding = store.tokens().intern("MaterialBindingAPI");
        let collection = store.tokens().intern("CollectionAPI:parts");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(
            ball,
            PrimSpec::def().with_type_name(sphere).with_field(
                api_schemas,
                layerstack::FieldValue::from(layerstack::ListOp::explicit(alloc::vec![
                    binding, collection
                ])),
            ),
        );
        layer.insert_prim(bare, PrimSpec::def());
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::from(stage.view(&store));
        assert_eq!(
            scene.applied_schemas(ball),
            ["MaterialBindingAPI", "CollectionAPI:parts"]
        );
        assert!(scene.applied_schemas(bare).is_empty());
        assert!(scene.applied_schemas(store.path("/Nowhere")).is_empty());
    }
}

#[cfg(test)]
mod value_query_tests {
    use super::*;
    use layerstack::{
        InMemoryStore, Layer, LayerId, PrimSpec, PropertySpec, StageOptions, SublayerEntry,
    };

    #[test]
    fn animation_block_value_queries() {
        let animation_block = PropertySpec::attribute().with_default(Value::AnimationBlock);
        let ordinary_block = PropertySpec::attribute().with_default(Value::Blocked);
        let samples = Vec::from([(1.0, Value::Double(2.0))]);
        let sampled = PropertySpec::attribute().with_time_samples(samples.clone());
        let default = PropertySpec::attribute().with_default(Value::Double(3.0));
        let cases = [
            ("lone block", animation_block.clone(), None, false),
            (
                "weaker samples",
                animation_block.clone(),
                Some(sampled.clone()),
                false,
            ),
            (
                "weaker default",
                animation_block.clone(),
                Some(default.with_time_samples(samples.clone())),
                true,
            ),
            (
                "weaker ordinary block",
                animation_block.clone(),
                Some(ordinary_block.clone().with_time_samples(samples.clone())),
                false,
            ),
            (
                "same-layer samples",
                animation_block.with_time_samples(samples),
                None,
                true,
            ),
            (
                "unmasked samples",
                PropertySpec::attribute(),
                Some(sampled.clone()),
                true,
            ),
            ("ordinary block", ordinary_block, Some(sampled), false),
        ];
        for (label, strong, weak, expected) in cases {
            let mut store = InMemoryStore::default();
            let path = store.path("/Prim");
            let field = store.tokens().intern("weight");
            let mut root = Layer::new(LayerId(1));
            root.insert_prim(path, PrimSpec::def().with_property(field, strong));
            if let Some(weak) = weak {
                let mut sub = Layer::new(LayerId(2));
                sub.insert_prim(path, PrimSpec::over().with_property(field, weak));
                store.insert_layer(sub);
                root.sublayers_mut().push(SublayerEntry::new(LayerId(2)));
            }
            store.insert_layer(root);
            let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
            let prim = PrimView::new(Scene::new(&stage, &store), path);
            assert!(prim.has_attribute("weight"), "{label}");
            assert_eq!(prim.has_authored_value("weight"), expected, "{label}");
            assert_eq!(prim.has_value("weight"), expected, "{label}");
        }
    }

    #[cfg(feature = "usd-geom")]
    #[test]
    fn animation_block_preserves_schema_fallback() {
        let mut store = InMemoryStore::default();
        let path = store.path("/Prim");
        let field = store.tokens().intern("radius");
        let schema = store.tokens().intern("Sphere");
        let block = PropertySpec::attribute().with_default(Value::AnimationBlock);
        let mut root = Layer::new(LayerId(1));
        root.insert_prim(
            path,
            PrimSpec::def()
                .with_type_name(schema)
                .with_property(field, block),
        );
        store.insert_layer(root);
        let options = StageOptions {
            schemas: Some(alloc::sync::Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let prim = PrimView::new(Scene::new(&stage, &store), path);
        assert!(!prim.has_authored_value("radius"));
        assert!(prim.has_value("radius"));
    }
}

#[cfg(test)]
mod model_hierarchy_tests {
    use super::*;
    use alloc::sync::Arc;
    use layerstack::{InMemoryStore, Layer, LayerId, PrimSpec, StageOptions};

    #[test]
    fn model_requires_group_ancestors_through_a_deep_namespace() {
        let mut store = InMemoryStore::default();
        let kind = store.tokens().intern("kind");
        let group = store.tokens().intern("group");
        let component = store.tokens().intern("component");
        let mut layer = Layer::new(LayerId(1));
        let mut name = String::new();
        for _ in 0..256 {
            name.push_str("/Group");
            let path = store.path(&name);
            layer.insert_prim(path, PrimSpec::def().with_field(kind, Value::Token(group)));
        }
        let deepest_group = store.path(&name);
        name.push_str("/Asset");
        let asset = store.path(&name);
        layer.insert_prim(
            asset,
            PrimSpec::def().with_field(kind, Value::Token(component)),
        );
        name.push_str("/NestedGroup");
        let invalid = store.path(&name);
        layer.insert_prim(
            invalid,
            PrimSpec::def().with_field(kind, Value::Token(group)),
        );
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        let scene = Scene::new(&stage, &store);
        assert!(scene.is_group(deepest_group));
        assert!(scene.is_model(asset));
        assert!(!scene.is_group(asset));
        assert!(!scene.is_model(invalid));
        assert!(!scene.is_group(invalid));
    }

    /// An instance proxy is placed in its prototype, whose root is a model
    /// and a group, not under the instance's own ancestors: OpenUSD gives
    /// `/Loose/Inst/Part` the flags of the prototype's `Part`.
    #[test]
    fn an_instance_proxy_takes_its_prototype_flags() {
        let mut store = InMemoryStore::default();
        let kind = store.tokens().intern("kind");
        let component = store.tokens().intern("component");
        let asset = store.path("/Asset");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(
            asset,
            PrimSpec::def().with_field(kind, Value::Token(component)),
        );
        layer.insert_prim(
            store.path("/Asset/Part"),
            PrimSpec::def().with_field(kind, Value::Token(component)),
        );
        layer.insert_prim(store.path("/Loose"), PrimSpec::def());
        layer.insert_prim(
            store.path("/Loose/Inst"),
            PrimSpec::def()
                .with_instanceable(true)
                .with_reference(layerstack::Reference::new(LayerId(1), asset)),
        );
        store.insert_layer(layer);
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        let scene = Scene::new(&stage, &store);
        assert!(!scene.is_model(store.path("/Asset/Part")));
        assert!(!scene.is_model(store.path("/Loose/Inst")));
        let proxy = store.path("/Loose/Inst/Part");
        assert!(scene.is_model(proxy));
        assert!(!scene.is_group(proxy));
    }

    /// A stage composed without schemas says so, which tells a view's
    /// `None` apart from a prim that is not of the schema.
    #[test]
    fn a_scene_says_whether_its_stage_has_schemas() {
        let mut store = InMemoryStore::default();
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(store.path("/Ball"), PrimSpec::def());
        store.insert_layer(layer);
        let bare = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        assert!(!Scene::new(&bare, &store).has_schemas());
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let typed = Stage::compose(&mut store, LayerId(1), options);
        assert!(Scene::new(&typed, &store).has_schemas());
    }
}

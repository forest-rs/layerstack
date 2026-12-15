// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Authoring schema properties and applied schemas as a [`Transaction`].

use crate::diagnostic::{Describe, Names, with_store};
use core::fmt;
use layerstack::entries;
use layerstack::sort;

use alloc::{borrow::Cow, string::String, vec::Vec};

use layerstack::edit::{EditError, EditTarget, Transaction};
use layerstack::{
    CannotApply, FieldValue, LayerStore, ListOp, ListPosition, PathError, PathId, PrimDefinition,
    PrimPathArg, PropertyDeclaration, PropertyDefinition, PropertyKind, PropertyPath, PropertySpec,
    PropertyType, ResolvedValue, SchemaKind, SchemaRegistry, Specifier, Stage, TargetPath, Time,
    TokenId, TokenInterner, Value,
};

mod pending;
use pending::PendingEdits;

#[cfg(test)]
mod tests;

/// Why a [`SchemaEdit`] may not author a prim: no prim is defined, no
/// schema applied and no edit handle had for it. Nothing is authored.
///
/// It is the one checkpoint of instancing for every edit: a handle's
/// setters author only for a prim it was had for, so each [`SchemaEdit`]
/// route that names a prim by path checks it once, when it defines the
/// prim ([`SchemaEdit::define_prim`], `<Schema>::define`), applies a schema
/// ([`SchemaEdit::apply_api`], `<Api>::apply`) or gives a handle
/// ([`crate::PrimEdit::new`], `<Schema>Edit::new`, `UiHintsEdit::prim`,
/// `PortEdit::get`), and [`SchemaEdit::can_edit`] asks it
/// without authoring. A view reads the stage; its prim's handle is had
/// from the edit, by the same path. A handle answers for the edit it was
/// had from: had through one target, it is not checked again for another.
///
/// OpenUSD: `UsdStage::_ValidateEditPrim` and `_ValidateEditPrimAtPath`
/// (`pxr/usd/usd/stage.cpp`) refuse both with a coding error before any
/// prim or property spec is created or cleared, so for `DefinePrim`,
/// `ApplyAPI`, `CreateAttribute`, `UsdAttribute::Set`, `SetMetadata`,
/// `UsdRelationship::SetTargets` and every schema setter built on them,
/// when the edit target is a local layer that maps the prim's path to
/// itself. Through another target, such as a reference's node, the edit is
/// the caller's choice and is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CannotEdit {
    /// The text is not a valid absolute prim path (AOUSD Core §8.5).
    InvalidPath(PathError),
    /// A segment of the prim path is not a USD identifier (AOUSD Core §7.3.3).
    InvalidPrimName(TokenId),
    /// The path is beneath the native instance `instance` (the outermost
    /// one): its descendants are instance proxies, composed from its
    /// prototype, so an opinion authored at their paths would not be on
    /// the stage. The instance itself may be edited.
    ///
    /// Spec: AOUSD Core §11.3.3 (scene-graph instancing).
    BeneathInstance {
        /// The instance.
        instance: PathId,
    },
    /// The path is in an instancing prototype: its root prim's name starts
    /// with `__Prototype_`, as OpenUSD names its prototypes.
    InPrototype,
}

impl CannotEdit {
    /// The refusal in words, the instance written as its path with
    /// `store`, the store the stage was composed from. `Display` writes
    /// the same with the instance's id.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for CannotEdit {
    fn describe(&self, f: &mut fmt::Formatter<'_>, names: Names<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(error) => write!(f, "invalid prim path: {error}"),
            Self::InvalidPrimName(name) => {
                write!(f, "`{}` is not a valid prim name", names.token(*name))
            }
            Self::BeneathInstance { instance } => write!(
                f,
                "the path is beneath the instance {}, whose descendants are instance proxies; \
                 edit the instance itself or its prototype's source",
                names.path(*instance)
            ),
            Self::InPrototype => f.write_str(
                "the path is in an instancing prototype; edit the prototype's source instead",
            ),
        }
    }
}

impl fmt::Display for CannotEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for CannotEdit {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::InvalidPath(error) => Some(error),
            _ => None,
        }
    }
}

/// Why a write by attribute name could not collect an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttributeWriteError {
    /// No attribute type was declared for this name.
    Undeclared {
        /// Prim targeted by the write.
        prim: PathId,
        /// USD property name, including any namespace or API instance.
        name: String,
    },
    /// The USD property is a relationship.
    NotAnAttribute(PropertyPath),
}

impl AttributeWriteError {
    /// The error with paths and names from the store the edit uses.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for AttributeWriteError {
    fn describe(&self, f: &mut fmt::Formatter<'_>, names: Names<'_>) -> fmt::Result {
        match self {
            Self::Undeclared { prim, name } => write!(
                f,
                "{}.{name} has no declared attribute type. Declare it with \
                 SchemaEdit::declare_property before writing a value.",
                names.path(*prim),
            ),
            Self::NotAnAttribute(property) => write!(
                f,
                "{} is a relationship. Use write_targets to author its targets.",
                names.property(*property),
            ),
        }
    }
}

impl fmt::Display for AttributeWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for AttributeWriteError {}

/// Why [`SchemaEdit::create_class_prim`] creates no class, as OpenUSD's
/// `UsdStage::CreateClassPrim` refuses it. Nothing is authored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClassPrimError {
    /// The edit target is a layer outside the stage's local layer stack
    /// that maps every path to itself: classes are created in the local
    /// layer stack, or through an arc's target.
    NotLocal,
    /// The edit may not author the prim, beneath an instance or in a
    /// prototype ([`SchemaEdit::can_edit`]).
    CannotEdit(CannotEdit),
    /// A defined prim that is not a class is at the path, on the stage or
    /// as this edit leaves it (the pseudo-root among them): a class is not
    /// made from it.
    DefinedNotClass,
}

impl ClassPrimError {
    /// The refusal in words, an instance written as its path with `store`,
    /// the store the stage was composed from ([`CannotEdit::display`]).
    /// `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for ClassPrimError {
    fn describe(&self, f: &mut fmt::Formatter<'_>, names: Names<'_>) -> fmt::Result {
        match self {
            Self::NotLocal => f.write_str(
                "classes are created in the stage's local layer stack; target one of its \
                 layers, or an arc's layer through the arc",
            ),
            Self::CannotEdit(error) => error.describe(f, names),
            Self::DefinedNotClass => {
                f.write_str("a defined prim that is not a class is already at the path")
            }
        }
    }
}

impl fmt::Display for ClassPrimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for ClassPrimError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::CannotEdit(error) => Some(error),
            Self::NotLocal | Self::DefinedNotClass => None,
        }
    }
}

impl From<CannotEdit> for ClassPrimError {
    fn from(value: CannotEdit) -> Self {
        Self::CannotEdit(value)
    }
}

/// Why [`SchemaEdit::apply_api`], or an `<Api>::apply`, applies no schema.
/// Nothing is authored.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ApplySchemaError {
    /// The edit may not author the prim, beneath an instance or in a
    /// prototype; checked first, as OpenUSD's `ApplyAPI` refuses it.
    CannotEdit(CannotEdit),
    /// The schema cannot be applied to the prim: no prim is there, or the
    /// schema, its instance name or the prim's type does not allow it.
    CannotApply(CannotApply),
}

impl ApplySchemaError {
    /// The error in words, an instance written as its path with `store`,
    /// the store the stage was composed from ([`CannotEdit::display`]).
    /// `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for ApplySchemaError {
    fn describe(&self, f: &mut fmt::Formatter<'_>, names: Names<'_>) -> fmt::Result {
        match self {
            Self::CannotEdit(error) => error.describe(f, names),
            Self::CannotApply(error) => write!(f, "{error}"),
        }
    }
}

impl fmt::Display for ApplySchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for ApplySchemaError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::CannotEdit(error) => Some(error),
            Self::CannotApply(error) => Some(error),
        }
    }
}

impl From<CannotEdit> for ApplySchemaError {
    fn from(value: CannotEdit) -> Self {
        Self::CannotEdit(value)
    }
}

impl From<CannotApply> for ApplySchemaError {
    fn from(value: CannotApply) -> Self {
        Self::CannotApply(value)
    }
}

/// Collects schema edits into a [`Transaction`] for one [`EditTarget`].
///
/// Edit handles (`MeshEdit`, `ShapingApiEdit`, …) author through it;
/// nothing changes until the finished transaction is applied, typically
/// with `LiveStage::apply`. An attribute no layer authors yet is created
/// with its schema definition's type and variability, as OpenUSD's
/// `Create*Attr` creates it: the prim's definition as this edit leaves it,
/// with the type it defines the prim with and the schemas it applies.
/// There is no implicit edit target: every edit names this one.
///
/// ```
/// use std::sync::Arc;
///
/// use layerstack::{InMemoryStore, Layer, LayerId, LiveStage, StageOptions};
/// use layerstack_schemas::usd_lux::{ShapingApi, SphereLight};
/// use layerstack_schemas::{Scene, SchemaEdit};
///
/// let mut store = InMemoryStore::default();
/// store.insert_layer(Layer::new(LayerId(1)));
/// let options = StageOptions {
///     schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
///     ..StageOptions::default()
/// };
/// let mut live = LiveStage::compose(&mut store, LayerId(1), options);
/// let view = live.view(&store);
/// let root = view.root_layer().unwrap();
/// let target = view.edit_target_for_layer(&root).unwrap();
/// let path = "/Key";
///
/// let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
/// let light = SphereLight::define(&mut edit, path).expect("outside any instance");
/// light.light_api().set_intensity(&mut edit, 500.0);
/// let shaping = ShapingApi::apply(&mut edit, path).expect("any prim may be shaped");
/// shaping.set_shaping_cone_angle(&mut edit, 30.0);
/// // Queries on the composed scene see the stage before this transaction.
/// assert!(SphereLight::get(&edit.scene(), path).is_none());
/// let transaction = edit.finish();
/// live.apply(&mut store, &transaction).expect("applies");
///
/// let scene = Scene::new(live.stage(), &store);
/// let light = SphereLight::get(&scene, path).expect("a sphere light");
/// assert_eq!(light.light_api().intensity(), Some(500.0));
/// ```
pub struct SchemaEdit<'s> {
    stage: &'s Stage,
    store: &'s mut dyn LayerStore,
    target: EditTarget,
    transaction: Transaction,
    pending: PendingEdits<'s>,
    // Shared by API application and the instance handle's property writes.
    pub(crate) name_buffer: String,
    // Last multiple-apply schema and whether its templates separate instances.
    // Both facts belong to the immutable registry and survive a failed group.
    last_family: Option<(TokenId, bool)>,
}

/// One time sample an edit authors, in stage time.
#[cfg(feature = "usd-geom")]
#[derive(Clone, Debug)]
struct TimeSampleEdit {
    property: PropertyPath,
    time: f64,
    value: Value,
}

/// One property metadata field an edit authors or clears.
#[derive(Clone, Debug)]
#[cfg_attr(
    not(feature = "usd-shade"),
    expect(dead_code, reason = "read back by the shading edits")
)]
struct PropertyMetadataEdit {
    property: PropertyPath,
    key: TokenId,
    value: Option<FieldValue>,
}

impl fmt::Debug for SchemaEdit<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SchemaEdit")
            .field("target", &self.target)
            .field("transaction", &self.transaction)
            .finish_non_exhaustive()
    }
}

impl<'s> SchemaEdit<'s> {
    /// An edit of `stage`, composed from `store`, authoring through
    /// `target`. `store` interns the names and tokens the edits author.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`EditTarget::validate`] before reading any
    /// authored paths or values through the target.
    pub fn new(
        stage: &'s Stage,
        store: &'s mut dyn LayerStore,
        target: EditTarget,
    ) -> Result<Self, EditError> {
        target.validate(stage, store)?;
        let mut transaction = Transaction::new();
        transaction.expect_edit_target(&target);
        Ok(Self {
            stage,
            store,
            target,
            transaction,
            pending: PendingEdits::default(),
            name_buffer: String::new(),
            last_family: None,
        })
    }

    /// The edit target every edit authors through.
    #[must_use]
    pub fn target(&self) -> &EditTarget {
        &self.target
    }

    /// The edits collected so far.
    #[must_use]
    pub fn transaction(&self) -> &Transaction {
        &self.transaction
    }

    /// The collected edits, to apply.
    #[must_use]
    pub fn finish(self) -> Transaction {
        self.transaction
    }

    /// Appends `transaction`, edits collected without this edit's handles
    /// (generic [`Transaction`] calls through the same target), after the
    /// edits collected so far, so a host that lowers a mixed list of edits
    /// keeps them in their order in one transaction with one inverse
    /// ([`Transaction::append`]).
    ///
    /// The handles do not read what `transaction` authors: they see the
    /// stage as it was before this edit, plus what this edit's own calls
    /// collect ([`Self::define_prim`], `define`, `apply`, `create_*`). A
    /// host defining a prim that a later handle needs defines it through
    /// [`Self::define_prim`], and one creating a property spec creates it
    /// through [`Self::declare_property`].
    pub fn append(&mut self, transaction: Transaction) -> &mut Self {
        self.transaction.append(transaction);
        self
    }

    /// Creates the spec of `property` in the edit target with
    /// `declaration`'s kind, type, variability and `custom` qualifier, and
    /// no value, unless the property is already there as this edit leaves
    /// it: a spec the target layer holds (and this edit has not removed),
    /// or one this edit creates. Later handles of this edit see the
    /// property as they see one their own `create_*` calls create, so a
    /// host lowering generic edits ([`Self::append`]) creates property
    /// specs here, and a handle that would create the same spec again
    /// (a connection's source, a shader input) finds it instead.
    ///
    /// Returns whether it collected the spec: `false` when the property is
    /// already there, and for an attribute `declaration` gives no type,
    /// as OpenUSD's `SdfAttributeSpec::New` refuses an empty type name.
    /// Nothing is collected then. The existing spec is kept as it is,
    /// whatever its declaration, as `UsdPrim::CreateAttribute` keeps it.
    ///
    /// OpenUSD: `UsdPrim::CreateAttribute`, `UsdPrim::CreateRelationship`
    /// (`SdfAttributeSpec::New`, `SdfRelationshipSpec::New`).
    ///
    /// Spec: AOUSD Core §7.6.4.1 (attribute declarations), §12.2.4
    /// (properties).
    pub fn declare_property(
        &mut self,
        property: PropertyPath,
        declaration: &PropertyDeclaration,
    ) -> bool {
        let (path, name) = (property.prim_path(), property.property());
        let ty = match declaration.kind {
            PropertyKind::Attribute => match &declaration.type_name {
                Some(ty) => Some(ty.clone()),
                None => return false,
            },
            PropertyKind::Relationship => None,
        };
        if self.holds_property(path, name) {
            return false;
        }
        let mut spec = match &ty {
            Some(ty) => PropertySpec::typed_attribute(ty.clone()),
            None => PropertySpec::relationship(),
        };
        spec.variability = declaration.variability;
        spec.custom = declaration.custom;
        self.transaction
            .create_property(self.target.property(property), spec);
        self.pending.prim_mut(path).created.push((name, ty));
        true
    }

    /// Whether the edit target holds a spec of the property `name` of
    /// `path` as this edit leaves it: one this edit creates, else one the
    /// target layer holds that this edit has not removed.
    fn holds_property(&mut self, path: PathId, name: TokenId) -> bool {
        self.has_created(path, name)
            || (!self.is_removed(path, name) && self.has_local_property(path, name))
    }

    /// Applies a registered API schema by name, including codeless schemas,
    /// and returns the handle authoring the prim.
    ///
    /// Pass `None` for a single-apply schema, or the separate instance name for
    /// a multiple-apply schema (for example `"PipelineSlotAPI"`, `Some("main")`).
    /// A generated Rust type is unnecessary. The stage's registry must already
    /// contain the schema, using this store's token domain; loading a schema
    /// library and its plugin declarations remains the caller's responsibility.
    /// [`layerstack::schema::read_generated_schema`] supports runtime libraries.
    ///
    /// Checks the prim's composed type or a type defined earlier in this edit,
    /// schema kind, application restrictions and instance name. Rejection adds
    /// no operation. Success only collects `apiSchemas` authoring; publish the
    /// finished transaction explicitly. This shares the generated `…Api::apply`
    /// path, so newly applied properties also participate in this edit's schema
    /// overlay. AOUSD Core §13.2.1.2, §13.3.2; OpenUSD `UsdPrim::ApplyAPI`.
    ///
    /// # Errors
    ///
    /// [`ApplySchemaError::CannotEdit`] when [`Self::can_edit`] refuses `path`,
    /// checked first; else [`ApplySchemaError::CannotApply`] when no prim is
    /// there (text naming a path the store has never interned names none)
    /// or the schema may not be applied to it.
    #[doc(alias = "ApplyAPI")]
    #[doc(alias = "UsdPrim::ApplyAPI")]
    pub fn apply_api(
        &mut self,
        path: impl PrimPathArg,
        schema: &str,
        instance: Option<&str>,
    ) -> Result<crate::PrimEdit, ApplySchemaError> {
        let path = self
            .prim_path(path)
            .ok_or(ApplySchemaError::CannotApply(CannotApply::NoSuchPrim))?;
        self.apply(path, schema, instance)?;
        Ok(crate::PrimEdit::from_path_unchecked(path))
    }

    /// Whether this edit may author the prim at `path`. Each path segment must
    /// be a valid prim name. A valid path is editable unless the
    /// edit target is a layer of the stage's local layer stack that maps
    /// `path` to itself and the path is beneath an instance or in a
    /// prototype. The prim need not exist. Every route that names a prim
    /// by path checks this first (see [`CannotEdit`]); a host can ask it
    /// before offering an edit. It walks `path`'s ancestors once and
    /// authors nothing.
    ///
    /// # Errors
    ///
    /// [`CannotEdit::InvalidPrimName`] with the first invalid segment,
    /// [`CannotEdit::BeneathInstance`] with the outermost instance above
    /// `path`, or [`CannotEdit::InPrototype`].
    ///
    /// OpenUSD: `UsdStage::_ValidateEditPrim`, `_ValidateEditPrimAtPath`,
    /// `Usd_InstanceCache::IsPathInPrototype`.
    ///
    /// Spec: AOUSD Core §11.3.3 (scene-graph instancing).
    pub fn can_edit(&self, path: PathId) -> Result<(), CannotEdit> {
        let paths = self.store.paths();
        paths
            .resolve(path)
            .validate_prim_names(self.store.tokens())
            .map_err(CannotEdit::InvalidPrimName)?;
        if !self.stage.has_local_layer(self.target.layer())
            || !self.target.maps_to_itself(path, paths)
        {
            return Ok(());
        }
        let root_name = paths.resolve(path).segments().first().copied();
        if root_name.is_some_and(|name| {
            self.store
                .tokens()
                .resolve(name)
                .starts_with("__Prototype_")
        }) {
            return Err(CannotEdit::InPrototype);
        }
        // The last instance found walking up is the outermost.
        let mut instance = None;
        let mut at = paths.parent(path);
        while let Some(ancestor) = at {
            if self
                .stage_prim(ancestor)
                .is_some_and(layerstack::Prim::is_instance)
            {
                instance = Some(ancestor);
            }
            at = paths.parent(ancestor);
        }
        match instance {
            Some(instance) => Err(CannotEdit::BeneathInstance { instance }),
            None => Ok(()),
        }
    }

    /// Defines the prim at `path` as the typed schema named `schema`, and
    /// its undefined ancestors, as OpenUSD's `UsdStage::DefinePrim` does,
    /// and returns the handle authoring it. The schema need not have a
    /// generated Rust type; a concrete schema's `define` (`Mesh::define`) is
    /// this with its name. Pass absolute prim path text or a path ID. An
    /// empty `schema` defines the prim without giving it a type.
    ///
    /// Walking from the root prim down to `path`, each ancestor that is
    /// not defined, on the edit's stage or earlier in this edit, gets the
    /// `def` specifier in the edit target, and no type. The prim itself
    /// gets `def` and the type when it is not defined or `schema` is not
    /// its type name (the composed one, or the last this edit gives it);
    /// otherwise nothing is authored. A spec the target lacks is created,
    /// its missing ancestor specs as `over`s, and an existing one, such as
    /// an `over`, is changed in place. So `/A/B` with `/A` undefined
    /// authors a `def "A"` holding a `def Xform "B"`, and a prim already defined
    /// as `schema`, in any layer, authors nothing. The pseudo-root (`/`)
    /// is never authored.
    ///
    /// The prim is authored beneath an inactive or unloaded ancestor too,
    /// as OpenUSD authors it; it stays off the stage until the ancestor is
    /// active and loaded (OpenUSD then reports that it failed to define
    /// it).
    ///
    /// # Errors
    ///
    /// [`CannotEdit::InvalidPath`] for malformed prim path text, or the
    /// refusals of [`Self::can_edit`] for an interned path. A refusal authors
    /// nothing.
    ///
    /// OpenUSD: `UsdStage::DefinePrim`, `_DefinePrim`,
    /// `_IsValidPathForCreatingPrim` (`pxr/usd/usd/stage.cpp`).
    ///
    /// Spec: AOUSD Core §7.6 (specifier field), §11.3.3 (instancing),
    /// §11.5 (defined prims), §12.2.1 (specifier resolution), §13.3.1
    /// (typed schemas).
    #[doc(alias = "DefinePrim")]
    #[doc(alias = "UsdStage::DefinePrim")]
    pub fn define_prim(
        &mut self,
        path: impl PrimPathArg,
        schema: &str,
    ) -> Result<crate::PrimEdit, CannotEdit> {
        let path = self.intern_authoring_path(path)?;
        self.can_edit(path)?;
        let type_name = (!schema.is_empty()).then(|| self.store.tokens().intern(schema));
        // Keep only missing ancestors. Siblings under an existing parent
        // need no scratch allocation. A defined prim can have an undefined
        // ancestor, so always walk to the pseudo-root.
        let paths = self.store.paths();
        if let Some(mut ancestor) = paths.parent(path) {
            let mut missing = Vec::new();
            while let Some(parent) = paths.parent(ancestor) {
                if !self.is_defined(ancestor) {
                    missing.push(ancestor);
                }
                ancestor = parent;
            }
            for ancestor in missing.into_iter().rev() {
                self.author_def(ancestor, None);
            }
            let retyped = type_name.is_some_and(|ty| self.type_name(path) != Some(ty));
            if !self.is_defined(path) || retyped {
                self.author_def(path, type_name);
            }
        }
        Ok(crate::PrimEdit::from_path_unchecked(path))
    }

    /// Makes sure a prim is at `path`, as OpenUSD's
    /// `UsdStage::OverridePrim` does, and returns the handle authoring it.
    ///
    /// `path` may be absolute prim path text or a path ID. A prim already at
    /// `path`, on the stage or earlier in this edit
    /// (defined, overridden, an `over`, a class, a prim of any specifier),
    /// is left as it is: nothing is authored, so a `def` stays a `def`.
    /// Otherwise the edit target gets an `over` spec at `path`, its
    /// missing ancestor specs as `over`s too, and no type; a spec the
    /// target already holds (beneath an inactive prim, where the stage
    /// has no prim) is kept as it is. The pseudo-root (`/`) is never
    /// authored. To give the prim a type, define it
    /// ([`Self::define_prim`]) or author its type name in a transaction
    /// ([`Self::append`]).
    ///
    /// A prim authored beneath an inactive or unloaded ancestor stays off
    /// the stage until the ancestor is active and loaded, as in OpenUSD.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::define_prim`]. A refusal authors nothing.
    ///
    /// OpenUSD: `UsdStage::OverridePrim`, `_IsValidPathForCreatingPrim`,
    /// `SdfCreatePrimInLayer` (`pxr/usd/usd/stage.cpp`).
    ///
    /// Spec: AOUSD Core §7.6 (specifier field), §11.3.3 (instancing),
    /// §12.2.1 (specifier resolution).
    #[doc(alias = "OverridePrim")]
    #[doc(alias = "UsdStage::OverridePrim")]
    pub fn override_prim(&mut self, path: impl PrimPathArg) -> Result<crate::PrimEdit, CannotEdit> {
        let path = self.intern_authoring_path(path)?;
        self.can_edit(path)?;
        if self.store.paths().parent(path).is_some()
            && !self.exists(path)
            && !self.target_holds_prim_spec(path)
        {
            self.transaction
                .create_prim(self.target.prim(path), Specifier::Over, None);
            self.pending.mark_override(path);
        }
        Ok(crate::PrimEdit::from_path_unchecked(path))
    }

    /// Makes the prim at `path` a class, as OpenUSD's
    /// `UsdStage::CreateClassPrim` does, and returns the handle authoring
    /// it.
    ///
    /// `path` may be absolute prim path text or a path ID.
    ///
    /// Nothing is authored when the prim is abstract: a class, or beneath
    /// one, on the stage or as this edit leaves it (so an `over` inside a
    /// class stays an `over`). Otherwise the prim is defined as
    /// [`Self::define_prim`] defines it without a type (each undefined
    /// ancestor gets `def`), and its spec in the edit target gets the
    /// `class` specifier, keeping any type it has: an `over` becomes a
    /// `class`, and a new `/Group/Base` authors a `def "Group"` holding a
    /// `class "Base"`.
    ///
    /// One difference from OpenUSD: beneath an inactive or unloaded
    /// ancestor, the prim's spec gets `class` too, and stays off the stage
    /// until the ancestor is active and loaded. OpenUSD authors `def` there
    /// and fails before it sets `class`, leaving a defined prim where a
    /// class was asked for.
    ///
    /// # Errors
    ///
    /// [`ClassPrimError::NotLocal`] for a target outside the stage's local
    /// layer stack that maps every path to itself; then
    /// [`ClassPrimError::CannotEdit`] for malformed text or a path
    /// [`Self::can_edit`] refuses;
    /// then [`ClassPrimError::DefinedNotClass`] when a defined prim that
    /// is not a class is at `path`. A refusal authors nothing.
    ///
    /// OpenUSD: `UsdStage::CreateClassPrim`, `_DefinePrim`,
    /// `UsdPrim::IsAbstract` (`pxr/usd/usd/stage.cpp`).
    ///
    /// Spec: AOUSD Core §7.6 (specifier field), §11.5 (defined prims),
    /// §12.2.1 (specifier resolution).
    #[doc(alias = "CreateClassPrim")]
    #[doc(alias = "UsdStage::CreateClassPrim")]
    pub fn create_class_prim(
        &mut self,
        path: impl PrimPathArg,
    ) -> Result<crate::PrimEdit, ClassPrimError> {
        if self.target.has_root_identity() && !self.stage.has_local_layer(self.target.layer()) {
            return Err(ClassPrimError::NotLocal);
        }
        let path = self.intern_authoring_path(path)?;
        self.can_edit(path)?;
        let specifier = self.specifier(path);
        if specifier.is_some_and(|specifier| specifier != Specifier::Class)
            && self.is_defined_specifier(path)
        {
            return Err(ClassPrimError::DefinedNotClass);
        }
        let abstract_ = specifier.is_some()
            && core::iter::successors(Some(path), |at| self.store.paths().parent(*at))
                .any(|at| self.specifier(at) == Some(Specifier::Class));
        if !abstract_ {
            self.define_prim(path, "")?;
            self.transaction
                .set_specifier(self.target.prim(path), Specifier::Class);
            self.pending.mark_defining(path, Specifier::Class);
        }
        Ok(crate::PrimEdit::from_path_unchecked(path))
    }

    /// The specifier the prim at `path` resolves, as this edit leaves it;
    /// `None` where no prim is. The pseudo-root's is `def`.
    ///
    /// Spec: AOUSD Core §12.2.1 (specifier resolution).
    fn specifier(&self, path: PathId) -> Option<Specifier> {
        let pending = self.pending.prim(path);
        if pending.is_defined() {
            pending.specifier
        } else if self.store.paths().parent(path).is_none() {
            Some(Specifier::Def)
        } else if let Some(prim) = self.stage_prim(path) {
            Some(prim.specifier())
        } else {
            pending.specifier
        }
    }

    /// Whether the prim at `path` is defined, as `UsdPrim::IsDefined`
    /// reads it: [`Self::is_defined`], and the pseudo-root.
    fn is_defined_specifier(&self, path: PathId) -> bool {
        self.store.paths().parent(path).is_none() || self.is_defined(path)
    }

    /// Whether the edit target's layer holds a prim spec at the path
    /// `path` maps to there.
    fn target_holds_prim_spec(&self, path: PathId) -> bool {
        let Some(mapped) = self.target.map_to_spec_path(path, self.store.paths()) else {
            return false;
        };
        let Some(layer) = self.store.layer(self.target.layer()) else {
            return false;
        };
        if !mapped.variant_chain().is_empty() {
            return layer.variant_spec_at(&mapped, self.store.paths()).is_some();
        }
        layer.prim_specs(mapped.prim_path()).any(|spec| {
            layerstack::SpecPath::from_variant_selection_sites(
                mapped.prim_path(),
                spec.outer_variant_sites(),
                self.store.paths(),
            ) == mapped
        })
    }

    /// Whether the prim at `path` resolves a defining specifier (`def` or
    /// `class`) on the edit's stage, or this edit gives it one. Its
    /// ancestors' specifiers are not considered: defining a prim defines
    /// them first.
    ///
    /// Spec: AOUSD Core §11.5, §12.2.1.
    fn is_defined(&self, path: PathId) -> bool {
        self.pending.prim(path).is_defined()
            || self
                .stage_prim(path)
                .is_some_and(|prim| matches!(prim.specifier(), Specifier::Def | Specifier::Class))
    }

    /// Gives the prim at `path` the `def` specifier and, if given, the type
    /// `type_name` in the edit target, creating its spec if needed.
    ///
    /// OpenUSD: `SdfCreatePrimInLayer`, `SdfPrimSpec::SetSpecifier`,
    /// `SetTypeName`.
    fn author_def(&mut self, path: PathId, type_name: Option<TokenId>) {
        let at = self.target.prim(path);
        self.transaction.set_specifier(at.clone(), Specifier::Def);
        if let Some(type_name) = type_name {
            self.transaction.set_type_name(at, type_name);
            self.pending.prim_mut(path).type_name = Some(type_name);
        }
        self.pending.mark_defining(path, Specifier::Def);
    }

    /// Collects a fallible child group. Success appends its transaction; an error
    /// discards every child edit and restores the parent's schema overlay.
    /// Nested groups follow the same rule. Interned tokens and paths remain in
    /// the store; layer content changes only when the finished batch is applied.
    pub fn group<T, E>(
        &mut self,
        collect: impl FnOnce(&mut SchemaEdit<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut transaction = Transaction::new();
        transaction.expect_edit_target(&self.target);
        let mut child = SchemaEdit {
            stage: self.stage,
            store: &mut *self.store,
            target: self.target.clone(),
            transaction,
            pending: self.pending.child(),
            name_buffer: core::mem::take(&mut self.name_buffer),
            last_family: self.last_family,
        };
        let result = collect(&mut child);
        self.name_buffer = child.name_buffer;
        self.last_family = child.last_family;
        let result = result?;
        self.transaction.append(child.transaction);
        let local = child.pending.local;
        self.pending.absorb(local);
        Ok(result)
    }

    /// The scene interner used to encode values collected by this edit.
    pub fn tokens(&mut self) -> &TokenInterner {
        self.store.tokens()
    }

    /// Borrows the composed scene the edit started from. Use this to inspect
    /// existing opinions, such as the reference list on the target layer.
    ///
    /// Pending operations are not composed into this view. To inspect a
    /// pending definition or declaration, use [`Self::is_a`] or
    /// [`Self::attribute_type`] on the edit itself.
    #[must_use]
    pub fn scene(&self) -> crate::Scene<'_> {
        crate::Scene::new(self.stage, self.store)
    }

    #[cfg(feature = "usd-geom")]
    pub(crate) fn inspect_authoring(
        &mut self,
        path: PathId,
        name: &str,
        time: Time,
    ) -> Result<layerstack::AuthoringInspection, layerstack::AuthoringInspectionError> {
        let name = self.tokens().intern(name);
        self.stage.inspect_property_authoring(
            &mut *self.store,
            PropertyPath::new(path, name),
            &self.target,
            time.into(),
        )
    }

    /// Whether a pending definition supplies a new local site whose value
    /// would have no existing competing source in this snapshot.
    #[cfg(feature = "usd-geom")]
    pub(crate) fn has_pending_local_site(&self, path: PathId, time: Time) -> bool {
        let paths = self.store.paths();
        let layer = self.target.layer();
        if !self.pending.prim(path).is_defined()
            || !self.target.has_root_identity()
            || !self.target.maps_to_itself(path, paths)
            || !self.stage.has_local_layer(layer)
            || self.store.layer(layer).is_none()
            || self.stage.dangling_kind(TargetPath::Prim(path), paths)
                != Some(layerstack::DanglingKind::NoPrim)
            || self
                .stage
                .composition_errors()
                .iter()
                .any(|error| matches!(error, layerstack::CompositionError::LimitExceeded(_)))
        {
            return false;
        }

        let mut ancestors = core::iter::successors(paths.parent(path), |&at| paths.parent(at))
            .filter_map(|at| self.stage_prim(at));
        let Some(parent) = ancestors.next() else {
            return false;
        };
        let suffix = &paths.resolve(path).segments()[paths.resolve(parent.path()).depth()..];
        // A relocation source can be absent even though a new local spec
        // there would be prohibited (AOUSD Core §10.3.2.6).
        let relocated = parent.composition_graph().nodes().any(|(_, node)| {
            let site = paths.resolve(node.site().prim_path()).join(suffix);
            node.layers()
                .filter_map(|id| self.store.layer(id))
                .any(|layer| {
                    layer
                        .relocates()
                        .iter()
                        .any(|entry| paths.resolve(entry.source).is_prefix_of(&site))
                })
        });
        if relocated {
            return false;
        }
        // Value clips inherited from ancestors can supply a numeric value
        // even without an existing prim in the stage (AOUSD Core §12.3.7).
        !matches!(time, Time::At { .. })
            || core::iter::once(parent)
                .chain(ancestors)
                .all(|prim| prim.metadata_opinions("clips").is_empty())
    }

    /// Reserves a child name against composed prims and earlier definitions in
    /// this transaction. Interning a path alone does not occupy its name.
    #[cfg(feature = "usd-geom")]
    pub(crate) fn unique_child_path(&mut self, parent: PathId, base: &str) -> Option<PathId> {
        let parsed =
            layerstack::Path::parse_absolute(&alloc::format!("/{base}"), self.store.tokens())
                .ok()?;
        if parsed.depth() != 1 {
            return None;
        }
        let parent = self.store.paths().resolve(parent).clone();
        for suffix in 0_u64.. {
            let name = if suffix == 0 {
                String::from(base)
            } else {
                alloc::format!("{base}_{suffix}")
            };
            let token = self.store.tokens().intern(name);
            let path = parent.join(&[token]);
            if let Some(id) = self.store.paths().lookup(&path) {
                if self.exists(id) {
                    continue;
                }
                return Some(id);
            }
            return Some(self.store.paths().intern(path));
        }
        None
    }

    /// The interned path of `parent`'s child `name`.
    #[cfg(any(feature = "usd-geom", feature = "usd-mtlx"))]
    pub(crate) fn child_path(&mut self, parent: PathId, name: TokenId) -> PathId {
        let path = self.store.paths().resolve(parent).join(&[name]);
        self.store.paths().intern(path)
    }

    /// The target site's authored metadata, never a flattened composed list.
    #[cfg(feature = "usd-geom")]
    pub(crate) fn local_prim_metadata(&mut self, path: PathId, name: &str) -> Option<FieldValue> {
        let name = self.tokens().intern(name);
        if let Some((_, value)) = self
            .pending
            .prim(path)
            .other()
            .metadata
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
        {
            return Some(value.clone());
        }
        let mapped = self.target.map_to_spec_path(path, self.store.paths())?;
        let layer = self.store.layer(self.target.layer())?;
        let fields = if !mapped.variant_chain().is_empty() {
            &layer.variant_spec_at(&mapped, self.store.paths())?.fields
        } else {
            &layer
                .prim_specs(mapped.prim_path())
                .find(|spec| {
                    layerstack::SpecPath::from_variant_selection_sites(
                        mapped.prim_path(),
                        spec.outer_variant_sites(),
                        self.store.paths(),
                    ) == mapped
                })?
                .fields
        };
        entries::field(fields, name).cloned()
    }

    #[cfg(feature = "usd-geom")]
    pub(crate) fn set_prim_metadata(&mut self, path: PathId, name: &str, value: FieldValue) {
        let name = self.tokens().intern(name);
        self.transaction
            .set_metadata(self.target.prim(path), name, value.clone());
        self.pending
            .prim_mut(path)
            .other_mut()
            .metadata
            .push((name, value));
    }

    fn property(&mut self, path: PathId, name: &str) -> layerstack::edit::Address {
        let name = self.store.tokens().intern(name);
        self.target.property(PropertyPath::new(path, name))
    }

    fn has_created(&self, path: PathId, name: TokenId) -> bool {
        self.pending
            .prim(path)
            .created
            .iter()
            .any(|(created, _)| *created == name)
    }

    fn is_removed(&self, path: PathId, name: TokenId) -> bool {
        self.pending.prim(path).other().removed.contains(&name)
    }

    fn pending_default(&self, path: PathId, name: TokenId) -> Option<&Value> {
        self.pending
            .prim(path)
            .defaults
            .iter()
            .rev()
            .find_map(|(key, value)| (*key == name).then_some(value))
    }

    /// Whether a prim is at `path`: on the stage, or defined or
    /// overridden earlier in this edit. Edit handles and `apply` author
    /// only such prims, so no edit manufactures an `over` for a prim that
    /// does not exist.
    ///
    /// OpenUSD: authoring through an invalid `UsdPrim` fails.
    pub(crate) fn exists(&self, path: PathId) -> bool {
        self.stage_prim(path).is_some() || self.pending.prim(path).specifier.is_some()
    }

    /// The parent of the prim at `path`; `None` for the pseudo-root.
    #[cfg(feature = "usd-geom")]
    pub(crate) fn parent(&self, path: PathId) -> Option<PathId> {
        self.store.paths().parent(path)
    }

    /// The children of the prim at `path` as this edit leaves them: the
    /// stage's, inactive ones included, in composed order, then those this
    /// edit defines, in the order it defines them, then those it only
    /// overrides.
    ///
    /// OpenUSD: `UsdPrim::GetAllChildren`.
    #[cfg(feature = "usd-geom")]
    pub(crate) fn all_children(&self, path: PathId) -> Vec<PathId> {
        let mut children: Vec<PathId> = self
            .stage_prim(path)
            .map(|prim| prim.all_children().map(layerstack::Prim::path).collect())
            .unwrap_or_default();
        self.pending.for_each_placed(&mut |defined| {
            if self.store.paths().parent(defined) == Some(path) && !children.contains(&defined) {
                children.push(defined);
            }
        });
        children
    }

    /// The prim at `path` on the edit's stage, as it was before this edit.
    fn stage_prim(&self, path: PathId) -> Option<layerstack::Prim<'_>> {
        self.stage.prim(path, &*self.store)
    }

    /// The property at `path` on the edit's stage, as it was before this
    /// edit.
    fn stage_property(&self, path: PropertyPath) -> Option<layerstack::Property<'_>> {
        self.stage.view(&*self.store).property(path)
    }

    fn intern_authoring_path(&self, path: impl PrimPathArg) -> Result<PathId, CannotEdit> {
        path.intern_prim_path(self.store.paths(), self.store.tokens())
            .map_err(CannotEdit::InvalidPath)
    }

    /// The interned prim path `path` names: text (`"/World/Rock"`) or an
    /// id. `None` for text that is not a well-formed absolute prim path, or
    /// that the store has not interned, which no prim of this edit or its
    /// stage has. Looking a path up never interns it.
    #[must_use]
    pub fn prim_path(&self, path: impl PrimPathArg) -> Option<PathId> {
        path.prim_path(self.store.paths(), self.store.tokens())
    }

    /// Parses and interns an absolute prim or property target in this
    /// edit's store. Targets may refer to a spec that does not yet exist
    /// (AOUSD Core §7.6.5.1.1).
    ///
    /// # Errors
    /// Returns the path syntax error for an invalid target.
    pub fn parse_target(&self, text: &str) -> Result<TargetPath, layerstack::TargetPathError> {
        TargetPath::parse(text, self.store.tokens(), self.store.paths())
    }

    /// Whether the prim at `path` is of the typed schema `schema`, or of
    /// one derived from it (`IsA`), as this edit leaves it: the type of its
    /// last [`Self::define_prim`] in this edit, else its type on the stage.
    /// `false` when no prim is there, when it has no type, or when the
    /// stage has no schema registry. A type authored by other means, such
    /// as a raw [`Transaction`] edit, is not seen until it is applied.
    ///
    /// OpenUSD: `UsdPrim::IsA`.
    ///
    /// Spec: AOUSD Core §13.3.1 (typed schemas).
    #[must_use]
    pub fn is_a(&self, path: PathId, schema: &str) -> bool {
        let tokens = self.store.tokens();
        let Some(schema) = tokens.lookup(schema) else {
            return false;
        };
        match self.pending.prim(path).type_name {
            Some(_) => self.typed_as(path).is_some_and(|ty| {
                self.stage
                    .schemas()
                    .is_some_and(|registry| registry.is_a(ty, schema))
            }),
            None => self
                .stage_prim(path)
                .and_then(layerstack::Prim::definition)
                .is_some_and(|definition| definition.is_a(schema)),
        }
    }

    /// The prim's type as this edit leaves it.
    fn type_name(&self, path: PathId) -> Option<TokenId> {
        self.pending.prim(path).type_name.or_else(|| {
            self.stage_prim(path)
                .and_then(layerstack::Prim::type_name_token)
        })
    }

    /// The concrete typed schema the prim is typed by as this edit leaves
    /// it: its type when that names one, else the stage's
    /// `fallbackPrimTypes` substitute for it (an untyped prim's included),
    /// read from the layers as they are now, as composition maps it.
    /// `None` for a typeless prim, which includes one of an abstract or
    /// unknown type no fallback maps.
    ///
    /// Spec: AOUSD Core §13.2.1.1 (`fallbackPrimTypes`), §13.3.1 (typed
    /// schemas).
    fn typed_as(&self, path: PathId) -> Option<TokenId> {
        let registry = self.stage.schemas()?;
        let type_name = self.type_name(path);
        if let Some(ty) = type_name
            && registry
                .schema(ty)
                .is_some_and(|schema| schema.kind == SchemaKind::ConcreteTyped)
        {
            return Some(ty);
        }
        self.stage
            .fallback_prim_type(type_name.unwrap_or(TokenId::EMPTY), &*self.store)
    }

    /// The strongest declaration supplies the kind, type and variability
    /// used to create a spec. No setter needs composed fallback metadata.
    ///
    /// Spec: AOUSD Core §13.3.2.3 (the prim definition).
    fn definition(&self, path: PathId, name: TokenId) -> Option<&'s PropertyDefinition> {
        let registry = self.stage.schemas()?;
        let type_name = self.typed_as(path);
        let pending = self.pending.prim(path);
        let applied = self.with_stage_applications(path, &pending.applied);
        let tokens = self.store.tokens();
        // A borrowed list has no stronger applications from the stage. For
        // disjoint instances we can try the one just applied first, after
        // the typed declaration. Older handles still see all earlier entries.
        if let Cow::Borrowed(entries) = applied
            && entries.len() > 1
            && pending.disjoint
        {
            let (older, newest) = entries.split_at(entries.len() - 1);
            return registry
                .strongest_property_definition(type_name, newest, name, tokens)
                .or_else(|| registry.strongest_property_definition(None, older, name, tokens));
        }
        registry.strongest_property_definition(type_name, &applied, name, tokens)
    }

    /// The prim's composed `apiSchemas` entries, then those this edit
    /// applies to it.
    ///
    /// Spec: AOUSD Core §13.2.1.2 (`apiSchemas`).
    fn applied_names(&self, path: PathId) -> Cow<'_, [TokenId]> {
        self.with_stage_applications(path, &self.pending.prim(path).applied)
    }

    fn with_stage_applications<'a>(
        &self,
        path: PathId,
        pending: &'a [TokenId],
    ) -> Cow<'a, [TokenId]> {
        match self
            .stage_prim(path)
            .and_then(|prim| prim.metadata("apiSchemas"))
            .map(|resolved| resolved.value)
        {
            Some(ResolvedValue::TokenList(mut applied)) if !applied.is_empty() => {
                applied.extend_from_slice(pending);
                Cow::Owned(applied)
            }
            _ => Cow::Borrowed(pending),
        }
    }

    /// Checks that a name supplied at runtime has a declaration before a value
    /// is queued. Pending declarations include those visible from a parent
    /// group. Also inspect the edit target for specs outside the composed
    /// branch, such as an unselected variant.
    pub(crate) fn write_value(
        &mut self,
        path: PathId,
        name: &str,
        time: Option<f64>,
        value: Value,
    ) -> Result<(), AttributeWriteError> {
        let undeclared = || AttributeWriteError::Undeclared {
            prim: path,
            name: name.into(),
        };
        // A multiple-apply property name may still exist only as a template.
        let token = self.store.tokens().intern(name);
        let property = PropertyPath::new(path, token);
        let pending = self
            .pending
            .prim(path)
            .created
            .iter()
            .rev()
            .find(|(name, _)| *name == token)
            .map(|(_, ty)| match ty {
                Some(_) => (PropertyKind::Attribute, true),
                None => (PropertyKind::Relationship, false),
            });
        let local = (!self.is_removed(path, token) && pending.is_none())
            .then(|| self.local_property(path, token))
            .flatten()
            .map(|spec| (spec.kind, spec.type_name.is_some()));
        let composed = self.composed_declaration(path, token);
        let authored = pending
            .or(local)
            .or_else(|| composed.as_ref().map(|d| (d.kind, d.type_name.is_some())));
        let definition = self.definition(path, token);
        if authored.is_some_and(|(kind, _)| kind == PropertyKind::Relationship)
            || definition.is_some_and(|d| d.kind == PropertyKind::Relationship)
        {
            return Err(AttributeWriteError::NotAnAttribute(property));
        }
        if !authored.is_some_and(|(_, typed)| typed)
            && !composed.is_some_and(|d| d.kind == PropertyKind::Attribute && d.type_name.is_some())
            && !definition.is_some_and(|d| d.type_name.is_some())
        {
            return Err(undeclared());
        }

        let create_from = definition.filter(|_| authored.is_none());
        self.write_attribute_value(property, time, value, create_from);
        Ok(())
    }

    /// Authors `value` for the attribute `name` of `path`, at `time` or as
    /// its default. An attribute no layer authors yet is created as the
    /// prim's schemas define it.
    ///
    /// OpenUSD: `UsdAttribute::Set`, and `UsdPrim::CreateAttribute` with
    /// the definition's type and variability for a schema attribute.
    pub(crate) fn set_value(&mut self, path: PathId, name: &str, time: Option<f64>, value: Value) {
        let token = self.store.tokens().intern(name);
        let property = PropertyPath::new(path, token);
        let authored = self
            .stage_property(property)
            .is_some_and(layerstack::Property::is_authored)
            || self.has_created(path, token);
        let definition = if authored {
            None
        } else {
            self.definition(path, token)
        };
        self.write_attribute_value(property, time, value, definition);
    }

    fn write_attribute_value(
        &mut self,
        property: PropertyPath,
        time: Option<f64>,
        value: Value,
        definition: Option<&PropertyDefinition>,
    ) {
        let at = self.target.property(property);
        let path = property.prim_path();
        let token = property.property();
        match definition.and_then(|d| d.type_name.clone().map(|ty| (ty, d.variability))) {
            Some((ty, variability)) => {
                let mut spec = PropertySpec::typed_attribute(ty.clone());
                spec.variability = variability;
                // The spec is written as given, so its value is mapped
                // into the target layer here, as `Transaction::set_default`
                // maps a stage address's (OpenUSD `_StageValueToFieldXf`).
                let layer_value = self.target.map_to_spec_value(path, &value, &*self.store);
                match time {
                    None => {
                        spec.default = Some(layer_value);
                        self.pending.prim_mut(path).defaults.push((token, value));
                    }
                    Some(time) => {
                        #[cfg(feature = "usd-geom")]
                        self.pending
                            .prim_mut(path)
                            .other_mut()
                            .samples
                            .push(TimeSampleEdit {
                                property,
                                time,
                                value,
                            });
                        let time = self.target.map_to_spec_time(time);
                        spec.time_samples = alloc::vec![(time, layer_value)].into();
                    }
                }
                self.transaction.create_property(at, spec);
                self.pending.prim_mut(path).created.push((token, Some(ty)));
            }
            None => {
                // Track the local declaration before a value op can implicitly
                // create it, so a later metadata edit never queues a duplicate.
                self.ensure_property(property);
                match time {
                    None => {
                        self.pending
                            .prim_mut(path)
                            .defaults
                            .push((token, value.clone()));
                        self.transaction.set_default(at, value)
                    }
                    Some(time) => {
                        #[cfg(feature = "usd-geom")]
                        self.pending
                            .prim_mut(path)
                            .other_mut()
                            .samples
                            .push(TimeSampleEdit {
                                property,
                                time,
                                value: value.clone(),
                            });
                        self.transaction.set_time_sample(at, time, value)
                    }
                };
            }
        }
    }

    /// The default of the attribute `name` of `path` as this edit leaves
    /// it: the last default this edit sets, else the stage's (fallback
    /// included).
    pub(crate) fn default_value(&mut self, path: PathId, name: &str) -> Option<Value> {
        let token = self.store.tokens().intern(name);
        if let Some(value) = self.pending_default(path, token) {
            return Some(value.clone());
        }
        if self.is_removed(path, token) {
            let property = PropertyPath::new(path, token);
            let mapped = self
                .target
                .map_property_to_spec_path(property, self.store.paths());
            if let Some(value) = self
                .stage_property(property)
                .map(layerstack::Property::opinions)
                .into_iter()
                .flatten()
                .filter(|op| {
                    !(op.layer() == self.target.layer() && mapped.as_ref() == Some(&op.spec_path()))
                })
                .filter_map(|op| op.value().as_property()?.default.as_ref())
                .next()
            {
                return Some(value.materialized().clone());
            }
            return self
                .definition(path, token)
                .and_then(|d| d.fallback.clone());
        }
        let attribute = self
            .stage_property(PropertyPath::new(path, token))?
            .as_attribute()?;
        // A typed read leaves out an array that does not decode; the
        // authored value keeps it, for the caller's decode to report.
        let resolved = attribute
            .get(Time::Default)
            .or_else(|| attribute.authored_value(Time::Default))?;
        match resolved.value {
            Value::Dictionary(_) => None,
            value => Some(value),
        }
    }

    /// Whether a default value is authored for the attribute `name` of
    /// `path` as this edit leaves it: one this edit sets, else one a stage
    /// opinion authors. A block authors none. Time samples are not
    /// consulted, so use it for uniform attributes.
    ///
    /// OpenUSD: `UsdAttribute::HasAuthoredValue`, as
    /// `UsdSchemaBase::_CreateAttr` consults it to write sparsely.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn authors_default(&mut self, path: PathId, name: &str) -> bool {
        let token = self.store.tokens().intern(name);
        if let Some(value) = self.pending_default(path, token) {
            return !matches!(value, Value::Blocked);
        }
        !self.is_removed(path, token)
            && crate::PrimView::new(self.scene(), path).has_authored_value(name)
    }

    /// The value of the attribute `name` of `path` at `time` (its default for
    /// `None`) as this edit leaves it, with held interpolation: the samples
    /// this edit sets join the stage's composed sample times, a sample this
    /// edit sets wins at its own time, and before the first sample the first
    /// one answers. Without samples on either side, the default as this edit
    /// leaves it ([`Self::default_value`]) answers.
    ///
    /// OpenUSD: `UsdAttribute::Get` after earlier `Set` calls on the edit
    /// target; AOUSD Core §12.3.2 (time samples), §12.3.4 (held values).
    #[cfg(feature = "usd-geom")]
    pub(crate) fn value_at(
        &mut self,
        path: PathId,
        name: &str,
        time: Option<f64>,
    ) -> Option<Value> {
        let Some(time) = time else {
            return self.default_value(path, name);
        };
        let token = self.store.tokens().intern(name);
        let property = PropertyPath::new(path, token);
        let attribute = self.stage_property(property).and_then(|p| p.as_attribute());
        let stage_times = attribute.map(|a| a.sample_times()).unwrap_or_default();
        let pending: Vec<&TimeSampleEdit> = self
            .pending
            .prim(path)
            .other()
            .samples
            .iter()
            .filter(|sample| sample.property == property)
            .collect();
        if pending.is_empty() {
            if stage_times.is_empty() {
                return self.default_value(path, name);
            }
            return attribute
                .and_then(|a| a.get(Time::held(time)))
                .map(|r| r.value);
        }
        let mut times: Vec<f64> = stage_times;
        times.extend(pending.iter().map(|sample| sample.time));
        sort::sort_by(&mut times, f64::total_cmp);
        let at = times
            .iter()
            .copied()
            .rfind(|&t| t <= time)
            .unwrap_or(times[0]);
        if let Some(sample) = pending.iter().rev().find(|sample| sample.time == at) {
            return Some(sample.value.clone());
        }
        attribute
            .and_then(|a| a.get(Time::held(at)))
            .map(|r| r.value)
    }

    /// Whether the attribute `name` of `path` has an authored value, default
    /// or time samples, as this edit leaves it.
    ///
    /// OpenUSD: `UsdAttribute::HasAuthoredValue`.
    #[cfg(feature = "usd-geom")]
    pub(crate) fn has_authored_value(&mut self, path: PathId, name: &str) -> bool {
        let token = self.store.tokens().intern(name);
        let property = PropertyPath::new(path, token);
        if let Some(value) = self.pending_default(path, token) {
            return !matches!(value, Value::Blocked)
                || self
                    .pending
                    .prim(path)
                    .other()
                    .samples
                    .iter()
                    .any(|s| s.property == property);
        }
        if self
            .pending
            .prim(path)
            .other()
            .samples
            .iter()
            .any(|s| s.property == property)
        {
            return true;
        }
        !self.is_removed(path, token)
            && crate::PrimView::new(self.scene(), path).has_authored_value(name)
    }

    // Resolve declarations after queued removals without hiding other source
    // specs, including weaker opinions of the same property.
    // Spec: AOUSD Core §12.2.2–§12.2.4 (declaration composition).
    fn composed_declaration(&mut self, path: PathId, name: TokenId) -> Option<PropertyDeclaration> {
        if !self.is_removed(path, name) {
            return self
                .stage_property(PropertyPath::new(path, name))?
                .declaration();
        }
        let property = PropertyPath::new(path, name);
        let mapped = self
            .target
            .map_property_to_spec_path(property, self.store.paths());
        let opinions = self.stage_property(property)?.opinions();
        let mut specs = opinions
            .iter()
            .filter(|op| {
                !(op.layer() == self.target.layer() && mapped.as_ref() == Some(&op.spec_path()))
            })
            .filter_map(|op| op.value().as_property());
        let strongest = specs.next()?;
        let mut declaration = PropertyDeclaration {
            kind: strongest.kind,
            type_name: strongest.type_name.clone(),
            variability: strongest.variability,
            custom: strongest.custom,
        };
        for spec in specs {
            if declaration.type_name.is_none() {
                declaration.type_name = spec.type_name.clone();
            }
            declaration.variability = spec.variability;
            declaration.custom |= spec.custom;
        }
        Some(declaration)
    }

    /// The declared type of the attribute `name` of `path` as this edit
    /// leaves it, if the prim has such an attribute: one this edit creates,
    /// else the stage's (an opinion's declaration, else the schema's).
    /// This includes properties from schemas applied earlier in this edit.
    pub fn attribute_type(&mut self, path: PathId, name: &str) -> Option<PropertyType> {
        let token = self.store.tokens().intern(name);
        if let Some((_, ty)) = self
            .pending
            .prim(path)
            .created
            .iter()
            .rev()
            .find(|(n, _)| *n == token)
        {
            return ty.clone();
        }
        if let Some(declared) = self.composed_declaration(path, token) {
            return (declared.kind == PropertyKind::Attribute)
                .then_some(declared.type_name)
                .flatten();
        }
        self.definition(path, token)
            .filter(|d| d.kind == PropertyKind::Attribute)
            .and_then(|d| d.type_name.clone())
    }

    /// Whether the property `name` of `path` is an attribute or a
    /// relationship as this edit leaves it: one this edit creates
    /// (including through [`Self::declare_property`]), else the stage's
    /// composed declaration of it, else the prim's schema definition, as
    /// this edit leaves the prim's type and applied schemas. `None` when
    /// nothing declares or defines it.
    ///
    /// Spec: AOUSD Core §12.2.4 (properties), §13.3.2.3 (the prim
    /// definition).
    pub fn property_kind(&mut self, path: PathId, name: &str) -> Option<PropertyKind> {
        let token = self.store.tokens().intern(name);
        if let Some((_, ty)) = self
            .pending
            .prim(path)
            .created
            .iter()
            .rev()
            .find(|(n, _)| *n == token)
        {
            return Some(if ty.is_some() {
                PropertyKind::Attribute
            } else {
                PropertyKind::Relationship
            });
        }
        self.composed_declaration(path, token)
            .map(|d| d.kind)
            .or_else(|| self.definition(path, token).map(|d| d.kind))
    }

    #[cfg(feature = "usd-shade")]
    pub(crate) fn set_connection_op(
        &mut self,
        path: PathId,
        name: &str,
        op: Option<ListOp<TargetPath>>,
    ) {
        let at = self.property(path, name);
        if let Some(op) = op {
            self.transaction.set_targets(at, op);
        } else {
            self.transaction.clear_targets(at);
        }
    }

    /// Adds `target` to the connections of the attribute `name` of `path`
    /// at `position` in the edit target's list op, which keeps the
    /// connections weaker layers author.
    ///
    /// OpenUSD: `UsdAttribute::AddConnection`.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn add_connection(
        &mut self,
        path: PathId,
        name: &str,
        target: TargetPath,
        position: ListPosition,
    ) {
        let at = self.property(path, name);
        self.transaction.add_target(at, target, position);
    }

    /// Removes `target` from the connections of the attribute `name` of
    /// `path`: from the edit target's explicit list, else as a deletion that
    /// removes it from weaker layers' connections too.
    ///
    /// OpenUSD: `UsdAttribute::RemoveConnection`.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn remove_connection(&mut self, path: PathId, name: &str, target: TargetPath) {
        let at = self.property(path, name);
        self.transaction.remove_target(at, target);
    }

    /// Creates the attribute `name` of `path`, not `custom`, of type `ty`,
    /// with no value.
    ///
    /// OpenUSD: `UsdPrim::CreateAttribute(name, typeName, custom = false)`.
    pub(crate) fn create_attribute(&mut self, path: PathId, name: &str, ty: PropertyType) {
        let token = self.store.tokens().intern(name);
        let at = self.target.property(PropertyPath::new(path, token));
        let mut spec = PropertySpec::typed_attribute(ty.clone());
        spec.custom = false;
        self.transaction.create_property(at, spec);
        self.pending.prim_mut(path).created.push((token, Some(ty)));
    }

    #[cfg(feature = "usd-lux")]
    pub(crate) fn stage_up_axis(&self) -> &str {
        let scene = crate::Scene::new(self.stage, self.store);
        scene.metadata().up_axis().unwrap_or("Y")
    }

    #[cfg(any(feature = "usd-lux", feature = "usd-geom", feature = "usd-shade"))]
    pub(crate) fn create_uniform_attribute(&mut self, path: PathId, name: &str, ty: PropertyType) {
        let token = self.store.tokens().intern(name);
        let at = self.target.property(PropertyPath::new(path, token));
        let mut spec = PropertySpec::typed_attribute(ty.clone());
        spec.custom = false;
        spec.variability = layerstack::Variability::Uniform;
        self.transaction.create_property(at, spec);
        self.pending.prim_mut(path).created.push((token, Some(ty)));
    }

    /// Authors the metadata `key` of the property `name` of `path`, with no
    /// check: the caller knows the field and its type.
    pub(crate) fn set_property_metadata(
        &mut self,
        path: PathId,
        name: &str,
        key: &str,
        value: impl Into<FieldValue>,
    ) {
        let value = value.into();
        let token = self.tokens().intern(name);
        let property = PropertyPath::new(path, token);
        self.ensure_property(property);
        let key = self.tokens().intern(key);
        let at = self.target.property(property);
        self.transaction.set_metadata(at, key, value.clone());
        self.pending
            .prim_mut(path)
            .other_mut()
            .property_metadata
            .push(PropertyMetadataEdit {
                property,
                key,
                value: Some(value),
            });
    }

    /// The metadata `key` of the property `name` of `path` as this edit
    /// leaves it: the last value this edit authors or clears, else the
    /// stage's composed scalar value.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn property_metadata_value(
        &mut self,
        path: PathId,
        name: &str,
        key: &str,
    ) -> Option<Value> {
        let property = PropertyPath::new(path, self.tokens().intern(name));
        let key = self.tokens().intern(key);
        if let Some(edit) = self
            .pending
            .prim(path)
            .other()
            .property_metadata
            .iter()
            .rev()
            .find(|edit| edit.property == property && edit.key == key)
        {
            return match &edit.value {
                Some(FieldValue::Value(value)) => Some(value.clone()),
                _ => None,
            };
        }
        if self.is_removed(path, property.property()) {
            return None;
        }
        match self.stage_property(property)?.metadata(key)?.value {
            ResolvedValue::Scalar(value) => Some(value),
            _ => None,
        }
    }

    /// The relationships of the prim at `path` named `name` or inside its
    /// namespace (`name:…`), as this edit leaves them: the stage's, then
    /// those this edit creates, in that order and without repeats.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn relationships_in(&mut self, path: PathId, name: &str) -> Vec<String> {
        let inside = |candidate: &str| {
            candidate == name
                || candidate
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with(':'))
        };
        let mut names: Vec<String> = self
            .stage_prim(path)
            .map(layerstack::Prim::properties)
            .into_iter()
            .flatten()
            .filter(|property| {
                property
                    .declaration()
                    .map_or_else(|| property.kind(), |declaration| declaration.kind)
                    == PropertyKind::Relationship
            })
            .map(|property| String::from(property.name()))
            .filter(|candidate| inside(candidate))
            .collect();
        let tokens = self.store.tokens();
        for (n, ty) in &self.pending.prim(path).created {
            let created = tokens.resolve(*n);
            if ty.is_none() && inside(created) && !names.iter().any(|n| n == created) {
                names.push(String::from(created));
            }
        }
        names
    }

    /// Checks and authors (`Some`) or clears (`None`) the metadata field
    /// `key` of the property `name` of `path`. See
    /// [`crate::PrimEdit::write_property_metadata`].
    pub(crate) fn author_property_metadata(
        &mut self,
        path: PathId,
        name: &str,
        key: &str,
        value: Option<FieldValue>,
    ) -> Result<(), MetadataError> {
        let kind = self
            .property_kind(path, name)
            .ok_or(MetadataError::NoSuchProperty)?;
        let target = match kind {
            PropertyKind::Attribute => layerstack::MetadataTarget::Attribute,
            PropertyKind::Relationship => layerstack::MetadataTarget::Relationship,
        };
        self.check_metadata(key, target, value.as_ref())?;
        let field = self.tokens().intern(key);
        let property = PropertyPath::new(path, self.tokens().intern(name));
        self.replace_dictionary(TargetPath::Property(property), field, value.as_ref());
        match value {
            Some(value) => self.set_property_metadata(path, name, key, value),
            None => {
                let token = self.tokens().intern(name);
                let property = PropertyPath::new(path, token);
                let key = self.tokens().intern(key);
                // Only a spec this edit or the target layer holds has the
                // field to clear; no spec is created to clear nothing.
                let created = self.has_created(path, token);
                if created || self.has_local_property(path, token) {
                    let at = self.target.property(property);
                    self.transaction.clear_metadata(at, key);
                }
                self.pending
                    .prim_mut(path)
                    .other_mut()
                    .property_metadata
                    .push(PropertyMetadataEdit {
                        property,
                        key,
                        value: None,
                    });
            }
        }
        Ok(())
    }

    /// Checks and authors (`Some`) or clears (`None`) the metadata field
    /// `key` of the prim at `path`. See [`crate::PrimEdit::write_metadata`].
    pub(crate) fn author_prim_metadata(
        &mut self,
        path: PathId,
        key: &str,
        value: Option<FieldValue>,
    ) -> Result<(), MetadataError> {
        if !self.exists(path) {
            return Err(MetadataError::NoSuchPrim);
        }
        self.can_edit(path).map_err(MetadataError::CannotEdit)?;
        self.check_metadata(key, layerstack::MetadataTarget::Prim, value.as_ref())?;
        let name = self.tokens().intern(key);
        self.replace_dictionary(TargetPath::Prim(path), name, value.as_ref());
        let at = self.target.prim(path);
        match value {
            Some(value) => {
                self.transaction.set_metadata(at, name, value.clone());
                #[cfg(feature = "usd-geom")]
                self.pending
                    .prim_mut(path)
                    .other_mut()
                    .metadata
                    .push((name, value));
            }
            None => {
                self.transaction.clear_metadata(at, name);
            }
        }
        Ok(())
    }

    /// Records that a whole-field edit sets the field `key` of `target` to
    /// `value` (`None` clears it), so a later by-key edit in this edit
    /// starts from it rather than from the layer.
    fn replace_dictionary(&mut self, target: TargetPath, key: TokenId, value: Option<&FieldValue>) {
        self.pending
            .prim_mut(target.prim_path())
            .other_mut()
            .dictionaries
            .retain(|(at, field, _)| (*at, *field) != (target, key));
        // Kept as the layer holds it, as a by-key edit's dictionary is.
        let dictionary = match value {
            Some(FieldValue::Value(dictionary @ Value::Dictionary(_))) => self
                .target
                .map_to_spec_value(target.prim_path(), dictionary, &*self.store),
            Some(_) => return,
            None => Value::Dictionary(Vec::new()),
        };
        self.pending
            .prim_mut(target.prim_path())
            .other_mut()
            .dictionaries
            .push((target, key, dictionary));
    }

    /// Sets (`Some`) or erases (`None`) the entry at `key_path` of the
    /// dictionary field `key` of `target` in the edit target, keeping the
    /// other entries the edit target authors; a weaker layer's dictionary
    /// keeps composing under it. Erasing the last entry clears the field.
    ///
    /// OpenUSD: `UsdObject::SetMetadataByDictKey` and
    /// `ClearMetadataByDictKey` (`SdfLayer::SetFieldDictValueByKey`,
    /// `EraseFieldDictValueByKey`). AOUSD Core §7.4, §12.2.5 (dictionary
    /// metadata composes per key).
    pub(crate) fn author_metadata_by_key(
        &mut self,
        target: TargetPath,
        key: &str,
        key_path: &str,
        value: Option<FieldValue>,
    ) -> Result<(), MetadataError> {
        if key_path.split(':').any(str::is_empty) {
            return Err(MetadataError::InvalidKeyPath(key_path.into()));
        }
        self.author_metadata_at_key(target, key, key_path, value)
    }

    /// [`Self::author_metadata_by_key`] for any nonempty `key_path`, an
    /// empty part naming an entry named `""`, as OpenUSD's
    /// `UsdObject::SetMetadataByDictKey` splits the path.
    pub(crate) fn author_metadata_at_key(
        &mut self,
        target: TargetPath,
        key: &str,
        key_path: &str,
        value: Option<FieldValue>,
    ) -> Result<(), MetadataError> {
        if key_path.is_empty() {
            return Err(MetadataError::InvalidKeyPath(key_path.into()));
        }
        let keys: Vec<&str> = key_path.split(':').collect();
        let spec_kind = match target {
            TargetPath::Prim(path) => {
                if !self.exists(path) {
                    return Err(MetadataError::NoSuchPrim);
                }
                self.can_edit(path).map_err(MetadataError::CannotEdit)?;
                layerstack::MetadataTarget::Prim
            }
            TargetPath::Property(path) => {
                let name = String::from(self.tokens().resolve(path.property()));
                match self
                    .property_kind(path.prim_path(), &name)
                    .ok_or(MetadataError::NoSuchProperty)?
                {
                    PropertyKind::Attribute => layerstack::MetadataTarget::Attribute,
                    PropertyKind::Relationship => layerstack::MetadataTarget::Relationship,
                }
            }
        };
        let field = self.tokens().intern(key);
        let mut dictionary = match self
            .pending
            .prim(target.prim_path())
            .other()
            .dictionaries
            .iter()
            .rev()
            .find(|(at, f, _)| (*at, *f) == (target, field))
        {
            Some((_, _, dictionary)) => dictionary.clone(),
            None => self.local_dictionary(target, field),
        };
        let erase = value.is_none();
        if erase && crate::metadata::dictionary_entry_at(&dictionary, key_path).is_none() {
            // Nothing to erase: C++ authors nothing either.
            return Ok(());
        }
        // The dictionary holds the layer's values, so only the entry set
        // is mapped into the target layer, and the whole dictionary is
        // written to the spec as it is (OpenUSD `_SetMetadataImpl` maps
        // the value `SetFieldDictValueByKey` sets).
        let value = value.map(|value| match value {
            FieldValue::Value(value) => FieldValue::Value(self.target.map_to_spec_value(
                target.prim_path(),
                &value,
                &*self.store,
            )),
            other => other,
        });
        set_dictionary_entry(&mut dictionary, &keys, value);
        // The field must take a dictionary: `customData`, `assetInfo`, or
        // one a plugin registers.
        self.check_metadata(key, spec_kind, Some(&FieldValue::Value(dictionary.clone())))?;
        let empty = matches!(&dictionary, Value::Dictionary(entries) if entries.is_empty());
        let at = match target {
            TargetPath::Prim(path) => self.target.prim(path),
            TargetPath::Property(path) => {
                self.ensure_property(path);
                self.target.property(path)
            }
        };
        if erase && empty {
            self.transaction.clear_metadata(at, field);
        } else {
            let at = match target {
                TargetPath::Prim(path) => self.target.map_to_spec_path(path, self.store.paths()),
                TargetPath::Property(path) => self
                    .target
                    .map_property_to_spec_path(path, self.store.paths()),
            }
            .map_or(at, |spec| {
                layerstack::Address::spec(self.target.layer(), spec)
            });
            self.transaction
                .set_metadata(at, field, FieldValue::Value(dictionary.clone()));
        }
        let pending = self.pending.prim_mut(target.prim_path()).other_mut();
        if let TargetPath::Property(property) = target {
            pending.property_metadata.push(PropertyMetadataEdit {
                property,
                key: field,
                value: (!(erase && empty)).then(|| FieldValue::Value(dictionary.clone())),
            });
        }
        pending
            .dictionaries
            .retain(|(at, f, _)| (*at, *f) != (target, field));
        pending.dictionaries.push((target, field, dictionary));
        Ok(())
    }

    /// The field `key` checked for a spec of `target` with the stage's
    /// schema registry ([`layerstack::MetadataField::check_edit`]).
    ///
    /// Spec: AOUSD Core §7.4 (metadata), §7.6 (the fields of each spec).
    fn check_metadata(
        &self,
        key: &str,
        target: layerstack::MetadataTarget,
        value: Option<&FieldValue>,
    ) -> Result<(), MetadataError> {
        layerstack::MetadataField::check_edit(
            key,
            target,
            value,
            self.stage.schemas(),
            self.store.tokens(),
        )
        .map(|_| ())
        .map_err(MetadataError::Field)
    }

    // AOUSD Core §12.2.5: update only the mapped target layer's dictionary;
    // copying a composed dictionary would freeze weaker opinions into this layer.
    #[cfg(feature = "usd-ui")]
    pub(crate) fn update_ui_hint(&mut self, target: TargetPath, keys: &[&str], value: Value) {
        let mut dictionary = self
            .pending
            .prim(target.prim_path())
            .other()
            .ui_hints
            .iter()
            .rev()
            .find(|(at, _)| *at == target)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| self.local_ui_hints(target));
        crate::ui_hints::set_dictionary_path(&mut dictionary, keys, value);
        let hints = &mut self
            .pending
            .prim_mut(target.prim_path())
            .other_mut()
            .ui_hints;
        if let Some((_, previous)) = hints.iter_mut().find(|(at, _)| *at == target) {
            *previous = dictionary.clone();
        } else {
            hints.push((target, dictionary.clone()));
        }
        self.set_ui_metadata(target, "uiHints", dictionary);
    }

    #[cfg(feature = "usd-ui")]
    fn local_ui_hints(&mut self, target: TargetPath) -> Value {
        let key = self.tokens().intern("uiHints");
        self.local_dictionary(target, key)
    }

    /// The dictionary the edit target's layer authors for the field `key`
    /// of `target` (an empty one when it authors none or another value),
    /// never a composed one.
    fn local_dictionary(&mut self, target: TargetPath, key: TokenId) -> Value {
        if let TargetPath::Property(path) = target
            && self.is_removed(path.prim_path(), path.property())
        {
            return Value::Dictionary(Vec::new());
        }
        let mapped = match target {
            TargetPath::Prim(path) => self.target.map_to_spec_path(path, self.store.paths()),
            TargetPath::Property(path) => self
                .target
                .map_property_to_spec_path(path, self.store.paths()),
        };
        let value = mapped.and_then(|mapped| {
            let layer = self.store.layer(self.target.layer())?;
            let fields: &[layerstack::FieldEntry] = if !mapped.variant_chain().is_empty() {
                let variant = layer.variant_spec_at(&mapped, self.store.paths())?;
                match mapped.property() {
                    Some(name) => variant
                        .properties
                        .iter()
                        .find(|p| p.name == name)?
                        .spec
                        .metadata
                        .as_slice(),
                    None => variant.fields.as_slice(),
                }
            } else {
                if self.store.paths().resolve(mapped.prim_path()).depth() == 0 {
                    return None;
                }
                // The branches enclosing the prim, hosted above it.
                let sites: Vec<_> = mapped
                    .variant_selection_sites()
                    .filter(|site| site.host_path != mapped.prim_path())
                    .collect();
                let prim = layer.prim_spec_in(mapped.prim_path(), &sites)?;
                match mapped.property() {
                    Some(name) => prim.property(name)?.metadata.as_slice(),
                    None => prim.fields.as_slice(),
                }
            };
            match entries::field(fields, key)? {
                FieldValue::Value(value @ Value::Dictionary(_)) => Some(value.clone()),
                _ => None,
            }
        });
        value.unwrap_or_else(|| Value::Dictionary(Vec::new()))
    }

    #[cfg(feature = "usd-ui")]
    pub(crate) fn ui_hint(&mut self, target: TargetPath, keys: &[&str]) -> Option<Value> {
        let key = self.store.tokens().lookup("uiHints")?;
        let resolved = match target {
            TargetPath::Prim(path) => self.stage_prim(path).and_then(|prim| prim.metadata(key)),
            TargetPath::Property(path) if self.is_removed(path.prim_path(), path.property()) => {
                let mapped = self
                    .target
                    .map_property_to_spec_path(path, self.store.paths());
                let mut values = self
                    .stage_property(path)
                    .map(layerstack::Property::opinions)
                    .into_iter()
                    .flatten()
                    .filter(|op| {
                        !(op.layer() == self.target.layer()
                            && mapped.as_ref() == Some(&op.spec_path()))
                    })
                    .filter_map(|op| op.value().as_property()?.metadata(key))
                    .peekable();
                // Spec: AOUSD Core §12.2.5: dictionaries combine through
                // weaker opinions, stopping at a block. Removed specs never
                // contribute labels to newly created properties.
                let dictionary =
                    if matches!(values.peek(), Some(FieldValue::Value(Value::Dictionary(_)))) {
                        layerstack::combine_dictionary_chain(
                            values
                                .map_while(|field| {
                                    (!matches!(field, FieldValue::Value(Value::Blocked)))
                                        .then_some(field)
                                })
                                .filter_map(|field| match field {
                                    FieldValue::Value(Value::Dictionary(entries)) => {
                                        Some(entries.as_slice())
                                    }
                                    _ => None,
                                }),
                        )
                    } else {
                        Vec::new()
                    };
                let mut dictionary = dictionary;
                if let Some((_, Value::Dictionary(local))) = self
                    .pending
                    .prim(target.prim_path())
                    .other()
                    .ui_hints
                    .iter()
                    .rev()
                    .find(|(at, _)| *at == target)
                {
                    dictionary = layerstack::combine_dictionaries(local, &dictionary);
                }
                return crate::ui_hints::entry(&Value::Dictionary(dictionary), keys).cloned();
            }
            TargetPath::Property(path) => self
                .stage_property(path)
                .and_then(|property| property.metadata(key)),
        };
        let mut dictionary = match resolved.map(|r| r.value) {
            Some(ResolvedValue::Dictionary(entries)) => entries,
            Some(ResolvedValue::Scalar(Value::Dictionary(entries))) => entries,
            _ => Vec::new(),
        };
        if let Some((_, Value::Dictionary(local))) = self
            .pending
            .prim(target.prim_path())
            .other()
            .ui_hints
            .iter()
            .rev()
            .find(|(at, _)| *at == target)
        {
            dictionary = layerstack::combine_dictionaries(local, &dictionary);
        }
        crate::ui_hints::entry(&Value::Dictionary(dictionary), keys).cloned()
    }

    // A composed property may have no spec in the current target layer.
    // Metadata edits need that local declaration, preserving the composed type.
    fn ensure_property(&mut self, path: PropertyPath) {
        if self.has_created(path.prim_path(), path.property()) {
            return;
        }
        let mapped = self
            .target
            .map_property_to_spec_path(path, self.store.paths());
        let local = mapped.as_ref().is_some_and(|mapped| {
            self.store.layer(self.target.layer()).is_some_and(|layer| {
                if !mapped.variant_chain().is_empty() {
                    layer
                        .variant_spec_at(mapped, self.store.paths())
                        .is_some_and(|v| v.properties.iter().any(|p| p.name == path.property()))
                } else {
                    let sites: Vec<_> = mapped.variant_selection_sites().collect();
                    layer
                        .prim_spec_in(mapped.prim_path(), &sites)
                        .is_some_and(|p| p.property(path.property()).is_some())
                }
            })
        });
        if local && !self.is_removed(path.prim_path(), path.property()) {
            return;
        }
        let declared = self.composed_declaration(path.prim_path(), path.property());
        let definition = self.definition(path.prim_path(), path.property());
        let kind = declared
            .as_ref()
            .map(|d| d.kind)
            .or_else(|| definition.map(|d| d.kind));
        let ty = declared
            .as_ref()
            .and_then(|d| d.type_name.clone())
            .or_else(|| definition.and_then(|d| d.type_name.clone()));
        let mut spec = match kind {
            Some(PropertyKind::Attribute) => match ty.clone() {
                Some(ty) => PropertySpec::typed_attribute(ty),
                None => return,
            },
            Some(PropertyKind::Relationship) => PropertySpec::relationship(),
            None => return,
        };
        spec.variability = declared
            .as_ref()
            .map(|d| d.variability)
            .or_else(|| definition.map(|d| d.variability))
            .unwrap_or(layerstack::Variability::Varying);
        spec.custom = declared.as_ref().is_some_and(|d| d.custom);
        self.transaction
            .create_property(self.target.property(path), spec);
        self.pending
            .prim_mut(path.prim_path())
            .created
            .push((path.property(), ty));
    }

    #[cfg(feature = "usd-ui")]
    pub(crate) fn set_ui_metadata(&mut self, target: TargetPath, key: &str, value: Value) {
        if let TargetPath::Property(path) = target {
            self.ensure_property(path);
        }
        let key = self.tokens().intern(key);
        let at = match target {
            TargetPath::Prim(path) => self.target.prim(path),
            TargetPath::Property(path) => self.target.property(path),
        };
        self.transaction.set_metadata(at, key, value.into());
    }

    #[cfg(feature = "usd-vol")]
    pub(crate) fn valid_field_target(&self, target: TargetPath) -> bool {
        let path = match target {
            TargetPath::Prim(path) => path,
            TargetPath::Property(path) => path.prim_path(),
        };
        !self.store.paths().resolve(path).segments().is_empty()
    }

    /// Creates a local relationship declaration only when needed. Existing
    /// declarations keep their custom qualifier and metadata, including across
    /// reference and variant edit targets and repeated calls within this edit.
    /// OpenUSD: `UsdPrim::CreateRelationship`; AOUSD Core §12.2.4.
    #[cfg(any(feature = "usd-vol", feature = "usd-lux", feature = "usd-shade"))]
    pub(crate) fn ensure_relationship(&mut self, path: PathId, name: &str, custom: bool) {
        let token = self.store.tokens().intern(name);
        if self.has_created(path, token) {
            return;
        }
        if !self.has_local_property(path, token) {
            let mut spec = PropertySpec::relationship();
            spec.custom = self
                .stage_property(PropertyPath::new(path, token))
                .and_then(layerstack::Property::declaration)
                .map_or(custom, |declaration| declaration.custom);
            let at = self.target.property(PropertyPath::new(path, token));
            self.transaction.create_property(at, spec);
        }
        self.pending.prim_mut(path).created.push((token, None));
    }

    #[cfg(feature = "usd-lux")]
    pub(crate) fn is_pseudo_root(&self, path: PathId) -> bool {
        self.store.paths().resolve(path).depth() == 0
    }

    #[cfg(feature = "usd-lux")]
    pub(crate) fn subtree_targets(&self, root: PathId, targets: &[TargetPath]) -> Vec<TargetPath> {
        let paths = self.store.paths();
        let mut targets: Vec<_> = targets
            .iter()
            .copied()
            .filter(|target| {
                paths
                    .resolve(root)
                    .is_prefix_of(paths.resolve(target.prim_path()))
            })
            .collect();
        targets.sort_by_cached_key(|target| target.display(paths, self.store.tokens()));
        targets.dedup();
        targets
    }

    #[cfg(feature = "usd-geom")]
    pub(crate) fn create_relationship(&mut self, path: PathId, name: &str) {
        let name = self.store.tokens().intern(name);
        let at = self.target.property(PropertyPath::new(path, name));
        self.transaction
            .create_property(at, PropertySpec::relationship());
        self.pending.prim_mut(path).created.push((name, None));
    }

    #[cfg(feature = "usd-geom")]
    pub(crate) fn block_attribute(&mut self, path: PathId, name: &str) {
        let name = self.store.tokens().intern(name);
        self.ensure_property(PropertyPath::new(path, name));
        let at = self.target.property(PropertyPath::new(path, name));
        self.transaction.block_attribute(at);
        let pending = self.pending.prim_mut(path);
        pending.defaults.push((name, Value::Blocked));
        if !pending.other().samples.is_empty() {
            pending
                .other_mut()
                .samples
                .retain(|sample| sample.property.property() != name);
        }
    }

    #[cfg(any(feature = "usd-geom", feature = "usd-shade"))]
    pub(crate) fn remove_property(&mut self, path: PathId, name: &str) {
        let name = self.store.tokens().intern(name);
        let at = self.target.property(PropertyPath::new(path, name));
        self.transaction.remove_spec(at);
        let pending = self.pending.prim_mut(path);
        pending.created.retain(|(n, _)| *n != name);
        pending.defaults.retain(|(n, _)| *n != name);
        let other = pending.other_mut();
        other.removed.push(name);
        #[cfg(feature = "usd-geom")]
        other
            .samples
            .retain(|sample| sample.property.property() != name);
        #[cfg(feature = "usd-ui")]
        other
            .ui_hints
            .retain(|(at, _)| *at != TargetPath::Property(PropertyPath::new(path, name)));
    }

    /// Whether the edit target's layer holds a spec for the property
    /// `name` of the prim at `path`.
    fn has_local_property(&self, path: PathId, name: TokenId) -> bool {
        self.local_property(path, name).is_some()
    }

    fn local_property(&self, path: PathId, name: TokenId) -> Option<&PropertySpec> {
        let mapped = self.target.map_to_spec_path(path, self.store.paths())?;
        let layer = self.store.layer(self.target.layer())?;
        let properties = if !mapped.variant_chain().is_empty() {
            layer
                .variant_spec_at(&mapped, self.store.paths())
                .map(|spec| &spec.properties)
        } else {
            layer
                .prim_specs(mapped.prim_path())
                .find(|spec| {
                    layerstack::SpecPath::from_variant_selection_sites(
                        mapped.prim_path(),
                        spec.outer_variant_sites(),
                        self.store.paths(),
                    ) == mapped
                })
                .map(|spec| &spec.properties)
        };
        properties?
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.spec.as_ref())
    }

    /// Creates the relationship `name` of `path` at the edit target, not
    /// `custom`, when the prim's schemas as this edit leaves them define it
    /// and neither the layer nor this edit has a spec for it: OpenUSD's
    /// `Create*Rel`, which stamps the schema definition. The stage knows
    /// no definition for a prim this edit defines or applies a schema to,
    /// and the transaction would create such a spec `custom`, as it creates
    /// a relationship nothing declares.
    ///
    /// OpenUSD: `UsdStage::_CreateNewPropertySpecFromSchema`.
    ///
    /// Spec: AOUSD Core §12.2.4 (properties), §13.3.2.3 (the prim
    /// definition).
    fn define_relationship(&mut self, path: PathId, name: TokenId) {
        if self.has_created(path, name)
            || self
                .definition(path, name)
                .is_none_or(|definition| definition.kind != PropertyKind::Relationship)
            || self.has_local_property(path, name)
        {
            return;
        }
        let at = self.target.property(PropertyPath::new(path, name));
        self.transaction
            .create_property(at, PropertySpec::relationship());
        self.pending.prim_mut(path).created.push((name, None));
    }

    /// Clears the targets the edit target authors on the relationship
    /// `name`, leaving its spec (created as [`Self::ensure_relationship`]
    /// creates it, if needed) with no target opinion.
    /// OpenUSD: `UsdRelationship::ClearTargets(false)`.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn clear_targets(&mut self, path: PathId, name: &str) {
        self.ensure_relationship(path, name, false);
        let token = self.store.tokens().intern(name);
        let at = self.target.property(PropertyPath::new(path, token));
        self.transaction.clear_targets(at);
    }

    /// Sets the `specializes` list op of the prim at `path` in the edit
    /// target; an empty list op clears the field.
    /// OpenUSD: `UsdSpecializes::SetSpecializes`, `ClearSpecializes`.
    #[cfg(feature = "usd-shade")]
    pub(crate) fn set_specializes(&mut self, path: PathId, specializes: ListOp<PathId>) {
        let at = self.target.prim(path);
        if specializes == ListOp::default() {
            self.transaction.clear_specializes(at);
        } else {
            self.transaction.set_specializes(at, specializes);
        }
    }

    /// Authors `targets` as the explicit targets of the relationship `name`.
    pub(crate) fn set_targets(&mut self, path: PathId, name: &str, targets: &[TargetPath]) {
        let token = self.store.tokens().intern(name);
        self.define_relationship(path, token);
        let at = self.target.property(PropertyPath::new(path, token));
        self.transaction
            .set_targets(at, ListOp::explicit(targets.to_vec()));
    }

    /// Adds `target` to the targets of the relationship `name` at
    /// `position`, editing the edit target's list op.
    pub(crate) fn add_target(
        &mut self,
        path: PathId,
        name: &str,
        target: TargetPath,
        position: ListPosition,
    ) {
        let token = self.store.tokens().intern(name);
        self.define_relationship(path, token);
        let at = self.target.property(PropertyPath::new(path, token));
        self.transaction.add_target(at, target, position);
    }

    /// Removes `target` from the targets of the relationship `name`,
    /// deleting it in the edit target's list op.
    pub(crate) fn remove_target(&mut self, path: PathId, name: &str, target: TargetPath) {
        let token = self.store.tokens().intern(name);
        self.define_relationship(path, token);
        let at = self.target.property(PropertyPath::new(path, token));
        self.transaction.remove_target(at, target);
    }

    /// Applies the applied schema `schema` (with `instance` for a
    /// multiple-apply schema) to `path`, if a prim is there (see
    /// [`Self::exists`]) and the schema may be applied to it given its
    /// type (the type this edit defines it with, else its composed type) and
    /// the applied schemas it has (its composed ones and those this edit
    /// applies).
    ///
    /// OpenUSD: `UsdPrim::CanApplyAPI`, then `UsdPrim::ApplyAPI`, both of
    /// which fail for an invalid prim; `ApplyAPI` refuses an instance proxy
    /// or prototype prim (`AddAppliedSchema`, `_CreatePrimSpecForEditing`).
    pub(crate) fn apply(
        &mut self,
        path: PathId,
        schema: &str,
        instance: Option<&str>,
    ) -> Result<(), ApplySchemaError> {
        self.can_edit(path)?;
        if !self.exists(path) {
            return Err(CannotApply::NoSuchPrim.into());
        }
        let registry = self
            .stage
            .schemas()
            .ok_or(CannotApply::NotAnAppliedSchema)?;
        let type_name = self.typed_as(path);
        let tokens = self.store.tokens();
        let cached = self
            .last_family
            .filter(|(id, _)| tokens.resolve(*id) == schema);
        let schema_token = cached.map_or_else(|| tokens.intern(schema), |(id, _)| id);
        check_api_application(
            registry,
            type_name,
            || self.applied_names(path),
            schema_token,
            instance,
            tokens,
        )?;
        let applied = match instance {
            None => schema_token,
            Some(instance) => {
                self.name_buffer.clear();
                self.name_buffer.push_str(schema);
                self.name_buffer.push(':');
                self.name_buffer.push_str(instance);
                tokens.intern(&self.name_buffer)
            }
        };
        let at = self.target.prim(path);
        self.transaction.add_applied_schema(at, applied);
        let pending = self.pending.prim_mut(path);
        pending.disjoint = if instance.is_none_or(|name| name.contains(':')) {
            false
        } else if let Some(&first) = pending.applied.first() {
            pending.disjoint
                && tokens
                    .resolve(first)
                    .strip_prefix(schema)
                    .is_some_and(|rest| rest.starts_with(':'))
        } else if let Some((_, disjoint)) = cached {
            disjoint
        } else {
            let disjoint = !schema.contains([':', '\0'])
                && registry
                    .schema_definition(schema_token)
                    .is_some_and(|def| crate::view::disjoint_instances(def, tokens));
            self.last_family = Some((schema_token, disjoint));
            disjoint
        };
        pending.applied.push(applied);
        Ok(())
    }
}

/// Checks applications against the registry-owned type first. Collect
/// the prim's other APIs and compose their definition only when one of
/// them could satisfy a target restriction the type and its built-ins
/// do not meet. AOUSD Core §13.3.1–§13.3.2.
pub(crate) fn check_api_application<A: AsRef<[TokenId]>>(
    registry: &SchemaRegistry,
    type_name: Option<TokenId>,
    applied: impl FnOnce() -> A,
    schema: TokenId,
    instance: Option<&str>,
    tokens: &TokenInterner,
) -> Result<(), CannotApply> {
    let typeless = PrimDefinition::default();
    let typed = type_name
        .and_then(|name| registry.schema(name))
        .filter(|schema| schema.kind == SchemaKind::ConcreteTyped)
        .and_then(|schema| registry.schema_definition(schema.name))
        .unwrap_or(&typeless);
    let allowed = match registry.can_apply(typed, schema, instance, tokens) {
        Err(CannotApply::NotATarget { allowed }) => allowed,
        result => return result,
    };
    let applied = applied();
    let applied = applied.as_ref();
    if applied.is_empty() {
        return Err(CannotApply::NotATarget { allowed });
    }
    let composed = registry.prepare_prim_definition(type_name, applied, tokens);
    registry.can_apply(&composed, schema, instance, tokens)
}

/// The default value a created property spec holds.
/// Why a prim or property metadata field cannot be authored. Nothing is
/// collected.
///
/// OpenUSD: the errors `UsdObject::SetMetadata` raises.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MetadataError {
    /// No prim is at the path: none is on the stage or defined earlier in
    /// this edit.
    NoSuchPrim,
    /// The prim has no property of that name: none is authored, created
    /// earlier in this edit, or defined by the prim's schemas.
    NoSuchProperty,
    /// The prim is beneath an instance or in a prototype.
    CannotEdit(CannotEdit),
    /// The field cannot be authored on that kind of spec, or the value is
    /// not of its type: unregistered, registered for other kinds of spec,
    /// a field of the spec with its own edit, or a value of another type
    /// ([`layerstack::MetadataEditError`]). A by-key edit of a field that
    /// does not take a dictionary is refused this way.
    Field(layerstack::MetadataEditError),
    /// A dictionary key path with an empty part (`""`, `"a::b"`, `"a:"`).
    InvalidKeyPath(String),
}

impl fmt::Display for MetadataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchPrim => f.write_str("no such prim"),
            Self::NoSuchProperty => f.write_str("no such property"),
            Self::CannotEdit(error) => error.fmt(f),
            Self::Field(error) => error.fmt(f),
            Self::InvalidKeyPath(path) => write!(
                f,
                "`{}` is not a dictionary key path: one of its parts is empty",
                path.escape_debug()
            ),
        }
    }
}

impl core::error::Error for MetadataError {}

/// Sets (`Some`) or erases (`None`) the entry at `keys`, creating the
/// dictionaries on the way to a set and replacing a non-dictionary there;
/// an erase removes the dictionaries it leaves empty, as `VtDictionary::EraseValueAtPath` does.
fn set_dictionary_entry(value: &mut Value, keys: &[&str], replacement: Option<FieldValue>) {
    let Some((key, rest)) = keys.split_first() else {
        return;
    };
    if !matches!(value, Value::Dictionary(_)) {
        if replacement.is_none() {
            return;
        }
        *value = Value::Dictionary(Vec::new());
    }
    let Value::Dictionary(entries) = value else {
        return;
    };
    let position = entries.iter().position(|(name, _)| name.as_ref() == *key);
    if rest.is_empty() {
        match (position, replacement) {
            (Some(i), Some(v)) => entries[i].1 = v,
            (Some(i), None) => {
                entries.remove(i);
            }
            (None, Some(v)) => entries.push((alloc::sync::Arc::from(*key), v)),
            (None, None) => {}
        }
        return;
    }
    let i = match position {
        Some(i) => i,
        None if replacement.is_none() => return,
        None => {
            entries.push((
                alloc::sync::Arc::from(*key),
                Value::Dictionary(Vec::new()).into(),
            ));
            entries.len() - 1
        }
    };
    let erase = replacement.is_none();
    let nested = &mut entries[i].1;
    if !matches!(nested, FieldValue::Value(_)) {
        // A list op on the way: a set replaces it, an erase finds nothing.
        if erase {
            return;
        }
        *nested = Value::Dictionary(Vec::new()).into();
    }
    if let FieldValue::Value(nested) = nested {
        set_dictionary_entry(nested, rest, replacement);
    }
    if erase
        && matches!(&entries[i].1, FieldValue::Value(Value::Dictionary(inner)) if inner.is_empty())
    {
        entries.remove(i);
    }
}

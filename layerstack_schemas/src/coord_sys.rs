// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Coordinate-system bindings with inheritance: the named spaces a prim and
//! its ancestors bind through `CoordSysAPI`, as OpenUSD's
//! `UsdShadeCoordSysAPI::FindBindingsWithInheritance` resolves them.
//!
//! Shading reads a binding such as `worldSpace` or `modelSpace` to project
//! textures or evaluate procedural patterns in that prim's space. A prim
//! binds a name through an applied `CoordSysAPI:<name>` instance and its
//! `coordSys:<name>:binding` relationship; descendants inherit the nearest
//! ancestor's binding of each name. [`CoordSysCache`] shares each ancestor's
//! resolved list across the prims below it.
//!
//! # Non-applied bindings
//!
//! Before `CoordSysAPI` became a multiple-apply schema, a prim bound a
//! name with a plain `coordSys:<name>` relationship and no applied schema.
//! OpenUSD still reads that form through its deprecated
//! `UsdShadeCoordSysAPI` members (`FindBindingsWithInheritance`,
//! `GetLocalBindings`, `HasLocalBindings`), as its process-wide
//! `USD_SHADE_COORD_SYS_IS_MULTI_APPLY` setting chooses; by default it falls
//! back to the non-applied form when no multi-apply binding is found, and
//! prints a warning. Here the setting is a [`CoordSysMode`] each query is
//! given, defaulting to the same fallback, and each binding says which form
//! bound it ([`CoordSysBinding::form`]), so a caller can tell the bindings
//! OpenUSD warns about.
//!
//! An inherited read's fallback is all or nothing: one multi-apply binding
//! on the prim or any ancestor hides every non-applied binding of the prim
//! and its ancestors, whatever their names. A local read falls back when
//! the prim itself has no multi-apply binding. Edits here author only the
//! multi-apply form ([`CoordSysApiEdit::bind`]), so an asset moving off the
//! old form should rebind every name it binds, not just one.

use alloc::{format, string::String, sync::Arc, vec::Vec};

use hashbrown::HashMap;
use layerstack::{PathId, PropertyKind, PropertyPath, TargetPath};

use crate::SchemaEdit;
use crate::diagnostic::{Describe, Names, with_store};
use crate::usd_shade::{CoordSysApi, CoordSysApiEdit};
use crate::view::{Scene, checked_forwarded_targets};

/// The applied schema that binds coordinate systems.
const COORD_SYS_API: &str = "CoordSysAPI";

/// The namespace of the binding relationships.
const COORD_SYS: &str = "coordSys";

/// The binding relationship of the `CoordSysAPI` instance `instance`.
fn binding_relationship(instance: &str) -> String {
    format!("{COORD_SYS}:{instance}:binding")
}

/// Which forms of coordinate-system binding a query reads.
///
/// OpenUSD reads the choice from its process-wide
/// `USD_SHADE_COORD_SYS_IS_MULTI_APPLY` environment setting, once per
/// process, for its deprecated non-applied `UsdShadeCoordSysAPI` members;
/// here it is a value given to each query, so one process may read both
/// ways. Its static `...ForPrim` functions always read the multi-apply form
/// alone, as [`Self::MultiApply`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CoordSysMode {
    /// Only multi-apply bindings: applied `CoordSysAPI:<name>` instances and
    /// their `coordSys:<name>:binding` relationships.
    ///
    /// OpenUSD: `USD_SHADE_COORD_SYS_IS_MULTI_APPLY=True`, and the static
    /// `FindBindingsWithInheritanceForPrim`, `GetLocalBindingsForPrim` and
    /// `HasLocalBindingsForPrim`.
    MultiApply,
    /// Multi-apply bindings; when they bind nothing, the non-applied ones.
    /// A query that inherits falls back only when neither the prim nor any
    /// ancestor has a multi-apply binding.
    ///
    /// OpenUSD: `USD_SHADE_COORD_SYS_IS_MULTI_APPLY=Warn`, its default,
    /// which also warns when it falls back.
    #[default]
    Fallback,
    /// Only non-applied bindings: every authored `coordSys:` relationship,
    /// whatever the prim applies, named by its last namespace component. A
    /// multi-apply `coordSys:<name>:binding` relationship binds the name
    /// `binding`.
    ///
    /// OpenUSD: `USD_SHADE_COORD_SYS_IS_MULTI_APPLY=False`.
    NonApplied,
}

impl CoordSysMode {
    /// Whether the mode reads multi-apply bindings.
    fn reads_multi_apply(self) -> bool {
        self != Self::NonApplied
    }

    /// Whether the mode reads non-applied bindings.
    fn reads_non_applied(self) -> bool {
        self != Self::MultiApply
    }
}

/// The form of a coordinate-system binding: which relationship binds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CoordSysBindingForm {
    /// An applied `CoordSysAPI:<name>` instance's `coordSys:<name>:binding`
    /// relationship.
    MultiApply,
    /// A plain `coordSys:<name>` relationship, the form OpenUSD read before
    /// `CoordSysAPI` became a multiple-apply schema, and still reads
    /// through its deprecated members (see [`CoordSysMode`]).
    NonApplied,
}

impl CoordSysBindingForm {
    /// The relationship that binds the coordinate system `name` in this
    /// form: `coordSys:<name>:binding` or `coordSys:<name>`.
    ///
    /// OpenUSD: the deprecated `UsdShadeCoordSysAPI::GetCoordSysRelationshipName`
    /// gives the non-applied name; the multi-apply one is `GetBindingRel`'s.
    #[doc(alias = "UsdShadeCoordSysAPI::GetCoordSysRelationshipName")]
    #[doc(alias = "GetCoordSysRelationshipName")]
    #[must_use]
    pub fn relationship_name(self, name: &str) -> String {
        match self {
            Self::MultiApply => binding_relationship(name),
            Self::NonApplied => format!("{COORD_SYS}:{name}"),
        }
    }
}

/// One bound coordinate system: its name, the relationship that binds it,
/// the prim (or property) it targets, and the binding's form.
///
/// OpenUSD: `UsdShadeCoordSysAPI::Binding`. For a multi-apply binding its
/// `name` is the relationship's base name (`worldSpace:binding`); here it is
/// the instance name alone (`worldSpace`), and [`Self::base_name`] gives
/// OpenUSD's. For a non-applied binding both are the relationship's last
/// namespace component (`coordSys:worldSpace` names `worldSpace`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoordSysBinding {
    /// The coordinate system's name (`worldSpace`): the `CoordSysAPI`
    /// instance name, or the last namespace component of a non-applied
    /// relationship.
    pub name: Arc<str>,
    /// The relationship that binds it: `coordSys:<name>:binding`, or a
    /// non-applied `coordSys:...:<name>`.
    pub relationship: PropertyPath,
    /// The relationship's first forwarded target: the space's prim.
    pub target: TargetPath,
    /// Which form binds it. A [`CoordSysBindingForm::NonApplied`] binding
    /// is one OpenUSD reads through deprecated members only, and warns
    /// about.
    pub form: CoordSysBindingForm,
}

impl CoordSysBinding {
    /// The name OpenUSD gives the binding: for a multi-apply binding its
    /// relationship's name without the `coordSys:` namespace
    /// (`worldSpace:binding`), for a non-applied one [`Self::name`].
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::Binding::name`, from
    /// `GetBindingBaseName` or `UsdProperty::GetBaseName`.
    #[doc(alias = "GetBindingBaseName")]
    #[must_use]
    pub fn base_name(&self) -> String {
        match self.form {
            CoordSysBindingForm::MultiApply => format!("{}:binding", self.name),
            CoordSysBindingForm::NonApplied => String::from(&*self.name),
        }
    }
}

/// The `CoordSysAPI` instance the property `name` names as a schema path
/// (`coordSys:worldSpace` names `worldSpace`, `coordSys:a:b` names `a:b`),
/// if it is one: it is a well-formed property name (each `:`-separated
/// component an identifier), in the `coordSys:` namespace, and its last
/// component is not `binding`, the schema's own property. The binding
/// relationship `coordSys:worldSpace:binding` names none, and neither does
/// a name no property path could carry (`coordSys:a::b`, `coordSys:9x`).
///
/// OpenUSD: `UsdShadeCoordSysAPI::IsCoordSysAPIPath`, given the path's
/// property name.
#[doc(alias = "UsdShadeCoordSysAPI::IsCoordSysAPIPath")]
#[doc(alias = "IsCoordSysAPIPath")]
#[must_use]
pub fn coord_sys_api_instance_name(name: &str) -> Option<&str> {
    let instance = name.strip_prefix(COORD_SYS)?.strip_prefix(':')?;
    let base = name.rsplit(':').next().unwrap_or(name);
    let well_formed = instance.split(':').all(layerstack::ident::is_identifier);
    (well_formed && base != "binding").then_some(instance)
}

/// `name` without its leading `coordSys:` namespace, or `name` itself when
/// it is not in that namespace: `coordSys:worldSpace:binding` gives
/// `worldSpace:binding`, `coordSys:` the empty name, and `coordSys`,
/// `coordSysX:y` or `other:coordSys:a` are unchanged.
///
/// OpenUSD: the static `UsdShadeCoordSysAPI::GetBindingBaseName`, which is
/// `SdfPath::StripPrefixNamespace(name, "coordSys")`.
#[doc(alias = "UsdShadeCoordSysAPI::GetBindingBaseName")]
#[doc(alias = "GetBindingBaseName")]
#[must_use]
pub fn coord_sys_binding_base_name(name: &str) -> &str {
    name.strip_prefix(COORD_SYS)
        .and_then(|rest| rest.strip_prefix(':'))
        .unwrap_or(name)
}

/// Whether the property `name` may belong to a coordinate-system binding:
/// whether it starts with `coordSys`, as text (so `coordSystem` does too).
///
/// OpenUSD: `UsdShadeCoordSysAPI::CanContainPropertyName`.
#[doc(alias = "UsdShadeCoordSysAPI::CanContainPropertyName")]
#[doc(alias = "CanContainPropertyName")]
#[must_use]
pub fn can_contain_coord_sys_property_name(name: &str) -> bool {
    name.starts_with(COORD_SYS)
}

/// Whether the prim at `path` binds coordinate systems itself, as `mode`
/// reads them: under [`CoordSysMode::MultiApply`] whether it has any
/// `CoordSysAPI` instance applied, bound or not; under
/// [`CoordSysMode::NonApplied`] whether it authors any `coordSys:`
/// relationship, with targets or not; under [`CoordSysMode::Fallback`]
/// either.
///
/// OpenUSD: `UsdShadeCoordSysAPI::HasLocalBindingsForPrim`
/// ([`CoordSysMode::MultiApply`]) and the deprecated `HasLocalBindings`.
#[doc(alias = "UsdShadeCoordSysAPI::HasLocalBindingsForPrim")]
#[doc(alias = "HasLocalBindingsForPrim")]
#[doc(alias = "HasLocalBindings")]
#[must_use]
pub fn has_local_coord_sys_bindings(scene: &Scene<'_>, path: PathId, mode: CoordSysMode) -> bool {
    (mode.reads_multi_apply() && !scene.instances(path, COORD_SYS_API).is_empty())
        || (mode.reads_non_applied()
            && scene.prim(path).is_some_and(|prim| {
                prim.authored_properties_in_namespace(COORD_SYS)
                    .iter()
                    .any(|property| property.kind() == PropertyKind::Relationship)
            }))
}

/// The binding the prim at `path` authors for the instance `name`, applied
/// or not: its relationship's first forwarded target, when forwarding meets
/// no target path error.
///
/// OpenUSD: `rel.GetForwardedTargets(&targets) && !targets.empty()` in
/// `UsdShadeCoordSysAPI`, so a relationship whose forwarding meets an error
/// binds nothing, whatever targets survive it.
fn instance_binding(scene: &Scene<'_>, path: PathId, name: &str) -> Option<CoordSysBinding> {
    let token = scene.store().tokens().lookup(&binding_relationship(name))?;
    let relationship = PropertyPath::new(path, token);
    let target = *checked_forwarded_targets(scene, relationship)?.first()?;
    Some(CoordSysBinding {
        name: Arc::from(name),
        relationship,
        target,
        form: CoordSysBindingForm::MultiApply,
    })
}

/// The multi-apply bindings of the prim at `path`, in applied order.
fn multi_apply_bindings(scene: &Scene<'_>, path: PathId) -> Vec<CoordSysBinding> {
    scene
        .instances(path, COORD_SYS_API)
        .into_iter()
        .filter_map(|name| instance_binding(scene, path, name))
        .collect()
}

/// The non-applied bindings of the prim at `path`: each authored
/// `coordSys:` relationship with a forwarded target and no target path
/// error (as [`instance_binding`] reads one), in property order,
/// named by its last namespace component. Names may repeat
/// (`coordSys:paint`, `coordSys:a:paint`).
///
/// OpenUSD: the loop over `GetAuthoredPropertiesInNamespace("coordSys")` in
/// the deprecated `UsdShadeCoordSysAPI::GetLocalBindings`.
fn non_applied_bindings(scene: &Scene<'_>, path: PathId) -> Vec<CoordSysBinding> {
    let Some(prim) = scene.prim(path) else {
        return Vec::new();
    };
    prim.authored_properties_in_namespace(COORD_SYS)
        .into_iter()
        .filter(|property| property.kind() == PropertyKind::Relationship)
        .filter_map(|property| {
            let relationship = property.path();
            let target = *checked_forwarded_targets(scene, relationship)?.first()?;
            let name = property.name().rsplit(':').next().unwrap_or_default();
            Some(CoordSysBinding {
                name: Arc::from(name),
                relationship,
                target,
                form: CoordSysBindingForm::NonApplied,
            })
        })
        .collect()
}

/// The coordinate systems the prim at `path` binds itself, as `mode` reads
/// them. Multi-apply bindings come in the order the prim's `CoordSysAPI`
/// instances are applied; an instance whose relationship has no target (a
/// blocked binding) binds nothing, and a `coordSys:*:binding` relationship
/// without the applied instance is not a multi-apply binding. Non-applied
/// bindings come in property order, one for each `coordSys:` relationship
/// with a target, so a name may repeat. Under [`CoordSysMode::Fallback`]
/// the non-applied ones are read only when the prim has no multi-apply
/// binding.
///
/// OpenUSD: `UsdShadeCoordSysAPI::GetLocalBindingsForPrim`
/// ([`CoordSysMode::MultiApply`]) and the deprecated `GetLocalBindings`.
#[must_use]
#[doc(alias = "GetLocalBindingsForPrim")]
#[doc(alias = "GetLocalBindings")]
pub fn local_coord_sys_bindings(
    scene: &Scene<'_>,
    path: PathId,
    mode: CoordSysMode,
) -> Vec<CoordSysBinding> {
    match mode {
        CoordSysMode::MultiApply => multi_apply_bindings(scene, path),
        CoordSysMode::NonApplied => non_applied_bindings(scene, path),
        CoordSysMode::Fallback => {
            let bindings = multi_apply_bindings(scene, path);
            if bindings.is_empty() {
                non_applied_bindings(scene, path)
            } else {
                bindings
            }
        }
    }
}

impl CoordSysApi<'_> {
    /// The binding this instance authors on its prim: the first forwarded
    /// target of its `coordSys:<instance>:binding` relationship; `None` for
    /// no relationship or one without targets (a blocked binding). Ancestors
    /// are not consulted ([`CoordSysCache::binding`] inherits). Like C++, it
    /// reads an instance [`Self::from_instance_unchecked`] names whether or
    /// not it is applied.
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::GetLocalBinding`.
    #[doc(alias = "UsdShadeCoordSysAPI::GetLocalBinding")]
    #[doc(alias = "GetLocalBinding")]
    #[must_use]
    pub fn local_binding(&self) -> Option<CoordSysBinding> {
        instance_binding(&self.scene(), self.path(), self.instance())
    }

    /// The name OpenUSD gives this instance's binding: its relationship's
    /// name without the `coordSys:` namespace (`<instance>:binding`).
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::GetBindingBaseName`.
    #[doc(alias = "UsdShadeCoordSysAPI::GetBindingBaseName")]
    #[doc(alias = "GetBindingBaseName")]
    #[must_use]
    pub fn binding_base_name(&self) -> String {
        format!("{}:binding", self.instance())
    }
}

/// Why a coordinate-system binding edit authored nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CoordSysError {
    /// The binding relationship to clear does not exist: neither a layer nor
    /// an applied instance declares it.
    NoBindingRelationship {
        /// The relationship.
        relationship: PropertyPath,
    },
}

impl CoordSysError {
    /// The error in words, the relationship written as its path with
    /// `store`, the store the stage was composed from. `Display` writes the
    /// same with ids.
    #[must_use]
    pub fn display<'a>(
        &'a self,
        store: &'a dyn layerstack::LayerStore,
    ) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for CoordSysError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("cannot clear the coordinate-system binding: ")?;
        match self {
            Self::NoBindingRelationship { relationship } => write!(
                f,
                "{} does not exist; apply the `CoordSysAPI` instance or bind it first",
                names.property(*relationship)
            ),
        }
    }
}

impl core::fmt::Display for CoordSysError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for CoordSysError {}

impl CoordSysApiEdit {
    /// Binds this instance's coordinate system to `target` (the prim whose
    /// space it names, expected to be `Xformable`): authors `target` as the
    /// only, explicit target of `coordSys:<instance>:binding`, creating the
    /// relationship (not `custom`) if needed, whether or not the instance
    /// is applied; apply it ([`CoordSysApi::apply`]) for the binding to
    /// count.
    ///
    /// Only this multi-apply form is authored. OpenUSD's deprecated
    /// `Bind(name, path)` chooses by `USD_SHADE_COORD_SYS_IS_MULTI_APPLY`:
    /// under `True` it applies the instance and authors this form alone;
    /// under `Warn` and `False` it authors a non-applied `custom rel
    /// coordSys:<name>`, and under `Warn` this form too when the instance
    /// is already applied. Every [`CoordSysMode`] but
    /// [`CoordSysMode::NonApplied`] reads this form, the one OpenUSD keeps.
    /// Under the default mode an inherited query at the prim or below then
    /// ignores every non-applied binding (see [`CoordSysMode::Fallback`]).
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::Bind(const SdfPath &)`.
    #[doc(alias = "UsdShadeCoordSysAPI::Bind")]
    #[doc(alias = "Bind")]
    pub fn bind(&self, edit: &mut SchemaEdit<'_>, target: TargetPath) -> &Self {
        let name = binding_relationship(self.instance());
        edit.ensure_relationship(self.path(), &name, false);
        edit.set_targets(self.path(), &name, &[target]);
        self
    }

    /// Blocks this instance's binding: authors an explicit empty target
    /// list, creating the relationship as [`Self::bind`] does, so the name
    /// binds nothing here and is inherited from an ancestor.
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::BlockBinding()`.
    #[doc(alias = "UsdShadeCoordSysAPI::BlockBinding")]
    #[doc(alias = "BlockBinding")]
    pub fn block_binding(&self, edit: &mut SchemaEdit<'_>) -> &Self {
        let name = binding_relationship(self.instance());
        edit.ensure_relationship(self.path(), &name, false);
        edit.set_targets(self.path(), &name, &[]);
        self
    }

    /// Clears this instance's binding in the edit target: with
    /// `remove_spec`, removes the relationship's spec there (dropping any
    /// metadata it authors); otherwise clears its targets and keeps the
    /// spec, creating it if needed, as C++ does. Weaker layers' targets
    /// show through either way.
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::ClearBinding(bool removeSpec)`, which
    /// calls `UsdRelationship::ClearTargets`.
    ///
    /// # Errors
    ///
    /// [`CoordSysError::NoBindingRelationship`] when the relationship does
    /// not exist (C++ returns `false`); nothing is authored.
    #[doc(alias = "UsdShadeCoordSysAPI::ClearBinding")]
    #[doc(alias = "ClearBinding")]
    pub fn clear_binding(
        &self,
        edit: &mut SchemaEdit<'_>,
        remove_spec: bool,
    ) -> Result<&Self, CoordSysError> {
        let name = binding_relationship(self.instance());
        if edit.property_kind(self.path(), &name) != Some(PropertyKind::Relationship) {
            let token = edit.tokens().intern(&name);
            return Err(CoordSysError::NoBindingRelationship {
                relationship: PropertyPath::new(self.path(), token),
            });
        }
        if remove_spec {
            edit.remove_property(self.path(), &name);
        } else {
            edit.clear_targets(self.path(), &name);
        }
        Ok(self)
    }
}

/// What a [`CoordSysCache`] has done since it was made or cleared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CoordSysCacheStats {
    /// Prims whose own bindings were read.
    pub prims_read: usize,
    /// Queries answered from held results.
    pub hits: usize,
}

/// Inherited coordinate-system bindings of many prims, sharing each
/// ancestor's resolved list.
///
/// The caller owns it; nothing is global. It reads bindings as its
/// [`CoordSysMode`] says, [`CoordSysMode::Fallback`] (OpenUSD's default)
/// unless made with [`Self::with_mode`]. It holds results for the
/// [`Scene`] it is queried with; after an edit, [`Self::invalidate`] drops a
/// prim's results and its descendants', and [`Self::clear`] everything.
#[derive(Clone, Debug, Default)]
pub struct CoordSysCache {
    mode: CoordSysMode,
    inherited: HashMap<PathId, Inherited>,
    stats: CoordSysCacheStats,
}

/// The bindings a prim inherits, in each form its cache's mode reads.
///
/// A prim with a multi-apply binding passes it to every descendant, so once
/// `multi_apply` is non-empty the fallback never reads `non_applied` again
/// below; it is left empty there.
#[derive(Clone, Debug, Default)]
struct Inherited {
    multi_apply: Arc<[CoordSysBinding]>,
    non_applied: Arc<[CoordSysBinding]>,
}

/// `own` followed by the bindings of `above` whose names `own` does not
/// bind; within `own` the first binding of a name wins. `above` when `own`
/// is empty.
///
/// OpenUSD: the `nameIsAlreadyBound` checks of
/// `UsdShadeCoordSysAPI::FindBindingsWithInheritance[ForPrim]`.
fn inherit(own: Vec<CoordSysBinding>, above: &Arc<[CoordSysBinding]>) -> Arc<[CoordSysBinding]> {
    if own.is_empty() {
        return above.clone();
    }
    let mut bindings: Vec<CoordSysBinding> = Vec::with_capacity(own.len() + above.len());
    for binding in own.into_iter().chain(above.iter().cloned()) {
        if !bindings.iter().any(|bound| bound.name == binding.name) {
            bindings.push(binding);
        }
    }
    Arc::from(bindings)
}

impl CoordSysCache {
    /// An empty cache reading bindings as OpenUSD does by default
    /// ([`CoordSysMode::Fallback`]).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty cache reading bindings as `mode` says.
    #[must_use]
    pub fn with_mode(mode: CoordSysMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// The forms of binding it reads.
    #[must_use]
    pub fn mode(&self) -> CoordSysMode {
        self.mode
    }

    /// The coordinate systems bound at the prim at `path`: its own bindings
    /// first, then each ancestor's (nearest first) for the names not yet
    /// bound. A blocked binding binds nothing, so the name is inherited from
    /// further up.
    ///
    /// Multi-apply bindings come in applied order. Under
    /// [`CoordSysMode::Fallback`], when neither the prim nor any ancestor
    /// has one, the non-applied bindings come instead, each prim's in
    /// property order, the first of a repeated name winning.
    ///
    /// A path that names no prim binds nothing, as OpenUSD has no prim to
    /// ask; its ancestors' bindings are not its own.
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::FindBindingsWithInheritanceForPrim`
    /// ([`CoordSysMode::MultiApply`]) and the deprecated
    /// `FindBindingsWithInheritance`.
    #[doc(alias = "FindBindingsWithInheritanceForPrim")]
    #[doc(alias = "FindBindingsWithInheritance")]
    pub fn bindings(&mut self, scene: &Scene<'_>, path: PathId) -> Arc<[CoordSysBinding]> {
        if scene.prim(path).is_none() {
            return Arc::from([]);
        }
        // Walk up to the nearest held (or root) result, then resolve down.
        let mut pending = Vec::new();
        let mut at = Some(path);
        let mut above = Inherited::default();
        while let Some(prim) = at {
            if let Some(held) = self.inherited.get(&prim) {
                self.stats.hits += 1;
                above = held.clone();
                break;
            }
            pending.push(prim);
            at = scene.parent(prim);
        }
        for prim in pending.into_iter().rev() {
            self.stats.prims_read += 1;
            let multi_apply = if self.mode.reads_multi_apply() {
                inherit(multi_apply_bindings(scene, prim), &above.multi_apply)
            } else {
                Arc::from([])
            };
            let non_applied = if self.mode.reads_non_applied()
                && (self.mode == CoordSysMode::NonApplied || multi_apply.is_empty())
            {
                inherit(non_applied_bindings(scene, prim), &above.non_applied)
            } else {
                Arc::from([])
            };
            above = Inherited {
                multi_apply,
                non_applied,
            };
            self.inherited.insert(prim, above.clone());
        }
        match self.mode {
            CoordSysMode::MultiApply => above.multi_apply,
            CoordSysMode::NonApplied => above.non_applied,
            CoordSysMode::Fallback if above.multi_apply.is_empty() => above.non_applied,
            CoordSysMode::Fallback => above.multi_apply,
        }
    }

    /// The binding of the coordinate system `name` at the prim at `path`:
    /// the one [`Self::bindings`] lists for that name.
    ///
    /// OpenUSD: `UsdShadeCoordSysAPI::FindBindingWithInheritance`, which
    /// reads only the multi-apply form, as [`CoordSysMode::MultiApply`]
    /// does; OpenUSD has no lookup by name for the non-applied form.
    #[doc(alias = "FindBindingWithInheritance")]
    pub fn binding(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        name: &str,
    ) -> Option<CoordSysBinding> {
        self.bindings(scene, path)
            .iter()
            .find(|binding| &*binding.name == name)
            .cloned()
    }

    /// Drops the results held for the prim at `path` and every prim below
    /// it. Call it for each composed prim an edit changes the applied
    /// `CoordSysAPI` instances, any `coordSys:` relationship (multi-apply or
    /// non-applied) or the `reorder properties` of, which orders the
    /// non-applied bindings. An edit to a spec that references, payloads,
    /// inherits or instancing bring in changes every prim composing it,
    /// instance proxies included: invalidate each prim
    /// [`layerstack::Changes`] names, not only the edited spec's path.
    /// After an edit to a relationship elsewhere that a binding forwards
    /// through, call [`Self::clear`].
    pub fn invalidate(&mut self, scene: &Scene<'_>, path: PathId) {
        let paths = scene.store().paths();
        let changed = paths.resolve(path);
        self.inherited
            .retain(|held, _| !changed.is_prefix_of(paths.resolve(*held)));
    }

    /// Drops everything held, and the statistics; the mode stays.
    pub fn clear(&mut self) {
        self.inherited.clear();
        self.stats = CoordSysCacheStats::default();
    }

    /// What it has computed and reused.
    #[must_use]
    pub fn stats(&self) -> CoordSysCacheStats {
        self.stats
    }
}

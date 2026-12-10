// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Incremental recomposition via `invalidation`.
//!
//! [`LiveStage`] wraps a composed [`Stage`] and owns an
//! [`InvalidationTracker`] to support scoped recomposition: when a layer's
//! opinions change, only the transitively affected prims are recomposed.
//!
//! Callers mark roots, and propagation to transitive dependents happens at
//! drain time during [`LiveStage::recompose`].

use crate::sort;
use crate::sorted::SortedSet;
use alloc::{collections::BTreeSet, sync::Arc, vec::Vec};

#[cfg(test)]
mod as_fresh;
mod controls;
mod mask;
pub use mask::MaskExpansionReport;
mod discovery;
pub use controls::RecompositionWork;
#[cfg(test)]
mod inactive_children;
mod local;
mod notices;
mod restack;
pub use notices::{ChangeCursor, ChangeHistoryError, ChangeNotice, ChangeSubscription};
mod layer_stack_diff;
use layer_stack_diff::*;
mod source_index;
use source_index::*;
#[cfg(test)]
mod tests;

use hashbrown::{HashMap, HashSet};
use invalidation::{Channel, CycleHandling, InvalidationTracker, TraversalScratch};
use smallvec::SmallVec;

use crate::{
    dependency_map::{ArcDependency, CompositionDeps},
    doc::{LayerHandle, LayerId, LayerStore},
    edit::{Applied, Changes, EditError, Transaction},
    expression_variables::VariableReads,
    path::PathId,
    prim_indexing::Boundaries,
    stage::{PopulationMask, Stage, StageOptions},
};

/// Invalidation channel for opinion (field value) edits.
pub(crate) const OPINION_EDIT: Channel = Channel::new(0);

/// A layer's [`Layer::generation`](crate::Layer::generation) and
/// [`Layer::structural_generation`](crate::Layer::structural_generation).
type LayerGenerations = (u64, u64);

/// The scopes of the structural changes of `layer` since `generation`, and
/// the changed prims whose specs only support existing children; None when
/// its history does not reach back that far.
fn source_changes(
    store: &dyn LayerStore,
    layer: LayerId,
    generation: u64,
) -> Option<(Vec<PathId>, Vec<PathId>)> {
    let layer = store.layer(layer)?;
    Some((
        layer.changed_scopes_since(generation)?,
        layer.changed_supports_since(generation)?,
    ))
}

fn generations_of(store: &dyn LayerStore, layer: LayerId) -> Option<LayerGenerations> {
    store
        .layer(layer)
        .map(|found| (found.generation(), found.structural_generation()))
}

/// Whether `path` is one of `roots` or beneath one, walking `path`'s
/// ancestors: the cost is its depth, not the number of roots, which a bulk
/// edit makes as many as the prims it creates, and an edit to a referenced
/// prim as many as the prims referencing it.
fn is_beneath_set(store: &dyn LayerStore, path: PathId, roots: &HashSet<PathId>) -> bool {
    let mut current = Some(path);
    while let Some(at) = current {
        if roots.contains(&at) {
            return true;
        }
        current = store.paths().parent(at);
    }
    false
}

/// The paths of `paths` beneath none of the others, sorted by id.
fn minimal_roots(store: &dyn LayerStore, paths: &[PathId]) -> Vec<PathId> {
    let set: HashSet<_> = paths.iter().copied().collect();
    let mut roots: Vec<_> = set
        .iter()
        .copied()
        .filter(|path| {
            store
                .paths()
                .parent(*path)
                .is_none_or(|parent| !is_beneath_set(store, parent, &set))
        })
        .collect();
    sort::sort_unstable(&mut roots);
    roots
}

/// A mutable composition stage that supports incremental recomposition.
///
/// `LiveStage` owns a fully composed [`Stage`] and an
/// [`InvalidationTracker`] (the single source of truth for dependency
/// topology and dirty prim state).
///
/// Notifications use lazy propagation: callers mark roots via
/// [`notify_layer_edit`](Self::notify_layer_edit) or
/// [`notify_prim_edit`](Self::notify_prim_edit), and transitive dependents
/// are expanded at drain time during [`recompose`](Self::recompose).
#[derive(Debug)]
#[doc(alias = "UsdStage")]
pub struct LiveStage {
    stage: Stage,
    local_namespace: local::LocalSlot,
    /// Tracks dependency topology and dirty prim state.
    tracker: InvalidationTracker<PathId>,
    /// Reused traversal state for lazy invalidation expansion.
    traversal_scratch: TraversalScratch<PathId>,
    /// Layer → prims that receive opinions from that layer, or that a
    /// reference or payload authored in it reaches. Every prim drawing on a
    /// site of the layer ([`Stage::layer_source_sites`]) is among them,
    /// which [`Self::sources`] builds a layer's share from.
    layer_to_prims: HashMap<LayerId, HashSet<PathId>>,
    /// Prim → layers that contribute opinions to it.
    prim_to_layers: crate::dependency_map::LayerSets,
    /// The composed prims by the source sites their prim indexes draw on,
    /// a layer at a time: a layer's share is found when an edit first asks
    /// for one of its sites ([`Self::prims_for_source`]) and kept current
    /// from then on. An open that is never edited finds none, and an edit
    /// finds only the shares of the layers it touches.
    sources: crate::sync::ReadLock<SourceIndex>,
    /// Site `(layer, prim path)` → composed prims whose dynamic payload
    /// arguments were composed from its specs ([`Prim::dynamic_dependency`](crate::Prim::dynamic_dependency)).
    dynamic_to_prims: HashMap<(LayerId, PathId), HashSet<PathId>>,
    /// Composed prim → sites recorded in `dynamic_to_prims`.
    prim_to_dynamic: HashMap<PathId, Vec<(LayerId, PathId)>>,
    /// Layer → composed prims with a reference or payload that targets that
    /// layer's `defaultPrim`, resolved or not.
    default_prim_dependents: HashMap<LayerId, HashSet<PathId>>,
    /// Layers whose `layerRelocates` the last full composition consulted.
    relocation_layers: HashSet<LayerId>,
    /// Whether the consulted layers author relocates at this store revision.
    relocation_check: Option<(u64, bool)>,
    /// The expression variables composition read, with the values found.
    expression_variables: VariableReads,
    /// The generation and structural generation of every layer the stage
    /// reads, as this stage last saw them; `None` for a layer the store
    /// did not hold (see [`LiveStage::notify_changed_layers`]).
    generations: HashMap<LayerId, Option<LayerGenerations>>,
    /// Whether namespace preparation still needs the current generation
    /// inventory, either because it changed or was invalidated while pending.
    preparation_generations_dirty: bool,
    /// Store revision at which every watched generation was checked.
    generation_poll_revision: Option<u64>,
    root: LayerId,
    options: StageOptions,
    needs_full_rebuild: bool,
    controls_pending: bool,
    structural_roots: Vec<PathId>,
    structural_sources: Vec<(LayerId, PathId)>,
    /// Changed source prims whose specs only support existing children
    /// ([`crate::Layer::changed_supports_since`]): their prim indexes need
    /// refreshing, not the namespace beneath them.
    support_sources: Vec<(LayerId, PathId)>,
    /// The composed prims the transaction being applied changed only by
    /// inert specs (the transaction's inert sites), mapped through
    /// the sites they compose from; empty outside [`Self::apply`], and when
    /// unnotified or pending edits may have changed more.
    inert_prims: HashSet<PathId>,
    /// Whether the full rebuild pending follows changes of the layer
    /// stacks the stage uses alone (a sublayer [`Self::apply`] inserts or
    /// removes, or a host binds to its layer, a layer muted or unmuted),
    /// with nothing else pending: its report compares the stages before
    /// and after ([`layer_stack_changes`]).
    layer_stack_diff: Option<LayerStackDiff>,
    /// Whether the recomposition just made reported its changes from a
    /// comparison of the stages before and after, which
    /// [`Self::recompose_changes`] then reports as they are, not widened
    /// to resyncs.
    exact_report: bool,
    layer_discovery: discovery::LayerDiscovery,
    /// The child specs of layers that do not list them, kept across
    /// compositions so an edit re-indexes only the specs it adds.
    child_index: Arc<crate::prim_indexing::ChildIndex>,
    work: RecompositionWork,
    /// [`Self::child_index`]'s work when [`Self::work`] was last reset.
    child_index_mark: crate::prim_indexing::ChildIndexWork,
    notices: notices::Journal,
    /// Whether layer stack changes are composed whole, as a reference the
    /// tests compare the incremental path with.
    #[cfg(test)]
    restack_disabled: bool,
}

impl LiveStage {
    /// Performs an initial full composition and builds the dependency graph.
    pub fn compose(store: &mut dyn LayerStore, root: LayerId, mut options: StageOptions) -> Self {
        options.muted_layers.remove(&root);
        let opts = StageOptions {
            with_dependencies: true,
            ..options.clone()
        };
        #[cfg_attr(
            not(feature = "std"),
            allow(
                clippy::arc_with_non_send_sync,
                reason = "without `std` a stage and its child index stay on one thread"
            )
        )]
        let child_index = Arc::new(crate::prim_indexing::ChildIndex::default());
        let mut stage = Stage::compose_live(store, root, opts, &child_index);
        let deps = stage.take_deps().unwrap_or_default();
        let tracker =
            InvalidationTracker::from_graph_with_cycle_handling(deps.graph, CycleHandling::Ignore);

        let mut live = Self {
            stage,
            local_namespace: local::LocalSlot::pending(store, root, &options),
            tracker,
            traversal_scratch: TraversalScratch::new(),
            layer_to_prims: deps.layer_to_prims,
            prim_to_layers: deps.prim_to_layers,
            sources: crate::sync::ReadLock::default(),
            dynamic_to_prims: HashMap::new(),
            prim_to_dynamic: HashMap::new(),
            default_prim_dependents: deps.default_prim_dependents,
            relocation_layers: deps.relocation_layers,
            relocation_check: None,
            expression_variables: deps.expression_variables,
            generations: HashMap::new(),
            preparation_generations_dirty: true,
            generation_poll_revision: None,
            root,
            options,
            needs_full_rebuild: false,
            controls_pending: false,
            structural_roots: Vec::new(),
            structural_sources: Vec::new(),
            support_sources: Vec::new(),
            inert_prims: HashSet::new(),
            layer_stack_diff: None,
            exact_report: false,
            layer_discovery: discovery::LayerDiscovery::default(),
            child_index_mark: child_index.work(),
            child_index,
            work: RecompositionWork::default(),
            notices: notices::Journal::default(),
            #[cfg(test)]
            restack_disabled: false,
        };
        live.reindex_all_sources();
        live.record_generations(store);
        live.publish_preparation(store);
        live
    }

    /// The local namespace index, built if pending.
    #[cfg(test)]
    pub(crate) fn local_index(&mut self, store: &dyn LayerStore) -> Option<&local::LocalNamespace> {
        self.local_namespace
            .get(store, self.root)
            .map(|index| &*index)
    }

    /// Pending stage-local controls, reflected in the snapshot after
    /// [`Self::synchronize`] or [`Self::recompose_changes`].
    #[must_use]
    pub fn options(&self) -> &StageOptions {
        &self.options
    }

    /// Publishes an already composed replacement without composing it again.
    ///
    /// Preserves this stage's change cursors, subscriptions and history budget;
    /// publishes a root resync with created/removed paths. The replacement's own
    /// observers are discarded. Its retained dependencies and controls become
    /// this stage's, so subsequent edits continue to synchronize normally.
    ///
    /// The caller must publish the replacement's matching source store first;
    /// old token/path IDs must retain their meanings (for example, through
    /// [`crate::InMemoryStore::snapshot`]). Do not change replacement inputs between
    /// composing and publishing. This is the commit seam for host-owned staged
    /// reloads, not a reload or freshness check. AOUSD Core §12 (composed scene
    /// observation); OpenUSD `UsdNotice::ObjectsChanged` root resync semantics.
    pub fn replace_with(&mut self, mut replacement: Self, store: &mut dyn LayerStore) -> Changes {
        let old: HashSet<_> = self.stage.prim_paths().collect();
        let mut changes = Changes {
            created: replacement
                .stage
                .prim_paths()
                .filter(|p| !old.contains(p))
                .collect(),
            removed: old
                .into_iter()
                .filter(|p| !replacement.stage.has_prim(*p))
                .collect(),
            resynced: alloc::vec![store.paths().intern(crate::Path::root())],
            ..Default::default()
        };
        replacement.notices = core::mem::take(&mut self.notices);
        *self = replacement;
        self.notices.publish(&mut changes, &self.stage, store);
        changes
    }

    /// Queue an atomic mute/unmute batch. Muting never edits or evicts a layer.
    /// A request to mute the root fails without changing any controls.
    /// A changed batch queues a structural recomposition and its usual notices.
    /// Returns whether the muted set changed.
    ///
    /// The layers of `mute` are muted first, then those of `unmute`, except
    /// that a layer named in both stays muted: OpenUSD's
    /// `PcpCache::RequestLayerMuting` drops an unmute request the mute
    /// requests repeat (`pxr/usd/pcp/cache.cpp`). Unmuting the root, or a
    /// layer not muted, changes nothing.
    ///
    /// OpenUSD: `UsdStage::MuteAndUnmuteLayers`.
    #[doc(alias = "UsdStage::MuteAndUnmuteLayers")]
    #[doc(alias = "MuteAndUnmuteLayers")]
    pub fn mute_and_unmute_layers(
        &mut self,
        mute: &[LayerId],
        unmute: &[LayerId],
    ) -> Result<bool, crate::LayerMuteError> {
        if mute.contains(&self.root) {
            return Err(crate::LayerMuteError::RootLayer);
        }
        let mut changed = false;
        for &layer in mute {
            changed |= self.options.muted_layers.insert(layer);
        }
        for layer in unmute.iter().filter(|layer| !mute.contains(layer)) {
            changed |= self.options.muted_layers.remove(layer);
        }
        self.controls_pending |= changed;
        Ok(changed)
    }

    /// Queue exclusion of a layer and its sublayers from this stage.
    #[doc(alias = "UsdStage::MuteLayer")]
    #[doc(alias = "MuteLayer")]
    pub fn mute_layer(&mut self, layer: LayerId) -> Result<bool, crate::LayerMuteError> {
        self.mute_and_unmute_layers(&[layer], &[])
    }

    /// Queue restoring a muted layer. Returns false for an already unmuted layer.
    #[doc(alias = "UsdStage::UnmuteLayer")]
    #[doc(alias = "UnmuteLayer")]
    pub fn unmute_layer(&mut self, layer: LayerId) -> bool {
        self.mute_and_unmute_layers(&[], &[layer])
            .expect("unmuting cannot fail")
    }

    /// Select a different host-owned session root, or detach it with `None`.
    /// Synchronization is explicit, as for other stage controls. Switching a
    /// session changes the local stack globally and requires a full rebuild.
    pub fn set_session_layer(&mut self, session: Option<LayerId>) -> bool {
        if self.options.session_layer == session {
            return false;
        }
        self.options.session_layer = session;
        self.notify_structural_change();
        true
    }

    /// Queue a new subtree population mask. None includes the full namespace.
    #[doc(alias = "UsdStage::SetPopulationMask")]
    #[doc(alias = "SetPopulationMask")]
    pub fn set_population_mask(&mut self, mask: Option<PopulationMask>) -> bool {
        if self.options.mask == mask {
            return false;
        }
        self.options.mask = mask;
        self.notify_structural_change();
        true
    }

    /// Queue replacement payload inclusion rules without changing stored assets.
    #[doc(alias = "UsdStage::SetLoadRules")]
    #[doc(alias = "SetLoadRules")]
    pub fn set_load_rules(&mut self, rules: crate::PayloadLoadRules) -> bool {
        if self.options.load_rules == rules {
            return false;
        }
        self.options.load_rules = rules;
        self.controls_pending = true;
        true
    }

    /// Queue loading the payloads at `path`, with or without its
    /// descendants' ([`Self::load_and_unload`] with `path` alone). Required
    /// ancestor payloads are included by the effective-rule fold.
    #[doc(alias = "UsdStage::Load")]
    pub fn load(
        &mut self,
        store: &dyn LayerStore,
        path: PathId,
        policy: crate::LoadPolicy,
    ) -> crate::LoadOutcome {
        self.load_and_unload(store, &[path], &[], policy)
    }

    /// Queue unloading payloads at and beneath the composed path
    /// ([`Self::load_and_unload`] with `path` alone).
    #[doc(alias = "UsdStage::Unload")]
    pub fn unload(&mut self, store: &dyn LayerStore, path: PathId) -> crate::LoadOutcome {
        self.load_and_unload(store, &[], &[path], crate::LoadPolicy::WithDescendants)
    }

    /// Queue one batch, applying unloads before loads as in OpenUSD, and
    /// returns whether the rules changed and the paths it left out.
    /// Recomposition occurs once when the caller synchronizes the stage.
    ///
    /// As `UsdStage::LoadAndUnload` does, a request with nothing to unload
    /// whose loads already hold
    /// ([`PayloadLoadRules::is_loaded_with_all_descendants`] or
    /// [`PayloadLoadRules::is_loaded_with_no_descendants`], by `policy`),
    /// or with nothing to load whose unloads already hold (the effective
    /// rule is `None`), changes nothing and refuses nothing. Otherwise it
    /// leaves out each path OpenUSD refuses ([`crate::LoadRefusal`]): a
    /// path in an instance prototype, to load or unload, and a path to load
    /// whose nearest prim on the stage (in the snapshot last synchronized)
    /// is inactive, or that has no ancestor on the stage below the
    /// pseudo-root. Then, the paths in path order, each unload replaces the
    /// rules at and beneath its path with `None`, and each load with `All`
    /// or `Only`: a path that is not on the stage gets its rule too, for
    /// the prims loading may bring there.
    ///
    /// Spec: AOUSD Core §10.3.2.2 (payloads); OpenUSD
    /// `UsdStage::LoadAndUnload`, `_IsValidForLoad` and `_IsValidForUnload`
    /// (`pxr/usd/usd/stage.cpp`), `UsdStageLoadRules::LoadAndUnload`.
    ///
    /// [`PayloadLoadRules::is_loaded_with_all_descendants`]: crate::PayloadLoadRules::is_loaded_with_all_descendants
    /// [`PayloadLoadRules::is_loaded_with_no_descendants`]: crate::PayloadLoadRules::is_loaded_with_no_descendants
    #[doc(alias = "UsdStage::LoadAndUnload")]
    #[doc(alias = "LoadAndUnload")]
    pub fn load_and_unload(
        &mut self,
        store: &dyn LayerStore,
        load: &[PathId],
        unload: &[PathId],
        policy: crate::LoadPolicy,
    ) -> crate::LoadOutcome {
        let paths = store.paths();
        let current = &self.options.load_rules;
        let holds = if unload.is_empty() {
            load.iter().all(|&p| {
                let p = paths.resolve(p);
                match policy {
                    crate::LoadPolicy::WithDescendants => current.is_loaded_with_all_descendants(p),
                    crate::LoadPolicy::WithoutDescendants => {
                        current.is_loaded_with_no_descendants(p)
                    }
                }
            })
        } else {
            load.is_empty()
                && unload
                    .iter()
                    .all(|&p| current.effective_rule(paths.resolve(p)) == crate::PayloadRule::None)
        };
        if holds {
            return crate::LoadOutcome::default();
        }
        let mut refused = Vec::new();
        // OpenUSD takes each as a path set: ordered, each path once.
        let mut loads = Vec::with_capacity(load.len());
        for &path in load {
            match self.load_refusal(store, path) {
                Some(reason) => refused.push((path, reason)),
                None => loads.push(path),
            }
        }
        let mut unloads = Vec::with_capacity(unload.len());
        for &path in unload {
            if in_prototype(paths, store.tokens(), path) {
                refused.push((path, crate::LoadRefusal::Prototype));
            } else {
                unloads.push(path);
            }
        }
        paths.sort_paths(&mut loads, store.tokens());
        paths.sort_paths(&mut unloads, store.tokens());
        let mut rules = current.clone();
        for p in unloads {
            rules.unload(paths.resolve(p).clone());
        }
        for p in loads {
            let path = paths.resolve(p).clone();
            if policy == crate::LoadPolicy::WithDescendants {
                rules.load_with_descendants(path);
            } else {
                rules.load_without_descendants(path);
            }
        }
        crate::LoadOutcome {
            changed: self.set_load_rules(rules),
            refused,
        }
    }

    /// Why `UsdStage::_IsValidForLoad` refuses `path`, if it does: a path
    /// in an instance prototype, or one whose nearest prim on the stage is
    /// inactive, or the pseudo-root reached from below it.
    fn load_refusal(&self, store: &dyn LayerStore, path: PathId) -> Option<crate::LoadRefusal> {
        let paths = store.paths();
        if in_prototype(paths, store.tokens(), path) {
            return Some(crate::LoadRefusal::Prototype);
        }
        let mut at = Some(path);
        while let Some(id) = at {
            if self.stage.has_prim(id) {
                if paths.resolve(id).depth() == 0 && id != path {
                    return Some(crate::LoadRefusal::NotOnStage);
                }
                return (!self.stage.is_active(id)).then_some(crate::LoadRefusal::Inactive);
            }
            at = paths.parent(id);
        }
        Some(crate::LoadRefusal::NotOnStage)
    }

    /// Applies `txn` to the layers of `store` (see [`Transaction::apply`])
    /// and updates the prims it affects: the entry point for authoring a
    /// live stage.
    ///
    /// Edits of opinions on existing specs are notified as edits of their
    /// source sites ([`LiveStage::notify_layer_prim_edits`]), so only the
    /// prims drawing on those specs are updated. Existing attribute defaults
    /// and samples refresh their cached opinions without rebuilding prim
    /// graphs when source mappings are exact and no other changes are pending.
    /// Local prim creation and removal recompose the affected subtrees when
    /// the stage has one layer, all authored ancestors, no population mask,
    /// and no arcs, variants, relocates or instanceable specs. The work also
    /// includes ancestor composition and the changed boundary child lists to
    /// preserve ordering and pruning. A prim whose spec changes only the
    /// child names it lists, as the pseudo-root's does when its first root
    /// prim is authored or a namespace edit moves a prim to or from it, is
    /// such a boundary, not resynced. Unchanged sibling indexes are retained;
    /// processing a wide boundary list still costs work proportional to it.
    /// Shared/session and referenced structural edits map retained authored
    /// change paths through their source sites and replace complete dependent
    /// subtrees. Unknown edits, expired source history, relocations and global
    /// composition errors conservatively rebuild the stage.
    ///
    /// [`Applied::changes`] separates exact created/removed prim inventories,
    /// subtree resync roots and changes that invalidate only the named prim.
    /// Pending notifications are included in that report. The conservative
    /// full-rebuild path reports a pseudo-root resync.
    ///
    /// Stage addresses take the declared type of an attribute they create
    /// from this stage's composed declaration of the property
    /// ([`crate::Property::declaration`]), as
    /// `UsdAttribute::Set` does.
    ///
    /// [`Applied::asset_requests`] lists the asset requests the transaction
    /// introduced, such as a deferred payload it adds or a dynamic file
    /// format argument it changes. Those arcs contribute nothing until the
    /// host loads the assets and composes again; nothing is read here. A
    /// `layerstack_io::StageDocument` host applies with
    /// `StageDocument::apply`, which applies the transaction and then loads
    /// every pending request (`StageDocument::load_requested_assets`).
    ///
    /// On error nothing was applied and nothing is recomposed.
    ///
    /// # Errors
    ///
    /// [`EditError::ForeignStore`] when `store` is not the store this stage
    /// was composed from ([`crate::Stage::store_identity`]); otherwise the
    /// errors of [`Transaction::apply`]. A composed edit target also
    /// requires a current namespace and time mapping.
    pub fn apply(
        &mut self,
        store: &mut dyn LayerStore,
        txn: &Transaction,
    ) -> Result<Applied, EditError> {
        // Pending requests are usually none, so the snapshot is usually free.
        let before: HashSet<crate::AssetRequest> =
            self.stage.asset_requests().iter().cloned().collect();
        let mut applied = self.apply_transaction(store, txn)?;
        applied.asset_requests = self
            .stage
            .asset_requests()
            .iter()
            .filter(|request| !before.contains(*request))
            .cloned()
            .collect();
        Ok(applied)
    }

    /// [`Self::apply`] without the asset request report.
    fn apply_transaction(
        &mut self,
        store: &mut dyn LayerStore,
        txn: &Transaction,
    ) -> Result<Applied, EditError> {
        if let Some(stage) = self.stage.store_identity() {
            let identity = store.identity();
            if *stage != identity {
                return Err(EditError::ForeignStore {
                    stage: stage.clone(),
                    store: identity,
                });
            }
        }
        let pending_opinions = self.tracker.has_invalidated(OPINION_EDIT);
        let pending_recomposition = self.needs_full_rebuild
            || pending_opinions
            || self.controls_pending
            || !self.structural_roots.is_empty()
            || !self.structural_sources.is_empty()
            || !self.support_sources.is_empty();
        // Precision is valid only against the source generations we composed.
        // Unknown external edits must not be hidden behind this transaction.
        let sources_current = self.generations_current(store);
        let store_layer = txn.check_edit_targets(
            store,
            (sources_current && !pending_recomposition).then_some(&self.stage),
        )?;
        let local_current = !pending_recomposition
            && self
                .local_namespace
                .get(store, self.root)
                .is_some_and(|index| index.current(store));
        let namespace = local_current
            .then_some(self.local_namespace.built())
            .flatten()
            .map(|index| index as &dyn crate::edit::SourceNamespace);
        let outcome = crate::edit::apply(store, txn, Some(&self.stage), namespace, store_layer)?;
        self.preparation_generations_dirty |= !outcome.layers.is_empty();
        let layers = outcome
            .layers
            .iter()
            .map(|&id| LayerHandle::new(store, id).expect("a layer the transaction wrote"))
            .collect();
        self.reset_work();
        // Prims whose dynamic payload arguments the edits may change are
        // recomposed, though no value refresh or source mapping finds them.
        let argument_dependents = if sources_current {
            self.argument_dependents(store, &outcome.argument_inputs)
        } else {
            Vec::new()
        };
        // What the edits tell of each prim they reach is known only against
        // the sources composed, with nothing else pending.
        let attributable = sources_current && !pending_recomposition;
        let mut declaration_resyncs = Vec::new();
        for &(layer, path) in &outcome.resync_sites {
            declaration_resyncs.extend(self.source_share(layer).prims(path).copied());
        }
        // The composed properties whose spec stacks the transaction changed.
        // They resync alone only when every other edit is a known property
        // field edit; otherwise their prims resync.
        let precise_properties = sources_current
            && !pending_recomposition
            && outcome.properties.is_some()
            && argument_dependents.is_empty();
        let mut property_resyncs = Vec::new();
        // A property spec on a prim spec the transaction changed only as
        // an inert one (created with it, say) resyncs the property, as
        // OpenUSD does (`create_with_new_over` of `property_resync_oracle.py`):
        // the prim is resynced, which covers it, or changes its spec stack
        // alone. Its prims are those the spec's site composes into, which
        // a new spec's site is not yet among.
        let inert_sites: HashSet<(LayerId, PathId)> =
            if sources_current && !pending_recomposition && argument_dependents.is_empty() {
                outcome.inert_sites.iter().copied().collect()
            } else {
                HashSet::new()
            };
        for &(layer, path, name) in &outcome.property_specs {
            if !precise_properties && inert_sites.contains(&(layer, path)) {
                for prim in self.source_prims(store, layer, path) {
                    property_resyncs.push(crate::PropertyPath::new(prim, name));
                }
                continue;
            }
            for &prim in self.source_share(layer).prims(path) {
                if precise_properties {
                    property_resyncs.push(crate::PropertyPath::new(prim, name));
                } else {
                    declaration_resyncs.push(prim);
                }
            }
        }
        if outcome.structural
            && local_current
            && outcome.layers.iter().all(|layer| *layer == self.root)
            && let Some(paths) = &outcome.local_structure
            && !paths.is_empty()
            && let Some((mut recomposed, mut changes)) =
                self.refresh_local_structure(store, paths, &outcome.child_lists, &outcome.touched)
        {
            include_resyncs(store, &mut changes, &declaration_resyncs);
            self.attribute_info(store, &mut changes, &outcome, attributable);
            if !outcome.reloaded.is_empty() {
                self.include_reloaded(store, &mut changes, &outcome.reloaded);
            }
            include_property_resyncs(store, &mut changes, &property_resyncs);
            self.publish_preparation(store);
            self.notices.publish(&mut changes, &self.stage, store);
            store.paths().sort_paths(&mut recomposed, store.tokens());
            return Ok(Applied {
                inverse: outcome.inverse,
                layers,
                recomposed,
                changes,
                asset_requests: Vec::new(),
            });
        }
        // An unsupported or externally changed namespace cannot reuse its
        // source index until a full composition establishes eligibility again.
        if !local_current || outcome.structural || outcome.local_structure.is_none() {
            self.local_namespace = local::LocalSlot::Built(None);
        } else if let Some(index) = self.local_namespace.get(store, self.root)
            && let Some(layer) = store.layer(self.root)
        {
            index.generation = layer.generation();
        }
        // Property values do not change prim indexes, dependency edges or
        // namespace. Do not rediscover population to refresh those slots.
        let refreshed = outcome.values.as_ref().and_then(|edits| {
            if pending_recomposition || !argument_dependents.is_empty() {
                return None;
            }
            let dependents: Vec<Vec<PathId>> = edits
                .iter()
                .map(|edit| {
                    self.source_share(edit.layer)
                        .prims(edit.path.prim_path())
                        .copied()
                        .collect()
                })
                .collect();
            let mut affected: Vec<PathId> = dependents.iter().flatten().copied().collect();
            sort::sort_unstable(&mut affected);
            affected.dedup();
            // An unnotified source edit may have changed more than this
            // transaction's slots. Leave it to ordinary recomposition.
            for prim in &affected {
                for layer in self
                    .prim_to_layers
                    .get(prim)
                    .into_iter()
                    .flat_map(|layers| layers.iter())
                {
                    let Some(Some(seen)) = self.generations.get(layer) else {
                        return None;
                    };
                    let expected = (seen.0 + u64::from(outcome.layers.contains(layer)), seen.1);
                    if generations_of(store, *layer) != Some(expected) {
                        return None;
                    }
                }
            }
            self.stage.refresh_values(store, edits, &dependents)
        });
        let refreshed = refreshed.or_else(|| {
            if !attributable
                || !argument_dependents.is_empty()
                || outcome.structural
                || self.stage.reached_node_limit()
            {
                return None;
            }
            let edits = outcome.metadata.as_deref()?;
            let mut by_prim: HashMap<PathId, SmallVec<[usize; 2]>> = HashMap::new();
            for (at, edit) in edits.iter().enumerate() {
                for &prim in self.source_share(edit.layer).prims(edit.path.prim_path()) {
                    by_prim.entry(prim).or_default().push(at);
                }
            }
            // Preserve every path the ordinary invalidation walk would
            // report, including graph dependents of a directly edited prim.
            if by_prim.keys().any(|&prim| {
                self.tracker
                    .graph()
                    .dependents(prim, OPINION_EDIT)
                    .any(|dependent| !by_prim.contains_key(&dependent))
            }) {
                return None;
            }
            self.stage.refresh_prim_metadata(edits, &by_prim)
        });
        if refreshed.is_none() {
            if outcome.structural
                && sources_current
                && !pending_opinions
                && !self.needs_full_rebuild
            {
                for &layer in &outcome.layers {
                    let changes = self
                        .generations
                        .get(&layer)
                        .copied()
                        .flatten()
                        .and_then(|seen| source_changes(store, layer, seen.0));
                    match changes {
                        Some((paths, supports)) => {
                            self.queue_source_structure(store, layer, &paths, &supports);
                        }
                        None => self.notify_structural_change(),
                    }
                    self.generations.insert(layer, generations_of(store, layer));
                }
            } else if outcome.structural {
                self.notify_structural_change();
            } else if sources_current {
                for &(layer, prim) in &outcome.touched {
                    self.mark_source_prims(layer, &[prim]);
                }
                for &prim in &argument_dependents {
                    self.tracker.mark(prim, OPINION_EDIT);
                }
            } else {
                for &(layer, prim) in &outcome.touched {
                    self.notify_layer_prim_edits(layer, &[prim]);
                }
            }
        }
        // A value-only transaction moved each layer's generation once, and
        // it is notified; an earlier unnotified edit of the layer stays
        // visible to `notify_changed_layers`. A structural one rebuilds,
        // which sees every layer afresh.
        for layer in &outcome.layers {
            if let (Some(Some(seen)), Some(found)) = (
                self.generations.get_mut(layer),
                generations_of(store, *layer),
            ) && (seen.0 + 1, seen.1) == found
            {
                *seen = found;
            }
        }
        let mut changes = Changes::default();
        if refreshed.is_none() && sources_current && !pending_recomposition {
            for &(layer, path) in &outcome.inert_sites {
                let prims = self.source_prims(store, layer, path);
                self.inert_prims.extend(prims);
            }
            for &(layer, path) in &outcome.other_sites {
                for prim in self.source_prims(store, layer, path) {
                    self.inert_prims.remove(&prim);
                }
            }
        }
        self.layer_stack_diff = (outcome.layer_stack_only
            && sources_current
            && !pending_recomposition)
            .then(|| LayerStackDiff {
                pseudo_root: outcome
                    .layers
                    .iter()
                    .any(|layer| self.stage.layer_stack().contains(layer)),
                reordered: outcome.reordered_sublayers.clone(),
            });
        let mut recomposed = match refreshed {
            Some(paths) => {
                changes.changed_info_only = paths.clone();
                paths
            }
            None => self.recompose_report(store, Some(&mut changes)),
        };
        self.inert_prims.clear();
        self.layer_stack_diff = None;
        include_resyncs(store, &mut changes, &declaration_resyncs);
        // Stage metadata the transaction changed in the stage's own layer
        // stack, which the stage reads when asked.
        if !outcome.layer_info.is_empty() {
            let pseudo_root = store.paths().intern(crate::Path::root());
            if !changes.resynced.contains(&pseudo_root)
                && !changes.changed_info_only.contains(&pseudo_root)
            {
                changes.changed_info_only.insert(0, pseudo_root);
            }
        }
        // External notifications identify affected prims but do not describe
        // their edits. They may have changed declarations or schema identity;
        // only transaction-known value edits can promise info-only changes.
        if pending_opinions {
            include_resyncs(store, &mut changes, &recomposed);
        }
        self.attribute_info(store, &mut changes, &outcome, attributable);
        if !outcome.reloaded.is_empty() {
            self.include_reloaded(store, &mut changes, &outcome.reloaded);
        }
        // A property field edited where the transaction otherwise changed
        // only inert specs (a relationship's targets a namespace edit
        // repaired, say) changes that property info-only with that field,
        // as OpenUSD reports it, unless its prim is resynced, though its
        // prim was not recomposed.
        if !precise_properties && !inert_sites.is_empty() {
            let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
            let mut found = false;
            for &(layer, path, change) in &outcome.property_fields {
                if !inert_sites.contains(&(layer, path)) {
                    continue;
                }
                for prim in self.source_prims(store, layer, path) {
                    if self.stage.has_prim(prim) && !is_beneath_set(store, prim, &resynced) {
                        found = true;
                        changes.changed_properties.push(crate::PropertyFieldChange {
                            property: crate::PropertyPath::new(prim, change.name),
                            field: change.field,
                        });
                    }
                }
            }
            if found {
                changes.sort(store.paths(), store.tokens());
            }
        }
        include_property_resyncs(store, &mut changes, &property_resyncs);
        self.publish_preparation(store);
        self.notices.publish(&mut changes, &self.stage, store);
        store.paths().sort_paths(&mut recomposed, store.tokens());
        Ok(Applied {
            inverse: outcome.inverse,
            layers,
            recomposed,
            changes,
            asset_requests: Vec::new(),
        })
    }

    /// Tells, of each prim `changes` lists info-only after `outcome`'s
    /// edits, what changed: its own fields, which the edits of its prim
    /// specs name ([`PrimFieldChange`](crate::PrimFieldChange)), and the
    /// fields of its properties that the edits of their specs name
    /// ([`PropertyFieldChange`](crate::PropertyFieldChange)). A prim whose
    /// specs changed only in their properties is no longer listed itself;
    /// one reached by no edit of its own, as a spec stack a sublayer
    /// change restacked, stays with no field. When the edits cannot be
    /// told apart from others (`attributable` false: sources changed
    /// unnotified, or recomposition was pending), the prims are resynced.
    ///
    /// OpenUSD: `UsdStage::_HandleLayersDidChange` lists each
    /// `SdfChangeList` entry's path, a prim's or a property's, info-only
    /// with the fields it changed (`UsdNotice::ObjectsChanged::GetChangedFields`).
    fn attribute_info(
        &mut self,
        store: &dyn LayerStore,
        changes: &mut Changes,
        outcome: &crate::edit::Outcome,
        attributable: bool,
    ) {
        let pseudo_root = store.paths().intern(crate::Path::root());
        let dependents = if attributable {
            self.list_layer_dependents(store, changes, outcome, pseudo_root)
        } else {
            HashMap::new()
        };
        if changes.changed_info_only.is_empty() {
            return;
        }
        if !attributable {
            let (root, others): (Vec<PathId>, Vec<PathId>) =
                core::mem::take(&mut changes.changed_info_only)
                    .into_iter()
                    .partition(|prim| *prim == pseudo_root);
            changes.prim_fields.clear();
            include_resyncs(store, changes, &others);
            if !root.is_empty() && !changes.resynced.contains(&pseudo_root) {
                changes.changed_info_only.push(pseudo_root);
            }
            return;
        }
        let listed: HashSet<PathId> = changes.changed_info_only.iter().copied().collect();
        let mut own: HashMap<PathId, Vec<crate::PrimInfoField>> = HashMap::new();
        for &(layer, path, field) in &outcome.prim_info {
            // A layer's own fields are at its pseudo-root: the stage's, for
            // a layer of its own layer stack, otherwise the prims composing
            // from its layer stack ([`Self::list_layer_dependents`]).
            let prims = if path != pseudo_root {
                self.source_prims(store, layer, path)
            } else if self.stage.layer_stack().contains(&layer) {
                alloc::vec![pseudo_root]
            } else {
                dependents.get(&layer).cloned().unwrap_or_default()
            };
            for prim in prims {
                if listed.contains(&prim) {
                    own.entry(prim).or_default().extend(field);
                }
            }
        }
        let mut properties_only: HashSet<PathId> = HashSet::new();
        for &(layer, source, change) in &outcome.property_fields {
            for &prim in self.source_share(layer).prims(source) {
                if listed.contains(&prim) {
                    properties_only.insert(prim);
                    changes.changed_properties.push(crate::PropertyFieldChange {
                        property: crate::PropertyPath::new(prim, change.name),
                        field: change.field,
                    });
                }
            }
        }
        for &(layer, source, _) in &outcome.property_specs {
            for &prim in self.source_share(layer).prims(source) {
                properties_only.insert(prim);
            }
        }
        changes.changed_info_only.retain(|prim| {
            *prim == pseudo_root || own.contains_key(prim) || !properties_only.contains(prim)
        });
        for (prim, fields) in own {
            changes.prim_fields.extend(
                fields
                    .into_iter()
                    .map(|field| crate::PrimFieldChange { prim, field }),
            );
        }
        changes.sort(store.paths(), store.tokens());
    }

    /// Lists info-only the prims composing from the layer stack of each
    /// layer, not of the stage's own layer stack, whose own fields
    /// `outcome` changed (its sublayers, say), unless resynced, and
    /// returns them by layer: a prim's own information changed with them,
    /// whether or not its spec stack did.
    ///
    /// OpenUSD: `UsdStage::_HandleLayersDidChange` maps an info change at
    /// a layer's pseudo-root to every prim depending on a site in that
    /// layer's layer stack (`PcpCache::FindSiteDependencies`, recursing on
    /// the site).
    fn list_layer_dependents(
        &self,
        store: &dyn LayerStore,
        changes: &mut Changes,
        outcome: &crate::edit::Outcome,
        pseudo_root: PathId,
    ) -> HashMap<LayerId, Vec<PathId>> {
        let mut found: HashMap<LayerId, Vec<PathId>> = HashMap::new();
        for &(layer, path, _) in &outcome.prim_info {
            if path != pseudo_root
                || self.stage.layer_stack().contains(&layer)
                || found.contains_key(&layer)
            {
                continue;
            }
            // The layer and its sublayers, transitively.
            let mut stack = alloc::vec![layer];
            let mut at = 0;
            while let Some(&next) = stack.get(at) {
                at += 1;
                for entry in store.layer(next).map(|l| l.sublayers()).unwrap_or_default() {
                    if !stack.contains(&entry.layer) {
                        stack.push(entry.layer);
                    }
                }
            }
            let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
            let mut prims: Vec<PathId> = self
                .prim_to_layers
                .iter()
                .filter(|(prim, layers)| {
                    layers.iter().any(|l| stack.contains(l))
                        && self.stage.has_prim(**prim)
                        && !is_beneath_set(store, **prim, &resynced)
                })
                .map(|(prim, _)| *prim)
                .collect();
            sort::sort_unstable(&mut prims);
            for &prim in &prims {
                changes.add_prim_info(prim, []);
            }
            found.insert(layer, prims);
        }
        found
    }

    /// Lists, info-only, where the layers `reloaded` compose
    /// ([`Transaction::mark_reloaded`]): the pseudo-root for a layer of the
    /// stage's own layer stack, otherwise each prim composing a spec at a
    /// child of the layer's pseudo-root, unless resynced already, each
    /// with no field. The specs the reload changed are reported beside, as
    /// for any edit.
    ///
    /// OpenUSD: `SdfChangeList::DidReloadLayerContent` records
    /// `didReloadContent` at the layer's pseudo-root, and
    /// `UsdStage::_HandleLayersDidChange` maps that site's info change to the
    /// stage paths composing from it.
    fn include_reloaded(
        &mut self,
        store: &dyn LayerStore,
        changes: &mut Changes,
        reloaded: &[LayerId],
    ) {
        let pseudo_root = store.paths().intern(crate::Path::root());
        let mut found = Vec::new();
        for &layer in reloaded {
            if self.stage.layer_stack().contains(&layer) {
                found.push(pseudo_root);
                continue;
            }
            let Some(root) = store.layer(layer).and_then(|l| l.prims.get(&pseudo_root)) else {
                continue;
            };
            for name in &root.authored_children {
                let child = store.paths().resolve(pseudo_root).join(&[*name]);
                if let Some(child) = store.paths().lookup(&child) {
                    found.extend(self.source_share(layer).prims(child).copied());
                }
            }
        }
        let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
        let mut reported = false;
        for prim in found {
            if (prim == pseudo_root || self.stage.has_prim(prim))
                && !is_beneath_set(store, prim, &resynced)
            {
                reported = true;
                changes.add_prim_info(prim, []);
            }
        }
        if reported {
            changes.sort(store.paths(), store.tokens());
        }
    }

    /// Updates local namespace regions using the source index. Composition of
    /// each candidate still uses the same graph construction and finalization.
    ///
    /// `child_lists` are the prims whose specs changed only the child names
    /// they list, the pseudo-root's included: like the parents of `paths`
    /// they are boundary parents, their prim indexes replaced and their
    /// child lists composed whole, and their subtrees are not resynced.
    fn refresh_local_structure(
        &mut self,
        store: &mut dyn LayerStore,
        paths: &[PathId],
        child_lists: &[PathId],
        touched: &[(LayerId, PathId)],
    ) -> Option<(Vec<PathId>, Changes)> {
        let roots = minimal_roots(store, paths);
        let mut old = HashSet::new();
        for root in &roots {
            if self.stage.has_prim(*root) {
                old.extend(self.stage.traverse(*root));
            }
        }
        let index = self.local_namespace.get(store, self.root)?;
        if !index.reconcile(store, paths) {
            return None;
        }
        let mut affected = old;
        for root in &roots {
            affected.extend(index.subtree(*root));
        }
        let hierarchy: Vec<_> = affected.iter().copied().collect();
        let in_hierarchy = affected.clone();
        affected.extend(touched.iter().map(|(_, path)| *path));
        affected.extend(child_lists.iter().copied());
        let mut parents: Vec<PathId> = roots
            .iter()
            .filter_map(|root| {
                store
                    .paths()
                    .resolve(*root)
                    .parent()
                    .and_then(|p| store.paths().lookup(&p))
            })
            .chain(child_lists.iter().copied())
            .filter(|parent| !in_hierarchy.contains(parent))
            .collect();
        sort::sort_unstable(&mut parents);
        parents.dedup();
        // Supporting ancestors supply activation context. A boundary parent
        // keeps its retained index, which a sibling added or removed does
        // not change; the partial composition composes its child names
        // once, for its whole child list.
        let boundaries = Boundaries {
            parents: parents.iter().copied().collect(),
            retained: false,
            root_children: None,
        };
        // Deleted specs are removal candidates, not population candidates.
        // Seeding them would leave an empty child-list entry on a parent
        // whose clean population has no child-list entry at all. Filtered
        // as they are met, so the set is only ever inserted into.
        let pseudo_root = store.paths().intern(crate::Path::root());
        let root_layer = store.layer(self.root);
        let seeds = |path: &PathId| root_layer.is_some_and(|l| l.prims.contains_key(path));
        let mut seed: HashSet<PathId> = HashSet::new();
        seed.insert(pseudo_root);
        for &path in &affected {
            if seeds(&path) {
                seed.insert(path);
            }
            let mut current = store.paths().resolve(path).parent();
            while let Some(parent) = current {
                let parent_id = store.paths().intern(parent.clone());
                if seeds(&parent_id) {
                    seed.insert(parent_id);
                }
                current = parent.parent();
            }
        }
        let options = StageOptions {
            with_dependencies: true,
            ..self.options.clone()
        };
        let mut partial = Stage::compose_local_paths(
            store,
            self.root,
            options,
            seed,
            &boundaries,
            &self.child_index,
        );
        self.work.composed_prim_indexes += partial.composition_work().composed_prim_indexes;
        // A parent the partial composition did not index keeps the source
        // children it holds, ordered against its retained index.
        let boundary_children: Vec<_> = parents
            .iter()
            .map(|&parent| {
                let given = if partial.has_boundary_children(parent) {
                    Vec::new()
                } else {
                    self.local_namespace
                        .built()
                        .map_or_else(Vec::new, |index| index.children(parent).to_vec())
                };
                (parent, given)
            })
            .collect();
        let deps = partial.take_deps().unwrap_or_default();
        let mut changes = Changes::default();
        for path in &affected {
            match (self.stage.has_prim(*path), partial.has_prim(*path)) {
                (false, true) => changes.created.push(*path),
                (true, false) => changes.removed.push(*path),
                _ => {}
            }
        }
        changes.resynced = roots
            .into_iter()
            .filter(|root| self.stage.has_prim(*root) || partial.has_prim(*root))
            .collect();
        let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
        // The boundary parents' child lists changed, and nothing else of
        // them: a parent is not reported, as OpenUSD does not report it.
        // `SdfLayer::_PrimPushChild` (`pxr/usd/sdf/layer.cpp`) records no
        // field change for a parent's `primChildren`, and
        // `PcpChanges::DidChange` resyncs the child's path alone; a client
        // caching a child list reads it from the child's resync.
        changes.changed_info_only = touched
            .iter()
            .map(|(_, path)| *path)
            .filter(|path| partial.has_prim(*path) && !is_beneath_set(store, *path, &resynced))
            .collect();
        let mut affected: Vec<_> = affected.into_iter().collect();
        sort::sort_unstable(&mut affected);
        self.work.replaced_prim_indexes = affected.len();
        let orders = self.stage.merge_local_subtrees(
            store,
            partial,
            &affected,
            &hierarchy,
            boundary_children,
            &affected,
            &self.child_index,
        );
        self.record_boundary_orders(orders);
        self.update_prim_edges(&affected, &deps);
        for &path in &affected {
            if !self.stage.has_prim(path) {
                self.tracker.remove_key(path);
            }
            self.reindex_sources(store.paths(), path);
        }
        self.generations
            .insert(self.root, generations_of(store, self.root));
        let mut recomposed = affected;
        recomposed.extend(parents);
        sort::sort_unstable(&mut recomposed);
        recomposed.dedup();
        Some((recomposed, changes))
    }

    /// Store revision when the store belongs to this snapshot's domain.
    fn store_poll_revision(&self, store: &dyn LayerStore) -> Option<u64> {
        let revision = store.layer_change_revision()?;
        (self.stage.store_identity()? == &store.identity()).then_some(revision)
    }

    /// Keep a completed poll only when a streaming store held one
    /// revision for the whole check.
    fn remember_generation_poll(&mut self, store: &dyn LayerStore, before: Option<u64>) {
        self.generation_poll_revision =
            before.filter(|before| self.store_poll_revision(store) == Some(*before));
    }

    fn generation_poll_is_current(&self, store: &dyn LayerStore) -> bool {
        self.generation_poll_revision
            .is_some_and(|revision| self.store_poll_revision(store) == Some(revision))
    }

    /// Checks the layers watched for relocates once per store revision.
    fn has_watched_relocates(&mut self, store: &dyn LayerStore) -> bool {
        let revision = self.store_poll_revision(store);
        if let Some((checked, has_relocates)) = self.relocation_check
            && revision == Some(checked)
        {
            return has_relocates;
        }
        let has_relocates = self.relocation_layers.iter().any(|id| {
            store
                .layer(*id)
                .is_some_and(|layer| !layer.relocates().is_empty())
        });
        self.relocation_check = revision
            .filter(|revision| self.store_poll_revision(store) == Some(*revision))
            .map(|revision| (revision, has_relocates));
        has_relocates
    }

    fn generations_current(&self, store: &dyn LayerStore) -> bool {
        self.generation_poll_is_current(store)
            || self
                .generations
                .iter()
                .all(|(&layer, seen)| generations_of(store, layer) == *seen)
    }

    /// Notifies the edits of every layer the stage reads whose
    /// [`Layer::generation`](crate::Layer::generation) moved since this
    /// stage last saw it, and returns those layers, sorted.
    ///
    /// A layer whose [`Layer::structural_generation`](crate::Layer::structural_generation)
    /// moved too may have gained or lost specs, children, arcs or variant
    /// sets. Layer methods and transactions retain prim paths for the most
    /// recent 64 authored batches; complete history maps structural changes to
    /// dependent subtrees and opinion changes to their contributing prims.
    /// Unknown edits, expired history, and layer arrival/removal use conservative
    /// layer notifications or full structural rebuilds.
    ///
    /// The layers the stage reads are its root layer stack and every layer
    /// stack a reference or payload authored in them targets, including
    /// layers that contribute no opinions yet, such as an empty sublayer.
    /// The stage sees their generations when it composes or rebuilds, and
    /// the generations its own [`apply`](Self::apply) moves. So after edits
    /// made through [`Layer`](crate::Layer) methods by code that does not
    /// notify the stage, this finds the layers they changed, and the next
    /// [`recompose`](Self::recompose) stops serving what those layers no
    /// longer hold.
    ///
    /// Each stage keeps its own generation cursor; polling one client does
    /// not consume another client's authored evidence. A host that separately
    /// notified an edit can still see its layer reported here. Every
    /// mutating [`Layer`](crate::Layer) method records its edit, so no
    /// write goes unseen.
    ///
    /// OpenUSD: `UsdStage` handles `SdfNotice::LayersDidChange`, resyncing
    /// the prims of significant changes and updating the info of the rest.
    pub fn notify_changed_layers(&mut self, store: &dyn LayerStore) -> Vec<LayerId> {
        if self.generation_poll_is_current(store) {
            return Vec::new();
        }
        let before = self.store_poll_revision(store);
        let mut changed: Vec<(LayerId, Option<LayerGenerations>)> = self
            .generations
            .iter()
            .map(|(layer, seen)| (*layer, *seen, generations_of(store, *layer)))
            .filter(|(_, seen, found)| seen != found)
            .map(|(layer, _, found)| (layer, found))
            .collect();
        self.remember_generation_poll(store, before);
        sort::sort_unstable_by_key(&mut changed, |(layer, _)| *layer);
        // The layers whose changes only add layers to the layer stacks
        // holding them, or that join one: a host bound a sublayer's asset,
        // or read a sublayer's layer.
        let mut restacked = false;
        for &(layer, found) in &changed {
            let seen = self.generations.insert(layer, found).flatten();
            match (seen, found) {
                (Some(seen), Some(found)) => match source_changes(store, layer, seen.0) {
                    Some((paths, _)) if seen.1 == found.1 => {
                        self.notify_layer_prim_edits(layer, &paths);
                    }
                    Some((paths, supports)) => {
                        self.queue_source_structure(store, layer, &paths, &supports);
                    }
                    None if seen.1 == found.1 => self.notify_layer_edit(layer),
                    None if store
                        .layer(layer)
                        .is_some_and(|found| found.changed_layer_stack_only_since(seen.0)) =>
                    {
                        restacked = true;
                    }
                    None => self.notify_structural_change(),
                },
                (None, Some(_)) if self.is_bound_sublayer(store, layer) => restacked = true,
                _ => self.notify_structural_change(),
            }
        }
        if restacked {
            self.notify_layer_stack_change();
        }
        if !changed.is_empty() {
            self.preparation_generations_dirty = true;
            self.publish_preparation(store);
        }
        changed.into_iter().map(|(layer, _)| layer).collect()
    }

    /// Forgets what the stage keeps of each layer of `layers` that its
    /// composition does not use ([`Stage::used_layers`], clips included),
    /// which the host released from the store
    /// ([`crate::InMemoryStore::release_layers`]): the generations it last
    /// saw, the arcs and child specs it read. Changes nothing composed and
    /// queues no notice. A later read of the layer is then heard as a new
    /// layer is, through the binding that names it, not as a layer that
    /// changed while the stage watched it. A layer of `layers` the
    /// composition uses is kept.
    ///
    /// OpenUSD frees a layer no layer stack holds
    /// (`pxr/usd/pcp/layerStackRegistry.cpp` holds stacks weakly), and opens
    /// it again when composition next asks for it.
    pub fn forget_released_layers(&mut self, layers: &[LayerId]) {
        let clips = self.stage.clip_layers();
        let released: SortedSet<LayerId> = layers
            .iter()
            .copied()
            .filter(|layer| !self.stage.uses_layer(*layer) && clips.binary_search(layer).is_err())
            .collect();
        if released.is_empty() {
            return;
        }
        self.preparation_generations_dirty = true;
        for layer in &released {
            self.generations.remove(layer);
        }
        self.layer_discovery.forget(&released);
        self.child_index.forget(&released);
    }

    /// Records the generations of every layer the stage reads.
    fn record_generations(&mut self, store: &dyn LayerStore) {
        let before = self.store_poll_revision(store);
        let mut layers = self.layer_discovery.participating_on(
            store,
            self.root,
            &self.options.muted_layers,
            &self.options.thread_budget(),
        );
        if let Some(session) = self.options.session_layer {
            layers.extend(self.layer_discovery.participating(
                store,
                session,
                &self.options.muted_layers,
            ));
            if self.layer_discovery.has_expressions() {
                for walked in crate::expression_variables::walk_identifier(
                    store,
                    crate::LayerStackIdentifier {
                        root: self.root,
                        session: Some(session),
                    },
                )
                .stacks
                {
                    if walked.stack.chains.iter().any(|chain| {
                        chain.iter().any(|id| {
                            self.options.muted_layers.contains(&id.root)
                                || id
                                    .session
                                    .is_some_and(|s| self.options.muted_layers.contains(&s))
                        })
                    }) {
                        continue;
                    }
                    layers.extend(
                        walked
                            .stack
                            .layers
                            .into_iter()
                            .filter(|id| !self.options.muted_layers.contains(id)),
                    );
                }
            }
        }
        layers.extend(self.stage.clip_layers());
        // A dynamic payload's layer is bound by the identifier its composed
        // arguments form, which no authored arc spells: watch it, and what
        // it reads, as composition found them.
        for layer in self.stage.dynamic_layers() {
            layers.extend(self.layer_discovery.participating(
                store,
                layer,
                &self.options.muted_layers,
            ));
        }
        self.preparation_generations_dirty = true;
        self.generations = layers
            .into_iter()
            .map(|layer| (layer, generations_of(store, layer)))
            .collect();
        self.remember_generation_poll(store, before);
    }

    /// Notifies that opinions in `layer` have been edited.
    ///
    /// Marks all prims that receive opinions from this layer, or that a
    /// reference or payload authored in it reaches, as invalidation roots.
    /// Propagation to transitive dependents is deferred to
    /// [`recompose`](Self::recompose).
    ///
    /// An edit to the offset or scale a layer stack reads the layer with
    /// (its entry in a parent's sublayers) retimes those same prims; notify
    /// it here for the layer and for each of its own sublayers.
    ///
    /// Spec: AOUSD Core §12.3.2.1 (sublayer offsets apply to the arcs the
    /// layer authors).
    pub fn notify_layer_edit(&mut self, layer: LayerId) {
        if self.options.muted_layers.contains(&layer) {
            return;
        }
        if let Some(prims) = self.layer_to_prims.get(&layer) {
            for &prim in prims {
                self.tracker.mark(prim, OPINION_EDIT);
            }
        }
    }

    /// Notifies that the prim specs at `prims` within `layer` have had
    /// opinions edited.
    ///
    /// `prims` are source paths in `layer`'s own namespace, not composed
    /// stage paths. Each is mapped through the composed prim indexes to every
    /// composed prim that draws a spec or opinion from that site (see
    /// [`composed_prims_for_source`](Self::composed_prims_for_source)); those
    /// prims are marked dirty, and their transitive dependents are expanded
    /// at drain time. For example, editing `/Source` in a library layer that
    /// is referenced at `/A` marks `/A`.
    ///
    /// This is more precise than [`notify_layer_edit`](Self::notify_layer_edit).
    /// Source paths that no composed prim currently draws on are ignored:
    /// adding a spec there, or editing composition arcs, is a structural
    /// change and must be reported with
    /// [`notify_structural_change`](Self::notify_structural_change).
    ///
    /// A prim whose dynamic payload arguments were composed from one of the
    /// specs is marked too ([`Prim::dynamic_dependency`](crate::Prim::dynamic_dependency)): the edit may have
    /// changed them, and so the layer its payload targets.
    pub fn notify_layer_prim_edits(&mut self, layer: LayerId, prims: &[PathId]) {
        self.mark_source_prims(layer, prims);
        if self.options.muted_layers.contains(&layer) {
            return;
        }
        for &source in prims {
            if let Some(dests) = self.dynamic_to_prims.get(&(layer, source)) {
                for &prim in dests {
                    self.tracker.mark(prim, OPINION_EDIT);
                }
            }
        }
    }

    /// Marks the composed prims drawing specs or opinions from `prims`
    /// of `layer` ([`Self::notify_layer_prim_edits`] without the dynamic
    /// argument dependents).
    fn mark_source_prims(&mut self, layer: LayerId, prims: &[PathId]) {
        if self.options.muted_layers.contains(&layer) {
            return;
        }
        // The share and the tracker are separate fields: borrow them apart.
        let share = self
            .sources
            .get_mut()
            .layer(&self.stage, layer, &self.layer_to_prims);
        for &source in prims {
            for &prim in share.prims(source) {
                self.tracker.mark(prim, OPINION_EDIT);
            }
        }
    }

    /// The composed prims whose dynamic payload arguments `inputs` may
    /// change: those that composed them from an edited spec, for which the
    /// edited field or attribute default is relevant and the format says
    /// the change may affect them ([`crate::DynamicDependency::can_field_change_affect_args`]).
    ///
    /// OpenUSD: `Pcp_DoesInfoChangeAffectFileFormatArguments` and
    /// `Pcp_DoesAttributeChangeAffectFileFormatArguments`
    /// (`pxr/usd/pcp/changes.cpp`).
    fn argument_dependents(
        &self,
        store: &dyn LayerStore,
        inputs: &[crate::edit::ArgumentInput],
    ) -> Vec<PathId> {
        use crate::edit::ArgumentName;
        let mut out = Vec::new();
        for input in inputs {
            if self.options.muted_layers.contains(&input.layer) {
                continue;
            }
            let Some(dests) = self.dynamic_to_prims.get(&(input.layer, input.prim)) else {
                continue;
            };
            for &prim in dests {
                let Some(dependency) = self.stage.dynamic_dependency(prim) else {
                    continue;
                };
                let (old, new) = (input.old.as_ref(), input.new.as_ref());
                let affects = match input.name {
                    ArgumentName::Field(field) => dependency.can_field_change_affect_args(
                        store.tokens().resolve(field),
                        old,
                        new,
                    ),
                    ArgumentName::Default(name) => dependency
                        .can_attribute_default_change_affect_args(
                            store.tokens().resolve(name),
                            old,
                            new,
                        ),
                };
                if affects {
                    out.push(prim);
                }
            }
        }
        sort::sort_unstable(&mut out);
        out.dedup();
        out
    }

    /// Returns the composed prims whose prim index draws specs or opinions
    /// from the prim spec at `source` within `layer`, in namespace order
    /// ([`crate::PathInterner::cmp_paths`]).
    ///
    /// The mapping is taken from the composed prim indexes (local opinions,
    /// variants, and every arc, including nested ones), so a library prim
    /// referenced from several places maps to each referencing prim. It
    /// reflects the last composition; it is updated by
    /// [`recompose`](Self::recompose).
    ///
    /// # Panics
    ///
    /// When `store` does not hold the token and path interners the stage
    /// was composed with, as [`Stage::view`] does.
    #[must_use]
    pub fn composed_prims_for_source(
        &self,
        layer: LayerId,
        source: PathId,
        store: &dyn LayerStore,
    ) -> Vec<PathId> {
        self.stage
            .assert_store(store, "LiveStage::composed_prims_for_source");
        let mut prims = self.prims_for_source(layer, source);
        store.paths().sort_paths(&mut prims, store.tokens());
        prims
    }

    /// The prims of [`Self::composed_prims_for_source`], in no order.
    ///
    /// The first ask of a site of `layer` finds the layer's share of
    /// [`Self::sources`] ([`Self::source_share`]), under the lock a shared
    /// borrow needs to find it.
    fn prims_for_source(&self, layer: LayerId, source: PathId) -> Vec<PathId> {
        let collect = |share: &LayerSources| share.prims(source).copied().collect();
        self.sources
            .read(|index| index.get(layer).map(collect))
            .unwrap_or_else(|| {
                self.sources
                    .write(|index| collect(index.layer(&self.stage, layer, &self.layer_to_prims)))
            })
    }

    /// The share of `layer` in [`Self::sources`]: the composed prims by the
    /// sites of `layer` they draw on, found from the prims recorded as
    /// drawing on the layer the first time an edit asks for it, so the
    /// cost is that of those prims, whatever the number of layers. An
    /// exclusive borrow reads it without locking.
    fn source_share(&mut self, layer: LayerId) -> &LayerSources {
        self.sources
            .get_mut()
            .layer(&self.stage, layer, &self.layer_to_prims)
    }

    /// Notifies that a specific prim's opinions have changed (any layer).
    ///
    /// This is more precise than [`notify_layer_edit`](Self::notify_layer_edit):
    /// only the named prim is marked dirty (plus its transitive dependents at
    /// drain time), rather than every prim that receives opinions from the layer.
    pub fn notify_prim_edit(&mut self, prim: PathId) {
        self.tracker.mark(prim, OPINION_EDIT);
    }

    /// Batch-marks multiple prims as dirty (any layer).
    ///
    /// Equivalent to calling [`notify_prim_edit`](Self::notify_prim_edit) for
    /// each prim, but more convenient for bulk edits.
    pub fn notify_prim_edits(&mut self, prims: &[PathId]) {
        for &prim in prims {
            self.tracker.mark(prim, OPINION_EDIT);
        }
    }

    /// Notifies that the `defaultPrim` of `layer` was authored, changed or
    /// cleared.
    ///
    /// A reference or payload with no authored prim path targets the prim
    /// `defaultPrim` names, so the change retargets every such arc to
    /// `layer`: the prims it composes into gain and lose children. When any
    /// composed prim has such an arc (see
    /// [`prims_using_default_prim`](Self::prims_using_default_prim)), including
    /// one that did not resolve, the next [`recompose`](Self::recompose)
    /// rebuilds the whole stage, as for
    /// [`notify_structural_change`](Self::notify_structural_change).
    /// Otherwise nothing depends on the change and nothing is recomposed.
    ///
    /// Spec: AOUSD Core §10.3.2.1 (an omitted prim path assumes the
    /// `defaultPrim` of the target layer). OpenUSD treats a `defaultPrim`
    /// change as a resync of the prims that depend on it (`PcpChanges::DidChange`
    /// in `pxr/usd/pcp/changes.cpp`).
    pub fn notify_default_prim_edit(&mut self, layer: LayerId) {
        if self
            .default_prim_dependents
            .get(&layer)
            .is_some_and(|prims| !prims.is_empty())
        {
            self.needs_full_rebuild = true;
        }
    }

    /// Returns the composed prims with a reference or payload, authored or
    /// reached through other arcs, that targets the `defaultPrim` of `layer`,
    /// in namespace order ([`crate::PathInterner::cmp_paths`]). Prims whose
    /// arc did not resolve are included.
    ///
    /// These are the prims a
    /// [`notify_default_prim_edit`](Self::notify_default_prim_edit) of
    /// `layer` recomposes. The set reflects the last composition.
    ///
    /// # Panics
    ///
    /// When `store` does not hold the token and path interners the stage
    /// was composed with, as [`Stage::view`] does.
    #[must_use]
    pub fn prims_using_default_prim(&self, layer: LayerId, store: &dyn LayerStore) -> Vec<PathId> {
        self.stage
            .assert_store(store, "LiveStage::prims_using_default_prim");
        let mut prims: Vec<PathId> = self
            .default_prim_dependents
            .get(&layer)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        store.paths().sort_paths(&mut prims, store.tokens());
        prims
    }

    /// Notifies that the `layerRelocates` metadata of `layer` was authored,
    /// changed or cleared.
    ///
    /// Relocates move prims within the namespace of every layer stack
    /// holding the layer, and of every namespace those layer stacks are
    /// mapped into, so when the stage composes any layer stack holding
    /// `layer` the next [`recompose`](Self::recompose) rebuilds the whole
    /// stage, as for
    /// [`notify_structural_change`](Self::notify_structural_change).
    /// Otherwise nothing depends on the change and nothing is recomposed.
    ///
    /// Opinion edits at relocation sources and targets need no such
    /// notification: [`notify_layer_prim_edits`](Self::notify_layer_prim_edits)
    /// recomposes the relocated prims that read them.
    ///
    /// Spec: AOUSD Core §10.3.2.6. OpenUSD treats a relocates change as a
    /// significant change of the layer stack (`PcpChanges::DidChange` in
    /// `pxr/usd/pcp/changes.cpp`).
    pub fn notify_relocates_edit(&mut self, layer: LayerId) {
        if self.relocation_layers.contains(&layer) {
            self.needs_full_rebuild = true;
        }
    }

    /// Notifies that the `expressionVariables` metadata of `layer` was
    /// authored, changed or cleared.
    ///
    /// Composition evaluates the variable expressions of asset paths and
    /// variant selections with the expression variables of the layer
    /// stacks that author them, which the root layers of those layer
    /// stacks, and of the layer stacks referencing them, provide (see
    /// [`crate::variable_expression`]). When a variable composition read
    /// from `layer` now has another value in `store`, or is now set where
    /// composition found it unset, the next [`recompose`](Self::recompose)
    /// rebuilds the whole stage, as for
    /// [`notify_structural_change`](Self::notify_structural_change).
    /// Otherwise nothing depends on the change and nothing is recomposed.
    ///
    /// OpenUSD records the variables each layer stack's expressions use
    /// (`PcpExpressionVariablesDependencyData`) and resyncs the prims that
    /// use a changed one (`PcpChanges::DidChange` in
    /// `pxr/usd/pcp/changes.cpp`).
    pub fn notify_expression_variables_edit(&mut self, store: &dyn LayerStore, layer: LayerId) {
        if self.expression_variables.changed(store, layer) {
            self.needs_full_rebuild = true;
        }
    }

    /// Notifies that a structural change occurred (prims added/removed, arcs changed).
    ///
    /// This forces a full rebuild on the next [`recompose`](Self::recompose)
    /// call, which also indexes the child specs of every layer anew rather
    /// than trusting the generations it indexed them at.
    pub fn notify_structural_change(&mut self) {
        self.needs_full_rebuild = true;
        self.layer_stack_diff = None;
        self.child_index.clear();
    }

    /// Whether `layer` is bound to a sublayer of a layer the stage reads,
    /// one that is not muted.
    fn is_bound_sublayer(&self, store: &dyn LayerStore, layer: LayerId) -> bool {
        !self.options.muted_layers.contains(&layer)
            && self.generations.iter().any(|(&parent, seen)| {
                seen.is_some()
                    && !self.options.muted_layers.contains(&parent)
                    && store.layer(parent).is_some_and(|found| {
                        found
                            .sublayers
                            .iter()
                            .any(|entry| entry.stored_layer(store, parent) == Some(layer))
                    })
            })
    }

    /// Notifies that layers joined the layer stacks the stage uses, with no
    /// other change: the next [`recompose`](Self::recompose) composes the
    /// prims whose specs those layers hold, carries every other prim across
    /// the change ([`Self::recompose_restacked`]), and reports what it
    /// composes differently ([`layer_stack_changes`]), when nothing else is
    /// pending; otherwise it is a structural change
    /// ([`Self::notify_structural_change`]).
    fn notify_layer_stack_change(&mut self) {
        // Layers muted or unmuted change spec stacks alone too.
        let previous = self.stage.options();
        let controls_mute_only = !self.controls_pending
            || (previous.load_rules == self.options.load_rules
                && previous.mask == self.options.mask);
        let alone = !self.needs_full_rebuild
            && controls_mute_only
            && self.structural_roots.is_empty()
            && self.structural_sources.is_empty()
            && self.support_sources.is_empty()
            && !self.tracker.has_invalidated(OPINION_EDIT);
        self.notify_structural_change();
        if alone {
            self.layer_stack_diff = Some(LayerStackDiff::default());
        }
    }

    /// Recomposes affected prims and returns the set of prims that were updated.
    ///
    /// - If the layer stacks the stage reads changed alone (a sublayer
    ///   inserted, removed, reordered or bound, a layer muted or unmuted),
    ///   composes the prims whose specs the layers that came, went or moved
    ///   hold, carries every other prim index across the change (its layers
    ///   renumbered), and returns the prims composed. A changed sublayer
    ///   offset, and what this cannot carry, composes the whole stage.
    /// - If another structural change was notified, performs a full rebuild and
    ///   returns every prim path of the new stage plus every path that the
    ///   previous stage had and the new one lacks (removed prims), in
    ///   namespace order ([`crate::PathInterner::cmp_paths`]). Removal is computed as a before/after difference; callers
    ///   can tell removed paths apart with [`Stage::prim`]. Surviving
    ///   paths are reported whether or not they changed: the rebuild does not
    ///   classify value, hierarchy, or asset changes per path.
    /// - If no prims are invalidated, returns an empty vec.
    /// - Otherwise, drains the invalidation set (expanding lazy roots to all
    ///   transitive dependents), performs a scoped recomposition, and updates
    ///   the dependency graph incrementally for the affected prims. Only the
    ///   affected prims' indexes are replaced; the hierarchy is kept.
    /// - If the scoped recomposition changes an affected prim's contributing
    ///   specs (for example another variant branch is selected), its
    ///   descendants and their dependents are recomposed too, and returned
    ///   with the affected prims.
    /// - If the scoped recomposition shows that an affected prim appeared,
    ///   disappeared, or changed its children (for example `active` or child
    ///   reordering edits), replaces complete affected subtrees. Unknown scope,
    ///   relocations and global composition errors require a full rebuild.
    ///
    /// Edits that introduce prims this stage has never populated (new specs,
    /// new arcs, a variant selection that adds children) are not visible to a
    /// scoped recomposition and must be reported with
    /// [`notify_structural_change`](Self::notify_structural_change).
    /// [`LiveStage::apply`] reports its edits itself, and
    /// [`notify_changed_layers`](Self::notify_changed_layers) finds layers
    /// edited without a notification.
    pub fn recompose(&mut self, store: &mut dyn LayerStore) -> Vec<PathId> {
        let mut changes = Changes::default();
        let mut paths = self.recompose_report(store, Some(&mut changes));
        if !self.exact_report {
            let info_only = core::mem::take(&mut changes.changed_info_only);
            include_resyncs(store, &mut changes, &info_only);
        }
        self.notices.publish(&mut changes, &self.stage, store);
        store.paths().sort_paths(&mut paths, store.tokens());
        paths
    }

    /// Recomposes pending external edits and returns conservative change evidence.
    ///
    /// Call `notify_changed_layers` or an explicit notification first. External
    /// edits do not carry field inventories, so affected prims are resynced.
    /// Unlike `recompose`, this distinguishes removals and subtree invalidation.
    pub fn recompose_changes(&mut self, store: &mut dyn LayerStore) -> Changes {
        let mut changes = Changes::default();
        self.recompose_report(store, Some(&mut changes));
        // A layer of the stage's own layer stack muted or unmuted alone is
        // reported from a comparison of the stages, as it is.
        if !self.exact_report {
            let info_only = core::mem::take(&mut changes.changed_info_only);
            include_resyncs(store, &mut changes, &info_only);
        }
        self.notices.publish(&mut changes, &self.stage, store);
        changes
    }

    /// Detects source edits and recomposes before exposing a current scene.
    ///
    /// Checks participating layer generations when the store reports a new
    /// revision or has no revision to compare. Layer methods and transactions
    /// need no observer-specific authoring session. Every
    /// mutating [`crate::Layer`] method records its edit. Unknown source
    /// changes produce conservative resyncs. Like OpenUSD's layer notices,
    /// evidence belongs to the stage, independently of its consumers; unlike
    /// OpenUSD's synchronous dispatch, synchronization here is explicit.
    ///
    /// Synchronizing (or recomposing) against a store other than the one the
    /// stage was composed from, such as an [`crate::InMemoryStore::snapshot`]
    /// published in its place, rebinds the stage to that store: it is
    /// rebuilt in full there ([`RecompositionWork::full_rebuild`]) and
    /// reports a pseudo-root resync. This is the only way a stage changes
    /// stores; [`Self::apply`] rejects another store
    /// ([`EditError::ForeignStore`]).
    pub fn synchronize(&mut self, store: &mut dyn LayerStore) {
        self.notify_changed_layers(store);
        self.recompose_changes(store);
    }

    /// Registers a callback after each completed composed change batch.
    ///
    /// Runs synchronously after `apply`, `recompose`, `recompose_changes` or
    /// `synchronize` updates the stage. Source edits outside the stage are
    /// discovered at synchronization, not at mutation time. Callbacks may inspect
    /// the notice's stage/store but cannot mutate them while borrowed. Queue
    /// follow-up edits for after this call returns. Callbacks run in registration
    /// order; a panic propagates and skips later callbacks, but history is already
    /// recorded. Callbacks remain installed until unsubscribed or the stage drops.
    /// Send + Sync preserve `LiveStage`'s thread-transfer traits; dispatch itself
    /// is synchronous and never starts threads.
    pub fn subscribe_changes(
        &mut self,
        callback: impl FnMut(ChangeNotice<'_>) + Send + Sync + 'static,
    ) -> ChangeSubscription {
        self.notices.subscribe(callback)
    }

    /// Removes a callback. Returns false for an absent or foreign subscription.
    pub fn unsubscribe_changes(&mut self, subscription: &ChangeSubscription) -> bool {
        self.notices.unsubscribe(subscription)
    }

    /// The stage's composed revision: it advances with each composition
    /// that changes the stage (each batch [`Self::subscribe_changes`]
    /// callbacks hear), and no other way, so two equal readings mean the
    /// stage composed nothing new in between. A [`ChangeCursor`] starts at
    /// it; reading it retains no history.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.notices.current_revision()
    }

    /// Starts an independent observer at the current composed revision.
    ///
    /// Reports are retained only after the first cursor is created. The default
    /// budget is 64 batches and 1 MiB. Missing evidence causes an explicit history
    /// error requiring derived-state recovery. No callbacks are registered.
    pub fn change_cursor(&mut self) -> ChangeCursor {
        self.notices.cursor()
    }

    /// Changes composed-report retention and immediately evicts excess evidence.
    /// This does not change source layers' independent authored-evidence budgets.
    /// Oversized reports still notify callbacks but cannot be replayed by cursors.
    pub fn set_change_history_budget(&mut self, budget: crate::ChangeHistoryBudget) {
        self.notices.set_budget(budget);
    }
    /// Current composed-report retention budget.
    pub fn change_history_budget(&self) -> crate::ChangeHistoryBudget {
        self.notices.budget()
    }
    /// Report-storage memory and cumulative retention work. No report clones
    /// are retained before the first change cursor enables replay.
    pub fn change_history_stats(&self) -> crate::ChangeHistoryStats {
        self.notices.stats()
    }

    /// Borrows reports since this cursor and advances it to the current revision.
    ///
    /// Reading never consumes another observer's reports. An expired cursor is
    /// advanced too: the caller must rebuild before using it again. A cursor
    /// from another stage is rejected without modification. The returned
    /// iterator must be processed in full; dropping it discards the remainder
    /// for this cursor. Call [`Self::synchronize`] first to detect source edits.
    pub fn changes_since<'a>(
        &'a self,
        cursor: &mut ChangeCursor,
    ) -> Result<impl Iterator<Item = &'a Changes> + use<'a>, ChangeHistoryError> {
        self.notices.read(cursor)
    }

    fn recompose_report(
        &mut self,
        store: &mut dyn LayerStore,
        mut changes: Option<&mut Changes>,
    ) -> Vec<PathId> {
        self.exact_report = false;
        let was_spent = self.stage.reached_node_limit();
        let mut recomposed = self.recompose_pending(store, changes.as_deref_mut());
        if !recomposed.is_empty()
            && !self.work.full_rebuild
            && (was_spent || self.stage.reached_node_limit())
        {
            recomposed = self.rebuild_spent(store, changes, recomposed);
        }
        self.publish_preparation(store);
        recomposed
    }

    /// Recomposes the whole stage after an edit's partial recomposition,
    /// `recomposed`, when the stage stopped at its node limit
    /// ([`crate::CompositionLimits::prim_index_nodes`]) before the edit or
    /// after it: composition stops at the first prim, in traversal order,
    /// that reaches the limit over the whole stage, which no partial
    /// recomposition knows, and the prims a stage stopped before are
    /// composed by none. The stage is then the one a new composition
    /// builds, and `changes` hold both passes, against the stage before
    /// the edit. The work stays bounded by the limit, twice over.
    ///
    /// Spec: AOUSD Core §10.6, §11; OpenUSD has no limit (see
    /// [`crate::composition_limits`]).
    fn rebuild_spent(
        &mut self,
        store: &mut dyn LayerStore,
        mut changes: Option<&mut Changes>,
        mut recomposed: Vec<PathId>,
    ) -> Vec<PathId> {
        let first = changes.as_deref_mut().map(|changes| {
            (
                core::mem::take(&mut changes.created),
                core::mem::take(&mut changes.removed),
            )
        });
        self.needs_full_rebuild = true;
        recomposed.extend(self.recompose_pending(store, changes.as_deref_mut()));
        sort::sort_unstable(&mut recomposed);
        recomposed.dedup();
        if let (Some(changes), Some((created, removed))) = (changes, first) {
            // Prims the first pass created and the second removed were
            // never there, nor were those it removed and the second created.
            let again: HashSet<PathId> = changes.created.iter().copied().collect();
            let gone: HashSet<PathId> = changes.removed.iter().copied().collect();
            let first_created: HashSet<PathId> = created.iter().copied().collect();
            let first_removed: HashSet<PathId> = removed.iter().copied().collect();
            let mut net_created: Vec<PathId> = created
                .into_iter()
                .filter(|path| !gone.contains(path))
                .collect();
            net_created.extend(
                changes
                    .created
                    .iter()
                    .filter(|path| !first_removed.contains(*path)),
            );
            let mut net_removed: Vec<PathId> = removed
                .into_iter()
                .filter(|path| !again.contains(path))
                .collect();
            net_removed.extend(
                changes
                    .removed
                    .iter()
                    .filter(|path| !first_created.contains(*path)),
            );
            sort::sort_unstable(&mut net_created);
            sort::sort_unstable(&mut net_removed);
            changes.created = net_created;
            changes.removed = net_removed;
            // The second pass resyncs the pseudo-root.
            changes.changed_info_only.clear();
        }
        recomposed
    }

    fn recompose_pending(
        &mut self,
        store: &mut dyn LayerStore,
        mut changes: Option<&mut Changes>,
    ) -> Vec<PathId> {
        self.reset_work();
        // Store snapshots preserve old numeric IDs but have independent future
        // interning domains. Layer generations alone cannot detect publication
        // of that snapshot; refresh all retained affinity and dependency evidence.
        self.needs_full_rebuild |= self.stage.store_identity() != Some(&store.identity());
        if self.needs_full_rebuild {
            return self.full_rebuild(store, changes);
        }
        if self.controls_pending
            || !self.structural_roots.is_empty()
            || !self.structural_sources.is_empty()
            || !self.support_sources.is_empty()
        {
            return self.recompose_controls(store, changes);
        }

        if !self.tracker.has_invalidated(OPINION_EDIT) {
            return Vec::new();
        }

        // Drain with lazy expansion: roots → all transitive dependents.
        let mut affected: Vec<PathId> = self
            .tracker
            .drain(OPINION_EDIT)
            .affected()
            .scratch(&mut self.traversal_scratch)
            .run()
            .collect();
        let mut resynced_roots = Vec::new();
        let mut partial = loop {
            let partial = self.compose_scoped(store, &affected);
            self.work.composed_prim_indexes += partial.composition_work().composed_prim_indexes;

            // An opinion edit that turns out to change hierarchy (activation,
            // child ordering, a dynamic payload's arguments, ...) cannot be
            // patched from a masked composition, whose child lists are
            // partial by construction.
            if self.stage.hierarchy_diverges(&partial, &affected) {
                return self.recompose_diverging(store, partial, affected, changes);
            }

            // A prim whose contributing specs change (another variant
            // branch selected) changes its descendants' prim indexes too:
            // recompose them, and what depends on them, as well.
            if changes.is_some() {
                resynced_roots.extend(
                    affected
                        .iter()
                        .copied()
                        .filter(|path| self.stage.sources_changed(&partial, *path)),
                );
            }
            let resynced = self.stage.resynced_descendants(&partial, &affected);
            if resynced.is_empty() {
                break partial;
            }
            for prim in resynced {
                self.tracker.mark(prim, OPINION_EDIT);
            }
            affected.extend(
                self.tracker
                    .drain(OPINION_EDIT)
                    .affected()
                    .scratch(&mut self.traversal_scratch)
                    .run(),
            );
            sort::sort_unstable(&mut affected);
            affected.dedup();
        };

        // Extract partial dependency data before merging the stage.
        let mut partial_deps = partial.take_deps().unwrap_or_default();
        self.expression_variables
            .extend(core::mem::take(&mut partial_deps.expression_variables));

        self.work.replaced_prim_indexes = affected.len();
        // Replace only the recomposed prim indexes; hierarchy is unchanged.
        self.stage
            .merge_prims_from(store, partial, &affected, &affected);
        // A metadata-only clip edit can introduce an already resident layer.
        // Start watching it without acknowledging unrelated, unnotified edits
        // to layers whose generations were already tracked.
        for layer in self.stage.clip_layers() {
            if let hashbrown::hash_map::Entry::Vacant(entry) = self.generations.entry(layer) {
                entry.insert(generations_of(store, layer));
                self.preparation_generations_dirty = true;
            }
        }

        self.update_prim_edges(&affected, &partial_deps);
        for &prim in &affected {
            self.reindex_sources(store.paths(), prim);
        }

        if let Some(changes) = changes.as_mut() {
            changes.resynced = minimal_roots(store, &resynced_roots);
            let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
            changes.changed_info_only = affected
                .iter()
                .copied()
                .filter(|path| !is_beneath_set(store, *path, &resynced))
                .collect();
        }
        affected
    }

    /// Recomposes `affected`, composed as `partial`, when some of them
    /// change hierarchy or contributing specs: those are resynced with
    /// their namespace ([`Self::recompose_controls`]); the rest, outside
    /// their subtrees, keep the indexes `partial` composed for them, as an
    /// opinion edit does, so a batch's other edits are not resynced with
    /// them.
    fn recompose_diverging(
        &mut self,
        store: &mut dyn LayerStore,
        mut partial: Stage,
        affected: Vec<PathId>,
        mut changes: Option<&mut Changes>,
    ) -> Vec<PathId> {
        let (diverging, rest): (Vec<PathId>, Vec<PathId>) =
            affected.iter().copied().partition(|prim| {
                self.stage.hierarchy_diverges(&partial, &[*prim])
                    || self.stage.sources_changed(&partial, *prim)
            });
        // Neither beneath a diverging prim nor above one; both are ancestor
        // walks, as a diverging edit can resync every prim referencing it.
        let diverging_set: HashSet<PathId> = diverging.iter().copied().collect();
        let mut above = HashSet::new();
        for &prim in &diverging {
            controls::insert_ancestors(store.paths(), &mut above, prim);
        }
        let rest: Vec<PathId> = rest
            .into_iter()
            .filter(|prim| !is_beneath_set(store, *prim, &diverging_set) && !above.contains(prim))
            .collect();
        if rest.is_empty() {
            self.structural_roots.extend(affected);
            return self.recompose_controls(store, changes);
        }
        let mut partial_deps = partial.take_deps().unwrap_or_default();
        self.expression_variables
            .extend(core::mem::take(&mut partial_deps.expression_variables));
        self.stage.merge_prims_from(store, partial, &rest, &rest);
        self.update_prim_edges(&rest, &partial_deps);
        for &prim in &rest {
            self.reindex_sources(store.paths(), prim);
        }
        let replaced = rest.len();
        self.structural_roots.extend(diverging);
        let mut recomposed = self.recompose_controls(store, changes.as_deref_mut());
        self.work.replaced_prim_indexes += replaced;
        if let Some(changes) = changes {
            let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
            changes.changed_info_only.extend(
                rest.iter()
                    .copied()
                    .filter(|prim| !is_beneath_set(store, *prim, &resynced)),
            );
        }
        recomposed.extend(rest);
        sort::sort_unstable(&mut recomposed);
        recomposed.dedup();
        recomposed
    }

    /// Physical sharing of this retained client's layer-contributor sets.
    /// Excludes reverse indexes, invalidation topology and allocator overhead.
    #[must_use]
    pub fn layer_dependency_storage(&self) -> crate::LayerDependencyStorage {
        self.prim_to_layers.storage()
    }

    /// Returns a reference to the underlying composed stage.
    #[must_use]
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// The composed stage bound to `store`, which holds the layers it was
    /// composed from (see [`crate::StageView`]).
    ///
    /// # Panics
    ///
    /// When `store` is not that store, as [`Stage::view`] does.
    #[must_use]
    #[track_caller]
    pub fn view<'a>(&'a self, store: &'a dyn LayerStore) -> crate::StageView<'a> {
        self.stage.view(store)
    }

    /// Replaces dependency data for the affected batch, leaving other
    /// dependents intact. Scan global metadata once, not once per prim.
    fn update_prim_edges(&mut self, affected: &[PathId], partial: &CompositionDeps) {
        // Relocation tables are consulted even when currently empty. A newly
        // introduced stack must receive future table-change notifications too;
        // retain conservative watches until a full rebuild re-establishes them.
        for &layer in &partial.relocation_layers {
            if self.relocation_layers.insert(layer) {
                self.relocation_check = None;
            }
        }
        let affected_set: HashSet<_> = affected.iter().copied().collect();
        let mut new_arcs: Vec<_> = partial
            .arcs
            .iter()
            .filter(|arc| affected_set.contains(&arc.target))
            .copied()
            .collect();
        sort::sort_unstable_by_key(&mut new_arcs, |arc| arc.target);
        let arcs_of = |prim: PathId| {
            let start = new_arcs.partition_point(|arc| arc.target < prim);
            let end = new_arcs.partition_point(|arc| arc.target <= prim);
            &new_arcs[start..end]
        };
        self.drop_shared_edges(affected, arcs_of);
        for &prim in affected {
            self.update_prim_graph_edges(prim, partial, arcs_of(prim));
        }

        // Scoped composition also holds supporting source prims. Only
        // replace dependencies for prims whose indexes were merged.
        for dependents in self.default_prim_dependents.values_mut() {
            dependents.retain(|prim| !affected_set.contains(prim));
        }
        for (layer, dependents) in &partial.default_prim_dependents {
            for prim in dependents
                .iter()
                .filter(|&prim| affected_set.contains(prim))
            {
                self.default_prim_dependents
                    .entry(*layer)
                    .or_default()
                    .insert(*prim);
            }
        }
        self.default_prim_dependents
            .retain(|_, dependents| !dependents.is_empty());
    }

    /// Removes, in one pass per key, the edges that many of `affected`
    /// lose to one key: those to it that `arcs_of` no longer lists.
    ///
    /// The invalidation graph finds an edge it removes in the list of its
    /// key's dependents, so replacing each dependent's edges in turn costs
    /// that list once per dependent: quadratic when an edit resyncs or
    /// unloads many prims drawing on one site, as 20,000 prims referencing
    /// one prim or holding one payload do. Removing the key drops its
    /// whole list at once; the key's own edges, and those of the
    /// dependents that keep theirs, go back, without the cycle checks
    /// they passed when first added.
    fn drop_shared_edges<'a>(
        &mut self,
        affected: &[PathId],
        arcs_of: impl Fn(PathId) -> &'a [ArcDependency],
    ) {
        // Fewer dropped edges than this are removed one at a time.
        const SHARED: usize = 8;
        let mut dropped: HashMap<PathId, HashSet<PathId>> = HashMap::new();
        for &prim in affected {
            let kept = arcs_of(prim);
            for key in self.tracker.graph().dependencies(prim, OPINION_EDIT) {
                if !kept.iter().any(|arc| arc.source == key) {
                    dropped.entry(key).or_default().insert(prim);
                }
            }
        }
        for (key, losing) in dropped {
            // An invalidated key would lose its mark with it.
            if losing.len() < SHARED || self.tracker.is_invalidated(key, OPINION_EDIT) {
                continue;
            }
            let graph = self.tracker.graph();
            let own: Vec<PathId> = graph.dependencies(key, OPINION_EDIT).collect();
            let keeping: Vec<PathId> = graph
                .dependents(key, OPINION_EDIT)
                .filter(|dependent| !losing.contains(dependent))
                .collect();
            self.tracker.remove_key(key);
            for to in own {
                let _ =
                    self.tracker
                        .add_dependency_with(key, to, OPINION_EDIT, CycleHandling::Allow);
            }
            for from in keeping {
                let _ =
                    self.tracker
                        .add_dependency_with(from, key, OPINION_EDIT, CycleHandling::Allow);
            }
        }
    }

    /// Replaces one dependent's graph and layer edges from the partial
    /// composition, using the batch's already grouped arc metadata.
    fn update_prim_graph_edges(
        &mut self,
        prim: PathId,
        partial: &CompositionDeps,
        new_arcs: &[ArcDependency],
    ) {
        // Value edits normally keep the same topology. Let invalidation
        // preserve those edges, and cycle-check only genuinely new ones.
        let _ = self.tracker.replace_dependencies(
            prim,
            OPINION_EDIT,
            new_arcs.iter().map(|arc| arc.source),
        );

        if self.prim_to_layers.get(&prim) == partial.prim_to_layers.get(&prim) {
            return;
        }

        // Remove old layer-opinion edges for this prim.
        if let Some(old_layers) = self.prim_to_layers.remove(&prim) {
            for layer in old_layers.iter() {
                if let Some(prim_set) = self.layer_to_prims.get_mut(layer) {
                    prim_set.remove(&prim);
                }
            }
        }

        // Add new layer-opinion edges from the partial composition.
        if let Some(partial_layers) = partial.prim_to_layers.get(&prim) {
            for &layer in partial_layers.iter() {
                self.layer_to_prims.entry(layer).or_default().insert(prim);
            }
            self.prim_to_layers.set_shared(prim, partial_layers);
        }
    }

    /// Composes `affected` with a population mask that also holds the arc
    /// sources they draw on and their current children, inactive ones
    /// included.
    ///
    /// The arc sources let composition read inherit and reference targets;
    /// the children make the masked composition's child lists for
    /// `affected` complete, so [`Stage::hierarchy_diverges`] can detect
    /// hierarchy changes. Inactive children are composed too (their own
    /// descendants are not), so that the masked composition tells them
    /// from active ones: a child list the mask leaves out is listed whole,
    /// as if every child were active.
    fn compose_scoped(&mut self, store: &mut dyn LayerStore, affected: &[PathId]) -> Stage {
        self.compose_exact(store, affected, true)
    }

    /// Composes `affected` with a population mask that holds them exactly
    /// and the arc sources they draw on, and, with `children`, their
    /// current children, inactive ones included ([`Self::compose_scoped`]). Without them the
    /// masked composition still lists each prim's children whole, but
    /// does not compose them, so it cannot tell which are inactive.
    fn compose_exact(
        &mut self,
        store: &mut dyn LayerStore,
        affected: &[PathId],
        children: bool,
    ) -> Stage {
        let mut mask_set: HashSet<PathId> = HashSet::from_iter(affected.iter().copied());
        for &prim in affected {
            for dep in self.tracker.graph().dependencies(prim, OPINION_EDIT) {
                mask_set.insert(dep);
            }
            if children {
                mask_set.extend(
                    self.stage
                        .all_children_of(prim)
                        .unwrap_or(&[])
                        .iter()
                        .copied(),
                );
            }
        }
        let mask_vec: Vec<PathId> = mask_set.into_iter().collect();
        let scoped_opts = StageOptions {
            session_layer: self.options.session_layer,
            mask: Some(PopulationMask { include: mask_vec }),
            with_provenance: self.options.with_provenance,
            with_dependencies: true,
            variant_fallbacks: self.options.variant_fallbacks.clone(),
            schemas: self.options.schemas.clone(),
            load_rules: self.options.load_rules.clone(),
            muted_layers: self.options.muted_layers.clone(),
            threads: self.options.threads,
            executor: self.options.executor.clone(),
            dynamic_formats: self.options.dynamic_formats.clone(),
            limits: self.options.limits,
        };
        Stage::compose_merged(
            store,
            self.root,
            scoped_opts,
            true,
            &Boundaries::default(),
            &self.child_index,
        )
    }

    /// Recomposes the whole stage and returns every path in the new stage
    /// plus every path removed relative to the old one (see
    /// [`recompose`](Self::recompose)), sorted by [`PathId`].
    fn full_rebuild(
        &mut self,
        store: &mut dyn LayerStore,
        mut changes: Option<&mut Changes>,
    ) -> Vec<PathId> {
        // Edits notified since the layer stacks changed may have changed
        // more than spec stacks show.
        if let Some(recomposed) = self.recompose_restacked(store, changes.as_deref_mut()) {
            return recomposed;
        }
        let diff = core::mem::take(&mut self.layer_stack_diff).filter(|_| {
            !self.tracker.has_invalidated(OPINION_EDIT)
                && self.structural_roots.is_empty()
                && self.structural_sources.is_empty()
                && self.support_sources.is_empty()
        });
        self.needs_full_rebuild = false;
        self.controls_pending = false;
        self.structural_roots.clear();
        self.structural_sources.clear();
        self.support_sources.clear();
        self.layer_discovery = discovery::LayerDiscovery::default();
        self.tracker.clear(OPINION_EDIT);
        let old_prims: HashSet<PathId> = self.stage.prim_paths().collect();

        let opts = StageOptions {
            with_dependencies: true,
            ..self.options.clone()
        };
        let mut stage = Stage::compose_live(store, self.root, opts, &self.child_index);
        let deps = stage.take_deps().unwrap_or_default();

        self.work.full_rebuild = true;
        self.work.composed_prim_indexes += stage.composition_work().composed_prim_indexes;
        self.work.replaced_prim_indexes = old_prims.len()
            + stage
                .prim_paths()
                .filter(|p| !old_prims.contains(p))
                .count();
        let old_stage = core::mem::replace(&mut self.stage, stage);
        self.tracker =
            InvalidationTracker::from_graph_with_cycle_handling(deps.graph, CycleHandling::Ignore);
        self.layer_to_prims = deps.layer_to_prims;
        self.prim_to_layers = deps.prim_to_layers;
        self.default_prim_dependents = deps.default_prim_dependents;
        self.relocation_layers = deps.relocation_layers;
        self.relocation_check = None;
        self.expression_variables = deps.expression_variables;
        self.reindex_all_sources();
        self.record_generations(store);
        self.local_namespace = local::LocalSlot::pending(store, self.root, &self.options);
        if let Some(changes) = changes {
            changes.created = self
                .stage
                .prim_paths()
                .filter(|path| !old_prims.contains(path))
                .collect();
            changes.removed = old_prims
                .iter()
                .copied()
                .filter(|path| !self.stage.has_prim(*path))
                .collect();
            let root = store.paths().intern(crate::Path::root());
            changes.resynced = alloc::vec![root];
            self.exact_report = diff.is_some();
            if let Some(diff) = &diff {
                let found = layer_stack_changes(store, &old_stage, &self.stage, diff);
                changes.resynced = found.resynced;
                changes.changed_info_only = found.changed_info_only;
                changes.resynced_properties = found.resynced_properties;
            }
        }
        drop(old_stage);

        // A before/after difference, not an edit log: removed paths are those
        // the old stage had and the new one lacks.
        let mut changed: Vec<PathId> = self.stage.prim_paths().collect();
        changed.extend(old_prims.into_iter().filter(|p| !self.stage.has_prim(*p)));
        sort::sort_unstable(&mut changed);
        changed
    }

    /// Rebuilds the source-site index and the stage's preparation evidence
    /// from the whole stage.
    fn reindex_all_sources(&mut self) {
        // Every layer's share is found again when next asked.
        self.sources = crate::sync::ReadLock::default();
        self.dynamic_to_prims.clear();
        self.prim_to_dynamic.clear();
        let prims: Vec<PathId> = self.stage.prim_paths().collect();
        for prim in prims {
            self.reindex_source_sites(prim);
        }
        self.stage.retain_preparation(Arc::clone(&self.child_index));
    }

    /// Replaces the source-site index entries and the stage's preparation
    /// evidence for `prim` with those of its current prim index.
    fn reindex_sources(&mut self, paths: &crate::PathInterner, prim: PathId) {
        self.reindex_source_sites(prim);
        self.stage.reindex_preparation(paths, prim);
    }

    /// Records, in the stage's preparation evidence, the generations of
    /// the layers the stage reads ([`Self::generations`]) when it reflects
    /// them, nothing being pending, or that it may not otherwise.
    fn publish_preparation(&mut self, store: &dyn LayerStore) {
        #[cfg(test)]
        self.check_sources();
        let pending = self.needs_full_rebuild
            || self.controls_pending
            || self.tracker.has_invalidated(OPINION_EDIT)
            || !self.structural_roots.is_empty()
            || !self.structural_sources.is_empty()
            || !self.support_sources.is_empty();
        if pending {
            self.stage.record_preparation_generations(store, None);
            self.preparation_generations_dirty = true;
        } else if self.preparation_generations_dirty {
            let generations = self
                .generations
                .iter()
                .map(|(layer, seen)| (*layer, seen.map(|(generation, _)| generation)))
                .collect();
            self.stage
                .record_preparation_generations(store, Some(generations));
            self.preparation_generations_dirty = false;
        }
    }

    /// Checks that every prim drawing on a site of a layer is recorded as
    /// drawing on it, which [`Self::sources`] finds the layer's share from,
    /// and that every share found is what finding it afresh would give.
    #[cfg(test)]
    fn check_sources(&self) {
        for prim in self.stage.prim_paths() {
            for (layer, site) in self.stage.source_sites(prim) {
                assert!(
                    self.layer_to_prims
                        .get(&layer)
                        .is_some_and(|prims| prims.contains(&prim)),
                    "{prim:?} draws on {site:?} of {layer:?}, not recorded"
                );
            }
        }
        self.sources.read(|index| {
            let mut held: HashMap<PathId, Vec<LayerId>> = HashMap::new();
            for (&layer, share) in &index.layers {
                let mut fresh = SourceIndex::default();
                let found = fresh.layer(&self.stage, layer, &self.layer_to_prims);
                assert_eq!(share, found, "the share of {layer:?} is stale");
                for &prim in share.identity_only.iter().chain(share.prim_to_sites.keys()) {
                    held.entry(prim).or_default().push(layer);
                }
            }
            let mut recorded: HashMap<PathId, Vec<LayerId>> = index
                .prim_layers
                .iter()
                .map(|(prim, layers)| (*prim, layers.to_vec()))
                .collect();
            for layers in held.values_mut().chain(recorded.values_mut()) {
                sort::sort_unstable(layers);
            }
            assert_eq!(held, recorded, "the layers holding each prim differ");
        });
    }

    /// Replaces the source-site index entries for `prim` with those of its
    /// current prim index.
    fn reindex_source_sites(&mut self, prim: PathId) {
        let dynamic = self.stage.dynamic_sites(prim);
        reindex(
            &mut self.dynamic_to_prims,
            &mut self.prim_to_dynamic,
            prim,
            dynamic,
        );
        self.sources
            .get_mut()
            .reindex(&self.stage, prim, &self.prim_to_layers);
    }
}

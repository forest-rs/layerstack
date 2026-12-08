// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Explicit, stage-local payload and layer controls. The host retains ownership
//! of assets, storage and scheduling; these controls never load or evict data.
//! AOUSD Core §10.3.2.7 (payloads), §11 (population); OpenUSD
//! `UsdStageLoadRules`, `UsdStage::MuteAndUnmuteLayers`.

use crate::sort;
use crate::sorted::SortedSet;
use crate::{
    AssetAvailability, Layer, LayerId, LayerStore, Path, PathId, PathInterner, TokenInterner,
    interner::TokenId,
};
use alloc::{borrow::ToOwned, collections::BTreeMap, vec::Vec};
use core::ops::Bound;
use hashbrown::HashSet;

/// Whether loading a prim also selects payloads below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadPolicy {
    /// Load the prim and all descendants.
    WithDescendants,
    /// Load the prim and required ancestors, leaving descendants unloaded.
    WithoutDescendants,
}

/// Whether payloads at a prim and beneath it participate in composition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadRule {
    /// Include payloads at the prim and its descendants.
    All,
    /// Include payloads at this prim, with descendants excluded unless another
    /// rule selects them. Loading a descendant also loads the required ancestors.
    Only,
    /// Exclude payloads here and below, unless a more specific rule selects them.
    None,
}

/// Explicit payload inclusion rules in the composed stage namespace.
/// Paths use the stage store's token interner. Default construction loads all.
/// Rules do not imply that a host has loaded the referenced layer into its store.
///
/// OpenUSD: `UsdStageLoadRules`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PayloadLoadRules {
    rules: BTreeMap<Path, PayloadRule>,
}

impl PayloadLoadRules {
    /// Rules excluding all payloads until explicitly selected.
    #[must_use]
    pub fn load_none() -> Self {
        Self {
            rules: BTreeMap::from([(Path::root(), PayloadRule::None)]),
        }
    }

    /// Authored literal rules, ordered by [`Path`]'s order for maps (its
    /// segments' token ids), not namespace order.
    pub fn rules(&self) -> impl Iterator<Item = (&Path, PayloadRule)> {
        self.rules.iter().map(|(p, r)| (p, *r))
    }

    /// Paths where two rule maps have different literal opinions.
    pub(crate) fn changed_paths<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a Path> {
        self.rules
            .iter()
            .filter(|(path, rule)| other.rules.get(*path) != Some(*rule))
            .map(|(path, _)| path)
            .chain(
                other
                    .rules
                    .keys()
                    .filter(|path| !self.rules.contains_key(*path)),
            )
    }

    /// Insert or replace a literal rule without modifying other rules.
    /// Unlike the loading convenience methods, this does not remove descendants.
    pub fn add_rule(&mut self, path: Path, rule: PayloadRule) {
        self.rules.insert(path, rule);
    }

    /// Load the subtree, replacing any rules at or beneath `path`.
    pub fn load_with_descendants(&mut self, path: Path) {
        self.replace_subtree(path, PayloadRule::All);
    }

    /// Load only this prim and required ancestors, replacing descendant rules.
    pub fn load_without_descendants(&mut self, path: Path) {
        self.replace_subtree(path, PayloadRule::Only);
    }

    /// Unload the subtree, replacing any rules at or beneath `path`.
    pub fn unload(&mut self, path: Path) {
        self.replace_subtree(path, PayloadRule::None);
    }

    /// Replaces the rules at and beneath `path` with `rule` at `path`.
    /// Those rules are one range of the map, as a path's descendants
    /// follow it in [`Path`]'s order: the cost is theirs, not the map's.
    fn replace_subtree(&mut self, path: Path, rule: PayloadRule) {
        let doomed: Vec<Path> = self
            .prefixed(path.segments())
            .map(|(p, _)| p.clone())
            .collect();
        for doomed in doomed {
            self.rules.remove(&doomed);
        }
        self.rules.insert(path, rule);
    }

    /// The rules at and beneath `prefix`, in [`Path`]'s order: a path's
    /// descendants follow it, so they are the range of the map that
    /// starts at it.
    fn prefixed<'a>(
        &'a self,
        prefix: &'a [TokenId],
    ) -> impl Iterator<Item = (&'a Path, PayloadRule)> + 'a {
        self.rules
            .range::<[TokenId], _>((Bound::Included(prefix), Bound::Unbounded))
            .take_while(move |(p, _)| p.segments().starts_with(prefix))
            .map(|(p, r)| (p, *r))
    }

    /// The rule at `path` or its nearest ancestor with one, looked up
    /// one ancestor at a time: the cost is the path's depth, not the
    /// number of rules.
    fn longest_prefix(&self, path: &Path) -> Option<(&Path, PayloadRule)> {
        let segments = path.segments();
        (0..=segments.len())
            .rev()
            .find_map(|depth| self.rules.get_key_value(&segments[..depth]))
            .map(|(p, r)| (p, *r))
    }

    /// The effective rule, including ancestor payloads required by a selected
    /// descendant. Literal exclusions between a prim and a deeper selection
    /// block that selection from making this prim loaded, matching OpenUSD.
    ///
    /// The nearest rule at or above `path` is found by its ancestors, and
    /// the rules beneath it are read only when that rule excludes it, and
    /// then only the outermost ones.
    ///
    /// OpenUSD: `UsdStageLoadRules::GetEffectiveRuleForPath`.
    #[must_use]
    pub fn effective_rule(&self, path: &Path) -> PayloadRule {
        if self.rules.is_empty() {
            return PayloadRule::All;
        }
        match self.longest_prefix(path) {
            None | Some((_, PayloadRule::All)) => return PayloadRule::All,
            Some((p, PayloadRule::Only)) if p == path => return PayloadRule::Only,
            _ => {}
        }
        // The outermost rules strictly beneath `path`: a selection there
        // loads `path` as its ancestor; one beneath an exclusion does not.
        let mut beneath = self
            .prefixed(path.segments())
            .filter(|(p, _)| *p != path)
            .peekable();
        while let Some((p, rule)) = beneath.next() {
            if rule != PayloadRule::None {
                return PayloadRule::Only;
            }
            while beneath
                .next_if(|(q, _)| q.segments().starts_with(p.segments()))
                .is_some()
            {}
        }
        PayloadRule::None
    }

    /// Removes the rules that do not change what any path's effective rule
    /// is: a rule the same as its nearest ancestor's, and `All` at the
    /// root, which is what no rule there means. As OpenUSD does, a single
    /// rule left once that root rule is gone is kept, redundant or not.
    ///
    /// OpenUSD: `UsdStageLoadRules::Minimize`.
    pub fn minimize(&mut self) {
        if self.rules.get(&Path::root()) == Some(&PayloadRule::All) {
            self.rules.remove(&Path::root());
        }
        if self.rules.len() <= 1 {
            return;
        }
        // The kept rules above the one visited, outermost first: the map
        // visits a path's ancestors before it.
        let mut kept: Vec<(Path, PayloadRule)> = Vec::new();
        self.rules.retain(|path, rule| {
            while kept.last().is_some_and(|(top, _)| !top.is_prefix_of(path)) {
                kept.pop();
            }
            let inherited = kept.last().map_or(PayloadRule::All, |(_, r)| *r);
            if *rule == inherited {
                return false;
            }
            kept.push((path.clone(), *rule));
            true
        });
    }

    /// Whether a payload authored at `path` is included by these rules.
    #[must_use]
    pub fn is_loaded(&self, path: &Path) -> bool {
        self.effective_rule(path) != PayloadRule::None
    }

    /// Whether `path` and everything beneath it is loaded: no rule, or
    /// `All` as the nearest rule at or above it and every rule beneath it.
    /// Loading it with its descendants then changes nothing.
    ///
    /// OpenUSD: `UsdStageLoadRules::IsLoadedWithAllDescendants`.
    #[must_use]
    #[doc(alias = "IsLoadedWithAllDescendants")]
    pub fn is_loaded_with_all_descendants(&self, path: &Path) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        if self
            .longest_prefix(path)
            .is_some_and(|(_, rule)| rule != PayloadRule::All)
        {
            return false;
        }
        self.prefixed(path.segments())
            .all(|(_, rule)| rule == PayloadRule::All)
    }

    /// Whether `path` is loaded without its descendants: an `Only` rule
    /// at `path`, and no rule beneath it but `None` until a rule outside
    /// it. Loading it without its descendants then changes nothing.
    ///
    /// OpenUSD: `UsdStageLoadRules::IsLoadedWithNoDescendants`.
    #[must_use]
    #[doc(alias = "IsLoadedWithNoDescendants")]
    pub fn is_loaded_with_no_descendants(&self, path: &Path) -> bool {
        if self.rules.get(path) != Some(&PayloadRule::Only) {
            return false;
        }
        // OpenUSD scans the rules after `path` in path order to the first
        // that is not `None`: it must not be beneath `path`.
        self.prefixed(path.segments())
            .filter(|(p, _)| *p != path)
            .all(|(_, rule)| rule == PayloadRule::None)
    }
}

/// Why a load or unload request left a path out
/// ([`crate::LiveStage::load_and_unload`]).
///
/// OpenUSD: the errors `UsdStage::_IsValidForLoad` and
/// `_IsValidForUnload` report for each path they skip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoadRefusal {
    /// A path to load with neither itself nor any ancestor below the
    /// pseudo-root on the stage.
    NotOnStage,
    /// A path to load whose nearest prim on the stage, at or above it, is
    /// inactive.
    Inactive,
    /// A path in an instance prototype's namespace, whose root prim is
    /// named `__Prototype_...`, to load or unload: prototypes are loaded
    /// through their instances. layerstack names no prototype prims, so
    /// this answers only a path spelled so.
    Prototype,
}

impl LoadRefusal {
    /// `not_on_stage`, `inactive` or `prototype`.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::NotOnStage => "not_on_stage",
            Self::Inactive => "inactive",
            Self::Prototype => "prototype",
        }
    }
}

impl core::fmt::Display for LoadRefusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NotOnStage => "the path to load is not on the stage",
            Self::Inactive => "the path to load is inactive",
            Self::Prototype => "the path is in an instance prototype",
        })
    }
}

/// What a load or unload request did
/// ([`crate::LiveStage::load_and_unload`]): whether the rules changed,
/// and the paths it left out, each with why, in the order given, those to
/// unload after those to load.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadOutcome {
    /// Whether the load rules changed.
    pub changed: bool,
    /// The paths left out, with why; the others were applied.
    pub refused: Vec<(PathId, LoadRefusal)>,
}

/// An invalid atomic layer-muting request. No control changes are applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerMuteError {
    /// The stage's root layer cannot be muted.
    RootLayer,
}
impl core::fmt::Display for LayerMuteError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::RootLayer => "the stage root layer cannot be muted",
        })
    }
}
impl core::error::Error for LayerMuteError {}

/// A stage-local view: muting hides content without changing or evicting the
/// host's layers or asset bindings. A muted layer's sublayers disappear with it.
/// The root stays available, even for an invalid root entry in `StageOptions`.
pub(crate) struct ControlledStore<'a> {
    pub(crate) inner: &'a mut dyn LayerStore,
    pub(crate) root: LayerId,
    pub(crate) muted: &'a SortedSet<LayerId>,
}
impl LayerStore for ControlledStore<'_> {
    fn layer(&self, id: LayerId) -> Option<&Layer> {
        if id != self.root && self.muted.contains(&id) {
            None
        } else {
            self.inner.layer(id)
        }
    }
    fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        if id != self.root && self.muted.contains(&id) {
            None
        } else {
            self.inner.layer_mut(id)
        }
    }
    fn is_layer_pending(&self, id: LayerId) -> bool {
        // A muted layer is hidden, whether or not it has loaded.
        (id == self.root || !self.muted.contains(&id)) && self.inner.is_layer_pending(id)
    }
    fn tokens(&self) -> &TokenInterner {
        self.inner.tokens()
    }
    fn paths(&self) -> &PathInterner {
        self.inner.paths()
    }
    fn layer_identifier(&self, id: LayerId) -> Option<&str> {
        self.inner.layer_identifier(id)
    }
    fn layer_read_only(&self, id: LayerId) -> Option<crate::ReadOnlyReason> {
        self.inner.layer_read_only(id)
    }
    fn asset_layer(&self, anchor: LayerId, asset: &str) -> Option<LayerId> {
        self.inner.asset_layer(anchor, asset)
    }
    fn asset_availability(&self, anchor: LayerId, asset: &str) -> AssetAvailability {
        self.inner.asset_availability(anchor, asset)
    }
}

impl super::Stage {
    /// Local layer stack in strongest-to-weakest occurrence order, excluding
    /// muted layers. This does not include reference/payload target stacks.
    #[must_use]
    pub fn layer_stack(&self) -> &[LayerId] {
        &self.local_layers
    }

    /// Layer identities used by the snapshot's composition, optionally including
    /// resident clip sources. The host may retain many other unused layers.
    /// No dependency-recording option is required; this query performs no I/O.
    #[must_use]
    pub fn used_layers(&self, include_clips: bool) -> SortedSet<LayerId> {
        let clips = include_clips.then(|| self.clips.layers());
        self.used_layers
            .iter()
            .copied()
            .chain(clips.into_iter().flatten())
            .collect()
    }

    /// Whether this snapshot's local stack contains the layer.
    #[must_use]
    pub fn has_local_layer(&self, layer: LayerId) -> bool {
        self.local_layers.contains(&layer)
    }

    /// Whether the snapshot's composition uses the layer, clips aside
    /// ([`Self::used_layers`]), without collecting the others.
    pub(crate) fn uses_layer(&self, layer: LayerId) -> bool {
        self.used_layers.contains(&layer)
    }

    /// The root layer's declared default prim, if populated. This differs from
    /// authored metadata presence: a declared path may be absent from the stage.
    #[must_use]
    pub fn default_prim(&self, store: &dyn LayerStore) -> Option<PathId> {
        self.assert_store(store, "Stage::default_prim");
        let path = store.layer(self.root_layer()?)?.default_prim?;
        let path = store.tokens().resolve(path).to_owned();
        let absolute = if path.starts_with('/') {
            path
        } else {
            alloc::format!("/{path}")
        };
        let path = Path::parse_absolute(&absolute, store.tokens()).ok()?;
        let id = store.paths().intern(path);
        self.has_prim(id).then_some(id)
    }

    /// Whether the root layer authors a defaultPrim identifier, even if it does
    /// not name a populated prim. OpenUSD `UsdStage::HasDefaultPrim`.
    #[must_use]
    pub fn has_authored_default_prim(&self, store: &dyn LayerStore) -> bool {
        self.assert_store(store, "Stage::has_authored_default_prim");
        self.root_layer()
            .and_then(|root| store.layer(root))
            .is_some_and(|l| l.default_prim.is_some())
    }

    /// The session/root stack's effective time-code rate, including authored
    /// timeCodesPerSecond, framesPerSecond fallback and the USD default of 24.
    /// Sublayer rates do not set the stage rate.
    #[must_use]
    pub fn time_codes_per_second(&self, store: &dyn LayerStore) -> f64 {
        self.assert_store(store, "Stage::time_codes_per_second");
        self.root_layer().map_or(24.0, |root| {
            crate::LayerStackIdentifier {
                root,
                session: self
                    .options
                    .session_layer
                    .filter(|id| !self.options.muted_layers.contains(id)),
            }
            .time_codes_per_second(store)
        })
    }

    /// The host-owned session root selected for this stage, if any. A muted
    /// session remains selected but contributes no opinions until unmuted.
    #[must_use]
    pub fn session_layer(&self) -> Option<LayerId> {
        self.options.session_layer
    }

    /// The effective controls captured by this immutable snapshot.
    #[must_use]
    pub fn options(&self) -> &super::StageOptions {
        &self.options
    }

    /// The snapshot's muted layers. The root layer is never in this set.
    #[must_use]
    pub fn muted_layers(&self) -> &SortedSet<LayerId> {
        &self.options.muted_layers
    }

    /// Whether the snapshot excludes this layer's content.
    #[must_use]
    pub fn is_layer_muted(&self, layer: LayerId) -> bool {
        self.options.muted_layers.contains(&layer)
    }

    /// The snapshot's population mask; `None` selects the full namespace.
    #[must_use]
    pub fn population_mask(&self) -> Option<&super::PopulationMask> {
        self.options.mask.as_ref()
    }

    /// The snapshot's payload inclusion rules.
    #[must_use]
    pub fn load_rules(&self) -> &PayloadLoadRules {
        &self.options.load_rules
    }

    /// Active prims with payloads admitted by their composed variant/arc contexts,
    /// whether currently loaded or not. Descendants behind an unloaded payload
    /// cannot be discovered until its host loads that payload.
    /// In namespace order ([`PathInterner::cmp_paths`]).
    /// OpenUSD: `UsdStage::FindLoadable`.
    #[must_use]
    pub fn loadable_paths(&self, root: PathId, store: &dyn LayerStore) -> Vec<PathId> {
        self.assert_store(store, "Stage::loadable_paths");
        let paths = store.paths();
        let root = paths.resolve(root);
        let mut out: Vec<_> = self
            .loadable
            .iter()
            .copied()
            .filter(|p| self.is_active(*p) && paths.resolve(*p).strip_prefix(root).is_some())
            .collect();
        paths.sort_paths(&mut out, store.tokens());
        out
    }

    /// Currently populated payload prims included by the snapshot's rules.
    /// Inclusion does not prove that the host supplied every requested asset;
    /// inspect composition errors for unresolved targets.
    /// Corresponds to the visible part of `UsdStage::GetLoadSet`. OpenUSD can
    /// also retain cached included payload paths outside a changed population
    /// mask; this snapshot query omits those unpopulated paths. In namespace
    /// order ([`PathInterner::cmp_paths`]).
    #[must_use]
    pub fn loaded_payload_paths(&self, store: &dyn LayerStore) -> Vec<PathId> {
        self.assert_store(store, "Stage::loaded_payload_paths");
        let paths = store.paths();
        let mut out: Vec<_> = self
            .loadable
            .iter()
            .copied()
            .filter(|p| self.has_prim(*p) && self.options.load_rules.is_loaded(paths.resolve(*p)))
            .collect();
        paths.sort_paths(&mut out, store.tokens());
        out
    }
}

impl super::Stage {
    pub(crate) fn capture_controls(&mut self, options: super::StageOptions) {
        self.options = options;
    }

    /// Merges `partial`'s composition of the subtrees at `roots` (whose
    /// ids `within` holds) into this stage, with the child lists of the
    /// parents just outside them.
    #[allow(
        clippy::too_many_arguments,
        reason = "crate-internal merge step; the roots come as a list and as the set to test membership in"
    )]
    pub(crate) fn merge_control_subtrees(
        &mut self,
        store: &dyn LayerStore,
        mut partial: Self,
        affected: &[PathId],
        hierarchy: &[PathId],
        roots: &[PathId],
        within: &HashSet<PathId>,
        options: super::StageOptions,
        child_index: &crate::prim_indexing::ChildIndex,
        kept_boundary: Option<PathId>,
    ) -> super::BoundaryOrders {
        // Membership walks a path's ancestors: an edit can resync as many
        // sibling roots as prims reference what it changed.
        let within = |path: PathId| {
            let mut current = Some(path);
            while let Some(at) = current {
                if within.contains(&at) {
                    return true;
                }
                current = store.paths().parent(at);
            }
            false
        };
        // Gathered in a vector, its parents hashed to list each once, and
        // sorted once: a resync can reach as many parents as roots.
        let mut boundaries = Vec::new();
        let mut listed = HashSet::new();
        for &root in roots {
            if let Some(parent) = store.paths().parent(root) {
                // Sibling roots share their parent: list its children once.
                if kept_boundary == Some(parent) || listed.contains(&parent) || within(parent) {
                    continue;
                }
                listed.insert(parent);
                if partial.has_boundary_children(parent) {
                    boundaries.push((parent, Vec::new()));
                    continue;
                }
                let mut children = self
                    .all_children_of(parent)
                    .unwrap_or(&[])
                    .iter()
                    .copied()
                    .filter(|p| !within(*p))
                    .collect::<Vec<_>>();
                children.extend(
                    partial
                        .all_children_of(parent)
                        .unwrap_or(&[])
                        .iter()
                        .copied()
                        .filter(|p| within(*p)),
                );
                store.paths().sort_paths(&mut children, store.tokens());
                boundaries.push((parent, children));
            }
        }
        sort::sort_by(&mut boundaries, |(a, _), (b, _)| a.cmp(b));
        if kept_boundary.is_some() {
            // The complete, unmasked old subtrees are in the hierarchy
            // delta, including inactive roots. Update those slots directly.
            for path in hierarchy {
                self.loadable.remove(path);
            }
        } else {
            self.loadable.retain(|p| !within(*p));
        }
        self.loadable
            .extend(partial.loadable.drain().filter(|p| within(*p)));
        self.options = options;
        self.merge_local_subtrees(
            store,
            partial,
            affected,
            hierarchy,
            boundaries,
            roots,
            child_index,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layer, PrimSpec, Reference};
    use crate::{LiveStage, StageOptions};
    use alloc::sync::Arc;
    /// AOUSD Core §10.3.2.7 and §11.3: unloading a payload cuts its
    /// contribution. An independent payload can still use the same source,
    /// and the stage's local layer stack contributes throughout.
    #[test]
    fn payload_control_tracks_shared_layer_uses() {
        let mut store = crate::InMemoryStore::default();
        let scene = LayerId(1);
        let shared = LayerId(2);
        let mut unrelated = SortedSet::from([scene]);
        let source = store.path("/Asset");
        let child = store.path("/Asset/Child");
        let a = store.path("/A");
        let b = store.path("/B");
        let mut root = Layer::new(scene);
        for path in [a, b] {
            root.insert_prim(
                path,
                PrimSpec::def().with_payload(Reference::new(shared, source)),
            );
        }
        for i in 0..64 {
            let background = LayerId(i + 3);
            unrelated.insert(background);
            let mut other = Layer::new(background);
            other.insert_prim(source, PrimSpec::def());
            store.insert_layer(other);
            root.insert_prim(
                store.path(&alloc::format!("/Background{i}")),
                PrimSpec::def().with_payload(Reference::new(background, source)),
            );
        }
        store.insert_layer(root);
        let mut asset = Layer::new(shared);
        asset.insert_prim(source, PrimSpec::def());
        asset.insert_prim(child, PrimSpec::def());
        store.insert_layer(asset);
        let mut live = LiveStage::compose(&mut store, scene, StageOptions::default());
        let child_a = store.path("/A/Child");
        let child_b = store.path("/B/Child");

        for (path, load, uses_shared, present, absent) in [
            (a, false, true, child_b, child_a),
            (b, false, false, a, child_b),
            (a, true, true, child_a, child_b),
        ] {
            if load {
                live.load(&store, path, LoadPolicy::WithDescendants);
            } else {
                live.unload(&store, path);
            }
            let changes = live.recompose_changes(&mut store);
            assert_eq!(changes.resynced, [path], "only the toggled subtree resyncs");
            let work = live.recomposition_work();
            assert!(!work.full_rebuild, "payload control remains scoped");
            assert_eq!(
                work.boundary_lists_composed, 0,
                "stable top-level toggles reuse the root child list"
            );
            assert_eq!(
                work.boundary_lists_reordered, 0,
                "the retained list keeps its order"
            );
            assert!(
                work.replaced_prim_indexes <= 3,
                "index replacement is scoped: {work:?}"
            );
            let mut used = unrelated.clone();
            used.extend(uses_shared.then_some(shared));
            assert_eq!(
                live.stage().used_layers(false),
                used,
                "only unused layers leave the stage inventory"
            );
            assert!(
                live.stage().has_prim(present),
                "expected active path is populated"
            );
            assert!(
                !live.stage().has_prim(absent),
                "the unloaded payload contributes no child"
            );
            let fresh = super::super::Stage::compose(&mut store, scene, live.options().clone());
            let preparation = live.stage().preparation(store.paths()).unwrap();
            assert!(
                preparation.is_current(&store),
                "load rules keep current namespace evidence"
            );
            let root_path = store.path("/");
            assert_eq!(
                live.stage().all_children_of(root_path),
                fresh.all_children_of(root_path),
                "the retained order agrees with a fresh stage"
            );
            assert_eq!(
                live.stage().loadable_paths(root_path, &store),
                fresh.loadable_paths(root_path, &store),
                "the incremental payload inventory agrees with a fresh stage"
            );

            assert_eq!(
                live.stage().used_layers(false),
                fresh.used_layers(false),
                "incremental use counts agree with a fresh composition"
            );
        }
    }

    #[test]
    fn a_payload_that_changes_activation_rebuilds_the_root_child_lists() {
        let mut store = crate::InMemoryStore::default();
        let root = store.path("/");
        let hidden = store.path("/Hidden");
        let neighbor = store.path("/Neighbor");
        let source = store.path("/Asset");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(
            hidden,
            PrimSpec::def().with_payload(Reference::new(LayerId(2), source)),
        );
        layer.insert_prim(neighbor, PrimSpec::def());
        store.insert_layer(layer);
        let mut asset = Layer::new(LayerId(2));
        asset.insert_prim(source, PrimSpec::def().with_active(false));
        store.insert_layer(asset);
        let mut live = LiveStage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                load_rules: PayloadLoadRules::load_none(),
                ..StageOptions::default()
            },
        );

        live.load(&store, hidden, LoadPolicy::WithDescendants);
        live.synchronize(&mut store);
        assert_eq!(
            live.stage().children_of(root),
            Some([neighbor].as_slice()),
            "an inactive opinion from the payload hides the child"
        );
        assert_eq!(
            live.recomposition_work().boundary_lists_composed,
            1,
            "activation changes require both visible and inactive child lists"
        );
        live.unload(&store, hidden);
        live.synchronize(&mut store);
        assert_eq!(
            live.stage().children_of(root),
            Some([hidden, neighbor].as_slice()),
            "unloading restores the child in its original position"
        );
    }

    #[test]
    fn payload_control_preserves_unrelated_record_identity() {
        let mut store = crate::InMemoryStore::default();
        let host = store.path("/Host");
        let source = store.path("/Asset");
        let child = store.path("/Asset/Child");
        let unrelated = store.path("/Unrelated");
        let mut root = Layer::new(LayerId(1));
        let mut spec = PrimSpec::def();
        spec.payloads.make_mut().explicit = Some(alloc::vec![Reference::with_asset(
            LayerId(2),
            source,
            "asset.usda"
        )]);
        root.insert_prim(host, spec);
        root.insert_prim(unrelated, PrimSpec::def());
        store.insert_layer(root);
        let mut asset = Layer::new(LayerId(2));
        asset.insert_prim(source, PrimSpec::def());
        asset.insert_prim(child, PrimSpec::def());
        store.insert_layer(asset);
        let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
        let retained = live.stage().prims[&unrelated].data.clone();
        live.unload(&store, host);
        let changes = live.recompose_changes(&mut store);
        assert_eq!(changes.resynced, [host]);
        assert!(!live.recomposition_work().full_rebuild);
        assert!(Arc::ptr_eq(&retained, &live.stage().prims[&unrelated].data));
        live.load(&store, host, LoadPolicy::WithDescendants);
        live.recompose_changes(&mut store);
        assert!(Arc::ptr_eq(&retained, &live.stage().prims[&unrelated].data));
        assert!(live.stage().has_prim(store.path("/Host/Child")));
        assert!(live.mute_layer(LayerId(2)).unwrap());
        live.recompose_changes(&mut store);
        // The muted payload target is hidden, not missing.
        assert!(
            !live
                .stage()
                .composition_errors()
                .iter()
                .any(|error| matches!(error, crate::CompositionError::MissingLayer(_)))
        );
        assert!(!live.recomposition_work().full_rebuild);
        assert!(Arc::ptr_eq(&retained, &live.stage().prims[&unrelated].data));
        assert!(live.unmute_layer(LayerId(2)));
        live.recompose_changes(&mut store);
        assert!(live.stage().has_prim(store.path("/Host/Child")));
        assert!(Arc::ptr_eq(&retained, &live.stage().prims[&unrelated].data));
    }
}

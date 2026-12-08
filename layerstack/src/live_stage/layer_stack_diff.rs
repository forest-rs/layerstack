// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

/// What a full rebuild that follows changes of the stage's layer stacks
/// alone reports: the stages before and after are compared
/// ([`layer_stack_changes`]).
#[derive(Clone, Debug, Default)]
pub(super) struct LayerStackDiff {
    /// Whether a layer of the stage's own layer stack changed its
    /// `subLayers`, which changes the pseudo-root info-only.
    pub(super) pseudo_root: bool,
    /// The sublayers a sublayer list edit only reordered, which OpenUSD
    /// announces as removed and added again: each of their specs, and
    /// those of their own sublayers, is reported as removed and added,
    /// though a prim composes it before and after.
    pub(super) reordered: Vec<LayerId>,
}

impl LayerStackDiff {
    /// The layers whose specs count as lost and gained again: the
    /// sublayers reordered, and their own sublayers.
    pub(super) fn moved_layers(&self, store: &dyn LayerStore) -> HashSet<LayerId> {
        let mut moved_layers: HashSet<LayerId> = HashSet::new();
        let mut pending = self.reordered.clone();
        while let Some(layer) = pending.pop() {
            if !moved_layers.insert(layer) {
                continue;
            }
            if let Some(found) = store.layer(layer) {
                for entry in &found.sublayers {
                    pending.extend(entry.stored_layer(store, layer));
                }
            }
        }
        moved_layers
    }
}

/// What `new` composes differently from `old` when only the layer stacks
/// the stage uses changed, as changes: the prims that came or went, or
/// whose prototype changed, and the children a new order moved among
/// their kept siblings, are resynced, as minimal roots. A prim whose spec
/// stack only gained or lost specs with no opinions of the prim's own (an
/// `over` holding properties, say) changes info-only, and the properties
/// those specs hold are resynced; one whose spec stack changed otherwise
/// is resynced. The specs of `diff`'s reordered sublayers, and of their
/// own sublayers, count as lost and gained again wherever they compose. A prim whose
/// spec stack is the same, and holds none of those, composes the same
/// specs, so the same opinions (the offsets of the layers kept are kept),
/// arcs and children. The pseudo-root's own specs compose nothing: it
/// changes info-only when `diff` says a layer of the stage's own layer
/// stack changed its `subLayers`, as OpenUSD reports it, and not for a
/// layer muted or unmuted.
///
/// OpenUSD: `PcpChanges::DidChange` handles a sublayer added or removed
/// (`_DidAddOrRemoveSublayer`) as the addition or removal of its specs
/// (the difference of the sublayer and an empty layer, which lists its
/// own sublayers as added too), which `UsdStage` reports as for authored
/// specs (an inert prim spec's prim info-only, its property specs
/// resynced), in whichever layer stack holds the edited layer, and the
/// pseudo-root's `subLayers` change info-only for a layer of the stage's
/// own. A sublayer bound to no layer, or empty, changes no spec
/// (`_DidChangeSublayer`).
///
/// Spec: AOUSD Core §10.3.1 (sublayers form a layer stack), §12 (composed
/// scene observation).
pub(super) fn layer_stack_changes(
    store: &dyn LayerStore,
    old: &Stage,
    new: &Stage,
    diff: &LayerStackDiff,
) -> Changes {
    let prims = new
        .prim_paths()
        .chain(old.prim_paths().filter(|prim| !new.has_prim(*prim)));
    layer_stack_changes_of(store, old, new, prims, diff)
}

/// What a stage composed before a layer stack change holds of each prim,
/// as [`layer_stack_changes_of`] compares it with the stage after.
pub(super) trait StageBefore {
    fn has_prim(&self, prim: PathId) -> bool;
    fn instance_prototype(&self, prim: PathId) -> Option<crate::stage::PrototypeId>;
    fn prim_stack(&self, prim: PathId) -> Option<Vec<(LayerId, crate::SpecPath)>>;
    fn all_children_of(&self, prim: PathId) -> Option<&[PathId]>;
}

impl StageBefore for Stage {
    fn has_prim(&self, prim: PathId) -> bool {
        Self::has_prim(self, prim)
    }
    fn instance_prototype(&self, prim: PathId) -> Option<crate::stage::PrototypeId> {
        Self::instance_prototype(self, prim)
    }
    fn prim_stack(&self, prim: PathId) -> Option<Vec<(LayerId, crate::SpecPath)>> {
        Self::prim_stack(self, prim)
    }
    fn all_children_of(&self, prim: PathId) -> Option<&[PathId]> {
        Self::all_children_of(self, prim)
    }
}

/// [`layer_stack_changes`] of `prims` alone: every prim that either stage
/// composes differently must be among them, each once.
pub(super) fn layer_stack_changes_of(
    store: &dyn LayerStore,
    old: &dyn StageBefore,
    new: &Stage,
    prims: impl Iterator<Item = PathId>,
    diff: &LayerStackDiff,
) -> Changes {
    let root = store.paths().intern(crate::Path::root());
    let moved_layers = diff.moved_layers(store);
    let holds_moved = |stack: &[(LayerId, crate::SpecPath)]| {
        stack.iter().any(|(layer, _)| moved_layers.contains(layer))
    };
    // The children of a prim that its kept children's new order moved,
    // those resynced aside: they are placed anew in any case.
    let moved = |prim: PathId, resynced: &HashSet<PathId>| {
        let kept = |list: &[PathId], other: &[PathId]| {
            let mut kept = controls::kept_order(list, other);
            kept.retain(|child| !resynced.contains(child));
            kept
        };
        let before = old.all_children_of(prim).unwrap_or_default();
        let after = new.all_children_of(prim).unwrap_or_default();
        moved_children(&kept(before, after), &kept(after, before))
    };
    // The specs one stack has and the other not, when the specs both have
    // keep their order; None otherwise.
    let spec_of = |(layer, spec): &(LayerId, crate::SpecPath)| {
        if spec.has_variant_selections() {
            return None;
        }
        store.layer(*layer)?.prim_spec_in(spec.prim_path(), &[])
    };
    let restacked = |before: &[(LayerId, crate::SpecPath)],
                     after: &[(LayerId, crate::SpecPath)]| {
        let only = |a: &[(LayerId, crate::SpecPath)], b: &[(LayerId, crate::SpecPath)]| {
            a.iter()
                .filter(|entry| !b.contains(entry) || moved_layers.contains(&entry.0))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (gone, came) = (only(before, after), only(after, before));
        let kept_before: Vec<_> = before.iter().filter(|e| !gone.contains(e)).collect();
        let kept_after: Vec<_> = after.iter().filter(|e| !came.contains(e)).collect();
        if kept_before != kept_after {
            return None;
        }
        let mut properties = Vec::new();
        for entry in gone.iter().chain(&came) {
            let spec = spec_of(entry)?;
            let mut bare = spec.clone();
            bare.authored_children.clear();
            bare.properties.clear();
            if bare.specifier == Some(crate::Specifier::Over) {
                bare.specifier = None;
            }
            if bare != crate::PrimSpec::default() {
                return None;
            }
            for entry in &spec.properties {
                if !properties.contains(&entry.name) {
                    properties.push(entry.name);
                }
            }
        }
        Some(properties)
    };
    let mut changes = Changes::default();
    let mut resynced = Vec::new();
    // The prims both stages compose, whose children may have moved.
    let mut kept = Vec::new();
    for prim in prims {
        if !(old.has_prim(prim)
            && new.has_prim(prim)
            && old.instance_prototype(prim) == new.instance_prototype(prim))
        {
            resynced.push(prim);
            continue;
        }
        kept.push(prim);
        if prim == root {
            continue;
        }
        let (before, after) = (old.prim_stack(prim), new.prim_stack(prim));
        let (before, after) = (
            before.as_deref().unwrap_or_default(),
            after.as_deref().unwrap_or_default(),
        );
        if before == after && !holds_moved(before) {
            continue;
        }
        match restacked(before, after) {
            Some(properties) => {
                changes.changed_info_only.push(prim);
                changes.resynced_properties.extend(
                    properties
                        .into_iter()
                        .map(|name| crate::PropertyPath::new(prim, name)),
                );
            }
            None => resynced.push(prim),
        }
    }
    let placed: HashSet<PathId> = resynced.iter().copied().collect();
    for prim in kept {
        resynced.extend(moved(prim, &placed));
    }
    changes.resynced = minimal_roots(store, &resynced);
    if diff.pseudo_root && !changes.resynced.contains(&root) {
        changes.changed_info_only.push(root);
    }
    let within: HashSet<PathId> = changes.resynced.iter().copied().collect();
    changes.retain_outside(|prim| is_beneath_set(store, prim, &within));
    changes.sort(store.paths(), store.tokens());
    changes
}

/// The paths of `after`, the paths of `before` in a new order, that moved:
/// all but a longest run of them in their old order (a longest increasing
/// subsequence of their old positions, in O(n log n)).
pub(super) fn moved_children(before: &[PathId], after: &[PathId]) -> Vec<PathId> {
    if before == after {
        return Vec::new();
    }
    let position: HashMap<PathId, usize> = before
        .iter()
        .enumerate()
        .map(|(at, path)| (*path, at))
        .collect();
    let positions: Vec<usize> = after.iter().map(|path| position[path]).collect();
    // `tails[k]`: the index in `after` ending the best run of length k + 1.
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = alloc::vec![usize::MAX; after.len()];
    for at in 0..after.len() {
        let length = tails.partition_point(|&tail| positions[tail] < positions[at]);
        if length > 0 {
            previous[at] = tails[length - 1];
        }
        if length == tails.len() {
            tails.push(at);
        } else {
            tails[length] = at;
        }
    }
    let mut kept = alloc::vec![false; after.len()];
    let mut at = tails.last().copied().unwrap_or(usize::MAX);
    while at != usize::MAX {
        kept[at] = true;
        at = previous[at];
    }
    after
        .iter()
        .zip(kept)
        .filter(|(_, kept)| !kept)
        .map(|(path, _)| *path)
        .collect()
}

pub(super) fn include_resyncs(store: &dyn LayerStore, changes: &mut Changes, paths: &[PathId]) {
    if paths.is_empty() {
        return;
    }
    changes.resynced.extend_from_slice(paths);
    changes.resynced = minimal_roots(store, &changes.resynced);
    let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
    changes.retain_outside(|path| is_beneath_set(store, path, &resynced));
}

/// Adds `properties` to the property resyncs of `changes`, all but those
/// beneath a resynced prim. A property resync covers that property's
/// info-only field changes, which [`Changes::sort`] drops.
///
/// OpenUSD: `UsdStage::_HandleLayersDidChange` resyncs a property spec
/// added or removed at the property path, not at its prim, and
/// `UsdStage::_ProcessPendingChanges` drops info changes beneath resynced
/// paths.
pub(super) fn include_property_resyncs(
    store: &dyn LayerStore,
    changes: &mut Changes,
    properties: &[crate::PropertyPath],
) {
    if properties.is_empty() {
        return;
    }
    let resynced: HashSet<PathId> = changes.resynced.iter().copied().collect();
    changes.resynced_properties.extend(
        properties
            .iter()
            .copied()
            .filter(|path| !is_beneath_set(store, path.prim_path(), &resynced)),
    );
    changes.sort(store.paths(), store.tokens());
}

/// Every layer a stage rooted at `root` reads or would read: the root's
/// layer stack, and, transitively, the layer stacks every reference and
/// payload authored in them targets, whether or not they contribute
/// opinions yet. Layers the store does not hold are included too.
///
/// Spec: AOUSD Core §9 (layer stacks), §10.3.2.1 and §10.3.2.2
/// (references and payloads).
pub(super) fn participating_layers(
    store: &dyn LayerStore,
    root: LayerId,
    muted: &SortedSet<LayerId>,
) -> HashSet<LayerId> {
    fn arc_layers(
        store: &dyn LayerStore,
        references: &crate::ListOp<crate::Reference>,
        payloads: &crate::ListOp<crate::Reference>,
        pending: &mut Vec<LayerId>,
        expressions: &mut bool,
    ) {
        for list in [references, payloads] {
            for arc in list.inserted_items() {
                *expressions |= arc.is_expression();
                pending.extend(arc.stored_target_layer(store));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut expressions = false;
    let mut pending = alloc::vec![root];
    while let Some(id) = pending.pop() {
        if id == LayerId::UNRESOLVED || muted.contains(&id) || !seen.insert(id) {
            continue;
        }
        let Some(layer) = store.layer(id) else {
            continue;
        };
        for entry in &layer.sublayers {
            expressions |= entry.is_expression();
            pending.extend(entry.stored_layer(store, id));
        }
        for spec in layer
            .prims
            .values()
            .chain(layer.variant_prims.values().flatten())
        {
            arc_layers(
                store,
                &spec.references,
                &spec.payloads,
                &mut pending,
                &mut expressions,
            );
            for branch in spec.variant_branches() {
                arc_layers(
                    store,
                    &branch.spec.references,
                    &branch.spec.payloads,
                    &mut pending,
                    &mut expressions,
                );
            }
        }
    }
    // The layers asset paths authored as variable expressions reach, with
    // the variables of each layer stack reaching them.
    if expressions {
        for walked in crate::expression_variables::walk(store, root).stacks {
            if walked.stack.chains.iter().any(|chain| {
                chain.iter().any(|id| {
                    muted.contains(&id.root) || id.session.is_some_and(|s| muted.contains(&s))
                })
            }) {
                continue;
            }
            seen.extend(
                walked
                    .stack
                    .layers
                    .into_iter()
                    .filter(|id| !muted.contains(id)),
            );
        }
    }
    seen
}

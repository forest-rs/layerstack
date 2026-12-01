// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Dependency edges discovered during stage composition.
//!
//! When [`crate::stage::StageOptions::with_dependencies`] is enabled, the
//! composition algorithm records every arc and layer-opinion edge it discovers.
//! The resulting data is queryable on the composed [`crate::stage::Stage`].
//!
//! Arc dependencies are stored in an [`InvalidationGraph`] which serves as the
//! single source of truth for the dependency topology. Arc metadata
//! ([`ArcKind`], [`LayerId`]) and layer-opinion maps are stored separately for
//! diagnostic and notification queries.

use crate::sort;
use alloc::{sync::Arc, vec::Vec};
mod layer_sets;
pub use layer_sets::LayerDependencyStorage;
pub(crate) use layer_sets::LayerSets;

use hashbrown::{HashMap, HashSet};
use invalidation::{CycleHandling, InvalidationGraph};

use crate::{
    doc::LayerId,
    expression_variables::VariableReads,
    parallel::{Threads, join},
    path::PathId,
    prim_index::ArcKind,
};

use crate::live_stage::OPINION_EDIT;

/// A composition arc edge discovered during composition.
///
/// Direction: source was composed into target. "If source changes,
/// target may need recomposition."
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ArcDependency {
    /// The site prim the arc reads opinions from: the referenced, payloaded,
    /// inherited or specialized prim, not the prim that authored the arc.
    pub source: PathId,
    /// The composed prim that received opinions through this arc.
    pub target: PathId,
    /// Which arc type introduced this dependency.
    pub arc_kind: ArcKind,
    /// The root layer of the layer stack the arc reads opinions from; the
    /// opinions may come from any layer of that stack.
    pub layer: LayerId,
}

/// Composition dependency data built when `with_dependencies` is enabled.
///
/// This is the internal representation consumed by [`crate::stage::Stage`]
/// (which exposes public query methods) and [`crate::live_stage::LiveStage`]
/// (which takes ownership for incremental recomposition).
#[derive(Clone, Debug, Default)]
pub(crate) struct CompositionDeps {
    /// The invalidation graph: `target` depends on `source` in `OPINION_EDIT`.
    /// Empty for a composition a live stage merges ([`DependencyMaps::Merged`]).
    pub graph: InvalidationGraph<PathId>,
    /// Arc metadata for diagnostic queries.
    pub arcs: HashSet<ArcDependency>,
    /// Layer → prims that receive opinions from that layer, or that a
    /// reference or payload authored in it reaches.
    pub layer_to_prims: HashMap<LayerId, HashSet<PathId>>,
    /// Prim → layers that contribute opinions to it, or author a reference
    /// or payload that reaches it.
    pub prim_to_layers: LayerSets,
    /// Layer → prims whose composition follows (or fails to resolve) a
    /// reference or payload targeting that layer's `defaultPrim`.
    pub default_prim_dependents: HashMap<LayerId, HashSet<PathId>>,
    /// Layers whose `layerRelocates` composition consulted.
    pub relocation_layers: HashSet<LayerId>,
    /// The expression variables composition read evaluating variable
    /// expressions.
    pub expression_variables: VariableReads,
}

impl CompositionDeps {
    pub(crate) fn add_layer_opinion(&mut self, layer: LayerId, prim: PathId) {
        self.layer_to_prims.entry(layer).or_default().insert(prim);
        self.prim_to_layers.add(prim, layer);
    }
}

/// What one composed prim depends on, as composition records it on the
/// thread that indexes the prim.
#[derive(Clone, Debug, Default)]
pub(crate) struct PrimDependencies {
    /// The layers that contribute opinions to the prim, or author a
    /// reference or payload that reaches it, sorted, each once.
    pub(crate) layers: Vec<LayerId>,
    /// The layers whose `defaultPrim` composing the prim consulted.
    pub(crate) default_prim_layers: Vec<LayerId>,
    /// The arcs the prim receives opinions through: the site prim each
    /// reads (or the arc target, for inherits), its kind, and the root
    /// layer of the stack it reads; each once.
    pub(crate) arcs: Vec<(PathId, ArcKind, LayerId)>,
}

impl PrimDependencies {
    /// Lists each arc once, in no particular order.
    pub(crate) fn dedup_arcs(&mut self) {
        sort::sort_unstable_by_key(&mut self.arcs, |&(source, kind, layer)| {
            (source, kind as u8, layer)
        });
        self.arcs.dedup();
    }
}

/// The fewest prims whose dependency maps are built on threads
/// ([`DependencyRecords::builds_on_threads`]): about a millisecond of work.
const THREADED_BUILD_PRIMS: usize = 1024;

/// Which dependency maps a composition builds, for what reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DependencyMaps {
    /// Every map: a stage composed on its own answers queries from them all.
    All,
    /// All but the arc metadata ([`CompositionDeps::arcs`]): a live stage's
    /// full composition, whose graph the live stage takes as its tracker's
    /// and whose edits read the arcs of the partial compositions they merge.
    Live,
    /// All but the graph ([`CompositionDeps::graph`]): a partial composition
    /// a live stage merges, which replaces the recomposed prims'
    /// dependencies in its own graph from the arc metadata. A graph of its
    /// own would size its tables to the largest path index it holds, however
    /// few prims it composes, only to be dropped.
    Merged,
}

/// What composition recorded of a stage's dependencies, which
/// [`Self::build`] makes [`CompositionDeps`] of.
///
/// The arc dependencies of every composed prim become an
/// [`InvalidationGraph`], with their metadata and the layer-opinion edges
/// kept for queries.
pub(crate) struct DependencyRecords {
    /// What each composed prim the composition keeps depends on.
    prims: HashMap<PathId, Arc<PrimDependencies>>,
    /// Which maps [`Self::build`] builds.
    maps: DependencyMaps,
    relocation_layers: HashSet<LayerId>,
    expression_variables: VariableReads,
}

impl DependencyRecords {
    /// The records of `prims`, each composed prim's under its path.
    pub(crate) fn new(prims: HashMap<PathId, Arc<PrimDependencies>>) -> Self {
        Self {
            prims,
            maps: DependencyMaps::All,
            relocation_layers: HashSet::new(),
            expression_variables: VariableReads::default(),
        }
    }

    /// These records, building only the maps `maps` asks for: the rest are
    /// left empty, and the maps built are the same either way.
    pub(crate) fn with_maps(self, maps: DependencyMaps) -> Self {
        Self { maps, ..self }
    }

    /// Whether the records are many enough for [`Self::build`] to build the
    /// maps on threads: for a few prims, as a live edit recomposes,
    /// starting a thread costs more than the maps.
    pub(crate) fn builds_on_threads(&self) -> bool {
        self.prims.len() >= THREADED_BUILD_PRIMS
    }

    /// Records the expression variables composition read.
    ///
    /// Changing one of them may change an asset path or variant selection,
    /// so the stage must be recomposed (OpenUSD resyncs the prims that
    /// depend on them, `PcpChanges::DidChange` in `pxr/usd/pcp/changes.cpp`).
    pub(crate) fn add_expression_variable_reads(&mut self, reads: VariableReads) {
        self.expression_variables.extend(reads);
    }

    /// Records that composition consulted the `layerRelocates` of `layers`.
    ///
    /// Editing them moves prims of every layer stack holding them
    /// (AOUSD Core §10.3.2.6).
    pub(crate) fn add_relocation_layers(&mut self, layers: impl IntoIterator<Item = LayerId>) {
        self.relocation_layers.extend(layers);
    }

    /// The dependency maps the records make.
    ///
    /// The graph, the arc metadata and the two layer maps are built from
    /// the prims' records apart, each by one pass over them, at once on as
    /// many of `threads` as the budget spares: each is the same whichever
    /// thread builds it, and the graph is built in the order the records
    /// iterate in, as adding the arcs one by one would.
    pub(crate) fn build(self, threads: &Threads) -> CompositionDeps {
        let one = Threads::new(1);
        let threads = if self.builds_on_threads() {
            threads
        } else {
            &one
        };
        let ((graph, arc_set), ((layer_to_prims, default_prim_dependents), prim_to_layers)) = join(
            threads,
            || {
                join(
                    threads,
                    || {
                        if self.maps == DependencyMaps::Merged {
                            InvalidationGraph::new()
                        } else {
                            arc_graph(&self.prims)
                        }
                    },
                    || {
                        if self.maps != DependencyMaps::Live {
                            arc_set(&self.prims)
                        } else {
                            HashSet::new()
                        }
                    },
                )
            },
            || {
                join(
                    threads,
                    || layer_prims(&self.prims),
                    || {
                        let mut sets = LayerSets::with_capacity(self.prims.len());
                        for (&prim, record) in &self.prims {
                            sets.insert(prim, &record.layers);
                        }
                        sets
                    },
                )
            },
        );
        CompositionDeps {
            graph,
            arcs: arc_set,
            layer_to_prims,
            prim_to_layers,
            default_prim_dependents,
            relocation_layers: self.relocation_layers,
            expression_variables: self.expression_variables,
        }
    }
}

/// The arcs of `prims` as dependency edges: each prim depends on the
/// sites it reads, in `OPINION_EDIT`. If `source` changes, `target` needs
/// recomposition.
///
/// The graph must be acyclic, as the tracker's topological drains need,
/// though arcs can make prims depend on each other in a cycle: a depth
/// first walk of the edges, from each prim in turn, leaves out each edge
/// back to a prim it is still below, which leaves no cycle (a cycle holds
/// such an edge in any depth first walk) and every edge that closes none
/// on the walk's way. The walk visits each prim and edge once; adding each
/// edge with the graph's own cycle search instead walked everything its
/// source depends on, once per edge, quadratic in a chain of prims whose
/// indexes each name the ones above. A self-dependency is left out too.
fn arc_graph(prims: &HashMap<PathId, Arc<PrimDependencies>>) -> InvalidationGraph<PathId> {
    /// Where a walk is at a prim: still below it, or done with it.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Visit {
        Below,
        Done,
    }
    /// A prim on the walk's path, and how many of its arcs it has followed.
    struct Step<'a> {
        prim: PathId,
        arcs: &'a [(PathId, ArcKind, LayerId)],
        next: usize,
    }
    let arcs_of = |prim: PathId| prims.get(&prim).map_or(&[][..], |record| &record.arcs[..]);
    let mut graph = InvalidationGraph::new();
    let mut visits: HashMap<PathId, Visit> = HashMap::with_capacity(prims.len());
    let mut path: Vec<Step<'_>> = Vec::new();
    for &root in prims.keys() {
        if visits.contains_key(&root) {
            continue;
        }
        visits.insert(root, Visit::Below);
        path.push(Step {
            prim: root,
            arcs: arcs_of(root),
            next: 0,
        });
        while let Some(step) = path.last_mut() {
            let Some(&(source, _, _)) = step.arcs.get(step.next) else {
                visits.insert(step.prim, Visit::Done);
                path.pop();
                continue;
            };
            step.next += 1;
            let target = step.prim;
            if source == target {
                continue;
            }
            match visits.get(&source) {
                // Back to a prim the walk is below: the edge closes a cycle.
                Some(Visit::Below) => continue,
                Some(Visit::Done) => {}
                None => {
                    visits.insert(source, Visit::Below);
                    path.push(Step {
                        prim: source,
                        arcs: arcs_of(source),
                        next: 0,
                    });
                }
            }
            let _ = graph.add_dependency(target, source, OPINION_EDIT, CycleHandling::Allow);
        }
    }
    graph
}

/// The arcs of `prims`, for diagnostic queries.
fn arc_set(prims: &HashMap<PathId, Arc<PrimDependencies>>) -> HashSet<ArcDependency> {
    let mut arcs = HashSet::with_capacity(prims.values().map(|record| record.arcs.len()).sum());
    for (&target, record) in prims {
        arcs.extend(
            record
                .arcs
                .iter()
                .map(|&(source, arc_kind, layer)| ArcDependency {
                    source,
                    target,
                    arc_kind,
                    layer,
                }),
        );
    }
    arcs
}

/// The prims of `prims` each layer contributes to, and those whose
/// composition consulted each layer's `defaultPrim`.
fn layer_prims(prims: &HashMap<PathId, Arc<PrimDependencies>>) -> (PrimsByLayer, PrimsByLayer) {
    // Each layer's set is sized once, rather than rehashed as it grows.
    let mut counts: HashMap<LayerId, usize> = HashMap::new();
    for record in prims.values() {
        for &layer in &record.layers {
            *counts.entry(layer).or_default() += 1;
        }
    }
    let mut layer_to_prims: PrimsByLayer = counts
        .into_iter()
        .map(|(layer, count)| (layer, HashSet::with_capacity(count)))
        .collect();
    let mut default_prim_dependents: PrimsByLayer = HashMap::new();
    for (&prim, record) in prims {
        for layer in &record.layers {
            if let Some(set) = layer_to_prims.get_mut(layer) {
                set.insert(prim);
            }
        }
        for &layer in &record.default_prim_layers {
            default_prim_dependents
                .entry(layer)
                .or_default()
                .insert(prim);
        }
    }
    (layer_to_prims, default_prim_dependents)
}

/// Prims by a layer they depend on.
type PrimsByLayer = HashMap<LayerId, HashSet<PathId>>;

#[cfg(test)]
mod tests {
    use alloc::{sync::Arc, vec::Vec};

    use super::*;

    #[test]
    fn a_shared_record_lists_each_arc_once_per_occurrence() {
        let arc = (PathId::from_raw(1), ArcKind::References, LayerId(10));
        let mut record = PrimDependencies {
            arcs: alloc::vec![
                arc,
                (PathId::from_raw(3), ArcKind::Inherits, LayerId(10)),
                arc
            ],
            ..PrimDependencies::default()
        };
        record.dedup_arcs();
        let record = Arc::new(record);
        let occurrences = [PathId::from_raw(2), PathId::from_raw(4)];
        let prims = occurrences
            .into_iter()
            .map(|path| (path, Arc::clone(&record)))
            .collect();
        let deps = DependencyRecords::new(prims).build(&Threads::new(1));
        assert_eq!(deps.arcs.len(), 4, "two arcs for each occurrence");
        for occurrence in occurrences {
            assert_eq!(deps.graph.dependencies(occurrence, OPINION_EDIT).count(), 2);
        }
    }

    #[test]
    fn layer_maps_list_each_prims_layers() {
        let record = |layers: &[u64], default_prims: &[u64]| {
            Arc::new(PrimDependencies {
                layers: layers.iter().map(|&id| LayerId(id)).collect(),
                default_prim_layers: default_prims.iter().map(|&id| LayerId(id)).collect(),
                arcs: Vec::new(),
            })
        };
        let prims = HashMap::from([
            (PathId::from_raw(5), record(&[1, 2], &[])),
            (PathId::from_raw(6), record(&[1, 2], &[3])),
            (PathId::from_raw(7), record(&[2], &[])),
        ]);
        let deps = DependencyRecords::new(prims).build(&Threads::new(1));
        let prims_of = |layer| {
            let mut prims: Vec<u32> = deps.layer_to_prims[&LayerId(layer)]
                .iter()
                .map(|prim| prim.get())
                .collect();
            prims.sort_unstable();
            prims
        };
        assert_eq!(prims_of(1), [5, 6]);
        assert_eq!(prims_of(2), [5, 6, 7]);
        assert_eq!(
            **deps.prim_to_layers.get(&PathId::from_raw(6)).unwrap(),
            [LayerId(1), LayerId(2)]
        );
        // Equal sets share storage.
        assert!(Arc::ptr_eq(
            &deps.prim_to_layers[&PathId::from_raw(5)],
            &deps.prim_to_layers[&PathId::from_raw(6)]
        ));
        assert_eq!(
            deps.default_prim_dependents[&LayerId(3)],
            HashSet::from([PathId::from_raw(6)])
        );
    }

    /// The dependencies built on any number of threads are the ones built
    /// on one.
    #[test]
    fn dependencies_are_the_same_on_any_number_of_threads() {
        let prims: HashMap<PathId, Arc<PrimDependencies>> = (0..200_u32)
            .map(|at| {
                let layer = u64::from(at);
                let record = PrimDependencies {
                    layers: alloc::vec![LayerId(layer % 7), LayerId(10 + layer % 3)],
                    default_prim_layers: alloc::vec![LayerId(layer % 5)],
                    arcs: alloc::vec![
                        (PathId::from_raw(at / 2), ArcKind::References, LayerId(1)),
                        (PathId::from_raw(at + 1), ArcKind::Inherits, LayerId(2)),
                    ],
                };
                (PathId::from_raw(at), Arc::new(record))
            })
            .collect();
        let edges = |deps: &CompositionDeps| {
            let mut edges: Vec<(u32, u32)> = deps
                .graph
                .edges(OPINION_EDIT)
                .map(|(from, to)| (from.get(), to.get()))
                .collect();
            edges.sort_unstable();
            edges
        };
        let one = DependencyRecords::new(prims.clone()).build(&Threads::new(1));
        for threads in [2, 4] {
            let many = DependencyRecords::new(prims.clone()).build(&Threads::new(threads));
            assert_eq!(edges(&many), edges(&one));
            assert_eq!(many.arcs, one.arcs);
            assert_eq!(many.layer_to_prims, one.layer_to_prims);
            assert_eq!(many.prim_to_layers, one.prim_to_layers);
            assert_eq!(many.default_prim_dependents, one.default_prim_dependents);
        }
    }

    #[test]
    fn an_arc_closing_a_cycle_is_left_out_of_the_graph() {
        // 2 depends on 1, 3 on 2 and 1 on 3, a cycle; 4 depends on 3, and on
        // itself.
        let record = |sources: &[u32]| PrimDependencies {
            arcs: sources
                .iter()
                .map(|&source| (PathId::from_raw(source), ArcKind::Inherits, LayerId(1)))
                .collect(),
            ..PrimDependencies::default()
        };
        let prims: HashMap<PathId, Arc<PrimDependencies>> =
            [(2, &[1][..]), (3, &[2]), (1, &[3]), (4, &[3, 4])]
                .into_iter()
                .map(|(target, sources)| (PathId::from_raw(target), Arc::new(record(sources))))
                .collect();
        let graph = arc_graph(&prims);
        let mut edges: Vec<(u32, u32)> = graph
            .edges(OPINION_EDIT)
            .map(|(from, to)| (from.get(), to.get()))
            .collect();
        edges.sort_unstable();
        // One edge of the cycle is left out, whichever prim the walk starts
        // from; 4's edge to 3 closes none, and its self-dependency is left
        // out.
        let cycle = [(1, 3), (2, 1), (3, 2)];
        assert_eq!(edges.len(), 3, "{edges:?}");
        assert!(edges.contains(&(4, 3)), "{edges:?}");
        assert_eq!(cycle.iter().filter(|edge| edges.contains(edge)).count(), 2);
    }

    #[test]
    fn graph_has_correct_topology() {
        let record = PrimDependencies {
            arcs: alloc::vec![(PathId::from_raw(1), ArcKind::Inherits, LayerId(1))],
            ..PrimDependencies::default()
        };
        let prims = HashMap::from([(PathId::from_raw(2), Arc::new(record))]);
        let deps = DependencyRecords::new(prims).build(&Threads::new(1));

        // target (2) depends on source (1).
        let graph_deps: Vec<_> = deps
            .graph
            .dependencies(PathId::from_raw(2), OPINION_EDIT)
            .collect();
        assert!(
            graph_deps.contains(&PathId::from_raw(1)),
            "target should depend on source in the graph"
        );

        let dependents: Vec<_> = deps
            .graph
            .dependents(PathId::from_raw(1), OPINION_EDIT)
            .collect();
        assert!(
            dependents.contains(&PathId::from_raw(2)),
            "source should have target as a dependent"
        );
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Layer stack gathering.
//!
//! A [`LayerStack`] is an ordered list of layers from strongest to weakest,
//! gathered recursively by following `sublayers`.
//!
//! Spec: AOUSD Core §9 (Layer stacks).

use alloc::{rc::Rc, string::String, vec::Vec};

use hashbrown::HashSet;

use crate::{
    composition_error::{
        CompositionError, ExpressionContext, InvalidSublayerAndOffsetCount, MissingLayer,
        SublayerCycle, UnresolvedSublayer,
    },
    doc::{AssetAvailability, LayerId, LayerOffset, LayerStore, SublayerEntry},
    expression_variables::{VariableReads, evaluate, expression_error},
};

/// The root and optional session layer identifying a local layer stack.
/// Session opinions precede root opinions, including each root's sublayers.
/// External reference and payload stacks have no session layer, even when
/// their root also identifies the stage. Identities are local to a `LayerStore`.
///
/// OpenUSD: `PcpLayerStackIdentifier`; AOUSD Core §9 (layer stacks).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[doc(alias = "PcpLayerStackIdentifier")]
pub struct LayerStackIdentifier {
    /// Persistent root layer.
    pub root: LayerId,
    /// Optional, stronger session root. The host owns its storage and lifetime.
    pub session: Option<LayerId>,
}
impl From<LayerId> for LayerStackIdentifier {
    fn from(root: LayerId) -> Self {
        Self {
            root,
            session: None,
        }
    }
}
impl LayerStackIdentifier {
    /// The effective time-code rate of this stack. An authored session
    /// `timeCodesPerSecond` wins, then root `timeCodesPerSecond`, session
    /// `framesPerSecond`, root `framesPerSecond`, and the USD default of 24.
    /// OpenUSD: `PcpLayerStack::_ShouldUseSessionTcps` and `_Build`.
    #[must_use]
    pub fn time_codes_per_second(self, store: &dyn LayerStore) -> f64 {
        let authored = |layer: &crate::Layer, name: &str| {
            store
                .tokens()
                .lookup(name)
                .is_some_and(|t| layer.metadata.iter().any(|entry| entry.name == t))
        };
        let root = store.layer(self.root);
        let session = self.session.and_then(|id| store.layer(id));
        if let Some(session) = session
            && (authored(session, "timeCodesPerSecond")
                || (!root.is_some_and(|l| authored(l, "timeCodesPerSecond"))
                    && authored(session, "framesPerSecond")))
        {
            return session.time_codes_per_second(store.tokens());
        }
        root.map_or(24.0, |l| l.time_codes_per_second(store.tokens()))
    }

    pub(crate) fn variable_layers(self) -> impl Iterator<Item = LayerId> {
        self.session.into_iter().chain(core::iter::once(self.root))
    }
}

/// Whether composition, which found no layer `id` in `store`, waits for
/// it: the store is loading it ([`LayerStore::is_layer_pending`]), or has
/// loaded it since, so what was read without it is stale.
pub(crate) fn awaits(store: &dyn LayerStore, id: LayerId) -> bool {
    store.is_layer_pending(id) || store.layer(id).is_some()
}

/// An ordered set of layers gathered recursively from sublayers.
///
/// The order is strongest → weakest, and a layer is always stronger than any of
/// its sublayers.
#[derive(Clone, Debug, PartialEq)]
#[doc(alias = "PcpLayerStack")]
pub struct LayerStack {
    /// Ordered strongest → weakest.
    pub layers: Vec<LayerId>,
    /// Accumulated time offset for each layer in `layers` (same length,
    /// parallel indexing). Without a session root, the root layer has
    /// [`LayerOffset::IDENTITY`]; session/root rate conversion can retime it.
    ///
    /// Spec: §12.3.2.1 (sublayer offsets compose when nested).
    pub offsets: Vec<LayerOffset>,
    /// For each layer in `layers` (parallel indexing), the root layers of
    /// the layer stacks on the chain of arcs that reaches it, outermost
    /// first: the context its variable expressions evaluate in (see
    /// [`LayerStack::chain_of`]). Every layer of a gathered stack shares
    /// one chain; a stack composition joins from two has each part's.
    pub(crate) chains: Vec<Rc<[LayerStackIdentifier]>>,
    /// The layers the stack reads that the store has not loaded yet
    /// ([`LayerStore::is_layer_pending`]), each once, in the order they
    /// were met: a stack that names any is incomplete.
    pub(crate) pending: Vec<LayerId>,
    /// The sublayer asset paths the stack names that the store has no
    /// answer for yet ([`AssetAvailability::Unavailable`]), in the order
    /// they were met, which composition asks for
    /// ([`crate::Stage::asset_requests`]).
    pub(crate) requests: Vec<SublayerRequest>,
}

/// A sublayer asset path, anchored to the layer that authors it, that the
/// store has not resolved ([`AssetAvailability::Unavailable`]): composition
/// lists it among [`crate::Stage::asset_requests`] as an
/// [`AssetUse::Sublayer`](crate::AssetUse::Sublayer) request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SublayerRequest {
    /// The layer whose `subLayers` names the path.
    pub(crate) anchor: LayerId,
    /// The asset path, evaluated when authored as an expression.
    pub(crate) asset_path: String,
}

impl LayerStack {
    /// The chain of layer stacks that reaches `layer` in this stack
    /// ([`LayerStack::chains`]), outermost first; empty for a layer not in
    /// it.
    pub(crate) fn chain_of(&self, layer: LayerId) -> &[LayerStackIdentifier] {
        self.layers
            .iter()
            .position(|id| *id == layer)
            .and_then(|index| self.chains.get(index))
            .map_or(&[], |chain| chain)
    }

    /// Gathers a stack with an optional session root. Missing or muted layers
    /// are governed by the supplied store view; composition performs no I/O.
    #[must_use]
    pub fn gather_identifier(store: &dyn LayerStore, identifier: LayerStackIdentifier) -> Self {
        Self::gather_recording(store, &[identifier], &mut Vec::new(), None)
    }

    /// Gathers the layer stack rooted at `root`.
    ///
    /// A sublayer that would form a cycle, or whose asset path the store
    /// confirmed missing, is ignored; composition reports it as a
    /// [`SublayerCycle`] or an [`UnresolvedSublayer`] through
    /// [`Stage::composition_errors`](crate::Stage::composition_errors). A
    /// layer named by id that the store neither holds nor loads, the root
    /// included, contributes nothing, and composition reports it as a
    /// [`MissingLayer`]. A
    /// sublayer by asset path ([`SublayerEntry::unresolved`]) is resolved
    /// through the store ([`LayerStore::asset_availability`]); one it has
    /// no answer for is skipped, and composition asks for it
    /// ([`Stage::asset_requests`](crate::Stage::asset_requests)).
    ///
    /// [`SublayerEntry::unresolved`]: crate::SublayerEntry::unresolved
    ///
    /// A sublayer asset path that is a variable expression
    /// ([`SublayerEntry::is_expression`]) is evaluated with the expression
    /// variables of `root` ([`crate::Layer::expression_variables`]),
    /// whichever layer of the stack authors it, and resolved relative to
    /// that layer ([`LayerStore::asset_availability`]); one that evaluates to
    /// nothing is skipped. This is the stack as the stage's root layer
    /// stack, or opened on its own; composition gathers a stack reached
    /// through arcs with the variables of the stacks referencing it too.
    #[must_use]
    pub fn gather(store: &dyn LayerStore, root: LayerId) -> Self {
        Self::gather_reporting(store, root, &mut Vec::new())
    }

    /// Gathers the layer stack rooted at `root`, appending an error for
    /// each sublayer it ignores to `errors`: a [`SublayerCycle`] or an
    /// [`UnresolvedSublayer`]; one for each layer whose sublayer
    /// offsets do not pair with its sublayers, an
    /// [`InvalidSublayerAndOffsetCount`]; and one for each layer, the root
    /// included, that the store neither holds nor loads, a
    /// [`MissingLayer`] (composition leaves out the layers a stage mutes).
    ///
    /// A sublayer forms a cycle when it is already on the chain of sublayers
    /// from `root` to the layer that names it. A layer repeated elsewhere in
    /// the hierarchy is not a cycle and appears once per occurrence. A
    /// sublayer with no layer resolved ([`SublayerEntry::is_unresolved`])
    /// takes the layer the store binds its path to; without one it
    /// contributes no layer, reported when the store confirmed it missing
    /// and recorded in [`LayerStack::requests`] when the store has no
    /// answer yet; the rest of the stack is gathered as usual.
    ///
    /// Spec: AOUSD Core §10.3.1 (a sublayer that would form a cycle is a
    /// composition error and is ignored), §10.6. OpenUSD reports the two as
    /// `PcpErrorSublayerCycle` and `PcpErrorInvalidSublayerPath`
    /// (`PcpLayerStack::_BuildLayerStack`, `pxr/usd/pcp/layerStack.cpp`).
    ///
    /// [`SublayerEntry::is_unresolved`]: crate::SublayerEntry::is_unresolved
    pub(crate) fn gather_reporting(
        store: &dyn LayerStore,
        root: LayerId,
        errors: &mut Vec<CompositionError>,
    ) -> Self {
        Self::gather_recording(store, &[root.into()], errors, None)
    }

    /// Gathers the layer stack rooted at the last layer of `chain`, as
    /// [`LayerStack::gather_reporting`] does, recording the expression
    /// variables that sublayer asset paths read in `reads`.
    ///
    /// `chain` holds the root layers of the layer stacks on the chain of
    /// arcs that reaches this one, outermost first, ending with its own
    /// root; a stack gathered on its own passes just its root. A sublayer
    /// asset path that is a variable expression
    /// ([`SublayerEntry::is_expression`]) is evaluated with the expression
    /// variables composed along `chain`, a stronger layer stack's variables
    /// overriding a weaker one's, whichever layer of the stack authors it,
    /// and resolved relative to that layer
    /// ([`LayerStore::asset_availability`]). So one root layer reached from
    /// two contexts may gather two different stacks. One that evaluates to
    /// nothing is skipped, one that fails to evaluate is reported as a
    /// [`CompositionError::VariableExpressionError`], one the store reports
    /// missing as an [`UnresolvedSublayer`], and one it has no answer for is
    /// requested.
    ///
    /// OpenUSD: `PcpLayerStack::_BuildLayerStack`
    /// (`pxr/usd/pcp/layerStack.cpp`) evaluates with the layer stack's
    /// composed variables, `PcpExpressionVariables::Compute` over its
    /// `PcpLayerStackIdentifier::expressionVariablesOverrideSource`, which
    /// is part of the layer stack's identity.
    ///
    /// [`SublayerEntry::is_expression`]: crate::SublayerEntry::is_expression
    pub(crate) fn gather_recording(
        store: &dyn LayerStore,
        chain: &[LayerStackIdentifier],
        errors: &mut Vec<CompositionError>,
        mut reads: Option<&mut VariableReads>,
    ) -> Self {
        struct Gather<'a, 'r> {
            store: &'a dyn LayerStore,
            chain: &'a [LayerStackIdentifier],
            visiting: HashSet<LayerId>,
            layers: Vec<LayerId>,
            offsets: Vec<LayerOffset>,
            errors: &'a mut Vec<CompositionError>,
            reads: Option<&'r mut VariableReads>,
            pending: Vec<LayerId>,
            requests: Vec<SublayerRequest>,
        }

        impl<'a> Gather<'a, '_> {
            /// The layer `id`, as the store holds it, noting it pending when
            /// the store has not loaded it yet ([`awaits`]).
            fn layer(&mut self, id: LayerId) -> Option<&'a crate::Layer> {
                let layer = self.store.layer(id);
                if layer.is_none() && awaits(self.store, id) && !self.pending.contains(&id) {
                    self.pending.push(id);
                }
                layer
            }

            /// The layer `sub`, a sublayer of `id`, resolves to, or `None`
            /// after reporting why it does not.
            ///
            /// A sublayer an importer did not resolve
            /// ([`SublayerEntry::is_unresolved`]), such as one a host
            /// authors by asset path, and the path a variable expression
            /// evaluates to, are resolved through the store
            /// ([`LayerStore::asset_availability`]) relative to `id`: a
            /// path the store has no answer for is asked for
            /// ([`SublayerRequest`]), one it confirmed missing is reported.
            /// OpenUSD opens each sublayer as it computes the layer stack
            /// (`PcpLayerStack::_BuildLayerStack`), so a sublayer authored
            /// on any layer of the stack, the session layer's included,
            /// loads when the stage recomposes. AOUSD Core §9.4, §10.3.1.
            fn sublayer(&mut self, id: LayerId, sub: &SublayerEntry) -> Option<LayerId> {
                if !sub.is_unresolved() {
                    return Some(sub.layer);
                }
                let asset = sub.asset_path.as_deref().unwrap_or_default();
                let path = if sub.is_expression() {
                    let evaluated =
                        evaluate(self.store, self.chain, asset, self.reads.as_deref_mut());
                    match evaluated {
                        Ok(path) => path?,
                        Err(error) => {
                            self.errors.push(expression_error(
                                ExpressionContext::Sublayer,
                                id,
                                None,
                                asset,
                                error,
                            ));
                            return None;
                        }
                    }
                } else {
                    String::from(asset)
                };
                match self.store.asset_availability(id, &path) {
                    AssetAvailability::Loaded(layer) => Some(layer),
                    AssetAvailability::Missing => {
                        self.errors.push(CompositionError::UnresolvedSublayer(
                            UnresolvedSublayer {
                                layer: id,
                                asset_path: path,
                            },
                        ));
                        None
                    }
                    AssetAvailability::Unavailable => {
                        let request = SublayerRequest {
                            anchor: id,
                            asset_path: path,
                        };
                        if !self.requests.contains(&request) {
                            self.requests.push(request);
                        }
                        None
                    }
                }
            }

            /// Visits the layer `id`, a sublayer of `parent` or a root of
            /// the stack, and its sublayers. A layer the store neither
            /// holds nor loads is reported missing ([`MissingLayer`]).
            fn visit(&mut self, id: LayerId, parent: Option<LayerId>, accumulated: LayerOffset) {
                self.visiting.insert(id);
                self.layers.push(id);
                self.offsets.push(accumulated);
                let layer = self.layer(id);
                if layer.is_none() && !awaits(self.store, id) {
                    self.errors
                        .push(CompositionError::MissingLayer(MissingLayer {
                            layer: id,
                            sublayer_of: parent,
                        }));
                }
                if let Some(layer) = layer {
                    // OpenUSD 26.11 reports unpaired offsets before the
                    // sublayers' own errors (`_BuildLayerStack`).
                    if let Some(offsets) = layer.unpaired_sublayer_offsets {
                        self.errors
                            .push(CompositionError::InvalidSublayerAndOffsetCount(
                                InvalidSublayerAndOffsetCount {
                                    layer: id,
                                    sublayers: layer.sublayers.len(),
                                    offsets,
                                },
                            ));
                    }
                    for sub in &layer.sublayers {
                        let Some(sublayer) = self.sublayer(id, sub) else {
                            continue;
                        };
                        if self.visiting.contains(&sublayer) {
                            self.errors
                                .push(CompositionError::SublayerCycle(SublayerCycle {
                                    layer: id,
                                    sublayer,
                                }));
                            continue;
                        }
                        // OpenUSD PcpLayerStack::_BuildLayerStack scales the
                        // authored scale by parent/child TCPS before composing
                        // the accumulated offset; the translation stays in
                        // the parent's time domain. Core §12.3.2.1.
                        let parent_rate = layer.time_codes_per_second(self.store.tokens());
                        let child_rate = self.layer(sublayer).map_or(24.0, |layer| {
                            layer.time_codes_per_second(self.store.tokens())
                        });
                        let mut offset = sub.offset;
                        if parent_rate != child_rate {
                            offset.scale = offset.scale * parent_rate / child_rate;
                        }
                        self.visit(sublayer, Some(id), accumulated.compose(offset));
                    }
                }
                self.visiting.remove(&id);
            }
        }

        let Some(&root) = chain.last() else {
            return Self {
                layers: Vec::new(),
                offsets: Vec::new(),
                chains: Vec::new(),
                pending: Vec::new(),
                requests: Vec::new(),
            };
        };
        let mut gather = Gather {
            store,
            chain,
            visiting: HashSet::new(),
            layers: Vec::new(),
            offsets: Vec::new(),
            errors,
            reads: reads.take(),
            pending: Vec::new(),
            requests: Vec::new(),
        };
        // OpenUSD PcpLayerStack::_Build: authored session TCPS wins, then
        // root TCPS, session FPS, root FPS, then 24. Each stack is mapped
        // from its own time domain into this common stage domain. The
        // roots are read through the gather first, so the stage rate is
        // found from layers it has noted pending if they are.
        let root_rate = gather
            .layer(root.root)
            .map_or(24.0, |l| l.time_codes_per_second(store.tokens()));
        let session_rate = root
            .session
            .and_then(|id| gather.layer(id))
            .map(|l| l.time_codes_per_second(store.tokens()));
        let stage_rate = root.time_codes_per_second(store);
        if let (Some(session), Some(rate)) = (root.session, session_rate) {
            gather.visit(
                session,
                None,
                LayerOffset {
                    offset: 0.0,
                    scale: stage_rate / rate,
                },
            );
        }
        gather.visit(
            root.root,
            None,
            LayerOffset {
                offset: 0.0,
                scale: stage_rate / root_rate,
            },
        );
        let shared: Rc<[LayerStackIdentifier]> = Rc::from(chain);
        Self {
            chains: alloc::vec![shared; gather.layers.len()],
            layers: gather.layers,
            offsets: gather.offsets,
            pending: gather.pending,
            requests: gather.requests,
        }
    }

    /// Returns the accumulated offset for a layer at the given index in the stack.
    #[must_use]
    pub fn offset_at(&self, index: usize) -> LayerOffset {
        self.offsets
            .get(index)
            .copied()
            .unwrap_or(LayerOffset::IDENTITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HashMap;
    use crate::doc::{InMemoryStore, Layer, SublayerEntry};
    use alloc::vec;

    /// Shorthand for sublayer entries without offsets.
    fn subs(ids: &[u64]) -> Vec<SublayerEntry> {
        ids.iter()
            .map(|&id| SublayerEntry::new(LayerId(id)))
            .collect()
    }

    #[test]
    fn unpaired_sublayer_offsets_are_reported_until_sublayers_change() {
        // OpenUSD 26.11 `PcpErrorInvalidSublayerAndOffsetCount`.
        let mut store = InMemoryStore::default();
        let mut root = Layer::new(LayerId(1));
        root.sublayers_mut().push(SublayerEntry::new(LayerId(2)));
        root.set_unpaired_sublayer_offsets(Some(0));
        store.insert_layer(root);
        store.insert_layer(Layer::new(LayerId(2)));
        let mut errors = Vec::new();
        let stack = LayerStack::gather_reporting(&store, LayerId(1), &mut errors);
        assert_eq!(stack.layers, [LayerId(1), LayerId(2)]);
        assert_eq!(
            errors,
            [CompositionError::InvalidSublayerAndOffsetCount(
                InvalidSublayerAndOffsetCount {
                    layer: LayerId(1),
                    sublayers: 1,
                    offsets: 0,
                }
            )]
        );
        let root = store.layer_mut(LayerId(1)).unwrap();
        let _ = root.sublayers_mut();
        assert_eq!(root.unpaired_sublayer_offsets(), None);
    }

    #[test]
    fn duplicates_are_preserved_in_layer_stack() {
        // Mirrors the idea in the supplemental composition test
        // `BasicDuplicateSublayer_root`: the same layer can appear multiple
        // times in the layer stack.
        let mut store = InMemoryStore::default();
        store.insert_layer(Layer {
            id: LayerId(1),
            unpaired_sublayer_offsets: None,
            sublayers: subs(&[2, 3]),
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(2),
            unpaired_sublayer_offsets: None,
            sublayers: subs(&[3]),
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(3),
            unpaired_sublayer_offsets: None,
            sublayers: vec![],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });

        let stack = LayerStack::gather(&store, LayerId(1));
        assert_eq!(
            stack.layers,
            vec![LayerId(1), LayerId(2), LayerId(3), LayerId(3)]
        );
    }

    #[test]
    fn cycles_do_not_infinite_loop() {
        // Mirrors the idea in the supplemental composition test
        // `ErrorSublayerCycle_root`: cycles are non-fatal and must not loop.
        let mut store = InMemoryStore::default();
        store.insert_layer(Layer {
            id: LayerId(1),
            unpaired_sublayer_offsets: None,
            sublayers: subs(&[2]),
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(2),
            unpaired_sublayer_offsets: None,
            sublayers: subs(&[3]),
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(3),
            unpaired_sublayer_offsets: None,
            sublayers: subs(&[2]),
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });

        let mut cycles = Vec::new();
        let stack = LayerStack::gather_reporting(&store, LayerId(1), &mut cycles);
        assert_eq!(stack.layers, vec![LayerId(1), LayerId(2), LayerId(3)]);
        assert_eq!(
            cycles,
            vec![CompositionError::SublayerCycle(SublayerCycle {
                layer: LayerId(3),
                sublayer: LayerId(2),
            })]
        );
    }

    /// An unresolved sublayer the store confirmed missing contributes no
    /// layer and is reported; the sublayers around it, and their offsets,
    /// are kept.
    #[test]
    fn unresolved_sublayers_are_reported_and_skipped() {
        let mut store = InMemoryStore::default();
        let offset = LayerOffset {
            offset: 5.0,
            scale: 1.0,
        };
        let mut root = Layer::new(LayerId(1));
        root.sublayers = vec![
            SublayerEntry::unresolved("./missing.usda", offset),
            SublayerEntry::with_offset(LayerId(2), offset),
        ];
        store.insert_layer(root);
        store.insert_layer(Layer::new(LayerId(2)));
        store.mark_asset_missing(LayerId(1), "./missing.usda");

        let mut errors = Vec::new();
        let stack = LayerStack::gather_reporting(&store, LayerId(1), &mut errors);
        assert_eq!(stack.layers, [LayerId(1), LayerId(2)]);
        assert_eq!(stack.offsets, [LayerOffset::IDENTITY, offset]);
        assert_eq!(
            errors,
            [CompositionError::UnresolvedSublayer(UnresolvedSublayer {
                layer: LayerId(1),
                asset_path: "./missing.usda".into(),
            })]
        );
        assert!(stack.requests.is_empty());
    }

    /// A sublayer authored by asset path that the store has no answer for
    /// is asked for, not reported; once the store binds it, it is gathered
    /// in its place with its offset (OpenUSD opens each sublayer as it
    /// computes the stack, `PcpLayerStack::_BuildLayerStack`).
    #[test]
    fn sublayers_by_asset_path_are_asked_for_until_bound() {
        let mut store = InMemoryStore::default();
        let offset = LayerOffset {
            offset: 5.0,
            scale: 1.0,
        };
        let mut root = Layer::new(LayerId(1));
        root.sublayers = vec![
            SublayerEntry::unresolved("./later.usda", offset),
            SublayerEntry::new(LayerId(2)),
        ];
        store.insert_layer(root);
        store.insert_layer(Layer::new(LayerId(2)));

        let mut errors = Vec::new();
        let stack = LayerStack::gather_reporting(&store, LayerId(1), &mut errors);
        assert_eq!(stack.layers, [LayerId(1), LayerId(2)]);
        assert!(errors.is_empty());
        assert_eq!(
            stack.requests,
            [SublayerRequest {
                anchor: LayerId(1),
                asset_path: "./later.usda".into(),
            }]
        );

        store.insert_layer(Layer::new(LayerId(3)));
        store.insert_asset_layer(LayerId(1), "./later.usda", LayerId(3));
        let stack = LayerStack::gather_reporting(&store, LayerId(1), &mut errors);
        assert_eq!(stack.layers, [LayerId(1), LayerId(3), LayerId(2)]);
        assert_eq!(stack.offsets[1], offset);
        assert!(errors.is_empty());
        assert!(stack.requests.is_empty());
    }

    #[test]
    fn duplicate_sublayers_are_not_cycles() {
        // A layer reached along two sibling paths is repeated, not cyclic.
        let mut store = InMemoryStore::default();
        store.insert_layer(Layer {
            id: LayerId(1),
            unpaired_sublayer_offsets: None,
            sublayers: subs(&[2, 2]),
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(2),
            unpaired_sublayer_offsets: None,
            sublayers: vec![],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });

        let mut cycles = Vec::new();
        let stack = LayerStack::gather_reporting(&store, LayerId(1), &mut cycles);
        assert_eq!(stack.layers, vec![LayerId(1), LayerId(2), LayerId(2)]);
        assert!(cycles.is_empty());
    }

    #[test]
    fn sublayer_offsets_accumulate() {
        // Root → (offset=10) → A → (offset=20) → B
        // Root has identity offset, A has offset=10, B has offset=30 (10+20).
        let mut store = InMemoryStore::default();
        store.insert_layer(Layer {
            id: LayerId(1),
            unpaired_sublayer_offsets: None,
            sublayers: vec![SublayerEntry {
                layer: LayerId(2),
                offset: LayerOffset {
                    offset: 10.0,
                    scale: 1.0,
                },
                asset_path: None,
            }],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(2),
            unpaired_sublayer_offsets: None,
            sublayers: vec![SublayerEntry {
                layer: LayerId(3),
                offset: LayerOffset {
                    offset: 20.0,
                    scale: 1.0,
                },
                asset_path: None,
            }],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(3),
            unpaired_sublayer_offsets: None,
            sublayers: vec![],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });

        let stack = LayerStack::gather(&store, LayerId(1));
        assert_eq!(stack.layers, vec![LayerId(1), LayerId(2), LayerId(3)]);
        assert_eq!(stack.offset_at(0), LayerOffset::IDENTITY);
        assert_eq!(
            stack.offset_at(1),
            LayerOffset {
                offset: 10.0,
                scale: 1.0
            }
        );
        assert_eq!(
            stack.offset_at(2),
            LayerOffset {
                offset: 30.0,
                scale: 1.0
            }
        );
    }

    #[test]
    fn sublayer_offsets_compose_with_scale() {
        // Root → (offset=10, scale=2) → A → (offset=5, scale=3) → B
        // A's accumulated: offset=10, scale=2
        // B's accumulated: compose(10,2; 5,3) = offset=10+2*5=20, scale=2*3=6
        let mut store = InMemoryStore::default();
        store.insert_layer(Layer {
            id: LayerId(1),
            unpaired_sublayer_offsets: None,
            sublayers: vec![SublayerEntry {
                layer: LayerId(2),
                offset: LayerOffset {
                    offset: 10.0,
                    scale: 2.0,
                },
                asset_path: None,
            }],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(2),
            unpaired_sublayer_offsets: None,
            sublayers: vec![SublayerEntry {
                layer: LayerId(3),
                offset: LayerOffset {
                    offset: 5.0,
                    scale: 3.0,
                },
                asset_path: None,
            }],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });
        store.insert_layer(Layer {
            id: LayerId(3),
            unpaired_sublayer_offsets: None,
            sublayers: vec![],
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: crate::doc::LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        });

        let stack = LayerStack::gather(&store, LayerId(1));
        assert_eq!(
            stack.offset_at(2),
            LayerOffset {
                offset: 20.0,
                scale: 6.0
            }
        );
    }
}

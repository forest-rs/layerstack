// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

/// The source sites `(layer, prim path in that layer)` composed prims draw
/// specs or opinions from, both ways, one layer at a time.
///
/// Only the layers asked for hold a share, each found from the prims
/// recorded as drawing on the layer ([`LiveStage::layer_to_prims`]):
/// finding one costs its prims, not those of the stage, and the shares
/// are kept current as prims are recomposed ([`Self::reindex`]).
#[derive(Debug, Default)]
pub(super) struct SourceIndex {
    /// Layer → its share, for each layer asked for since the index was
    /// last emptied.
    pub(super) layers: HashMap<LayerId, LayerSources>,
    /// Composed prim → the layers of `layers` whose shares hold it.
    pub(super) prim_layers: HashMap<PathId, SmallVec<[LayerId; 2]>>,
}

impl SourceIndex {
    /// The share of `layer`, if it was asked for.
    pub(super) fn get(&self, layer: LayerId) -> Option<&LayerSources> {
        self.layers.get(&layer)
    }

    /// The share of `layer`, found when first asked from the prims
    /// `recorded` records as drawing on it.
    pub(super) fn layer(
        &mut self,
        stage: &Stage,
        layer: LayerId,
        recorded: &HashMap<LayerId, HashSet<PathId>>,
    ) -> &LayerSources {
        let Self {
            layers,
            prim_layers,
        } = self;
        layers
            .entry(layer)
            .or_insert_with(|| find_share(stage, layer, recorded.get(&layer), prim_layers))
    }

    /// Replaces the entries for `prim` with those of its current prim
    /// index in `stage`, in the shares that held it and those of the
    /// layers `recorded` now records it as drawing on.
    pub(super) fn reindex(
        &mut self,
        stage: &Stage,
        prim: PathId,
        recorded: &crate::dependency_map::LayerSets,
    ) {
        if self.layers.is_empty() {
            return;
        }
        let mut layers: SmallVec<[LayerId; 2]> =
            self.prim_layers.get(&prim).cloned().unwrap_or_default();
        layers.extend(
            recorded
                .get(&prim)
                .into_iter()
                .flat_map(|recorded| recorded.iter().copied())
                .filter(|layer| self.layers.contains_key(layer)),
        );
        // Most prims draw on no layer an edit has asked for.
        if layers.is_empty() {
            return;
        }
        sort::sort_unstable(&mut layers);
        layers.dedup();
        layers.retain(|layer| {
            let share = self.layers.get_mut(layer).expect("asked-for layer");
            share.replace(prim, stage.layer_source_sites(prim, *layer))
        });
        match self.prim_layers.get_mut(&prim) {
            Some(_) if layers.is_empty() => {
                self.prim_layers.remove(&prim);
            }
            Some(held) => {
                if *held != layers {
                    *held = layers;
                }
            }
            None if !layers.is_empty() => {
                self.prim_layers.insert(prim, layers);
            }
            None => {}
        }
    }
}

/// The share of `layer` in a [`SourceIndex`], from `prims`, those recorded
/// as drawing on it, adding `layer` to the held layers of each prim it
/// holds. Out of line: an edit asks for a layer's share far more often
/// than it finds one.
#[cold]
#[inline(never)]
fn find_share(
    stage: &Stage,
    layer: LayerId,
    prims: Option<&HashSet<PathId>>,
    prim_layers: &mut HashMap<PathId, SmallVec<[LayerId; 2]>>,
) -> LayerSources {
    let mut share = LayerSources::default();
    for &prim in prims.into_iter().flatten() {
        if share.replace(prim, stage.layer_source_sites(prim, layer)) {
            prim_layers.entry(prim).or_default().push(layer);
        }
    }
    share
}

/// One layer's share of a [`SourceIndex`]: its prim paths that composed
/// prims draw specs or opinions from, both ways.
#[derive(Debug, Default, PartialEq)]
pub(super) struct LayerSources {
    /// A composed prim whose sole source in this layer has the same path.
    /// Both directions of that mapping fit in a single set entry.
    pub(super) identity_only: HashSet<PathId>,
    /// Other mappings from a source site to its composed prims. A site can
    /// supply both its own identity mapping and remapped prims.
    pub(super) site_to_prims: HashMap<PathId, HashSet<PathId>>,
    /// Composed prim → its sites in `site_to_prims`, sorted.
    pub(super) prim_to_sites: HashMap<PathId, SmallVec<[PathId; 2]>>,
}

impl LayerSources {
    /// The composed prims drawing on `site`, in no order.
    pub(super) fn prims(&self, site: PathId) -> impl Iterator<Item = &PathId> {
        self.identity_only
            .get(&site)
            .into_iter()
            .chain(self.site_to_prims.get(&site).into_iter().flatten())
    }

    /// Replaces the sites of `prim` with `sites`, sorted; whether it has
    /// any.
    pub(super) fn replace(&mut self, prim: PathId, sites: SmallVec<[PathId; 2]>) -> bool {
        let identity = sites.as_slice() == [prim];
        if identity {
            if !self.identity_only.insert(prim) {
                return true;
            }
        } else {
            self.identity_only.remove(&prim);
        }
        if self.prim_to_sites.get(&prim) == Some(&sites) {
            return true;
        }
        if let Some(old) = self.prim_to_sites.remove(&prim) {
            for site in old {
                if let Some(dests) = self.site_to_prims.get_mut(&site) {
                    dests.remove(&prim);
                    if dests.is_empty() {
                        self.site_to_prims.remove(&site);
                    }
                }
            }
        }
        if identity || sites.is_empty() {
            return identity;
        }
        for &site in &sites {
            self.site_to_prims.entry(site).or_default().insert(prim);
        }
        self.prim_to_sites.insert(prim, sites);
        true
    }
}

/// Replaces `prim`'s entries in a site → prims index and its inverse with
/// `sites`.
pub(super) fn reindex(
    site_to_prims: &mut HashMap<(LayerId, PathId), HashSet<PathId>>,
    prim_to_sites: &mut HashMap<PathId, Vec<(LayerId, PathId)>>,
    prim: PathId,
    sites: Vec<(LayerId, PathId)>,
) {
    // Most prims have no such sites, and at open no prim has any yet.
    if sites.is_empty() && prim_to_sites.is_empty() {
        return;
    }
    if prim_to_sites.get(&prim).is_some_and(|old| *old == sites) {
        return;
    }
    if let Some(old) = prim_to_sites.remove(&prim) {
        for site in old {
            if let Some(dests) = site_to_prims.get_mut(&site) {
                dests.remove(&prim);
                if dests.is_empty() {
                    site_to_prims.remove(&site);
                }
            }
        }
    }
    for &site in &sites {
        site_to_prims.entry(site).or_default().insert(prim);
    }
    if !sites.is_empty() {
        prim_to_sites.insert(prim, sites);
    }
}

/// Whether `path` is in an instance prototype's namespace, as OpenUSD's
/// `Usd_InstanceCache::IsPathInPrototype` answers: its root prim is named
/// `__Prototype_...`.
pub(super) fn in_prototype(
    paths: &crate::PathInterner,
    tokens: &crate::TokenInterner,
    path: PathId,
) -> bool {
    paths
        .resolve(path)
        .segments()
        .first()
        .is_some_and(|&name| tokens.resolve(name).starts_with("__Prototype_"))
}

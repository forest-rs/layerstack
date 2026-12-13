// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Snapshot the existing prim index in graph order. AOUSD Core §10.4
//! (strength ordering), §10.5 (variant selection), §12.3.2.1 (offsets).

use crate::{
    abi::LsList,
    document::{Document, Failure},
    navigation,
};
use layerstack::{LayerId, LayerOffset, NodeId};

#[derive(Debug)]
pub(crate) struct Origin {
    pub layer: LayerId,
    pub identifier: String,
}

#[derive(Debug)]
pub(crate) struct ArcRow {
    pub kind: &'static str,
    pub site: String,
    pub stack: Origin,
    pub layers: Vec<(Origin, LayerOffset)>,
    pub parent: Option<usize>,
    pub implied: bool,
    pub asset: Option<String>,
    pub author: Option<Origin>,
}

#[derive(Debug)]
pub(crate) struct Variants {
    pub name: String,
    pub selection: Option<String>,
    pub choices: LsList,
}

pub(crate) fn arcs(doc: &Document, path: &str) -> Result<Vec<ArcRow>, Failure> {
    let graph = navigation::prim(doc, path)?.composition_graph();
    let store = doc.store();
    let origin = |layer| Origin {
        layer,
        identifier: doc.identifier(layer).unwrap_or_default().to_owned(),
    };
    let mut arcs = Vec::with_capacity(graph.len());
    for (_, node) in graph.nodes() {
        arcs.push(ArcRow {
            kind: layerstack_bindings::arc_name(node.arc_kind()),
            site: node.site().display(store.paths(), store.tokens()),
            stack: origin(node.layer_stack()),
            layers: node
                .layer_occurrences()
                .map(|(layer, offset)| (origin(layer), offset))
                .collect(),
            parent: node.parent().map(NodeId::index),
            implied: node.is_implied(),
            asset: node
                .asset_path()
                .map(|path| store.tokens().resolve(path).to_owned()),
            author: node.authoring_layer().map(origin),
        });
    }
    Ok(arcs)
}

pub(crate) fn variants(doc: &Document, path: &str) -> Result<Vec<Variants>, Failure> {
    let prim = navigation::prim(doc, path)?;
    Ok(prim
        .variant_sets()
        .into_iter()
        .map(|(name, selection)| Variants {
            name: name.to_owned(),
            selection: selection.map(str::to_owned),
            choices: LsList(
                prim.variant_names(name)
                    .into_iter()
                    .map(|v| (v.to_owned(), String::new()))
                    .collect(),
            ),
        })
        .collect())
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Spec stacks preserve repeated occurrences and their time mappings.
//! Value explanations include only the opinions that resolution consulted.
//! AOUSD Core §10.4, §12.3 and §12.3.2.1.

use crate::{
    document::{Document, Failure},
    navigation,
    schema::{self, ResolvedSource},
};
use layerstack::{ArcKind, LayerId, LayerOffset, SpecPath, Time, ValueSource};

#[derive(Debug)]
pub(crate) struct Site {
    pub layer: LayerId,
    pub identifier: Option<String>,
    pub path: String,
    pub arc: &'static str,
    pub offset: LayerOffset,
    pub role: &'static str,
    pub detail: &'static str,
}

#[derive(Debug)]
pub(crate) struct Resolution {
    pub source: ResolvedSource,
    pub samples: Option<(f64, f64)>,
}

#[derive(Debug)]
pub(crate) struct Opinions {
    pub sites: Vec<Site>,
    pub resolution: Option<Resolution>,
}

fn site(
    doc: &Document,
    layer: LayerId,
    path: &SpecPath,
    arc: Option<ArcKind>,
    offset: LayerOffset,
) -> Site {
    let store = doc.store();
    Site {
        layer,
        identifier: doc.identifier(layer).map(str::to_owned),
        path: path.display(store.paths(), store.tokens()),
        arc: arc.map_or("", layerstack_bindings::arc_name),
        offset,
        role: "",
        detail: "",
    }
}

pub(crate) fn stack(doc: &Document, path: &str) -> Result<Opinions, Failure> {
    let sites = if path.contains('.') {
        let property = doc
            .view()
            .property(path)
            .ok_or_else(|| Failure::missing("property.not_found", path))?;
        let graph = property.prim().composition_graph();
        property
            .opinions()
            .into_iter()
            .map(|o| {
                site(
                    doc,
                    o.layer(),
                    &o.spec_path(),
                    graph.node(o.node()).map(|n| n.arc_kind()),
                    o.layer_offset(),
                )
            })
            .collect()
    } else {
        let prim = navigation::prim(doc, path)?;
        let graph = prim.composition_graph();
        prim.sources()
            .iter()
            .map(|s| {
                site(
                    doc,
                    s.key.layer,
                    &s.key.spec_path,
                    graph.node(s.key.node).map(|n| n.arc_kind()),
                    s.layer_offset,
                )
            })
            .collect()
    };
    Ok(Opinions {
        sites,
        resolution: None,
    })
}

pub(crate) fn explain(doc: &Document, path: &str, time: Time) -> Result<Opinions, Failure> {
    let why = schema::explain(doc, path, time)?;
    let source = schema::summary(why.as_ref());
    let samples = why.as_ref().and_then(|w| match w.source {
        ValueSource::TimeSamples { lower, upper, .. } => Some((lower, upper)),
        _ => None,
    });
    let sites = why
        .iter()
        .flat_map(|w| &w.opinions)
        .map(|o| {
            let (role, detail) = layerstack_bindings::opinion_role(&o.role);
            Site {
                role,
                detail,
                ..site(
                    doc,
                    o.layer(),
                    &o.spec_path(),
                    o.arc_kind(),
                    o.layer_offset(),
                )
            }
        })
        .collect();
    Ok(Opinions {
        sites,
        resolution: Some(Resolution { source, samples }),
    })
}

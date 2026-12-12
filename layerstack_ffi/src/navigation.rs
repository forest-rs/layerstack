// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Navigation snapshots retain paths, never references into a live stage.

use layerstack::{Prim, TargetPath};
use layerstack_schemas::Scene;

use crate::{
    document::{Document, Failure},
    numeric::{Components, Numeric, parse_type},
};

type Entries = Vec<(String, String)>;

pub(crate) fn prim_entries<'a>(
    doc: &'a Document,
    prims: impl IntoIterator<Item = Prim<'a>>,
) -> Entries {
    let store = doc.store();
    prims
        .into_iter()
        .map(|prim| {
            (
                store.paths().display(prim.path(), store.tokens()),
                prim.type_name().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

// AOUSD Core §11 (population), §13.3.1 (typed schemas). Test the
// effective type after traversal so a nonmatching parent never prunes a mesh.
pub(crate) fn of_type(doc: &Document, schema: &str) -> Entries {
    let scene = Scene::new(doc.stage().stage(), doc.store());
    prim_entries(
        doc,
        doc.view()
            .traverse()
            .filter(|prim| scene.is_a(prim.path(), schema)),
    )
}

// UsdPrim::GetChildren and GetAllChildren both use composed sibling order.
pub(crate) fn children(doc: &Document, path: &str, all: bool) -> Result<Entries, Failure> {
    let prim = doc
        .view()
        .prim(path)
        .ok_or_else(|| Failure::missing("prim.not_found", path))?;
    Ok(prim_entries(
        doc,
        layerstack_bindings::child_prims(prim, all),
    ))
}

fn targets(doc: &Document, paths: Vec<TargetPath>) -> Entries {
    let store = doc.store();
    paths
        .into_iter()
        .map(|path| (path.display(store.paths(), store.tokens()), String::new()))
        .collect()
}

pub(crate) fn connections(doc: &Document, path: &str) -> Result<Entries, Failure> {
    let attr = doc
        .view()
        .attribute(path)
        .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
    Ok(layerstack_bindings::connection_paths(attr, doc.store())
        .map(|path| (path, String::new()))
        .collect())
}

pub(crate) fn forwarded_targets(doc: &Document, path: &str) -> Result<Entries, Failure> {
    let rel = doc
        .view()
        .relationship(path)
        .ok_or_else(|| Failure::missing("relationship.not_found", path))?;
    Ok(targets(doc, rel.forwarded_targets()))
}

// AOUSD Core §12.3.2. The composed attribute already applies layer offsets.
pub(crate) fn sample_times(doc: &Document, path: &str) -> Result<Numeric, Failure> {
    let attr = doc
        .view()
        .attribute(path)
        .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
    Numeric::from_components(
        parse_type("double[]")?,
        Components::F64(&attr.sample_times()),
    )
}

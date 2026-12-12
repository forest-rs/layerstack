// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Primvar metadata and sampled values. The declaring prim may be an ancestor.

use crate::{
    document::{Document, FAILED, Failure},
    numeric::{Numeric, parse_type},
};
use layerstack::Time;
use layerstack_schemas::{PrimEdit, PrimView, Scene, SchemaEdit, primvar::Primvar};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct Row {
    pub prim: String,
    pub name: String,
    pub type_name: String,
    pub interpolation: String,
    pub element_size: i32,
    pub unauthored_values_index: i32,
    pub indexed: bool,
    pub id_target: bool,
    pub varying: bool,
}

fn prim<'a>(doc: &'a Document, path: &str) -> Result<PrimView<'a>, Failure> {
    let id = doc
        .view()
        .prim(path)
        .ok_or_else(|| Failure::missing("prim.not_found", path))?
        .path();
    Ok(PrimView::new(
        Scene::new(doc.stage().stage(), doc.store()),
        id,
    ))
}

// UsdGeomPrimvarsAPI::FindPrimvarsWithInheritance and
// FindPrimvarWithInheritance differ for an unauthored local declaration.
// Keep the schema engine's separate list and lookup operations.
pub(crate) fn rows(
    doc: &Document,
    path: &str,
    name: Option<&str>,
    inherited: bool,
) -> Result<Vec<Row>, Failure> {
    let prim = prim(doc, path)?;
    let vars = match (name, inherited) {
        (None, false) => prim.primvars(),
        (None, true) => prim.primvars_with_inheritance(),
        (Some(name), true) => prim
            .find_primvar_with_inheritance(name)
            .into_iter()
            .collect(),
        (Some(name), false) => Primvar::new(&prim.scene(), prim.path(), name)
            .into_iter()
            .collect(),
    };
    let store = doc.store();
    Ok(vars
        .iter()
        .map(|var| {
            let property = var.property();
            Row {
                prim: store.paths().display(property.prim_path(), store.tokens()),
                name: var.name().into(),
                type_name: doc
                    .view()
                    .attribute(property)
                    .and_then(layerstack::Attribute::type_name)
                    .unwrap_or_default()
                    .into(),
                interpolation: var.interpolation().into(),
                element_size: var.element_size(),
                unauthored_values_index: var.unauthored_values_index(),
                indexed: var.is_indexed(),
                id_target: var.is_id_target(),
                varying: var.might_be_time_varying(),
            }
        })
        .collect())
}

// AOUSD Core §12.3 (time resolution). Leave indexing, elementSize and
// placeholder handling to UsdGeomPrimvar::ComputeFlattened's counterpart.
pub(crate) fn flattened(
    doc: &Document,
    path: &str,
    name: &str,
    time: Time,
) -> Result<Numeric, Failure> {
    let prim = prim(doc, path)?;
    let var = Primvar::new(&prim.scene(), prim.path(), name)
        .ok_or_else(|| Failure::missing("primvar.not_found", name))?;
    let ty = doc
        .view()
        .attribute(var.property())
        .and_then(layerstack::Attribute::type_name)
        .ok_or_else(|| Failure::unsupported("primvar has no declared type"))?;
    let ty = parse_type(ty)?;
    let value = var
        .compute_flattened(time)
        .map_err(|e| Failure::new(FAILED, e.code(), e.display(doc.store()).to_string()))?
        .ok_or_else(|| Failure::missing("value.not_found", name))?;
    Numeric::snapshot(ty, value)
}

/// A default and its complete interpolation and indexing declaration.
#[derive(Debug)]
pub(crate) struct Write {
    pub name: String,
    pub value: Numeric,
    pub interpolation: String,
    pub element_size: i32,
    pub indices: Option<Arc<Vec<i32>>>,
}

impl Write {
    // AOUSD Core §7.6.4. The schema group also blocks an earlier array's
    // index sidecar when switching to nonindexed data.
    pub(crate) fn author(&self, edit: &mut SchemaEdit<'_>, prim: &PrimEdit) -> Result<(), Failure> {
        let ty = self.value.property_type.clone();
        let value = self.value.value.clone();
        match &self.indices {
            Some(indices) => prim.create_indexed_primvar_shared(
                edit,
                &self.name,
                ty,
                value,
                Arc::clone(indices),
                &self.interpolation,
                self.element_size,
            ),
            None => prim.create_nonindexed_primvar(
                edit,
                &self.name,
                ty,
                value,
                &self.interpolation,
                self.element_size,
            ),
        }
        .map(|_| ())
        .map_err(|e| Failure::new(crate::document::INVALID_ARGUMENT, e.code(), e.to_string()))
    }
}

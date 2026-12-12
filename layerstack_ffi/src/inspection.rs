// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Composed scene reads. One batch observes one stage revision.

use layerstack::{ChangeCursor, LiveStage, Time};
use layerstack_schemas::{
    BindingCache, BindingOptions, MaterialPurpose, Scene, XformCache,
    bounds::{BoundsCache, BoundsOptions},
};

use crate::{
    abi::StageState,
    document::{Document, FAILED, Failure},
};

pub(crate) const TRANSFORM: u32 = 1;
pub(crate) const BOUNDS: u32 = 2;
pub(crate) const MATERIAL: u32 = 4;
pub(crate) const TRAVERSE: u32 = 8;
pub(crate) const REPORT_BOUNDS_ERRORS: u32 = 16;

/// Retain geometry across batches, as the Wasm adapter does. A binding cache
/// lives for one batch because forwarded relationships may cross subtrees.
#[derive(Debug)]
pub(crate) struct Geometry {
    cursor: ChangeCursor,
    transforms: XformCache,
    bounds: BoundsCache,
}

impl Geometry {
    fn new(live: &mut LiveStage) -> Self {
        Self {
            cursor: live.change_cursor(),
            transforms: XformCache::new(Time::Default),
            bounds: BoundsCache::new(Time::Default, BoundsOptions::default()),
        }
    }

    fn sync(&mut self, doc: &Document, time: Time) {
        let scene = Scene::new(doc.stage().stage(), doc.store());
        match doc.stage().changes_since(&mut self.cursor) {
            Ok(batches) => {
                for changes in batches {
                    self.transforms.apply_changes(&scene, changes);
                    self.bounds.apply_changes(&scene, changes);
                }
            }
            Err(_) => {
                self.transforms.clear();
                self.bounds.clear();
            }
        }
        self.transforms.set_time(time);
        self.bounds.set_time(time);
    }
}

#[derive(Debug)]
pub(crate) struct Row {
    pub(crate) path: String,
    pub(crate) type_name: String,
    pub(crate) is_mesh: bool,
    pub(crate) transform: Option<[[f64; 4]; 4]>,
    pub(crate) bounds: Result<Option<[[f64; 3]; 2]>, Box<Failure>>,
    pub(crate) binding: Option<Material>,
}

#[derive(Debug)]
pub(crate) struct Material {
    pub(crate) target: String,
    pub(crate) relationship: String,
    pub(crate) resolved: bool,
}

// AOUSD Core §6.3 (row vectors), §12.3 (time), §13.3.1 (typed schemas).
// OpenUSD UsdGeomBBoxCache::ComputeWorldBound and
// UsdShadeMaterialBindingAPI::ComputeBoundMaterials.
pub(crate) fn inspect(
    state: &mut StageState,
    paths: &[&str],
    flags: u32,
    time: Time,
    purpose: &str,
) -> Result<Vec<Row>, Failure> {
    if flags & !(TRANSFORM | BOUNDS | MATERIAL | TRAVERSE | REPORT_BOUNDS_ERRORS) != 0
        || (flags & REPORT_BOUNDS_ERRORS != 0 && flags & BOUNDS == 0)
        || (flags & TRAVERSE != 0 && !paths.is_empty())
    {
        return Err(Failure::argument(
            "invalid inspection flags or traversal paths",
        ));
    }
    let doc = &mut state.document;
    let mut geometry = if flags & (TRANSFORM | BOUNDS) != 0 {
        let cache = state
            .geometry
            .get_or_insert_with(|| Box::new(Geometry::new(doc.parts_mut().1)));
        cache.sync(doc, time);
        Some(cache)
    } else {
        None
    };
    let store = doc.store();
    let scene = Scene::new(doc.stage().stage(), store);
    let view = doc.view();
    let mut materials = (flags & MATERIAL != 0).then(|| {
        BindingCache::new(
            MaterialPurpose::from_token(purpose),
            BindingOptions::default(),
        )
    });
    let mut read = |prim: layerstack::Prim<'_>| {
        let id = prim.path();
        let path = store.paths().display(id, store.tokens());
        let mut row = Row {
            path,
            type_name: prim.type_name().unwrap_or_default().to_owned(),
            is_mesh: scene.is_a(id, "Mesh"),
            transform: None,
            bounds: Ok(None),
            binding: None,
        };
        if let Some(cache) = geometry.as_mut() {
            if flags & TRANSFORM != 0 {
                row.transform = Some(
                    cache
                        .transforms
                        .local_to_world(&scene, id)
                        .ok_or_else(|| Failure::missing("prim.not_found", &row.path))?,
                );
            }
            if flags & BOUNDS != 0 {
                row.bounds = match cache.bounds.world_bound(&scene, id) {
                    Ok(bound) => {
                        let range = bound.aligned_range();
                        Ok((!range.is_empty()).then_some([range.min, range.max]))
                    }
                    Err(error) => {
                        let message = error.display(store).to_string();
                        if flags & REPORT_BOUNDS_ERRORS == 0 {
                            return Err(Failure::new(FAILED, "bounds.failed", message));
                        }
                        Err(Box::new(Failure::new(FAILED, error.code(), message)))
                    }
                };
            }
        }
        if let Some(cache) = materials.as_mut() {
            let found = cache.compute_bound_material(&scene, id);
            row.binding = found.binding.map(|binding| Material {
                target: store.paths().display(binding.target, store.tokens()),
                relationship: binding.relationship.display(store.paths(), store.tokens()),
                resolved: found.material.is_some(),
            });
        }
        Ok(row)
    };
    if flags & TRAVERSE != 0 {
        view.traverse().map(read).collect()
    } else {
        paths
            .iter()
            .map(|&path| {
                let prim = view
                    .prim(path)
                    .ok_or_else(|| Failure::missing("prim.not_found", path))?;
                read(prim)
            })
            .collect()
    }
}

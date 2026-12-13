// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Retained skeletal evaluation. AOUSD Core §6.3 (row vectors), §12.3
//! (stage time). `UsdSkelSkinningQuery` and `UsdSkelBlendShapeQuery` apply
//! shape offsets in geometry space before the skeleton palette.

use crate::{
    abi::StageState,
    document::{Document, FAILED, Failure},
    navigation,
    numeric::{self, Numeric},
};
use layerstack::{ChangeCursor, LiveStage, PathId, Time, TypedArray, Value};
use layerstack_schemas::{
    Scene,
    skel::{
        BlendShapeCache, BlendShapeQuery, InfluenceInterpolation, SkelCache, SkelError,
        SkinningMethod, SkinningQuery,
    },
    usd_skel::Skeleton,
    value,
};

#[derive(Debug)]
pub(crate) struct Rig {
    cursor: ChangeCursor,
    skin: SkelCache,
    shapes: BlendShapeCache,
}

impl Rig {
    fn new(live: &mut LiveStage) -> Self {
        Self {
            cursor: live.change_cursor(),
            skin: SkelCache::new(Time::Default),
            shapes: BlendShapeCache::new(Time::Default),
        }
    }
    fn sync(&mut self, doc: &Document, scene: &Scene<'_>, time: Time) {
        match doc.stage().changes_since(&mut self.cursor) {
            Ok(batches) => {
                for changes in batches {
                    self.skin.apply_changes(scene, changes);
                    self.shapes.apply_changes(scene, changes);
                }
            }
            Err(_) => {
                self.skin.clear();
                self.shapes.clear();
            }
        }
        self.skin.set_time(time);
        self.shapes.set_time(time);
    }
}

fn error(doc: &Document, err: &SkelError) -> Failure {
    Failure::new(
        FAILED,
        err.diagnostic_code(),
        err.display(doc.store()).to_string(),
    )
}

fn unbound(path: &str) -> Failure {
    Failure::missing("skel.unbound", path)
}

pub(crate) fn joints(doc: &Document, path: &str) -> Result<Vec<(String, String)>, Failure> {
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let id = navigation::prim(doc, path)?.path();
    let query = Skeleton::get(&scene, id)
        .ok_or_else(|| Failure::argument("expected a Skeleton"))?
        .query()
        .map_err(|e| error(doc, &e))?;
    let names = query.joints();
    Ok(names
        .iter()
        .zip(query.topology().parents())
        .map(|(joint, parent)| {
            (
                joint.clone(),
                parent.map(|i| names[i].clone()).unwrap_or_default(),
            )
        })
        .collect())
}

pub(crate) fn shapes(doc: &Document, path: &str) -> Result<Vec<(String, String)>, Failure> {
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let id = navigation::prim(doc, path)?.path();
    let Some(query) = BlendShapeQuery::new(&scene, id).map_err(|e| error(doc, &e))? else {
        return Ok(Vec::new());
    };
    Ok(query
        .names()
        .iter()
        .zip(query.targets())
        .map(|(name, id)| (name.clone(), display(doc, *id)))
        .collect())
}

fn display(doc: &Document, id: PathId) -> String {
    doc.store().paths().display(id, doc.store().tokens())
}

#[derive(Debug)]
pub(crate) struct Binding {
    pub skeleton: String,
    pub animation: String,
    pub method: &'static str,
    pub interpolation: &'static str,
    pub element_size: usize,
}

pub(crate) fn binding(doc: &Document, path: &str) -> Result<Binding, Failure> {
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let id = navigation::prim(doc, path)?.path();
    let q = SkinningQuery::new(&scene, id)
        .map_err(|e| error(doc, &e))?
        .ok_or_else(|| unbound(path))?;
    let skeleton = q.skeleton_query();
    Ok(Binding {
        skeleton: display(doc, skeleton.skeleton_path()),
        animation: skeleton
            .animation_path()
            .map(|id| display(doc, id))
            .unwrap_or_default(),
        method: match q.skinning_method().map_err(|e| error(doc, &e))? {
            SkinningMethod::ClassicLinear => "classicLinear",
            SkinningMethod::DualQuaternion => "dualQuaternion",
        },
        interpolation: match q.interpolation() {
            InfluenceInterpolation::Constant => "constant",
            InfluenceInterpolation::Vertex => "vertex",
        },
        element_size: q.element_size(),
    })
}

pub(crate) fn tokens(
    doc: &Document,
    path: &str,
    time: Time,
) -> Result<Vec<(String, String)>, Failure> {
    let attr = doc
        .view()
        .attribute(path)
        .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
    if attr.type_name() != Some("token[]") {
        return Err(Failure::argument("expected a token[] attribute"));
    }
    let resolved = attr
        .get(time)
        .ok_or_else(|| Failure::missing("value.not_found", path))?;
    let decode =
        |e: &layerstack::ArrayReadError| Failure::new(FAILED, "value.decode", e.to_string());
    let text = |id| (doc.store().tokens().resolve(id).to_owned(), String::new());
    match resolved.value.try_materialize().map_err(decode)? {
        Value::TypedArray(array) => {
            if let TypedArray::Token(ids) = array.try_materialize().map_err(decode)? {
                return Ok(ids.iter().copied().map(text).collect());
            }
        }
        Value::Array(items) => {
            return items
                .iter()
                .map(|v| match v {
                    Value::Token(id) => Ok(text(*id)),
                    _ => Err(Failure::argument("invalid token element")),
                })
                .collect();
        }
        _ => {}
    }
    Err(Failure::argument("invalid token array"))
}

pub(crate) fn sample(
    state: &mut StageState,
    path: &str,
    time: Time,
    field: u32,
) -> Result<Numeric, Failure> {
    let doc = &mut state.document;
    let id = navigation::prim(doc, path)?.path();
    let rig = state
        .rig
        .get_or_insert_with(|| Box::new(Rig::new(doc.parts_mut().1)));
    let scene = Scene::new(doc.stage().stage(), doc.store());
    rig.sync(doc, &scene, time);
    let tokens = doc.store().tokens();
    let fail = |e| error(doc, &e);
    let missing = || unbound(path);
    let (ty, data) = match field {
        0..=3 => {
            let normal = field % 2 == 1;
            let attr = if normal { "normals" } else { "points" };
            let result = match field {
                0 => rig.skin.deformed_points(&scene, id),
                1 => rig.skin.deformed_normals(&scene, id),
                2 => rig.shapes.deformed_points(&scene, id),
                _ => rig.shapes.deformed_normals(&scene, id),
            }
            .map_err(fail)?;
            let Some(values) = result else {
                if field >= 2 {
                    return numeric::read(doc, &format!("{path}.{attr}"), time);
                }
                return Err(missing());
            };
            (
                if normal { "normal3f[]" } else { "point3f[]" },
                value::write_float3_array(values, tokens),
            )
        }
        4 => {
            let inputs = rig
                .shapes
                .inputs(&scene, id)
                .map_err(fail)?
                .ok_or_else(missing)?;
            (
                "float[]",
                value::write_float_array(inputs.weights(), tokens),
            )
        }
        5..=8 => {
            let inputs = rig
                .skin
                .deformation_inputs(&scene, id)
                .map_err(fail)?
                .ok_or_else(missing)?;
            let binding = inputs.binding();
            match field {
                5 => (
                    "matrix4d[]",
                    value::write_matrix4d_array(inputs.skinning_transforms(), tokens),
                ),
                6 => (
                    "matrix4d",
                    value::write_matrix4d(*binding.geom_bind_transform(), tokens),
                ),
                7 => (
                    "int[]",
                    value::write_int_array(binding.influences().indices, tokens),
                ),
                _ => (
                    "float[]",
                    value::write_float_array(binding.influences().weights, tokens),
                ),
            }
        }
        9..=11 => {
            let q = Skeleton::get(&scene, id)
                .ok_or_else(|| Failure::argument("expected a Skeleton"))?
                .query()
                .map_err(fail)?;
            let matrices = match field {
                9 => q.local_transforms(time),
                10 => q.skeleton_transforms(time),
                _ => q.rest_transforms(),
            }
            .map_err(fail)?;
            ("matrix4d[]", value::write_matrix4d_array(&matrices, tokens))
        }
        _ => return Err(Failure::argument("unknown deformation field")),
    };
    Numeric::snapshot(numeric::parse_type(ty)?, data)
}

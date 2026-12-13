// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Point instancer sampling. All arrays in one snapshot share a single stage
//! revision and one mask decision. OpenUSD `UsdGeomPointInstancer`, AOUSD Core §12.3.

use crate::{
    document::{Document, FAILED, Failure, INVALID_ARGUMENT},
    navigation,
};
use layerstack::Time;
use layerstack_schemas::{
    Scene,
    point_instancer::{InstanceTransformOptions, PointInstancerError},
    usd_geom::PointInstancer,
};

#[derive(Debug)]
pub(crate) struct Transforms {
    pub matrices: Vec<[[f64; 4]; 4]>,
    pub ids: Vec<i64>,
    pub indices: Vec<u32>,
    pub prototype_indices: Vec<u32>,
}

fn instancer<'a>(doc: &'a Document, path: &str) -> Result<PointInstancer<'a>, Failure> {
    let prim = navigation::prim(doc, path)?;
    PointInstancer::get(&Scene::new(doc.stage().stage(), doc.store()), prim.path())
        .ok_or_else(|| Failure::new(INVALID_ARGUMENT, "instancer.not_instancer", path))
}

fn failure(doc: &Document, path: &str, error: &PointInstancerError) -> Failure {
    Failure::new(
        FAILED,
        error.code(),
        format!("{path}: {}", error.display(doc.store())),
    )
}

pub(crate) fn mask(doc: &Document, path: &str, time: Time) -> Result<Vec<u8>, Failure> {
    let mask = instancer(doc, path)?
        .try_compute_mask(time)
        .map_err(|e| failure(doc, path, &e))?;
    Ok(mask.into_iter().map(u8::from).collect())
}

type Paths = Vec<(String, String)>;

pub(crate) fn sample(
    doc: &Document,
    path: &str,
    time: Time,
    base_time: Time,
    flags: u32,
) -> Result<(Paths, Transforms), Failure> {
    if flags & !3 != 0 {
        return Err(Failure::argument("unknown point instancer option"));
    }
    let instancer = instancer(doc, path)?;
    let options = InstanceTransformOptions {
        include_prototype_transform: flags & 1 == 0,
        apply_mask: flags & 2 == 0,
    };
    let instances = instancer
        .prepare_instance_transforms(time, base_time, options)
        .map_err(|e| failure(doc, path, &e))?;
    let count = instances.len();
    let mut out = Transforms {
        matrices: Vec::with_capacity(count),
        ids: Vec::with_capacity(count),
        indices: Vec::with_capacity(count),
        prototype_indices: Vec::with_capacity(count),
    };
    let index =
        |i| u32::try_from(i).map_err(|_| Failure::unsupported("instance index exceeds 32 bits"));
    for instance in instances.iter() {
        out.matrices.push(instance.matrix);
        out.ids.push(instance.id);
        out.indices.push(index(instance.index)?);
        out.prototype_indices.push(index(instance.prototype_index)?);
    }
    Ok((navigation::targets(doc, instancer.prototypes()), out))
}

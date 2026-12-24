// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::{format, string::String, sync::Arc, vec::Vec};
use layerstack::{PathId, Time};
use layerstack_schemas::{
    Scene,
    subset::MeshTopology,
    usd_geom::{GprimOrientation, Mesh, MeshSubdivisionScheme},
};

const INPUTS: &[&str] = &[
    "points",
    "faceVertexCounts",
    "faceVertexIndices",
    "holeIndices",
    "orientation",
    "subdivisionScheme",
];

pub(crate) enum ReadError {
    Selection(&'static str),
    Unsupported(&'static str),
    Animated(String),
    Invalid(String),
}

/// Shared USD buffers. Only validated counts and indices reach the loop iterator.
pub(crate) struct Polygon {
    pub(crate) topology: MeshTopology,
    pub(crate) points: Arc<Vec<[f32; 3]>>,
}

impl Polygon {
    pub(crate) fn read<'a>(
        scene: &Scene<'a>,
        path: PathId,
        extra: &[&str],
    ) -> Result<(Mesh<'a>, Self), ReadError> {
        let selection = || ReadError::Selection("select an active, loaded UsdGeomMesh");
        let prim = scene
            .stage()
            .prim(path, scene.store())
            .filter(|prim| prim.is_active() && prim.is_loaded())
            .ok_or_else(selection)?;
        if prim.is_instance_proxy() {
            return Err(ReadError::Unsupported(
                "select the source mesh instead of an instance proxy",
            ));
        }
        let mesh = Mesh::get(scene, path).ok_or_else(selection)?;
        for &name in INPUTS.iter().chain(extra) {
            if prim
                .attribute(name)
                .is_some_and(|attr| attr.value_source_might_be_time_varying())
            {
                return Err(ReadError::Animated(format!(
                    "{name} has a time-varying value source"
                )));
            }
        }
        let topology = mesh.topology(Time::Default);
        if topology.subdivision_scheme != MeshSubdivisionScheme::None {
            return Err(ReadError::Unsupported(
                "expected subdivisionScheme = \"none\"",
            ));
        }
        if let GprimOrientation::Other(orientation) = &topology.orientation {
            return Err(ReadError::Invalid(format!(
                "unknown mesh orientation {orientation}"
            )));
        }
        topology
            .validation
            .as_ref()
            .map_err(|e| ReadError::Invalid(format!("{}", e.display(scene.store()))))?;
        let points = mesh
            .try_points(Time::Default)
            .map_err(|e| ReadError::Invalid(format!("points: {e}")))?
            .unwrap_or_default();
        if points.is_empty() || topology.face_vertex_counts.is_empty() {
            return Err(ReadError::Invalid("mesh has no polygon geometry".into()));
        }
        if points
            .iter()
            .flatten()
            .any(|coordinate| !coordinate.is_finite())
        {
            return Err(ReadError::Invalid(
                "points must contain finite coordinates".into(),
            ));
        }
        Ok((mesh, Self { topology, points }))
    }

    pub(crate) fn faces(&self) -> impl ExactSizeIterator<Item = &[i32]> {
        let mut indices = self.topology.face_vertex_indices.as_slice();
        self.topology.face_vertex_counts.iter().map(move |&count| {
            let (face, rest) = indices.split_at(count as usize);
            indices = rest;
            face
        })
    }
}

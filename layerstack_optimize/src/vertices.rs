// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::vec::Vec;
use core::fmt;
use layerstack::{ArrayReadError, PathId, Time};
use layerstack_schemas::{Scene, usd_geom::Mesh};

/// Number of authored mesh points at the requested evaluation time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeshVertexCount {
    /// The composed mesh occurrence.
    pub prim: PathId,
    /// Length of the composed `points` array.
    pub vertices: usize,
}

/// A mesh whose retained points array could not be read.
#[derive(Clone, Debug)]
pub struct VertexCountError {
    /// Mesh whose points failed to decode.
    pub prim: PathId,
    /// Error from reading the points array.
    pub source: ArrayReadError,
}

impl fmt::Display for VertexCountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "points: {}", self.source)
    }
}

impl core::error::Error for VertexCountError {}

/// Count vertices for the active, defined, loaded meshes under `root`, in
/// stage traversal order. The root itself is included if it is a mesh.
/// Each native instance occurrence contributes separately. An absent or
/// blocked points value contributes zero. Counts refer to the composed
/// control points, including unused points, before tessellation.
///
/// AOUSD Core §11.3.1 and §11.3.3 (population and scene-graph instancing),
/// §12.3 (value resolution), and OpenUSD `UsdGeomPointBased::GetPointsAttr`.
///
/// # Errors
///
/// Returns the first failure decoding a retained array.
pub fn count_vertices(
    scene: &Scene<'_>,
    root: PathId,
    time: Time,
) -> Result<Vec<MeshVertexCount>, VertexCountError> {
    let stage = scene.stage();
    let store = scene.store();
    stage
        .traverse(root)
        .filter(|&path| {
            stage
                .prim(path, store)
                .is_some_and(|prim| prim.is_loaded() && prim.is_defined() && !prim.is_abstract())
        })
        .filter_map(|path| Mesh::get(scene, path).map(|mesh| (path, mesh)))
        .map(|(prim, mesh)| {
            let points = mesh
                .try_points(time)
                .map_err(|source| VertexCountError { prim, source })?;
            Ok(MeshVertexCount {
                prim,
                vertices: points.map_or(0, |points| points.len()),
            })
        })
        .collect()
}

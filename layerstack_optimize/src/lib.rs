// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Geometry analysis and explicit layer edits on composed USD stages.
//!
//! The host selects the prims and destination, applies the transaction and
//! controls persistence. Analysis operates on the populated stage.
//!
//! Use [`prepare_weld`] to merge points or [`prepare_split_components`] to
//! separate meshes along disconnected edges. Both return a [`PreparedMeshEdit`]
//! with before and after counts. For smoothing without topology edits use
//! [`prepare_normals`].

#![no_std]

extern crate alloc;

mod edit;
mod extents;
mod normals;
mod polygon;
mod reshape;
mod vertices;

pub use extents::{ExtentError, ExtentIssue, MeshExtent, PreparedExtents, prepare_extents};

pub use normals::{
    MeshNormals, NormalError, NormalIssue, NormalOptions, NormalTimings, NormalWeighting,
    PreparedNormals, prepare_normals,
};
pub use reshape::{
    MeshEditError, MeshEditIssue, MeshOutput, PreparedMeshEdit, prepare_split_components,
    prepare_weld,
};
pub use vertices::{MeshVertexCount, VertexCountError, count_vertices};

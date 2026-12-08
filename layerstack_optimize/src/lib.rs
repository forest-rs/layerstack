// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Geometry operations on composed USD stages that prepare explicit layer edits.
//!
//! The host selects the prims and destination, applies the transaction and
//! controls persistence. Normal generation leaves points and topology alone.

#![no_std]

extern crate alloc;

mod normals;

pub use normals::{
    MeshNormals, NormalError, NormalIssue, NormalOptions, NormalTimings, NormalWeighting,
    PreparedNormals, prepare_normals,
};

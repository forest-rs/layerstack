// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(unsafe_code, reason = "C inputs and borrowed views into an owned mesh")]

use crate::{
    abi::{LsError, LsStage, LsString, LsTime, handle, input_slice, locked, output, owned},
    document::{self, INVALID_ARGUMENT, MeshSnapshot, NOT_FOUND, OK},
};
use std::ptr;

/// An owned mesh snapshot, opaque to C callers.
#[derive(Debug)]
pub struct LsMesh(MeshSnapshot);

/// Buffer views borrowed from an owned mesh.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsMeshView {
    /// Packed positions, three floats per vertex.
    pub positions: *const f32,
    /// Packed normals, three floats per vertex.
    pub normals: *const f32,
    /// Packed `st`, two floats per vertex, or null.
    pub st: *const f32,
    /// Number of packed vertices.
    pub vertex_count: usize,
    /// Three indices per triangle.
    pub indices: *const u32,
    /// Number of indices.
    pub index_count: usize,
    /// Authored face number per triangle.
    pub triangle_faces: *const u32,
}

/// Builds an owned renderer-ready mesh snapshot.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_read_mesh(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsMesh,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { ls_stage_read_mesh_with_uv_sets(stage, path, time, ptr::null(), 0, out, error) }
}

/// Packs additional named texture coordinates alongside the default channels.
/// The requested sets participate in vertex splitting.
///
/// # Safety
/// Follow `include/layerstack.h`. Supply `count` readable string descriptors.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_read_mesh_with_uv_sets(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    names: *const LsString,
    count: usize,
    out: *mut *mut LsMesh,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let names = input_slice(names, count)?
                .iter()
                .map(|name| name.text().map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()?;
            locked(handle(stage)?, |doc| {
                document::mesh(doc, path.text()?, time.read()?, &names).map(LsMesh)
            })
        })
    }
}

/// Borrows packed mesh data. The views remain valid until the mesh is freed.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_view(mesh: *const LsMesh, out: *mut LsMeshView) -> u32 {
    let Some(mesh) = (unsafe { mesh.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let buffers = &mesh.0.buffers;
    let view = LsMeshView {
        positions: buffers.positions.as_ptr().cast(),
        normals: buffers.normals.as_ptr().cast(),
        st: buffers
            .st
            .as_ref()
            .map_or(ptr::null(), |st| st.as_ptr().cast()),
        vertex_count: buffers.positions.len(),
        indices: buffers.indices.as_ptr(),
        index_count: buffers.indices.len(),
        triangle_faces: buffers.triangle_faces.as_ptr(),
    };
    unsafe { output(out, view) }.map_or_else(|error| error.status, |()| OK)
}

/// Additional channels, aligned with the vertices in [`LsMeshView`].
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsMeshChannels {
    /// Source USD point per packed vertex.
    pub vertex_points: *const u32,
    /// Linear display color, three floats per vertex or null.
    pub colors: *const f32,
    /// Additional UV sets, excluding `st`.
    pub uv_set_count: usize,
    /// Draw ranges, including the trailing unassigned range.
    pub range_count: usize,
}

/// A texture coordinate channel borrowed from a mesh.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsMeshUvSet {
    /// Primvar name without the `primvars:` prefix.
    pub name: LsString,
    /// Two floats per packed vertex.
    pub values: *const f32,
}

/// One contiguous run of triangle indices.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsMeshRange {
    /// Material binding subset path, empty for faces in no subset.
    pub subset_path: LsString,
    /// Offset in the index buffer.
    pub first: u32,
    /// Number of indices.
    pub count: u32,
}

/// Borrows the source point map, colors and channel counts.
///
/// # Safety
/// Follow `include/layerstack.h` and keep the mesh alive while reading the view.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_channels(mesh: *const LsMesh, out: *mut LsMeshChannels) -> u32 {
    let Some(mesh) = (unsafe { mesh.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let buffers = &mesh.0.buffers;
    let view = LsMeshChannels {
        vertex_points: mesh.0.vertex_points.as_ptr(),
        colors: buffers
            .colors
            .as_ref()
            .map_or(ptr::null(), |v| v.as_ptr().cast()),
        uv_set_count: buffers.uv_sets.len(),
        range_count: buffers.ranges.len(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Borrows one additional UV set, or returns `LS_NOT_FOUND` past the end.
///
/// # Safety
/// Follow `include/layerstack.h` and keep the mesh alive while reading the view.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_uv_set(
    mesh: *const LsMesh,
    index: usize,
    out: *mut LsMeshUvSet,
) -> u32 {
    let Some(mesh) = (unsafe { mesh.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(set) = mesh.0.buffers.uv_sets.get(index) else {
        return NOT_FOUND;
    };
    let view = LsMeshUvSet {
        name: LsString::view(set.name.as_bytes()),
        values: set.values.as_ptr().cast(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Borrows one draw range, or returns `LS_NOT_FOUND` past the end.
///
/// # Safety
/// Follow `include/layerstack.h` and keep the mesh alive while reading the view.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_range(
    mesh: *const LsMesh,
    index: usize,
    out: *mut LsMeshRange,
) -> u32 {
    let Some(mesh) = (unsafe { mesh.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(range) = mesh.0.buffers.ranges.get(index) else {
        return NOT_FOUND;
    };
    let subset = range
        .subset
        .and_then(|id| mesh.0.subset_paths.get(id as usize));
    let view = LsMeshRange {
        subset_path: LsString::view(subset.map_or(&[], |p| p.as_bytes())),
        first: range.first,
        count: range.count,
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Frees an owned mesh handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_free(value: *mut LsMesh) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

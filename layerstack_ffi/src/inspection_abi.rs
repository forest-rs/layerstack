// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "C inputs and borrowed snapshot views at the ABI boundary"
)]

use layerstack_schemas::Scene;
use std::ptr;

use crate::{
    abi::{
        LsError, LsStage, LsString, LsTime, call, handle, input_slice, locked, locked_state,
        output, owned,
    },
    document::{Failure, NOT_FOUND, OK},
    inspection::{self, Row},
};

/// An owned, immutable snapshot of a batch of prim reads.
#[derive(Debug)]
pub struct LsInspection(Vec<Row>);

/// One row borrowed from an inspection. All pointers expire with its owner.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsPrimView {
    /// Composed stage path.
    pub path: LsString,
    /// Authored type before schema fallback.
    pub type_name: LsString,
    /// Winning material binding relationship, empty when unbound.
    pub relationship: LsString,
    /// Binding target even if it does not resolve to a Material.
    pub target: LsString,
    /// Sixteen doubles in row-major order or null when not requested.
    pub world_transform: *const f64,
    /// Aligned min xyz then max xyz, null for an empty, failed or unrequested bound.
    pub world_bounds: *const f64,
    /// Whether the composed schema is a Mesh.
    pub is_mesh: u32,
    /// Whether the binding target is a Material.
    pub resolved: u32,
}

/// Returns whether a prim inherits a typed schema, including schema fallbacks.
///
/// # Safety
/// The caller must follow the pointer and lifetime rules in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_prim_is_a(
    stage: *const LsStage,
    path: LsString,
    schema: LsString,
    out: *mut u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            output(out, 0)?;
            let path = path.text()?;
            let schema = schema.text()?;
            locked(handle(stage)?, |doc| {
                let prim = doc
                    .view()
                    .prim(path)
                    .ok_or_else(|| Failure::missing("prim.not_found", path))?;
                let scene = Scene::new(doc.stage().stage(), doc.store());
                output(out, u32::from(scene.is_a(prim.path(), schema)))
            })
        })
    }
}

/// Reads selected prim data together. Returns an owned snapshot, or null on failure.
///
/// # Safety
/// The caller must follow `include/layerstack.h`. The path array and all
/// strings must remain readable throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_inspect(
    stage: *const LsStage,
    paths: *const LsString,
    count: usize,
    flags: u32,
    time: LsTime,
    purpose: LsString,
    out: *mut *mut LsInspection,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let paths = input_slice(paths, count)?
                .iter()
                .map(|path| path.text())
                .collect::<Result<Vec<_>, _>>()?;
            let purpose = purpose.text()?;
            let time = time.read()?;
            locked_state(handle(stage)?, |state| {
                inspection::inspect(state, &paths, flags, time, purpose).map(LsInspection)
            })
        })
    }
}

/// Number of rows, zero for null.
///
/// # Safety
/// Pass a live snapshot or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_inspection_count(snapshot: *const LsInspection) -> usize {
    unsafe { snapshot.as_ref() }.map_or(0, |s| s.0.len())
}

/// Borrows one prim from the snapshot.
///
/// # Safety
/// Follow `include/layerstack.h` and keep the owner alive while reading the view.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_inspection_get(
    snapshot: *const LsInspection,
    index: usize,
    out: *mut LsPrimView,
) -> u32 {
    let Some(row) = unsafe { snapshot.as_ref() }.and_then(|s| s.0.get(index)) else {
        return NOT_FOUND;
    };
    let binding = row.binding.as_ref();
    let view = LsPrimView {
        path: LsString::view(row.path.as_bytes()),
        type_name: LsString::view(row.type_name.as_bytes()),
        relationship: LsString::view(binding.map_or(&[][..], |b| b.relationship.as_bytes())),
        target: LsString::view(binding.map_or(&[][..], |b| b.target.as_bytes())),
        world_transform: row
            .transform
            .as_ref()
            .map_or(ptr::null(), |m| m.as_ptr().cast()),
        world_bounds: row
            .bounds
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or(ptr::null(), |b| b.as_ptr().cast()),
        is_mesh: u32::from(row.is_mesh),
        resolved: u32::from(binding.is_some_and(|b| b.resolved)),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Bounds diagnostic borrowed from a snapshot. Both strings are empty on success.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsBoundsErrorView {
    /// Machine-readable diagnostic code.
    pub code: LsString,
    /// Message including the offending scene path.
    pub message: LsString,
}

/// Looks up a bounds failure recorded in reporting mode. An absent failure,
/// null snapshot or out-of-range index returns two empty strings.
///
/// # Safety
/// Pass null or a live snapshot. Keep the snapshot alive while reading the strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_inspection_bounds_error(
    snapshot: *const LsInspection,
    index: usize,
) -> LsBoundsErrorView {
    let failure = unsafe { snapshot.as_ref() }
        .and_then(|s| s.0.get(index))
        .and_then(|row| row.bounds.as_ref().err());
    LsBoundsErrorView {
        code: LsString::view(failure.map_or(&[][..], |e| e.code.as_bytes())),
        message: LsString::view(failure.map_or(&[][..], |e| e.message.as_bytes())),
    }
}

/// Releases a snapshot and invalidates all its views.
///
/// # Safety
/// Pass null or a live snapshot owned by the caller, at most once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_inspection_free(snapshot: *mut LsInspection) {
    if !snapshot.is_null() {
        drop(unsafe { Box::from_raw(snapshot) });
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(unsafe_code, reason = "owned snapshots and borrowed C views")]

use crate::{
    abi::{LsBytes, LsError, LsList, LsStage, LsString, LsTime, handle, locked, output, owned},
    document::{INVALID_ARGUMENT, OK},
    instances::{self, Transforms},
};

/// Detached point instance transforms and prototype paths.
#[derive(Debug)]
pub struct LsPointInstances(LsList, Transforms);

/// All views borrow from the same point instance owner.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsPointInstancesView {
    /// Paths in prototype relationship order, independent of masking.
    pub prototypes: *const LsList,
    /// Number of returned instances.
    pub count: usize,
    /// Sixteen row-major doubles per instance in instancer space.
    pub matrices: *const f64,
    /// Authored IDs or source indices when IDs are absent.
    pub ids: *const i64,
    /// Original positions in the instance arrays before masking.
    pub indices: *const u32,
    /// Index into the prototypes list per instance.
    pub prototype_indices: *const u32,
}

/// Computes all requested point instances or fails without returning partial data.
///
/// # Safety
/// Follow the handle and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_point_instances(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    base_time: LsTime,
    flags: u32,
    out: *mut *mut LsPointInstances,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let (paths, data) =
                    instances::sample(doc, path.text()?, time.read()?, base_time.read()?, flags)?;
                Ok(LsPointInstances(LsList(paths), data))
            })
        })
    }
}

/// Reads one byte per source instance, or no bytes if all are drawn.
///
/// # Safety
/// Follow the handle and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_instance_mask(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsBytes,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                instances::mask(doc, path.text()?, time.read()?).map(LsBytes)
            })
        })
    }
}

/// Borrows parallel arrays and prototype paths from a point instance snapshot.
///
/// # Safety
/// Keep the owner live while reading any view or path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_point_instances_view(
    owner: *const LsPointInstances,
    out: *mut LsPointInstancesView,
) -> u32 {
    let Some(LsPointInstances(paths, data)) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let view = LsPointInstancesView {
        prototypes: paths,
        count: data.ids.len(),
        matrices: data.matrices.as_ptr().cast(),
        ids: data.ids.as_ptr(),
        indices: data.indices.as_ptr(),
        prototype_indices: data.prototype_indices.as_ptr(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Releases all arrays and the prototype list.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_point_instances_free(owner: *mut LsPointInstances) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

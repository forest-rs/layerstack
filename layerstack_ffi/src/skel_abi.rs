// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "The ABI borrows foreign paths and returns owned snapshots."
)]
use crate::{
    abi::{
        LsError, LsList, LsStage, LsString, LsTime, handle, input_slice, locked, locked_state,
        owned,
    },
    document::{INVALID_ARGUMENT, OK, Operation},
    edit_abi::{LsEditBatch, append},
    numeric_abi::LsNumeric,
    skel,
};

/// Owned skinning description.
#[derive(Debug)]
pub struct LsSkinning(skel::Binding);

/// Strings borrow from the binding snapshot.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsSkinningView {
    /// Inherited skeleton path.
    pub skeleton: LsString,
    /// Animation path, empty for a rest pose.
    pub animation: LsString,
    /// classicLinear or dualQuaternion.
    pub method: LsString,
    /// constant or vertex.
    pub interpolation: LsString,
    /// Influences per component.
    pub element_size: usize,
}

/// Resolve a geometry prim's skinning binding.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_skinning(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsSkinning,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                skel::binding(doc, path.text()?).map(LsSkinning)
            })
        })
    }
}

/// Borrow the resolved fields.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_skinning_view(
    owner: *const LsSkinning,
    out: *mut LsSkinningView,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let binding = &owner.0;
        *out = LsSkinningView {
            skeleton: LsString::view(binding.skeleton.as_bytes()),
            animation: LsString::view(binding.animation.as_bytes()),
            method: LsString::view(binding.method.as_bytes()),
            interpolation: LsString::view(binding.interpolation.as_bytes()),
            element_size: binding.element_size,
        };
        OK
    }
}

/// Free a binding.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_skinning_free(owner: *mut LsSkinning) {
    if !owner.is_null() {
        unsafe {
            drop(Box::from_raw(owner));
        }
    }
}

/// List joints with their parent names in skeleton order.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_joints(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                skel::joints(doc, path.text()?).map(LsList)
            })
        })
    }
}

/// List bound shape names and target paths in binding order.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_blend_shapes(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                skel::shapes(doc, path.text()?).map(LsList)
            })
        })
    }
}

/// Read a token array, preserving order and duplicates.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_read_tokens(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                skel::tokens(doc, path.text()?, time.read()?).map(LsList)
            })
        })
    }
}

/// Return an independent numeric snapshot of a skeletal sample.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_skel_sample(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    field: u32,
    out: *mut *mut LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked_state(handle(stage)?, |state| {
                skel::sample(state, path.text()?, time.read()?, field).map(LsNumeric)
            })
        })
    }
}

/// Set a token array on a declared attribute, copying all names.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_tokens(
    batch: *mut LsEditBatch,
    path: LsString,
    time: LsTime,
    values: *const LsString,
    count: usize,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::SetTokens(
                time.read()?,
                input_slice(values, count)?
                    .iter()
                    .map(|s| s.text().map(str::to_owned))
                    .collect::<Result<_, _>>()?,
            ))
        })
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(unsafe_code, reason = "owned primvar snapshots and borrowed C views")]

use crate::{
    abi::{LsError, LsStage, LsString, LsTime, handle, locked, output, owned},
    document::{Failure, INVALID_ARGUMENT, NOT_FOUND, OK},
    numeric_abi::LsNumeric,
    primvar::{self, Row},
};

/// Owned primvar metadata snapshot.
#[derive(Debug)]
pub struct LsPrimvars(Vec<Row>);

/// Primvar metadata borrowed from a snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsPrimvarView {
    /// Declaring prim, possibly an ancestor.
    pub prim: LsString,
    /// Name without the primvars namespace.
    pub name: LsString,
    /// USD type name.
    pub type_name: LsString,
    /// Interpolation token.
    pub interpolation: LsString,
    /// Values per indexed element.
    pub element_size: i32,
    /// Placeholder index, or -1.
    pub unauthored_values_index: i32,
    /// Has an effective authored indices value.
    pub indexed: u32,
    /// String resolved through relationship targets.
    pub id_target: u32,
    /// Value or indices may vary with time.
    pub might_be_time_varying: u32,
}

unsafe fn query(
    stage: *const LsStage,
    path: LsString,
    name: Option<LsString>,
    inherited: u32,
    out: *mut *mut LsPrimvars,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            if inherited > 1 {
                return Err(Failure::argument("expected inherited to be 0 or 1"));
            }
            locked(handle(stage)?, |doc| {
                primvar::rows(
                    doc,
                    path.text()?,
                    name.as_ref().map(|n| n.text()).transpose()?,
                    inherited == 1,
                )
                .map(LsPrimvars)
            })
        })
    }
}

/// Lists primvars with optional inheritance.
///
/// # Safety
/// Follow the handle, pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_primvars(
    stage: *const LsStage,
    path: LsString,
    inherited: u32,
    out: *mut *mut LsPrimvars,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { query(stage, path, None, inherited, out, error) }
}

/// Looks up a single primvar. An empty result denotes no match.
///
/// # Safety
/// Follow the handle, pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_find_primvar(
    stage: *const LsStage,
    path: LsString,
    name: LsString,
    inherited: u32,
    out: *mut *mut LsPrimvars,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { query(stage, path, Some(name), inherited, out, error) }
}

/// Samples a numeric primvar on its declaring prim and expands any indices.
///
/// # Safety
/// Follow the handle, pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_flatten_primvar(
    stage: *const LsStage,
    prim: LsString,
    name: LsString,
    time: LsTime,
    out: *mut *mut LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                primvar::flattened(doc, prim.text()?, name.text()?, time.read()?).map(LsNumeric)
            })
        })
    }
}

/// Number of primvars in the snapshot.
///
/// # Safety
/// Pass a live snapshot or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_primvars_count(vars: *const LsPrimvars) -> usize {
    unsafe { vars.as_ref() }.map_or(0, |v| v.0.len())
}

/// Borrows a primvar by zero-based index.
///
/// # Safety
/// Keep the snapshot alive until all strings have been read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_primvars_get(
    vars: *const LsPrimvars,
    index: usize,
    out: *mut LsPrimvarView,
) -> u32 {
    let Some(vars) = (unsafe { vars.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(row) = vars.0.get(index) else {
        return NOT_FOUND;
    };
    let view = LsPrimvarView {
        prim: LsString::view(row.prim.as_bytes()),
        name: LsString::view(row.name.as_bytes()),
        type_name: LsString::view(row.type_name.as_bytes()),
        interpolation: LsString::view(row.interpolation.as_bytes()),
        element_size: row.element_size,
        unauthored_values_index: row.unauthored_values_index,
        indexed: row.indexed.into(),
        id_target: row.id_target.into(),
        might_be_time_varying: row.varying.into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Frees the metadata and all borrowed views.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_primvars_free(vars: *mut LsPrimvars) {
    if !vars.is_null() {
        drop(unsafe { Box::from_raw(vars) });
    }
}

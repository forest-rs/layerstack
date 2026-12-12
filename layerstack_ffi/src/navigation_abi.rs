// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "C inputs and owned navigation snapshots at the ABI boundary"
)]

use crate::{
    abi::{LsError, LsList, LsStage, LsString, call, handle, locked, output, owned},
    document::Failure,
    navigation,
    numeric_abi::LsNumeric,
    schema,
};

/// An empty list or the single resolved default prim (AOUSD Core §7.6.1).
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_default_prim(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(navigation::prim_entries(
                    doc,
                    doc.view().default_prim(),
                )))
            })
        })
    }
}

/// Default traversal filtered by typed schema ancestry, including fallback types.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_prims_of_type(
    stage: *const LsStage,
    schema: LsString,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(navigation::of_type(doc, schema.text()?)))
            })
        })
    }
}

/// Direct children in composed order. Zero selects default children and one selects all.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_children(
    stage: *const LsStage,
    path: LsString,
    all: u32,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let all = match all {
                    0 => false,
                    1 => true,
                    _ => return Err(Failure::argument("all must be zero or one")),
                };
                Ok(LsList(navigation::children(doc, path.text()?, all)?))
            })
        })
    }
}

/// Composed attribute connection paths in list order.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_attribute_connections(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(navigation::connections(doc, path.text()?)?))
            })
        })
    }
}

/// Composed relationship targets after relationship forwarding.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_forwarded_targets(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(navigation::forwarded_targets(doc, path.text()?)?))
            })
        })
    }
}

/// Ascending composed sample times as an owned double array.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_time_samples(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsNumeric(navigation::sample_times(doc, path.text()?)?))
            })
        })
    }
}

/// Property kind, or zero when no composed property exists at the path.
///
/// # Safety
/// Follow the input and output contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_property_kind(
    stage: *const LsStage,
    path: LsString,
    out: *mut u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            output(out, 0)?;
            locked(handle(stage)?, |doc| {
                let kind = doc
                    .view()
                    .property(path.text()?)
                    .map_or(0, |p| schema::property_kind(p.kind()));
                output(out, kind)
            })
        })
    }
}

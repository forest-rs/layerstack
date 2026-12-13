// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "The C ABI copies playback settings and owns detached splines."
)]
use crate::{
    abi::{LsError, LsStage, LsString, call, handle, locked, output, owned},
    document::{Failure, INVALID_ARGUMENT, NOT_FOUND, OK, Operation},
    edit_abi::{LsEditBatch, append},
    schema,
};
use layerstack::{SplineData, Time, ValueSource};

/// Playback metadata, independent of any editor playhead.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsTiming {
    /// First time code.
    pub start: f64,
    /// Last time code.
    pub end: f64,
    /// Stage time units per second.
    pub time_codes_per_second: f64,
    /// Presentation frames per second.
    pub frames_per_second: f64,
    /// One when both endpoints are authored.
    pub has_range: u32,
}

/// Read composed playback timing with USD fallbacks.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_timing(
    stage: *const LsStage,
    out: *mut LsTiming,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            locked(handle(stage)?, |doc| {
                let stage = doc.stage().stage();
                let store = doc.store();
                output(
                    out,
                    LsTiming {
                        start: stage.start_time_code(store),
                        end: stage.end_time_code(store),
                        time_codes_per_second: stage.time_codes_per_second(store),
                        frames_per_second: stage.frames_per_second(store),
                        has_range: u32::from(stage.has_authored_time_code_range(store)),
                    },
                )
            })
        })
    }
}

/// Set the root layer's inclusive playback range and rates in one transaction.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_timing(
    batch: *mut LsEditBatch,
    start: f64,
    end: f64,
    tcps: f64,
    fps: f64,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, LsString::view(b"/"), error, || {
            if ![start, end, tcps, fps].into_iter().all(f64::is_finite)
                || start > end
                || tcps <= 0.0
                || fps <= 0.0
            {
                return Err(Failure::argument(
                    "expected an ordered finite range and positive finite playback rates",
                ));
            }
            Ok(Operation::Timing {
                start,
                end,
                tcps,
                fps,
            })
        })
    }
}

/// An independently owned spline in stage time.
#[derive(Debug)]
pub struct LsSpline(SplineData);

/// A knot in stage coordinates.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsKnot {
    /// Knot time.
    pub time: f64,
    /// Right value.
    pub value: f64,
    /// Left authored value, equal to value unless dual.
    pub pre_value: f64,
    /// Incoming tangent width.
    pub pre_width: f64,
    /// Outgoing tangent width.
    pub post_width: f64,
    /// Incoming slope.
    pub pre_slope: f64,
    /// Outgoing slope.
    pub post_slope: f64,
    /// Following segment, block/held/linear/curve.
    pub interpolation: u32,
    /// One when this knot authors a separate left value.
    pub dual: u32,
}

/// Copy the winning spline. A stronger default or block can hide an authored spline.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_spline(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsSpline,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let path = path.text()?;
                // AOUSD Core §12.3.2.1 and §12.3.3. Resolve at numeric time.
                // Retiming also maps tangent widths and time-valued knot ordinates.
                let why = schema::explain(doc, path, Time::at(0.0))?;
                let (spline, offset) = why
                    .as_ref()
                    .filter(|why| matches!(why.source, ValueSource::Spline))
                    .and_then(|why| {
                        why.opinions.iter().find_map(|site| {
                            site.opinion
                                .value()
                                .spline()
                                .map(|s| (s, site.layer_offset()))
                        })
                    })
                    .ok_or_else(|| Failure::missing("spline.not_found", path))?;
                spline
                    .retimed(offset)
                    .map(LsSpline)
                    .ok_or_else(|| Failure::unsupported("invalid spline time mapping"))
            })
        })
    }
}

/// Count the authored knots.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_spline_count(owner: *const LsSpline) -> usize {
    unsafe { owner.as_ref().map_or(0, |s| s.0.knots.len()) }
}

/// Copy one knot.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_spline_knot(
    owner: *const LsSpline,
    index: usize,
    out: *mut LsKnot,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let Some(k) = owner.0.knots.get(index) else {
            return NOT_FOUND;
        };
        *out = LsKnot {
            time: k.time,
            value: k.value,
            pre_value: k.pre_value.unwrap_or(k.value),
            pre_width: k.pre_tan_width,
            post_width: k.post_tan_width,
            pre_slope: k.pre_tan_slope,
            post_slope: k.post_tan_slope,
            interpolation: u32::from(k.next_interp as u8),
            dual: u32::from(k.pre_value.is_some()),
        };
        OK
    }
}

/// Evaluate value or slope, choosing the left or right side at jumps.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_spline_evaluate(
    owner: *const LsSpline,
    time: f64,
    flags: u32,
    out: *mut f64,
    present: *mut u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            if !time.is_finite() {
                return Err(Failure::argument("expected a finite time"));
            }
            let s = &handle(owner)?.0;
            let result = match flags {
                0 => s.evaluate_checked(time),
                1 => s.evaluate_pre_value(time),
                2 => s.evaluate_derivative(time),
                3 => s.evaluate_pre_derivative(time),
                _ => return Err(Failure::argument("invalid spline flags")),
            }
            .map_err(|e| Failure::new(INVALID_ARGUMENT, "spline.invalid", e.to_string()))?;
            output(out, result.unwrap_or_default())?;
            output(present, u32::from(result.is_some()))
        })
    }
}

/// Release the snapshot.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_spline_free(owner: *mut LsSpline) {
    if !owner.is_null() {
        unsafe {
            drop(Box::from_raw(owner));
        }
    }
}

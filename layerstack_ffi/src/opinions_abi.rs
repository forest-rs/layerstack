// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(unsafe_code, reason = "opaque snapshots and borrowed C views")]

use crate::{
    abi::{LsError, LsStage, LsString, LsTime, handle, locked, output, owned},
    document::{INVALID_ARGUMENT, NOT_FOUND, OK},
    opinions::{self, Opinions},
    schema_abi::LsValueSource,
};

/// Owned spec stack or value explanation.
#[derive(Debug)]
pub struct LsOpinions(Opinions);

/// One occurrence of a spec, optionally with its part in value resolution.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsOpinionView {
    /// Document-local layer ID.
    pub layer: u64,
    /// Source layer identifier, empty if unavailable.
    pub identifier: LsString,
    /// Authored path in the layer's namespace.
    pub spec_path: LsString,
    /// Composition arc kind or empty when unavailable.
    pub arc: LsString,
    /// Resolution role or empty for raw spec stacks.
    pub role: LsString,
    /// Kind of contribution or reason for ignoring this opinion.
    pub detail: LsString,
    /// Additive offset in stage time codes.
    pub offset: f64,
    /// Multiplier from layer to stage time codes.
    pub scale: f64,
}

/// Source summary and bracketing samples captured together.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsResolution {
    /// Value resolution method and fallback flags.
    pub source: LsValueSource,
    /// Stage time of lower sample when source kind is time samples.
    pub lower: f64,
    /// Stage time of upper sample when source kind is time samples.
    pub upper: f64,
}

/// Reads a composed prim or property's complete ordered spec stack.
///
/// # Safety
/// Follow the pointer and lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_spec_stack(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsOpinions,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                opinions::stack(doc, path.text()?).map(LsOpinions)
            })
        })
    }
}

/// Explains which opinions supplied or blocked an attribute value.
///
/// # Safety
/// Follow the pointer and lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_explain_attribute(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsOpinions,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                opinions::explain(doc, path.text()?, time.read()?).map(LsOpinions)
            })
        })
    }
}

/// Number of captured opinions, zero for null.
///
/// # Safety
/// Pass a live snapshot or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_opinions_count(owner: *const LsOpinions) -> usize {
    unsafe { owner.as_ref() }.map_or(0, |o| o.0.sites.len())
}

/// Borrows one row from a strongest-first snapshot.
///
/// # Safety
/// Keep the owner alive while reading its strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_opinions_get(
    owner: *const LsOpinions,
    index: usize,
    out: *mut LsOpinionView,
) -> u32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(s) = owner.0.sites.get(index) else {
        return NOT_FOUND;
    };
    let view = LsOpinionView {
        layer: s.layer.0,
        identifier: LsString::view(s.identifier.as_deref().unwrap_or_default().as_bytes()),
        spec_path: LsString::view(s.path.as_bytes()),
        arc: LsString::view(s.arc.as_bytes()),
        role: LsString::view(s.role.as_bytes()),
        detail: LsString::view(s.detail.as_bytes()),
        offset: s.offset.offset,
        scale: s.offset.scale,
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Returns the summary for an explanation, or not found for a raw stack.
///
/// # Safety
/// Pass a live snapshot and writable output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_opinions_resolution(
    owner: *const LsOpinions,
    out: *mut LsResolution,
) -> u32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(r) = owner.0.resolution.as_ref() else {
        return NOT_FOUND;
    };
    let (lower, upper) = r.samples.unwrap_or_default();
    let view = LsResolution {
        source: LsValueSource {
            kind: r.source.kind,
            has_value: r.source.has_value.into(),
            seeded_by_fallback: r.source.seeded_by_fallback.into(),
        },
        lower,
        upper,
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Releases a stack or explanation and all its text.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_opinions_free(owner: *mut LsOpinions) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

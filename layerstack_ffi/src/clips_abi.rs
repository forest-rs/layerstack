// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Explicit, bounded clip residency. AOUSD Core §12.3.4 (value clips).
#![allow(unsafe_code, reason = "C callers borrow report views through the ABI")]
use crate::{
    abi::{LsError, LsStage, LsString, LsTime, handle, locked, owned},
    document::{Failure, INVALID_ARGUMENT, NOT_FOUND, OK},
    load_abi::LsAssetFailure,
};
use layerstack_bindings::{
    clip_demand_reason, clip_eval_code, clip_issue_code, clip_role, clip_status,
};
use layerstack_io::ClipQueryPreparation;

/// A detached plan with owned path spellings for each row.
#[derive(Debug)]
pub struct LsClips {
    prepared: ClipQueryPreparation,
    demands: Vec<String>,
    unavailable: Vec<String>,
    issues: Vec<String>,
}

/// Result of one bounded preparation pass. Complete gaps are possible.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsClipsView {
    /// Evaluation error code, empty for none.
    pub error: LsString,
    /// Number of load attempts.
    pub attempts: usize,
    /// Number of demands.
    pub demands: usize,
    /// Number of unavailable assets.
    pub unavailable: usize,
    /// Number of failed loads.
    pub failures: usize,
    /// Number of invalid clip set issues.
    pub issues: usize,
    /// One when no further preparation is required.
    pub complete: u32,
    /// One if a demand or load budget was reached.
    pub exhausted: u32,
}

/// A planned demand or an asset awaiting a host response.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsClipDemand {
    /// Authored path or template expansion.
    pub asset: LsString,
    /// Stage prim owning this clip set.
    pub owner: LsString,
    /// Clip set name.
    pub set_name: LsString,
    /// Value, manifest or template candidate.
    pub role: LsString,
    /// Residency at the end of planning.
    pub status: LsString,
    /// Reason for a demand. Empty for unavailable assets.
    pub reason: LsString,
    /// Host supply key for an unavailable asset. Empty for demands.
    pub identifier: LsString,
    /// Stage-local ID of the authoring layer.
    pub anchor: u64,
}

/// A clip set configuration problem.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsClipIssue {
    /// Owner path.
    pub owner: LsString,
    /// Clip set name.
    pub set_name: LsString,
    /// Issue code.
    pub code: LsString,
}

fn text(s: &str) -> LsString {
    LsString::view(s.as_bytes())
}

/// Read at most `max_loads` sources for one attribute query and report the final plan.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_prepare_clip_query(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    max_loads: usize,
    max_demands: usize,
    out: *mut *mut LsClips,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let path = path.text()?;
                let property = doc
                    .store()
                    .try_property_path(path)
                    .map_err(|_| Failure::argument("expected an absolute property path"))?;
                let prepared =
                    doc.prepare_clip_query(property, time.read()?, max_loads, max_demands);
                let store = doc.store();
                let display = |id| store.paths().display(id, store.tokens());
                Ok(LsClips {
                    demands: prepared
                        .plan
                        .demands
                        .iter()
                        .map(|d| display(d.request.owner))
                        .collect(),
                    unavailable: prepared
                        .unavailable
                        .iter()
                        .map(|d| display(d.request.owner))
                        .collect(),
                    issues: prepared
                        .plan
                        .issues
                        .iter()
                        .map(|i| display(i.owner))
                        .collect(),
                    prepared,
                })
            })
        })
    }
}

/// Borrow summary fields.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_clips_view(owner: *const LsClips, out: *mut LsClipsView) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let p = &owner.prepared;
        *out = LsClipsView {
            error: text(p.plan.error.map_or("", clip_eval_code)),
            attempts: p.load_attempts,
            demands: p.plan.demands.len(),
            unavailable: p.unavailable.len(),
            failures: p.failures.len(),
            issues: p.plan.issues.len(),
            complete: u32::from(p.plan.is_complete()),
            exhausted: u32::from(p.budget_exhausted || p.plan.budget_exhausted),
        };
        OK
    }
}

fn demand(
    request: &layerstack::value_clips::ClipAssetRequest,
    owner: &str,
    reason: &str,
    identifier: &str,
) -> LsClipDemand {
    LsClipDemand {
        asset: text(&request.identifier),
        owner: text(owner),
        set_name: text(&request.set_name),
        role: text(clip_role(request.role)),
        status: text(clip_status(request.status)),
        reason: text(reason),
        identifier: text(identifier),
        anchor: request.anchor.0,
    }
}

/// Borrow one demand by index.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_clips_demand(
    owner: *const LsClips,
    index: usize,
    out: *mut LsClipDemand,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let Some(row) = owner.prepared.plan.demands.get(index) else {
            return NOT_FOUND;
        };
        *out = demand(
            &row.request,
            &owner.demands[index],
            clip_demand_reason(row.reason),
            "",
        );
        OK
    }
}

/// Borrow one pending asset by index.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_clips_unavailable(
    owner: *const LsClips,
    index: usize,
    out: *mut LsClipDemand,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let Some(row) = owner.prepared.unavailable.get(index) else {
            return NOT_FOUND;
        };
        *out = demand(&row.request, &owner.unavailable[index], "", &row.identifier);
        OK
    }
}

/// Borrow one clip issue by index.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_clips_issue(
    owner: *const LsClips,
    index: usize,
    out: *mut LsClipIssue,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let Some(row) = owner.prepared.plan.issues.get(index) else {
            return NOT_FOUND;
        };
        *out = LsClipIssue {
            owner: text(&owner.issues[index]),
            set_name: text(&row.set_name),
            code: text(clip_issue_code(&row.kind)),
        };
        OK
    }
}

/// Borrow one load failure by index.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_clips_failure(
    owner: *const LsClips,
    index: usize,
    out: *mut LsAssetFailure,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let Some(row) = owner.prepared.failures.get(index) else {
            return NOT_FOUND;
        };
        *out = LsAssetFailure {
            asset_path: text(&row.request.identifier),
            code: text(row.error.code()),
            message: text(&row.error.message),
            identifier: text(row.error.identifier.as_deref().unwrap_or_default()),
            anchor: row.request.anchor.0,
            has_anchor: 1,
        };
        OK
    }
}

/// Free a detached clip report.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_clips_free(owner: *mut LsClips) {
    if !owner.is_null() {
        unsafe {
            drop(Box::from_raw(owner));
        }
    }
}

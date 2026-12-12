// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "the load ABI converts foreign pointers at the binding boundary"
)]

use layerstack_io::{LoadReport, ReloadPolicy};

use crate::{
    abi::{LsError, LsList, LsStage, LsString, handle, locked, output, owned},
    document::{Document, Failure, NOT_FOUND, OK},
};

/// An owned load report, independent of subsequent loads and stage disposal.
#[derive(Debug)]
pub struct LsLoadReport {
    report: LoadReport,
    read_identifiers: Vec<Option<String>>,
    diagnostic_identifiers: Vec<Option<String>>,
    diagnostic_messages: Vec<String>,
}

impl LsLoadReport {
    pub(crate) fn new(doc: &Document, report: LoadReport) -> Self {
        Self {
            read_identifiers: report
                .reads
                .iter()
                .map(|read| doc.identifier(read.layer).map(str::to_owned))
                .collect(),
            diagnostic_identifiers: report
                .diagnostics
                .iter()
                .map(|entry| doc.identifier(entry.layer).map(str::to_owned))
                .collect(),
            diagnostic_messages: report
                .diagnostics
                .iter()
                .map(|entry| entry.diagnostic.to_string())
                .collect(),
            report,
        }
    }
}

/// Counts and error summary for an owned load report.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsLoadReportView {
    /// Number of newly materialized layers.
    pub loaded_count: usize,
    /// Number of failed asset reads.
    pub failure_count: usize,
    /// Number of layer reads, including rejected reads.
    pub read_count: usize,
    /// Number of compositions performed.
    pub composition_count: usize,
    /// Number of format diagnostics.
    pub diagnostic_count: usize,
    /// 1 when any asset failed or any diagnostic is an error, otherwise 0.
    pub has_errors: u32,
}

/// A failed dependency read, borrowed from a load report.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsAssetFailure {
    /// Authored asset path.
    pub asset_path: LsString,
    /// Stable symbolic I/O code, such as `io.not_found` or `io.rejected`.
    pub code: LsString,
    /// Human-readable failure detail.
    pub message: LsString,
    /// Attempted storage identifier; null data means absent.
    pub identifier: LsString,
    /// Authoring layer ID, meaningful only when `has_anchor` is 1.
    pub anchor: u64,
    /// Whether the failure names an authoring layer.
    pub has_anchor: u32,
}

/// A layer read, borrowed from a load report.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsLayerRead {
    /// Layer ID; a rejected read may name a layer no longer resident.
    pub layer: u64,
    /// Storage identifier when still known; null data means absent.
    pub identifier: LsString,
    /// Encoded bytes decoded.
    pub bytes: u64,
    /// Prim specs outside variant branches, excluding the pseudo-root.
    pub prims: u64,
    /// Start on the host clock in milliseconds, meaningful when `has_time` is 1.
    pub start_ms: f64,
    /// End on the host clock in milliseconds, including nested reads.
    pub end_ms: f64,
    /// Own decoding time in milliseconds, excluding nested reads.
    pub own_ms: f64,
    /// Whether timing is available; 0 without a configured clock.
    pub has_time: u32,
}

/// Composition work from a load report.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsComposition {
    /// Number of layers added by this batch.
    pub layers: u64,
    /// Start on the host clock in milliseconds, meaningful when `has_time` is 1.
    pub start_ms: f64,
    /// End on the host clock in milliseconds.
    pub end_ms: f64,
    /// Whether timing is available; 0 without a configured clock.
    pub has_time: u32,
}

/// Format evidence, borrowed from a load report, matching the Wasm diagnostics.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsImportDiagnostic {
    /// Layer's storage identifier; null data means absent.
    pub identifier: LsString,
    /// Source or package member name.
    pub member: LsString,
    /// Formatted diagnostic, including original span/path information.
    pub message: LsString,
    /// 1 for an error, 0 for a warning.
    pub is_error: u32,
}

fn optional_text(text: Option<&str>) -> LsString {
    text.map_or(LsString::view(&[]), |text| LsString {
        // Preserve Some("") separately from None.
        data: text.as_ptr(),
        length: text.len(),
    })
}

fn entry<T>(entries: &[T], index: usize) -> Result<&T, Failure> {
    entries
        .get(index)
        .ok_or_else(|| Failure::new(NOT_FOUND, "report.index", "load report index out of range"))
}

/// Snapshots the evidence from opening the stage.
///
/// # Safety
/// See the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_open_report(
    stage: *const LsStage,
    out: *mut *mut LsLoadReport,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsLoadReport::new(doc, doc.load_report().clone()))
            })
        })
    }
}

/// Reloads changed sources and revisits unresolved dependencies, protecting
/// dirty layers. AOUSD Core §9 (asset resolution).
///
/// # Safety
/// See the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_reload(
    stage: *const LsStage,
    out: *mut *mut LsLoadReport,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let report = doc.prepare_reload(ReloadPolicy::PreserveDirty)?.commit();
                Ok(LsLoadReport::new(doc, report))
            })
        })
    }
}

/// Loads supplied dependencies and returns the completed batch's evidence.
///
/// Rejected dependencies become individual failures; accepted layers still
/// compose. The import policy continues to decide whether each layer is accepted.
/// `LS_OK` means a report was produced, not that all assets loaded: inspect
/// `has_errors`. Unanswered assets remain pending, not failed. Reports describe
/// this call only. Caller errors and operation-level failures use the ordinary
/// status/error channel and clear `out`.
///
/// Spec: AOUSD Core §10.6 (composition errors for unresolved dependencies).
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_load_supplied(
    stage: *const LsStage,
    out: *mut *mut LsLoadReport,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let report = doc.load_requested_assets_with_failures()?;
                Ok(LsLoadReport::new(doc, report))
            })
        })
    }
}

/// Reads the counts and error summary of a report.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_view(
    report: *const LsLoadReport,
    out: *mut LsLoadReportView,
) -> u32 {
    let read = || -> Result<(), Failure> {
        let report = &unsafe { handle(report) }?.report;
        unsafe {
            output(
                out,
                LsLoadReportView {
                    loaded_count: report.layers.len(),
                    failure_count: report.asset_failures.len(),
                    read_count: report.reads.len(),
                    composition_count: report.compositions.len(),
                    diagnostic_count: report.diagnostics.len(),
                    has_errors: u32::from(report.has_errors()),
                },
            )
        }
    };
    read().map_or_else(|error| error.status, |()| OK)
}

/// Reads a newly materialized layer ID. IDs are local to the originating stage.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_loaded(
    report: *const LsLoadReport,
    index: usize,
    out: *mut u64,
) -> u32 {
    let read = || -> Result<(), Failure> {
        let report = unsafe { handle(report) }?;
        unsafe { output(out, entry(&report.report.layers, index)?.0) }
    };
    read().map_or_else(|error| error.status, |()| OK)
}

/// Borrows an individual asset failure from a report.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_failure(
    report: *const LsLoadReport,
    index: usize,
    out: *mut LsAssetFailure,
) -> u32 {
    let read = || -> Result<(), Failure> {
        let report = unsafe { handle(report) }?;
        let failure = entry(&report.report.asset_failures, index)?;
        unsafe {
            output(
                out,
                LsAssetFailure {
                    asset_path: LsString::view(failure.asset_path.as_bytes()),
                    code: LsString::view(failure.error.code().as_bytes()),
                    message: LsString::view(failure.error.message.as_bytes()),
                    identifier: optional_text(failure.error.identifier.as_deref()),
                    anchor: failure.anchor.map_or(0, |id| id.0),
                    has_anchor: u32::from(failure.anchor.is_some()),
                },
            )
        }
    };
    read().map_or_else(|error| error.status, |()| OK)
}

/// Borrows a layer read from a report, including work spent on rejected input.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_read(
    report: *const LsLoadReport,
    index: usize,
    out: *mut LsLayerRead,
) -> u32 {
    let read = || -> Result<(), Failure> {
        let report = unsafe { handle(report) }?;
        let read = entry(&report.report.reads, index)?;
        let (start_ms, end_ms, own_ms) = read.time.map_or((0.0, 0.0, 0.0), |time| {
            (
                time.span.start.as_secs_f64() * 1000.0,
                time.span.end.as_secs_f64() * 1000.0,
                time.own.as_secs_f64() * 1000.0,
            )
        });
        unsafe {
            output(
                out,
                LsLayerRead {
                    layer: read.layer.0,
                    identifier: optional_text(report.read_identifiers[index].as_deref()),
                    bytes: read.bytes,
                    prims: read.prims,
                    start_ms,
                    end_ms,
                    own_ms,
                    has_time: u32::from(read.time.is_some()),
                },
            )
        }
    };
    read().map_or_else(|error| error.status, |()| OK)
}

/// Reads a composition's work from a report.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_composition(
    report: *const LsLoadReport,
    index: usize,
    out: *mut LsComposition,
) -> u32 {
    let read = || -> Result<(), Failure> {
        let report = unsafe { handle(report) }?;
        let composition = entry(&report.report.compositions, index)?;
        let (start_ms, end_ms) = composition.time.map_or((0.0, 0.0), |time| {
            (
                time.start.as_secs_f64() * 1000.0,
                time.end.as_secs_f64() * 1000.0,
            )
        });
        unsafe {
            output(
                out,
                LsComposition {
                    layers: composition.layers,
                    start_ms,
                    end_ms,
                    has_time: u32::from(composition.time.is_some()),
                },
            )
        }
    };
    read().map_or_else(|error| error.status, |()| OK)
}

/// Borrows an import diagnostic from a report.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_diagnostic(
    report: *const LsLoadReport,
    index: usize,
    out: *mut LsImportDiagnostic,
) -> u32 {
    let read = || -> Result<(), Failure> {
        let report = unsafe { handle(report) }?;
        let diagnostic = entry(&report.report.diagnostics, index)?;
        unsafe {
            output(
                out,
                LsImportDiagnostic {
                    identifier: optional_text(report.diagnostic_identifiers[index].as_deref()),
                    member: LsString::view(diagnostic.member.as_bytes()),
                    message: LsString::view(report.diagnostic_messages[index].as_bytes()),
                    is_error: u32::from(diagnostic.diagnostic.is_error()),
                },
            )
        }
    };
    read().map_or_else(|error| error.status, |()| OK)
}

/// Releases a load report. Accepts null.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_load_report_free(report: *mut LsLoadReport) {
    if !report.is_null() {
        drop(unsafe { Box::from_raw(report) });
    }
}

/// Current missing inputs and failed dependencies, independent of load history.
#[derive(Debug)]
pub struct LsAssetStatus(Vec<Asset>);

#[derive(Debug)]
struct Asset {
    identifier: Option<String>,
    path: String,
    anchor: u64,
    anchor_identifier: Option<String>,
    used_by: &'static str,
    unresolved: bool,
    reason: Option<&'static str>,
    prims: LsList,
}

/// One dependency borrowed from the status snapshot.
#[repr(C)]
#[derive(Debug)]
pub struct LsAssetView {
    /// Storage identifier, if known.
    pub identifier: LsString,
    /// Authored path.
    pub asset_path: LsString,
    /// Authoring layer identifier, if available.
    pub anchor_identifier: LsString,
    /// Composition or format dependency kind.
    pub used_by: LsString,
    /// I/O failure code, if any.
    pub reason: LsString,
    /// Composed prim paths affected by this asset. Borrowed from the snapshot.
    pub prims: *const LsList,
    /// Authoring layer ID.
    pub anchor: u64,
    /// 1 for unresolved assets, 0 for requests still awaiting host input.
    pub unresolved: u32,
}

/// Snapshots current requests and unresolved arcs, including the affected prims.
///
/// # Safety
/// See the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_asset_status(
    stage: *const LsStage,
    out: *mut *mut LsAssetStatus,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let status = doc.asset_status();
                let store = doc.store();
                let prims = |paths: Vec<layerstack::PathId>| {
                    LsList(
                        paths
                            .into_iter()
                            .map(|id| (store.paths().display(id, store.tokens()), String::new()))
                            .collect(),
                    )
                };
                let pending = status.unavailable.into_iter().map(|asset| Asset {
                    identifier: Some(asset.identifier),
                    path: asset.asset_path,
                    anchor: asset.anchor.0,
                    anchor_identifier: doc.identifier(asset.anchor).map(str::to_owned),
                    used_by: asset.used_by.name(),
                    unresolved: false,
                    reason: None,
                    prims: prims(asset.prims),
                });
                let unresolved = status.unresolved.into_iter().map(|asset| Asset {
                    identifier: asset.identifier,
                    path: asset.asset_path,
                    anchor: asset.anchor.0,
                    anchor_identifier: doc.identifier(asset.anchor).map(str::to_owned),
                    used_by: asset.used_by.name(),
                    unresolved: true,
                    reason: asset.reason.map(|kind| kind.code()),
                    prims: prims(asset.prims),
                });
                Ok(LsAssetStatus(pending.chain(unresolved).collect()))
            })
        })
    }
}

/// Number of dependencies in a status snapshot.
///
/// # Safety
/// Pass a live status or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_asset_status_count(status: *const LsAssetStatus) -> usize {
    unsafe { status.as_ref() }.map_or(0, |s| s.0.len())
}

/// Borrows a dependency by zero-based index.
///
/// # Safety
/// See the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_asset_status_get(
    status: *const LsAssetStatus,
    index: usize,
    out: *mut LsAssetView,
) -> u32 {
    let Ok(status) = (unsafe { handle(status) }) else {
        return crate::document::INVALID_ARGUMENT;
    };
    let Some(asset) = status.0.get(index) else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsAssetView {
                identifier: optional_text(asset.identifier.as_deref()),
                asset_path: LsString::view(asset.path.as_bytes()),
                anchor_identifier: optional_text(asset.anchor_identifier.as_deref()),
                used_by: LsString::view(asset.used_by.as_bytes()),
                reason: optional_text(asset.reason),
                prims: &asset.prims,
                anchor: asset.anchor,
                unresolved: u32::from(asset.unresolved),
            },
        )
    }
    .map_or_else(|e| e.status, |()| OK)
}

/// Frees the snapshot and every borrowed prim list.
///
/// # Safety
/// Pass a live snapshot exactly once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_asset_status_free(status: *mut LsAssetStatus) {
    if !status.is_null() {
        drop(unsafe { Box::from_raw(status) });
    }
}

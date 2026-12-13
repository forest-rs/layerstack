// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "validation options and borrowed views into owned reports"
)]

use crate::{
    abi::{LsError, LsList, LsStage, LsString, LsTime, handle, input_slice, locked, output, owned},
    composition_abi::LsLayerIdentity,
    document::{Failure, INVALID_ARGUMENT, NOT_FOUND, OK},
    validation::{self, Report, Site},
};
use layerstack::Time;

/// Owned findings and execution failures from one run.
#[derive(Debug)]
pub struct LsValidation(Report);

/// Borrowed inputs for one run.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValidationOptions {
    /// Validator identifiers or short names.
    pub names: *const LsString,
    /// Number of names.
    pub name_count: usize,
    /// Select rules matching any keyword.
    pub keywords: *const LsString,
    /// Number of keywords.
    pub keyword_count: usize,
    /// Requested times, empty selects default time.
    pub times: *const LsTime,
    /// Number of requested times.
    pub time_count: usize,
    /// Scope root, empty selects the whole stage.
    pub prim: LsString,
    /// Include descendants of that prim.
    pub subtree: u32,
}

/// A composed location and its authored origin when known.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValidationSite {
    /// Prim or property path, empty for a stage or layer site.
    pub path: LsString,
    /// Source layer, meaningful when `has_layer` is set.
    pub layer: LsLayerIdentity,
    /// Authored spec path if known.
    pub spec: LsString,
    /// Whether a source layer is known.
    pub has_layer: u32,
}

/// Run summary. All lists and strings borrow from the validation owner.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValidationView {
    /// Selected validators in execution order.
    pub rules: *const LsList,
    /// Number of scene findings.
    pub problem_count: usize,
    /// Number of incomplete checks.
    pub failure_count: usize,
    /// All checks completed without error findings.
    pub valid: u32,
    /// Prims visited.
    pub prims: usize,
    /// Rule invocations.
    pub rule_invocations: usize,
    /// Custom callback invocations.
    pub custom_invocations: usize,
    /// Property declarations examined.
    pub property_specs: usize,
    /// Token values checked.
    pub token_values: usize,
    /// Mesh topology evaluations.
    pub mesh_time_evaluations: usize,
    /// Subset families checked.
    pub subset_families: usize,
    /// Connection targets examined.
    pub connections: usize,
}

/// A scene finding at one site.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValidationProblem {
    /// Validator identifier.
    pub rule: LsString,
    /// Problem code.
    pub code: LsString,
    /// error, warning or info.
    pub severity: LsString,
    /// Human-readable finding.
    pub message: LsString,
    /// Primary location.
    pub site: LsValidationSite,
    /// Number of related locations.
    pub related_count: usize,
    /// Sample time when known, default otherwise.
    pub time: LsTime,
    /// Available fixer names and descriptions.
    pub fixers: *const LsList,
}

/// An incomplete check, separate from scene findings.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValidationFailure {
    /// Validator identifier.
    pub rule: LsString,
    /// Failure code.
    pub code: LsString,
    /// Reason the check failed.
    pub message: LsString,
}

fn text(s: &str) -> LsString {
    LsString::view(s.as_bytes())
}

impl From<&Site> for LsValidationSite {
    fn from(site: &Site) -> Self {
        Self {
            path: text(&site.path),
            layer: site.source.as_ref().map_or(
                LsLayerIdentity {
                    id: 0,
                    identifier: text(""),
                },
                Into::into,
            ),
            spec: text(&site.spec),
            has_layer: u32::from(site.source.is_some()),
        }
    }
}

/// Lists validator identifiers and descriptions. Release with `ls_list_free`.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_validators(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            handle(stage)?;
            Ok(validation::validators())
        })
    }
}

/// Validates a stage or selected prims. Whole-stage package checks can read files.
///
/// # Safety
/// Keep the inputs alive and immutable through the call. See `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_validate(
    stage: *const LsStage,
    options: LsValidationOptions,
    out: *mut *mut LsValidation,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let texts = |data, count| {
                input_slice::<LsString>(data, count)?
                    .iter()
                    .map(|s| s.text().map(str::to_owned))
                    .collect::<Result<Vec<_>, Failure>>()
            };
            let names = texts(options.names, options.name_count)?;
            let keywords = texts(options.keywords, options.keyword_count)?;
            let mut times = input_slice(options.times, options.time_count)?
                .iter()
                .map(|t| t.read())
                .collect::<Result<Vec<_>, _>>()?;
            if times.is_empty() {
                times.push(Time::Default);
            }
            let prim = options.prim.text()?;
            locked(handle(stage)?, |doc| {
                validation::validate(doc, &names, &keywords, prim, options.subtree != 0, &times)
                    .map(LsValidation)
            })
        })
    }
}

/// Returns the run summary.
///
/// # Safety
/// All returned views borrow from the report. See `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_validation_view(
    report: *const LsValidation,
    out: *mut LsValidationView,
) -> u32 {
    let Ok(report) = (unsafe { handle(report) }) else {
        return INVALID_ARGUMENT;
    };
    let r = &report.0;
    let w = &r.work;
    unsafe {
        output(
            out,
            LsValidationView {
                rules: &r.rules,
                problem_count: r.problems.len(),
                failure_count: r.failures.len(),
                valid: u32::from(r.valid),
                prims: w.prims,
                rule_invocations: w.rule_invocations,
                custom_invocations: w.custom_invocations,
                property_specs: w.property_specs,
                token_values: w.token_values,
                mesh_time_evaluations: w.mesh_time_evaluations,
                subset_families: w.subset_families,
                connections: w.connections,
            },
        )
    }
    .map_or_else(|e| e.status, |()| OK)
}

/// Borrows a finding by zero-based index.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_validation_problem(
    report: *const LsValidation,
    index: usize,
    out: *mut LsValidationProblem,
) -> u32 {
    let Ok(report) = (unsafe { handle(report) }) else {
        return INVALID_ARGUMENT;
    };
    let Some(p) = report.0.problems.get(index) else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsValidationProblem {
                rule: text(&p.rule),
                code: text(&p.code),
                severity: text(p.severity),
                message: text(&p.message),
                site: (&p.site).into(),
                related_count: p.related.len(),
                time: match p.time {
                    Some(Time::At { code, .. }) => LsTime {
                        value: code,
                        kind: 1,
                    },
                    _ => LsTime { value: 0., kind: 0 },
                },
                fixers: &p.fixers,
            },
        )
    }
    .map_or_else(|e| e.status, |()| OK)
}

/// Borrows a related site of a finding by zero-based indices.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_validation_related(
    report: *const LsValidation,
    index: usize,
    related: usize,
    out: *mut LsValidationSite,
) -> u32 {
    let Ok(report) = (unsafe { handle(report) }) else {
        return INVALID_ARGUMENT;
    };
    let Some(site) = report
        .0
        .problems
        .get(index)
        .and_then(|p| p.related.get(related))
    else {
        return NOT_FOUND;
    };
    unsafe { output(out, site.into()) }.map_or_else(|e| e.status, |()| OK)
}

/// Borrows an execution failure by zero-based index.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_validation_failure(
    report: *const LsValidation,
    index: usize,
    out: *mut LsValidationFailure,
) -> u32 {
    let Ok(report) = (unsafe { handle(report) }) else {
        return INVALID_ARGUMENT;
    };
    let Some(f) = report.0.failures.get(index) else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsValidationFailure {
                rule: text(&f.rule),
                code: text(&f.code),
                message: text(&f.message),
            },
        )
    }
    .map_or_else(|e| e.status, |()| OK)
}

/// Releases the validation report.
///
/// # Safety
/// Pass a live owned report once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_validation_free(owner: *mut LsValidation) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

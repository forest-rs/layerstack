// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Store-bound edit targets. Stage paths and times map into the selected
//! occurrence through Rust's `EditTarget` (AOUSD Core §10.4, §12.3.2.1).
#![allow(
    unsafe_code,
    reason = "owned native edit target and borrowed arguments"
)]

use crate::{
    abi::{LsBytes, LsError, LsLayer, LsStage, LsString, handle, locked, owned},
    document::{self, Failure, INVALID_ARGUMENT},
    edit_abi::{LsEditBatch, LsReceipt},
    navigation,
};
use layerstack::{EditTarget, LayerId, LayerOffset, SpecPath};

/// A validated layer occurrence or direct local variant target.
#[derive(Debug)]
pub struct LsEditTarget(EditTarget);

/// Identifies an occurrence in the named prim's graph by its authored
/// site and layer mapping, independently of transient node indices.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsArcTarget {
    /// Arc kind from the composition snapshot.
    pub kind: LsString,
    /// Source site, including variant selections.
    pub site: LsString,
    /// Document-local layer ID.
    pub layer: u64,
    /// Additive time offset.
    pub offset: f64,
    /// Time multiplier.
    pub scale: f64,
}

/// Selects a current occurrence, rejecting an absent or ambiguous mapping.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_arc_edit_target(
    stage: *const LsStage,
    path: LsString,
    arc: LsArcTarget,
    out: *mut *mut LsEditTarget,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let path = path.text()?;
                let prim = navigation::prim(doc, path)?;
                let store = doc.store();
                let kind = arc.kind.text()?;
                let site = arc.site.text()?;
                let stale = || {
                    Failure::new(
                        INVALID_ARGUMENT,
                        "target.stale",
                        format!("no current {kind} target at {site} on {path}"),
                    )
                };
                let layer = doc.view().layer(LayerId(arc.layer)).ok_or_else(stale)?;
                let offset = LayerOffset {
                    offset: arc.offset,
                    scale: arc.scale,
                };
                let mut found = None;
                for (id, node) in prim.composition_graph().nodes() {
                    if layerstack_bindings::arc_name(node.arc_kind()) != kind
                        || node.site().display(store.paths(), store.tokens()) != site
                    {
                        continue;
                    }
                    if let Some(target) = prim.edit_target_for_occurrence(id, &layer, offset) {
                        if found.as_ref().is_some_and(|prev| prev != &target) {
                            return Err(Failure::argument("ambiguous composition arc target"));
                        }
                        found = Some(target);
                    }
                }
                found.map(LsEditTarget).ok_or_else(stale)
            })
        })
    }
}

/// Selects a direct variant spec in a local layer, using that layer's time domain.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_variant_edit_target(
    stage: *const LsStage,
    layer: *const LsLayer,
    site: LsString,
    out: *mut *mut LsEditTarget,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let store = doc.store();
                let site = SpecPath::parse(site.text()?, store.tokens(), store.paths())
                    .map_err(|_| Failure::argument("expected a variant spec path"))?;
                if !site.has_variant_selections() || site.property().is_some() {
                    return Err(Failure::argument("expected a variant prim spec path"));
                }
                doc.view()
                    .edit_target_for_variant(&handle(layer)?.0, &site)
                    .map(LsEditTarget)
                    .ok_or_else(|| {
                        Failure::new(
                            INVALID_ARGUMENT,
                            "layer.outside_stack",
                            "expected a local layer of this stage",
                        )
                    })
            })
        })
    }
}

/// Returns an independent handle to the layer that receives writes.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_target_layer(
    target: *const LsEditTarget,
    out: *mut *mut LsLayer,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            handle(target)?
                .0
                .layer_handle()
                .cloned()
                .map(LsLayer)
                .ok_or_else(|| Failure::argument("unbound target"))
        })
    }
}

/// Returns the mapped UTF-8 spec path, empty for a path outside the target.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_map_to_spec_path(
    stage: *const LsStage,
    target: *const LsEditTarget,
    path: LsString,
    out: *mut *mut LsBytes,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let target = &handle(target)?.0;
                let store = doc.store();
                target
                    .validate(doc.stage().stage(), store)
                    .map_err(document::target_error)?;
                let path = path.text()?;
                let mapped = if path.contains('.') {
                    let id = store
                        .try_property_path(path)
                        .map_err(|_| Failure::argument("expected an absolute property path"))?;
                    target.map_property_to_spec_path(id, store.paths())
                } else {
                    let id = store
                        .try_path(path)
                        .map_err(|_| Failure::argument("expected an absolute prim path"))?;
                    target.map_to_spec_path(id, store.paths())
                };
                Ok(LsBytes(
                    mapped
                        .map(|p| p.display(store.paths(), store.tokens()).into_bytes())
                        .unwrap_or_default(),
                ))
            })
        })
    }
}

/// Commits one batch after revalidating the target against the locked stage.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_apply_target(
    stage: *const LsStage,
    target: *const LsEditTarget,
    batch: *const LsEditBatch,
    out: *mut *mut LsReceipt,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let target = &handle(target)?.0;
                let layer = target
                    .layer_handle()
                    .ok_or_else(|| Failure::argument("unbound target"))?;
                let report = document::apply_target(doc, target, &handle(batch)?.0)?;
                Ok(LsReceipt::new(doc, layer, report))
            })
        })
    }
}

/// Releases the edit target.
///
/// # Safety
/// Pass a live owned target once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_target_free(target: *mut LsEditTarget) {
    if !target.is_null() {
        drop(unsafe { Box::from_raw(target) });
    }
}

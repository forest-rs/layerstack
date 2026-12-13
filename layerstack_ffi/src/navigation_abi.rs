// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "C inputs and owned navigation snapshots at the ABI boundary"
)]

use crate::{
    abi::{LsError, LsList, LsStage, LsString, call, handle, locked, output, owned},
    document::{self, OK},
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
                navigation::traverse(doc, Some(schema.text()?), 0).map(LsList)
            })
        })
    }
}

/// Depth-first traversal. An empty schema selects all matching prims.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_traverse(
    stage: *const LsStage,
    schema: LsString,
    flags: u32,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let name = schema.text()?;
                navigation::traverse(doc, (!name.is_empty()).then_some(name), flags).map(LsList)
            })
        })
    }
}

/// Composed traversal state at one prim, with zero/one fields.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsPrimStatus {
    /// Active throughout its ancestry.
    pub active: u32,
    /// Required payloads are loaded.
    pub loaded: u32,
    /// Defined throughout its ancestry.
    pub defined: u32,
    /// A class or a descendant of one.
    pub is_abstract: u32,
    /// A native instance root.
    pub instance: u32,
    /// A descendant of an instance root.
    pub instance_proxy: u32,
}

/// Reads the flags used by traversal in one call.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_prim_status(
    stage: *const LsStage,
    path: LsString,
    out: *mut LsPrimStatus,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            locked(handle(stage)?, |doc| {
                let status = navigation::prim(doc, path.text()?)?.status();
                output(
                    out,
                    LsPrimStatus {
                        active: status.active.into(),
                        loaded: status.loaded.into(),
                        defined: status.defined.into(),
                        is_abstract: status.abstract_.into(),
                        instance: status.instance.into(),
                        instance_proxy: status.instance_proxy.into(),
                    },
                )
            })
        })
    }
}

/// Owned native prototype groups. Each group holds its instance roots.
#[derive(Debug)]
pub struct LsPrototypes(Vec<LsList>);

/// Snapshots native prototype groups in first-instance traversal order.
/// Group indices are local to this snapshot (AOUSD Core §11.3.3).
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_prototypes(
    stage: *const LsStage,
    out: *mut *mut LsPrototypes,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let store = doc.store();
                let groups = doc
                    .stage()
                    .stage()
                    .prototypes()
                    .map(|prototype| {
                        LsList(
                            prototype
                                .instances()
                                .iter()
                                .map(|&path| {
                                    (store.paths().display(path, store.tokens()), String::new())
                                })
                                .collect(),
                        )
                    })
                    .collect();
                Ok(LsPrototypes(groups))
            })
        })
    }
}

/// Returns the number of prototypes in this snapshot.
///
/// # Safety
/// Pass a live snapshot or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_prototypes_count(groups: *const LsPrototypes) -> usize {
    unsafe { groups.as_ref() }.map_or(0, |groups| groups.0.len())
}

/// Borrows the root paths sharing one prototype. Never free the list separately.
///
/// # Safety
/// Keep the snapshot alive until finished reading the list and its entries.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_prototypes_instances(
    groups: *const LsPrototypes,
    index: usize,
    out: *mut *const LsList,
) -> u32 {
    let Some(group) = unsafe { groups.as_ref() }.and_then(|g| g.0.get(index)) else {
        return document::NOT_FOUND;
    };
    unsafe { output(out, std::ptr::from_ref(group)) }.map_or_else(|e| e.status, |()| OK)
}

/// Frees a snapshot and all its borrowed lists.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_prototypes_free(groups: *mut LsPrototypes) {
    if !groups.is_null() {
        drop(unsafe { Box::from_raw(groups) });
    }
}

/// Direct children in composed order, using the traversal flags.
///
/// # Safety
/// Follow the input and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_children(
    stage: *const LsStage,
    path: LsString,
    flags: u32,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                navigation::children(doc, path.text()?, flags).map(LsList)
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

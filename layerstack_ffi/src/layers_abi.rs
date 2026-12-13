// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "the C ABI copies layer descriptors at the boundary"
)]

use crate::{
    abi::{LsError, LsLayer, LsList, LsStage, LsString, handle, input_slice, locked, owned},
    document::{self, Failure, INVALID_ARGUMENT, NOT_FOUND, OK, Operation},
    edit_abi::{LsEditBatch, append},
    load_abi::LsLoadReport,
};
use layerstack::{InMemoryStore, Layer, LayerId, PayloadLoadRules, SublayerEntry};
use layerstack_schemas::TypedSchema;
use std::sync::Arc;

/// Options copied when opening a stage. Zero initialization selects the defaults.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LsOpenOptions {
    /// Alternating name and base strings, in dependency order.
    pub schemas: *const LsString,
    /// Number of name/base pairs.
    pub schema_count: usize,
    /// Bit 0 requests an anonymous session, bit 1 starts with payloads unloaded.
    pub flags: u32,
}

/// Open a new, file-backed or host-backed stage with a stage-local schema registry.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_open_with_options(
    source: u32,
    identifier: LsString,
    data: *const u8,
    length: usize,
    options: LsOpenOptions,
    out: *mut *mut LsStage,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            if options.flags & !3 != 0 || (source != 2 && length != 0) {
                return Err(Failure::argument("invalid stage options or source bytes"));
            }
            let count = options
                .schema_count
                .checked_mul(2)
                .ok_or_else(|| Failure::argument("too many schemas"))?;
            let schemas = input_slice(options.schemas, count)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    Ok(TypedSchema {
                        name: pair[0].text()?.to_owned(),
                        base: pair[1].text()?.to_owned(),
                    })
                })
                .collect::<Result<Vec<_>, Failure>>()?;
            let mut store = InMemoryStore::default();
            let mut config = layerstack_io::OpenOptions::default();
            config.stage.schemas = Some(Arc::new(
                layerstack_schemas::openusd_with_schemas(&schemas, store.tokens())
                    .map_err(Failure::argument)?,
            ));
            // AOUSD Core §10.3.1: a session is stronger than the root, outside its saved stack.
            if options.flags & 1 != 0 {
                let id = LayerId(1);
                store.insert_layer(Layer::new(id));
                config.stage.session_layer = Some(id);
            }
            if options.flags & 2 != 0 {
                config.stage.load_rules = PayloadLoadRules::load_none();
            }
            config.store = Some(store);
            let name = identifier.text()?;
            Ok(LsStage::new(match source {
                0 => document::create(name, config)?,
                1 => document::open_file(name, config)?,
                2 => document::open_bytes(name, input_slice(data, length)?, config)?,
                _ => return Err(Failure::argument("unknown stage source")),
            }))
        })
    }
}

/// Select the stage's session layer. Absent unless requested at open.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_session_layer(
    stage: *const LsStage,
    out: *mut *mut LsLayer,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                doc.view().session_layer().map(LsLayer).ok_or_else(|| {
                    Failure::missing("layer.no_session", "stage has no session layer")
                })
            })
        })
    }
}

/// List muted storage identifiers, including assets muted before loading.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_muted_layers(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(
                    doc.muted_identifiers()
                        .into_iter()
                        .map(|name| (name.to_owned(), String::new()))
                        .collect(),
                ))
            })
        })
    }
}

/// Mute or unmute one root-anchored identifier and load newly requested assets.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_set_muted(
    stage: *const LsStage,
    name: LsString,
    muted: u32,
    out: *mut *mut LsLoadReport,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let name = name.text()?;
                if name.is_empty() || muted > 1 {
                    return Err(Failure::argument("expected an identifier and a boolean"));
                }
                let result = if muted == 1 {
                    let id = doc.layer_named(name)?;
                    doc.mute_and_unmute_layers(&[id], &[])
                } else if let Some(id) = doc.find_layer_named(name)? {
                    doc.mute_and_unmute_layers(&[], &[id])
                } else {
                    Ok(false)
                };
                result.map_err(|e| Failure::argument(e.to_string()))?;
                reload(doc)
            })
        })
    }
}

pub(crate) fn reload(doc: &mut document::Document) -> Result<LsLoadReport, Failure> {
    doc.synchronize();
    let report = doc.load_requested_assets_with_failures()?;
    Ok(LsLoadReport::new(doc, report))
}

/// An authored sublayer. The asset is borrowed from the snapshot or caller.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsSublayer {
    /// Authored asset path.
    pub asset: LsString,
    /// Time translation in the parent layer.
    pub offset: f64,
    /// Positive time scale.
    pub scale: f64,
}

/// Detached snapshot in authored order.
#[derive(Debug)]
pub struct LsSublayers(Vec<SublayerEntry>);

/// Read sublayers even if the selected layer is currently muted.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_sublayers(
    stage: *const LsStage,
    layer: *const LsLayer,
    out: *mut *mut LsSublayers,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let layer = handle(layer)?
                    .0
                    .resolve(doc.store())
                    .ok_or_else(|| Failure::argument("foreign layer"))?;
                Ok(LsSublayers(layer.sublayers().to_vec()))
            })
        })
    }
}

/// Read the entry count.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_sublayers_count(owner: *const LsSublayers) -> usize {
    unsafe { owner.as_ref().map_or(0, |s| s.0.len()) }
}

/// Borrow an entry until the snapshot is freed.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_sublayers_get(
    owner: *const LsSublayers,
    index: usize,
    out: *mut LsSublayer,
) -> u32 {
    unsafe {
        let (Some(owner), Some(out)) = (owner.as_ref(), out.as_mut()) else {
            return INVALID_ARGUMENT;
        };
        let Some(e) = owner.0.get(index) else {
            return NOT_FOUND;
        };
        *out = LsSublayer {
            asset: LsString::view(e.asset_path.as_deref().unwrap_or_default().as_bytes()),
            offset: e.offset.offset,
            scale: e.offset.scale,
        };
        OK
    }
}

/// Free a sublayer snapshot.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_sublayers_free(owner: *mut LsSublayers) {
    if !owner.is_null() {
        unsafe {
            drop(Box::from_raw(owner));
        }
    }
}

/// Replace the list as one reversible edit. An empty list removes all sublayers.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_sublayers(
    batch: *mut LsEditBatch,
    entries: *const LsSublayer,
    count: usize,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, LsString::view(b"/"), error, || {
            let entries = input_slice(entries, count)?
                .iter()
                .map(|e| {
                    let asset = e.asset.text()?;
                    if asset.is_empty() {
                        return Err(Failure::argument("empty sublayer path"));
                    }
                    Ok((asset.to_owned(), document::layer_offset(e.offset, e.scale)?))
                })
                .collect::<Result<_, Failure>>()?;
            Ok(Operation::Sublayers(entries))
        })
    }
}

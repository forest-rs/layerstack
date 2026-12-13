// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Owned operation batches and stage-bound, single-use inverses.
#![allow(unsafe_code, reason = "the C ABI owns opaque edit and receipt handles")]

use crate::shading_edit::Write;
use layerstack_schemas::{BindingStrength, shading::ConnectionModification};
use std::sync::Mutex;

use layerstack::{LayerHandle, PropertyType, Transaction};
use layerstack_io::ApplyReport;

use crate::{
    abi::{
        LsError, LsLayer, LsScalar, LsStage, LsString, LsTime, call, handle, input_slice, locked,
        output, owned,
    },
    document::{
        self, AttributeReset, Document, Edit, Failure, INVALID_ARGUMENT, NOT_FOUND, OK, Operation,
    },
    load_abi::LsLoadReport,
    numeric_abi::LsNumeric,
};

/// A reusable batch that owns its strings and shares immutable numeric storage.
#[derive(Debug, Default)]
pub struct LsEditBatch(pub(crate) Vec<Edit>);

/// Creates an empty edit batch.
///
/// # Safety
/// See `include/layerstack.h` for the ownership contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_batch_create(
    out: *mut *mut LsEditBatch,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { owned(out, error, || Ok(LsEditBatch::default())) }
}

// The caller gives each append exclusive access. Copy before publishing so
// an invalid argument leaves the previous prefix of the batch intact.
pub(crate) unsafe fn append(
    batch: *mut LsEditBatch,
    path: LsString,
    error: *mut *mut LsError,
    make: impl FnOnce() -> Result<Operation, Failure>,
) -> u32 {
    unsafe {
        call(error, || {
            let batch = batch
                .as_mut()
                .ok_or_else(|| Failure::argument("expected a batch"))?;
            let path = path.text()?;
            let operation = make().map_err(|error| error.at_edit(batch.0.len(), path))?;
            batch.0.push(Edit {
                path: path.to_owned(),
                operation,
            });
            Ok(())
        })
    }
}

/// Defines a typed or untyped prim and its undefined ancestors.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_define_prim(
    batch: *mut LsEditBatch,
    path: LsString,
    schema: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Define(schema.text()?.to_owned()))
        })
    }
}

/// Adds an external reference. An empty target selects the asset's default prim.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_add_reference(
    batch: *mut LsEditBatch,
    path: LsString,
    asset: LsString,
    target: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { append_arc(batch, path, asset, target, false, error) }
}

/// Adds an external payload. An empty target selects the asset's default prim.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_add_payload(
    batch: *mut LsEditBatch,
    path: LsString,
    asset: LsString,
    target: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { append_arc(batch, path, asset, target, true, error) }
}

unsafe fn append_arc(
    batch: *mut LsEditBatch,
    path: LsString,
    asset: LsString,
    target: LsString,
    payload: bool,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let asset = asset.text()?;
            if asset.is_empty() {
                return Err(Failure::argument("expected an external asset path"));
            }
            Ok(Operation::Arc(document::ArcEdit {
                payload,
                asset: asset.to_owned(),
                source: target.text()?.to_owned(),
                offset: layerstack::LayerOffset::IDENTITY,
                add: Some(layerstack::ListPosition::BackOfPrepend),
            }))
        })
    }
}

/// Selects a variant. An empty variant clears the local selection.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_variant_selection(
    batch: *mut LsEditBatch,
    path: LsString,
    set: LsString,
    variant: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let set = set.text()?;
            if set.is_empty() {
                return Err(Failure::argument("expected a variant set name"));
            }
            Ok(Operation::VariantSelection(
                set.to_owned(),
                variant.text()?.to_owned(),
            ))
        })
    }
}

/// Sets the local, unsuffixed translate op at default time or a stage time sample.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_translate(
    batch: *mut LsEditBatch,
    path: LsString,
    time: LsTime,
    x: f64,
    y: f64,
    z: f64,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            if ![x, y, z].into_iter().all(f64::is_finite) {
                return Err(Failure::argument("expected a finite translation"));
            }
            Ok(Operation::Translate(time.read()?, [x, y, z]))
        })
    }
}

/// Makes the named top-level prim the root layer's default prim.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_default_prim(
    batch: *mut LsEditBatch,
    path: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe { append(batch, path, error, || Ok(Operation::DefaultPrim)) }
}

/// Sets the stage up axis to Y or Z.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_up_axis(
    batch: *mut LsEditBatch,
    axis: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, LsString::view(b"/"), error, || {
            let axis = match axis.text()? {
                "Y" => layerstack::UpAxis::Y,
                "Z" => layerstack::UpAxis::Z,
                _ => return Err(Failure::argument("upAxis must be Y or Z")),
            };
            Ok(Operation::UpAxis(axis))
        })
    }
}

/// Sets the positive, finite number of meters per scene unit.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_meters_per_unit(
    batch: *mut LsEditBatch,
    meters: f64,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, LsString::view(b"/"), error, || {
            if !meters.is_finite() || meters <= 0.0 {
                return Err(Failure::argument(
                    "metersPerUnit must be finite and positive",
                ));
            }
            Ok(Operation::MetersPerUnit(meters))
        })
    }
}

/// Applies an API schema. Use an empty instance for single-apply APIs.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_apply_api(
    batch: *mut LsEditBatch,
    path: LsString,
    schema: LsString,
    instance: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let name = instance.text()?;
            Ok(Operation::ApplyApi(
                schema.text()?.to_owned(),
                (!name.is_empty()).then(|| name.to_owned()),
            ))
        })
    }
}

fn shading(write: Write) -> Operation {
    Operation::Shading(Box::new(write))
}

fn shader_type(name: &str) -> Result<PropertyType, Failure> {
    PropertyType::parse(name).map_err(|_| Failure::argument("unknown shading property type"))
}

/// Binds a material for one purpose, applying the binding API if needed.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_bind_material(
    batch: *mut LsEditBatch,
    path: LsString,
    material: LsString,
    purpose: LsString,
    strength: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let strength = match strength.text()? {
                "" => None,
                "strongerThanDescendants" => Some(BindingStrength::StrongerThanDescendants),
                "weakerThanDescendants" => Some(BindingStrength::WeakerThanDescendants),
                _ => return Err(Failure::argument("unknown material binding strength")),
            };
            Ok(shading(Write::Bind {
                material: material.text()?.into(),
                purpose: purpose.text()?.into(),
                strength,
            }))
        })
    }
}

/// Blocks the direct binding for one purpose.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_unbind_material(
    batch: *mut LsEditBatch,
    path: LsString,
    purpose: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(shading(Write::Unbind(purpose.text()?.into())))
        })
    }
}

/// Creates or validates an input and sets a scalar in one operation.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_shader_input(
    batch: *mut LsEditBatch,
    path: LsString,
    ty: LsString,
    time: LsTime,
    value: LsScalar,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(shading(Write::Scalar(
                shader_type(ty.text()?)?,
                time.read()?,
                value.read()?,
            )))
        })
    }
}

/// Creates or validates an input using the value's numeric type.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_shader_input_numeric(
    batch: *mut LsEditBatch,
    path: LsString,
    time: LsTime,
    value: *const LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(shading(Write::Numeric(
                time.read()?,
                handle(value)?.0.clone(),
            )))
        })
    }
}

/// Declares or validates an input or output without setting a value.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_create_port(
    batch: *mut LsEditBatch,
    path: LsString,
    ty: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(shading(Write::Declare(shader_type(ty.text()?)?)))
        })
    }
}

/// Connects two shading properties with the given list operation.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_connect_to_source(
    batch: *mut LsEditBatch,
    path: LsString,
    source: LsString,
    ty: LsString,
    mode: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let mode = match mode.text()? {
                "replace" => ConnectionModification::Replace,
                "prepend" => ConnectionModification::Prepend,
                "append" => ConnectionModification::Append,
                _ => return Err(Failure::argument("unknown connection modification")),
            };
            let ty = match ty.text()? {
                "" => None,
                name => Some(shader_type(name)?),
            };
            Ok(shading(Write::Connect {
                source: source.text()?.into(),
                ty,
                mode,
            }))
        })
    }
}

/// Disconnects one source or all sources when source is empty.
///
/// # Safety
/// Follow the batch ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_disconnect_source(
    batch: *mut LsEditBatch,
    path: LsString,
    source: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let source = source.text()?;
            Ok(shading(Write::Disconnect(
                (!source.is_empty()).then(|| source.to_owned()),
            )))
        })
    }
}

/// Remove the local default or one sample at stage time.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_clear_value(
    batch: *mut LsEditBatch,
    path: LsString,
    time: LsTime,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Reset(AttributeReset::ClearValue(time.read()?)))
        })
    }
}

/// Remove the local default, time samples and spline, revealing weaker opinions.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_clear_attribute(
    batch: *mut LsEditBatch,
    path: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Reset(AttributeReset::ClearAttribute))
        })
    }
}

/// Replace local values and animation with a value block.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_block_value(
    batch: *mut LsEditBatch,
    path: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Reset(AttributeReset::BlockValue))
        })
    }
}

/// Suppress weaker animation while allowing a weaker static default.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_block_animation(
    batch: *mut LsEditBatch,
    path: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Reset(AttributeReset::BlockAnimation))
        })
    }
}

/// Sets a scalar default or stage-time sample.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_scalar(
    batch: *mut LsEditBatch,
    path: LsString,
    time: LsTime,
    value: LsScalar,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::SetScalar(time.read()?, value.read()?))
        })
    }
}

/// Sets a typed numeric default or stage-time sample.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_numeric(
    batch: *mut LsEditBatch,
    path: LsString,
    time: LsTime,
    value: *const LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::SetNumeric(
                time.read()?,
                handle(value)?.0.clone(),
            ))
        })
    }
}

/// Optional index sidecar. A present descriptor can have zero indices.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsPrimvarIndices {
    /// Source indices, copied before returning.
    pub data: *const i32,
    /// Number of signed indices.
    pub count: usize,
}

/// Authors a numeric primvar default, interpolation, element size and optional indices.
///
/// # Safety
/// See `include/layerstack.h`. The indices descriptor may be null. When
/// present, its data must be readable for the supplied number of elements.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_primvar(
    batch: *mut LsEditBatch,
    path: LsString,
    name: LsString,
    value: *const LsNumeric,
    interpolation: LsString,
    element_size: i32,
    indices: *const LsPrimvarIndices,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let indices = if indices.is_null() {
                None
            } else {
                let view = handle(indices)?;
                Some(std::sync::Arc::new(
                    input_slice(view.data, view.count)?.to_vec(),
                ))
            };
            Ok(Operation::SetPrimvar(Box::new(crate::primvar::Write {
                name: name.text()?.into(),
                value: handle(value)?.0.clone(),
                interpolation: interpolation.text()?.into(),
                element_size,
                indices,
            })))
        })
    }
}

/// Declares an attribute on an existing or newly defined prim.
///
/// # Safety
/// The caller has exclusive access to the batch and follows `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_create_attribute(
    batch: *mut LsEditBatch,
    path: LsString,
    type_name: LsString,
    uniform: u32,
    custom: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            if uniform > 1 || custom > 1 {
                return Err(Failure::argument("expected boolean qualifiers"));
            }
            let ty = PropertyType::parse(type_name.text()?)
                .map_err(|_| Failure::argument("unknown attribute type"))?;
            Ok(Operation::CreateAttribute(ty, uniform != 0, custom != 0))
        })
    }
}

/// An edit receipt owns its report and inverse independently of the stage.
#[derive(Debug)]
pub struct LsReceipt {
    target: LayerHandle,
    inverse: Mutex<Option<Transaction>>,
    written: Vec<u64>,
    changes: crate::impact::Changes,
    load: LsLoadReport,
}

impl LsReceipt {
    pub(crate) fn new(doc: &Document, target: &LayerHandle, report: ApplyReport) -> Self {
        let store = doc.store();
        let tokens = store.tokens();
        let paths = store.paths();
        let applied = report.applied;
        Self {
            target: target.clone(),
            inverse: Mutex::new(Some(applied.inverse)),
            written: applied.layers.iter().map(|layer| layer.id().0).collect(),
            changes: crate::impact::Changes::new(applied.changes, paths, tokens),
            load: LsLoadReport::new(doc, report.loaded),
        }
    }
}

/// Applies the complete batch in one local-layer transaction.
///
/// # Safety
/// The inputs must stay live and immutable for this call. See `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_apply(
    stage: *const LsStage,
    layer: *const LsLayer,
    batch: *const LsEditBatch,
    out: *mut *mut LsReceipt,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let layer = &handle(layer)?.0;
                let report = document::apply_edits(doc, layer, &handle(batch)?.0)?;
                Ok(LsReceipt::new(doc, layer, report))
            })
        })
    }
}

/// Applies the guarded inverse. The returned receipt can redo the edit.
///
/// # Safety
/// See `include/layerstack.h` for the handle contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_undo(
    stage: *const LsStage,
    receipt: *const LsReceipt,
    out: *mut *mut LsReceipt,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let receipt = handle(receipt)?;
                if !receipt.target.belongs_to(doc.store()) {
                    return Err(Failure::new(
                        INVALID_ARGUMENT,
                        "receipt.affinity",
                        "receipt belongs to a different stage",
                    ));
                }
                let mut inverse = receipt
                    .inverse
                    .lock()
                    .map_err(|_| Failure::argument("invalid receipt"))?;
                let txn = inverse.as_ref().ok_or_else(|| {
                    Failure::new(
                        INVALID_ARGUMENT,
                        "receipt.released",
                        "receipt already undone",
                    )
                })?;
                let result = document::commit(doc, txn, &[], &[]);
                if result.is_ok()
                    || result
                        .as_ref()
                        .is_err_and(|error| error.status == document::APPLIED_LOAD_FAILED)
                {
                    *inverse = None;
                }
                Ok(LsReceipt::new(doc, &receipt.target, result?))
            })
        })
    }
}

/// Receipt data borrowed until the receipt is freed.
#[repr(C)]
#[derive(Debug)]
pub struct LsReceiptView {
    /// Document-local ID of the layer receiving the edits.
    pub target: u64,
    /// Written layer IDs in first-write order.
    pub written: *const u64,
    /// Number of written layer IDs.
    pub written_count: usize,
    /// Number of change records.
    pub change_count: usize,
    /// Evidence for dependency loading after this transaction.
    pub load: *const LsLoadReport,
}

/// One changed path and optional USD field.
#[repr(C)]
#[derive(Debug)]
pub struct LsChange {
    /// Change category documented in the C header.
    pub kind: LsString,
    /// Absolute scene path.
    pub path: LsString,
    /// Field name, empty for structural changes.
    pub field: LsString,
}

/// Borrows the receipt's changes and dependency work.
///
/// # Safety
/// See `include/layerstack.h` for the lifetime contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_receipt_view(
    receipt: *const LsReceipt,
    out: *mut LsReceiptView,
) -> u32 {
    let Ok(receipt) = (unsafe { handle(receipt) }) else {
        return INVALID_ARGUMENT;
    };
    unsafe {
        output(
            out,
            LsReceiptView {
                target: receipt.target.id().0,
                written: receipt.written.as_ptr(),
                written_count: receipt.written.len(),
                change_count: receipt.changes.rows.len(),
                load: &receipt.load,
            },
        )
    }
    .map_or_else(|e| e.status, |()| OK)
}

/// Queries a prim or property using only the receipt's captured changes.
///
/// # Safety
/// See `include/layerstack.h` for the lifetime contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_receipt_impact(
    receipt: *const LsReceipt,
    path: LsString,
    out: *mut crate::LsChangeImpact,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            output(out, handle(receipt)?.changes.impact(path.text()?)?)
        })
    }
}

/// Borrows a change by zero-based index.
///
/// # Safety
/// See `include/layerstack.h` for the lifetime contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_receipt_change(
    receipt: *const LsReceipt,
    index: usize,
    out: *mut LsChange,
) -> u32 {
    let Ok(receipt) = (unsafe { handle(receipt) }) else {
        return INVALID_ARGUMENT;
    };
    let Some((kind, path, field)) = receipt.changes.rows.get(index) else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsChange {
                kind: LsString::view(kind.as_bytes()),
                path: LsString::view(path.as_bytes()),
                field: LsString::view(field.as_bytes()),
            },
        )
    }
    .map_or_else(|e| e.status, |()| OK)
}

/// Releases the owned handle. Null is accepted.
///
/// # Safety
/// Pass a live handle exactly once after all borrows finish.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_batch_free(value: *mut LsEditBatch) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Releases the owned handle. Null is accepted.
///
/// # Safety
/// Pass a live handle exactly once after all borrows finish.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_receipt_free(value: *mut LsReceipt) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// One authored arc, in the destination layer's coordinates.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsArcEdit {
    /// External asset or empty for an internal arc.
    pub asset: LsString,
    /// Prim path or empty for the default prim.
    pub source: LsString,
    /// Time translation.
    pub offset: f64,
    /// Positive time scale.
    pub scale: f64,
    /// Reference (0) or payload (1).
    pub payload: u32,
    /// List position or 4 to remove the matching arc.
    pub action: u32,
}

/// Add or remove one reference or payload.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_arc(
    batch: *mut LsEditBatch,
    path: LsString,
    arc: LsArcEdit,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            if arc.payload > 1 {
                return Err(Failure::argument("invalid arc kind"));
            }
            Ok(Operation::Arc(document::ArcEdit {
                asset: arc.asset.text()?.to_owned(),
                source: arc.source.text()?.to_owned(),
                offset: document::layer_offset(arc.offset, arc.scale)?,
                payload: arc.payload == 1,
                add: if arc.action == 4 {
                    None
                } else {
                    Some(crate::path_list_abi::position(arc.action)?)
                },
            }))
        })
    }
}

/// Clear one local arc list.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_clear_arcs(
    batch: *mut LsEditBatch,
    path: LsString,
    payload: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || match payload {
            0 | 1 => Ok(Operation::ClearArcs(payload == 1)),
            _ => Err(Failure::argument("invalid arc kind")),
        })
    }
}

/// Author or clear the prim's active opinion.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_active(
    batch: *mut LsEditBatch,
    path: LsString,
    value: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Active(match value {
                0 | 1 => Some(value == 1),
                2 => None,
                _ => return Err(Failure::argument("invalid opinion")),
            }))
        })
    }
}

/// Author or clear the prim's instanceable opinion.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_instanceable(
    batch: *mut LsEditBatch,
    path: LsString,
    value: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Instanceable(match value {
                0 | 1 => Some(value == 1),
                2 => None,
                _ => return Err(Failure::argument("invalid opinion")),
            }))
        })
    }
}

/// Add an empty variant without changing the selection.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_add_variant(
    batch: *mut LsEditBatch,
    path: LsString,
    set: LsString,
    name: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::AddVariant(
                set.text()?.to_owned(),
                name.text()?.to_owned(),
            ))
        })
    }
}

/// Remove an applied schema by its full authored name.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_remove_api(
    batch: *mut LsEditBatch,
    path: LsString,
    name: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::RemoveApi(name.text()?.to_owned()))
        })
    }
}

/// Declare a relationship without authoring a target list.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_create_relationship(
    batch: *mut LsEditBatch,
    path: LsString,
    custom: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || match custom {
            0 | 1 => Ok(Operation::CreateRelationship(custom == 1)),
            _ => Err(Failure::argument("invalid custom flag")),
        })
    }
}

/// Update the payload load rule for a prim and load newly requested assets.
///
/// # Safety
/// Follow the pointer and ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_set_payload_loaded(
    stage: *const LsStage,
    path: LsString,
    mode: u32,
    out: *mut *mut LsLoadReport,
    error: *mut *mut LsError,
) -> u32 {
    use layerstack::{LoadPolicy, PrimPathArg};
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let store = doc.store();
                let path = path.text()?;
                let id = path
                    .intern_prim_path(store.paths(), store.tokens())
                    .map_err(|e| Failure::argument(e.to_string()))?;
                let (store, live) = doc.parts_mut();
                // AOUSD Core §10.3.2.2, UsdStage::Load / Unload.
                let result = match mode {
                    0 => live.load_and_unload(store, &[], &[id], LoadPolicy::WithDescendants),
                    1 => live.load_and_unload(store, &[id], &[], LoadPolicy::WithDescendants),
                    2 => live.load_and_unload(store, &[id], &[], LoadPolicy::WithoutDescendants),
                    _ => return Err(Failure::argument("invalid load mode")),
                };
                if let Some((_, why)) = result.refused.first() {
                    return Err(Failure::new(INVALID_ARGUMENT, why.code(), path));
                }
                crate::layers_abi::reload(doc)
            })
        })
    }
}

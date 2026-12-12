// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "the numeric ABI borrows buffers supplied by foreign callers"
)]

use std::ffi::c_void;

use crate::{
    abi::{
        LsError, LsLayer, LsScalar, LsStage, LsString, LsTime, call, handle, input_slice, locked,
        output, owned,
    },
    document::{self, Edit, EditValue, Failure, INVALID_ARGUMENT, OK, Scalar},
    numeric::{self, Components, Numeric, Storage},
};

/// Owned numeric value, opaque to C callers.
#[derive(Debug)]
pub struct LsNumeric(Numeric);

/// A borrowed native-endian numeric buffer and its USD layout.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsNumericView {
    /// Declared USD type, including its role and array suffix.
    pub type_name: LsString,
    /// Packed native scalars. Read only, valid while the numeric owner lives.
    pub data: *const c_void,
    /// Number of logical values (one for a scalar, vector, or matrix).
    pub element_count: usize,
    /// Number of scalar components in each logical value.
    pub components: usize,
    /// Vector width or matrix row count; zero for a scalar element.
    pub dimension0: usize,
    /// Matrix column count, or zero for a scalar or vector element.
    pub dimension1: usize,
    /// Storage discriminator from `enum ls_numeric_kind`.
    pub scalar_kind: u32,
    /// One for an array, zero for a single value.
    pub is_array: u32,
}

/// Value operation in an atomic mixed batch.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValueEdit {
    /// Absolute property path in stage space.
    pub path: LsString,
    /// Default or finite stage time code.
    pub time: LsTime,
    /// 1 for an inline scalar, 2 for an owned numeric value handle.
    pub kind: u32,
    /// The data for an inline scalar edit.
    pub scalar: LsScalar,
    /// The borrowed handle for a numeric edit.
    pub numeric: *const LsNumeric,
}

/// One operation in an ordered stage edit batch.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsStageEdit {
    /// Operation discriminator from `enum ls_stage_edit_kind`.
    pub kind: u32,
    /// Absolute stage prim or property path, according to `kind`.
    pub path: LsString,
    /// Typed prim or applied API name for a schema operation.
    pub schema: LsString,
    /// Multiple-apply API instance name. Empty when there is no instance.
    pub instance: LsString,
    /// Default or finite stage time code for a value operation.
    pub time: LsTime,
    /// Data for an inline scalar edit.
    pub scalar: LsScalar,
    /// Borrowed handle for a numeric edit.
    pub numeric: *const LsNumeric,
}

enum ParsedValue<'a> {
    Scalar(Scalar),
    Numeric(&'a Numeric),
}

enum ParsedEdit<'a> {
    Value(&'a str, layerstack::Time, ParsedValue<'a>),
    DefinePrim(&'a str, &'a str),
    ApplySchema(&'a str, &'a str, Option<&'a str>),
}

impl ParsedEdit<'_> {
    fn edit(&self) -> Edit<'_> {
        match self {
            Self::Value(path, time, value) => Edit::SetValue(path, *time, value.edit()),
            Self::DefinePrim(path, schema) => Edit::DefinePrim(path, schema),
            Self::ApplySchema(path, schema, instance) => Edit::ApplySchema(path, schema, *instance),
        }
    }
}

impl ParsedValue<'_> {
    fn edit(&self) -> EditValue<'_> {
        match self {
            Self::Scalar(value) => EditValue::Scalar(value),
            Self::Numeric(value) => EditValue::Numeric(value),
        }
    }
}

/// Creates an owned numeric value from a packed buffer.
///
/// # Safety
/// The data pointer must reference `scalar_count` initialized scalars
/// with the declared kind and natural alignment. See `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_numeric_create(
    type_name: LsString,
    scalar_kind: u32,
    data: *const c_void,
    scalar_count: usize,
    out: *mut *mut LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let property_type = numeric::parse_type(type_name.text()?)?;
            let scalar = Storage::from_code(scalar_kind)?;
            numeric::validate(&property_type, scalar, scalar_count)?;
            let bools;
            let components = match scalar {
                Storage::Bool => {
                    let bits = input_slice::<u8>(data.cast(), scalar_count)?;
                    if bits.iter().any(|&value| value > 1) {
                        return Err(Failure::argument("boolean bytes must be zero or one"));
                    }
                    bools = bits.iter().map(|&value| value != 0).collect::<Vec<_>>();
                    Components::Bool(&bools)
                }
                Storage::U8 => Components::U8(input_slice(data.cast(), scalar_count)?),
                Storage::I32 => Components::I32(input_slice(data.cast(), scalar_count)?),
                Storage::U32 => Components::U32(input_slice(data.cast(), scalar_count)?),
                Storage::I64 => Components::I64(input_slice(data.cast(), scalar_count)?),
                Storage::U64 => Components::U64(input_slice(data.cast(), scalar_count)?),
                Storage::HalfBits => Components::HalfBits(input_slice(data.cast(), scalar_count)?),
                Storage::F32 => Components::F32(input_slice(data.cast(), scalar_count)?),
                Storage::F64 => Components::F64(input_slice(data.cast(), scalar_count)?),
            };
            Ok(LsNumeric(Numeric::from_components(
                property_type,
                components,
            )?))
        })
    }
}

/// Reads a composed numeric value. Native arrays keep their shared owner.
///
/// # Safety
/// The caller must honor the pointer and lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_read_numeric(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsNumeric,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsNumeric(numeric::read(doc, path.text()?, time.read()?)?))
            })
        })
    }
}

/// Gets a read-only view valid until the numeric value is freed.
///
/// # Safety
/// The caller must honor the pointer and lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_numeric_view(value: *const LsNumeric, out: *mut LsNumericView) -> u32 {
    let Some(value) = (unsafe { value.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let numeric = &value.0;
    let layout = numeric.layout;
    let view = LsNumericView {
        type_name: LsString::view(numeric.property_type.type_name().as_bytes()),
        data: numeric.data().pointer(),
        element_count: layout.elements,
        components: layout.components,
        dimension0: layout.dimensions.first().copied().unwrap_or(0),
        dimension1: layout.dimensions.get(1).copied().unwrap_or(0),
        scalar_kind: layout.storage as u32,
        is_array: u32::from(numeric.property_type.is_array()),
    };
    unsafe { output(out, view) }.map_or_else(|error| error.status, |()| OK)
}

/// Applies defaults and time samples as one transaction on a local layer.
///
/// # Safety
/// The batch, strings, and numeric handles must live for the entire call.
/// See `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_apply_values(
    stage: *const LsStage,
    layer: *const LsLayer,
    edits: *const LsValueEdit,
    count: usize,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            let edits = input_slice(edits, count)?
                .iter()
                .map(|edit| {
                    let value = match edit.kind {
                        1 => ParsedValue::Scalar(edit.scalar.read()?),
                        2 => ParsedValue::Numeric(&handle(edit.numeric)?.0),
                        _ => return Err(Failure::argument("unknown value edit kind")),
                    };
                    Ok((edit.path.text()?, edit.time.read()?, value))
                })
                .collect::<Result<Vec<_>, Failure>>()?;
            locked(handle(stage)?, |doc| {
                document::apply_values(
                    doc,
                    &handle(layer)?.0,
                    edits
                        .iter()
                        .map(|(path, time, value)| (*path, *time, value.edit())),
                )
            })
        })
    }
}

/// Applies ordered schema and value operations in one transaction.
///
/// # Safety
/// The batch, strings, and numeric handles must live for the entire call.
/// See `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_apply_edits(
    stage: *const LsStage,
    layer: *const LsLayer,
    edits: *const LsStageEdit,
    count: usize,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            let edits = input_slice(edits, count)?
                .iter()
                .map(|edit| {
                    let path = edit.path.text()?;
                    Ok(match edit.kind {
                        1 => ParsedEdit::Value(
                            path,
                            edit.time.read()?,
                            ParsedValue::Scalar(edit.scalar.read()?),
                        ),
                        2 => ParsedEdit::Value(
                            path,
                            edit.time.read()?,
                            ParsedValue::Numeric(&handle(edit.numeric)?.0),
                        ),
                        3 => ParsedEdit::DefinePrim(path, edit.schema.text()?),
                        4 => {
                            let instance = edit.instance.text()?;
                            ParsedEdit::ApplySchema(
                                path,
                                edit.schema.text()?,
                                (!instance.is_empty()).then_some(instance),
                            )
                        }
                        _ => return Err(Failure::argument("unknown stage edit kind")),
                    })
                })
                .collect::<Result<Vec<_>, Failure>>()?;
            locked(handle(stage)?, |doc| {
                document::apply_edits(doc, &handle(layer)?.0, edits.iter().map(ParsedEdit::edit))
            })
        })
    }
}

/// Frees a numeric value. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer and lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_numeric_free(value: *mut LsNumeric) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "the numeric ABI borrows buffers supplied by foreign callers"
)]

use std::ffi::c_void;

use crate::{
    abi::{LsError, LsStage, LsString, LsTime, handle, input_slice, locked, output, owned},
    document::{Failure, INVALID_ARGUMENT, OK},
    numeric::{self, Components, Numeric, Storage},
};

/// Owned numeric value, opaque to C callers.
#[derive(Debug)]
pub struct LsNumeric(pub(crate) Numeric);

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
            let scalar = numeric::storage_from_code(scalar_kind)?;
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

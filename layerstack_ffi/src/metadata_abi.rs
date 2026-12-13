// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native metadata snapshots and edit operations.
#![allow(
    unsafe_code,
    reason = "foreign handles and borrowed views follow layerstack.h"
)]

use crate::{
    abi::{
        LsError, LsScalar, LsStage, LsString, LsValue, call, handle, input_slice, locked, output,
        owned,
    },
    document::{Failure, NOT_FOUND, OK, Operation},
    edit_abi::{LsEditBatch, append},
    metadata::{self, Payload, Write},
};

/// One borrowed dictionary entry. When reading, the parent owns both fields.
#[derive(Debug)]
#[repr(C)]
pub struct LsDictionaryEntry {
    /// UTF-8 literal key.
    pub key: LsString,
    /// A typed scalar or another dictionary.
    pub value: *const LsValue,
}

/// Constructs an owned metadata scalar with an explicit USD storage type.
///
/// # Safety
/// The caller follows the pointer and ownership contract in layerstack.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_scalar(
    kind: LsString,
    scalar: LsScalar,
    out: *mut *mut LsValue,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let kind = kind.text()?;
            let scalar = scalar.read()?;
            scalar.as_value(kind, &layerstack::TokenInterner::default())?;
            Ok(LsValue(kind.to_owned(), Payload::Scalar(scalar)))
        })
    }
}

/// Copies entries into an owned dictionary. Duplicate keys are rejected.
///
/// # Safety
/// Input entries and all their children must remain live during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_dictionary(
    entries: *const LsDictionaryEntry,
    count: usize,
    out: *mut *mut LsValue,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let entries = input_slice(entries, count)?;
            let mut values = Vec::with_capacity(entries.len());
            for entry in entries {
                values.push((entry.key.text()?.to_owned(), handle(entry.value)?.clone()));
            }
            LsValue::dictionary(values)
        })
    }
}

/// Number of dictionary entries, zero for a scalar or null.
///
/// # Safety
/// A non-null value must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_entry_count(value: *const LsValue) -> usize {
    match unsafe { value.as_ref() } {
        Some(LsValue(_, Payload::Dictionary(entries))) => entries.len(),
        _ => 0,
    }
}

/// Borrows one entry until the owning snapshot is freed.
///
/// # Safety
/// The caller must not free a borrowed child or outlive the parent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_entry(
    value: *const LsValue,
    index: usize,
    out: *mut LsDictionaryEntry,
) -> u32 {
    let Some(LsValue(_, Payload::Dictionary(entries))) = (unsafe { value.as_ref() }) else {
        return NOT_FOUND;
    };
    let Some((key, value)) = entries.get(index) else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsDictionaryEntry {
                key: LsString::view(key.as_bytes()),
                value,
            },
        )
    }
    .map_or_else(|error| error.status, |()| OK)
}

fn validate(field: &str, key: &str) -> Result<(), Failure> {
    if field.is_empty() || (!key.is_empty() && key.split(':').any(str::is_empty)) {
        return Err(Failure::argument(
            "expected a metadata field and an optional colon-separated key path",
        ));
    }
    if !key.is_empty() && key.split(':').count() > metadata::MAX_DEPTH {
        return Err(Failure::argument("dictionary key path exceeds 32 levels"));
    }
    Ok(())
}

/// Reads composed prim or property metadata. Missing fields return a null snapshot.
///
/// # Safety
/// The caller follows the pointer and ownership contract in layerstack.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_metadata(
    stage: *const LsStage,
    path: LsString,
    field: LsString,
    key: LsString,
    out: *mut *mut LsValue,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            output(out, std::ptr::null_mut())?;
            let (field, key) = (field.text()?, key.text()?);
            validate(field, key)?;
            if let Some(value) = locked(handle(stage)?, |doc| {
                metadata::read(doc, path.text()?, field, key)
            })? {
                out.write(Box::into_raw(Box::new(value)));
            }
            Ok(())
        })
    }
}

/// Copies a typed value into a batch. Null clears the local field or key.
///
/// # Safety
/// The batch must be exclusively borrowed. All other inputs are borrowed
/// only for this call, as described in layerstack.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_metadata(
    batch: *mut LsEditBatch,
    path: LsString,
    field: LsString,
    key: LsString,
    value: *const LsValue,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            let (field, key) = (field.text()?, key.text()?);
            validate(field, key)?;
            let value = value.as_ref();
            if let Some(value) = value
                && !key.is_empty()
            {
                value.check_depth(key.split(':').count())?;
            }
            Ok(Operation::Metadata(Box::new(Write {
                field: field.to_owned(),
                key: key.to_owned(),
                value: value.cloned(),
            })))
        })
    }
}

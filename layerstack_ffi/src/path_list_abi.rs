// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Relationship targets and attribute connections in stage coordinates.
#![allow(
    unsafe_code,
    reason = "path inputs are borrowed for one append as in layerstack.h"
)]

use crate::{
    abi::{LsError, LsString, input_slice},
    document::{Failure, Operation, PathListEdit},
    edit_abi::{LsEditBatch, append},
};
use layerstack::{ListPosition, PropertyKind};

pub(crate) fn position(code: u32) -> Result<ListPosition, Failure> {
    match code {
        0 => Ok(ListPosition::BackOfPrepend),
        1 => Ok(ListPosition::FrontOfPrepend),
        2 => Ok(ListPosition::FrontOfAppend),
        3 => Ok(ListPosition::BackOfAppend),
        _ => Err(Failure::argument("unknown list position")),
    }
}

unsafe fn paths(data: *const LsString, count: usize) -> Result<PathListEdit, Failure> {
    let values = unsafe { input_slice(data, count) }?
        .iter()
        .map(|path| Ok(unsafe { path.text() }?.to_owned()))
        .collect::<Result<Vec<_>, Failure>>()?;
    Ok(PathListEdit::Set(values))
}

/// Replace all targets. An explicit empty list hides weaker opinions.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_targets(
    batch: *mut LsEditBatch,
    path: LsString,
    items: *const LsString,
    count: usize,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Relationship,
                paths(items, count)?,
            ))
        })
    }
}

/// Add a target at the chosen list position.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_add_target(
    batch: *mut LsEditBatch,
    path: LsString,
    item: LsString,
    at: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Relationship,
                PathListEdit::Add(item.text()?.to_owned(), position(at)?),
            ))
        })
    }
}

/// Remove a target, including one authored by a weaker layer.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_remove_target(
    batch: *mut LsEditBatch,
    path: LsString,
    item: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Relationship,
                PathListEdit::Remove(item.text()?.to_owned()),
            ))
        })
    }
}

/// Clear the local target list to reveal weaker opinions.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_clear_targets(
    batch: *mut LsEditBatch,
    path: LsString,

    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Relationship,
                PathListEdit::Clear,
            ))
        })
    }
}

/// Replace all connections. An explicit empty list hides weaker opinions.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_set_connections(
    batch: *mut LsEditBatch,
    path: LsString,
    items: *const LsString,
    count: usize,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Attribute,
                paths(items, count)?,
            ))
        })
    }
}

/// Add a connection at the chosen list position.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_add_connection(
    batch: *mut LsEditBatch,
    path: LsString,
    item: LsString,
    at: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Attribute,
                PathListEdit::Add(item.text()?.to_owned(), position(at)?),
            ))
        })
    }
}

/// Remove a connection, including one authored by a weaker layer.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_remove_connection(
    batch: *mut LsEditBatch,
    path: LsString,
    item: LsString,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Attribute,
                PathListEdit::Remove(item.text()?.to_owned()),
            ))
        })
    }
}

/// Clear the local connection list to reveal weaker opinions.
///
/// # Safety
/// Follow the batch and input lifetime contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_edit_clear_connections(
    batch: *mut LsEditBatch,
    path: LsString,

    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        append(batch, path, error, || {
            Ok(Operation::Paths(
                PropertyKind::Attribute,
                PathListEdit::Clear,
            ))
        })
    }
}

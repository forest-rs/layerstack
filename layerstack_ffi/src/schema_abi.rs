// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "the schema ABI converts foreign pointers only at the binding boundary"
)]

use crate::{
    abi::{
        LsError, LsList, LsListEntry, LsStage, LsString, LsTime, call, handle, locked, output,
        owned,
    },
    document::{INVALID_ARGUMENT, NOT_FOUND, OK},
    schema::{self, SchemaInfo},
};

/// Owned schema inspection data, opaque to C callers.
#[derive(Debug)]
pub struct LsSchema(SchemaInfo);

/// The borrowed names and sizes of a schema snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsSchemaView {
    /// Authored prim type, or the name of the registered schema.
    pub type_name: LsString,
    /// Effective typed schema, which may differ from the authored type.
    pub schema_type: LsString,
    /// 0 for unknown or untyped, 1 for concrete, 2 for abstract, 3 for single-apply, 4 for multiple-apply.
    pub kind: u32,
    /// Number of typed ancestors, most derived first.
    pub ancestry_count: usize,
    /// Number of applied API schemas, strongest first.
    pub applied_count: usize,
    /// Number of discovered properties.
    pub property_count: usize,
}

/// A borrowed property declaration from a schema snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsPropertyInfo {
    /// USD property name.
    pub name: LsString,
    /// USD attribute type name, empty for a relationship.
    pub type_name: LsString,
    /// 1 for attribute, 2 for relationship.
    pub kind: u32,
    /// Authored (1), schema-defined (2), custom (4), uniform (8), fallback present (16).
    pub flags: u32,
}

/// What supplied a composed attribute value.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsValueSource {
    /// None (0), fallback (1), default (2), samples (3), spline (4), or clips (5).
    pub kind: u32,
    /// Whether the query resolved a value.
    pub has_value: u32,
    /// Whether authored results were composed over the schema fallback.
    pub seeded_by_fallback: u32,
}

/// Lists registered schemas by name and kind.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_schemas(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| Ok(LsList(schema::catalog(doc))))
        })
    }
}

/// Snapshots a registered schema definition. Multiple-apply properties retain their instance placeholders.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_schema_definition(
    stage: *const LsStage,
    name: LsString,
    out: *mut *mut LsSchema,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsSchema(schema::definition(doc, name.text()?)?))
            })
        })
    }
}

/// Snapshots a prim's composed schema identity, applied APIs, and properties.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_inspect_schema(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsSchema,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsSchema(schema::inspect(doc, path.text()?)?))
            })
        })
    }
}

/// Borrows a schema snapshot's header.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_schema_view(schema: *const LsSchema, out: *mut LsSchemaView) -> u32 {
    let Some(schema) = (unsafe { schema.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let info = &schema.0;
    unsafe {
        output(
            out,
            LsSchemaView {
                type_name: LsString::view(info.type_name.as_bytes()),
                schema_type: LsString::view(info.schema_type.as_bytes()),
                kind: info.kind,
                ancestry_count: info.ancestry.len(),
                applied_count: info.applied.len(),
                property_count: info.properties.len(),
            },
        )
    }
    .map_or_else(|error| error.status, |()| OK)
}

/// Borrows a typed ancestor name from the snapshot.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_schema_ancestor(
    schema: *const LsSchema,
    index: usize,
    out: *mut LsString,
) -> u32 {
    let Some(name) = (unsafe { schema.as_ref() }).and_then(|schema| schema.0.ancestry.get(index))
    else {
        return NOT_FOUND;
    };
    unsafe { output(out, LsString::view(name.as_bytes())) }
        .map_or_else(|error| error.status, |()| OK)
}

/// Borrows an applied schema name and its optional instance from the snapshot.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_schema_applied(
    schema: *const LsSchema,
    index: usize,
    out: *mut LsListEntry,
) -> u32 {
    let Some((name, instance)) =
        (unsafe { schema.as_ref() }).and_then(|schema| schema.0.applied.get(index))
    else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsListEntry {
                name: LsString::view(name.as_bytes()),
                detail: LsString::view(instance.as_bytes()),
            },
        )
    }
    .map_or_else(|error| error.status, |()| OK)
}

/// Borrows a property declaration from the snapshot.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_schema_property(
    schema: *const LsSchema,
    index: usize,
    out: *mut LsPropertyInfo,
) -> u32 {
    let Some(property) =
        (unsafe { schema.as_ref() }).and_then(|schema| schema.0.properties.get(index))
    else {
        return NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsPropertyInfo {
                name: LsString::view(property.name.as_bytes()),
                type_name: LsString::view(property.type_name.as_bytes()),
                kind: property.kind,
                flags: property.flags,
            },
        )
    }
    .map_or_else(|error| error.status, |()| OK)
}

/// Explains whether an attribute has a value and how composition found it.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_value_source(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut LsValueSource,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            let result = locked(handle(stage)?, |doc| {
                schema::value_source(doc, path.text()?, time.read()?)
            })?;
            output(
                out,
                LsValueSource {
                    kind: result.kind,
                    has_value: u32::from(result.has_value),
                    seeded_by_fallback: u32::from(result.seeded_by_fallback),
                },
            )
        })
    }
}

/// Snapshots a relationship's composed targets in list order.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_relationship_targets(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(schema::targets(doc, path.text()?)?))
            })
        })
    }
}

/// Frees an owned schema snapshot. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_schema_free(schema: *mut LsSchema) {
    if !schema.is_null() {
        drop(unsafe { Box::from_raw(schema) });
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(unsafe_code, reason = "opaque owners and borrowed C views")]

use crate::{
    abi::{LsError, LsList, LsStage, LsString, handle, input_slice, locked, output, owned},
    document::{INVALID_ARGUMENT, NOT_FOUND, OK},
    shading::{self, Shading, Trace},
};
use layerstack_schemas::shading::ValueSourceKind;

/// One prim's port and shader metadata.
#[derive(Debug)]
pub struct LsShading(Shading);

/// A terminal or value producer trace, including unsuccessful branches.
#[derive(Debug)]
pub struct LsShadingTrace(Trace);

/// Shader and material identity, and the range of each kind of port.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsShadingView {
    /// Shader identifier if present.
    pub id: LsString,
    /// Implementation source, empty for non-shaders.
    pub implementation_source: LsString,
    /// Base material path, empty when absent.
    pub base_material: LsString,
    /// Shader SDR metadata.
    pub metadata: *const LsList,
    /// Number of inputs, starting at zero.
    pub inputs: usize,
    /// Number of outputs, starting after the last input.
    pub outputs: usize,
    /// Distinguishes absent and explicitly empty shader identifiers.
    pub has_id: u32,
}

/// One port with its direct connection targets.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsPortView {
    /// Name without the inputs or outputs prefix.
    pub name: LsString,
    /// Declared USD type or empty.
    pub type_name: LsString,
    /// Port SDR metadata.
    pub metadata: *const LsList,
    /// Valid source paths.
    pub connections: *const LsList,
    /// Invalid target paths.
    pub invalid_connections: *const LsList,
    /// One for an authored port.
    pub authored: u32,
}

/// Resolved shader, context and branch diagnostics.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsShadingTraceView {
    /// First terminal source prim if it is a shader.
    pub shader: LsString,
    /// Winning context, empty for universal or absent.
    pub context: LsString,
    /// Entries pair diagnostic codes with paths.
    pub issues: *const LsList,
    /// Number of successful branches.
    pub count: usize,
    /// One for a resolved context, including universal.
    pub has_context: u32,
}

/// One successful branch in a shading trace.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsShadingSource {
    /// Requested attribute first, producer last.
    pub chain: *const LsList,
    /// One for an authored value, zero for an output to evaluate.
    pub authored_value: u32,
}

fn text(value: &str) -> LsString {
    LsString::view(value.as_bytes())
}

/// Captures both inputs and outputs in property order.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_shading(
    stage: *const LsStage,
    path: LsString,
    authored_only: u32,
    out: *mut *mut LsShading,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                shading::inspect(doc, path.text()?, authored_only).map(LsShading)
            })
        })
    }
}

/// Borrows identity and port counts.
///
/// # Safety
/// Keep the owner alive while reading the view and its lists.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_shading_view(owner: *const LsShading, out: *mut LsShadingView) -> u32 {
    let Some(LsShading(s)) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let view = LsShadingView {
        id: text(s.id.as_deref().unwrap_or_default()),
        implementation_source: text(&s.implementation),
        base_material: text(&s.base),
        metadata: &s.metadata,
        inputs: s.inputs,
        outputs: s.ports.len() - s.inputs,
        has_id: s.id.is_some().into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Borrows one port, inputs before outputs.
///
/// # Safety
/// Keep the owner alive while reading the view and its lists.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_shading_port(
    owner: *const LsShading,
    index: usize,
    out: *mut LsPortView,
) -> u32 {
    let Some(LsShading(s)) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(p) = s.ports.get(index) else {
        return NOT_FOUND;
    };
    let view = LsPortView {
        name: text(&p.name),
        type_name: text(&p.ty),
        metadata: &p.metadata,
        connections: &p.connections,
        invalid_connections: &p.invalid,
        authored: p.authored.into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Follows a material terminal through node graphs.
///
/// # Safety
/// Follow `include/layerstack.h` and provide count readable context names.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_material_terminal(
    stage: *const LsStage,
    path: LsString,
    terminal: LsString,
    contexts: *const LsString,
    count: usize,
    out: *mut *mut LsShadingTrace,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let contexts = input_slice(contexts, count)?
                .iter()
                .map(|s| s.text())
                .collect::<Result<Vec<_>, _>>()?;
            locked(handle(stage)?, |doc| {
                shading::terminal(doc, path.text()?, terminal.text()?, &contexts)
                    .map(LsShadingTrace)
            })
        })
    }
}

/// Traces a shading attribute to the authored values or outputs supplying it.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_value_sources(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsShadingTrace,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                shading::values(doc, path.text()?).map(LsShadingTrace)
            })
        })
    }
}

/// Borrows trace diagnostics and terminal identity.
///
/// # Safety
/// Keep the owner alive while reading the view and its lists.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_shading_trace_view(
    owner: *const LsShadingTrace,
    out: *mut LsShadingTraceView,
) -> u32 {
    let Some(LsShadingTrace(t)) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let view = LsShadingTraceView {
        shader: text(&t.shader),
        context: text(t.context.as_deref().unwrap_or_default()),
        issues: &t.issues,
        count: t.sources.len(),
        has_context: t.context.is_some().into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Borrows one producer and its chain.
///
/// # Safety
/// Keep the trace alive while reading the view and chain.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_shading_trace_source(
    owner: *const LsShadingTrace,
    index: usize,
    out: *mut LsShadingSource,
) -> u32 {
    let Some(LsShadingTrace(t)) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some((kind, chain)) = t.sources.get(index) else {
        return NOT_FOUND;
    };
    let view = LsShadingSource {
        chain,
        authored_value: matches!(kind, ValueSourceKind::AuthoredValue).into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Releases port metadata and all associated views.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_shading_free(owner: *mut LsShading) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

/// Releases a trace and its branches.
///
/// # Safety
/// Pass an owned trace once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_shading_trace_free(owner: *mut LsShadingTrace) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

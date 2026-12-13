// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(unsafe_code, reason = "snapshot owners and borrowed C views")]

use crate::{
    abi::{LsError, LsList, LsStage, LsString, handle, locked, output, owned},
    composition::{self, ArcRow, Origin, Variants},
    document::{INVALID_ARGUMENT, NOT_FOUND, OK},
};

/// Composed prim index independent of future changes to the stage.
#[derive(Debug)]
pub struct LsArcs(Vec<ArcRow>);

/// Variant names and selections on one composed prim.
#[derive(Debug)]
pub struct LsVariants(Vec<Variants>);

/// Layer identity in the source document.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsLayerIdentity {
    /// Document-local layer ID.
    pub id: u64,
    /// Layer identifier, empty if unavailable.
    pub identifier: LsString,
}

impl From<&Origin> for LsLayerIdentity {
    fn from(origin: &Origin) -> Self {
        Self {
            id: origin.layer.0,
            identifier: LsString::view(origin.identifier.as_bytes()),
        }
    }
}

/// One occurrence through the composition graph.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsArcView {
    /// Composition arc kind.
    pub kind: LsString,
    /// Source spec path.
    pub site: LsString,
    /// Root of this node's layer stack.
    pub stack: LsLayerIdentity,
    /// Layer that authored the surviving reference or payload, if known.
    pub author: LsLayerIdentity,
    /// Authored asset path for an external reference or payload.
    pub asset_path: LsString,
    /// Parent row index, or the largest `size_t` for the local root.
    pub parent: usize,
    /// Layer occurrences at this node.
    pub layers: usize,
    /// Whether this arc is implied.
    pub implied: u32,
    /// Whether an authored asset path is present.
    pub has_asset: u32,
    /// Whether the author layer is known.
    pub has_author: u32,
}

/// Layer occurrence with its time mapping into stage time.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsArcLayer {
    /// Source layer.
    pub layer: LsLayerIdentity,
    /// Additive time offset.
    pub offset: f64,
    /// Layer to stage multiplier.
    pub scale: f64,
}

/// One composed variant set.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LsVariantSetView {
    /// Variant set name.
    pub name: LsString,
    /// Composed selection, possibly provided by fallback.
    pub selection: LsString,
    /// Borrowed choice names.
    pub choices: *const LsList,
    /// Whether there is a selection.
    pub selected: u32,
}

/// Captures composition arcs and their layer stacks.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_composition_arcs(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsArcs,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                composition::arcs(doc, path.text()?).map(LsArcs)
            })
        })
    }
}

/// Number of nodes, zero for null.
///
/// # Safety
/// Pass a live snapshot or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_arcs_count(owner: *const LsArcs) -> usize {
    unsafe { owner.as_ref() }.map_or(0, |o| o.0.len())
}

/// Borrows one composition arc, strongest first.
///
/// # Safety
/// Keep the snapshot live while reading the output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_arcs_get(
    owner: *const LsArcs,
    index: usize,
    out: *mut LsArcView,
) -> u32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(a) = owner.0.get(index) else {
        return NOT_FOUND;
    };
    let view = LsArcView {
        kind: LsString::view(a.kind.as_bytes()),
        site: LsString::view(a.site.as_bytes()),
        stack: (&a.stack).into(),
        author: a.author.as_ref().map_or(
            LsLayerIdentity {
                id: 0,
                identifier: LsString::view(&[]),
            },
            Into::into,
        ),
        asset_path: LsString::view(a.asset.as_deref().unwrap_or_default().as_bytes()),
        parent: a.parent.unwrap_or(usize::MAX),
        layers: a.layers.len(),
        implied: a.implied.into(),
        has_asset: a.asset.is_some().into(),
        has_author: a.author.is_some().into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Borrows a layer and its composed offset from a node.
///
/// # Safety
/// Keep the snapshot live while reading the output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_arcs_layer(
    owner: *const LsArcs,
    index: usize,
    layer: usize,
    out: *mut LsArcLayer,
) -> u32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some((origin, time)) = owner.0.get(index).and_then(|a| a.layers.get(layer)) else {
        return NOT_FOUND;
    };
    let view = LsArcLayer {
        layer: origin.into(),
        offset: time.offset,
        scale: time.scale,
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Releases all captured arcs and layers.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_arcs_free(owner: *mut LsArcs) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

/// Captures the variant sets and choices of one prim.
///
/// # Safety
/// Follow the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_variant_sets(
    stage: *const LsStage,
    path: LsString,
    out: *mut *mut LsVariants,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                composition::variants(doc, path.text()?).map(LsVariants)
            })
        })
    }
}

/// Number of variant sets, zero for null.
///
/// # Safety
/// Pass a live snapshot or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_variants_count(owner: *const LsVariants) -> usize {
    unsafe { owner.as_ref() }.map_or(0, |o| o.0.len())
}

/// Borrows the choices and selection of one variant set.
///
/// # Safety
/// Keep the snapshot live while reading the output and borrowed list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_variants_get(
    owner: *const LsVariants,
    index: usize,
    out: *mut LsVariantSetView,
) -> u32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    let Some(v) = owner.0.get(index) else {
        return NOT_FOUND;
    };
    let view = LsVariantSetView {
        name: LsString::view(v.name.as_bytes()),
        selection: LsString::view(v.selection.as_deref().unwrap_or_default().as_bytes()),
        choices: &v.choices,
        selected: v.selection.is_some().into(),
    };
    unsafe { output(out, view) }.map_or_else(|e| e.status, |()| OK)
}

/// Releases the captured variant sets and all borrowed lists.
///
/// # Safety
/// Pass an owned snapshot once or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_variants_free(owner: *mut LsVariants) {
    if !owner.is_null() {
        drop(unsafe { Box::from_raw(owner) });
    }
}

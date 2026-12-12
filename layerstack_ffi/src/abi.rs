// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![allow(
    unsafe_code,
    reason = "the native ABI converts foreign pointers only in this module"
)]

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice, str,
    sync::Mutex,
};

use layerstack::{LayerHandle, Time};
use layerstack_stagehand::MeshBuffers;

use crate::document::{self, Document, Failure, OK, PANIC, Scalar};

/// UTF-8 bytes with an explicit length.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsString {
    /// First byte, or null when empty.
    pub data: *const u8,
    /// Number of bytes.
    pub length: usize,
}

impl LsString {
    pub(crate) const fn view(bytes: &[u8]) -> Self {
        Self {
            data: if bytes.is_empty() {
                ptr::null()
            } else {
                bytes.as_ptr()
            },
            length: bytes.len(),
        }
    }

    // A foreign descriptor is trusted only for the duration of its call.
    pub(crate) unsafe fn text(&self) -> Result<&str, Failure> {
        let bytes = unsafe { input_slice(self.data, self.length) }?;
        str::from_utf8(bytes).map_err(|_| Failure::argument("text must be UTF-8"))
    }
}

/// A USD time selector.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsTime {
    /// The time code, when `kind` is 1.
    pub value: f64,
    /// 0 for the default, 1 for a finite time code.
    pub kind: u32,
}

impl LsTime {
    pub(crate) fn read(self) -> Result<Time, Failure> {
        match self.kind {
            0 => Ok(Time::Default),
            1 if self.value.is_finite() => Ok(Time::at(self.value)),
            _ => Err(Failure::argument(
                "expected default time or a finite time code",
            )),
        }
    }
}

/// A scalar value. The discriminator selects the meaningful field.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsScalar {
    /// Boolean (1), signed (2), unsigned (3), real (4), string (5), token (6), asset (7).
    pub kind: u32,
    /// Signed integer payload.
    pub signed_value: i64,
    /// Unsigned integer or boolean (0 or 1) payload.
    pub unsigned_value: u64,
    /// Real payload.
    pub real_value: f64,
    /// Text payload.
    pub text: LsString,
}

impl LsScalar {
    pub(crate) unsafe fn read(&self) -> Result<Scalar, Failure> {
        Ok(match self.kind {
            1 if self.unsigned_value <= 1 => Scalar::Bool(self.unsigned_value != 0),
            2 => Scalar::Signed(self.signed_value),
            3 => Scalar::Unsigned(self.unsigned_value),
            4 => Scalar::Real(self.real_value),
            5 => Scalar::String(unsafe { self.text.text() }?.to_owned()),
            6 => Scalar::Token(unsafe { self.text.text() }?.to_owned()),
            7 => Scalar::Asset(unsafe { self.text.text() }?.to_owned()),
            _ => return Err(Failure::argument("unknown scalar kind or invalid boolean")),
        })
    }

    fn view(value: &Scalar) -> Self {
        let mut result = Self {
            kind: 0,
            signed_value: 0,
            unsigned_value: 0,
            real_value: 0.0,
            text: LsString::view(&[]),
        };
        result.kind = match value {
            Scalar::Bool(value) => {
                result.unsigned_value = u64::from(*value);
                1
            }
            Scalar::Signed(value) => {
                result.signed_value = *value;
                2
            }
            Scalar::Unsigned(value) => {
                result.unsigned_value = *value;
                3
            }
            Scalar::Real(value) => {
                result.real_value = *value;
                4
            }
            Scalar::String(value) => {
                result.text = LsString::view(value.as_bytes());
                5
            }
            Scalar::Token(value) => {
                result.text = LsString::view(value.as_bytes());
                6
            }
            Scalar::Asset(value) => {
                result.text = LsString::view(value.as_bytes());
                7
            }
        };
        result
    }
}

/// An owned stage handle, opaque to C callers.
#[derive(Debug)]
pub struct LsStage(Mutex<StageState>);

#[derive(Debug)]
pub(crate) struct StageState {
    pub(crate) document: Document,
    pub(crate) geometry: Option<Box<crate::inspection::Geometry>>,
}

impl LsStage {
    fn new(document: Document) -> Self {
        Self(Mutex::new(StageState {
            document,
            geometry: None,
        }))
    }
}

// A host may move a stage to another thread or call it from several
// threads. Mutex creation alone would not enforce the Send requirement.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<StageState>();
};

/// An owned store-bound layer selection, opaque to C callers.
#[derive(Debug)]
pub struct LsLayer(pub(crate) LayerHandle);

/// An owned list snapshot, opaque to C callers.
#[derive(Debug)]
pub struct LsList(pub(crate) Vec<(String, String)>);

/// An owned scalar snapshot, opaque to C callers.
#[derive(Debug)]
pub struct LsValue(String, Scalar);

/// An owned byte buffer, opaque to C callers.
#[derive(Debug)]
pub struct LsBytes(Vec<u8>);

/// An owned mesh snapshot, opaque to C callers.
#[derive(Debug)]
pub struct LsMesh(MeshBuffers);

/// An owned error, opaque to C callers.
#[derive(Debug)]
pub struct LsError(Failure);

/// A list entry borrowed from an owned list.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsListEntry {
    /// Prim path or requested asset identifier.
    pub name: LsString,
    /// Prim type name or authored asset path.
    pub detail: LsString,
}

/// Buffer views borrowed from an owned mesh.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LsMeshView {
    /// Packed positions, three floats per vertex.
    pub positions: *const f32,
    /// Packed normals, three floats per vertex.
    pub normals: *const f32,
    /// Packed `st`, two floats per vertex, or null.
    pub st: *const f32,
    /// Number of packed vertices.
    pub vertex_count: usize,
    /// Three indices per triangle.
    pub indices: *const u32,
    /// Number of indices.
    pub index_count: usize,
    /// Authored face number per triangle.
    pub triangle_faces: *const u32,
}

/// The native ABI version, independent of package versions.
#[unsafe(no_mangle)]
pub extern "C" fn ls_abi_version() -> u32 {
    (1 << 16) | 3
}

/// Supported optional surfaces, using the `LS_FEATURE_*` bits in `layerstack.h`.
#[unsafe(no_mangle)]
pub extern "C" fn ls_abi_features() -> u64 {
    1 | 2 | 4 | 8 | 16 | 32
}

/// Returns the zero-based offending edit, or `usize::MAX` when unavailable.
///
/// # Safety
/// Pass a live error or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_error_edit_index(error: *const LsError) -> usize {
    unsafe { error.as_ref() }
        .and_then(|e| e.0.edit_index)
        .unwrap_or(usize::MAX)
}

/// Returns the stage-local ID used in receipts.
///
/// # Safety
/// Pass a live layer or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_layer_id(layer: *const LsLayer) -> u64 {
    unsafe { layer.as_ref() }.map_or(0, |layer| layer.0.id().0)
}

// Require an aligned pointer to a live allocation for nonempty slices.
// Bounds and provenance are supplied by the caller, as in any C ABI.
pub(crate) unsafe fn input_slice<'a, T>(data: *const T, length: usize) -> Result<&'a [T], Failure> {
    if length == 0 {
        return Ok(&[]);
    }
    if data.is_null() || !data.is_aligned() || length > (isize::MAX as usize) / size_of::<T>() {
        return Err(Failure::argument("invalid input pointer or length"));
    }
    Ok(unsafe { slice::from_raw_parts(data, length) })
}

pub(crate) unsafe fn handle<'a, T>(pointer: *const T) -> Result<&'a T, Failure> {
    if pointer.is_null() || !pointer.is_aligned() {
        return Err(Failure::argument("expected a live handle"));
    }
    Ok(unsafe { &*pointer })
}

pub(crate) fn locked<T>(
    stage: &LsStage,
    run: impl FnOnce(&mut Document) -> Result<T, Failure>,
) -> Result<T, Failure> {
    locked_state(stage, |state| run(&mut state.document))
}

pub(crate) fn locked_state<T>(
    stage: &LsStage,
    run: impl FnOnce(&mut StageState) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let mut state = stage.0.lock().map_err(|_| {
        Failure::new(
            PANIC,
            "native.poisoned",
            "this stage cannot be used after an internal panic",
        )
    })?;
    run(&mut state)
}

// Error slots and result slots are independent, caller-owned storage.
// Initialize them before executing foreign-data work or reporting a panic.
pub(crate) unsafe fn call(
    error: *mut *mut LsError,
    run: impl FnOnce() -> Result<(), Failure>,
) -> u32 {
    if !error.is_null() {
        if !error.is_aligned() {
            return document::INVALID_ARGUMENT;
        }
        unsafe { error.write(ptr::null_mut()) };
    }
    let failure = match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Ok(())) => return OK,
        Ok(Err(failure)) => failure,
        Err(_) => Failure::new(
            PANIC,
            "native.panic",
            "Layerstack encountered an internal panic",
        ),
    };
    let status = failure.status;
    if !error.is_null() {
        unsafe { error.write(Box::into_raw(Box::new(LsError(failure)))) };
    }
    status
}

pub(crate) unsafe fn output<T>(slot: *mut T, value: T) -> Result<(), Failure> {
    if slot.is_null() || !slot.is_aligned() {
        return Err(Failure::argument("expected an aligned output pointer"));
    }
    unsafe { slot.write(value) };
    Ok(())
}

pub(crate) unsafe fn owned<T>(
    slot: *mut *mut T,
    error: *mut *mut LsError,
    run: impl FnOnce() -> Result<T, Failure>,
) -> u32 {
    unsafe {
        call(error, || {
            output(slot, ptr::null_mut())?;
            let value = run()?;
            slot.write(Box::into_raw(Box::new(value)));
            Ok(())
        })
    }
}

/// Creates an empty host-backed stage. The identifier anchors relative
/// assets. No file is opened or written.
///
/// # Safety
/// The caller must honor the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_create(
    identifier: LsString,
    out: *mut *mut LsStage,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            Ok(LsStage::new(document::create(identifier.text()?)?))
        })
    }
}

/// Opens a filesystem-backed stage with USD schema fallbacks.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_open_file(
    path: LsString,
    out: *mut *mut LsStage,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            Ok(LsStage::new(document::open_file(path.text()?)?))
        })
    }
}

/// Opens a host-backed stage and copies the initial source.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_open_bytes(
    identifier: LsString,
    data: *const u8,
    length: usize,
    out: *mut *mut LsStage,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let document = document::open_bytes(identifier.text()?, input_slice(data, length)?)?;
            Ok(LsStage::new(document))
        })
    }
}

/// Returns an owned selection of the stage's root layer.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_root_layer(
    stage: *const LsStage,
    out: *mut *mut LsLayer,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                doc.view()
                    .root_layer()
                    .map(LsLayer)
                    .ok_or_else(|| Failure::missing("layer.not_found", "stage has no root layer"))
            })
        })
    }
}

/// Selects a local layer by its exact storage identifier.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_local_layer(
    stage: *const LsStage,
    identifier: LsString,
    out: *mut *mut LsLayer,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            let identifier = identifier.text()?;
            locked(handle(stage)?, |doc| {
                doc.view()
                    .layer_stack()
                    .find(|layer| layer.identifier() == Some(identifier))
                    .map(LsLayer)
                    .ok_or_else(|| Failure::missing("layer.not_found", identifier))
            })
        })
    }
}

/// Lists local layer identifiers in strongest-to-weakest occurrence order.
///
/// # Safety
/// See the ownership contract in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_local_layers(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsList(
                    doc.view()
                        .layer_stack()
                        .map(|layer| {
                            (
                                layer.identifier().unwrap_or_default().to_owned(),
                                String::new(),
                            )
                        })
                        .collect(),
                ))
            })
        })
    }
}

/// Takes a snapshot of the stage's default USD traversal.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_prims(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| Ok(LsList(document::prims(doc))))
        })
    }
}

/// Takes a snapshot of currently unanswered asset requests.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_pending_assets(
    stage: *const LsStage,
    out: *mut *mut LsList,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| Ok(LsList(document::pending(doc))))
        })
    }
}

/// Copies a host-provided resource into storage, or marks it absent.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_supply_asset(
    stage: *const LsStage,
    identifier: LsString,
    data: *const u8,
    length: usize,
    present: u32,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        call(error, || {
            let payload = match present {
                0 if data.is_null() && length == 0 => None,
                1 => Some(input_slice(data, length)?),
                _ => {
                    return Err(Failure::argument(
                        "expected bytes or an explicit absent answer",
                    ));
                }
            };
            locked(handle(stage)?, |doc| {
                document::supply(doc, identifier.text()?, payload)
            })
        })
    }
}

/// Reads an attribute into an owned scalar snapshot.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_read_scalar(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsValue,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                let (kind, scalar) = document::read_scalar(doc, path.text()?, time.read()?)?;
                Ok(LsValue(kind, scalar))
            })
        })
    }
}

/// Exports the selected layer to owned USDA or USDC bytes.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_export_layer(
    stage: *const LsStage,
    layer: *const LsLayer,
    format: u32,
    out: *mut *mut LsBytes,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsBytes(document::export(doc, &handle(layer)?.0, format)?))
            })
        })
    }
}

/// Builds an owned renderer-ready mesh snapshot.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_read_mesh(
    stage: *const LsStage,
    path: LsString,
    time: LsTime,
    out: *mut *mut LsMesh,
    error: *mut *mut LsError,
) -> u32 {
    unsafe {
        owned(out, error, || {
            locked(handle(stage)?, |doc| {
                Ok(LsMesh(document::mesh(doc, path.text()?, time.read()?)?))
            })
        })
    }
}

/// Returns the number of entries in an owned list.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_list_count(list: *const LsList) -> usize {
    unsafe { list.as_ref() }.map_or(0, |list| list.0.len())
}

/// Reads a list entry. Both strings are valid until the list is freed.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_list_get(
    list: *const LsList,
    index: usize,
    out: *mut LsListEntry,
) -> u32 {
    let Some((name, detail)) = unsafe { list.as_ref() }.and_then(|list| list.0.get(index)) else {
        return document::NOT_FOUND;
    };
    unsafe {
        output(
            out,
            LsListEntry {
                name: LsString::view(name.as_bytes()),
                detail: LsString::view(detail.as_bytes()),
            },
        )
    }
    .map_or_else(|error| error.status, |()| OK)
}

/// Borrows the scalar's declared USD type name.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_type(value: *const LsValue) -> LsString {
    unsafe { value.as_ref() }.map_or(LsString::view(&[]), |value| {
        LsString::view(value.0.as_bytes())
    })
}

/// Borrows the scalar's payload. Its text is valid until the value is freed.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_get(value: *const LsValue, out: *mut LsScalar) -> u32 {
    let Some(value) = (unsafe { value.as_ref() }) else {
        return document::INVALID_ARGUMENT;
    };
    unsafe { output(out, LsScalar::view(&value.1)) }.map_or_else(|error| error.status, |()| OK)
}

/// Borrows the layer's source identifier.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_layer_identifier(layer: *const LsLayer) -> LsString {
    unsafe { layer.as_ref() }
        .and_then(|layer| layer.0.identifier())
        .map_or(LsString::view(&[]), |identifier| {
            LsString::view(identifier.as_bytes())
        })
}

/// Borrows exported bytes. The view is valid until its owner is freed.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_bytes_view(bytes: *const LsBytes) -> LsString {
    unsafe { bytes.as_ref() }.map_or(LsString::view(&[]), |bytes| LsString::view(&bytes.0))
}

/// Borrows packed mesh data. The views remain valid until the mesh is freed.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_view(mesh: *const LsMesh, out: *mut LsMeshView) -> u32 {
    let Some(mesh) = (unsafe { mesh.as_ref() }) else {
        return document::INVALID_ARGUMENT;
    };
    let buffers = &mesh.0;
    let view = LsMeshView {
        positions: buffers.positions.as_ptr().cast(),
        normals: buffers.normals.as_ptr().cast(),
        st: buffers
            .st
            .as_ref()
            .map_or(ptr::null(), |st| st.as_ptr().cast()),
        vertex_count: buffers.positions.len(),
        indices: buffers.indices.as_ptr(),
        index_count: buffers.indices.len(),
        triangle_faces: buffers.triangle_faces.as_ptr(),
    };
    unsafe { output(out, view) }.map_or_else(|error| error.status, |()| OK)
}

/// Borrows the error's stable symbolic code.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_error_code(error: *const LsError) -> LsString {
    unsafe { error.as_ref() }.map_or(LsString::view(&[]), |error| {
        LsString::view(error.0.code.as_bytes())
    })
}

/// Borrows the error's human-readable message.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_error_message(error: *const LsError) -> LsString {
    unsafe { error.as_ref() }.map_or(LsString::view(&[]), |error| {
        LsString::view(error.0.message.as_bytes())
    })
}

/// Frees an owned stage handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_stage_free(value: *mut LsStage) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Frees an owned layer handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_layer_free(value: *mut LsLayer) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Frees an owned list handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_list_free(value: *mut LsList) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Frees an owned value handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_value_free(value: *mut LsValue) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Frees an owned mesh handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_mesh_free(value: *mut LsMesh) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Frees an owned bytes handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_bytes_free(value: *mut LsBytes) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

/// Frees an owned error handle. Null is accepted.
///
/// # Safety
/// The caller must honor the pointer, ownership, and concurrency contract
/// in `include/layerstack.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ls_error_free(value: *mut LsError) {
    if !value.is_null() {
        drop(unsafe { Box::from_raw(value) });
    }
}

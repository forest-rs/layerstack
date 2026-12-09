// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! WebAssembly bindings for Layerstack: the native side of the TypeScript
//! package `@forest-rs/layerstack` (`packages/layerstack`).
//!
//! The module opens a stage from the bytes of its root layer and never
//! fetches. The host runs the loop: the stage lists the assets it asks for
//! that the host has not supplied (`unavailable`), the host fetches them
//! however it likes, supplies their bytes ([`HostStorage::supply`], or
//! [`HostStorage::confirm_absent`] for one that does not exist), and the
//! stage reads them (`loadSupplied`), until none is unavailable; a host
//! that only wants the finished stage reads each round without composing
//! (`readSupplied`) and composes once. A USDZ package is one supplied source. The stage then
//! answers prim, child, attribute and value queries, explains where a
//! value comes from (`explain`), and reads what one layer itself authors
//! at a path (`layerSpec`).
//!
//! Edits are authored through [`Stage::apply`]: the wrapper fills an
//! [`EditBatch`] from its plain-data edits, and the batch is lowered to one
//! atomic [`layerstack::Transaction`] on an explicit target layer of the
//! stage's layer stack. The [`EditReceipt`] it returns holds the guarded
//! inverse, which [`Stage::undo`] applies, returning the receipt that
//! redoes. The stage keeps one [`layerstack::ChangeCursor`], which the
//! wrapper drains after each call that changes the stage to call its
//! change listeners. A root that cannot be saved (a USDZ package) is edited
//! through a session layer opened in front of it ([`Stage::open`]).
//!
//! Saving writes the dirty layers to the [`HostStorage`], which keeps the
//! bytes for the host to persist ([`HostStorage::take_written`]); exports
//! return bytes and touch nothing: a layer in USDA or USDC
//! ([`layerstack_io::StageDocument::encode_layer`]), the flattened stage,
//! or a USDZ package of the root's dependencies.
//!
//! Composed numeric arrays cross as [`ArrayHandle`]s: the stage's shared
//! buffer, pinned, which the wrapper views in place in the module's memory.
//!
//! Failures are [`Error`]s with a stable dotted code (`io.unavailable`,
//! `path.invalid`); the codes of the core crates' errors come from their
//! `code()` methods ([`layerstack_io::IoErrorKind::code`],
//! [`layerstack::CompositionError::code`]).
//!
//! The exported classes and functions are an ABI for the TypeScript
//! wrapper, which decodes their positional records into typed objects; the
//! wrapper is the JavaScript API. [`native_version`] reports [`ABI`], and
//! the wrapper refuses a module whose ABI it does not speak.
//!
//! A downstream crate can link this crate as an `rlib` into a module of its
//! own, exporting functions that take `&Stage` (or `&mut Stage`) and reach
//! the document through [`Stage::document`] and [`Stage::document_mut`].
//! The TypeScript `Stage` lends its native stage to them for the length of
//! one synchronous call (`Stage.withNative`) and keeps owning it; an
//! [`Error`] such an export returns is thrown as a `LayerstackError` with
//! its code, and a [`layerstack::LayerId`] it returns names a layer the
//! TypeScript `Stage.layer(id)` gives back:
//!
//! ```
//! use layerstack::Time;
//! use layerstack_wasm::{Error, Stage};
//! use wasm_bindgen::prelude::*;
//!
//! /// The id of the layer whose opinion gives the default value of the
//! /// attribute at `path`, on a stage opened with provenance
//! /// ([`Stage::open_with_provenance`]); `None` without.
//! #[wasm_bindgen(js_name = winningLayer)]
//! pub fn winning_layer(stage: &Stage, path: &str) -> Result<Option<u64>, JsValue> {
//!     let Some(attribute) = stage.document().view().attribute(path) else {
//!         return Err(Error::new("prim.not_found", "no attribute there").at_path(path).into());
//!     };
//!     Ok(attribute
//!         .get(Time::Default)
//!         .and_then(|resolved| resolved.provenance)
//!         .map(|source| source.layer.0))
//! }
//! ```
//!
//! From TypeScript, `stage.withNative("winningLayer", (native) =>
//! module.winningLayer(native, "/World/Rock.size"))` calls it, and
//! `stage.layer(id)` is the `Layer` of the id it returns.
//!
//! The bindings are single-threaded: opening and composition run on the
//! calling thread (`StageOptions::threads` is 0).
//!
//! The package's module is built without `std` and with the `standalone`
//! feature, which supplies the global allocator (dlmalloc, as `std` does on
//! `wasm32-unknown-unknown`) and a panic handler that traps: a panic traps
//! the instance as it does with `std`, without the formatting of a message
//! nothing on that target reads. A crate that links this one into a module
//! of its own keeps `std`, which supplies both.
#![no_std]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod array;
mod clock;
mod edit;
mod error;
mod geom;
mod layer_spec;
mod receipt;
mod schema_edit;
mod schemas;
mod sdr;
mod skel;
mod stage;
mod storage;
mod target;
mod validation;
mod value;
mod wire;

/// The allocator and panic handler of a module built without `std`.
#[cfg(all(feature = "standalone", not(feature = "std"), target_arch = "wasm32"))]
mod standalone {
    /// The allocator `std` uses on `wasm32-unknown-unknown`.
    #[global_allocator]
    static ALLOCATOR: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

    use core::sync::atomic::{AtomicU32, Ordering};

    /// The cause the last panic recorded (a [`super::TrapCause`]), for
    /// [`super::trap_cause`]; 0 before any panic.
    pub(super) static TRAP: AtomicU32 = AtomicU32::new(0);

    /// Records why, then traps, as `std`'s panic runtime does on this
    /// target once it has formatted a message it has nowhere to write.
    ///
    /// An allocation the allocator could not make panics in `alloc`'s
    /// `alloc.rs` (`memory allocation of … bytes failed`), and a request
    /// past `isize::MAX` (2 GiB here) in its `raw_vec` (`capacity
    /// overflow`); either is the module running out of memory. The message
    /// is not formatted: only the location's file is read.
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
        let memory = info.location().is_some_and(|location| {
            let file = location.file();
            file.ends_with("alloc/src/alloc.rs") || file.contains("alloc/src/raw_vec")
        });
        let cause = if memory {
            super::TrapCause::OutOfMemory
        } else {
            super::TrapCause::Panic
        };
        TRAP.store(cause as u32, Ordering::Relaxed);
        core::arch::wasm32::unreachable()
    }
}

/// Why the module last trapped, as [`trap_cause`] reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
#[non_exhaustive]
pub enum TrapCause {
    /// It has not trapped, or this build cannot tell (a `std` build, whose
    /// panic runtime is `std`'s).
    Unknown = 0,
    /// A panic: a bug in the module.
    Panic = 1,
    /// An allocation failed, or asked for more than the module can address.
    OutOfMemory = 2,
}

/// Why the module trapped (a [`TrapCause`]), read by the wrapper after a
/// call traps: the instance is dead then, but this reads one static.
///
/// A trap without recorded panic evidence has unknown cause. The JavaScript
/// bindings separately recognize traps raised by an argument allocation.
#[wasm_bindgen(js_name = trapCause)]
#[must_use]
pub fn trap_cause() -> u32 {
    #[cfg(all(feature = "standalone", not(feature = "std"), target_arch = "wasm32"))]
    {
        standalone::TRAP.load(core::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(all(feature = "standalone", not(feature = "std"), target_arch = "wasm32")))]
    {
        TrapCause::Unknown as u32
    }
}

/// Classify a concrete absolute USD path: 1 for a prim or pseudo-root,
/// 2 for a property, 0 for other path text. AOUSD Core §7.3.3 and §7.4.
#[wasm_bindgen(js_name = pathKind)]
#[must_use]
pub fn path_kind(path: &str) -> u8 {
    let prim = |text: &str| {
        text == "/"
            || text
                .strip_prefix('/')
                .is_some_and(|segments| segments.split('/').all(layerstack::ident::is_identifier))
    };
    if prim(path) {
        1
    } else if layerstack::PropertyPath::split(path).is_ok_and(|(owner, property)| {
        prim(owner) && property.split(':').all(layerstack::ident::is_identifier)
    }) {
        2
    } else {
        0
    }
}

pub use array::ArrayHandle;
pub use edit::EditBatch;
pub use error::Error;
pub use receipt::EditReceipt;
pub use sdr::ShaderNodeRegistry;
pub use skel::{skin_normals, skin_points, skin_transform};
pub use stage::{BROWSER_LIMITS, SessionLayer, Stage, TypedSchema};
pub use storage::{HostStorage, Released};

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use wasm_bindgen::prelude::*;

/// The version of the records the module exchanges with the TypeScript
/// wrapper. It changes whenever an export's arguments or a
/// record's layout change incompatibly; the wrapper
/// refuses a module whose ABI differs from its own (`module.abi`).
pub const ABI: u32 = 11;

/// The crate version, the source revision the module was built from
/// (`LAYERSTACK_REVISION` at build time, `unknown` when unset) and [`ABI`],
/// as `[crate, revision, abi]`.
#[wasm_bindgen(js_name = nativeVersion)]
#[must_use]
pub fn native_version() -> JsValue {
    wire::Wire::List(vec![
        wire::Wire::text(env!("CARGO_PKG_VERSION")),
        wire::Wire::text(option_env!("LAYERSTACK_REVISION").unwrap_or("unknown")),
        wire::Wire::Number(f64::from(ABI)),
    ])
    .into()
}

/// The value type names an attribute may declare, with what each is: the
/// record `value::value_types` builds.
#[wasm_bindgen(js_name = valueTypes)]
#[must_use]
pub fn value_types() -> JsValue {
    value::value_types().into()
}

/// The authoring signatures of the `MaterialX` node definitions the
/// schemas bind, with each port's `MaterialX` and USD names and types and
/// its declared default: the record `schemas::materialx_nodes` builds. A
/// host authoring a shader of one of them reads its ports here; a node's
/// full interface, as Sdr describes it, is in a [`ShaderNodeRegistry`].
#[wasm_bindgen(js_name = materialxAuthoringSignatures)]
#[must_use]
pub fn materialx_authoring_signatures() -> JsValue {
    schemas::materialx_nodes().into()
}

/// The shader nodes of the `<nodedef>`s a `MaterialX` document declares,
/// with the included documents the host fetched (the text of the include
/// `hrefs[i]` is `includes[i]`) merged first, and the primary UV set
/// `primary_uv_name` (`st` when `None`): the record
/// `sdr::materialx_document_shader_nodes` builds.
///
/// # Errors
///
/// `argument.invalid` for text that is not a `MaterialX` document, an
/// include that is not one, or includes that form a cycle.
#[wasm_bindgen(js_name = materialxDocumentShaderNodes)]
pub fn materialx_document_shader_nodes(
    text: &str,
    uri: &str,
    hrefs: Vec<String>,
    includes: Vec<String>,
    primary_uv_name: Option<String>,
) -> Result<JsValue, JsValue> {
    Ok(sdr::materialx_document_shader_nodes(text, uri, &hrefs, &includes, primary_uv_name)?.into())
}

/// The linear Rec. 709 color of a blackbody at `kelvin` (clamped to
/// 1000–10000 K), normalized to unit luminance, as OpenUSD's
/// `UsdLuxBlackbodyTemperatureAsRgb`: what a light's `colorTemperature`
/// multiplies its color by.
///
/// # Errors
///
/// `argument.invalid` for a temperature that is not finite.
#[wasm_bindgen(js_name = blackbodyTemperatureRgb)]
pub fn blackbody_temperature_rgb(kelvin: f32) -> Result<Vec<f32>, JsValue> {
    use alloc::string::ToString;
    layerstack_schemas::light::blackbody_temperature_rgb(kelvin)
        .map(|rgb| rgb.to_vec())
        .map_err(|problem| Error::new("argument.invalid", problem.to_string()).into())
}

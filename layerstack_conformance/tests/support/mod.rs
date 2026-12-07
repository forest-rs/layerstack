// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Helpers the conformance test modules share.

pub(crate) mod layer_json;
pub(crate) mod notices;
pub(crate) mod schema_scene;
pub(crate) mod scratch;

use std::cell::Cell;
use std::sync::Once;

thread_local! {
    static SILENT_PANICS: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the panic hook suppressed on the current thread only.
///
/// Installs a single delegating hook once per test binary so parallel tests
/// calling `catch_unwind` never race on process-global `std::panic::set_hook`.
pub(crate) fn with_silent_panics<R>(f: impl FnOnce() -> R) -> R {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !SILENT_PANICS.with(Cell::get) {
                previous(info);
            }
        }));
    });
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            SILENT_PANICS.with(|flag| flag.set(self.0));
        }
    }
    let prior = SILENT_PANICS.with(|flag| flag.replace(true));
    let _reset = Reset(prior);
    f()
}

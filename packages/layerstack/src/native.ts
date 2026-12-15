// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/**
 * `@forest-rs/layerstack/native`: the shapes of the native module the
 * package wraps, for passing a module built by another crate that links
 * `layerstack_wasm` to `Layerstack` from `@forest-rs/layerstack/embedded`
 * or `loadLayerstack` from the root export. These types follow the native ABI.
 *
 * @module
 */

export type { NativeArrayHandle } from "./arrays.js";
export type { NativeEditBatch } from "./edits.js";
export type { NativeModule, NativeReceipt, NativeStage, NativeTarget } from "./stage.js";

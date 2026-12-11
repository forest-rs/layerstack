// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The native C ABI for Layerstack. See `include/layerstack.h` for the
//! public declarations and ownership contract.

mod abi;
mod document;

pub use abi::*;

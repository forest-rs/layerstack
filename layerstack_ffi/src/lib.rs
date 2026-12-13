// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The native C ABI for Layerstack. See `include/layerstack.h` for the
//! public declarations and ownership contract.

mod abi;
mod clips_abi;
mod composition;
mod composition_abi;
mod document;
mod edit_abi;
mod edit_target_abi;
mod impact;
mod inspection;
mod inspection_abi;
mod instances;
mod instances_abi;
mod layers_abi;
mod load_abi;
mod mesh_abi;
mod metadata;
mod metadata_abi;
mod navigation;
mod navigation_abi;
mod numeric;
mod numeric_abi;
mod opinions;
mod opinions_abi;
mod path_list_abi;
mod primvar;
mod primvar_abi;
mod schema;

mod schema_abi;
mod shading;
mod shading_abi;
mod shading_edit;
mod skel;
mod skel_abi;
mod timing_abi;
mod validation;
mod validation_abi;

pub use abi::*;
pub use clips_abi::*;
pub use composition_abi::*;
pub use edit_abi::*;
pub use edit_target_abi::*;
pub use impact::LsChangeImpact;
pub use inspection_abi::*;
pub use instances_abi::*;
pub use layers_abi::*;
pub use load_abi::*;
pub use mesh_abi::*;
pub use metadata_abi::*;
pub use navigation_abi::*;
pub use numeric_abi::*;
pub use opinions_abi::*;
pub use path_list_abi::*;
pub use primvar_abi::*;
pub use schema_abi::*;
pub use shading_abi::*;
pub use skel_abi::*;
pub use timing_abi::*;
pub use validation_abi::*;

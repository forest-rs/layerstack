// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pure-Rust, `no_std + alloc`, zero-`unsafe` `MaterialX` (`.mtlx`) reader,
//! writer, and USD `UsdShade` layer translator for [`layerstack`].
//!
//! Translates `MaterialX` 1.38/1.39 XML documents directly into
//! [`layerstack::Layer`]s following OpenUSD 26.11 `usdMtlx`
//! (`pxr/usd/usdMtlx/reader.cpp`) conventions, and serializes USD `UsdShade`
//! layers back to deterministic `.mtlx` XML via [`write_mtlx`]:
//!
//! - Root `/MaterialX` prim containing `Materials`, `Shaders`, `NodeGraphs`,
//!   `Collections`, and `Looks`, plus `/ModelRoot` (`LookVariant`) when looks
//!   are authored.
//! - `<surfacematerial>` / `<volumematerial>` → `Material` prims under
//!   `/MaterialX/Materials` with `MaterialXConfigAPI`, `config:mtlx:version`,
//!   promoted interface `inputs:*`, and `outputs:mtlx:surface`,
//!   `outputs:mtlx:displacement`, and `outputs:mtlx:volume` connections.
//! - Shader nodes (`standard_surface`, `open_pbr_surface`, `gltf_pbr`,
//!   `UsdPreviewSurface`, `image`, `tiledimage`, `geompropvalue`, math/color
//!   nodes, and arbitrary custom `<nodedef>`s) → `Shader` definitions under
//!   `/MaterialX/Shaders` internally referenced into each owning `Material`,
//!   preserving strict `UsdShadeMaterial` encapsulation even for shared shaders.
//! - Each shader's `info:id` names the `<nodedef>` OpenUSD would choose
//!   (`_FindMatchingNodeDef` in `reader.cpp`): the document's own
//!   definitions first, then the `MaterialX` 1.39.5 standard library
//!   ([`layerstack_schemas::materialx::standard_library`]), matching the
//!   node's category, type, the type of each input it authors, and version.
//!   A node no definition matches gets no `info:id` and no outputs, and a
//!   material's shader none matches is not translated; both are reported in
//!   [`MtlxReadResult::diagnostics`]. A document with `<xi:include>`s it has
//!   not merged ([`IncludeDirective::merged`]), as [`read_mtlx`] reads
//!   them, or still older than 1.39 may use definitions it cannot show: its
//!   unmatched nodes are kept, without an `info:id`, with an `out` of the
//!   node's type, and reported. Like OpenUSD, a node whose
//!   definition a `<nodegraph>` of the document implements names the
//!   document as its `info:mtlx:sourceAsset`
//!   ([`MtlxDocument::source_uri`]).
//! - `<nodegraph>` (including functional `<nodegraph nodedef="...">`, or a
//!   graph an `<implementation nodegraph="...">` links to its definition) →
//!   `NodeGraph` prims under `/MaterialX/NodeGraphs` with interface inputs,
//!   internal shader nodes, channel swizzle lowering for documents older
//!   than 1.38 (`channels="..."` → `ND_extract_*`, `ND_convert_float_*`,
//!   `ND_swizzle_*_*`), optional
//!   `defaultgeomprop` shader synthesis, and connected outputs, internally
//!   referenced into each material that consumes them.
//! - Top-level graphless pattern/utility nodes → `Shader` prims inside a
//!   `NodeGraph` at `/MaterialX/NodeGraphs`, internally referenced by materials
//!   that connect to them.
//! - `<collection>`, `<look inherit="...">`, `<materialassign>`, and
//!   `<variantassign>` → `/MaterialX/Collections` (`CollectionAPI:*`),
//!   `/MaterialX/Looks` (`MaterialBindingAPI`), and `/ModelRoot` (`LookVariant`).
//! - Layer color management (`cms` → `colorManagementSystem`, `cmsconfig` →
//!   `colorConfiguration`, `colorspace` → `customLayerData.colorSpace`),
//!   per-port `colorSpace` metadata, `renderType` on custom types, and
//!   active `fileprefix`-resolved `asset` paths.
//! - The UI attributes `usdMtlx` translates (`_SetUIAttributes`): an
//!   input of a node in a node graph, or of a node graph's interface, takes
//!   `helptext` then `doc` as its `documentation`, `enum` as
//!   `allowedTokens`, `uifolder` as `displayGroup` (`/` becoming `:`) and
//!   `uiname` as `displayName`; a material's inputs and every output take
//!   `doc` alone.
//! - A 1.38 document is upgraded to 1.39 as it is read, as `MaterialX`'s
//!   reader upgrades it before OpenUSD translates it: `channels`
//!   attributes, `swizzle`, thin-film `layer`, `subsurface_bsdf`,
//!   `switch`, `atan2` and `normalmap` nodes take their 1.39 forms
//!   ([`MtlxDocument::upgraded_from`]).
//! - A namespace prefix used without a declaration is read as part of the
//!   name, as `MaterialX`'s reader (pugixml) reads it, with a warning
//!   ([`MtlxDocument::diagnostics`]); a node's category is matched to
//!   definitions by qualified node ([`NodeDef::namespace`]).
//! - `<xi:include>` and `filename` texture paths reported explicitly in
//!   [`ExternalDependencies`].
//!
//! [`standard_shader_nodes`] (or [`standard_shader_nodes_with`], given
//! the library's attribute table), [`shader_nodes`] and [`shader_node_for`]
//! describe the standard library's and a document's `<nodedef>`s as shader
//! nodes
//! ([`layerstack_schemas::sdr::ShaderNode`]: types, defaults, labels,
//! pages, hints, options), as OpenUSD's `usdMtlx` Sdr plugins do
//! ([`sdr`]). With `materialx-attributes`, pass a layer's `info:id` values to
//! `standard_shader_nodes_for` to build just the standard nodes it uses.
//!
//! The default `materialx-attributes` feature embeds the standard
//! library's attribute table (about 59 KB) for [`standard_shader_nodes`];
//! without it, a build supplies the table at run time
//! ([`layerstack_schemas::materialx::MaterialXAttributes::parse`]). Reading
//! and translating `.mtlx` never needs it.
//!
//! With the default `io` feature enabled, [`MtlxFileFormat`] implements
//! [`layerstack_io::FileFormat`] (both `read` and `write`) so `StageDocument`
//! can open and export `.mtlx` files directly or compose `.mtlx` layers
//! referenced from `.usda`, `.usdc`, or `.usdz` stages.
//!
//! # Example
//!
//! ```
//! use layerstack::{InMemoryStore, LayerId, Stage, StageOptions, Time};
//! use layerstack_mtlx::{MtlxOptions, read_mtlx};
//!
//! let xml = r#"<materialx version="1.39">
//!   <standard_surface name="SR_paint" type="surfaceshader">
//!     <input name="specular_roughness" type="float" value="0.25" />
//!   </standard_surface>
//!   <surfacematerial name="M_paint" type="material">
//!     <input name="surfaceshader" type="surfaceshader" nodename="SR_paint" />
//!   </surfacematerial>
//! </materialx>"#;
//!
//! let mut store = InMemoryStore::default();
//! let read = read_mtlx(xml, LayerId(1), store.tokens(), store.paths(), &MtlxOptions::default())?;
//! store.insert_layer(read.layer);
//!
//! let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
//! assert_eq!(
//!     stage
//!         .view(&store)
//!         .attribute("/MaterialX/Materials/M_paint.inputs:specular_roughness")
//!         .and_then(|a| a.value::<f32>(Time::Default)),
//!     Some(0.25)
//! );
//! # Ok::<(), layerstack_mtlx::MtlxError>(())
//! ```

#![no_std]

extern crate alloc;

use alloc::{string::String, vec::Vec};

use layerstack::{Layer, LayerId, PathInterner, TokenInterner};

pub mod error;
#[cfg(feature = "io")]
pub mod format;
pub mod model;
mod nodedef;
pub mod sdr;
pub mod translate;
mod tree;
pub mod types;
mod upgrade;
pub mod writer;
pub mod xml;

pub use error::{DiagnosticSeverity, MtlxDiagnostic, MtlxError, MtlxErrorKind};
#[cfg(feature = "io")]
pub use format::MtlxFileFormat;
pub use model::{
    Collection, Implementation, ImplementationSource, IncludeDirective, Look, MaterialAssign,
    MtlxDocument, MtlxProperty, NodeDef, NodeGraph, PortInput, PortOutput, PropertySet, ShaderNode,
    TypeDef, UiRange, Variant, VariantAssign, VariantSet,
};
pub use sdr::{shader_node_for, shader_nodes, standard_shader_nodes_with};
#[cfg(feature = "materialx-attributes")]
pub use sdr::{standard_shader_nodes, standard_shader_nodes_for};
pub use translate::translate_document;
pub use types::{MtlxType, apply_file_prefix, parse_mtlx_value, sanitize_usd_identifier};
pub use writer::{MtlxWriteOptions, write_mtlx, write_mtlx_with_options};
pub use xml::{
    IncludeRequest, Included, parse_mtlx_with_includes, parse_mtlx_with_options,
    resolve_includes_with,
};

/// Configuration and explicit resource limits for reading `.mtlx` documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtlxOptions {
    /// Maximum accepted XML input size in bytes (default: 16 MiB).
    pub max_bytes: usize,
    /// Maximum XML element nesting depth (default: 64).
    pub max_depth: usize,
    /// Maximum number of XML elements processed per document (default: 100,000).
    pub max_elements: usize,
    /// Maximum element count for a single `MaterialX` array literal (default: 1,000,000).
    pub max_array_len: usize,
    /// Maximum transitive `<xi:include>` nesting depth (default: 16).
    pub max_include_depth: usize,
    /// Name of the top-level USD `Scope` prim (default: `"MaterialX"`).
    pub root_prim_name: String,
    /// Whether to emit `<look>` / `<materialassign>` elements under
    /// `/MaterialX/Looks` (default: `true`).
    pub include_looks: bool,
    /// Whether to synthesize `ND_texcoord_*` / `ND_normal_*` / `ND_position_*`
    /// / `ND_geompropvalue_*` shaders for unbound `<nodedef>` inputs carrying a
    /// `defaultgeomprop` attribute (default: `false`).
    ///
    /// Reference: OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp`
    /// (`AddDefaultGeompropNodes`).
    pub bind_default_geomprops: bool,
    /// When `true`, unresolved connections, unknown types, and duplicate
    /// sibling names fail with [`MtlxError`]; when `false` (default), they are
    /// recorded in [`MtlxReadResult::diagnostics`] so partial material
    /// libraries remain inspectable.
    pub strict: bool,
}

impl Default for MtlxOptions {
    fn default() -> Self {
        Self {
            max_bytes: 16 * 1024 * 1024,
            max_depth: 64,
            max_elements: 100_000,
            max_array_len: 1_000_000,
            max_include_depth: 16,
            root_prim_name: String::from("MaterialX"),
            include_looks: true,
            bind_default_geomprops: false,
            strict: false,
        }
    }
}

impl MtlxOptions {
    /// Sets strict validation mode.
    #[must_use]
    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    /// Sets the root `Scope` prim name (default: `"MaterialX"`).
    #[must_use]
    pub fn with_root_prim_name(mut self, name: impl Into<String>) -> Self {
        self.root_prim_name = name.into();
        self
    }

    /// Enables or disables `defaultgeomprop` shader synthesis for unbound
    /// `<nodedef>` inputs (default: `false`).
    #[must_use]
    pub const fn with_default_geomprops(mut self, bind: bool) -> Self {
        self.bind_default_geomprops = bind;
        self
    }
}

/// External files referenced by a `MaterialX` document.
///
/// Returned by [`read_mtlx`] and [`translate_document`] so hosts can prefetch
/// includes, package textures into USDZ archives, or track reload dependencies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalDependencies {
    /// Targets of `<xi:include href="..." />` directives, deduplicated in
    /// document order.
    pub includes: Vec<String>,
    /// Resolved `filename` input asset paths (with `fileprefix` applied),
    /// deduplicated in document order.
    pub assets: Vec<String>,
}

/// Output of reading and translating a `MaterialX` document into a USD layer.
#[derive(Clone, Debug)]
pub struct MtlxReadResult {
    /// The translated USD [`Layer`].
    pub layer: Layer,
    /// The parsed [`MtlxDocument`] IR.
    pub document: MtlxDocument,
    /// External `<xi:include>` and `filename` dependencies discovered in the
    /// document.
    pub dependencies: ExternalDependencies,
    /// Non-fatal warnings or notes produced during translation.
    pub diagnostics: Vec<MtlxDiagnostic>,
}

/// Parses a `MaterialX` XML string using default [`MtlxOptions`].
///
/// # Errors
///
/// Returns [`MtlxError`] if the XML is malformed or exceeds default limits.
pub fn parse_mtlx(xml: &str) -> Result<MtlxDocument, MtlxError> {
    parse_mtlx_with_options(xml, &MtlxOptions::default())
}

/// Parses a `MaterialX` XML string and translates it into a USD [`Layer`].
///
/// The text has no location, as with OpenUSD's
/// `UsdMtlxFileFormat::ReadFromString`. To translate a document read from a
/// file, parse it, set [`MtlxDocument::source_uri`] and call
/// [`translate_document`]; [`MtlxFileFormat`] does so with the layer's
/// identifier.
///
/// # Errors
///
/// Returns [`MtlxError`] if parsing fails, resource limits are exceeded,
/// `<nodedef>` inheritance is cyclic, or strict validation fails.
pub fn read_mtlx(
    xml: &str,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    options: &MtlxOptions,
) -> Result<MtlxReadResult, MtlxError> {
    let document = parse_mtlx_with_options(xml, options)?;
    translate_document(&document, layer_id, tokens, paths, options)
}

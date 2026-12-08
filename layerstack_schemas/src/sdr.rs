// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader node definitions: what a shader node's interface is.
//!
//! A [`ShaderNode`] describes one shader a scene's `Shader` prims can name
//! (by `info:id` or an implementation asset): its inputs and outputs
//! ([`ShaderProperty`]), each with an Sdr type and the USD value type it
//! maps to, a default, connectability and UI metadata (label, help, page,
//! widget, hints, options), and the node's own metadata (function,
//! context, role, label, help, primvars).
//!
//! Editors read it to show inputs a shader does not author; validators to
//! check authored shaders against their definitions; custom schemas define
//! their own nodes with it.
//!
//! This is OpenUSD's Sdr (`pxr/usd/sdr`) without its plugin discovery:
//! nodes come from explicit sources, and the caller owns what it builds.
//! The derived values (types as USD types, conformed defaults, pages,
//! primvars) follow `SdrShaderNode` and `SdrShaderProperty` as OpenUSD
//! 26.11 computes them, so a node built from the same parse reads the
//! same. Metadata is held in its legacy text form (`SdrTokenMap`), which
//! is what every OpenUSD parser produces; the typed accessors read it as
//! the named metadata classes do. The two named items text cannot hold,
//! `collections` and `pagesShownIf`, are given typed
//! ([`ShaderNode::with_collections`], [`ShaderNode::with_pages_shown_if`]).
//!
//! Each node records where it comes from ([`NodeOrigin`]). A registry
//! refuses a second node for an identifier and shading system
//! ([`ShaderNodeRegistry::register`]); a provider, a definition file or
//! document, owns what it registers, and reloading it reports what changed
//! ([`ShaderNodeRegistry::reload`]); an override sits above the registered
//! node until removed ([`ShaderNodeRegistry::replace`]).
//!
//! # Sources
//!
//! - [`parse_shader_definitions`]: a scene's shader-definition prims, as
//!   `UsdShadeShaderDefParserPlugin` reads them (a custom schema's
//!   `shaderDefs.usda`).
//! - [`usd_shaders`], [`usd_hydra`] and [`usd_lux`]: the nodes OpenUSD's
//!   `usdShaders`, `usdHydra` and `usdLux` plugins register, gathered in
//!   [`ShaderNodeRegistry::openusd`].
//! - [`ShaderNode::new`]: any other node a caller describes.
//!
//! `MaterialX` nodes, the standard library's and a document's, come from
//! `layerstack_mtlx` (`standard_shader_nodes`, `shader_nodes`, and
//! `shader_node_for` for an `mtlx` source asset), which follows OpenUSD's
//! `usdMtlx` parser: a host adds them to its registry, as OpenUSD's
//! `usdMtlx` plugin does; [`ShaderNodeRegistry::openusd`] has none.
//!
//! # From a `Shader` prim to its node
//!
//! [`Shader::implementation`](crate::usd_shade::Shader::implementation)
//! says what a shader names for a shading system: an identifier, or a
//! source asset or source code ([`ShaderImplementation`]).
//! [`ShaderNodeRegistry::node_for_shader`] looks it up; a host with a
//! resolver anchors a source asset first
//! ([`ShaderImplementation::anchored_by`],
//! [`ShaderNodeRegistry::node_for_implementation`]), which keys it as
//! OpenUSD's resolved path does. A source is never
//! parsed here: the lookup returns the request, the host parses it (a USD
//! asset with [`parse_shader_definition_for`], a `MaterialX` document with
//! `layerstack_mtlx::shader_node_for`) and registers the node
//! under the request's key ([`ShaderNodeRegistry::register_source`]), and
//! the next lookup finds it. [`shader_source_requests`] lists every
//! source a scene's shaders name, for a host to register them in one pass.
//!
//! Not here: the OSL, Args and glslfx parsers, and `SdrShaderNodeQuery`.
//!
//! A definition is independent of any store: a default that is a token is
//! held as [`Value::String`](layerstack::Value::String), and
//! [`ShaderProperty::sdf_default_value`] interns it for authoring.

pub(crate) mod builtin;
mod lookup;
mod metadata;
mod node;
mod property;
mod registry;
mod usd;
mod version;

#[cfg(feature = "usd-lux")]
pub use builtin::usd_lux;
pub use builtin::{usd_hydra, usd_shaders};
pub use lookup::{
    ShaderImplementation, ShaderNodeLookup, ShaderSourceRequest, SourceAssetRequest,
    SourceCodeRequest, shader_source_requests,
};
pub use metadata::SdrMetadata;
pub use node::{ImplementationAsset, NodeOrigin, ShaderNode, ShaderNodeHeader, keys as node_keys};
pub use property::{
    DefaultValue, SdfTypeIndicator, SdrOption, ShaderProperty, ShaderPropertyDef,
    ShaderPropertyType, keys as property_keys,
};
pub use registry::{
    AssetIdentity, DuplicateNode, NodeKey, RegistryUpdate, ShaderNodeRegistry, SourceKey,
};
pub use usd::{
    ShaderDefinitionIssue, ShaderDefinitionOptions, ShaderDefinitions, parse_shader_definition_for,
    parse_shader_definitions,
};
pub use version::{IdentifierParts, Version, VersionFilter};

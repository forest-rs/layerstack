// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The node a `Shader` prim names.
//!
//! OpenUSD: `UsdShadeNodeDefAPI::GetShaderNodeForShadingSystem`
//! (`usdShade/nodeDefAPI.cpp`).

use super::metadata::SdrMetadata;
use super::node::ShaderNode;
use super::registry::{AssetIdentity, ShaderNodeRegistry, SourceKey};
use super::usd::authoring_layer;
use crate::Scene;
use crate::assets::AssetReference;
use crate::usd_shade::{NodeDefApiImplementationSource, Shader};
use alloc::{sync::Arc, vec::Vec};
use layerstack::{AssetResolver, PathId, PrimPredicate};

/// What a `Shader` prim's implementation names for a shading system
/// ([`Shader::implementation`]): an identifier to look up, or a source
/// asset or source code to parse.
///
/// OpenUSD makes the same choice in `GetShaderNodeForShadingSystem` before
/// it asks its registry, which parses a source on first use.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShaderImplementation {
    /// The shader is implemented by `info:id`, this identifier.
    Identifier(Arc<str>),
    /// The shader is implemented by a source asset.
    SourceAsset(SourceAssetRequest),
    /// The shader is implemented by inline source code.
    SourceCode(SourceCodeRequest),
}

impl ShaderImplementation {
    /// The key a node parsed from the source is registered under
    /// ([`ShaderNodeRegistry::register_source`]); `None` for an identifier.
    #[must_use]
    pub fn source_key(&self) -> Option<SourceKey> {
        match self {
            Self::Identifier(_) => None,
            Self::SourceAsset(request) => Some(request.key()),
            Self::SourceCode(request) => Some(request.key()),
        }
    }

    /// With a source asset anchored by `resolver`
    /// ([`SourceAssetRequest::anchored_by`]); an identifier or source code
    /// as it is.
    #[must_use]
    pub fn anchored_by(self, resolver: &dyn AssetResolver) -> Self {
        match self {
            Self::SourceAsset(request) => Self::SourceAsset(request.anchored_by(resolver)),
            other => other,
        }
    }
}

/// A source asset a `Shader` names for a shading system, and what OpenUSD
/// passes its parser with it (`SdrRegistry::GetShaderNodeFromAsset`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceAssetRequest {
    /// The asset (`info:<system>:sourceAsset`, or the universal
    /// `info:sourceAsset`), with the layer that authors it: anchor it with
    /// the host's resolver to load it.
    pub asset: AssetReference,
    /// The identifier of the layer that authors the asset, when it has one.
    pub authoring_layer: Option<Arc<str>>,
    /// The identifier the host's resolver anchored the asset to, which is
    /// where to read it from and what keys it ([`Self::anchored_by`]);
    /// `None` when it was not anchored. [`Shader::implementation`] leaves
    /// it `None`: a scene has no resolver.
    pub anchored_identifier: Option<Arc<str>>,
    /// The node of the asset it names, when the asset defines several
    /// (`info:<system>:sourceAsset:subIdentifier`). An empty one names
    /// none, as OpenUSD reads the empty token.
    pub sub_identifier: Option<Arc<str>>,
    /// The shading system asked for, which may differ from the one the
    /// asset was authored for when the universal asset stands in.
    pub shading_system: Arc<str>,
    /// The shader's `sdrMetadata`.
    pub sdr_metadata: SdrMetadata,
}

impl SourceAssetRequest {
    /// With the asset anchored by `resolver` to the layer that authors it
    /// ([`AssetReference::anchor`]): [`Self::anchored_identifier`] is the
    /// identifier made, or `None` when the resolver cannot anchor it.
    /// Anchoring reads nothing. A host anchors with the resolver its scene
    /// was composed with (`StageDocument::layer_locations` in
    /// `layerstack_io`), as OpenUSD resolves the asset before it hashes the
    /// request.
    #[must_use]
    pub fn anchored_by(mut self, resolver: &dyn AssetResolver) -> Self {
        self.anchored_identifier = self
            .asset
            .anchor(resolver)
            .ok()
            .map(|anchored| Arc::from(anchored.identifier));
        self
    }

    /// The key a node parsed for this request is registered under: the
    /// asset by its anchored identifier when it has one, else as authored
    /// ([`AssetIdentity`]); an empty sub-identifier keys as none does.
    #[must_use]
    pub fn key(&self) -> SourceKey {
        SourceKey::Asset {
            asset: match &self.anchored_identifier {
                Some(identifier) => AssetIdentity::Anchored(identifier.clone()),
                None => AssetIdentity::Authored {
                    asset_path: Arc::from(self.asset.asset_path.as_str()),
                    authoring_layer: self.authoring_layer.clone(),
                },
            },
            sub_identifier: self.sub_identifier.clone().filter(|name| !name.is_empty()),
            shading_system: self.shading_system.clone(),
            sdr_metadata: self.sdr_metadata.clone(),
        }
    }
}

/// Inline source code a `Shader` names for a shading system, and what
/// OpenUSD passes its parser with it
/// (`SdrRegistry::GetShaderNodeFromSourceCode`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCodeRequest {
    /// The source code (`info:<system>:sourceCode`, or the universal
    /// `info:sourceCode`).
    pub source_code: Arc<str>,
    /// The shading system asked for, whose parser OpenUSD uses.
    pub shading_system: Arc<str>,
    /// The shader's `sdrMetadata`.
    pub sdr_metadata: SdrMetadata,
}

impl SourceCodeRequest {
    /// The key a node parsed for this request is registered under.
    #[must_use]
    pub fn key(&self) -> SourceKey {
        SourceKey::Code {
            source_code: self.source_code.clone(),
            shading_system: self.shading_system.clone(),
            sdr_metadata: self.sdr_metadata.clone(),
        }
    }
}

impl Shader<'_> {
    /// What the shader's implementation names for `shading_system`, as
    /// OpenUSD's `GetShaderNodeForShadingSystem` reads it: its `info:id`
    /// when it is implemented by identifier (an unknown
    /// `info:implementationSource` counts as identifier, as OpenUSD reads
    /// it); otherwise its source asset or source code for the shading
    /// system, falling back to the universal one (`info:sourceAsset`). The
    /// shading systems a source is authored for are
    /// [`NodeDefApi::source_types`](crate::usd_shade::NodeDefApi::source_types).
    ///
    /// `None` when it names nothing for the shading system: no `info:id`,
    /// or no source asset or source code for it or the universal one.
    #[must_use]
    pub fn implementation(&self, shading_system: &str) -> Option<ShaderImplementation> {
        let node_def = self.node_def_api();
        let sdr_metadata = || -> SdrMetadata {
            self.sdr_metadata_strings()
                .into_iter()
                .map(|(key, value)| (key, Arc::<str>::from(value.as_str())))
                .collect()
        };
        Some(match node_def.effective_implementation_source() {
            NodeDefApiImplementationSource::SourceAsset => {
                let asset = node_def.source_asset(shading_system)?;
                ShaderImplementation::SourceAsset(SourceAssetRequest {
                    authoring_layer: authoring_layer(&self.scene(), &asset),
                    asset,
                    anchored_identifier: None,
                    // OpenUSD reads an empty one as none: one key.
                    sub_identifier: node_def
                        .source_asset_subidentifier(shading_system)
                        .filter(|name| !name.is_empty())
                        .map(Arc::from),
                    shading_system: Arc::from(shading_system),
                    sdr_metadata: sdr_metadata(),
                })
            }
            NodeDefApiImplementationSource::SourceCode => {
                ShaderImplementation::SourceCode(SourceCodeRequest {
                    source_code: node_def.source_code(shading_system)?,
                    shading_system: Arc::from(shading_system),
                    sdr_metadata: sdr_metadata(),
                })
            }
            _ => ShaderImplementation::Identifier(Arc::from(node_def.shader_id()?)),
        })
    }
}

/// The registry's node for what a `Shader` prim's implementation names,
/// or why there is none ([`ShaderNodeRegistry::node_for_shader`]).
///
/// OpenUSD looks a shader up by its `info:id`, or parses the node from its
/// source asset or source code with a parser plugin on first use.
/// [`ShaderNodeRegistry`] never parses: for a source no node is registered
/// for, it returns the request, which a host parses (a USD asset with
/// [`parse_shader_definition_for`](super::parse_shader_definition_for), a
/// `MaterialX` document with `layerstack_mtlx::shader_node_for`) and
/// registers under its key ([`SourceAssetRequest::key`],
/// [`ShaderNodeRegistry::register_source`]) for the next lookup to find.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ShaderNodeLookup<'r> {
    /// The registry's node: for the shader's `info:id` and the shading
    /// system, or registered for its source.
    Found(&'r Arc<ShaderNode>),
    /// The shader is implemented by `info:id`, which names no node of any
    /// shading system in the registry.
    UnknownIdentifier {
        /// The `info:id`.
        identifier: Arc<str>,
    },
    /// The shader is implemented by `info:id`, which names nodes of other
    /// shading systems in the registry but not of the one asked for: an
    /// editor can offer one of those
    /// ([`ShaderNodeRegistry::nodes_by_identifier`]).
    UnavailableInSystem {
        /// The `info:id`.
        identifier: Arc<str>,
        /// The shading system asked for.
        requested: Arc<str>,
        /// The shading systems that define it, in registration order.
        available_systems: Vec<Arc<str>>,
    },
    /// The shader is implemented by a source asset no node is registered
    /// for, which OpenUSD would parse with the parser for its extension.
    UnregisteredAsset(SourceAssetRequest),
    /// The shader is implemented by source code no node is registered for,
    /// which OpenUSD would parse with the shading system's parser.
    UnregisteredCode(SourceCodeRequest),
    /// The shader names nothing for the shading system
    /// ([`Shader::implementation`] is `None`).
    NoImplementation,
}

impl ShaderNodeLookup<'_> {
    /// The node found, if any.
    #[must_use]
    pub fn node(&self) -> Option<&Arc<ShaderNode>> {
        match self {
            Self::Found(node) => Some(node),
            _ => None,
        }
    }
}

impl ShaderNodeRegistry {
    /// The node `shader` names for `shading_system`, as OpenUSD's
    /// `GetShaderNodeForShadingSystem` finds it: what
    /// [`Shader::implementation`] names, looked up by identifier and
    /// shading system ([`Self::node`]), or by source key
    /// ([`Self::node_by_source`]), the asset as authored. A host with a
    /// resolver anchors the request first, so that the keys it registers
    /// sources under name assets as OpenUSD does
    /// ([`Self::node_for_implementation`]).
    ///
    /// The `glslfx` shading system finds the preview surface family of
    /// [`ShaderNodeRegistry::openusd`]; `USD` its lights (whose `Shader`
    /// prims are rare: a light's own `light:shaderId` names the node). To
    /// choose between the shading systems that define an identifier, use
    /// [`Self::node_by_identifier`] with a priority, or
    /// [`Self::nodes_by_identifier`] for all of them.
    #[doc(alias = "GetShaderNodeForShadingSystem")]
    #[doc(alias = "GetShaderNodeForSourceType")]
    #[must_use]
    pub fn node_for_shader(
        &self,
        shader: &Shader<'_>,
        shading_system: &str,
    ) -> ShaderNodeLookup<'_> {
        match shader.implementation(shading_system) {
            None => ShaderNodeLookup::NoImplementation,
            Some(implementation) => self.node_for_implementation(implementation, shading_system),
        }
    }

    /// The node `implementation`, what a `Shader` names for
    /// `shading_system` ([`Shader::implementation`]), names: as
    /// [`Self::node_for_shader`] finds it, with the request as given,
    /// anchored or not. A host with a resolver looks up
    /// `shader.implementation(system)` anchored by it
    /// ([`ShaderImplementation::anchored_by`]).
    #[must_use]
    pub fn node_for_implementation(
        &self,
        implementation: ShaderImplementation,
        shading_system: &str,
    ) -> ShaderNodeLookup<'_> {
        match implementation {
            ShaderImplementation::Identifier(identifier) => {
                if let Some(node) = self.node(&identifier, shading_system) {
                    return ShaderNodeLookup::Found(node);
                }
                let available_systems: Vec<Arc<str>> = self
                    .nodes_by_identifier(&identifier)
                    .map(|node| Arc::from(node.shading_system()))
                    .collect();
                if available_systems.is_empty() {
                    ShaderNodeLookup::UnknownIdentifier { identifier }
                } else {
                    ShaderNodeLookup::UnavailableInSystem {
                        identifier,
                        requested: Arc::from(shading_system),
                        available_systems,
                    }
                }
            }
            ShaderImplementation::SourceAsset(request) => {
                match self.node_by_source(&request.key()) {
                    Some(node) => ShaderNodeLookup::Found(node),
                    None => ShaderNodeLookup::UnregisteredAsset(request),
                }
            }
            ShaderImplementation::SourceCode(request) => {
                match self.node_by_source(&request.key()) {
                    Some(node) => ShaderNodeLookup::Found(node),
                    None => ShaderNodeLookup::UnregisteredCode(request),
                }
            }
        }
    }
}

/// A source a `Shader` prim names for one of its source types: what a host
/// parses and registers ([`ShaderNodeRegistry::register_source`]) before
/// it looks the shader up or validates it ([`shader_source_requests`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShaderSourceRequest {
    /// The `Shader` prim.
    pub shader: PathId,
    /// The source type (shading system) it names the source for: the
    /// `<type>` of its `info:<type>:sourceAsset` or `info:<type>:sourceCode`.
    pub source_type: Arc<str>,
    /// The source asset or source code, for that source type
    /// ([`Shader::implementation`]): its asset not anchored. A host with a
    /// resolver anchors it ([`ShaderImplementation::anchored_by`]) and
    /// registers the node under the anchored key, which
    /// `ValidationContext::validate_with_resolver` looks up. The anchored
    /// key is what the resolver finds when it anchors: a search path
    /// (`defs.usda`) anchors beside its layer only once an asset there is
    /// known, as OpenUSD's resolved path changes when the file appears,
    /// so a host anchors after it has given the document what it has.
    pub implementation: ShaderImplementation,
}

/// Every source the `Shader` prims of `scene` name, per shader and source
/// type ([`NodeDefApi::source_types`](crate::usd_shade::NodeDefApi::source_types)),
/// in namespace order: a host registers a node for each before it
/// validates shaders against its registry (`ShaderSdrCompliance`), so
/// that one pass parses every source. The prims are those a validation
/// run visits: the default predicate's, and instance proxies. Shaders
/// implemented by `info:id` name none; a source type whose attribute
/// holds no value is left out. Several shaders may name one source: the
/// request's key ([`ShaderImplementation::source_key`]) tells.
///
/// OpenUSD parses each source on its first lookup
/// (`SdrRegistry::GetShaderNodeFromAsset`,
/// `GetShaderNodeFromSourceCode`); layerstack's registry never parses.
///
/// Spec: AOUSD Core §11.3 (traversal predicates).
#[must_use]
pub fn shader_source_requests(scene: &Scene<'_>) -> Vec<ShaderSourceRequest> {
    const PRIMS: PrimPredicate = PrimPredicate {
        traverse_instance_proxies: true,
        ..PrimPredicate::DEFAULT
    };
    let Some(root) = scene.root() else {
        return Vec::new();
    };
    let mut requests = Vec::new();
    for prim in scene.stage().prim_range(root, scene.store(), PRIMS) {
        let Some(shader) = Shader::get(scene, prim) else {
            continue;
        };
        for source_type in shader.node_def_api().source_types() {
            if let Some(
                implementation @ (ShaderImplementation::SourceAsset(_)
                | ShaderImplementation::SourceCode(_)),
            ) = shader.implementation(source_type)
            {
                requests.push(ShaderSourceRequest {
                    shader: prim,
                    source_type: Arc::from(source_type),
                    implementation,
                });
            }
        }
    }
    requests
}

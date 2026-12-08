// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader nodes from USD shader definitions: `Shader` prims whose inputs
//! and outputs are the node's interface.
//!
//! OpenUSD: `UsdShadeShaderDefParserPlugin` (`usdShade/shaderDefParser.cpp`)
//! and `UsdShadeShaderDefUtils` (`usdShade/shaderDefUtils.cpp`).

use super::lookup::SourceAssetRequest;
use super::metadata::SdrMetadata;
use super::node::{
    ImplementationAsset, NodeOrigin, ShaderNode, ShaderNodeHeader, keys as node_keys,
};
use super::property::{DefaultValue, SdrOption, ShaderPropertyDef, ShaderPropertyType, keys};
use super::version::IdentifierParts;
use crate::Scene;
use crate::assets::{AssetAnchorError, AssetReference};
use crate::diagnostic::{Describe, Names, with_store};
use crate::shading::PortKind;
use crate::usd_shade::{NodeDefApiImplementationSource, Shader};
use alloc::{format, string::String, sync::Arc, vec::Vec};
use layerstack::{AssetResolver, PathId, PrimPredicate, PropertyPath, Time, TokenInterner, Value};

/// An input or output of a USD shader definition, independent of any
/// store: what `UsdShadeShaderDefUtils::GetProperties` reads from a
/// `UsdShadeInput` or `UsdShadeOutput`.
pub(crate) struct UsdPort {
    /// The name after `inputs:` or `outputs:`.
    pub(crate) name: Arc<str>,
    /// Whether it is an output.
    pub(crate) is_output: bool,
    /// The USD type name (`color3f`, `token[]`).
    pub(crate) type_name: Arc<str>,
    /// The value at the default time, with tokens as text; outputs have none.
    pub(crate) default: Option<Value>,
    /// The `sdrMetadata` entries, as text.
    pub(crate) sdr_metadata: Vec<(Arc<str>, Arc<str>)>,
    /// Whether `connectability` is `interfaceOnly`.
    pub(crate) interface_only: bool,
    /// The `allowedTokens`.
    pub(crate) allowed_tokens: Vec<Arc<str>>,
}

/// The Sdr type a USD type name maps to, and whether its array size comes
/// from the default (`None`) or is fixed (`Some`); `None` for a type Sdr
/// does not map (OpenUSD reports a runtime error and declares it
/// `unknown`).
///
/// OpenUSD: `_GetShaderPropertyTypeAndArraySize` (`shaderDefUtils.cpp`).
fn sdr_type_of(type_name: &str) -> Option<(ShaderPropertyType, Option<usize>)> {
    let scalar = type_name.strip_suffix("[]").unwrap_or(type_name);
    Some(match scalar {
        "int" | "bool" => (ShaderPropertyType::Int, None),
        "int2" => (ShaderPropertyType::Int, Some(2)),
        "int3" => (ShaderPropertyType::Int, Some(3)),
        "int4" => (ShaderPropertyType::Int, Some(4)),
        "string" | "token" | "asset" => (ShaderPropertyType::String, None),
        "float" => (ShaderPropertyType::Float, None),
        "float2" => (ShaderPropertyType::Float, Some(2)),
        "float3" => (ShaderPropertyType::Float, Some(3)),
        "float4" => (ShaderPropertyType::Float, Some(4)),
        "color3f" => (ShaderPropertyType::Color, None),
        "color4f" => (ShaderPropertyType::Color4, None),
        "point3f" => (ShaderPropertyType::Point, None),
        "vector3f" => (ShaderPropertyType::Vector, None),
        "normal3f" => (ShaderPropertyType::Normal, None),
        "matrix4d" => (ShaderPropertyType::Matrix, None),
        _ => return None,
    })
}

/// Whether `renderType` declares a terminal
/// (`ShaderMetadataHelpers::IsPropertyATerminal`).
fn is_terminal(metadata: &[(Arc<str>, Arc<str>)]) -> bool {
    metadata
        .iter()
        .any(|(key, value)| &**key == keys::RENDER_TYPE && value.starts_with("terminal"))
}

/// `value`, text read from a `token` or `token[]` attribute, as the tokens
/// it stands for.
fn as_tokens(value: Value) -> DefaultValue {
    match value {
        Value::String(text) => DefaultValue::Token(text),
        value => match value.array_ref() {
            Some(array) if array.iter().all(|item| matches!(*item, Value::String(_))) => {
                DefaultValue::Tokens(
                    array
                        .iter()
                        .filter_map(|item| match &*item {
                            Value::String(text) => Some(text.clone()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => DefaultValue::Value(value),
        },
    }
}

/// The bool default as the int Sdr declares it
/// (`_ConformIntTypeDefaultValue`).
fn bool_as_int(value: Value) -> Value {
    if let Value::Bool(flag) = value {
        return Value::Int(i32::from(flag));
    }
    let bools = match value.array_ref() {
        Some(layerstack::ArrayRef::Typed(typed)) => matches!(typed.element_kind(), Value::Bool(_)),
        Some(array) => array.iter().all(|item| matches!(*item, Value::Bool(_))),
        None => false,
    };
    match value.array_ref() {
        Some(array) if bools => Value::array_with_element(
            array
                .iter()
                .map(|item| Value::Int(i32::from(matches!(*item, Value::Bool(true)))))
                .collect(),
            Some(&Value::Int(0)),
        ),
        _ => value,
    }
}

/// The property OpenUSD makes of `port`, and whether its type is one Sdr
/// does not map.
///
/// OpenUSD: `_CreateSdrShaderProperty` and `GetProperties`
/// (`shaderDefUtils.cpp`).
pub(crate) fn usd_property(port: UsdPort) -> (ShaderPropertyDef, bool) {
    let UsdPort {
        name,
        is_output,
        type_name,
        default,
        sdr_metadata,
        interface_only,
        allowed_tokens,
    } = port;
    let terminal = is_terminal(&sdr_metadata);
    let mut metadata = SdrMetadata::new();
    let mut options = Vec::new();
    for (key, value) in &sdr_metadata {
        match &**key {
            "defaultInput" if !is_output => metadata.insert(keys::DEFAULT_INPUT, "1"),
            "implementationName" => metadata.insert(keys::IMPLEMENTATION_NAME, value.clone()),
            _ => metadata.insert(key.clone(), value.clone()),
        }
        if &**key == "options" {
            options = SdrOption::parse_list(value);
        }
    }
    if !is_output {
        metadata.insert(keys::CONNECTABLE, if interface_only { "0" } else { "1" });
    }
    if matches!(&*type_name, "asset" | "asset[]") {
        metadata.insert(keys::IS_ASSET_IDENTIFIER, "1");
    }
    if options.is_empty() {
        options = allowed_tokens
            .into_iter()
            .map(|token| SdrOption {
                name: token,
                value: Arc::from(""),
            })
            .collect();
    }
    metadata.insert(keys::SDR_USD_DEFINITION_TYPE, type_name.clone());
    let mut default = if is_output { None } else { default };
    let array_len = |default: &Option<Value>| {
        default
            .as_ref()
            .and_then(Value::array_ref)
            .map_or(0, |array| array.len())
    };
    let (ty, array_size, unknown) = if terminal {
        (ShaderPropertyType::Terminal, array_len(&default), false)
    } else {
        match sdr_type_of(&type_name) {
            Some((ty, fixed)) => {
                if ty == ShaderPropertyType::Int && type_name.starts_with("bool") {
                    default = default.map(bool_as_int);
                }
                (ty, fixed.unwrap_or_else(|| array_len(&default)), false)
            }
            None => (ShaderPropertyType::Unknown, 0, true),
        }
    };
    let mut def = if is_output {
        ShaderPropertyDef::output(name, ty)
    } else {
        ShaderPropertyDef::input(name, ty)
    }
    .with_array_size(array_size)
    .with_metadata(metadata)
    .with_options(options);
    if let Some(default) = default {
        // A terminal's default is not converted to strings
        // (`_GetShaderPropertyTypeAndArraySize` returns first): it stays
        // tokens.
        def = def.with_default(if terminal && matches!(&*type_name, "token" | "token[]") {
            as_tokens(default)
        } else {
            DefaultValue::Value(default)
        });
    }
    (def, unknown)
}

/// The node `header` names, from the definition's `ports` and node
/// `metadata` (its `sdrMetadata`, with any discovery metadata): `primvars`
/// gains `$<input>` for each input whose `sdrMetadata` has
/// `primvarProperty`, and `context` is set. Each issue found is passed to
/// `issue` with the port's name.
///
/// OpenUSD: `_GetSdrMetadata` (`shaderDefParser.cpp`),
/// `GetPrimvarNamesMetadataString` (`shaderDefUtils.cpp`).
pub(crate) fn usd_node(
    header: ShaderNodeHeader,
    mut metadata: SdrMetadata,
    context: &str,
    ports: Vec<UsdPort>,
    mut issue: impl FnMut(&str, bool, UsdPortIssue),
) -> ShaderNode {
    let mut primvars: Vec<Arc<str>> = Vec::new();
    if let Some(existing) = metadata
        .get(node_keys::PRIMVARS)
        .filter(|text| !text.is_empty())
    {
        primvars.push(Arc::from(existing));
    }
    let mut properties = Vec::with_capacity(ports.len());
    for port in ports {
        if !port.is_output
            && port
                .sdr_metadata
                .iter()
                .any(|(key, _)| &**key == "primvarProperty")
        {
            // A terminal is not a string either.
            let string = !is_terminal(&port.sdr_metadata)
                && sdr_type_of(&port.type_name)
                    .is_some_and(|(ty, _)| ty == ShaderPropertyType::String);
            if !string {
                issue(&port.name, false, UsdPortIssue::PrimvarPropertyNotString);
            }
            primvars.push(Arc::from(format!("${}", port.name).as_str()));
        }
        let (name, is_output) = (port.name.clone(), port.is_output);
        let (property, unknown) = usd_property(port);
        if unknown {
            issue(&name, is_output, UsdPortIssue::UnsupportedType);
        }
        properties.push(property);
    }
    if !primvars.is_empty() {
        let mut joined = String::new();
        for (index, primvar) in primvars.iter().enumerate() {
            if index > 0 {
                joined.push('|');
            }
            joined.push_str(primvar);
        }
        metadata.insert(node_keys::PRIMVARS, joined);
    }
    metadata.insert(node_keys::CONTEXT, context);
    ShaderNode::new(header, properties, metadata)
}

/// What is wrong with one port of a definition; the port's property is
/// still part of its node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UsdPortIssue {
    /// Its type has no Sdr type; it is declared `unknown`.
    UnsupportedType,
    /// Its `sdrMetadata` has `primvarProperty`, but its value is not text.
    PrimvarPropertyNotString,
}

/// A value read from a store, made independent of it: tokens become text.
pub(crate) fn detach(value: Value, tokens: &TokenInterner) -> Value {
    match value {
        Value::Token(token) => Value::String(Arc::from(tokens.resolve(token))),
        value => match value.array_ref() {
            Some(array)
                if array
                    .iter()
                    .next()
                    .is_some_and(|item| matches!(*item, Value::Token(_)))
                    || array_is_empty_token(&value) =>
            {
                Value::array_with_element(
                    array
                        .iter()
                        .map(|item| match *item {
                            Value::Token(token) => Value::String(Arc::from(tokens.resolve(token))),
                            ref other => other.clone(),
                        })
                        .collect(),
                    Some(&Value::String(Arc::from(""))),
                )
            }
            _ => value,
        },
    }
}

fn array_is_empty_token(value: &Value) -> bool {
    match value.array_ref() {
        Some(layerstack::ArrayRef::Typed(typed)) => {
            typed.is_empty() && matches!(typed.element_kind(), Value::Token(_))
        }
        _ => false,
    }
}

/// The nodes a scene's shader definitions define, and what kept the
/// others from being defined.
#[derive(Clone, Debug, Default)]
pub struct ShaderDefinitions {
    /// One node per definition and shading system, in definition order,
    /// then in the order of their `info:<system>:sourceAsset` attributes
    /// (by name, then `reorder properties`).
    pub nodes: Vec<ShaderNode>,
    /// What was skipped or is suspect, in the order found.
    pub issues: Vec<ShaderDefinitionIssue>,
    /// The origin of every node: the definition URI's file, or
    /// [`NodeOrigin::Unrecorded`] when there is no definition URI. Reload
    /// a registry with it ([`ShaderNodeRegistry::reload`]) after the file
    /// changes, so that the definitions it no longer has are removed, even
    /// when it now defines no node.
    ///
    /// [`ShaderNodeRegistry::reload`]: super::ShaderNodeRegistry::reload
    pub origin: NodeOrigin,
}

/// Why a shader definition defines no node, or a node with a suspect
/// property.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShaderDefinitionIssue {
    /// A root `Shader` defines no node: it is not implemented by
    /// `sourceAsset`, or none of its `info:<system>:sourceAsset`
    /// attributes has a usable asset.
    NoNodes {
        /// The definition prim.
        prim: PathId,
    },
    /// The definition prim's name does not split into function, name and
    /// version (`SdrFsHelpersSplitShaderIdentifier`): its second-to-last
    /// `_`-separated part is a number and its last is not.
    InvalidIdentifier {
        /// The definition prim.
        prim: PathId,
    },
    /// An `info:<system>:sourceAsset` the resolver cannot anchor; no node
    /// is defined for that shading system, as OpenUSD defines none for an
    /// asset that does not resolve.
    UnresolvedSourceAsset {
        /// The attribute.
        attribute: PropertyPath,
        /// Its asset path.
        asset_path: String,
        /// Why it cannot be anchored.
        error: AssetAnchorError,
    },
    /// A port's type has no Sdr type; its property is declared `unknown`.
    UnsupportedType {
        /// The port.
        attribute: PropertyPath,
    },
    /// An input's `sdrMetadata` has `primvarProperty`, but it is not a
    /// string, token or asset input; the node still lists it as naming a
    /// primvar, and drops it when it is not a string input.
    PrimvarPropertyNotString {
        /// The input.
        attribute: PropertyPath,
    },
    /// The definition a request names
    /// ([`SourceAssetRequest::sub_identifier`](super::SourceAssetRequest::sub_identifier))
    /// is not a root prim of the scene, or the request names none (no or
    /// an empty sub-identifier).
    MissingDefinition {
        /// The definition named.
        name: Option<Arc<str>>,
    },
}

impl ShaderDefinitionIssue {
    /// The issue in words, paths written with `store`, the store the stage
    /// was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(
        &'a self,
        store: &'a dyn layerstack::LayerStore,
    ) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for ShaderDefinitionIssue {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        match self {
            Self::NoNodes { prim } => write!(
                f,
                "shader definition {} defines no node: it is not implemented by `sourceAsset`, \
                 or has no usable `info:<system>:sourceAsset`",
                names.path(*prim)
            ),
            Self::InvalidIdentifier { prim } => write!(
                f,
                "shader definition {} has an invalid identifier: a version number is followed \
                 by a part that is not one",
                names.path(*prim)
            ),
            Self::UnresolvedSourceAsset {
                attribute,
                asset_path,
                error,
            } => write!(
                f,
                "cannot resolve the source asset @{asset_path}@ of {}: {error}",
                names.property(*attribute)
            ),
            Self::UnsupportedType { attribute } => write!(
                f,
                "{} has a type with no shader property type; it is declared `unknown`",
                names.property(*attribute)
            ),
            Self::PrimvarPropertyNotString { attribute } => write!(
                f,
                "{} is tagged `primvarProperty` but is not string-valued",
                names.property(*attribute)
            ),
            Self::MissingDefinition { name: Some(name) } => {
                write!(f, "no root prim is the shader definition `{name}`")
            }
            Self::MissingDefinition { name: None } => {
                f.write_str("the request names no shader definition: it has no sub-identifier")
            }
        }
    }
}

impl core::fmt::Display for ShaderDefinitionIssue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for ShaderDefinitionIssue {}

/// The extension of `uri`'s last path segment, without its dot; of the
/// innermost packaged path for a package-relative one (`a.usdz[b.usda]`),
/// as `ArResolver::GetExtension` reads it. File format arguments
/// (`:SDF_FORMAT_ARGS:`), which a layer identifier may carry and a
/// resolved path does not, are not part of it.
fn extension(uri: &str) -> &str {
    let uri = uri
        .split_once(":SDF_FORMAT_ARGS:")
        .map_or(uri, |(path, _)| path);
    let uri = match uri.strip_suffix(']') {
        Some(packaged) => {
            let packaged = packaged.trim_end_matches(']');
            packaged
                .rsplit_once('[')
                .map_or(packaged, |(_, inner)| inner)
        }
        None => uri,
    };
    let name = uri.rsplit(['/', '\\']).next().unwrap_or(uri);
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

/// How [`parse_shader_definitions`] names and anchors what it reads.
///
/// By default the definition URI is the identifier of the scene's root
/// layer, the discovery type its extension, and source assets are kept as
/// authored.
#[derive(Clone, Copy, Default)]
pub struct ShaderDefinitionOptions<'a> {
    definition_uri: Option<&'a str>,
    discovery_type: Option<&'a str>,
    resolver: Option<&'a dyn AssetResolver>,
}

impl core::fmt::Debug for ShaderDefinitionOptions<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ShaderDefinitionOptions")
            .field("definition_uri", &self.definition_uri)
            .field("discovery_type", &self.discovery_type)
            .field("anchored", &self.resolver.is_some())
            .finish()
    }
}

impl<'a> ShaderDefinitionOptions<'a> {
    /// The defaults: named by the root layer, assets as authored.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// With `uri` as the file the definitions were read from: each node's
    /// definition URI and origin ([`NodeOrigin::File`]), and, unless
    /// [`Self::with_discovery_type`] says otherwise, its context by its
    /// extension. For a scene whose root layer has no identifier, or one
    /// that does not name the file.
    #[must_use]
    pub fn with_definition_uri(mut self, uri: &'a str) -> Self {
        self.definition_uri = Some(uri);
        self
    }

    /// With `discovery_type` as the format the definitions were read in
    /// (`usda`, `usdc`, `usd`), which is each node's context, as OpenUSD's
    /// discovery result's type is; for a definition URI with no extension.
    #[must_use]
    pub fn with_discovery_type(mut self, discovery_type: &'a str) -> Self {
        self.discovery_type = Some(discovery_type);
        self
    }

    /// With source assets anchored by `resolver` to the layer that authors
    /// each, as OpenUSD resolves them: the identifier made is each node's
    /// implementation URI, and an asset it cannot anchor defines no node
    /// ([`ShaderDefinitionIssue::UnresolvedSourceAsset`]). A host's
    /// document resolver (`StageDocument::layer_locations` in
    /// `layerstack_io`) anchors as OpenUSD's default resolver does.
    #[must_use]
    pub fn anchored_by(mut self, resolver: &'a dyn AssetResolver) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// The definition URI for `scene`: the one given, else its root
    /// layer's identifier, else empty.
    fn definition_uri<'s>(&self, scene: &Scene<'s>) -> &'s str
    where
        'a: 's,
    {
        self.definition_uri.unwrap_or_else(|| {
            scene
                .stage()
                .root_layer()
                .and_then(|layer| scene.store().layer_identifier(layer))
                .unwrap_or_default()
        })
    }

    /// The discovery type for `definition_uri`.
    fn discovery_type<'u>(&self, definition_uri: &'u str) -> &'u str
    where
        'a: 'u,
    {
        self.discovery_type
            .unwrap_or_else(|| extension(definition_uri))
    }
}

/// The nodes the shader definitions of `scene` define: each root `Shader`
/// prim implemented by `sourceAsset` defines one node for each authored
/// `info:<system>:sourceAsset`, as OpenUSD's shader-definition discovery
/// and parser (`UsdShadeShaderDefUtils::GetDiscoveryResults`,
/// `UsdShadeShaderDefParserPlugin`) define them. This is how a custom
/// schema's `shaderDefs.usda` defines its nodes.
///
/// - The identifier is the prim's name, which also gives the function,
///   name and version ([`IdentifierParts::split`]; the version is marked
///   default).
/// - The shading system is `<system>`; the context is the discovery type,
///   the extension of the definition URI (`usda`), which is the root
///   layer's identifier unless `options` names another. The definition URI
///   is also each node's definition URI and origin.
/// - The node's metadata is the prim's `sdrMetadata`; its properties are
///   its inputs, then its outputs, in property order, with their
///   `sdrMetadata`, connectability and `allowedTokens`.
/// - Its implementation asset ([`ShaderNode::implementation_asset`]) is
///   the source asset as authored, with the layer that authors it.
///
/// OpenUSD only defines a node whose source asset resolves to an existing
/// file. Anchored ([`ShaderDefinitionOptions::anchored_by`]), a source
/// asset is anchored to the layer that authors it and the node's
/// implementation URI is the identifier made; an asset the resolver cannot
/// anchor defines no node ([`ShaderDefinitionIssue::UnresolvedSourceAsset`]).
/// Nothing is read, so whether the file exists is not checked. Not
/// anchored, the implementation URI is the authored asset path, which
/// suits an editable interface of a document with no location.
#[must_use]
pub fn parse_shader_definitions(
    scene: &Scene<'_>,
    options: &ShaderDefinitionOptions<'_>,
) -> ShaderDefinitions {
    let source = DefinitionSource::new(scene, options);
    let mut definitions = ShaderDefinitions {
        origin: source.origin.clone(),
        ..ShaderDefinitions::default()
    };
    let Some(root) = scene.view().pseudo_root() else {
        return definitions;
    };
    for prim in root.filtered_children(PrimPredicate::DEFAULT) {
        let Some(shader) = Shader::get(scene, prim.path()) else {
            continue;
        };
        let before = definitions.nodes.len();
        // `GetAuthoredProperties` order: by name, then `reorder properties`.
        let names = prim.authored_property_names();
        let systems: Vec<&str> = names
            .iter()
            .filter_map(|name| {
                let mut parts = name.split(':').filter(|part| !part.is_empty());
                match (parts.next(), parts.next(), parts.next(), parts.next()) {
                    (Some("info"), Some(system), Some("sourceAsset"), None) => Some(system),
                    _ => None,
                }
            })
            .collect();
        parse_definition(&shader, &systems, prim.name(), &source, &mut definitions);
        if definitions.nodes.len() == before {
            definitions
                .issues
                .push(ShaderDefinitionIssue::NoNodes { prim: prim.path() });
        }
    }
    definitions
}

/// What the definitions of one scene share: where they were read from and
/// how to anchor their assets.
struct DefinitionSource<'s> {
    definition_uri: &'s str,
    context: &'s str,
    origin: NodeOrigin,
    resolver: Option<&'s dyn AssetResolver>,
}

impl<'s> DefinitionSource<'s> {
    fn new<'a: 's>(scene: &Scene<'s>, options: &ShaderDefinitionOptions<'a>) -> Self {
        let definition_uri = options.definition_uri(scene);
        Self {
            definition_uri,
            context: options.discovery_type(definition_uri),
            origin: if definition_uri.is_empty() {
                NodeOrigin::Unrecorded
            } else {
                NodeOrigin::File {
                    uri: Arc::from(definition_uri),
                }
            },
            resolver: options.resolver,
        }
    }

    /// The header of the node `identifier` of `system`, implemented by
    /// `asset`; the anchoring error when the resolver cannot anchor it.
    fn header(
        &self,
        scene: &Scene<'_>,
        identifier: &str,
        system: &str,
        asset: &AssetReference,
    ) -> Result<ShaderNodeHeader, AssetAnchorError> {
        let anchored = match self.resolver {
            Some(resolver) => Some(Arc::<str>::from(asset.anchor(resolver)?.identifier)),
            None => None,
        };
        let asset_path: Arc<str> = Arc::from(asset.asset_path.as_str());
        let mut header = ShaderNodeHeader::new(identifier, system);
        header.definition_uri = Arc::from(self.definition_uri);
        header.implementation_uri = anchored.clone().unwrap_or_else(|| asset_path.clone());
        header.origin = self.origin.clone();
        header.implementation_asset = Some(ImplementationAsset {
            asset_path,
            authoring_layer: authoring_layer(scene, asset),
            anchored_identifier: anchored,
        });
        Ok(header)
    }
}

/// The identifier of the layer that authors `asset`, when it has one.
pub(crate) fn authoring_layer(scene: &Scene<'_>, asset: &AssetReference) -> Option<Arc<str>> {
    let layer = asset.source.as_ref()?.layer;
    scene.store().layer_identifier(layer).map(Arc::from)
}

fn parse_definition(
    shader: &Shader<'_>,
    systems: &[&str],
    identifier: &str,
    source: &DefinitionSource<'_>,
    definitions: &mut ShaderDefinitions,
) {
    let node_def = shader.node_def_api();
    if node_def.effective_implementation_source() != NodeDefApiImplementationSource::SourceAsset {
        return;
    }
    let scene = shader.scene();
    let tokens = scene.store().tokens();
    let prim = shader.path();
    let Some(parts) = IdentifierParts::split(identifier) else {
        definitions
            .issues
            .push(ShaderDefinitionIssue::InvalidIdentifier { prim });
        return;
    };
    for &system in systems {
        let Some(asset) = node_def
            .source_asset(system)
            .filter(|asset| !asset.asset_path.is_empty())
        else {
            continue;
        };
        let attribute =
            PropertyPath::new(prim, tokens.intern(format!("info:{system}:sourceAsset")));
        let mut header = match source.header(&scene, identifier, system, &asset) {
            Ok(header) => header,
            Err(error) => {
                definitions
                    .issues
                    .push(ShaderDefinitionIssue::UnresolvedSourceAsset {
                        attribute,
                        asset_path: asset.asset_path,
                        error,
                    });
                continue;
            }
        };
        header.name = parts.name.clone();
        header.function = parts.function.clone();
        header.version = parts.version.as_default();
        let metadata: SdrMetadata = shader
            .sdr_metadata_strings()
            .into_iter()
            .map(|(key, value)| (key, Arc::<str>::from(value.as_str())))
            .collect();
        let node = definition_node(shader, header, metadata, source.context, definitions);
        definitions.nodes.push(node);
    }
}

/// The node `shader` defines with `header` and node `metadata`, its port
/// issues added to `definitions`.
fn definition_node(
    shader: &Shader<'_>,
    header: ShaderNodeHeader,
    metadata: SdrMetadata,
    context: &str,
    definitions: &mut ShaderDefinitions,
) -> ShaderNode {
    let tokens = shader.scene().store().tokens();
    let prim = shader.path();
    let issues = &mut definitions.issues;
    usd_node(
        header,
        metadata,
        context,
        usd_ports(shader),
        |name, is_output, issue| {
            let prefix = if is_output { "outputs:" } else { "inputs:" };
            let attribute = PropertyPath::new(prim, tokens.intern(format!("{prefix}{name}")));
            issues.push(match issue {
                UsdPortIssue::UnsupportedType => {
                    ShaderDefinitionIssue::UnsupportedType { attribute }
                }
                UsdPortIssue::PrimvarPropertyNotString => {
                    ShaderDefinitionIssue::PrimvarPropertyNotString { attribute }
                }
            });
        },
    )
}

/// The node the shader definitions of `scene`, the USD asset a `Shader`
/// names, define for `request`, as OpenUSD parses a source asset on a
/// lookup (`SdrRegistry::GetShaderNodeFromAsset`,
/// `UsdShadeShaderDefParserPlugin::ParseShaderNode`): register it under
/// the request's key ([`SourceAssetRequest::key`],
/// [`ShaderNodeRegistry::register_source`]) for the next lookup to find.
///
/// The definition is the root prim the request's sub-identifier names. It
/// defines a node as [`parse_shader_definitions`] has it define one, from
/// its source asset for the request's shading system (or the universal
/// one), with these differences:
///
/// - the node's metadata is the request's `sdrMetadata`, then the
///   definition's for keys the request does not have: OpenUSD gives the
///   request's precedence;
/// - its name is the last segment of the definition URI (`shaderDefs.usda`),
///   its function empty and its version invalid, as OpenUSD's discovery
///   result for an asset has them;
/// - its identifier is the definition's name: OpenUSD's is a hash of the
///   request, which here is its [`SourceKey`](super::SourceKey).
///
/// `options` names and anchors as for [`parse_shader_definitions`]. The
/// result has at most one node; without one, an issue says why
/// ([`ShaderDefinitionIssue::MissingDefinition`],
/// [`ShaderDefinitionIssue::NoNodes`],
/// [`ShaderDefinitionIssue::UnresolvedSourceAsset`]).
///
/// [`SourceAssetRequest::key`]: super::SourceAssetRequest::key
/// [`ShaderNodeRegistry::register_source`]: super::ShaderNodeRegistry::register_source
#[must_use]
pub fn parse_shader_definition_for(
    scene: &Scene<'_>,
    request: &SourceAssetRequest,
    options: &ShaderDefinitionOptions<'_>,
) -> ShaderDefinitions {
    let source = DefinitionSource::new(scene, options);
    let mut definitions = ShaderDefinitions {
        origin: source.origin.clone(),
        ..ShaderDefinitions::default()
    };
    let name = request
        .sub_identifier
        .as_deref()
        .filter(|name| !name.is_empty());
    let prim = name.and_then(|name| {
        scene
            .view()
            .pseudo_root()?
            .filtered_children(PrimPredicate::ALL)
            .find(|prim| prim.name() == name)
    });
    let Some(prim) = prim else {
        definitions
            .issues
            .push(ShaderDefinitionIssue::MissingDefinition {
                name: name.map(Arc::from),
            });
        return definitions;
    };
    let shader = Shader::get(scene, prim.path());
    let system = &*request.shading_system;
    let asset = shader.as_ref().and_then(|shader| {
        shader
            .node_def_api()
            .source_asset(system)
            .filter(|asset| !asset.asset_path.is_empty())
    });
    let (Some(shader), Some(asset)) = (shader, asset) else {
        definitions
            .issues
            .push(ShaderDefinitionIssue::NoNodes { prim: prim.path() });
        return definitions;
    };
    let mut header = match source.header(scene, prim.name(), system, &asset) {
        Ok(header) => header,
        Err(error) => {
            let tokens = scene.store().tokens();
            let specific = shader.node_def_api().source_types().contains(&system);
            let attribute = if specific {
                format!("info:{system}:sourceAsset")
            } else {
                String::from("info:sourceAsset")
            };
            definitions
                .issues
                .push(ShaderDefinitionIssue::UnresolvedSourceAsset {
                    attribute: PropertyPath::new(prim.path(), tokens.intern(attribute)),
                    asset_path: asset.asset_path,
                    error,
                });
            return definitions;
        }
    };
    header.name = Arc::from(last_segment(source.definition_uri));
    let mut metadata = request.sdr_metadata.clone();
    for (key, value) in shader.sdr_metadata_strings() {
        if !metadata.contains(&key) {
            metadata.insert(key, value.as_str());
        }
    }
    let node = definition_node(&shader, header, metadata, source.context, &mut definitions);
    definitions.nodes.push(node);
    definitions
}

/// The last segment of `uri`, as `TfGetBaseName` gives it.
fn last_segment(uri: &str) -> &str {
    uri.rsplit(['/', '\\']).next().unwrap_or(uri)
}

/// The definition's inputs then outputs, as `GetInputs(false)` and
/// `GetOutputs(false)` list them.
fn usd_ports(shader: &Shader<'_>) -> Vec<UsdPort> {
    let scene = shader.scene();
    let tokens = scene.store().tokens();
    let mut ports = Vec::new();
    for kind in [PortKind::Input, PortKind::Output] {
        for port in shader.ports(kind) {
            let Some(property_type) = port.property_type() else {
                continue;
            };
            let full_name = tokens.resolve(port.path().property());
            let metadata = shader.property_metadata(full_name);
            let interface_only = metadata
                .as_ref()
                .and_then(|metadata| metadata.connectability())
                == Some("interfaceOnly");
            let allowed_tokens = metadata
                .as_ref()
                .and_then(|metadata| metadata.value("allowedTokens"))
                .and_then(|value| {
                    value.array_ref().map(|array| {
                        array
                            .iter()
                            .filter_map(|item| match *item {
                                Value::Token(token) => Some(Arc::from(tokens.resolve(token))),
                                Value::String(ref text) => Some(text.clone()),
                                _ => None,
                            })
                            .collect()
                    })
                })
                .unwrap_or_default();
            let is_output = kind == PortKind::Output;
            ports.push(UsdPort {
                name: Arc::from(port.name()),
                is_output,
                type_name: Arc::from(property_type.type_name()),
                default: if is_output {
                    None
                } else {
                    port.value(Time::Default).map(|value| detach(value, tokens))
                },
                sdr_metadata: port
                    .sdr_metadata_strings()
                    .into_iter()
                    .map(|(key, value)| (key, Arc::from(value.as_str())))
                    .collect(),
                interface_only,
                allowed_tokens,
            });
        }
    }
    ports
}

#[cfg(test)]
mod tests {
    use super::{UsdPort, extension, usd_property};
    use crate::sdr::{ShaderPropertyType, property::keys};
    use alloc::{sync::Arc, vec, vec::Vec};
    use layerstack::Value;

    fn port(name: &str, type_name: &str, default: Option<Value>) -> UsdPort {
        UsdPort {
            name: Arc::from(name),
            is_output: false,
            type_name: Arc::from(type_name),
            default,
            sdr_metadata: Vec::new(),
            interface_only: false,
            allowed_tokens: Vec::new(),
        }
    }

    #[test]
    fn usd_types_map_as_shader_def_utils_maps_them() {
        let (flag, unknown) = usd_property(port("flag", "bool", Some(Value::Bool(true))));
        assert!(!unknown);
        let node = crate::sdr::ShaderNode::new(
            crate::sdr::ShaderNodeHeader::new("n", "t"),
            vec![flag],
            crate::sdr::SdrMetadata::new(),
        );
        let flag = node.input("flag").unwrap();
        assert_eq!(flag.ty(), &ShaderPropertyType::Int);
        assert_eq!(flag.default_value(), Some(&Value::Int(1)));
        assert_eq!(flag.sdf_default_text(), Some(&Value::Bool(true)));
        assert_eq!(flag.metadata().get(keys::CONNECTABLE), Some("1"));
        assert_eq!(
            flag.metadata().get(keys::SDR_USD_DEFINITION_TYPE),
            Some("bool")
        );
        let (_, unknown) = usd_property(port("d", "double", None));
        assert!(unknown);
        assert_eq!(extension("/a/b/shaderDefs.usda"), "usda");

        // OpenUSD 26.11: a terminal `token[]` keeps its default, which an
        // ordinary `token[]` (converted to strings) does not.
        let terms = || {
            Some(Value::array_with_element(
                vec![Value::String(Arc::from("surface"))],
                Some(&Value::String(Arc::from(""))),
            ))
        };
        let mut terminal = port("terms", "token[]", terms());
        terminal.sdr_metadata = vec![(Arc::from(keys::RENDER_TYPE), Arc::from("terminal surface"))];
        let (terminal, _) = usd_property(terminal);
        let (plain, _) = usd_property(port("plain", "token[]", terms()));
        let node = crate::sdr::ShaderNode::new(
            crate::sdr::ShaderNodeHeader::new("n", "t"),
            vec![terminal, plain],
            crate::sdr::SdrMetadata::new(),
        );
        let terminal = node.input("terms").unwrap();
        assert_eq!(terminal.ty(), &ShaderPropertyType::Terminal);
        assert_eq!(terminal.sdf_default_text(), terms().as_ref());
        let plain = node.input("plain").unwrap();
        assert_eq!(
            plain
                .sdf_default_text()
                .and_then(|value| value.array_ref())
                .map(|array| array.len()),
            Some(0)
        );
        assert_eq!(extension("noext"), "");
        assert_eq!(extension("pkg.usdz[defs.usda]"), "usda");
        assert_eq!(extension("a.usdz[b.usdz[sub/c.usdc]]"), "usdc");
    }
}

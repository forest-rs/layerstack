// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The shader nodes OpenUSD's own plugins register.
//!
//! Both are made with the port mapping a scene's shader definitions use
//! (`UsdShadeShaderDefUtils::GetProperties`), from tables generated from
//! OpenUSD 26.11: `usdShaders`' `shaderDefs.usda`, and the `usdLux`
//! schemas.

use super::metadata::SdrMetadata;
use super::node::{
    ImplementationAsset, NodeOrigin, ShaderNode, ShaderNodeHeader, keys as node_keys,
};
use super::usd::{UsdPort, detach, usd_node};
use super::version::{IdentifierParts, Version};
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use layerstack::{TokenInterner, Value};

/// A shader definition of `shaderDefs.usda`, composed.
#[derive(Debug)]
pub(crate) struct Definition {
    /// The prim's name, the node's identifier.
    pub(crate) name: &'static str,
    /// Its `sdrMetadata`, each value as text.
    pub(crate) sdr_metadata: &'static [(&'static str, &'static str)],
    /// `(shading system, asset path)` for each `info:<system>:sourceAsset`.
    pub(crate) source_assets: &'static [(&'static str, &'static str)],
    /// Its inputs, then its outputs, in property order.
    pub(crate) ports: &'static [DefinitionPort],
}

/// An input or output of a [`Definition`].
#[derive(Debug)]
pub(crate) struct DefinitionPort {
    /// The name after `inputs:` or `outputs:`.
    pub(crate) name: &'static str,
    /// Whether it is an output.
    pub(crate) output: bool,
    /// The USD type name.
    pub(crate) type_name: &'static str,
    /// The value at the default time.
    pub(crate) default: Option<DefaultData>,
    /// Its `sdrMetadata`, each value as text.
    pub(crate) sdr_metadata: &'static [(&'static str, &'static str)],
    /// Whether `connectability` is `interfaceOnly`.
    pub(crate) interface_only: bool,
    /// Its `allowedTokens`.
    pub(crate) allowed_tokens: &'static [&'static str],
}

/// A default of a [`DefinitionPort`], made a value by the port's type: a
/// table of data rather than code, as most ports have one.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DefaultData {
    /// The components of a number, vector or matrix.
    Numbers(&'static [f64]),
    /// A string, token or asset path.
    Text(&'static str),
}

impl DefaultData {
    /// The value of type `type_name` this is; `None` for a type the
    /// definitions do not use. A token is held as text, as definitions
    /// hold it.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the generator writes `f32` components as the `f64` that reads back as them"
    )]
    fn value(self, type_name: &str) -> Option<Value> {
        let floats = |numbers: &[f64]| -> Vec<f32> { numbers.iter().map(|&v| v as f32).collect() };
        Some(match (self, type_name) {
            (Self::Text(text), "asset") => Value::Asset(Arc::from(text)),
            (Self::Text(text), _) => Value::String(Arc::from(text)),
            (Self::Numbers(&[v]), "int") => Value::Int(v as i32),
            (Self::Numbers(&[v]), _) => Value::Float(v as f32),
            (Self::Numbers(numbers), "matrix4d") => {
                Value::Matrix4d(Box::new(numbers.try_into().ok()?))
            }
            (Self::Numbers(numbers), _) => match *floats(numbers) {
                [x, y] => Value::Vec2f([x, y]),
                [x, y, z] => Value::Vec3f([x, y, z]),
                [x, y, z, w] => Value::Vec4f([x, y, z, w]),
                _ => return None,
            },
        })
    }
}

/// The origin of a node OpenUSD's plugin `library` makes from its file
/// `relative_path`.
fn bundled(library: &str, relative_path: &str) -> NodeOrigin {
    NodeOrigin::Bundled {
        library: Arc::from(library),
        version: Arc::from(crate::OPENUSD_VERSION),
        relative_path: Arc::from(relative_path),
    }
}

fn text_pairs(pairs: &[(&str, &str)]) -> Vec<(Arc<str>, Arc<str>)> {
    pairs
        .iter()
        .map(|&(key, value)| (Arc::from(key), Arc::from(value)))
        .collect()
}

/// The nodes OpenUSD's `usdShaders` plugin registers from its
/// `shaderDefs.usda`: `UsdPreviewSurface`, `UsdUVTexture`,
/// `UsdTransform2d` and the `UsdPrimvarReader_*` family, each for the
/// `glslfx` shading system, in definition order.
///
/// Their definition URI is `shaderDefs.usda` and their implementation URI
/// the source asset as authored (`./previewSurface.glslfx`), both relative
/// to the plugin's `resources/shaders`; OpenUSD reports the resolved paths
/// in its install. Their origin is that file of the bundled `usdShaders`
/// ([`NodeOrigin::Bundled`]).
///
/// OpenUSD: `UsdShadersDiscoveryPlugin` (`usd/plugin/usdShaders`),
/// `UsdShadeShaderDefParserPlugin`.
#[must_use]
pub fn usd_shaders() -> Vec<ShaderNode> {
    definition_nodes(crate::generated::shader_defs::USD_SHADERS, "usdShaders")
}

/// The nodes OpenUSD's deprecated `usdHydra` plugin registers from its
/// `shaderDefs.usda`: `HwUvTexture_1`, `HwPtexTexture_1`, `HwPrimvar_1`
/// and the `HwFieldReader_*` family, each for the `glslfx` shading system
/// (an empty `empty.glslfx` stands in for their source), in definition
/// order. A stock install registers them, so a scene that still names
/// one is checked against it, as `usdchecker` does.
///
/// Their URIs and origin are as [`usd_shaders`]' are, in the bundled
/// `usdHydra`.
///
/// OpenUSD: `UsdShadersDiscoveryPlugin` (`usd/plugin/usdShaders`) finds
/// them too, through `usdHydra`'s `plugInfo.json`.
#[must_use]
pub fn usd_hydra() -> Vec<ShaderNode> {
    definition_nodes(crate::generated::shader_defs::USD_HYDRA, "usdHydra")
}

/// The nodes `definitions`, read from the `shaderDefs.usda` of the
/// bundled `library`, define: one per definition and source asset.
fn definition_nodes(definitions: &[Definition], library: &str) -> Vec<ShaderNode> {
    let mut nodes = Vec::new();
    for definition in definitions {
        let Some(parts) = IdentifierParts::split(definition.name) else {
            continue;
        };
        for &(system, asset) in definition.source_assets {
            let mut header = ShaderNodeHeader::new(definition.name, system);
            header.name = parts.name.clone();
            header.function = parts.function.clone();
            header.version = parts.version.as_default();
            header.definition_uri = Arc::from("shaderDefs.usda");
            header.implementation_uri = Arc::from(asset);
            header.origin = bundled(library, "resources/shaders/shaderDefs.usda");
            header.implementation_asset = Some(ImplementationAsset {
                asset_path: Arc::from(asset),
                authoring_layer: None,
                anchored_identifier: None,
            });
            let metadata: SdrMetadata = text_pairs(definition.sdr_metadata).into_iter().collect();
            let ports = definition
                .ports
                .iter()
                .map(|port| UsdPort {
                    name: Arc::from(port.name),
                    is_output: port.output,
                    type_name: Arc::from(port.type_name),
                    default: port.default.and_then(|data| data.value(port.type_name)),
                    sdr_metadata: text_pairs(port.sdr_metadata),
                    interface_only: port.interface_only,
                    allowed_tokens: port
                        .allowed_tokens
                        .iter()
                        .map(|&token| Arc::from(token))
                        .collect(),
                })
                .collect();
            nodes.push(usd_node(header, metadata, "usda", ports, |_, _, _| {}));
        }
    }
    nodes
}

/// The nodes OpenUSD's `usdLux` plugin registers, shading system `USD`:
/// one for each concrete light type (`SphereLight`, `DomeLight`, …), and
/// `MeshLight` and `VolumeLight` for the light APIs of those names, in
/// identifier order.
///
/// A node's inputs are the `inputs:` properties of `LightAPI`, the light
/// type (or API), `ShadowAPI` and `ShapingAPI`, a later schema's property
/// replacing an earlier one of the same name (`DistantLight`'s brighter
/// `inputs:intensity`), with their fallbacks as defaults. Its context is
/// `light` and subdomain `lighting`; its help is OpenUSD's, which names an
/// empty schema type (`generated from the USD  schema`, two spaces) since
/// the prim the parser reads is untyped. Their origin is the bundled
/// `usdLux`'s `resources/generatedSchema.usda` ([`NodeOrigin::Bundled`]).
///
/// OpenUSD: `UsdLux_DiscoveryPlugin`, `UsdLux_LightDefParserPlugin`
/// (`usd/usdLux/discoveryPlugin.cpp`, `lightDefParser.cpp`).
#[cfg(feature = "usd-lux")]
#[must_use]
pub fn usd_lux() -> Vec<ShaderNode> {
    use crate::table::{Property, Schema};
    use layerstack::{PropertyKind, SchemaKind, Value};

    let tables = crate::Domain::UsdLux.tables();
    let schema = |name: &str| tables.schemas.iter().find(|schema| schema.name == name);
    let is_light = |schema: &Schema| {
        let mut parent = schema.parent;
        while let Some(name) = parent {
            if matches!(name, "BoundableLightBase" | "NonboundableLightBase") {
                return true;
            }
            parent = schema_parent(tables, name);
        }
        false
    };
    let mut lights: Vec<&str> = tables
        .schemas
        .iter()
        .filter(|schema| schema.kind == SchemaKind::ConcreteTyped && is_light(schema))
        .map(|schema| schema.name)
        .chain(["MeshLight", "VolumeLight"])
        .collect();
    layerstack::sort::sort_unstable(&mut lights);
    let tokens = TokenInterner::default();
    let text = |value: &Value| match value {
        Value::Token(token) => Some(Arc::from(tokens.resolve(*token))),
        Value::String(text) => Some(text.clone()),
        _ => None,
    };
    let mut nodes = Vec::new();
    for identifier in lights {
        // The two light APIs stand for light types of their names.
        let prim_type = match identifier {
            "MeshLight" => "MeshLightAPI",
            "VolumeLight" => "VolumeLightAPI",
            light => light,
        };
        let mut properties: Vec<&Property> = Vec::new();
        for name in ["LightAPI", prim_type, "ShadowAPI", "ShapingAPI"] {
            let Some(schema) = schema(name) else {
                continue;
            };
            // `SdfCopySpec` replaces a property spec of the same name whole.
            for property in schema.properties.iter().chain(schema.overrides) {
                match properties
                    .iter_mut()
                    .find(|other| other.name == property.name)
                {
                    Some(other) => *other = property,
                    None => properties.push(property),
                }
            }
        }
        properties.retain(|property| {
            property.kind == PropertyKind::Attribute
                && (property.name.starts_with("inputs:") || property.name.starts_with("outputs:"))
        });
        // Inputs, then outputs, each in dictionary order.
        layerstack::sort::sort_by(&mut properties, |a, b| {
            let output = |property: &Property| property.name.starts_with("outputs:");
            output(a)
                .cmp(&output(b))
                .then_with(|| layerstack::ident::dictionary_cmp(a.name, b.name))
        });
        let metadata_of = |property: &Property, field: &str| {
            property
                .metadata
                .iter()
                .find(|(name, _)| *name == field)
                .map(|(_, construct)| construct(&tokens))
        };
        let ports = properties
            .into_iter()
            .map(|property| {
                let (is_output, name) = match property.name.strip_prefix("inputs:") {
                    Some(name) => (false, name),
                    None => (true, &property.name["outputs:".len()..]),
                };
                UsdPort {
                    name: Arc::from(name),
                    is_output,
                    type_name: Arc::from(property.value_type.map_or("token", |ty| ty.name)),
                    default: property
                        .fallback
                        .map(|construct| detach(construct(&tokens), &tokens)),
                    sdr_metadata: match metadata_of(property, "sdrMetadata") {
                        Some(Value::Dictionary(entries)) => entries
                            .iter()
                            .filter_map(|(key, value)| {
                                Some((key.clone(), text(value.as_value()?)?))
                            })
                            .collect(),
                        _ => Vec::new(),
                    },
                    interface_only: metadata_of(property, "connectability")
                        .as_ref()
                        .and_then(text)
                        .is_some_and(|token| &*token == "interfaceOnly"),
                    allowed_tokens: metadata_of(property, "allowedTokens")
                        .and_then(|value| {
                            value
                                .array_ref()
                                .map(|array| array.iter().filter_map(|item| text(&item)).collect())
                        })
                        .unwrap_or_default(),
                }
            })
            .collect();
        let mut header = ShaderNodeHeader::new(identifier, "USD");
        header.version = Version::INVALID.as_default();
        header.origin = bundled("usdLux", "resources/generatedSchema.usda");
        let mut metadata = SdrMetadata::new();
        metadata.insert(
            node_keys::HELP,
            "Fallback shader node generated from the USD  schema",
        );
        metadata.insert(node_keys::SUBDOMAIN, "lighting");
        nodes.push(usd_node(header, metadata, "light", ports, |_, _, _| {}));
    }
    nodes
}

/// The parent of the schema `name` in `tables`.
#[cfg(feature = "usd-lux")]
fn schema_parent(tables: &crate::table::SchemaTables, name: &str) -> Option<&'static str> {
    tables
        .schemas
        .iter()
        .find(|schema| schema.name == name)
        .and_then(|schema| schema.parent)
}

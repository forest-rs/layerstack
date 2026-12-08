// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader nodes (`layerstack_schemas::sdr`) against OpenUSD's Sdr.
//!
//! `scripts/sdr_oracle.py` records the nodes OpenUSD's shader-definition
//! parser makes of `fixtures/sdr/shaderDefs.usda`, every property with
//! its types, defaults and metadata. The test parses the same file with
//! `parse_shader_definitions` and compares node by node, property by
//! property. The oracle also records the nodes a stock install registers
//! from `usdShaders` and `usdLux`, which `sdr::usd_shaders` and
//! `sdr::usd_lux` must match the same way.

use crate::support::schema_scene as support;

use layerstack::{NoAssets, TokenInterner, Value};
use layerstack_io::{Filesystem, OpenOptions, StageDocument};
use layerstack_schemas::Scene;
use layerstack_schemas::sdr::{
    NodeOrigin, ShaderDefinitionIssue, ShaderDefinitionOptions, ShaderNode,
    parse_shader_definitions, usd_lux, usd_shaders,
};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;

const ORACLE: &str = include_str!("../../fixtures/sdr/oracle.json");
const SHADER_DEFS: &str = include_str!("../../fixtures/sdr/shaderDefs.usda");

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    builtins: Vec<Json>,
    shader_defs: ShaderDefs,
}

#[derive(Deserialize)]
struct ShaderDefs {
    nodes: Vec<Json>,
    without_nodes: Vec<String>,
}

/// A value as the oracle writes it: its type and value, tokens as text.
fn encode(value: Option<&Value>, tokens: Option<&TokenInterner>) -> Json {
    let Some(value) = value else {
        return Json::Null;
    };
    let text = |text: &str| json!({ "string": text });
    match value {
        Value::Bool(value) => json!({ "bool": value }),
        Value::Int(value) => json!({ "int": value }),
        Value::Float(value) => json!({ "float": f64::from(*value) }),
        Value::Double(value) => json!({ "float": value }),
        Value::String(value) => text(value),
        Value::Token(token) => text(tokens.expect("an interner").resolve(*token)),
        Value::Asset(path) => json!({ "asset": &**path }),
        Value::Vec2f(v) => json!({ "Vec2f": v }),
        Value::Vec3f(v) => json!({ "Vec3f": v }),
        Value::Vec4f(v) => json!({ "Vec4f": v }),
        Value::Vec2i(v) => json!({ "Vec2i": v }),
        Value::Vec3i(v) => json!({ "Vec3i": v }),
        Value::Vec4i(v) => json!({ "Vec4i": v }),
        Value::Matrix4d(m) => json!({ "Matrix4d": m.chunks(4).collect::<Vec<_>>() }),
        Value::Matrix3d(m) => json!({ "Matrix3d": m.chunks(3).collect::<Vec<_>>() }),
        array => {
            let array = array
                .array_ref()
                .unwrap_or_else(|| panic!("no encoding for {array:?}"));
            let kind = match array {
                layerstack::ArrayRef::Typed(typed) => typed.element_kind(),
                layerstack::ArrayRef::Values(values) => {
                    values.first().cloned().unwrap_or(Value::Null)
                }
                _ => panic!("an array"),
            };
            let name = match kind {
                Value::Bool(_) => "BoolArray",
                Value::Int(_) => "IntArray",
                Value::Float(_) => "FloatArray",
                Value::Double(_) => "DoubleArray",
                Value::String(_) | Value::Token(_) => "TextArray",
                Value::Asset(_) => "AssetPathArray",
                Value::Vec2f(_) => "Vec2fArray",
                Value::Vec3f(_) => "Vec3fArray",
                Value::Vec4f(_) => "Vec4fArray",
                other => panic!("no array encoding for {other:?}"),
            };
            let items: Vec<Json> = array
                .iter()
                .map(|item| encode(Some(&item), tokens))
                .collect();
            json!({ name: items })
        }
    }
}

fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> Json {
    Json::from(items.into_iter().collect::<Vec<_>>())
}

fn map<'a>(entries: impl Iterator<Item = (&'a str, &'a str)>) -> Json {
    Json::from(
        entries
            .map(|(key, value)| (key.to_owned(), Json::from(value)))
            .collect::<serde_json::Map<_, _>>(),
    )
}

fn tail(uri: &str) -> &str {
    uri.rsplit(['/', '\\']).next().unwrap_or(uri)
}

/// The node as the oracle records it, without `errors`.
pub(crate) fn record(node: &ShaderNode, tokens: &TokenInterner) -> Json {
    let properties: Vec<Json> = node
        .inputs()
        .chain(node.outputs())
        .map(|property| {
            let sdf = property.sdf_type();
            json!({
                "name": property.name(),
                "output": property.is_output(),
                "type": property.ty().as_str(),
                "arraySize": property.array_size(),
                "tupleSize": property.tuple_size(),
                "isArray": property.is_array(),
                "isDynamicArray": property.is_dynamic_array(),
                "sdfType": sdf.sdf_type().type_name(),
                "hasSdfType": sdf.has_sdf_type(),
                "default": encode(property.default_value(), None),
                "sdfDefault": encode(property.sdf_default_value(tokens).as_ref(), Some(tokens)),
                "connectable": property.is_connectable(),
                "label": property.label(),
                "help": property.help(),
                "page": property.page(),
                "widget": property.widget(),
                "hints": map(property.hints().iter()),
                "options": property
                    .options()
                    .iter()
                    .map(|option| json!([&*option.name, &*option.value]))
                    .collect::<Vec<_>>(),
                "implementationName": property.implementation_name(),
                "isVStruct": property.is_vstruct(),
                "isAssetIdentifier": property.is_asset_identifier(),
                "isDefaultInput": property.is_default_input(),
                "validConnectionTypes": strings(property.valid_connection_types().iter().map(|t| &**t)),
                "metadata": map(property.metadata().iter()),
            })
        })
        .collect();
    let version = node.version();
    let mut vstructs: Vec<String> = node
        .all_vstruct_names()
        .iter()
        .map(|name| name.to_string())
        .collect();
    vstructs.sort();
    json!({
        "identifier": node.identifier(),
        "name": node.name(),
        "function": node.function(),
        "shadingSystem": node.shading_system(),
        "version": version.is_valid().then(|| json!([version.major(), version.minor()])),
        "versionIsDefault": version.is_default(),
        "context": node.context(),
        "domain": node.domain(),
        "subdomain": node.subdomain(),
        "role": node.role(),
        "label": node.label(),
        "category": node.category(),
        "help": node.help(),
        "departments": strings(node.departments().iter().map(|d| &**d)),
        "pages": strings(node.pages().iter().map(|p| &**p)),
        "openPages": strings(node.open_pages().iter().map(|p| &**p)),
        "primvars": strings(node.primvars().iter().map(|p| &**p)),
        "additionalPrimvarProperties": strings(node.additional_primvar_properties().iter().map(|p| &**p)),
        "implementationName": node.implementation_name(),
        "assetIdentifierInputNames": node.asset_identifier_input_names(),
        "defaultInput": node.default_input().map(|input| input.name()),
        "vstructNames": vstructs,
        "metadata": map(node.metadata().iter()),
        "definitionUri": tail(node.definition_uri()),
        "implementationUri": tail(node.implementation_uri()),
        "properties": properties,
    })
}

/// Compares `actual` with `expected` field by field, so a failure names
/// the node, property and field.
pub(crate) fn assert_node(actual: &Json, expected: &Json) {
    let (Json::Object(actual), Json::Object(expected)) = (actual, expected) else {
        panic!("records are objects");
    };
    let node = format!("{}:{}", expected["shadingSystem"], expected["identifier"]);
    let actual_properties = actual["properties"].as_array().expect("properties");
    let expected_properties = expected["properties"].as_array().expect("properties");
    let names = |properties: &[Json]| -> Vec<String> {
        properties.iter().map(|p| p["name"].to_string()).collect()
    };
    assert_eq!(
        names(actual_properties),
        names(expected_properties),
        "{node} properties"
    );
    for (actual, expected) in actual_properties.iter().zip(expected_properties) {
        for (field, value) in expected.as_object().expect("a property") {
            assert_eq!(
                &actual[field], value,
                "{node} property {} field {field}",
                expected["name"]
            );
        }
    }
    for (field, value) in expected {
        if field != "properties" && field != "errors" {
            assert_eq!(&actual[field], value, "{node} field {field}");
        }
    }
}

/// OpenUSD 26.11 discovers `zzz` before `aaa` here: in the order of the
/// prim's authored properties, `reorder properties` applied.
#[test]
fn shading_systems_follow_property_order() {
    let (store, live) = support::scene(
        r#"#usda 1.0
def Shader "Ramp"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:zzz:sourceAsset = @z.glslfx@
    uniform asset info:aaa:sourceAsset = @a.glslfx@
    reorder properties = ["info:zzz:sourceAsset", "info:aaa:sourceAsset"]
    float outputs:out
}
"#,
    );
    let scene = Scene::new(live.stage(), &store);
    let definitions = parse_shader_definitions(
        &scene,
        &ShaderDefinitionOptions::new().with_definition_uri("defs.usda"),
    );
    let systems: Vec<&str> = definitions
        .nodes
        .iter()
        .map(ShaderNode::shading_system)
        .collect();
    assert_eq!(systems, ["zzz", "aaa"]);
}

/// The fixture directory, canonical; under WASI the preopened crate
/// directory's.
fn fixtures() -> PathBuf {
    if cfg!(target_os = "wasi") {
        return std::env::current_dir().unwrap().join("fixtures/sdr");
    }
    let canonical = layerstack_conformance::workspace_root()
        .join("layerstack_conformance/fixtures/sdr")
        .canonicalize()
        .unwrap();
    match canonical.to_string_lossy().strip_prefix(r"\\?\") {
        Some(plain) => PathBuf::from(plain),
        None => canonical,
    }
}

/// `fixtures/sdr/<path>` opened as a document, with this crate's schemas.
fn open(path: &str) -> StageDocument<Filesystem> {
    let directory = fixtures();
    let storage = Filesystem::new(&directory, []).unwrap();
    let root = directory.join(path);
    let options = OpenOptions::default().with_schemas(layerstack_schemas::openusd);
    StageDocument::open(storage, root.to_str().unwrap(), options).unwrap()
}

/// `path` with `/` separators and the fixture directory spelled `<dir>`.
fn relative(path: &str) -> String {
    let prefix = format!("{}/", fixtures().to_string_lossy().replace('\\', "/"));
    path.replace('\\', "/").replace(&prefix, "<dir>/")
}

/// A definition file names its nodes: by default the root layer's
/// identifier is the definition URI and origin, and its extension the
/// context. A source asset keeps its spelling and the layer that authors
/// it, a sublayer in another directory here, and anchored it resolves
/// against that layer, as OpenUSD resolves an asset path (the anchoring
/// itself is `absolute_paths`' and `flatten_anchoring`'s oracle).
#[test]
fn definitions_are_named_and_anchored_by_their_document() {
    let document = open("layered/defs.usda");
    let scene = Scene::new(document.stage().stage(), document.store());
    let definitions = parse_shader_definitions(&scene, &ShaderDefinitionOptions::new());
    let glow = &definitions.nodes[0];
    assert_eq!(relative(glow.definition_uri()), "<dir>/layered/defs.usda");
    assert_eq!(&definitions.origin, glow.origin());
    assert_eq!(
        glow.origin(),
        &NodeOrigin::File {
            uri: Arc::from(glow.definition_uri())
        }
    );
    assert_eq!(glow.context(), "usda");
    assert_eq!(glow.implementation_uri(), "./impl/glow.glslfx");
    let asset = glow
        .implementation_asset()
        .expect("an implementation asset");
    assert_eq!(&*asset.asset_path, "./impl/glow.glslfx");
    assert_eq!(
        asset.authoring_layer.as_deref().map(relative).as_deref(),
        Some("<dir>/layered/sub/glow.usda")
    );
    assert_eq!(asset.anchored_identifier, None);

    let locations = document.layer_locations();
    let anchored = parse_shader_definitions(
        &scene,
        &ShaderDefinitionOptions::new().anchored_by(&locations),
    );
    let systems: Vec<&str> = anchored
        .nodes
        .iter()
        .map(ShaderNode::shading_system)
        .collect();
    assert_eq!(systems, ["glslfx"], "{:?}", anchored.issues);
    let glow = &anchored.nodes[0];
    assert_eq!(
        relative(glow.implementation_uri()),
        "<dir>/layered/sub/impl/glow.glslfx"
    );
    assert_eq!(
        glow.implementation_asset()
            .and_then(|asset| asset.anchored_identifier.as_deref()),
        Some(glow.implementation_uri())
    );

    // A definition URI without an extension takes the discovery type it is
    // given; file format arguments are not part of an extension.
    let named = |options: &ShaderDefinitionOptions<'_>| {
        let definitions = parse_shader_definitions(&scene, options);
        let glow = &definitions.nodes[0];
        (glow.definition_uri().to_owned(), glow.context().to_owned())
    };
    assert_eq!(
        named(
            &ShaderDefinitionOptions::new()
                .with_definition_uri("library:glow")
                .with_discovery_type("usdc")
        ),
        ("library:glow".to_owned(), "usdc".to_owned())
    );
    assert_eq!(
        named(&ShaderDefinitionOptions::new().with_definition_uri("glow.usda:SDF_FORMAT_ARGS:a=b"))
            .1,
        "usda"
    );
}

/// An asset the resolver cannot anchor defines no node, as OpenUSD
/// defines none for an asset that does not resolve, and says why.
#[test]
fn an_unanchorable_asset_defines_no_node() {
    let (store, live) = support::scene(
        r#"#usda 1.0
def Shader "Glow"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @./impl/glow.glslfx@
    float outputs:out
}
"#,
    );
    let scene = Scene::new(live.stage(), &store);
    // A resolver that knows no layer's location.
    let definitions = parse_shader_definitions(
        &scene,
        &ShaderDefinitionOptions::new()
            .with_definition_uri("defs.usda")
            .anchored_by(&NoAssets),
    );
    assert!(definitions.nodes.is_empty());
    // The file is still their origin, which a registry reloads to drop the
    // nodes it defined before.
    assert_eq!(
        definitions.origin,
        NodeOrigin::File {
            uri: Arc::from("defs.usda")
        }
    );
    let issues: Vec<String> = definitions
        .issues
        .iter()
        .map(|issue| issue.display(&store).to_string())
        .collect();
    assert_eq!(
        issues,
        [
            "cannot resolve the source asset @./impl/glow.glslfx@ of /Glow.info:glslfx:sourceAsset: \
             cannot anchor the asset path: the resolver made no identifier for it",
            "shader definition /Glow defines no node: it is not implemented by `sourceAsset`, \
             or has no usable `info:<system>:sourceAsset`",
        ]
    );
}

#[test]
fn shader_definitions_parse_as_openusd_parses_them() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    let (store, live) = support::scene(SHADER_DEFS);
    let scene = Scene::new(live.stage(), &store);
    let definitions = parse_shader_definitions(
        &scene,
        &ShaderDefinitionOptions::new().with_definition_uri("/defs/shaderDefs.usda"),
    );
    let actual: Vec<(String, String)> = definitions
        .nodes
        .iter()
        .map(|node| {
            (
                node.identifier().to_owned(),
                node.shading_system().to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, String)> = oracle
        .shader_defs
        .nodes
        .iter()
        .map(|node| {
            (
                node["identifier"].as_str().unwrap().to_owned(),
                node["shadingSystem"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
    for (node, expected) in definitions.nodes.iter().zip(&oracle.shader_defs.nodes) {
        assert_node(&record(node, store.tokens()), expected);
    }

    // Each unsupported type OpenUSD reports as a runtime error is an issue,
    // as are the definitions without nodes and its warnings.
    let issues: Vec<String> = definitions
        .issues
        .iter()
        .map(|issue| issue.display(&store).to_string())
        .collect();
    let unsupported = definitions
        .issues
        .iter()
        .filter(|issue| matches!(issue, ShaderDefinitionIssue::UnsupportedType { .. }))
        .count();
    let errors: usize = oracle
        .shader_defs
        .nodes
        .iter()
        .map(|node| node["errors"].as_array().unwrap().len())
        .sum();
    assert_eq!(unsupported, errors, "{issues:#?}");
    let without: Vec<String> = definitions
        .issues
        .iter()
        .filter_map(|issue| match issue {
            ShaderDefinitionIssue::NoNodes { prim } => Some(
                store
                    .paths()
                    .display(*prim, store.tokens())
                    .to_string()
                    .trim_start_matches('/')
                    .to_owned(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(without, oracle.shader_defs.without_nodes);
    assert!(
        definitions
            .issues
            .iter()
            .any(|issue| matches!(issue, ShaderDefinitionIssue::InvalidIdentifier { .. })),
        "{issues:#?}"
    );
    assert!(
        definitions.issues.iter().any(|issue| matches!(
            issue,
            ShaderDefinitionIssue::PrimvarPropertyNotString { .. }
        )),
        "{issues:#?}"
    );
}

#[test]
fn builtin_nodes_match_a_stock_openusd_install() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    let tokens = TokenInterner::default();
    let mut nodes: Vec<ShaderNode> = usd_shaders().into_iter().chain(usd_lux()).collect();
    nodes.sort_by(|a, b| a.identifier().cmp(b.identifier()));
    let identifiers: Vec<&str> = nodes.iter().map(ShaderNode::identifier).collect();
    let expected: Vec<&str> = oracle
        .builtins
        .iter()
        .map(|node| node["identifier"].as_str().unwrap())
        .collect();
    assert_eq!(identifiers, expected);
    for (node, expected) in nodes.iter().zip(&oracle.builtins) {
        assert_node(&record(node, &tokens), expected);
    }
}

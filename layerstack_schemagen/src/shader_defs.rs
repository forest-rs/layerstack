// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The shader nodes OpenUSD's `usdShaders` and `usdHydra` plugins
//! register, as its shader-definition parser reads them from each
//! plugin's `shaderDefs.usda`.
//!
//! The definitions are composed (primvar readers inherit `varname`), and
//! each root `Shader` implemented by `sourceAsset` is written as a table
//! entry the schema crate turns into an `sdr::ShaderNode` with the same
//! port mapping it uses for a scene's definitions
//! (`UsdShadeShaderDefUtils::GetProperties`). Abstract prims (the
//! `UsdPrimvarReader` class) are not nodes, as `UsdPrim::GetChildren`
//! leaves them out.

use crate::model::Model;
use layerstack::{
    FieldValue, InMemoryStore, ResolvedValue, Stage, StageOptions, Time, TokenInterner, Value,
};
use std::fmt::Write as _;
use std::path::Path;

/// One shader definition: a node for each of its source assets.
#[derive(Debug)]
pub(crate) struct Definition {
    /// The prim's name, the node's identifier.
    name: String,
    /// Its `sdrMetadata`, each value as text.
    sdr_metadata: Vec<(String, String)>,
    /// `(shading system, asset path)` for each `info:<system>:sourceAsset`.
    source_assets: Vec<(String, String)>,
    /// Its inputs, then its outputs, in property order.
    ports: Vec<Port>,
}

/// One input or output of a definition.
#[derive(Debug)]
struct Port {
    /// The name after `inputs:` or `outputs:`.
    name: String,
    output: bool,
    type_name: String,
    default: Option<Value>,
    sdr_metadata: Vec<(String, String)>,
    interface_only: bool,
    allowed_tokens: Vec<String>,
}

/// Reads the definitions of the `shaderDefs.usda` of `plugin`
/// (`usdShaders`, `usdHydra`) under `pxr`. Token defaults are kept as
/// text, as a definition holds them.
pub(crate) fn read(pxr: &Path, plugin: &str) -> Result<Vec<Definition>, String> {
    let path = pxr.join(format!(
        "pluginfo/{plugin}/resources/shaders/shaderDefs.usda"
    ));
    let mut store = InMemoryStore::default();
    let root = crate::library::load(&path, &mut store)?;
    let stage = Stage::compose(&mut store, root, StageOptions::default());
    if !stage.composition_errors().is_empty() {
        return Err(format!(
            "shader definitions: {:?}",
            stage.composition_errors()
        ));
    }
    let view = stage.view(&store);
    let tokens = store.tokens();
    let text = |value: &Value| match value {
        Value::String(text) => Ok(text.to_string()),
        Value::Token(token) => Ok(tokens.resolve(*token).to_owned()),
        // `TfStringify` writes a bool as a number (`usdHydra`'s
        // `bool primvarProperty = 1`).
        Value::Bool(value) => Ok(u8::from(*value).to_string()),
        other => Err(format!("sdrMetadata value {other:?} is not text")),
    };
    let dictionary = |resolved: Option<layerstack::Resolved<ResolvedValue>>| match resolved
        .map(|resolved| resolved.value)
    {
        None => Ok(Vec::new()),
        Some(ResolvedValue::Dictionary(entries)) => entries
            .iter()
            .map(|(key, value)| match value {
                FieldValue::Value(value) => Ok((key.to_string(), text(value)?)),
                other => Err(format!("sdrMetadata value {other:?} is not text")),
            })
            .collect::<Result<Vec<_>, String>>(),
        Some(other) => Err(format!("sdrMetadata {other:?} is not a dictionary")),
    };
    let token = |resolved: Option<layerstack::Resolved<ResolvedValue>>| match resolved
        .map(|resolved| resolved.value)
    {
        Some(ResolvedValue::Scalar(Value::Token(token))) => Some(tokens.resolve(token).to_owned()),
        _ => None,
    };
    let mut definitions = Vec::new();
    let root = view
        .pseudo_root()
        .ok_or("shader definitions have no root")?;
    for prim in root.children() {
        if !prim.is_defined() || prim.is_abstract() || prim.type_name() != Some("Shader") {
            continue;
        }
        let source = prim
            .attribute("info:implementationSource")
            .and_then(|attribute| attribute.authored_value(Time::Default))
            .map(|value| value.value);
        if !matches!(source, Some(Value::Token(token)) if tokens.resolve(token) == "sourceAsset") {
            return Err(format!("{} is not implemented by sourceAsset", prim.name()));
        }
        let mut source_assets = Vec::new();
        let mut ports = Vec::new();
        for property in prim.properties() {
            let name = property.name();
            let parts: Vec<&str> = name.split(':').filter(|part| !part.is_empty()).collect();
            if let ["info", system, "sourceAsset"] = parts.as_slice() {
                let asset = property
                    .as_attribute()
                    .and_then(|attribute| attribute.authored_value(Time::Default))
                    .map(|value| value.value);
                if let Some(Value::Asset(path)) =
                    asset.filter(|value| !matches!(value, Value::Asset(path) if path.is_empty()))
                {
                    source_assets.push(((*system).to_owned(), path.to_string()));
                }
                continue;
            }
            let (output, base) = match (name.strip_prefix("inputs:"), name.strip_prefix("outputs:"))
            {
                (Some(base), _) => (false, base),
                (_, Some(base)) => (true, base),
                _ => continue,
            };
            let declared = property
                .declaration()
                .ok_or_else(|| format!("{name}: shader port has no declaration"))?;
            let type_name = declared
                .type_name
                .ok_or_else(|| format!("{name}: shader port has no type"))?
                .type_name()
                .to_owned();
            let allowed_tokens = match property.metadata("allowedTokens").map(|r| r.value) {
                None => Vec::new(),
                Some(ResolvedValue::Scalar(value)) => value
                    .array_ref()
                    .ok_or("allowedTokens is not an array")?
                    .iter()
                    .map(|item| text(&item))
                    .collect::<Result<_, _>>()?,
                Some(other) => return Err(format!("allowedTokens {other:?}")),
            };
            ports.push(Port {
                name: base.to_owned(),
                output,
                type_name,
                default: if output {
                    None
                } else {
                    property
                        .as_attribute()
                        .and_then(|attribute| attribute.authored_value(Time::Default))
                        .map(|value| detach(value.value, tokens))
                },
                sdr_metadata: dictionary(property.metadata("sdrMetadata"))?,
                interface_only: token(property.metadata("connectability")).as_deref()
                    == Some("interfaceOnly"),
                allowed_tokens,
            });
        }
        // `GetInputs` and `GetOutputs`: inputs first, each in property order.
        ports.sort_by_key(|port| port.output);
        definitions.push(Definition {
            name: prim.name().to_owned(),
            sdr_metadata: dictionary(prim.metadata("sdrMetadata"))?,
            source_assets,
            ports,
        });
    }
    if definitions.is_empty() {
        return Err("shaderDefs.usda defines no shader nodes".into());
    }
    Ok(definitions)
}

/// `value` with its tokens as text.
fn detach(value: Value, tokens: &TokenInterner) -> Value {
    match value {
        Value::Token(token) => Value::String(tokens.resolve(token).into()),
        value => match value.array_ref() {
            Some(array) if array.iter().any(|item| matches!(*item, Value::Token(_))) => {
                Value::Array(
                    array
                        .iter()
                        .map(|item| detach(item.into_owned(), tokens))
                        .collect(),
                )
            }
            _ => value,
        },
    }
}

/// `value` as the `DefaultData` the schema crate rebuilds it from with the
/// port's type: its numbers, or its text.
fn default_data(value: &Value) -> Result<String, String> {
    let numbers = |items: &[String]| format!("DefaultData::Numbers(&[{}])", items.join(", "));
    // An `f32` written shortest reads back as the same `f32` through `f64`.
    let floats =
        |items: &[f32]| numbers(&items.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>());
    Ok(match value {
        Value::Float(v) => floats(&[*v]),
        Value::Vec2f(v) => floats(v),
        Value::Vec3f(v) => floats(v),
        Value::Vec4f(v) => floats(v),
        Value::Int(v) => numbers(&[format!("{v}.0")]),
        Value::Matrix4d(v) => numbers(&v.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>()),
        Value::String(text) | Value::Asset(text) => format!("DefaultData::Text({:?})", &**text),
        other => return Err(format!("unsupported default {other:?}")),
    })
}

/// The generated `shader_defs.rs`.
pub(crate) fn files(model: &Model) -> Result<Vec<(String, String)>, String> {
    let mut out = crate::emit::header(model);
    out.push_str(
        "\n//! OpenUSD's shader definitions (`shaderDefs.usda`) of `usdShaders`\n\
         //! and `usdHydra`: each node's `sdrMetadata`, source assets and ports,\n\
         //! composed, for [`crate::sdr::usd_shaders`] and\n\
         //! [`crate::sdr::usd_hydra`].\n\n\
         #![allow(clippy::unreadable_literal, reason = \"values as OpenUSD writes them\")]\n\n\
         use crate::sdr::builtin::{DefaultData, Definition, DefinitionPort};\n",
    );
    table(&mut out, "usdShaders", "USD_SHADERS", &model.definitions)?;
    table(&mut out, "usdHydra", "USD_HYDRA", &model.hydra_definitions)?;
    Ok(vec![("shader_defs.rs".into(), out)])
}

/// Writes `definitions`, those of `plugin`, as the table `name`.
fn table(
    out: &mut String,
    plugin: &str,
    name: &str,
    definitions: &[Definition],
) -> Result<(), String> {
    let _ = write!(
        out,
        "\n/// The definitions of `{plugin}`'s `shaderDefs.usda`.\n\
         pub(crate) static {name}: &[Definition] = &[\n"
    );
    let pairs = |pairs: &[(String, String)]| -> String {
        let items: Vec<String> = pairs
            .iter()
            .map(|(a, b)| format!("({a:?}, {b:?})"))
            .collect();
        format!("&[{}]", items.join(", "))
    };
    for definition in definitions {
        let _ = write!(
            out,
            "    Definition {{\n        name: {:?},\n        sdr_metadata: {},\n        \
             source_assets: {},\n        ports: &[\n",
            definition.name,
            pairs(&definition.sdr_metadata),
            pairs(&definition.source_assets),
        );
        for port in &definition.ports {
            let default = match &port.default {
                None => "None".to_owned(),
                Some(value) => format!(
                    "Some({})",
                    default_data(value)
                        .map_err(|why| format!("{}.{}: {why}", definition.name, port.name))?
                ),
            };
            let _ = write!(
                out,
                "            DefinitionPort {{\n                name: {:?},\n                \
                 output: {},\n                type_name: {:?},\n                default: {default},\n                \
                 sdr_metadata: {},\n                interface_only: {},\n                \
                 allowed_tokens: &{:?},\n            }},\n",
                port.name,
                port.output,
                port.type_name,
                pairs(&port.sdr_metadata),
                port.interface_only,
                port.allowed_tokens,
            );
        }
        out.push_str("        ],\n    },\n");
    }
    out.push_str("];\n");
    Ok(())
}

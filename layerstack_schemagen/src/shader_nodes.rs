// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Generate standard shader-node views from composed `shaderDefs.usda`.
//! Composition includes inherited inputs, notably primvar readers' `varname`.

use crate::model::Model;
use layerstack::{
    InMemoryStore, PropertyKind, PropertyType, Stage, StageOptions, Time, TokenInterner, Value,
    Variability,
};
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) id: String,
    pub(crate) ports: Vec<NodePort>,
}
#[derive(Debug)]
pub(crate) struct NodePort {
    pub(crate) name: String,
    pub(crate) ty: PropertyType,
    pub(crate) variability: Variability,
    pub(crate) default: Option<Value>,
    pub(crate) doc: String,
    pub(crate) materialx: Option<crate::materialx::PortDefinition>,
}

pub(crate) fn read(
    pxr: &Path,
    store: &mut InMemoryStore,
    files: &mut Vec<String>,
) -> Result<Vec<Node>, String> {
    let relative = "pluginfo/usdShaders/resources/shaders/shaderDefs.usda";
    let path = pxr.join(relative);
    files.push(format!("pxr/{relative}"));
    read_path(&path, store)
}

pub(crate) fn read_path(path: &Path, store: &mut InMemoryStore) -> Result<Vec<Node>, String> {
    let root = crate::library::load(path, store)?;
    read_store(root, store)
}

pub(crate) fn read_store(
    root: layerstack::LayerId,
    store: &mut InMemoryStore,
) -> Result<Vec<Node>, String> {
    let stage = Stage::compose(store, root, StageOptions::default());
    if !stage.composition_errors().is_empty() {
        return Err(format!(
            "shader definitions: {:?}",
            stage.composition_errors()
        ));
    }
    let view = stage.view(&*store);
    let mut pending: Vec<_> = view.pseudo_root().into_iter().collect();
    let mut prims = Vec::new();
    while let Some(prim) = pending.pop() {
        pending.extend(prim.children());
        if prim.is_defined() && !prim.is_abstract() && prim.type_name() == Some("Shader") {
            prims.push(prim);
        }
    }
    let mut nodes = Vec::new();
    for prim in prims {
        let Some(Value::Token(id)) = prim
            .attribute("info:id")
            .and_then(|id| id.authored_value(Time::Default))
            .map(|value| value.value)
        else {
            return Err("shader definition has no token info:id".into());
        };
        let id = store.tokens().resolve(id).to_owned();
        let mut ports = Vec::new();
        for property in prim.properties() {
            let name = property.name().to_owned();
            if !name.starts_with("inputs:") && !name.starts_with("outputs:") {
                continue;
            }
            let declared = property
                .declaration()
                .ok_or("shader port has no declaration")?;
            if declared.kind != PropertyKind::Attribute {
                return Err(format!("{id}.{name}: shader port is not an attribute"));
            }
            let doc = match property.metadata("doc").map(|value| value.value) {
                Some(layerstack::ResolvedValue::Scalar(Value::String(text))) => text.to_string(),
                _ => String::new(),
            };
            ports.push(NodePort {
                name,
                ty: declared.type_name.ok_or("shader port has no type")?,
                variability: declared.variability,
                default: property
                    .as_attribute()
                    .and_then(|attribute| attribute.authored_value(Time::Default))
                    .map(|value| value.value),
                doc,
                materialx: None,
            });
        }
        nodes.push(Node { id, ports });
    }
    if nodes.is_empty() {
        return Err("shader library defines no Shader nodes".into());
    }
    nodes.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(nodes)
}

fn full_name_is_legacy_primvar_name(id: &str, port: &str) -> bool {
    port == "inputs:varname"
        && matches!(
            id,
            "UsdPrimvarReader_float"
                | "UsdPrimvarReader_float2"
                | "UsdPrimvarReader_float3"
                | "UsdPrimvarReader_float4"
                | "UsdPrimvarReader_int"
                | "UsdPrimvarReader_string"
                | "UsdPrimvarReader_normal"
                | "UsdPrimvarReader_point"
                | "UsdPrimvarReader_vector"
                | "UsdPrimvarReader_matrix"
        )
}

fn method(name: &str) -> String {
    // OpenUSD's Transform2d `inputs:in` needs an explicit Rust spelling.
    if name == "in" {
        "in_value".into()
    } else {
        crate::views::snake(name)
    }
}

fn default_literal(
    value: &Value,
    tokens: &TokenInterner,
    external: bool,
) -> Result<String, String> {
    if let Some(array) = value.array_ref() {
        let alloc = if external { "alloc" } else { "::alloc" };
        return Ok(format!(
            "{alloc}::vec![{}]",
            array
                .iter()
                .map(|v| default_literal(&v, tokens, external))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ));
    }
    if !finite_default(value) {
        return Err("shader defaults must contain finite numbers".into());
    }
    Ok(match value {
        Value::Bool(value) => value.to_string(),
        Value::Float(number) => format!("{number:?}_f32"),
        Value::Double(number) => format!("{number:?}_f64"),
        Value::Int(number) => format!("{number}_i32"),
        Value::UChar(number) => format!("{number}_u8"),
        Value::UInt(number) => format!("{number}_u32"),
        Value::Int64(number) => format!("{number}_i64"),
        Value::UInt64(number) => format!("{number}_u64"),
        Value::TimeCode(number) | Value::Duration(number) => format!("{number:?}_f64"),
        Value::Half(bits) => format!("{:?}_f32", layerstack::half::to_f32(*bits)),
        Value::Vec2f(vector) => format!("{vector:?}"),
        Value::Vec3f(vector) => format!("{vector:?}"),
        Value::Vec4f(vector) | Value::Quatf(vector) => format!("{vector:?}"),
        Value::Vec2d(vector) => format!("{vector:?}"),
        Value::Vec3d(vector) => format!("{vector:?}"),
        Value::Vec4d(vector) | Value::Quatd(vector) => format!("{vector:?}"),
        Value::Vec2i(vector) => format!("{vector:?}"),
        Value::Vec3i(vector) => format!("{vector:?}"),
        Value::Vec4i(vector) => format!("{vector:?}"),
        Value::Vec2h(vector) => format!("{:?}", vector.map(layerstack::half::to_f32)),
        Value::Vec3h(vector) => format!("{:?}", vector.map(layerstack::half::to_f32)),
        Value::Vec4h(vector) | Value::Quath(vector) => {
            format!("{:?}", vector.map(layerstack::half::to_f32))
        }
        Value::Matrix2d(matrix) => matrix_literal(matrix.as_slice(), 2),
        Value::Matrix3d(matrix) => matrix_literal(matrix.as_slice(), 3),
        Value::Matrix4d(matrix) => matrix_literal(matrix.as_slice(), 4),
        Value::String(text) | Value::Asset(text) | Value::PathExpression(text) => {
            let arc = if external {
                "Arc"
            } else {
                "::alloc::sync::Arc"
            };
            format!("{arc}::from({text:?})")
        }
        Value::Token(token) => format!("{:?}", tokens.resolve(*token)),
        other => return Err(format!("unsupported shader-node default {other:?}")),
    })
}

/// The Rust expression of a `string[]` default: its shared text buffer,
/// the type a `string[]` port reads as.
fn string_array_literal(value: &Value, external: bool) -> Result<String, String> {
    let array = value
        .array_ref()
        .ok_or("a string[] default must be an array")?;
    let items = array
        .iter()
        .map(|item| match &*item {
            Value::String(text) => Ok(format!("{text:?}")),
            other => Err(format!("unsupported string[] default element {other:?}")),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let (arc, layerstack) = if external {
        ("Arc", "layerstack")
    } else {
        ("::alloc::sync::Arc", "::layerstack")
    };
    Ok(format!(
        "{arc}::new([{}].into_iter().collect::<{layerstack}::StringArray>())",
        items.join(", ")
    ))
}

pub(crate) fn files(model: &Model) -> Result<Vec<(String, String)>, String> {
    render(model, false)
}

pub(crate) fn render(model: &Model, external: bool) -> Result<Vec<(String, String)>, String> {
    // Select Rust paths before escaping library identifiers, docs or defaults.
    // AOUSD Core §7.6.4.1: node-defined attribute values remain verbatim data.
    let schema_crate = if external {
        "layerstack_schemas"
    } else {
        "crate"
    };
    let materialx = model.nodes.iter().any(is_materialx);
    let library = if materialx {
        "Selected MaterialX"
    } else if external {
        "Library-defined"
    } else {
        "OpenUSD's standard"
    };
    let standard = if external { "" } else { "standard " };
    let alloc_decl = if external {
        "extern crate alloc;\n"
    } else {
        ""
    };
    let uses_vec = external
        && model
            .nodes
            .iter()
            .flat_map(|node| &node.ports)
            .any(|port| port.ty.is_array() && port.name.starts_with("inputs:"));
    let vec_import = if uses_vec {
        "use alloc::vec::Vec;\n"
    } else {
        ""
    };
    let mut out = if external {
        String::new()
    } else {
        crate::emit::header(model)
    };
    let source = if materialx {
        "Node interfaces are copied from the selected MaterialX NodeDefs."
    } else {
        "Node identifiers and defaults are OpenUSD usdShaders definitions."
    };
    let doc_source = if materialx { "MaterialX" } else { "OpenUSD" };
    out.push_str(&format!("\n//! {library} shader nodes, keyed by `info:id`.\n//! Inputs read authored values at the requested time; definition defaults are\n//! explicit associated functions. These views do not evaluate shaders or follow\n//! input connections. Port creation uses ordinary shading transactions.\n//! Spec: AOUSD Core §7.6.4.1 (typed attributes), §12.3 (value resolution),\n//! §12.4 (connections). {source}\n#![allow(clippy::doc_markdown, clippy::too_long_first_doc_paragraph, reason = \"documentation is copied verbatim from {doc_source}\")]\n\n{alloc_decl}use core::ops::Deref;\n@LAYERSTACK_IMPORTS@\n{vec_import}use {schema_crate}::{{CannotEdit, Scene, SchemaEdit}};\nuse {schema_crate}::shading::{{Port, PortEdit, PortError}};\nuse {schema_crate}::usd_shade::{{Shader, ShaderEdit, NodeDefApiImplementationSource}};\n"));
    // Include implementation imports and referenced prelude types in the same
    // namespace as node structs and their authoring handles.
    let mut node_names: std::collections::BTreeSet<String> = [
        "Shader",
        "ShaderEdit",
        "Scene",
        "SchemaEdit",
        "CannotEdit",
        "PathId",
        "PropertyType",
        "Value",
        "Port",
        "PortEdit",
        "PortError",
        "NodeDefApiImplementationSource",
        "Deref",
        "Arc",
        "Vec",
        "Box",
        "Option",
        "Result",
        "Some",
        "None",
        "Ok",
        "Err",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    if materialx {
        node_names.extend(["MaterialXNode", "MaterialXPort", "PortKind"].map(String::from));
        let _ = writeln!(
            out,
            "use {schema_crate}::materialx::{{MaterialXNode, MaterialXPort}};\nuse {schema_crate}::shading::PortKind;"
        );
    }
    let mut definitions = String::new();
    for node in &model.nodes {
        let name = crate::views::pascal(&crate::views::snake(
            node.id.strip_prefix("Usd").unwrap_or(&node.id),
        ));
        validate_identifier(&name)?;
        if !node_names.insert(name.clone()) || !node_names.insert(format!("{name}Edit")) {
            return Err(format!("generated shader node type collision `{name}`"));
        }
        let id = &node.id;
        let _ = writeln!(
            out,
            "\n/// The {standard}`{id}` shader node.\n#[derive(Clone, Copy, Debug)]\npub struct {name}<'a> {{ shader: Shader<'a> }}\nimpl<'a> Deref for {name}<'a> {{ type Target = Shader<'a>; fn deref(&self) -> &Self::Target {{ &self.shader }} }}\nimpl<'a> {name}<'a> {{\n    /// The shader's definition identifier.\n    pub const ID: &'static str = {id:?};\n    /// Reads an identifier-based Shader whose composed `info:id` matches.\n    #[must_use]\n    pub fn get(scene: &Scene<'a>, path: impl layerstack::PrimPathArg) -> Option<Self> {{\n        let shader = Shader::get(scene, path)?;\n        let definition = shader.node_def_api();\n        (definition.id() == Some(Self::ID) && definition.effective_implementation_source() == NodeDefApiImplementationSource::Id).then_some(Self {{ shader }})\n    }}\n    /// Defines a Shader with this node's `info:id`, as [`Shader::define`] does; inputs remain unauthored.\n    ///\n    /// # Errors\n    ///\n    /// [`CannotEdit`] for a path beneath an instance or in a prototype; nothing is authored.\n    pub fn define(edit: &mut SchemaEdit<'_>, path: PathId) -> Result<{name}Edit, CannotEdit> {{\n        let shader = Shader::define(edit, path)?;\n        shader.node_def_api().set_id(edit, Self::ID);\n        shader.node_def_api().set_implementation_source(edit, NodeDefApiImplementationSource::Id);\n        Ok({name}Edit {{ shader }})\n    }}"
        );
        if is_materialx(node) {
            crate::materialx::render_definition(&mut out, node, schema_crate);
            let _ = writeln!(definitions, "    {name}::DEFINITION,");
        }
        let mut setters = String::new();
        let mut methods: std::collections::BTreeSet<String> = [
            "new",
            "define",
            "edit",
            "from_shader",
            "path",
            "scene",
            "read_value",
            "read_value_at",
            "try_read_value",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        for port in &node.ports {
            let (namespace, base) = port
                .name
                .split_once(':')
                .ok_or("shader port without namespace")?;
            let input = namespace == "inputs";
            let m = method(base);
            let kind = if input { "input" } else { "output" };
            let mut names = vec![format!("{m}_{kind}"), format!("create_{m}_{kind}")];
            if input {
                names.extend([
                    m.clone(),
                    format!("{m}_at"),
                    format!("{m}_default"),
                    format!("set_{m}"),
                    format!("set_{m}_at"),
                ]);
            }
            for symbol in names {
                validate_identifier(&symbol)?;
                if !methods.insert(symbol.clone()) {
                    return Err(format!("{id}: generated method collision `{symbol}`"));
                }
            }
            let mut ty = crate::views::rust_type(port.ty.default_scalar(), port.ty.is_array())?
                .ok_or("opaque shader port")?;
            // Only the standard primvar reader name has this legacy consumer
            // compatibility. General string ports remain strict, including
            // pipeline-owned libraries whose identifiers do not match.
            if full_name_is_legacy_primvar_name(id, &port.name)
                && port.ty.type_name() == "string"
                && !port.ty.is_array()
            {
                ty.read_fn = "crate::value::read_primvar_name".into();
            }
            if external {
                // These fragments contain generator-owned Rust syntax only.
                ty.read = ty
                    .read
                    .replace("::alloc::sync::Arc<", "Arc<")
                    .replace("::alloc::vec::Vec<", "Vec<");
                ty.read_fn = ty.read_fn.replace("crate::", "layerstack_schemas::");
                ty.write_fn = ty.write_fn.replace("crate::", "layerstack_schemas::");
            }
            let compatibility = if ty.read_fn.ends_with("read_primvar_name") {
                " Accepts modern string and legacy token names without changing the authored USD type."
            } else {
                ""
            };
            let full = &port.name;
            let kind = if input { "input" } else { "output" };
            let _ = writeln!(
                out,
                "    #[doc = {:?}]\n    #[must_use]\n    pub fn {m}_{kind}(&self) -> Option<Port<'a>> {{ self.shader.{kind}({base:?}) }}",
                format!("The authored `{full}` port, if it exists. {}", port.doc)
            );
            if input {
                if external {
                    let _ = writeln!(
                        out,
                        "    #[doc = {:?}]\n    #[must_use]\n    pub fn {m}(&self) -> Option<{}> {{ self.read_value({full:?}, {}) }}",
                        format!(
                            "The composed `{full}`, without node defaults or connection evaluation. {}{compatibility}",
                            port.doc
                        ),
                        ty.read,
                        ty.read_fn
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "    #[doc = {:?}]\n    #[must_use]\n    pub fn {m}(&self) -> Option<{}> {{ self.read_value({full:?}, {}) }}",
                        format!(
                            "The composed value of `{full}`, without following connections or applying the node default. {}{compatibility}",
                            port.doc
                        ),
                        ty.read,
                        ty.read_fn
                    );
                }
                if port.variability == Variability::Varying {
                    let _ = writeln!(
                        out,
                        "    /// The composed `{full}` at `time`.\n    #[must_use]\n    pub fn {m}_at(&self, time: layerstack::Time) -> Option<{}> {{ self.read_value_at({full:?}, time, {}) }}",
                        ty.read, ty.read_fn
                    );
                }
                if let Some(value) = &port.default {
                    let mut literal = if port.ty.is_array()
                        && matches!(port.ty.default_scalar(), Value::String(_))
                    {
                        string_array_literal(value, external)?
                    } else {
                        default_literal(value, model.tokens(), external)?
                    };
                    if port.ty.is_array() && crate::views::shared_array(port.ty.default_scalar()) {
                        literal.push_str(".into()");
                    }
                    let _ = writeln!(
                        out,
                        "    /// The `{full}` default in the node definition, separate from authored values.\n    #[must_use]\n    pub fn {m}_default() -> {} {{ {literal} }}",
                        ty.read.replace("'a", "'static")
                    );
                }
            }
            let _ = writeln!(
                setters,
                "    /// Creates `{full}` with its node-defined USD type for values or connections.\n    /// Rejects existing ports of a different type before appending edits.\n    pub fn create_{m}_{kind}(&self, edit: &mut SchemaEdit<'_>) -> Result<PortEdit, PortError> {{\n        let ty = PropertyType::parse({:?}).expect(\"a registered value type\");\n        self.shader.create_{kind}(edit, {base:?}, ty)\n    }}",
                port.ty.type_name()
            );
            if input {
                let _ = writeln!(
                    setters,
                    "    /// Authors `{full}` at default time, creating the typed input if needed.\n    pub fn set_{m}(&self, edit: &mut SchemaEdit<'_>, value: {}) -> Result<&Self, PortError> {{\n        let port = self.create_{m}_input(edit)?;\n        let value = ({})(value, edit.tokens());\n        port.set(edit, value)?;\n        Ok(self)\n    }}",
                    ty.write, ty.write_fn
                );
                if port.variability == Variability::Varying {
                    let _ = writeln!(
                        setters,
                        "    /// Authors a `{full}` sample in stage time through the edit target.\n    pub fn set_{m}_at(&self, edit: &mut SchemaEdit<'_>, time: f64, value: {}) -> Result<&Self, PortError> {{\n        let port = self.create_{m}_input(edit)?;\n        let value = ({})(value, edit.tokens());\n        port.set_at(edit, time, value)?;\n        Ok(self)\n    }}",
                        ty.write, ty.write_fn
                    );
                }
            }
        }
        let _ = writeln!(
            out,
            "}}\n\n/// Authors `{id}` inputs and typed ports through an explicit edit target.\n#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\npub struct {name}Edit {{ shader: ShaderEdit }}\nimpl Deref for {name}Edit {{ type Target = ShaderEdit; fn deref(&self) -> &Self::Target {{ &self.shader }} }}\nimpl {name}Edit {{\n    /// A handle authoring this node's inputs on the shader `shader` authors, whatever its `info:id`.\n    #[must_use]\n    pub fn from_shader(shader: ShaderEdit) -> Self {{ Self {{ shader }} }}\n{setters}}}"
        );
    }
    if materialx {
        let _ = writeln!(
            out,
            "\n/// The selected MaterialX node definitions, in identifier order.\npub const NODE_DEFINITIONS: &[MaterialXNode] = &[\n{definitions}];"
        );
    }
    let imports = imports(&out, external);
    let out = out.replace("@LAYERSTACK_IMPORTS@\n", &imports);
    Ok(vec![
        ("shader_nodes.rs".into(), out),
        ("shader_node_test_table".into(), test_table(model)),
    ])
}

fn is_materialx(node: &Node) -> bool {
    node.ports
        .first()
        .is_some_and(|port| port.materialx.is_some())
}

/// The `use` items the generated views need: `PathId` and `PropertyType`,
/// and `Value`, `Arc` and (outside the schema crate) `Box` where the views
/// name them unqualified.
fn imports(out: &str, external: bool) -> String {
    let body = out
        .split_once("@LAYERSTACK_IMPORTS@")
        .map_or("", |(_, body)| body);
    let named = |word: &str| {
        body.match_indices(word).any(|(i, _)| {
            let before = body[..i].chars().next_back();
            let after = body[i + word.len()..].chars().next();
            let ident = |c: char| c.is_alphanumeric() || c == '_' || c == ':';
            !before.is_some_and(ident) && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    };
    let mut layerstack = vec!["PathId", "PropertyType"];
    if named("Value") {
        layerstack.push("Value");
    }
    let mut imports = format!("use layerstack::{{{}}};\n", layerstack.join(", "));
    if external && named("Box") {
        imports.push_str("use alloc::boxed::Box;\n");
    }
    if named("Arc") {
        imports.push_str("use alloc::sync::Arc;\n");
    }
    imports
}

/// Exercises every generated port against the composed OpenUSD definition.
fn test_table(model: &Model) -> String {
    let mut out = crate::emit::header(model);
    out.push_str("\n// All standard node types, inherited inputs and outputs.\nuse layerstack::{PathId, Time};\nuse layerstack_schemas::{Scene, SchemaEdit, shading::{PortKind, nodes::*}};\n");
    let ids: Vec<_> = model.nodes.iter().map(|node| node.id.as_str()).collect();
    let _ = writeln!(
        out,
        "pub(crate) const IDS: &[&str] = &{ids:?};\npub(crate) fn author(edit: &mut SchemaEdit<'_>, paths: &[PathId]) {{"
    );
    let mut comparisons = String::new();
    for (index, node) in model.nodes.iter().enumerate() {
        let name = crate::views::pascal(&crate::views::snake(
            node.id.strip_prefix("Usd").unwrap_or(&node.id),
        ));
        let _ = writeln!(
            out,
            "    let node = {name}::define(edit, paths[{index}]).expect(\"outside any instance\");"
        );
        let _ = writeln!(
            comparisons,
            "    let node = {name}::get(scene, paths[{index}]).unwrap();\n    assert_eq!(node.ports(PortKind::Input).len() + node.ports(PortKind::Output).len(), expected[{:?}].as_object().unwrap().len(), \"{}: complete port inventory\");",
            node.id, node.id
        );
        for port in &node.ports {
            let (namespace, base) = port.name.split_once(':').expect("validated shader port");
            let m = method(base);
            let kind = if namespace == "inputs" {
                "input"
            } else {
                "output"
            };
            let full = &port.name;
            let id = &node.id;
            if kind == "input" {
                if port.default.is_some() {
                    let default = format!("{name}::{m}_default()");
                    let argument =
                        if matches!(port.ty.default_scalar(), Value::String(_) | Value::Asset(_)) {
                            format!("&{default}")
                        } else {
                            default.clone()
                        };
                    let _ = writeln!(out, "    node.set_{m}(edit, {argument}).unwrap();");
                    let resolved =
                        if matches!(port.ty.default_scalar(), Value::String(_) | Value::Asset(_)) {
                            format!("node.{m}().map(|value| value.to_string())")
                        } else {
                            format!("node.{m}()")
                        };
                    let default =
                        if matches!(port.ty.default_scalar(), Value::String(_) | Value::Asset(_)) {
                            format!("{default}.to_string()")
                        } else {
                            default
                        };
                    let _ = writeln!(
                        comparisons,
                        "    assert_eq!(serde_json::json!({resolved}), expected[{id:?}][{full:?}][\"default\"], \"{id}.{full}: authored value\");\n    assert_eq!(serde_json::json!({default}), expected[{id:?}][{full:?}][\"default\"], \"{id}.{full}: definition default\");"
                    );
                } else {
                    let _ = writeln!(out, "    node.create_{m}_input(edit).unwrap();");
                }
            } else {
                let _ = writeln!(out, "    node.create_{m}_output(edit).unwrap();");
                let _ = writeln!(
                    comparisons,
                    "    assert!(node.{m}_output().unwrap().value(Time::Default).is_none(), \"{id}.{full}: outputs are not evaluated\");"
                );
            }
            let _ = writeln!(
                comparisons,
                "    let port = node.{m}_{kind}().unwrap();\n    assert_eq!(port.property_type().unwrap().type_name(), expected[{id:?}][{full:?}][\"type\"].as_str().unwrap(), \"{id}.{full}: port type\");"
            );
        }
    }
    out.push_str(
        "}\npub(crate) fn compare(scene: &Scene<'_>, paths: &[PathId], expected: &serde_json::Value) {\n",
    );
    out.push_str(&comparisons);
    out.push_str("}\n");
    out
}

fn validate_identifier(name: &str) -> Result<(), String> {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod",
        "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
        "trait", "true", "type", "unsafe", "use", "where", "while", "abstract", "become", "box",
        "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
        "_",
    ];
    if name.is_empty()
        || name.as_bytes()[0].is_ascii_digit()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || KEYWORDS.contains(&name)
    {
        return Err(format!("invalid generated Rust identifier `{name}`"));
    }
    Ok(())
}

fn matrix_literal(matrix: &[f64], width: usize) -> String {
    format!(
        "[{}]",
        matrix
            .chunks_exact(width)
            .map(|row| format!("{row:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

pub(crate) fn finite_default(value: &Value) -> bool {
    match value {
        Value::Float(v) => v.is_finite(),
        Value::Double(v) | Value::TimeCode(v) | Value::Duration(v) => v.is_finite(),
        Value::Half(v) => layerstack::half::to_f32(*v).is_finite(),
        Value::Vec2f(v) => v.iter().all(|v| v.is_finite()),
        Value::Vec3f(v) => v.iter().all(|v| v.is_finite()),
        Value::Vec4f(v) | Value::Quatf(v) => v.iter().all(|v| v.is_finite()),
        Value::Vec2d(v) => v.iter().all(|v| v.is_finite()),
        Value::Vec3d(v) => v.iter().all(|v| v.is_finite()),
        Value::Vec4d(v) | Value::Quatd(v) => v.iter().all(|v| v.is_finite()),
        Value::Vec2h(v) => v.iter().all(|v| layerstack::half::to_f32(*v).is_finite()),
        Value::Vec3h(v) => v.iter().all(|v| layerstack::half::to_f32(*v).is_finite()),
        Value::Vec4h(v) | Value::Quath(v) => {
            v.iter().all(|v| layerstack::half::to_f32(*v).is_finite())
        }
        Value::Matrix2d(v) => v.iter().all(|v| v.is_finite()),
        Value::Matrix3d(v) => v.iter().all(|v| v.is_finite()),
        Value::Matrix4d(v) => v.iter().all(|v| v.is_finite()),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_emission_preserves_documentation() {
        let doc = "The standard `crate::example` uses alloc::sync::Arc::from";
        let model = Model {
            version: "custom".into(),
            files: Vec::new(),
            domains: Vec::new(),
            store: InMemoryStore::default(),
            definitions: Vec::new(),
            hydra_definitions: Vec::new(),
            nodes: vec![Node {
                id: "Text".into(),
                ports: vec![NodePort {
                    name: "inputs:label".into(),
                    ty: PropertyType::parse("string").unwrap(),
                    variability: Variability::Varying,
                    default: None,
                    doc: doc.into(),
                    materialx: None,
                }],
            }],
        };
        assert!(render(&model, true).unwrap()[0].1.contains(doc));
    }
    #[test]
    fn string_array_ports_read_their_shared_buffer() {
        let model = |external: bool| {
            let model = Model {
                version: "custom".into(),
                files: Vec::new(),
                domains: Vec::new(),
                store: InMemoryStore::default(),
                definitions: Vec::new(),
                hydra_definitions: Vec::new(),
                nodes: vec![Node {
                    id: "Text".into(),
                    ports: vec![NodePort {
                        name: "inputs:lines".into(),
                        ty: PropertyType::parse("string[]").unwrap(),
                        variability: Variability::Varying,
                        default: Some(Value::array(vec![
                            Value::string("a"),
                            Value::string("b\"c"),
                        ])),
                        doc: String::new(),
                        materialx: None,
                    }],
                }],
            };
            render(&model, external).unwrap().remove(0).1
        };
        let built_in = model(false);
        assert!(built_in.contains("Option<::alloc::sync::Arc<::layerstack::StringArray>>"));
        assert!(built_in.contains("crate::value::read_string_array_shared"));
        assert!(built_in.contains("crate::value::write_string_array"));
        assert!(built_in.contains(
            "::alloc::sync::Arc::new([\"a\", \"b\\\"c\"].into_iter().collect::<::layerstack::StringArray>())"
        ));
        let external = model(true);
        assert!(external.contains("Option<Arc<::layerstack::StringArray>>"));
        assert!(external.contains("layerstack_schemas::value::read_string_array_shared"));
        assert!(external.contains(
            "Arc::new([\"a\", \"b\\\"c\"].into_iter().collect::<layerstack::StringArray>())"
        ));
    }
    #[test]
    fn nonfinite_defaults_fail_instead_of_emitting_uncompilable_identifiers() {
        for value in [
            Value::Float(f32::NAN),
            Value::Vec3f([0., f32::INFINITY, 0.]),
            Value::array(vec![Value::Double(f64::INFINITY)]),
        ] {
            assert!(
                default_literal(&value, &TokenInterner::default(), false).is_err(),
                "{value:?}"
            );
        }
    }
}

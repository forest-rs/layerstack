// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Translates a parsed [`MtlxDocument`] into a [`layerstack::Layer`] following
//! OpenUSD 26.11 `usdMtlx` conventions.
//!
//! Reference: OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp`, `MaterialX`
//! Specification v1.39, and AOUSD Core Specification v1.0.1 (§6–§7 prim and
//! property specs, §9 asset paths, §10 internal references).

use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};
use hashbrown::{HashMap, HashSet};

use layerstack::{
    FieldValue, Layer, LayerId, ListOp, Path, PathId, PathInterner, PrimSpec, PropertyEntry,
    PropertyPath, PropertySpec, PropertyType, Reference, TargetPath, TokenInterner, Value,
};

use crate::{
    ExternalDependencies, MtlxOptions, MtlxReadResult,
    error::{MtlxDiagnostic, MtlxError, MtlxErrorKind},
    model::{MtlxDocument, NodeDef, NodeGraph, PortInput, PortOutput, ShaderNode},
    nodedef::{Lookup, NodeDefIndex, NodeDefMatch, ResolvedNodeDef, usd_shader_output_name},
    types::{
        MtlxType, apply_file_prefix, parse_mtlx_value, sanitize_usd_identifier,
        sanitize_usd_property_name,
    },
};

mod looks;
mod swizzle;

/// Translates a parsed [`MtlxDocument`] into a USD [`Layer`] and dependency
/// inventory.
///
/// # Errors
///
/// Returns [`MtlxError`] when `<nodedef>` or `<look>` inheritance is cyclic,
/// an element fails strict validation, or a literal value cannot be parsed.
pub fn translate_document(
    doc: &MtlxDocument,
    layer_id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    options: &MtlxOptions,
) -> Result<MtlxReadResult, MtlxError> {
    let nodedefs = NodeDefIndex::build(doc)?;
    let mut ctx = Translator {
        doc,
        nodedefs: &nodedefs,
        tokens,
        paths,
        options,
        layer_id,
        layer: Layer::new(layer_id),
        deps: ExternalDependencies::default(),
        diagnostics: doc.diagnostics.clone(),
        nodegraph_paths: HashMap::new(),
        nodegraph_outputs: HashMap::new(),
        shader_impl_paths: HashMap::new(),
        shader_outputs: HashMap::new(),
        graphless_paths: HashMap::new(),
        graphless_outputs: HashMap::new(),
        material_paths: HashMap::new(),
        unmatched_shaders: HashSet::new(),
        nodegraphs_scope: None,
        swizzle_counter: 0,
    };

    ctx.translate()?;

    Ok(MtlxReadResult {
        layer: ctx.layer,
        document: doc.clone(),
        dependencies: ctx.deps,
        diagnostics: ctx.diagnostics,
    })
}

/// Resolved output-port metadata for wiring connections to a shader or
/// `NodeGraph` prim.
#[derive(Clone, Debug)]
struct NodeOutputs {
    /// Ordered `(mtlx_port_name, usd_attr_name, mtlx_type)` entries.
    ports: Vec<(String, String, MtlxType)>,
}

impl NodeOutputs {
    /// The outputs of a node whose definition the document may not hold
    /// ([`NodeDefIndex::may_lack_definitions`]): an `out` of the node's
    /// type, which any single-output definition of that type has under
    /// some name, and none for a `multioutput` or untyped node.
    fn assumed(node: &ShaderNode) -> Self {
        let ports = match node.type_name.as_deref() {
            None | Some("multioutput") => Vec::new(),
            Some(type_name) => {
                let ty = MtlxType::parse(type_name);
                let usd = usd_shader_output_name("out", &ty, true);
                vec![(String::from("out"), usd, ty)]
            }
        };
        Self { ports }
    }

    /// The output a connection naming `requested` reaches, as OpenUSD's
    /// `_ConnectPorts` finds it (`pxr/usd/usdMtlx/reader.cpp`): a sole
    /// output whatever the name, else the output of that name. `None` when
    /// there is no such output, including for a node no `<nodedef>`
    /// matches, which has none (`_NodeGraphBuilder::_AddNode`); OpenUSD
    /// then leaves the input unconnected.
    fn resolve_usd_output(&self, requested: Option<&str>) -> Option<(String, MtlxType)> {
        let found = match (self.ports.as_slice(), requested) {
            ([port], _) => Some(port),
            (ports, Some(name)) => ports.iter().find(|(mtlx, _, _)| mtlx == name),
            (ports, None) => ports.first(),
        };
        found.map(|(_, usd, ty)| (usd.clone(), ty.clone()))
    }
}

/// The output of `outputs` a connection naming `requested` reaches, or
/// `fallback` when the target's outputs are unknown; `None` when the target
/// has none ([`NodeOutputs::resolve_usd_output`]).
fn connection_output(
    outputs: Option<&NodeOutputs>,
    requested: Option<&str>,
    fallback: impl FnOnce() -> (String, MtlxType),
) -> Option<(String, MtlxType)> {
    outputs.map_or_else(
        || Some(fallback()),
        |outputs| outputs.resolve_usd_output(requested),
    )
}

/// The warning for `node`, which no definition the document holds
/// matches but one it may lack could
/// ([`NodeDefIndex::may_lack_definitions`]): it is kept without an
/// `info:id`.
fn unknown_definition(node: &ShaderNode, what: &str) -> MtlxDiagnostic {
    MtlxDiagnostic::warning(
        Some(node.name.clone()),
        format!(
            "no known `<nodedef>` matches {what} `{}` (`<{}>` of type `{}`); an unmerged \
             `<xi:include>` or the document's older `MaterialX` version may define it, so it \
             is kept without an `info:id`",
            node.name,
            node.category,
            node.type_name.as_deref().unwrap_or_default()
        ),
    )
}

/// Where a local custom node's definition lives: the `mtlx` source asset
/// and sub-identifier its shaders author.
struct LocalCustomNode {
    /// `info:mtlx:sourceAsset`: the document defining the `<nodedef>`.
    asset: String,
    /// `info:mtlx:sourceAsset:subIdentifier`: the `<nodedef>` name.
    node_def: String,
}

/// The source asset of a local custom `<nodedef>`, from the translated
/// document's location `document` and the definition's own `definition`
/// (an included file), as `_IsLocalCustomNode` in
/// `pxr/usd/usdMtlx/reader.cpp` computes it.
///
/// A definition's own relative location is anchored to the directory of
/// `document` and normalized (`TfGetPathName`, `TfNormPath`). A
/// definition of the document itself takes `document` as it is: OpenUSD
/// reads a file format layer from its resolved, absolute path, and a layer
/// identifier is that path. Text read without a location has no
/// `document`; OpenUSD's `ReadFromString` then authors `.`, the
/// normalization of an empty path, and so does this.
fn node_def_source_asset(document: Option<&str>, definition: Option<&str>) -> String {
    let document = document.unwrap_or_default();
    match definition {
        Some(own) if !own.starts_with('/') => {
            let directory = document.rfind('/').map_or("", |end| &document[..=end]);
            norm_path(&format!("{directory}{own}"))
        }
        Some(own) => String::from(own),
        None if document.is_empty() => String::from("."),
        None => String::from(document),
    }
}

/// `path` with empty and `.` segments dropped and each `..` removing the
/// segment before it, as `TfNormPath` (`ArchNormPath` in
/// `pxr/base/arch/fileSystem.cpp`) spells it: no leading `./`, and `.`
/// for a path that normalizes to nothing.
fn norm_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." if segments.last().is_some_and(|last| *last != "..") => {
                segments.pop();
            }
            ".." if absolute => {}
            other => segments.push(other),
        }
    }
    let joined = segments.join("/");
    match (absolute, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => String::from("."),
        (false, false) => joined,
    }
}

/// An input of a node graph's interface: every source of it, in order.
/// The first creates the input, and so names its type
/// (`UsdShadeConnectableAPI::CreateInput` reuses an input that exists);
/// the last with a value supplies the value (`_CopyValue` sets one only
/// where it is authored); each supplies the UI attributes it authors.
struct InterfaceInput<'d> {
    sources: Vec<&'d PortInput>,
}

impl InterfaceInput<'_> {
    /// The input as translated: the first source's, with the value (and
    /// the color space and file prefix it is read with) of the last source
    /// that has one.
    fn merged(&self) -> PortInput {
        let mut merged = self.sources[0].clone();
        if let Some(valued) = self
            .sources
            .iter()
            .rev()
            .find(|source| source.value.is_some())
        {
            merged.value.clone_from(&valued.value);
            merged.color_space.clone_from(&valued.color_space);
            merged
                .explicit_color_space
                .clone_from(&valued.explicit_color_space);
            merged.file_prefix.clone_from(&valued.file_prefix);
        }
        merged
    }
}

/// `def` and the definitions it inherits from, base first, as OpenUSD's
/// `_GetInheritanceStack` lists them (`pxr/usd/usdMtlx/reader.cpp`). A
/// cycle ends the list; [`NodeDefIndex::build`] has refused one already.
fn definition_stack<'d>(doc: &'d MtlxDocument, def: &'d NodeDef) -> Vec<&'d NodeDef> {
    let mut stack = vec![def];
    let mut current = def;
    while let Some(base) = current
        .inherit
        .as_deref()
        .and_then(|name| doc.node_defs.iter().find(|other| other.name == name))
    {
        if stack.iter().any(|seen| core::ptr::eq(*seen, base)) {
            break;
        }
        stack.push(base);
        current = base;
    }
    stack.reverse();
    stack
}

/// An attribute as OpenUSD's `_Attr` reads it: absent when empty.
fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

struct Translator<'a> {
    doc: &'a MtlxDocument,
    nodedefs: &'a NodeDefIndex,
    tokens: &'a TokenInterner,
    paths: &'a PathInterner,
    options: &'a MtlxOptions,
    layer_id: LayerId,
    layer: Layer,
    deps: ExternalDependencies,
    diagnostics: Vec<MtlxDiagnostic>,
    nodegraph_paths: HashMap<String, PathId>,
    nodegraph_outputs: HashMap<String, NodeOutputs>,
    shader_impl_paths: HashMap<String, PathId>,
    shader_outputs: HashMap<String, NodeOutputs>,
    graphless_paths: HashMap<String, PathId>,
    graphless_outputs: HashMap<String, NodeOutputs>,
    material_paths: HashMap<String, PathId>,
    /// Material shader nodes no `<nodedef>` matches: translated to nothing.
    unmatched_shaders: HashSet<String>,
    nodegraphs_scope: Option<PathId>,
    swizzle_counter: usize,
}

impl<'a> Translator<'a> {
    fn intern_child(&self, parent: PathId, raw_name: &str) -> PathId {
        let ident = sanitize_usd_identifier(raw_name);
        let tok = self.tokens.intern(&ident);
        self.paths.intern_child(parent, tok)
    }

    fn intern_root(&self, raw_name: &str) -> PathId {
        let ident = sanitize_usd_identifier(raw_name);
        let tok = self.tokens.intern(&ident);
        let root_path = Path::root().join(&[tok]);
        self.paths.intern(root_path)
    }

    fn define_untyped(&mut self, path: PathId) {
        self.layer.define_prim(path, PrimSpec::def(), self.paths);
    }

    fn next_swizzle_name(&mut self, hint: &str, channels: &str) -> String {
        self.swizzle_counter += 1;
        format!("swizzle_{hint}_{channels}_{}", self.swizzle_counter)
    }

    fn translate(&mut self) -> Result<(), MtlxError> {
        for inc in &self.doc.includes {
            if !self.deps.includes.contains(&inc.href) {
                self.deps.includes.push(inc.href.clone());
            }
        }

        // Layer color management metadata (OpenUSD `usdMtlx/reader.cpp:2602-2617`).
        if let Some(cms) = &self.doc.cms {
            let key = self.tokens.intern("colorManagementSystem");
            self.layer
                .set_metadata(key, Value::Token(self.tokens.intern(cms)));
        }
        if let Some(cfg) = &self.doc.cms_config {
            let key = self.tokens.intern("colorConfiguration");
            self.layer
                .set_metadata(key, Value::Asset(Arc::from(cfg.as_str())));
        }
        if let Some(cs) = &self.doc.color_space {
            let key = self.tokens.intern("customLayerData");
            let dict = Value::dictionary([(
                "colorSpace",
                FieldValue::Value(Value::String(Arc::from(cs.as_str()))),
            )]);
            self.layer.set_metadata(key, dict);
        }

        let has_looks = self.options.include_looks
            && (!self.doc.looks.is_empty() || !self.doc.collections.is_empty());
        let has_content = !self.doc.nodes.is_empty()
            || !self.doc.node_graphs.is_empty()
            || has_looks
            || !self.doc.variant_sets.is_empty();
        if !has_content {
            return Ok(());
        }

        let root_name = sanitize_usd_identifier(&self.options.root_prim_name);
        let root_tok = self.tokens.intern(&root_name);
        self.layer.set_default_prim(Some(root_tok));
        let root_path = self.intern_root(&root_name);
        self.define_untyped(root_path);

        let mut materials: Vec<&ShaderNode> = Vec::new();
        let mut mat_referenced_shaders: HashSet<&str> = HashSet::new();
        for node in &self.doc.nodes {
            if node.is_material() {
                materials.push(node);
                for input in &node.inputs {
                    if let Some(target) = &input.node_name {
                        mat_referenced_shaders.insert(target.as_str());
                    }
                }
            }
        }

        let mut top_shaders: Vec<&ShaderNode> = Vec::new();
        let mut graphless_nodes: Vec<&ShaderNode> = Vec::new();
        for node in &self.doc.nodes {
            if node.is_material() {
                continue;
            }
            let is_shader = mat_referenced_shaders.contains(node.name.as_str())
                || node
                    .type_name
                    .as_deref()
                    .is_some_and(|t| MtlxType::parse(t).is_shader_or_closure());
            if is_shader {
                top_shaders.push(node);
            } else {
                graphless_nodes.push(node);
            }
        }

        let has_nodegraphs = !self.doc.node_graphs.is_empty() || !graphless_nodes.is_empty();
        if has_nodegraphs {
            let ng_scope = self.intern_child(root_path, "NodeGraphs");
            self.nodegraphs_scope = Some(ng_scope);
            let spec = if !graphless_nodes.is_empty() && self.doc.node_graphs.is_empty() {
                PrimSpec::def().with_type_name(self.tokens.intern("NodeGraph"))
            } else {
                PrimSpec::def()
            };
            self.layer.define_prim(ng_scope, spec, self.paths);

            let mut seen_ng = HashSet::new();
            for ng in &self.doc.node_graphs {
                // OpenUSD `LocalCustomNodes.usda:7,89`: a functional
                // `<nodegraph nodedef="ND_foo">` is named after its `nodedef`
                // under `/MaterialX/NodeGraphs/ND_foo`. That is the graph's
                // `NodeGraph::getNodeDef`, which an `<implementation
                // nodegraph>` may name instead (`_Context::AddNodeGraphWithDef`
                // in `pxr/usd/usdMtlx/reader.cpp`); a graph with none is named
                // after itself (`AddNodeGraph`).
                let definition = self
                    .doc
                    .node_graph_definition(ng)
                    .map(|def| def.name.as_str());
                let usd_ng_name = definition.unwrap_or(ng.name.as_str());
                if !seen_ng.insert(usd_ng_name) && self.options.strict {
                    return Err(MtlxError::new(
                        MtlxErrorKind::DuplicateName,
                        format!("duplicate `<nodegraph>` name `{usd_ng_name}`"),
                    )
                    .at_element(usd_ng_name));
                }
                let ng_path = self.intern_child(ng_scope, usd_ng_name);
                self.nodegraph_paths.insert(ng.name.clone(), ng_path);
                if let Some(nd) = definition {
                    self.nodegraph_paths.insert(String::from(nd), ng_path);
                }
                let outputs = self.compute_nodegraph_outputs(ng);
                self.nodegraph_outputs
                    .insert(ng.name.clone(), outputs.clone());
                if let Some(nd) = definition {
                    self.nodegraph_outputs.insert(String::from(nd), outputs);
                }
            }

            let mut seen_gl = HashSet::new();
            for node in &graphless_nodes {
                if !seen_gl.insert(node.name.as_str()) && self.options.strict {
                    return Err(MtlxError::new(
                        MtlxErrorKind::DuplicateName,
                        format!("duplicate top-level node name `{}`", node.name),
                    )
                    .at_element(&node.name));
                }
                let node_path = self.intern_child(ng_scope, &node.name);
                self.graphless_paths.insert(node.name.clone(), node_path);
                let outputs = self.compute_shader_outputs(node, Lookup::Graph);
                self.graphless_outputs.insert(node.name.clone(), outputs);
            }
        }

        let materials_scope = if !materials.is_empty() {
            let scope = self.intern_child(root_path, "Materials");
            self.define_untyped(scope);
            Some(scope)
        } else {
            None
        };
        if let Some(scope) = materials_scope {
            let mut seen = HashSet::new();
            for mat in &materials {
                if !seen.insert(mat.name.as_str()) && self.options.strict {
                    return Err(MtlxError::new(
                        MtlxErrorKind::DuplicateName,
                        format!("duplicate material name `{}`", mat.name),
                    )
                    .at_element(&mat.name));
                }
                let mat_path = self.intern_child(scope, &mat.name);
                self.material_paths.insert(mat.name.clone(), mat_path);
            }
        }

        // `_Context::AddShaderNode` creates nothing for a material's shader
        // no definition matches; `_TranslateShaderNodes` warns. One the
        // document may lack the definition of is kept without an id.
        top_shaders.retain(|shader| {
            if !mat_referenced_shaders.contains(shader.name.as_str())
                || self
                    .nodedefs
                    .resolve(shader, Lookup::MaterialShader)
                    .is_some()
            {
                return true;
            }
            if self.nodedefs.may_lack_definitions() {
                self.diagnostics
                    .push(unknown_definition(shader, "shader node"));
                return true;
            }
            self.diagnostics.push(MtlxDiagnostic::warning(
                Some(shader.name.clone()),
                format!(
                    "no `<nodedef>` matches shader node `{}` (`<{}>` of type `{}`); \
                     it is not translated",
                    shader.name,
                    shader.category,
                    shader.type_name.as_deref().unwrap_or_default()
                ),
            ));
            self.unmatched_shaders.insert(shader.name.clone());
            false
        });

        let shaders_scope = if !top_shaders.is_empty() {
            let scope = self.intern_child(root_path, "Shaders");
            self.define_untyped(scope);
            Some(scope)
        } else {
            None
        };
        let mut shaders_by_name: HashMap<&str, &ShaderNode> = HashMap::new();
        if let Some(scope) = shaders_scope {
            let mut seen = HashSet::new();
            for shader in &top_shaders {
                if !seen.insert(shader.name.as_str()) && self.options.strict {
                    return Err(MtlxError::new(
                        MtlxErrorKind::DuplicateName,
                        format!("duplicate shader name `{}`", shader.name),
                    )
                    .at_element(&shader.name));
                }
                let impl_path = self.intern_child(scope, &shader.name);
                self.shader_impl_paths
                    .insert(shader.name.clone(), impl_path);
                let lookup = if mat_referenced_shaders.contains(shader.name.as_str()) {
                    Lookup::MaterialShader
                } else {
                    Lookup::Graph
                };
                let outputs = self.compute_shader_outputs(shader, lookup);
                self.shader_outputs.insert(shader.name.clone(), outputs);
                shaders_by_name.insert(shader.name.as_str(), shader);
            }
        }

        for ng in &self.doc.node_graphs {
            self.emit_nodegraph(ng)?;
        }

        let gl_paths = self.graphless_paths.clone();
        let gl_outputs = self.graphless_outputs.clone();
        for node in &graphless_nodes {
            let node_path = gl_paths[&node.name];
            self.emit_shader_node(
                node,
                node_path,
                self.nodegraphs_scope,
                &gl_paths,
                &gl_outputs,
            )?;
        }
        if let Some(scope) = self
            .nodegraphs_scope
            .filter(|_| !graphless_nodes.is_empty())
        {
            self.emit_document_outputs(scope, &gl_paths, &gl_outputs)?;
        }

        for shader in &top_shaders {
            let impl_path = self.shader_impl_paths[&shader.name];
            if mat_referenced_shaders.contains(shader.name.as_str()) {
                self.emit_shader_prototype(shader, impl_path);
            } else {
                self.emit_shader_node(shader, impl_path, shaders_scope, &gl_paths, &gl_outputs)?;
            }
        }

        for mat in &materials {
            self.emit_material(mat, &shaders_by_name)?;
        }

        if has_looks {
            looks::emit_collections_and_looks(
                self.doc,
                self.layer_id,
                root_path,
                &self.material_paths,
                &mut self.layer,
                self.tokens,
                self.paths,
                &mut self.diagnostics,
            )?;
        }

        if !self.doc.variant_sets.is_empty() {
            self.emit_variant_sets(root_path)?;
        }

        Ok(())
    }

    fn compute_nodegraph_outputs(&self, ng: &NodeGraph) -> NodeOutputs {
        let mut ports = Vec::with_capacity(ng.outputs.len());
        for out in &ng.outputs {
            let mtlx_ty = out
                .type_name
                .as_deref()
                .map_or(MtlxType::Float, MtlxType::parse);
            let usd_name = format!("outputs:{}", sanitize_usd_property_name(&out.name));
            ports.push((out.name.clone(), usd_name, mtlx_ty));
        }
        NodeOutputs { ports }
    }

    /// The outputs of `node`: those of its definition, inherited ones
    /// included, and none without one (`_NodeGraphBuilder::_AddNode` in
    /// `pxr/usd/usdMtlx/reader.cpp`).
    fn compute_shader_outputs(&self, node: &ShaderNode, lookup: Lookup) -> NodeOutputs {
        let Some(found) = self.nodedefs.resolve(node, lookup) else {
            if self.nodedefs.may_lack_definitions() {
                return NodeOutputs::assumed(node);
            }
            return NodeOutputs { ports: Vec::new() };
        };
        let outputs = &found.def.outputs;
        let single = outputs.len() == 1;
        let ports = outputs
            .iter()
            .map(|o| {
                let ty = o
                    .type_name
                    .as_deref()
                    .map_or(MtlxType::Float, MtlxType::parse);
                let usd = usd_shader_output_name(&o.name, &ty, single);
                (o.name.clone(), usd, ty)
            })
            .collect();
        NodeOutputs { ports }
    }

    fn emit_shader_prototype(&mut self, node: &ShaderNode, prim_path: PathId) {
        // Only a shader the document may lack the definition of comes here
        // without one ([`NodeDefIndex::may_lack_definitions`]).
        let found = self.nodedefs.resolve(node, Lookup::MaterialShader);
        let mut spec = PrimSpec::def().with_type_name(self.tokens.intern("Shader"));
        self.prim_documentation(&mut spec, node.doc.as_deref());
        if let Some(found) = found {
            let id_prop =
                PropertySpec::typed_attribute(PropertyType::parse("token").expect("token type"))
                    .uniform()
                    .with_default(Value::Token(self.tokens.intern(found.name)));
            spec.set_property(self.tokens.intern("info:id"), id_prop);
        }

        if let Some(outputs) = self.shader_outputs.get(&node.name).cloned() {
            for (_, usd_name, mtlx_ty) in &outputs.ports {
                let usd_ty = mtlx_ty
                    .usd_property_type()
                    .unwrap_or_else(|| PropertyType::parse("token").expect("token type"));
                spec.set_property(
                    self.tokens.intern(usd_name),
                    PropertySpec::typed_attribute(usd_ty),
                );
            }
        }
        self.layer.define_prim(prim_path, spec, self.paths);
    }

    fn emit_nodegraph(&mut self, ng: &NodeGraph) -> Result<(), MtlxError> {
        let ng_path = self.nodegraph_paths[&ng.name];
        let mut ng_spec = PrimSpec::def().with_type_name(self.tokens.intern("NodeGraph"));
        self.prim_documentation(&mut ng_spec, ng.doc.as_deref());

        // `_NodeGraphBuilder::Build` (`pxr/usd/usdMtlx/reader.cpp`): a
        // functional `<nodegraph>`'s interface takes the inputs of the
        // `<nodedef>` it implements, base definitions first
        // (`_GetInheritanceStack`), then the graph's own `<input>`s, each
        // added to the input an earlier one created ([`InterfaceInput`]).
        let mut interface_inputs: Vec<InterfaceInput<'_>> = Vec::new();
        let definitions = self
            .doc
            .node_graph_definition(ng)
            .map(|def| definition_stack(self.doc, def))
            .unwrap_or_default();
        let declared = definitions.iter().flat_map(|def| &def.inputs);
        for input in declared.chain(&ng.inputs) {
            if let Some(existing) = interface_inputs
                .iter_mut()
                .find(|existing| existing.sources[0].name == input.name)
            {
                existing.sources.push(input);
            } else {
                interface_inputs.push(InterfaceInput {
                    sources: vec![input],
                });
            }
        }

        let mut internal_paths: HashMap<String, PathId> = HashMap::new();
        let mut internal_outputs: HashMap<String, NodeOutputs> = HashMap::new();
        for node in &ng.nodes {
            let p = self.intern_child(ng_path, &node.name);
            if internal_paths.insert(node.name.clone(), p).is_some() && self.options.strict {
                return Err(MtlxError::new(
                    MtlxErrorKind::DuplicateName,
                    format!(
                        "duplicate node `{}` inside `<nodegraph name=\"{}\">`",
                        node.name, ng.name
                    ),
                )
                .at_element(format!("{}.{}", ng.name, node.name)));
            }
            let outs = self.compute_shader_outputs(node, Lookup::Graph);
            internal_outputs.insert(node.name.clone(), outs);
        }

        // Build interface `<input>` ports on the `NodeGraph` prim and record
        // their types so swizzled `interfacename` connections know source type.
        let mut iface_types: HashMap<String, MtlxType> = HashMap::new();
        for interface_input in &interface_inputs {
            let input = &interface_input.merged();
            let ty = input
                .type_name
                .as_deref()
                .map_or(MtlxType::Float, MtlxType::parse);
            iface_types.insert(input.name.clone(), ty);
            let prop_name = format!("inputs:{}", sanitize_usd_property_name(&input.name));
            let mut spec = self.build_input_spec(
                input,
                None,
                None,
                &iface_types,
                &internal_paths,
                &internal_outputs,
                &ng.name,
            )?;
            self.input_ui(&mut spec, &interface_input.sources);
            ng_spec.set_property(self.tokens.intern(&prop_name), spec);
        }

        // Define the `NodeGraph` prim first so synthesized swizzle/geomprop
        // child nodes can attach under `ng_path`.
        self.layer.define_prim(ng_path, ng_spec, self.paths);

        // Emit internal shader nodes beneath `ng_path`. The graph implements
        // a `<nodedef>` only when the document declares the one it names
        // (`NodeGraph::getNodeDef`, as `_Context::AddNodeGraphWithDef` in
        // `pxr/usd/usdMtlx/reader.cpp` asks it).
        let implements_node_def = self.doc.node_graph_definition(ng).is_some();
        for node in &ng.nodes {
            let node_path = internal_paths[&node.name];
            self.emit_shader_node_with_ifaces(
                node,
                node_path,
                Some(ng_path),
                &iface_types,
                &internal_paths,
                &internal_outputs,
                implements_node_def,
            )?;
        }

        // Now wire `<output>` ports on the `NodeGraph` prim (allowing swizzle
        // shader synthesis under `ng_path` when `output.channels` is present).
        let mut output_specs = Vec::with_capacity(ng.outputs.len());
        for out in &ng.outputs {
            let prop_name = format!("outputs:{}", sanitize_usd_property_name(&out.name));
            let spec = self.build_nodegraph_output_spec(
                out,
                ng_path,
                &iface_types,
                &internal_paths,
                &internal_outputs,
                &ng.name,
            )?;
            output_specs.push((self.tokens.intern(&prop_name), spec));
        }
        if let Some(ng_prim) = self.layer.prim_mut(ng_path) {
            for (tok, spec) in output_specs {
                ng_prim.set_property(tok, spec);
            }
        }

        Ok(())
    }

    /// The document's own `<output>`s, on the implicit node graph its
    /// top-level nodes make (`_NodeGraphBuilder::Build` over the document
    /// calls `_ConnectTerminals` with it), connected as a graph's outputs
    /// are.
    fn emit_document_outputs(
        &mut self,
        scope: PathId,
        paths: &HashMap<String, PathId>,
        outputs: &HashMap<String, NodeOutputs>,
    ) -> Result<(), MtlxError> {
        let mut specs = Vec::with_capacity(self.doc.outputs.len());
        for output in &self.doc.outputs {
            let name = format!("outputs:{}", sanitize_usd_property_name(&output.name));
            let spec = self.build_nodegraph_output_spec(
                output,
                scope,
                &HashMap::new(),
                paths,
                outputs,
                "NodeGraphs",
            )?;
            specs.push((self.tokens.intern(&name), spec));
        }
        if let Some(prim) = self.layer.prim_mut(scope) {
            for (name, spec) in specs {
                prim.set_property(name, spec);
            }
        }
        Ok(())
    }

    /// The document `<output>` a material's shader input reads: one naming
    /// an `output` but neither a `nodegraph` nor a `nodename` reads the
    /// implicit node graph's (`_Context::AddShaderNode`).
    fn document_output(&self, input: &PortInput) -> Option<&'a PortOutput> {
        if input.node_graph.is_some()
            || input.node_name.is_some()
            || self.graphless_paths.is_empty()
        {
            return None;
        }
        let name = input.output.as_deref()?;
        self.doc.outputs.iter().find(|output| output.name == name)
    }

    fn emit_material(
        &mut self,
        mat: &ShaderNode,
        shaders_by_name: &HashMap<&str, &ShaderNode>,
    ) -> Result<(), MtlxError> {
        let mat_path = self.material_paths[&mat.name];
        let mut mat_spec = PrimSpec::def().with_type_name(self.tokens.intern("Material"));
        self.prim_documentation(&mut mat_spec, mat.doc.as_deref());

        // `_Context::BeginMaterial`: the document's version, which a
        // document read without one has as `MaterialX`'s current version
        // (`Document::initialize`), and a 1.38 document as the 1.39 its
        // reading upgraded it to ([`MtlxDocument::upgraded_from`]).
        let version = self.doc.version.as_deref().unwrap_or("1.39");
        let api_key = self.tokens.intern("apiSchemas");
        let api_tok = self.tokens.intern("MaterialXConfigAPI");
        mat_spec.set_field(
            api_key,
            FieldValue::TokenListOp(Arc::new(ListOp::prepended(vec![api_tok]))),
        );
        let ver_prop =
            PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                .with_default(Value::string(version));
        mat_spec.set_property(self.tokens.intern("config:mtlx:version"), ver_prop);

        let mut attached_shaders: Vec<&ShaderNode> = Vec::new();
        let mut referenced_nodegraphs: Vec<String> = Vec::new();
        let mut uses_graphless = false;
        let empty_ifaces = HashMap::new();

        for input in &mat.inputs {
            let terminal_name = match input.name.as_str() {
                "surfaceshader" => "outputs:mtlx:surface",
                "displacementshader" => "outputs:mtlx:displacement",
                "volumeshader" => "outputs:mtlx:volume",
                "lightshader" => "outputs:light",
                _ => {
                    let prop_name = format!("inputs:{}", sanitize_usd_property_name(&input.name));
                    let mut spec = self.build_input_spec(
                        input,
                        None,
                        None,
                        &empty_ifaces,
                        &HashMap::new(),
                        &HashMap::new(),
                        &mat.name,
                    )?;
                    self.property_documentation(&mut spec, input.doc.as_deref());
                    mat_spec.set_property(self.tokens.intern(&prop_name), spec);
                    continue;
                }
            };

            let mut prop =
                PropertySpec::typed_attribute(PropertyType::parse("token").expect("token type"));
            if let Some(sh_name) = &input.node_name {
                if self.unmatched_shaders.contains(sh_name) {
                    // Reported with the shader; OpenUSD authors no terminal.
                    continue;
                }
                if let Some(&shader) = shaders_by_name.get(sh_name.as_str()) {
                    let local_shader_path = self.intern_child(mat_path, &shader.name);
                    let Some((usd_out, _)) = connection_output(
                        self.shader_outputs.get(&shader.name),
                        input.output.as_deref(),
                        || (String::from("outputs:surface"), MtlxType::SurfaceShader),
                    ) else {
                        continue;
                    };
                    let target = TargetPath::Property(PropertyPath::new(
                        local_shader_path,
                        self.tokens.intern(&usd_out),
                    ));
                    prop = prop.with_targets(ListOp::prepended(vec![target]));
                    if !attached_shaders.iter().any(|s| s.name == shader.name) {
                        attached_shaders.push(shader);
                    }
                } else {
                    self.handle_bad_connection(
                        &format!("{}.{}", mat.name, input.name),
                        format!("unresolved `nodename=\"{sh_name}\"`"),
                    )?;
                }
            } else if let Some(ng_name) = &input.node_graph {
                if self.nodegraph_paths.contains_key(ng_name) {
                    if !referenced_nodegraphs.contains(ng_name) {
                        referenced_nodegraphs.push(ng_name.clone());
                    }
                    let local_ng_path = self.intern_child(mat_path, ng_name);
                    let Some((usd_out, _)) = connection_output(
                        self.nodegraph_outputs.get(ng_name),
                        input.output.as_deref(),
                        || (String::from("outputs:out"), MtlxType::SurfaceShader),
                    ) else {
                        self.handle_bad_connection(
                            &format!("{}.{}", mat.name, input.name),
                            format!("`<nodegraph name=\"{ng_name}\">` has no outputs"),
                        )?;
                        continue;
                    };
                    let target = TargetPath::Property(PropertyPath::new(
                        local_ng_path,
                        self.tokens.intern(&usd_out),
                    ));
                    prop = prop.with_targets(ListOp::prepended(vec![target]));
                } else {
                    self.handle_bad_connection(
                        &format!("{}.{}", mat.name, input.name),
                        format!("unresolved `nodegraph=\"{ng_name}\"`"),
                    )?;
                }
            }
            mat_spec.set_property(self.tokens.intern(terminal_name), prop);
        }

        for shader in &attached_shaders {
            for input in &shader.inputs {
                if let Some(ng_name) = &input.node_graph
                    && self.nodegraph_paths.contains_key(ng_name)
                    && !referenced_nodegraphs.contains(ng_name)
                {
                    referenced_nodegraphs.push(ng_name.clone());
                }
                if let Some(nodename) = &input.node_name
                    && self.graphless_paths.contains_key(nodename)
                {
                    uses_graphless = true;
                }
                if self.document_output(input).is_some() {
                    uses_graphless = true;
                }
            }
        }

        // Define the Material prim early so synthesized swizzle / geomprop
        // nodes can attach directly under `mat_path`.
        self.layer.define_prim(mat_path, mat_spec, self.paths);

        let local_ng_scope = if uses_graphless {
            Some(self.intern_child(mat_path, "NodeGraphs"))
        } else {
            None
        };

        let mut promoted_mat_props = Vec::new();
        let mut child_shader_specs: Vec<(PathId, PrimSpec)> = Vec::new();

        for shader in &attached_shaders {
            let local_shader_path = self.intern_child(mat_path, &shader.name);
            let impl_path = self.shader_impl_paths[&shader.name];
            let mut sh_spec = PrimSpec::def().with_type_name(self.tokens.intern("Shader"));
            sh_spec
                .references
                .make_mut()
                .prepend
                .push(Reference::new(self.layer_id, impl_path));

            let found = self.nodedefs.resolve(shader, Lookup::MaterialShader);
            let nodedef = found.map(|found| found.def);
            // `_Context::AddShaderNode` authors the source on the material's
            // shader, leaving `info:id` to the referenced prototype.
            if let Some(source) = found.and_then(|found| self.local_custom_node(shader, found)) {
                self.author_source_asset(&mut sh_spec, &source);
            }
            let mut authored_input_names = HashSet::new();

            for input in &shader.inputs {
                authored_input_names.insert(input.name.as_str());
                let prop_name = format!("inputs:{}", sanitize_usd_property_name(&input.name));
                let prop_tok = self.tokens.intern(&prop_name);
                let has_connection = input.node_name.is_some()
                    || input.node_graph.is_some()
                    || input.interface_name.is_some()
                    || self.document_output(input).is_some();

                if has_connection {
                    // `_Context::AddShaderNode` adds every input to the
                    // material (`_AddInputWithValue`), whatever binds it.
                    let unbound = PortInput {
                        node_name: None,
                        node_graph: None,
                        interface_name: None,
                        output: None,
                        channels: None,
                        ..input.clone()
                    };
                    let mut mat_prop = self.build_input_spec(
                        &unbound,
                        nodedef,
                        None,
                        &empty_ifaces,
                        &HashMap::new(),
                        &HashMap::new(),
                        &shader.name,
                    )?;
                    self.property_documentation(&mut mat_prop, input.doc.as_deref());
                    promoted_mat_props.push((prop_tok, mat_prop));

                    let resolved = self.resolve_material_shader_connection(
                        input,
                        mat_path,
                        local_ng_scope,
                        &format!("{}.{}", shader.name, input.name),
                    )?;
                    let (prop_ty, render_type) = self.resolve_input_type(
                        input,
                        nodedef,
                        &format!("{}.{}", shader.name, input.name),
                    )?;
                    let dst_ty = self.resolve_input_mtlx_type(input, nodedef);
                    let mut sh_prop = PropertySpec::typed_attribute(prop_ty);
                    if let Some(rt) = render_type {
                        sh_prop.set_metadata(
                            self.tokens.intern("renderType"),
                            Value::Token(self.tokens.intern(&rt)),
                        );
                    }
                    if let Some((mut target, src_ty)) = resolved {
                        if let Some(channels) = input.channels.as_deref().filter(|c| !c.is_empty())
                        {
                            let swiz_name = self.next_swizzle_name(&shader.name, channels);
                            target = swizzle::synthesize_channel_swizzle(
                                &mut self.layer,
                                self.tokens,
                                self.paths,
                                mat_path,
                                &swiz_name,
                                target,
                                &src_ty,
                                &dst_ty,
                                channels,
                            );
                        }
                        sh_prop = sh_prop.with_targets(ListOp::prepended(vec![target]));
                        // `_BindNodeGraph` connects the input `_AddInput`
                        // documents.
                        self.property_documentation(&mut sh_prop, input.doc.as_deref());
                    }
                    sh_spec.set_property(prop_tok, sh_prop);
                } else {
                    // `_Context::_AddInput`: a material's input carries only
                    // the documentation of the shader input it promotes.
                    let mut mat_prop = self.build_input_spec(
                        input,
                        nodedef,
                        None,
                        &empty_ifaces,
                        &HashMap::new(),
                        &HashMap::new(),
                        &shader.name,
                    )?;
                    self.property_documentation(&mut mat_prop, input.doc.as_deref());
                    let (prop_ty, render_type) = self.resolve_input_type(
                        input,
                        nodedef,
                        &format!("{}.{}", shader.name, input.name),
                    )?;
                    promoted_mat_props.push((prop_tok, mat_prop));

                    let mut sh_prop = PropertySpec::typed_attribute(prop_ty);
                    if let Some(rt) = render_type {
                        sh_prop.set_metadata(
                            self.tokens.intern("renderType"),
                            Value::Token(self.tokens.intern(&rt)),
                        );
                    }
                    let mat_target = TargetPath::Property(PropertyPath::new(mat_path, prop_tok));
                    sh_prop = sh_prop.with_targets(ListOp::prepended(vec![mat_target]));
                    sh_spec.set_property(prop_tok, sh_prop);
                }
            }

            if self.options.bind_default_geomprops
                && let Some(def) = nodedef
            {
                self.wire_default_geomprops(&mut sh_spec, def, &authored_input_names, mat_path);
            }

            child_shader_specs.push((local_shader_path, sh_spec));
        }

        if let Some(mat_prim) = self.layer.prim_mut(mat_path) {
            for (tok, prop) in promoted_mat_props {
                mat_prim.set_property(tok, prop);
            }
        }

        for (sh_path, sh_spec) in child_shader_specs {
            self.layer.define_prim(sh_path, sh_spec, self.paths);
        }

        for ng_name in &referenced_nodegraphs {
            let local_ng_path = self.intern_child(mat_path, ng_name);
            let target_ng_path = self.nodegraph_paths[ng_name];
            let mut ng_ref = PrimSpec::def().with_type_name(self.tokens.intern("NodeGraph"));
            ng_ref
                .references
                .make_mut()
                .prepend
                .push(Reference::new(self.layer_id, target_ng_path));
            self.layer.define_prim(local_ng_path, ng_ref, self.paths);
        }

        if let (Some(local_scope), Some(target_scope)) = (local_ng_scope, self.nodegraphs_scope) {
            let mut ref_spec = PrimSpec::def();
            ref_spec
                .references
                .make_mut()
                .prepend
                .push(Reference::new(self.layer_id, target_scope));
            self.layer.define_prim(local_scope, ref_spec, self.paths);
        }

        Ok(())
    }

    fn resolve_material_shader_connection(
        &mut self,
        input: &PortInput,
        mat_path: PathId,
        local_ng_scope: Option<PathId>,
        ctx_label: &str,
    ) -> Result<Option<(TargetPath, MtlxType)>, MtlxError> {
        if let Some(ng_name) = &input.node_graph {
            if self.nodegraph_paths.contains_key(ng_name) {
                let local_ng = self.intern_child(mat_path, ng_name);
                let Some((usd_out, src_ty)) = connection_output(
                    self.nodegraph_outputs.get(ng_name),
                    input.output.as_deref(),
                    || {
                        (
                            format!(
                                "outputs:{}",
                                sanitize_usd_property_name(
                                    input.output.as_deref().unwrap_or("out")
                                )
                            ),
                            MtlxType::Float,
                        )
                    },
                ) else {
                    return self.missing_outputs(ctx_label, ng_name, input.output.as_deref());
                };
                return Ok(Some((
                    TargetPath::Property(PropertyPath::new(local_ng, self.tokens.intern(&usd_out))),
                    src_ty,
                )));
            }
            return self
                .handle_bad_connection(ctx_label, format!("unresolved `nodegraph=\"{ng_name}\"`"))
                .map(|_| None);
        }

        if let Some(target_node) = &input.node_name {
            if self.graphless_paths.contains_key(target_node)
                && let Some(scope) = local_ng_scope
            {
                let local_node = self.intern_child(scope, target_node);
                let Some((usd_out, src_ty)) = connection_output(
                    self.graphless_outputs.get(target_node),
                    input.output.as_deref(),
                    || (String::from("outputs:out"), MtlxType::Float),
                ) else {
                    return self.missing_outputs(ctx_label, target_node, input.output.as_deref());
                };
                return Ok(Some((
                    TargetPath::Property(PropertyPath::new(
                        local_node,
                        self.tokens.intern(&usd_out),
                    )),
                    src_ty,
                )));
            }
            if let Some(&sh_path) = self.shader_impl_paths.get(target_node) {
                let Some((usd_out, src_ty)) = connection_output(
                    self.shader_outputs.get(target_node),
                    input.output.as_deref(),
                    || (String::from("outputs:out"), MtlxType::Float),
                ) else {
                    return self.missing_outputs(ctx_label, target_node, input.output.as_deref());
                };
                return Ok(Some((
                    TargetPath::Property(PropertyPath::new(sh_path, self.tokens.intern(&usd_out))),
                    src_ty,
                )));
            }
            return self
                .handle_bad_connection(
                    ctx_label,
                    format!("unresolved `nodename=\"{target_node}\"`"),
                )
                .map(|_| None);
        }

        if let Some(iface) = &input.interface_name {
            return self
                .handle_bad_connection(
                    ctx_label,
                    format!("`interfacename=\"{iface}\"` used outside of a `<nodegraph>`"),
                )
                .map(|_| None);
        }

        if let Some(output) = self.document_output(input)
            && let Some(scope) = local_ng_scope
        {
            let name = format!("outputs:{}", sanitize_usd_property_name(&output.name));
            let ty = output
                .type_name
                .as_deref()
                .map_or(MtlxType::Float, MtlxType::parse);
            return Ok(Some((
                TargetPath::Property(PropertyPath::new(scope, self.tokens.intern(&name))),
                ty,
            )));
        }

        Ok(None)
    }

    fn emit_shader_node(
        &mut self,
        node: &ShaderNode,
        prim_path: PathId,
        enclosing_container: Option<PathId>,
        sibling_paths: &HashMap<String, PathId>,
        sibling_outputs: &HashMap<String, NodeOutputs>,
    ) -> Result<(), MtlxError> {
        let empty = HashMap::new();
        self.emit_shader_node_with_ifaces(
            node,
            prim_path,
            enclosing_container,
            &empty,
            sibling_paths,
            sibling_outputs,
            false,
        )
    }

    fn emit_shader_node_with_ifaces(
        &mut self,
        node: &ShaderNode,
        prim_path: PathId,
        enclosing_container: Option<PathId>,
        iface_types: &HashMap<String, MtlxType>,
        sibling_paths: &HashMap<String, PathId>,
        sibling_outputs: &HashMap<String, NodeOutputs>,
        in_functional_graph: bool,
    ) -> Result<(), MtlxError> {
        // `_NodeGraphBuilder::_AddNode` (`pxr/usd/usdMtlx/reader.cpp`): a
        // node no definition matches has no `info:id` and no outputs, and a
        // node graph implementing a `<nodedef>` drops it altogether.
        let found = self.nodedefs.resolve(node, Lookup::Graph);
        if found.is_none() && self.nodedefs.may_lack_definitions() {
            self.diagnostics.push(unknown_definition(node, "node"));
        } else if found.is_none() {
            let outcome = if in_functional_graph {
                "it is not translated"
            } else {
                "it has no `info:id` and no outputs"
            };
            self.diagnostics.push(MtlxDiagnostic::warning(
                Some(node.name.clone()),
                format!(
                    "no `<nodedef>` matches node `{}` (`<{}>` of type `{}`); {outcome}",
                    node.name,
                    node.category,
                    node.type_name.as_deref().unwrap_or_default()
                ),
            ));
            if in_functional_graph {
                return Ok(());
            }
        }
        let nodedef = found.map(|found| found.def);
        let mut spec = PrimSpec::def().with_type_name(self.tokens.intern("Shader"));
        self.prim_documentation(&mut spec, node.doc.as_deref());

        if let Some(found) = found {
            let id_prop =
                PropertySpec::typed_attribute(PropertyType::parse("token").expect("token type"))
                    .uniform()
                    .with_default(Value::Token(self.tokens.intern(found.name)));
            spec.set_property(self.tokens.intern("info:id"), id_prop);
            if let Some(source) = self.local_custom_node(node, found) {
                self.author_source_asset(&mut spec, &source);
            }
        }

        let mut authored_input_names = HashSet::new();
        for input in &node.inputs {
            authored_input_names.insert(input.name.as_str());
            let prop_name = format!("inputs:{}", sanitize_usd_property_name(&input.name));
            let mut prop_spec = self.build_input_spec(
                input,
                nodedef,
                enclosing_container,
                iface_types,
                sibling_paths,
                sibling_outputs,
                &node.name,
            )?;
            self.input_ui(&mut prop_spec, &[input]);
            spec.set_property(self.tokens.intern(&prop_name), prop_spec);
        }

        if self.options.bind_default_geomprops
            && let Some(def) = nodedef
            && let Some(container) = enclosing_container
        {
            self.wire_default_geomprops(&mut spec, def, &authored_input_names, container);
        }

        // `_NodeGraphBuilder::_AddOutput` documents each output as its
        // definition does.
        let outputs = self.compute_shader_outputs(node, Lookup::Graph);
        for (mtlx_name, usd_name, mtlx_ty) in &outputs.ports {
            let usd_ty = mtlx_ty
                .usd_property_type()
                .unwrap_or_else(|| PropertyType::parse("token").expect("token type"));
            let mut output = PropertySpec::typed_attribute(usd_ty);
            let doc = nodedef
                .and_then(|def| def.outputs.iter().find(|out| out.name == *mtlx_name))
                .and_then(|out| out.doc.as_deref());
            self.property_documentation(&mut output, doc);
            spec.set_property(self.tokens.intern(usd_name), output);
        }

        self.layer.define_prim(prim_path, spec, self.paths);
        Ok(())
    }

    /// The source of `node` when its definition `found` is a local custom
    /// node: a `<nodedef>` of the translated document implemented by one of
    /// its `<nodegraph>`s ([`MtlxDocument::node_def_graph`]). A standard
    /// library definition never is.
    ///
    /// OpenUSD: `_IsLocalCustomNode` in `pxr/usd/usdMtlx/reader.cpp`. A
    /// document definition without a node graph implementation is not
    /// supported there either; it keeps its `info:id` and is reported.
    fn local_custom_node(
        &mut self,
        node: &ShaderNode,
        found: NodeDefMatch<'_>,
    ) -> Option<LocalCustomNode> {
        if !found.in_document {
            return None;
        }
        let node_def = found.name;
        let doc = self.doc;
        let def = doc.node_defs.iter().find(|def| def.name == node_def)?;
        // `NodeDef::getImplementation` must be a node graph: the first
        // implementation naming the definition, an `<implementation
        // nodegraph>` read as its graph.
        if doc.node_def_graph(node_def).is_none() {
            self.diagnostics.push(MtlxDiagnostic::warning(
                Some(node.name.clone()),
                format!(
                    "`<nodedef name=\"{node_def}\">` is not implemented by a `<nodegraph>`; \
                     local custom nodes without one are not supported"
                ),
            ));
            return None;
        }
        Some(LocalCustomNode {
            asset: node_def_source_asset(doc.source_uri.as_deref(), def.source_uri.as_deref()),
            node_def: def.name.clone(),
        })
    }

    /// Authors `source` as the shader's `mtlx` source asset, as
    /// `UsdShadeShader::SetSourceAsset` and `SetSourceAssetSubIdentifier`
    /// do for the `mtlx` source type (`pxr/usd/usdShade/nodeDefAPI.cpp`):
    /// `info:implementationSource = "sourceAsset"`, `info:mtlx:sourceAsset`
    /// and `info:mtlx:sourceAsset:subIdentifier`.
    fn author_source_asset(&self, spec: &mut PrimSpec, source: &LocalCustomNode) {
        let token = PropertyType::parse("token").expect("token type");
        let asset = PropertyType::parse("asset").expect("asset type");
        spec.set_property(
            self.tokens.intern("info:implementationSource"),
            PropertySpec::typed_attribute(token.clone())
                .uniform()
                .with_default(Value::Token(self.tokens.intern("sourceAsset"))),
        );
        spec.set_property(
            self.tokens.intern("info:mtlx:sourceAsset"),
            PropertySpec::typed_attribute(asset)
                .uniform()
                .with_default(Value::Asset(Arc::from(source.asset.as_str()))),
        );
        spec.set_property(
            self.tokens.intern("info:mtlx:sourceAsset:subIdentifier"),
            PropertySpec::typed_attribute(token)
                .uniform()
                .with_default(Value::Token(self.tokens.intern(&source.node_def))),
        );
    }

    fn wire_default_geomprops(
        &mut self,
        shader_spec: &mut PrimSpec,
        nodedef: &ResolvedNodeDef,
        authored_inputs: &HashSet<&str>,
        container: PathId,
    ) {
        for def_in in &nodedef.inputs {
            if authored_inputs.contains(def_in.name.as_str()) {
                continue;
            }
            let Some(gp) = def_in.default_geom_prop.as_deref() else {
                continue;
            };
            let port_ty = def_in
                .type_name
                .as_deref()
                .map_or(MtlxType::Vector2, MtlxType::parse);
            let usd_ty = port_ty
                .usd_property_type()
                .unwrap_or_else(|| PropertyType::parse("float2").expect("float2 type"));
            let target = swizzle::synthesize_default_geomprop(
                &mut self.layer,
                self.tokens,
                self.paths,
                container,
                gp,
                &port_ty,
            );
            let prop_name = format!("inputs:{}", sanitize_usd_property_name(&def_in.name));
            let prop =
                PropertySpec::typed_attribute(usd_ty).with_targets(ListOp::prepended(vec![target]));
            shader_spec.set_property(self.tokens.intern(&prop_name), prop);
        }
    }

    fn resolve_input_mtlx_type(
        &self,
        input: &PortInput,
        nodedef: Option<&ResolvedNodeDef>,
    ) -> MtlxType {
        let type_str = input
            .type_name
            .as_deref()
            .or_else(|| {
                nodedef
                    .and_then(|d| d.input(&input.name))
                    .and_then(|p| p.type_name.as_deref())
            })
            .unwrap_or("float");
        MtlxType::parse(type_str)
    }

    fn resolve_input_type(
        &mut self,
        input: &PortInput,
        nodedef: Option<&ResolvedNodeDef>,
        ctx_label: &str,
    ) -> Result<(PropertyType, Option<String>), MtlxError> {
        let mtlx_ty = self.resolve_input_mtlx_type(input, nodedef);
        match mtlx_ty.usd_property_type() {
            Some(ty) => Ok((ty, None)),
            None => {
                if self.options.strict {
                    return Err(MtlxError::new(
                        MtlxErrorKind::UnknownType,
                        format!("unknown MaterialX type `{}`", mtlx_ty.mtlx_name()),
                    )
                    .at_element(ctx_label));
                }
                self.diagnostics.push(MtlxDiagnostic::warning(
                    Some(ctx_label.to_string()),
                    format!(
                        "custom MaterialX type `{}` lowered as `token` with `renderType`",
                        mtlx_ty.mtlx_name()
                    ),
                ));
                Ok((
                    PropertyType::parse("token").expect("token type"),
                    Some(mtlx_ty.mtlx_name().to_string()),
                ))
            }
        }
    }

    fn build_input_spec(
        &mut self,
        input: &PortInput,
        nodedef: Option<&ResolvedNodeDef>,
        enclosing_container: Option<PathId>,
        iface_types: &HashMap<String, MtlxType>,
        sibling_paths: &HashMap<String, PathId>,
        sibling_outputs: &HashMap<String, NodeOutputs>,
        owner_name: &str,
    ) -> Result<PropertySpec, MtlxError> {
        let ctx_label = format!("{owner_name}.{}", input.name);
        let mtlx_ty = self.resolve_input_mtlx_type(input, nodedef);
        let (prop_ty, render_type) = self.resolve_input_type(input, nodedef, &ctx_label)?;

        let mut prop = PropertySpec::typed_attribute(prop_ty);
        if input.uniform {
            prop = prop.uniform();
        }
        if let Some(rt) = render_type {
            prop.set_metadata(
                self.tokens.intern("renderType"),
                Value::Token(self.tokens.intern(&rt)),
            );
        }

        let has_connection = input.node_name.is_some()
            || input.node_graph.is_some()
            || input.interface_name.is_some();

        if has_connection {
            if let Some((mut target, src_ty)) = self.resolve_connection_target(
                input.node_name.as_deref(),
                input.node_graph.as_deref(),
                input.interface_name.as_deref(),
                input.output.as_deref(),
                enclosing_container,
                iface_types,
                sibling_paths,
                sibling_outputs,
                &ctx_label,
            )? {
                if let Some(channels) = input.channels.as_deref().filter(|c| !c.is_empty())
                    && let Some(container) = enclosing_container
                {
                    let swiz_name = self.next_swizzle_name(owner_name, channels);
                    target = swizzle::synthesize_channel_swizzle(
                        &mut self.layer,
                        self.tokens,
                        self.paths,
                        container,
                        &swiz_name,
                        target,
                        &src_ty,
                        &mtlx_ty,
                        channels,
                    );
                }
                prop = prop.with_targets(ListOp::prepended(vec![target]));
            }
        } else if let Some(raw_value) = &input.value {
            if matches!(mtlx_ty, MtlxType::Filename) {
                let resolved = apply_file_prefix(input.file_prefix.as_deref(), raw_value);
                if !resolved.is_empty() && !self.deps.assets.contains(&resolved) {
                    self.deps.assets.push(resolved.clone());
                }
                prop = prop.with_default(Value::Asset(Arc::from(resolved)));
            } else if matches!(mtlx_ty, MtlxType::Custom(_)) {
                prop = prop.with_default(Value::Token(self.tokens.intern(raw_value)));
            } else if !mtlx_ty.is_shader_or_closure() {
                let value = parse_mtlx_value(
                    &mtlx_ty,
                    raw_value,
                    input.file_prefix.as_deref(),
                    self.options.max_array_len,
                    self.tokens,
                )
                .map_err(|e| e.at_element(&ctx_label))?;
                prop = prop.with_default(value);
            }
        }

        if mtlx_ty.supports_color_space()
            && let Some(cs) = input.explicit_color_space.as_deref()
        {
            let key = self.tokens.intern("colorSpace");
            prop.set_metadata(key, Value::Token(self.tokens.intern(cs)));
        }

        Ok(prop)
    }

    /// Authors OpenUSD's UI attributes for an input of a node in a node
    /// graph, or of a node graph's interface, from each of `sources` in
    /// turn, a later source replacing what an earlier one authored:
    /// `helptext` as its documentation, `enum` as its `allowedTokens`,
    /// `uifolder` as its `displayGroup` (`/` becoming `:`), `uiname` as its
    /// `displayName`, then `doc` as its documentation, which so wins over
    /// the same source's `helptext`. An empty attribute authors nothing.
    /// `enumvalues`, `uimin`, `uimax`, `uisoftmin`, `uisoftmax`, `uistep`,
    /// `unit` and `unittype` have no USD counterpart and stay untranslated.
    ///
    /// OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp`: `_SetUIAttributes`, from
    /// `_NodeGraphBuilder::_AddInputCommon`.
    fn input_ui(&self, prop: &mut PropertySpec, sources: &[&PortInput]) {
        for input in sources {
            if let Some(help) = non_empty(input.help_text.as_deref()) {
                prop.set_metadata(self.tokens.intern("documentation"), Value::string(help));
            }
            // `mx::fromValueString<mx::StringVec>`: the comma separated
            // names, each trimmed of spaces, empty pieces skipped.
            if let Some(names) = input.enum_names.as_deref() {
                let allowed: Vec<_> = names
                    .split(',')
                    .filter(|name| !name.is_empty())
                    .map(|name| self.tokens.intern(name.trim_matches(' ')))
                    .collect();
                if !allowed.is_empty() {
                    prop.set_metadata(self.tokens.intern("allowedTokens"), Value::from(allowed));
                }
            }
            if let Some(folder) = non_empty(input.ui_folder.as_deref()) {
                let group = folder.replace('/', ":");
                prop.set_metadata(self.tokens.intern("displayGroup"), Value::string(group));
            }
            if let Some(name) = non_empty(input.ui_name.as_deref()) {
                prop.set_metadata(self.tokens.intern("displayName"), Value::string(name));
            }
            self.property_documentation(prop, input.doc.as_deref());
        }
    }

    /// Authors a non-empty `doc` as a property's documentation, as
    /// OpenUSD's `_SetCoreUIAttributes` does for every input and output it
    /// translates (`pxr/usd/usdMtlx/reader.cpp`).
    fn property_documentation(&self, prop: &mut PropertySpec, doc: Option<&str>) {
        if let Some(doc) = non_empty(doc) {
            prop.set_metadata(self.tokens.intern("documentation"), Value::string(doc));
        }
    }

    /// Authors a non-empty `doc` as a prim's documentation
    /// (`_SetCoreUIAttributes`).
    fn prim_documentation(&self, spec: &mut PrimSpec, doc: Option<&str>) {
        if let Some(doc) = non_empty(doc) {
            spec.set_field(self.tokens.intern("documentation"), Value::string(doc));
        }
    }

    fn build_nodegraph_output_spec(
        &mut self,
        output: &PortOutput,
        ng_path: PathId,
        iface_types: &HashMap<String, MtlxType>,
        internal_paths: &HashMap<String, PathId>,
        internal_outputs: &HashMap<String, NodeOutputs>,
        ng_name: &str,
    ) -> Result<PropertySpec, MtlxError> {
        let ctx_label = format!("{ng_name}.{}", output.name);
        let type_str = output.type_name.as_deref().unwrap_or("float");
        let mtlx_ty = MtlxType::parse(type_str);
        let prop_ty = mtlx_ty
            .usd_property_type()
            .unwrap_or_else(|| PropertyType::parse("token").expect("token type"));
        let mut prop = PropertySpec::typed_attribute(prop_ty);

        let has_connection = output.node_name.is_some()
            || output.node_graph.is_some()
            || output.interface_name.is_some();

        if has_connection {
            if let Some((mut target, src_ty)) = self.resolve_connection_target(
                output.node_name.as_deref(),
                output.node_graph.as_deref(),
                output.interface_name.as_deref(),
                output.output.as_deref(),
                Some(ng_path),
                iface_types,
                internal_paths,
                internal_outputs,
                &ctx_label,
            )? {
                if let Some(channels) = output.channels.as_deref().filter(|c| !c.is_empty()) {
                    let swiz_name = self.next_swizzle_name(&output.name, channels);
                    target = swizzle::synthesize_channel_swizzle(
                        &mut self.layer,
                        self.tokens,
                        self.paths,
                        ng_path,
                        &swiz_name,
                        target,
                        &src_ty,
                        &mtlx_ty,
                        channels,
                    );
                }
                prop = prop.with_targets(ListOp::prepended(vec![target]));
            }
        } else if let Some(raw_value) = &output.value
            && !mtlx_ty.is_shader_or_closure()
            && !matches!(mtlx_ty, MtlxType::Custom(_) | MtlxType::MultiOutput)
        {
            let val = parse_mtlx_value(
                &mtlx_ty,
                raw_value,
                None,
                self.options.max_array_len,
                self.tokens,
            )
            .map_err(|e| e.at_element(&ctx_label))?;
            prop = prop.with_default(val);
        }
        self.property_documentation(&mut prop, output.doc.as_deref());

        Ok(prop)
    }

    fn resolve_connection_target(
        &mut self,
        node_name: Option<&str>,
        node_graph: Option<&str>,
        interface_name: Option<&str>,
        output: Option<&str>,
        enclosing_nodegraph: Option<PathId>,
        iface_types: &HashMap<String, MtlxType>,
        sibling_paths: &HashMap<String, PathId>,
        sibling_outputs: &HashMap<String, NodeOutputs>,
        ctx_label: &str,
    ) -> Result<Option<(TargetPath, MtlxType)>, MtlxError> {
        if let Some(iface) = interface_name {
            let Some(ng_path) = enclosing_nodegraph else {
                return self
                    .handle_bad_connection(
                        ctx_label,
                        format!("`interfacename=\"{iface}\"` used outside of a `<nodegraph>`"),
                    )
                    .map(|_| None);
            };
            let attr_name = format!("inputs:{}", sanitize_usd_property_name(iface));
            let src_ty = iface_types.get(iface).cloned().unwrap_or(MtlxType::Float);
            return Ok(Some((
                TargetPath::Property(PropertyPath::new(ng_path, self.tokens.intern(&attr_name))),
                src_ty,
            )));
        }

        if let Some(ng_name) = node_graph {
            let Some(&ng_path) = self.nodegraph_paths.get(ng_name) else {
                return self
                    .handle_bad_connection(
                        ctx_label,
                        format!("unresolved `nodegraph=\"{ng_name}\"`"),
                    )
                    .map(|_| None);
            };
            let Some((usd_out, src_ty)) =
                connection_output(self.nodegraph_outputs.get(ng_name), output, || {
                    (
                        format!(
                            "outputs:{}",
                            sanitize_usd_property_name(output.unwrap_or("out"))
                        ),
                        MtlxType::Float,
                    )
                })
            else {
                return self.missing_outputs(ctx_label, ng_name, output);
            };
            return Ok(Some((
                TargetPath::Property(PropertyPath::new(ng_path, self.tokens.intern(&usd_out))),
                src_ty,
            )));
        }

        if let Some(target_node) = node_name {
            if let Some(&sib_path) = sibling_paths.get(target_node) {
                let Some((usd_out, src_ty)) =
                    connection_output(sibling_outputs.get(target_node), output, || {
                        (
                            format!(
                                "outputs:{}",
                                sanitize_usd_property_name(output.unwrap_or("out"))
                            ),
                            MtlxType::Float,
                        )
                    })
                else {
                    return self.missing_outputs(ctx_label, target_node, output);
                };
                return Ok(Some((
                    TargetPath::Property(PropertyPath::new(sib_path, self.tokens.intern(&usd_out))),
                    src_ty,
                )));
            }
            if let Some(&gl_path) = self.graphless_paths.get(target_node) {
                let Some((usd_out, src_ty)) =
                    connection_output(self.graphless_outputs.get(target_node), output, || {
                        (String::from("outputs:out"), MtlxType::Float)
                    })
                else {
                    return self.missing_outputs(ctx_label, target_node, output);
                };
                return Ok(Some((
                    TargetPath::Property(PropertyPath::new(gl_path, self.tokens.intern(&usd_out))),
                    src_ty,
                )));
            }
            if let Some(&top_path) = self.shader_impl_paths.get(target_node) {
                let Some((usd_out, src_ty)) =
                    connection_output(self.shader_outputs.get(target_node), output, || {
                        (
                            format!(
                                "outputs:{}",
                                sanitize_usd_property_name(output.unwrap_or("out"))
                            ),
                            MtlxType::Float,
                        )
                    })
                else {
                    return self.missing_outputs(ctx_label, target_node, output);
                };
                return Ok(Some((
                    TargetPath::Property(PropertyPath::new(top_path, self.tokens.intern(&usd_out))),
                    src_ty,
                )));
            }
            return self
                .handle_bad_connection(
                    ctx_label,
                    format!("unresolved `nodename=\"{target_node}\"`"),
                )
                .map(|_| None);
        }

        Ok(None)
    }

    /// A connection to an output `target` does not have: none of that
    /// name, or none at all because no `<nodedef>` matches it; OpenUSD
    /// warns that the output is missing and leaves the input unconnected
    /// (`_ConnectPorts`).
    fn missing_outputs(
        &mut self,
        ctx_label: &str,
        target: &str,
        requested: Option<&str>,
    ) -> Result<Option<(TargetPath, MtlxType)>, MtlxError> {
        let message = match requested {
            Some(name) => format!("`{target}` has no output `{name}`"),
            None => format!("`{target}` has no outputs: no `<nodedef>` matches it"),
        };
        self.handle_bad_connection(ctx_label, message).map(|_| None)
    }

    fn handle_bad_connection(
        &mut self,
        ctx_label: &str,
        message: String,
    ) -> Result<Option<TargetPath>, MtlxError> {
        if self.options.strict {
            return Err(
                MtlxError::new(MtlxErrorKind::InvalidConnection, message).at_element(ctx_label)
            );
        }
        self.diagnostics.push(MtlxDiagnostic::warning(
            Some(ctx_label.to_string()),
            message,
        ));
        Ok(None)
    }

    fn emit_variant_sets(&mut self, root_path: PathId) -> Result<(), MtlxError> {
        let mut set_names = Vec::with_capacity(self.doc.variant_sets.len());
        let mut authored_sets = Vec::with_capacity(self.doc.variant_sets.len());
        let empty = HashMap::new();

        for vs in &self.doc.variant_sets {
            let set_tok = self.tokens.intern(sanitize_usd_identifier(&vs.name));
            set_names.push(set_tok);

            let mut variant_entries = Vec::with_capacity(vs.variants.len());
            for variant in &vs.variants {
                let var_tok = self.tokens.intern(sanitize_usd_identifier(&variant.name));
                let mut vspec = layerstack::VariantSpec::default();
                for input in &variant.inputs {
                    let prop_name = format!("inputs:{}", sanitize_usd_property_name(&input.name));
                    let prop = self.build_input_spec(
                        input,
                        None,
                        None,
                        &empty,
                        &HashMap::new(),
                        &HashMap::new(),
                        &format!("{}:{}", vs.name, variant.name),
                    )?;
                    vspec.properties.push(PropertyEntry {
                        name: self.tokens.intern(&prop_name),
                        spec: Arc::new(prop),
                    });
                }
                variant_entries.push((var_tok, vspec));
            }
            authored_sets.push((set_tok, variant_entries));
        }

        if let Some(root_prim) = self.layer.prim_mut(root_path) {
            let rare = root_prim.rare_mut();
            rare.variant_set_names = ListOp::prepended(set_names).into();
            for (set_tok, entries) in authored_sets {
                let set_spec = rare.variant_sets.get_or_insert_default(set_tok);
                for (var_tok, vspec) in entries {
                    set_spec.variants.insert(var_tok, vspec);
                }
            }
        }

        Ok(())
    }
}

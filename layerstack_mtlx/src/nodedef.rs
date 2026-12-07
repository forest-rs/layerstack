// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `MaterialX` `<nodedef>` index, inheritance resolution, and `info:id` /
//! output-port name resolution.
//!
//! Reference: `MaterialX` Specification v1.39 (`NodeDef` Elements) and OpenUSD
//! `usdMtlx` (`pxr/usd/usdMtlx/reader.cpp`, `_Context::_AddShaderOutput`).

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use hashbrown::{HashMap, HashSet};

use crate::{
    error::{MtlxError, MtlxErrorKind},
    model::{MtlxDocument, NodeDef, PortInput, PortOutput, ShaderNode},
    types::MtlxType,
};

/// Resolved `NodeDef` interface after expanding `inherit="..."` chains.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedNodeDef {
    /// Node category (for example `"standard_surface"`).
    pub(crate) node: Option<String>,
    /// Resolved input ports by name.
    pub(crate) inputs: Vec<PortInput>,
    /// Resolved output ports by name.
    pub(crate) outputs: Vec<PortOutput>,
}

impl ResolvedNodeDef {
    /// Finds a declared input port by name.
    #[must_use]
    pub(crate) fn input(&self, name: &str) -> Option<&PortInput> {
        self.inputs.iter().find(|p| p.name == name)
    }

    /// Finds a declared output port by name.
    #[must_use]
    pub(crate) fn output(&self, name: &str) -> Option<&PortOutput> {
        self.outputs.iter().find(|p| p.name == name)
    }
}

/// Index of in-document `<nodedef>` elements for resolving `info:id` and
/// inherited port types/defaults.
#[derive(Clone, Debug, Default)]
pub(crate) struct NodeDefIndex {
    by_name: HashMap<String, ResolvedNodeDef>,
    by_category: HashMap<String, Vec<String>>,
}

impl NodeDefIndex {
    /// Builds an index from all `<nodedef>` elements in `doc`, resolving
    /// `inherit="..."` chains and rejecting cycles.
    pub(crate) fn build(doc: &MtlxDocument) -> Result<Self, MtlxError> {
        let mut raw: HashMap<&str, &NodeDef> = HashMap::new();
        for def in &doc.node_defs {
            raw.insert(def.name.as_str(), def);
        }

        let mut index = Self::default();
        let mut visiting = HashSet::new();

        for def in &doc.node_defs {
            if !index.by_name.contains_key(def.name.as_str()) {
                resolve_one(def.name.as_str(), &raw, &mut visiting, &mut index)?;
            }
        }

        Ok(index)
    }

    /// Resolves the `NodeDef` and canonical USD `info:id` for `node`.
    #[must_use]
    pub(crate) fn resolve_shader_id(
        &self,
        node: &ShaderNode,
    ) -> (String, Option<&ResolvedNodeDef>) {
        // 1. Explicit `nodedef="..."` attribute wins.
        if let Some(explicit) = &node.node_def {
            return (explicit.clone(), self.by_name.get(explicit.as_str()));
        }

        // 2. In-document `<nodedef node="<category>">` matching output type.
        if let Some(candidates) = self.by_category.get(node.category.as_str()) {
            let wanted_type = node.type_name.as_deref();
            if let Some(matched) = candidates.iter().find_map(|name| {
                let def = self.by_name.get(name.as_str())?;
                if matches_node_type(def, wanted_type) {
                    Some((name.clone(), Some(def)))
                } else {
                    None
                }
            }) {
                return matched;
            }
            if candidates.len() == 1 {
                let name = &candidates[0];
                return (name.clone(), self.by_name.get(name.as_str()));
            }
        }

        // 3. Built-in MaterialX 1.39 standard NodeDef naming convention.
        let id = infer_standard_nodedef_id(node);
        let resolved = self.by_name.get(id.as_str());
        (id, resolved)
    }
}

fn resolve_one(
    name: &str,
    raw: &HashMap<&str, &NodeDef>,
    visiting: &mut HashSet<String>,
    index: &mut NodeDefIndex,
) -> Result<(), MtlxError> {
    if index.by_name.contains_key(name) {
        return Ok(());
    }
    if !visiting.insert(name.to_string()) {
        return Err(MtlxError::new(
            MtlxErrorKind::CyclicReference,
            format!("cyclic `<nodedef>` inheritance involving `{name}`"),
        )
        .at_element(name));
    }

    let Some(&def) = raw.get(name) else {
        visiting.remove(name);
        return Ok(());
    };

    let mut inputs: Vec<PortInput> = Vec::new();
    let mut outputs: Vec<PortOutput> = Vec::new();
    let mut node_cat = def.node.clone();

    if let Some(parent_name) = &def.inherit {
        resolve_one(parent_name.as_str(), raw, visiting, index)?;
        if let Some(parent) = index.by_name.get(parent_name.as_str()) {
            inputs = parent.inputs.clone();
            outputs = parent.outputs.clone();
            if node_cat.is_none() {
                node_cat = parent.node.clone();
            }
        }
    }

    for input in &def.inputs {
        if let Some(existing) = inputs.iter_mut().find(|p| p.name == input.name) {
            merge_input_override(existing, input);
        } else {
            inputs.push(input.clone());
        }
    }

    for output in &def.outputs {
        if let Some(existing) = outputs.iter_mut().find(|p| p.name == output.name) {
            merge_output_override(existing, output);
        } else {
            outputs.push(output.clone());
        }
    }

    // Legacy MaterialX shorthand: `<nodedef name="ND_foo" type="float" />`
    // implies a single `<output name="out" type="float" />`.
    if outputs.is_empty()
        && let Some(ty) = &def.type_name
        && ty != "multioutput"
    {
        outputs.push(PortOutput {
            name: String::from("out"),
            type_name: Some(ty.clone()),
            ..PortOutput::default()
        });
    }

    let resolved = ResolvedNodeDef {
        node: node_cat.clone(),
        inputs,
        outputs,
    };
    if let Some(cat) = node_cat {
        index
            .by_category
            .entry(cat)
            .or_default()
            .push(def.name.clone());
    }
    index.by_name.insert(def.name.clone(), resolved);
    visiting.remove(name);
    Ok(())
}

fn merge_input_override(base: &mut PortInput, child: &PortInput) {
    if child.type_name.is_some() {
        base.type_name = child.type_name.clone();
    }
    if child.value.is_some() {
        base.value = child.value.clone();
    }
    if child.default_geom_prop.is_some() {
        base.default_geom_prop = child.default_geom_prop.clone();
    }
    if child.color_space.is_some() {
        base.color_space = child.color_space.clone();
    }
    if child.explicit_color_space.is_some() {
        base.explicit_color_space = child.explicit_color_space.clone();
    }
    if child.uniform {
        base.uniform = true;
    }
    if child.doc.is_some() {
        base.doc = child.doc.clone();
    }
}

fn merge_output_override(base: &mut PortOutput, child: &PortOutput) {
    if child.type_name.is_some() {
        base.type_name = child.type_name.clone();
    }
    if child.value.is_some() {
        base.value = child.value.clone();
    }
    if child.default.is_some() {
        base.default = child.default.clone();
    }
    if child.default_input.is_some() {
        base.default_input = child.default_input.clone();
    }
}

fn matches_node_type(def: &ResolvedNodeDef, wanted_type: Option<&str>) -> bool {
    let Some(wanted) = wanted_type else {
        return true;
    };
    if wanted == "multioutput" {
        return def.outputs.len() > 1;
    }
    def.outputs.len() == 1 && def.outputs[0].type_name.as_deref() == Some(wanted)
}

/// Infers the standard `MaterialX` `ND_*` identifier for a node when no
/// explicit `nodedef` or in-document `<nodedef>` matched.
///
/// Follows the `MaterialX` 1.39 standard library naming convention
/// (`ND_<category>_<type>`, plus special cases such as `normalmap`,
/// `convert_<in>_<out>`, and scalar-vector overloads like `multiply_color3FA`).
#[must_use]
pub(crate) fn infer_standard_nodedef_id(node: &ShaderNode) -> String {
    let cat = node.category.as_str();
    if cat.starts_with("ND_") {
        return cat.to_string();
    }

    let out_ty = node.type_name.as_deref().unwrap_or("");

    // Well-known MaterialX standard library exceptions where the NodeDef name
    // omits or alters the type suffix.
    match (cat, out_ty) {
        ("normalmap", "") | ("normalmap", "vector3") => return String::from("ND_normalmap"),
        ("UsdPreviewSurface", "") | ("UsdPreviewSurface", "surfaceshader") => {
            return String::from("ND_UsdPreviewSurface_surfaceshader");
        }
        ("standard_surface", "") | ("standard_surface", "surfaceshader") => {
            return String::from("ND_standard_surface_surfaceshader");
        }
        ("open_pbr_surface", "") | ("open_pbr_surface", "surfaceshader") => {
            return String::from("ND_open_pbr_surface_surfaceshader");
        }
        ("gltf_pbr", "") | ("gltf_pbr", "surfaceshader") => {
            return String::from("ND_gltf_pbr_surfaceshader");
        }
        ("convert", out) if !out.is_empty() => {
            if let Some(in_ty) = node
                .inputs
                .iter()
                .find(|i| i.name == "in")
                .and_then(|i| i.type_name.as_deref())
            {
                return format!("ND_convert_{in_ty}_{out}");
            }
        }
        (
            "multiply" | "add" | "subtract" | "divide",
            out @ ("color3" | "color4" | "vector2" | "vector3" | "vector4"),
        ) if node
            .inputs
            .iter()
            .any(|i| i.name == "in2" && i.type_name.as_deref() == Some("float")) =>
        {
            return format!("ND_{cat}_{out}FA");
        }
        _ => {}
    }

    if out_ty.is_empty() || out_ty == "multioutput" {
        format!("ND_{cat}")
    } else {
        format!("ND_{cat}_{out_ty}")
    }
}

/// Maps a shader node's `MaterialX` output port name to its USD attribute name.
///
/// Matches OpenUSD `usdMtlx` (`pxr/usd/usdMtlx/reader.cpp`,
/// `_Context::_AddShaderOutput`) and `layerstack_schemagen`:
/// a sole `surfaceshader` output named `"out"` becomes `"outputs:surface"`,
/// a sole `displacementshader` output named `"out"` becomes
/// `"outputs:displacement"`, and a sole `volumeshader` output named `"out"`
/// becomes `"outputs:volume"`. All other outputs keep `"outputs:<name>"`.
#[must_use]
pub(crate) fn usd_shader_output_name(
    port_name: &str,
    mtlx_type: &MtlxType,
    single_output: bool,
) -> String {
    if single_output && port_name == "out" {
        match mtlx_type {
            MtlxType::SurfaceShader => return String::from("outputs:surface"),
            MtlxType::DisplacementShader => return String::from("outputs:displacement"),
            MtlxType::VolumeShader => return String::from("outputs:volume"),
            _ => {}
        }
    }
    format!("outputs:{port_name}")
}

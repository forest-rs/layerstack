// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Deterministic, `no_std + alloc`, zero-`unsafe` `MaterialX` (`.mtlx`) XML
//! writer for [`layerstack::Layer`]s.
//!
//! Serializes USD `UsdShade` layers produced by [`crate::read_mtlx`] (as well
//! as hand-authored `UsdShade` material/shader layers following `usdMtlx`
//! conventions) back to canonical `MaterialX` 1.39 XML:
//!
//! - Layer color management (`colorManagementSystem`, `colorConfiguration`,
//!   `customLayerData.colorSpace`) → `<materialx cms="..." cmsconfig="..." colorspace="...">`.
//! - Authored `.mtlx` sublayers → `<xi:include href="..." />` with
//!   `xmlns:xi="http://www.w3.org/2001/XInclude"`.
//! - `NodeGraph` prims under `/MaterialX/NodeGraphs` → `<nodegraph>` with
//!   interface `<input>`s, internal shader nodes, and `<output>` elements (plus
//!   graphless top-level nodes when `/MaterialX/NodeGraphs` holds `Shader`
//!   prims directly).
//! - `Material` prims under `/MaterialX/Materials` and `Shader` prims under
//!   `/MaterialX/Shaders` → top-level shader nodes and `<surfacematerial>` /
//!   `<volumematerial>` elements, resolving promoted material interface inputs
//!   and `NodeGraph` connections back to `MaterialX` attributes.
//! - `/MaterialX/Collections` (`CollectionAPI:*`) → `<collection>` elements.
//! - `/MaterialX/Looks` (`MaterialBindingAPI`) → `<look>`, `<materialassign>`,
//!   and `<variantassign>` elements.
//!
//! Reference: `MaterialX` Specification v1.39 (Document Structure, Data Types,
//! Looks and Collections) and OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp`.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::Write as _;
use hashbrown::{HashMap, HashSet};
use layerstack::sort;
use layerstack_schemas::materialx::{standard_node_def, standard_node_defs};

use layerstack::{
    FieldValue, Layer, Path, PathId, PathInterner, PrimSpec, PropertyKind, PropertySpec,
    PropertyType, ReferenceTarget, TargetPath, TokenInterner, TypedArray, Value,
};

use crate::error::MtlxError;

/// Configuration for serializing a USD [`Layer`] to `MaterialX` XML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtlxWriteOptions {
    /// Fallback `MaterialX` version attribute when no `config:mtlx:version`
    /// attribute is authored in the layer (default: `"1.39"`).
    pub version: String,
    /// Optional explicit root prim name (for example `"MaterialX"`). When
    /// `None`, uses `layer.default_prim()` if set, otherwise `"MaterialX"`.
    pub root_prim_name: Option<String>,
    /// Number of spaces per indentation level (default: `2`).
    pub indent: usize,
}

impl Default for MtlxWriteOptions {
    fn default() -> Self {
        Self {
            version: String::from("1.39"),
            root_prim_name: None,
            indent: 2,
        }
    }
}

impl MtlxWriteOptions {
    /// Sets the fallback `MaterialX` version attribute.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// Sets an explicit root prim name to export from the layer.
    #[must_use]
    pub fn with_root_prim_name(mut self, name: impl Into<String>) -> Self {
        self.root_prim_name = Some(name.into());
        self
    }

    /// Sets spaces per indentation level.
    #[must_use]
    pub const fn with_indent(mut self, indent: usize) -> Self {
        self.indent = indent;
        self
    }
}

/// Serializes a USD [`Layer`] to a deterministic `MaterialX` XML string using
/// default [`MtlxWriteOptions`].
///
/// # Errors
///
/// Currently infallible for well-formed layers; returns [`MtlxError`] if an
/// unrecoverable serialization condition is encountered.
pub fn write_mtlx(
    layer: &Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
) -> Result<String, MtlxError> {
    write_mtlx_with_options(layer, tokens, paths, &MtlxWriteOptions::default())
}

/// Serializes a USD [`Layer`] to a deterministic `MaterialX` XML string with
/// explicit [`MtlxWriteOptions`].
///
/// # Errors
///
/// Currently infallible for well-formed layers; returns [`MtlxError`] if an
/// unrecoverable serialization condition is encountered.
pub fn write_mtlx_with_options(
    layer: &Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
    options: &MtlxWriteOptions,
) -> Result<String, MtlxError> {
    write_document(layer, tokens, paths, options, &[], &HashSet::new())
}

/// Writes `layer` as [`write_mtlx_with_options`] does, with `includes`
/// written as `<xi:include>`s ahead of the layer's own sublayers, and the
/// prims `omit` names left out with their descendants.
pub(crate) fn write_document(
    layer: &Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
    options: &MtlxWriteOptions,
    includes: &[&str],
    omit: &HashSet<PathId>,
) -> Result<String, MtlxError> {
    let mut writer = MtlxWriter {
        layer,
        tokens,
        paths,
        options,
        includes,
        omit,
        out: String::new(),
        emitted_shaders: HashSet::new(),
    };
    writer.write_document();
    Ok(writer.out)
}

struct MtlxWriter<'a> {
    layer: &'a Layer,
    tokens: &'a TokenInterner,
    paths: &'a PathInterner,
    options: &'a MtlxWriteOptions,
    /// `<xi:include>` hrefs written ahead of the layer's sublayers.
    includes: &'a [&'a str],
    /// Prims left out, with their descendants.
    omit: &'a HashSet<PathId>,
    out: String,
    emitted_shaders: HashSet<String>,
}

impl<'a> MtlxWriter<'a> {
    fn write_document(&mut self) {
        let root_path = self.find_root_path();
        let version = self.detect_version(root_path);

        // Collect `<xi:include>` targets from layer sublayers.
        let includes: Vec<&str> = self
            .includes
            .iter()
            .copied()
            .chain(
                self.layer
                    .sublayers()
                    .iter()
                    .filter_map(|sub| sub.asset_path.as_deref())
                    .filter(|href| !href.is_empty()),
            )
            .collect();

        let cms = self.layer_meta_string("colorManagementSystem");
        let cms_config = self.layer_meta_string("colorConfiguration");
        let color_space = self.layer_custom_color_space();

        self.out.push_str("<?xml version=\"1.0\"?>\n");
        self.out.push_str("<materialx version=\"");
        push_xml_escaped(&mut self.out, &version);
        self.out.push('"');
        if let Some(cms) = cms {
            self.push_attr("cms", &cms);
        }
        if let Some(cfg) = cms_config {
            self.push_attr("cmsconfig", &cfg);
        }
        if let Some(cs) = color_space {
            self.push_attr("colorspace", &cs);
        }
        if !includes.is_empty() {
            self.push_attr("xmlns:xi", "http://www.w3.org/2001/XInclude");
        }
        self.out.push_str(">\n");

        for href in includes {
            self.push_indent(1);
            self.out.push_str("<xi:include");
            self.push_attr("href", href);
            self.out.push_str(" />\n");
        }

        if let Some(root) = root_path {
            self.emit_nodegraphs_section(root);
            self.emit_materials_and_shaders_section(root);
            self.emit_collections_section(root);
            self.emit_looks_section(root);
        }

        self.out.push_str("</materialx>\n");
    }

    fn find_root_path(&self) -> Option<PathId> {
        if let Some(name) = &self.options.root_prim_name
            && let Some(id) = self.lookup_root_prim(name)
        {
            return Some(id);
        }
        if let Some(def_tok) = self.layer.default_prim() {
            let name = self.tokens.resolve(def_tok);
            if let Some(id) = self.lookup_root_prim(name) {
                return Some(id);
            }
        }
        self.lookup_root_prim("MaterialX")
    }

    fn lookup_root_prim(&self, name: &str) -> Option<PathId> {
        let tok = self.tokens.lookup(name)?;
        let path = Path::root().join(&[tok]);
        let id = self.paths.lookup(&path)?;
        self.layer.prim(id).map(|_| id)
    }

    fn lookup_child(&self, parent: PathId, name: &str) -> Option<PathId> {
        let tok = self.tokens.lookup(name)?;
        let parent_path = self.paths.resolve(parent);
        let child_path = parent_path.join(&[tok]);
        let id = self.paths.lookup(&child_path)?;
        self.layer.prim(id).map(|_| id)
    }

    fn child_prims(&self, parent: PathId) -> Vec<(String, PathId)> {
        let Some(spec) = self.layer.prim(parent) else {
            return Vec::new();
        };
        let parent_path = self.paths.resolve(parent);
        let mut out = Vec::with_capacity(spec.authored_children.len());
        let mut seen = HashSet::new();
        for &tok in &spec.authored_children {
            let child_path = parent_path.join(&[tok]);
            if let Some(id) = self.paths.lookup(&child_path)
                && self.layer.prim(id).is_some()
                && !self.omit.contains(&id)
                && seen.insert(id)
            {
                out.push((self.tokens.resolve(tok).to_string(), id));
            }
        }
        out
    }

    fn detect_version(&self, root: Option<PathId>) -> String {
        if let Some(root) = root
            && let Some(mats) = self.lookup_child(root, "Materials")
        {
            for (_, mat_id) in self.child_prims(mats) {
                if let Some(spec) = self.layer.prim(mat_id)
                    && let Some(prop) = self.find_property(spec, "config:mtlx:version")
                    && let Some(Value::String(v)) = prop.default.as_ref()
                    && !v.is_empty()
                {
                    return v.to_string();
                }
            }
        }
        self.options.version.clone()
    }

    fn layer_meta_string(&self, key: &str) -> Option<String> {
        let tok = self.tokens.lookup(key)?;
        let fv = self.layer.metadata(tok)?;
        self.field_value_to_string(fv)
    }

    fn layer_custom_color_space(&self) -> Option<String> {
        let tok = self.tokens.lookup("customLayerData")?;
        let FieldValue::Value(Value::Dictionary(entries)) = self.layer.metadata(tok)? else {
            return None;
        };
        for (k, v) in entries {
            if k.as_ref() == "colorSpace" {
                return self.field_value_to_string(v);
            }
        }
        None
    }

    fn field_value_to_string(&self, fv: &FieldValue) -> Option<String> {
        let FieldValue::Value(val) = fv else {
            return None;
        };
        match val {
            Value::String(s) | Value::Asset(s) => Some(s.to_string()),
            Value::Token(t) => Some(self.tokens.resolve(*t).to_string()),
            _ => None,
        }
    }

    fn path_name(&self, id: PathId) -> Option<&str> {
        self.paths
            .resolve(id)
            .segments()
            .last()
            .map(|&tok| self.tokens.resolve(tok))
    }

    fn prim_field_string(&self, spec: &PrimSpec, key: &str) -> Option<String> {
        let tok = self.tokens.lookup(key)?;
        spec.fields
            .iter()
            .find(|f| f.name == tok)
            .and_then(|f| self.field_value_to_string(&f.value))
    }

    fn prop_meta_string(&self, prop: &PropertySpec, key: &str) -> Option<String> {
        let tok = self.tokens.lookup(key)?;
        prop.metadata(tok)
            .and_then(|fv| self.field_value_to_string(fv))
    }

    fn find_property<'b>(&self, spec: &'b PrimSpec, name: &str) -> Option<&'b PropertySpec> {
        let tok = self.tokens.lookup(name)?;
        spec.properties
            .iter()
            .find(|p| p.name == tok)
            .map(|p| p.spec.as_ref())
    }

    fn prim_type_str(&self, spec: &PrimSpec) -> Option<&str> {
        spec.type_name.map(|t| self.tokens.resolve(t))
    }

    fn shader_info_id(&self, spec: &PrimSpec) -> Option<String> {
        let prop = self.find_property(spec, "info:id")?;
        match prop.default.as_ref()? {
            Value::Token(t) => Some(self.tokens.resolve(*t).to_string()),
            Value::String(s) => Some(s.to_string()),
            _ => None,
        }
    }

    /// Resolves the first internal reference target path on a prim, if any.
    fn first_internal_ref(&self, spec: &PrimSpec) -> Option<PathId> {
        for r in spec
            .references
            .explicit
            .iter()
            .flatten()
            .chain(spec.references.prepend.iter())
            .chain(spec.references.append.iter())
            .chain(spec.references.add.iter())
        {
            if let ReferenceTarget::Prim(target) = r.target
                && self.layer.prim(target).is_some()
            {
                return Some(target);
            }
        }
        None
    }

    /// Returns all authored connection/target paths on a property in order.
    fn prop_targets(prop: &PropertySpec) -> Vec<TargetPath> {
        let Some(list_op) = prop.targets.as_deref() else {
            return Vec::new();
        };
        list_op
            .explicit
            .iter()
            .flatten()
            .chain(list_op.prepend.iter())
            .chain(list_op.append.iter())
            .chain(list_op.add.iter())
            .cloned()
            .collect()
    }

    // ── NodeGraphs ──────────────────────────────────────────────────────────

    fn emit_nodegraphs_section(&mut self, root: PathId) {
        let Some(ng_scope) = self.lookup_child(root, "NodeGraphs") else {
            return;
        };
        let children = self.child_prims(ng_scope);
        for (name, child_id) in children {
            let Some(spec) = self.layer.prim(child_id) else {
                continue;
            };
            match self.prim_type_str(spec) {
                Some("Shader") => {
                    // Graphless top-level node emitted directly under `<materialx>`.
                    self.emit_shader_node(1, &name, child_id, None, None, Some(ng_scope));
                    self.emitted_shaders.insert(name);
                }
                _ => {
                    self.emit_nodegraph(&name, child_id);
                }
            }
        }
    }

    fn emit_nodegraph(&mut self, ng_name: &str, ng_id: PathId) {
        let Some(ng_spec) = self.layer.prim(ng_id) else {
            return;
        };

        self.push_indent(1);
        self.out.push_str("<nodegraph");
        self.push_attr("name", ng_name);
        if let Some(doc) = self.prim_field_string(ng_spec, "documentation") {
            self.push_attr("doc", &doc);
        }
        self.out.push_str(">\n");

        // 1. Interface inputs.
        for entry in &ng_spec.properties {
            let prop_name = self.tokens.resolve(entry.name);
            let Some(input_name) = prop_name.strip_prefix("inputs:") else {
                continue;
            };
            self.emit_input_element(2, input_name, &entry.spec, ng_id, None, None);
        }

        // 2. Internal shader nodes.
        for (child_name, child_id) in self.child_prims(ng_id) {
            self.emit_shader_node(2, &child_name, child_id, None, None, Some(ng_id));
        }

        // 3. Outputs.
        for entry in &ng_spec.properties {
            let prop_name = self.tokens.resolve(entry.name);
            let Some(out_name) = prop_name.strip_prefix("outputs:") else {
                continue;
            };
            self.emit_output_element(2, out_name, &entry.spec, ng_id);
        }

        self.push_indent(1);
        self.out.push_str("</nodegraph>\n");
    }

    // ── Materials & Shaders ─────────────────────────────────────────────────

    fn emit_materials_and_shaders_section(&mut self, root: PathId) {
        let shaders_scope = self.lookup_child(root, "Shaders");
        let materials_scope = self.lookup_child(root, "Materials");

        let mut referenced_shader_defs: HashSet<PathId> = HashSet::new();

        if let Some(mat_scope) = materials_scope {
            for (mat_name, mat_id) in self.child_prims(mat_scope) {
                self.emit_material(&mat_name, mat_id, &mut referenced_shader_defs);
            }
        }

        // Emit any standalone shaders under `/MaterialX/Shaders` that were not
        // already emitted via a material.
        if let Some(sh_scope) = shaders_scope {
            for (sh_name, sh_id) in self.child_prims(sh_scope) {
                if referenced_shader_defs.contains(&sh_id)
                    || self.emitted_shaders.contains(&sh_name)
                {
                    continue;
                }
                self.emit_shader_node(1, &sh_name, sh_id, None, None, None);
                self.emitted_shaders.insert(sh_name);
            }
        }
    }

    fn emit_material(
        &mut self,
        mat_name: &str,
        mat_id: PathId,
        referenced_shader_defs: &mut HashSet<PathId>,
    ) {
        let Some(mat_spec) = self.layer.prim(mat_id) else {
            return;
        };

        // Collect shader outputs connected from this Material:
        // `(mtlx_input_name, mtlx_type_name, target_prim_id)`.
        let mut shader_ports: Vec<(&'static str, &'static str, PathId)> = Vec::new();
        let port_specs = [
            ("outputs:mtlx:surface", "surfaceshader", "surfaceshader"),
            ("outputs:surface", "surfaceshader", "surfaceshader"),
            (
                "outputs:mtlx:displacement",
                "displacementshader",
                "displacementshader",
            ),
            (
                "outputs:displacement",
                "displacementshader",
                "displacementshader",
            ),
            ("outputs:mtlx:volume", "volumeshader", "volumeshader"),
            ("outputs:volume", "volumeshader", "volumeshader"),
        ];

        for (usd_out, mtlx_in, mtlx_ty) in port_specs {
            if shader_ports.iter().any(|(n, _, _)| *n == mtlx_in) {
                continue;
            }
            if let Some(prop) = self.find_property(mat_spec, usd_out) {
                for target in Self::prop_targets(prop) {
                    let target_prim = match target {
                        TargetPath::Property(pp) => pp.prim_path(),
                        TargetPath::Prim(p) => p,
                    };
                    if self.layer.prim(target_prim).is_some() {
                        shader_ports.push((mtlx_in, mtlx_ty, target_prim));
                        break;
                    }
                }
            }
        }

        // Emit each connected shader prim first, assigning unique top-level
        // names when multiple materials instantiate the same shader definition.
        let mut material_inputs: Vec<(&'static str, &'static str, String)> = Vec::new();
        for (mtlx_in, mtlx_ty, sh_prim_id) in shader_ports {
            let raw_sh_name = self.path_name(sh_prim_id).unwrap_or("shader").to_string();

            let base_def = self
                .layer
                .prim(sh_prim_id)
                .and_then(|spec| self.first_internal_ref(spec));
            if let Some(def_id) = base_def {
                referenced_shader_defs.insert(def_id);
            }

            let emitted_name = if self.emitted_shaders.contains(&raw_sh_name) {
                let candidate = format!("{mat_name}_{raw_sh_name}");
                let mut unique = candidate.clone();
                let mut counter = 2_usize;
                while self.emitted_shaders.contains(&unique) {
                    unique = format!("{candidate}_{counter}");
                    counter += 1;
                }
                unique
            } else {
                raw_sh_name
            };

            self.emit_shader_node(
                1,
                &emitted_name,
                sh_prim_id,
                base_def,
                Some(mat_id),
                Some(mat_id),
            );
            self.emitted_shaders.insert(emitted_name.clone());
            material_inputs.push((mtlx_in, mtlx_ty, emitted_name));
        }

        let is_volume_only = !material_inputs.is_empty()
            && material_inputs.iter().all(|(n, _, _)| *n == "volumeshader");
        let mat_tag = if is_volume_only {
            "volumematerial"
        } else {
            "surfacematerial"
        };

        self.push_indent(1);
        self.out.push('<');
        self.out.push_str(mat_tag);
        self.push_attr("name", mat_name);
        self.push_attr("type", "material");
        if let Some(doc) = self.prim_field_string(mat_spec, "documentation") {
            self.push_attr("doc", &doc);
        }
        if material_inputs.is_empty() {
            self.out.push_str(" />\n");
        } else {
            self.out.push_str(">\n");
            for (in_name, in_type, node_name) in material_inputs {
                self.push_indent(2);
                self.out.push_str("<input");
                self.push_attr("name", in_name);
                self.push_attr("type", in_type);
                self.push_attr("nodename", &node_name);
                self.out.push_str(" />\n");
            }
            self.push_indent(1);
            self.out.push_str("</");
            self.out.push_str(mat_tag);
            self.out.push_str(">\n");
        }
    }

    fn emit_shader_node(
        &mut self,
        depth: usize,
        node_name: &str,
        prim_id: PathId,
        base_def_id: Option<PathId>,
        owning_material: Option<PathId>,
        container_id: Option<PathId>,
    ) {
        let Some(prim_spec) = self.layer.prim(prim_id) else {
            return;
        };
        let base_spec = base_def_id.and_then(|id| self.layer.prim(id));

        let info_id = self
            .shader_info_id(prim_spec)
            .or_else(|| base_spec.and_then(|s| self.shader_info_id(s)))
            .unwrap_or_else(|| String::from("constant"));

        let (category, inferred_type, explicit_nodedef) = parse_shader_id(&info_id);
        let node_type = inferred_type.unwrap_or_else(|| {
            self.infer_shader_output_type(prim_spec, base_spec)
                .unwrap_or_else(|| String::from("float"))
        });

        // Merge `inputs:*` from base definition (weak) + instance spec (strong)
        // in deterministic order.
        let mut input_names: Vec<String> = Vec::new();
        let mut input_specs: HashMap<String, (&PropertySpec, Option<&PropertySpec>)> =
            HashMap::new();

        if let Some(base) = base_spec {
            for entry in &base.properties {
                let pname = self.tokens.resolve(entry.name);
                if let Some(in_name) = pname.strip_prefix("inputs:") {
                    let key = in_name.to_string();
                    if !input_specs.contains_key(&key) {
                        input_names.push(key.clone());
                    }
                    input_specs.insert(key, (entry.spec.as_ref(), None));
                }
            }
        }
        for entry in &prim_spec.properties {
            let pname = self.tokens.resolve(entry.name);
            if let Some(in_name) = pname.strip_prefix("inputs:") {
                let key = in_name.to_string();
                if let Some((base_p, _)) = input_specs.get(&key).copied() {
                    input_specs.insert(key, (entry.spec.as_ref(), Some(base_p)));
                } else {
                    input_names.push(key.clone());
                    input_specs.insert(key, (entry.spec.as_ref(), None));
                }
            }
        }

        let tag = sanitize_xml_tag(&category);
        let doc = self
            .prim_field_string(prim_spec, "documentation")
            .or_else(|| base_spec.and_then(|s| self.prim_field_string(s, "documentation")));

        self.push_indent(depth);
        self.out.push('<');
        self.out.push_str(&tag);
        self.push_attr("name", node_name);
        self.push_attr("type", &node_type);
        if let Some(nd) = explicit_nodedef.as_deref() {
            self.push_attr("nodedef", nd);
        }
        if let Some(doc) = doc.as_deref() {
            self.push_attr("doc", doc);
        }

        if input_names.is_empty() {
            self.out.push_str(" />\n");
            return;
        }
        self.out.push_str(">\n");

        let container = container_id.unwrap_or(prim_id);
        for in_name in input_names {
            let (strong, fallback) = input_specs[&in_name];
            self.emit_merged_input(
                depth + 1,
                &in_name,
                strong,
                fallback,
                container,
                owning_material,
            );
        }

        self.push_indent(depth);
        self.out.push_str("</");
        self.out.push_str(&tag);
        self.out.push_str(">\n");
    }

    fn infer_shader_output_type(
        &self,
        prim_spec: &PrimSpec,
        base_spec: Option<&PrimSpec>,
    ) -> Option<String> {
        let mut outputs: Vec<&PropertySpec> = Vec::new();
        for spec in core::iter::once(prim_spec).chain(base_spec) {
            for entry in &spec.properties {
                let pname = self.tokens.resolve(entry.name);
                if pname.starts_with("outputs:") {
                    outputs.push(&entry.spec);
                }
            }
        }
        if outputs.len() > 1 {
            return Some(String::from("multioutput"));
        }
        let first = outputs.first()?;
        let render_type = self.prop_meta_string(first, "renderType");
        Some(usd_type_to_mtlx(
            first.type_name.as_ref(),
            first.default.as_ref(),
            render_type.as_deref(),
        ))
    }

    fn emit_merged_input(
        &mut self,
        depth: usize,
        input_name: &str,
        strong: &PropertySpec,
        fallback: Option<&PropertySpec>,
        container_id: PathId,
        owning_material: Option<PathId>,
    ) {
        // If `strong` has a connection to the owning Material's promoted input
        // (`</MaterialX/Materials/M.inputs:foo>`), unwrap the Material's
        // authored value or connection so the emitted shader carries it directly.
        if let Some(mat_id) = owning_material
            && let Some(TargetPath::Property(pp)) = Self::prop_targets(strong).first()
            && pp.prim_path() == mat_id
            && let Some(mat_spec) = self.layer.prim(mat_id)
            && let Some(mat_prop) = self.find_property(mat_spec, self.tokens.resolve(pp.property()))
        {
            self.emit_input_element(
                depth,
                input_name,
                mat_prop,
                container_id,
                fallback,
                Some(mat_id),
            );
            return;
        }
        self.emit_input_element(
            depth,
            input_name,
            strong,
            container_id,
            fallback,
            owning_material,
        );
    }

    fn emit_input_element(
        &mut self,
        depth: usize,
        input_name: &str,
        prop: &PropertySpec,
        container_id: PathId,
        fallback: Option<&PropertySpec>,
        owning_material: Option<PathId>,
    ) {
        let prop_type = prop
            .type_name
            .as_ref()
            .or_else(|| fallback.and_then(|f| f.type_name.as_ref()));
        let default_val = prop
            .default
            .as_ref()
            .or_else(|| fallback.and_then(|f| f.default.as_ref()));
        let render_type = self
            .prop_meta_string(prop, "renderType")
            .or_else(|| fallback.and_then(|f| self.prop_meta_string(f, "renderType")));
        let color_space = self
            .prop_meta_string(prop, "colorSpace")
            .or_else(|| fallback.and_then(|f| self.prop_meta_string(f, "colorSpace")));
        let doc = self
            .prop_meta_string(prop, "documentation")
            .or_else(|| fallback.and_then(|f| self.prop_meta_string(f, "documentation")));

        let mtlx_type = usd_type_to_mtlx(prop_type, default_val, render_type.as_deref());

        let targets = Self::prop_targets(prop);
        let fallback_targets = fallback.map(Self::prop_targets).unwrap_or_default();
        let target = targets.first().or_else(|| fallback_targets.first());

        self.push_indent(depth);
        self.out.push_str("<input");
        self.push_attr("name", input_name);
        self.push_attr("type", &mtlx_type);

        if let Some(target) = target {
            self.emit_connection_attrs(target, container_id, owning_material);
        } else if let Some(val) = default_val
            && let Some(formatted) = format_mtlx_value(val, self.tokens)
        {
            self.push_attr("value", &formatted);
        }

        if let Some(cs) = color_space.as_deref() {
            self.push_attr("colorspace", cs);
        }
        if let Some(doc) = doc.as_deref() {
            self.push_attr("doc", doc);
        }
        self.out.push_str(" />\n");
    }

    fn emit_output_element(
        &mut self,
        depth: usize,
        out_name: &str,
        prop: &PropertySpec,
        ng_id: PathId,
    ) {
        let render_type = self.prop_meta_string(prop, "renderType");
        let color_space = self.prop_meta_string(prop, "colorSpace");
        let mtlx_type = usd_type_to_mtlx(
            prop.type_name.as_ref(),
            prop.default.as_ref(),
            render_type.as_deref(),
        );
        let targets = Self::prop_targets(prop);

        self.push_indent(depth);
        self.out.push_str("<output");
        self.push_attr("name", out_name);
        self.push_attr("type", &mtlx_type);

        if let Some(target) = targets.first() {
            self.emit_connection_attrs(target, ng_id, None);
        } else if let Some(val) = prop.default.as_ref()
            && let Some(formatted) = format_mtlx_value(val, self.tokens)
        {
            self.push_attr("value", &formatted);
        }

        if let Some(cs) = color_space.as_deref() {
            self.push_attr("colorspace", cs);
        }
        self.out.push_str(" />\n");
    }

    fn emit_connection_attrs(
        &mut self,
        target: &TargetPath,
        container_id: PathId,
        owning_material: Option<PathId>,
    ) {
        let TargetPath::Property(pp) = target else {
            return;
        };
        let target_prim = pp.prim_path();
        let prop_name = self.tokens.resolve(pp.property());

        // Connection to parent NodeGraph interface input (`inputs:<iface>`).
        if target_prim == container_id
            && let Some(iface) = prop_name.strip_prefix("inputs:")
        {
            self.push_attr("interfacename", iface);
            return;
        }

        let out_port = prop_name.strip_prefix("outputs:").unwrap_or(prop_name);

        // Determine whether the target prim is a `NodeGraph` (or a material-scoped
        // internal reference to a `NodeGraph`) vs. a sibling/top-level `Shader`.
        let target_spec = self.layer.prim(target_prim);
        let ref_target = target_spec.and_then(|s| self.first_internal_ref(s));
        let effective_prim = ref_target.unwrap_or(target_prim);
        let effective_spec = self.layer.prim(effective_prim);

        let is_nodegraph = effective_spec
            .and_then(|s| self.prim_type_str(s))
            .is_some_and(|t| t == "NodeGraph")
            || (ref_target.is_some()
                && owning_material.is_some()
                && self.is_under_nodegraphs(effective_prim));

        let target_name = self.path_name(effective_prim).unwrap_or("node").to_string();

        if is_nodegraph {
            self.push_attr("nodegraph", &target_name);
            self.push_attr("output", out_port);
        } else {
            self.push_attr("nodename", &target_name);
            if out_port != "out" {
                self.push_attr("output", out_port);
            }
        }
    }

    fn is_under_nodegraphs(&self, path_id: PathId) -> bool {
        self.paths
            .parent(path_id)
            .and_then(|parent| self.path_name(parent))
            .is_some_and(|name| name == "NodeGraphs")
    }

    // ── Collections & Looks ─────────────────────────────────────────────────

    fn emit_collections_section(&mut self, root: PathId) {
        let Some(coll_id) = self.lookup_child(root, "Collections") else {
            return;
        };
        let Some(coll_spec) = self.layer.prim(coll_id) else {
            return;
        };
        let coll_prefix = format!("{}/", self.paths.resolve(coll_id).display(self.tokens));

        // Discover collection names in authored property order.
        let mut names: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for entry in &coll_spec.properties {
            let pname = self.tokens.resolve(entry.name);
            if let Some(rest) = pname.strip_prefix("collection:")
                && let Some((cname, _)) = rest.split_once(':')
                && seen.insert(cname.to_string())
            {
                names.push(cname.to_string());
            }
        }

        for cname in names {
            let inc_prop = self.find_property(coll_spec, &format!("collection:{cname}:includes"));
            let exc_prop = self.find_property(coll_spec, &format!("collection:{cname}:excludes"));

            let mut inc_geoms: Vec<String> = Vec::new();
            let mut inc_colls: Vec<String> = Vec::new();
            if let Some(inc) = inc_prop {
                for target in Self::prop_targets(inc) {
                    match target {
                        TargetPath::Property(pp) => {
                            let prop_name = self.tokens.resolve(pp.property());
                            if let Some(other) = prop_name.strip_prefix("collection:") {
                                inc_colls.push(other.to_string());
                            }
                        }
                        TargetPath::Prim(pid) => {
                            let full = self.paths.resolve(pid).display(self.tokens).to_string();
                            let geom = full.strip_prefix(&coll_prefix).map_or(full.as_str(), |s| s);
                            inc_geoms.push(format!("/{geom}"));
                        }
                    }
                }
            }

            let mut exc_geoms: Vec<String> = Vec::new();
            if let Some(exc) = exc_prop {
                for target in Self::prop_targets(exc) {
                    if let TargetPath::Prim(pid) = target {
                        let full = self.paths.resolve(pid).display(self.tokens).to_string();
                        let geom = full.strip_prefix(&coll_prefix).map_or(full.as_str(), |s| s);
                        exc_geoms.push(format!("/{geom}"));
                    }
                }
            }

            let doc = inc_prop.and_then(|p| self.prop_meta_string(p, "documentation"));

            self.push_indent(1);
            self.out.push_str("<collection");
            self.push_attr("name", &cname);
            if !inc_geoms.is_empty() {
                self.push_attr("includegeom", &inc_geoms.join(", "));
            }
            if !exc_geoms.is_empty() {
                self.push_attr("excludegeom", &exc_geoms.join(", "));
            }
            if !inc_colls.is_empty() {
                self.push_attr("includecollection", &inc_colls.join(", "));
            }
            if let Some(doc) = doc.as_deref() {
                self.push_attr("doc", doc);
            }
            self.out.push_str(" />\n");
        }
    }

    fn emit_looks_section(&mut self, root: PathId) {
        let Some(looks_scope) = self.lookup_child(root, "Looks") else {
            return;
        };

        for (look_name, look_id) in self.child_prims(looks_scope) {
            let Some(look_spec) = self.layer.prim(look_id) else {
                continue;
            };

            // Detect `<look inherit="...">` from references targeting another
            // child of `/MaterialX/Looks`.
            let inherit = look_spec
                .references
                .explicit
                .iter()
                .flatten()
                .chain(look_spec.references.prepend.iter())
                .chain(look_spec.references.append.iter())
                .chain(look_spec.references.add.iter())
                .filter_map(|r| match r.target {
                    ReferenceTarget::Prim(target) => Some(target),
                    ReferenceTarget::DefaultPrim => None,
                })
                .find_map(|target| {
                    let parent = self.paths.parent(target)?;
                    if self.path_name(parent) == Some("Looks") {
                        self.path_name(target).map(str::to_string)
                    } else {
                        None
                    }
                });

            let doc = self.prim_field_string(look_spec, "documentation");

            // Collect `<materialassign>` records from `material:binding*`
            // relationships on the look prim.
            let mut assigns: Vec<EmittedAssign> = Vec::new();
            for entry in &look_spec.properties {
                if entry.spec.kind != PropertyKind::Relationship {
                    continue;
                }
                let pname = self.tokens.resolve(entry.name);
                if let Some(assign_name) = pname.strip_prefix("material:binding:collection:") {
                    let targets = Self::prop_targets(&entry.spec);
                    let mut coll_name: Option<String> = None;
                    let mut mat_target: Option<PathId> = None;
                    for t in targets {
                        match t {
                            TargetPath::Property(pp) => {
                                let prop_name = self.tokens.resolve(pp.property());
                                if let Some(c) = prop_name.strip_prefix("collection:") {
                                    coll_name = Some(c.to_string());
                                }
                            }
                            TargetPath::Prim(pid) => {
                                mat_target = Some(pid);
                            }
                        }
                    }
                    if let Some(mp) = mat_target {
                        assigns.push(self.build_emitted_assign(
                            assign_name.to_string(),
                            mp,
                            coll_name,
                            None,
                        ));
                    }
                } else if pname == "material:binding" {
                    let targets = Self::prop_targets(&entry.spec);
                    if let Some(TargetPath::Prim(mp)) = targets.first().copied() {
                        let assign_name = self.path_name(mp).unwrap_or("MA").to_string();
                        assigns.push(self.build_emitted_assign(
                            assign_name,
                            mp,
                            None,
                            Some(String::from("*")),
                        ));
                    }
                }
            }

            self.push_indent(1);
            self.out.push_str("<look");
            self.push_attr("name", &look_name);
            if let Some(parent_look) = inherit.as_deref() {
                self.push_attr("inherit", parent_look);
            }
            if let Some(doc) = doc.as_deref() {
                self.push_attr("doc", doc);
            }
            if assigns.is_empty() {
                self.out.push_str(" />\n");
            } else {
                self.out.push_str(">\n");
                for assign in assigns {
                    self.push_indent(2);
                    self.out.push_str("<materialassign");
                    self.push_attr("name", &assign.name);
                    self.push_attr("material", &assign.material);
                    if let Some(coll) = assign.collection.as_deref() {
                        self.push_attr("collection", coll);
                    } else if let Some(geom) = assign.geom.as_deref() {
                        self.push_attr("geom", geom);
                    }
                    if let Some(doc) = assign.doc.as_deref() {
                        self.push_attr("doc", doc);
                    }
                    if assign.variant_assigns.is_empty() {
                        self.out.push_str(" />\n");
                    } else {
                        self.out.push_str(">\n");
                        for (idx, (vset, var)) in assign.variant_assigns.iter().enumerate() {
                            self.push_indent(3);
                            self.out.push_str("<variantassign");
                            self.push_attr("name", &format!("va{}", idx + 1));
                            self.push_attr("variantset", vset);
                            self.push_attr("variant", var);
                            self.out.push_str(" />\n");
                        }
                        self.push_indent(2);
                        self.out.push_str("</materialassign>\n");
                    }
                }
                self.push_indent(1);
                self.out.push_str("</look>\n");
            }
        }
    }

    fn build_emitted_assign(
        &self,
        assign_name: String,
        mat_prim: PathId,
        collection: Option<String>,
        geom: Option<String>,
    ) -> EmittedAssign {
        let mut mat_name = self.path_name(mat_prim).unwrap_or("material").to_string();
        let mut doc = None;
        let mut variant_assigns: Vec<(String, String)> = Vec::new();

        if let Some(spec) = self.layer.prim(mat_prim) {
            doc = self.prim_field_string(spec, "documentation");
            if let Some(ref_target) = self.first_internal_ref(spec)
                && let Some(n) = self.path_name(ref_target)
            {
                mat_name = n.to_string();
            }
            if let Some(sels) = spec.variant_selections() {
                for (set_tok, var_tok) in sels.iter() {
                    variant_assigns.push((
                        self.tokens.resolve(set_tok).to_string(),
                        self.tokens.resolve(var_tok).to_string(),
                    ));
                }
                sort::sort(&mut variant_assigns);
            }
        }

        EmittedAssign {
            name: assign_name,
            material: mat_name,
            collection,
            geom,
            doc,
            variant_assigns,
        }
    }

    // ── Formatting helpers ──────────────────────────────────────────────────

    fn push_indent(&mut self, depth: usize) {
        for _ in 0..depth.saturating_mul(self.options.indent) {
            self.out.push(' ');
        }
    }

    fn push_attr(&mut self, name: &str, value: &str) {
        self.out.push(' ');
        self.out.push_str(name);
        self.out.push_str("=\"");
        push_xml_escaped(&mut self.out, value);
        self.out.push('"');
    }
}

struct EmittedAssign {
    name: String,
    material: String,
    collection: Option<String>,
    geom: Option<String>,
    doc: Option<String>,
    variant_assigns: Vec<(String, String)>,
}

/// Parses a USD `Shader` `info:id` (such as `"ND_standard_surface_surfaceshader"`,
/// `"ND_swizzle_color3_vector3"`, or a custom `"ND_myNode"`) into
/// `(mtlx_category, optional_mtlx_type, optional_explicit_nodedef)`.
///
/// A `MaterialX` standard library definition gives its node and type
/// ([`standard_node_def`]). The node then names it with `nodedef` unless
/// it is its node's only definition of that type: reading the node back
/// chooses among overloads by the inputs and version it authors
/// (`_FindMatchingNodeDef` in OpenUSD's `pxr/usd/usdMtlx/reader.cpp`),
/// which need not single out this one.
fn parse_shader_id(info_id: &str) -> (String, Option<String>, Option<String>) {
    let parsed = parse_shader_id_spelling(info_id);
    let Some(def) = standard_node_def(info_id) else {
        return parsed;
    };
    let type_name = def.type_name();
    let overloads = standard_node_defs(def.node())
        .filter(|other| other.type_name() == type_name)
        .count();
    if overloads == 1 && parsed.0 == def.node() && parsed.1.as_deref() == Some(type_name) {
        return parsed;
    }
    (
        def.node().to_string(),
        Some(type_name.to_string()),
        Some(info_id.to_string()),
    )
}

/// [`parse_shader_id`] from the spelling of `info_id` alone.
fn parse_shader_id_spelling(info_id: &str) -> (String, Option<String>, Option<String>) {
    const TYPE_SUFFIXES: &[&str] = &[
        "displacementshader",
        "surfaceshader",
        "volumeshader",
        "lightshader",
        "multioutput",
        "booleanarray",
        "integerarray",
        "floatarray",
        "color3array",
        "color4array",
        "vector2array",
        "vector3array",
        "vector4array",
        "stringarray",
        "matrix33",
        "matrix44",
        "filename",
        "boolean",
        "integer",
        "vector2",
        "vector3",
        "vector4",
        "color3",
        "color4",
        "string",
        "float",
        "material",
        "BSDF",
        "EDF",
        "VDF",
    ];

    const MULTI_TYPE_OPS: &[&str] = &[
        "swizzle",
        "convert",
        "extract",
        "combine2",
        "combine3",
        "combine4",
        "separate2",
        "separate3",
        "separate4",
    ];

    let Some(rest) = info_id.strip_prefix("ND_") else {
        return (info_id.to_string(), None, Some(info_id.to_string()));
    };

    for &op in MULTI_TYPE_OPS {
        if let Some(after) = rest.strip_prefix(op).and_then(|s| s.strip_prefix('_')) {
            for &suffix in TYPE_SUFFIXES {
                if after == suffix || after.ends_with(&format!("_{suffix}")) {
                    return (
                        op.to_string(),
                        Some(suffix.to_string()),
                        Some(info_id.to_string()),
                    );
                }
            }
        }
    }

    for &suffix in TYPE_SUFFIXES {
        if let Some(cat) = rest.strip_suffix(suffix).and_then(|s| s.strip_suffix('_'))
            && !cat.is_empty()
        {
            return (cat.to_string(), Some(suffix.to_string()), None);
        }
    }

    // Custom `ND_<name>` without a standard type suffix: preserve `nodedef`.
    (rest.to_string(), None, Some(info_id.to_string()))
}

fn usd_type_to_mtlx(
    prop_type: Option<&PropertyType>,
    value: Option<&Value>,
    render_type: Option<&str>,
) -> String {
    if let Some(rt) = render_type
        && !rt.is_empty()
    {
        return rt.to_string();
    }
    if let Some(pt) = prop_type {
        let mapped = match pt.type_name() {
            "bool" => Some("boolean"),
            "int" | "uint" | "int64" | "uint64" | "uchar" => Some("integer"),
            "float" | "double" | "half" => Some("float"),
            "color3f" | "color3d" | "color3h" => Some("color3"),
            "color4f" | "color4d" | "color4h" => Some("color4"),
            "float2" | "double2" | "half2" | "texCoord2f" | "texCoord2d" | "texCoord2h" => {
                Some("vector2")
            }
            "float3" | "double3" | "half3" | "normal3f" | "point3f" | "vector3f" | "texCoord3f" => {
                Some("vector3")
            }
            "float4" | "double4" | "half4" => Some("vector4"),
            "matrix3d" => Some("matrix33"),
            "matrix4d" => Some("matrix44"),
            "string" | "token" => Some("string"),
            "asset" => Some("filename"),
            "bool[]" => Some("booleanarray"),
            "int[]" | "uint[]" | "int64[]" | "uint64[]" => Some("integerarray"),
            "float[]" | "double[]" | "half[]" => Some("floatarray"),
            "color3f[]" | "color3d[]" => Some("color3array"),
            "color4f[]" | "color4d[]" => Some("color4array"),
            "float2[]" | "double2[]" | "texCoord2f[]" => Some("vector2array"),
            "float3[]" | "double3[]" | "normal3f[]" | "point3f[]" | "vector3f[]" => {
                Some("vector3array")
            }
            "float4[]" | "double4[]" => Some("vector4array"),
            "string[]" | "token[]" => Some("stringarray"),
            _ => None,
        };
        if let Some(m) = mapped {
            return m.to_string();
        }
    }
    if let Some(v) = value {
        let inferred = match v {
            Value::Bool(_) => "boolean",
            Value::Int(_)
            | Value::UInt(_)
            | Value::Int64(_)
            | Value::UInt64(_)
            | Value::UChar(_) => "integer",
            Value::Float(_) | Value::Double(_) => "float",
            Value::Vec2f(_) | Value::Vec2d(_) | Value::Vec2i(_) => "vector2",
            Value::Vec3f(_) | Value::Vec3d(_) | Value::Vec3i(_) => "vector3",
            Value::Vec4f(_) | Value::Vec4d(_) | Value::Vec4i(_) => "vector4",
            Value::Matrix3d(_) => "matrix33",
            Value::Matrix4d(_) => "matrix44",
            Value::Asset(_) => "filename",
            Value::String(_) | Value::Token(_) => "string",
            _ => "string",
        };
        return inferred.to_string();
    }
    String::from("float")
}

fn format_mtlx_value(val: &Value, tokens: &TokenInterner) -> Option<String> {
    let mut s = String::new();
    match val {
        Value::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
        Value::UChar(v) => {
            let _ = write!(s, "{v}");
        }
        Value::Int(v) => {
            let _ = write!(s, "{v}");
        }
        Value::UInt(v) => {
            let _ = write!(s, "{v}");
        }
        Value::Int64(v) => {
            let _ = write!(s, "{v}");
        }
        Value::UInt64(v) => {
            let _ = write!(s, "{v}");
        }
        Value::Float(v) => push_f32(&mut s, *v),
        Value::Double(v) => push_f64(&mut s, *v),
        Value::Vec2f(v) => push_f32_slice(&mut s, v),
        Value::Vec3f(v) => push_f32_slice(&mut s, v),
        Value::Vec4f(v) => push_f32_slice(&mut s, v),
        Value::Vec2d(v) => push_f64_slice(&mut s, v),
        Value::Vec3d(v) => push_f64_slice(&mut s, v),
        Value::Vec4d(v) => push_f64_slice(&mut s, v),
        Value::Vec2i(v) => push_i32_slice(&mut s, v),
        Value::Vec3i(v) => push_i32_slice(&mut s, v),
        Value::Vec4i(v) => push_i32_slice(&mut s, v),
        Value::Matrix3d(m) => push_f64_slice(&mut s, m.as_slice()),
        Value::Matrix4d(m) => push_f64_slice(&mut s, m.as_slice()),
        Value::String(text) | Value::Asset(text) => s.push_str(text),
        Value::Token(tok) => s.push_str(tokens.resolve(*tok)),
        Value::TypedArray(ta) => format_typed_array(&mut s, ta, tokens)?,
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                match item {
                    Value::String(text) => push_escaped_string_array_item(&mut s, text),
                    other => {
                        let part = format_mtlx_value(other, tokens)?;
                        s.push_str(&part);
                    }
                }
            }
        }
        _ => return None,
    }
    Some(s)
}

fn format_typed_array(out: &mut String, ta: &TypedArray, tokens: &TokenInterner) -> Option<()> {
    let mat = ta.try_materialize().ok()?;
    match mat {
        TypedArray::Bool(v) => {
            for (i, b) in v.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(if *b { "true" } else { "false" });
            }
        }
        TypedArray::Int(v) => push_i32_slice(out, v),
        TypedArray::Float(v) => push_f32_slice(out, v),
        TypedArray::Double(v) => push_f64_slice(out, v),
        TypedArray::Vec2f(v) => {
            for (i, item) in v.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_f32_slice(out, item);
            }
        }
        TypedArray::Vec3f(v) => {
            for (i, item) in v.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_f32_slice(out, item);
            }
        }
        TypedArray::Vec4f(v) => {
            for (i, item) in v.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_f32_slice(out, item);
            }
        }
        TypedArray::String(arr) => {
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_escaped_string_array_item(out, item);
            }
        }
        TypedArray::Token(arr) => {
            for (i, tok) in arr.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_escaped_string_array_item(out, tokens.resolve(*tok));
            }
        }
        _ => return None,
    }
    Some(())
}

fn push_f32(out: &mut String, v: f32) {
    let clean = if v == 0.0 || !v.is_finite() { 0.0 } else { v };
    let _ = write!(out, "{clean}");
}

fn push_f64(out: &mut String, v: f64) {
    let clean = if v == 0.0 || !v.is_finite() { 0.0 } else { v };
    let _ = write!(out, "{clean}");
}

fn push_f32_slice(out: &mut String, slice: &[f32]) {
    for (i, &v) in slice.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        push_f32(out, v);
    }
}

fn push_f64_slice(out: &mut String, slice: &[f64]) {
    for (i, &v) in slice.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        push_f64(out, v);
    }
}

fn push_i32_slice(out: &mut String, slice: &[i32]) {
    for (i, &v) in slice.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{v}");
    }
}

fn push_escaped_string_array_item(out: &mut String, item: &str) {
    for ch in item.chars() {
        if ch == ',' {
            out.push_str("\\,");
        } else {
            out.push(ch);
        }
    }
}

fn push_xml_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            // Strip illegal XML 1.0 control characters.
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
}

fn sanitize_xml_tag(name: &str) -> String {
    if !name.is_empty() {
        let mut chars = name.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
        let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if first_ok && rest_ok {
            return name.to_string();
        }
    }
    let mut out = String::with_capacity(name.len() + 1);
    for (i, ch) in name.chars().enumerate() {
        if i == 0 && !(ch.is_ascii_alphabetic() || ch == '_') {
            out.push('_');
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

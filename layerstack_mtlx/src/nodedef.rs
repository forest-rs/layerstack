// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `MaterialX` `<nodedef>` index, inheritance resolution, the choice of a
//! node's definition (and so its `info:id`), and output-port names.
//!
//! A node's definition is chosen as OpenUSD's `usdMtlx` chooses it
//! (`_GetNodeDef`, `_FindMatchingNodeDef` and `_Context::AddShaderNode` in
//! `pxr/usd/usdMtlx/reader.cpp`): among the document's own `<nodedef>`s
//! first, then among the `MaterialX` standard library's
//! ([`layerstack_schemas::materialx::standard_library`]). A candidate
//! defines the node's category, has the node's type and target, has an
//! input of the same name and type for every input the node authors, and
//! has a compatible version. A node no definition matches has none: it
//! gets no `info:id` and no outputs, unless the document may lack its
//! definition ([`NodeDefIndex::may_lack_definitions`]).
//!
//! Reference: `MaterialX` Specification v1.39 (`NodeDef` Elements),
//! `MaterialX` v1.39.5 `Node::getNodeDef`, `InterfaceElement::hasExactInputMatch`
//! and `targetStringsMatch` (`source/MaterialXCore`), and OpenUSD `usdMtlx`
//! (`pxr/usd/usdMtlx/reader.cpp`, `_Context::_AddShaderOutput`).

use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};
use hashbrown::{HashMap, HashSet};
use layerstack_schemas::materialx::{MaterialXNodeDef, standard_node_def, standard_node_defs};

use crate::{
    error::{MtlxError, MtlxErrorKind},
    model::{MtlxDocument, NodeDef, PortInput, PortOutput, ShaderNode},
    tree::qualify,
    types::MtlxType,
};

/// Resolved `NodeDef` interface after expanding `inherit="..."` chains.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedNodeDef {
    /// Node category (for example `"standard_surface"`).
    pub(crate) node: Option<String>,
    /// The definition's own `version`, `isdefaultversion` and `target`.
    pub(crate) version: Option<String>,
    pub(crate) default_version: bool,
    pub(crate) target: Option<String>,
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

    /// A standard library definition's interface. Its ports carry names and
    /// types only, no values or default geometric properties.
    fn standard(def: MaterialXNodeDef) -> Self {
        let port =
            |name: &str, type_name: &str| (String::from(name), Some(String::from(type_name)));
        Self {
            node: Some(String::from(def.node())),
            version: def.version().map(String::from),
            default_version: def.is_default_version(),
            target: None,
            inputs: def
                .inputs()
                .map(|input| {
                    let (name, type_name) = port(input.name, input.type_name);
                    PortInput {
                        name,
                        type_name,
                        ..PortInput::default()
                    }
                })
                .collect(),
            outputs: def
                .outputs()
                .map(|output| {
                    let (name, type_name) = port(output.name, output.type_name);
                    PortOutput {
                        name,
                        type_name,
                        ..PortOutput::default()
                    }
                })
                .collect(),
        }
    }

    /// The definition's type, as `MaterialX`'s `NodeDef::getType` gives it:
    /// `multioutput` with several outputs, else its output's type, and
    /// `color3` (`DEFAULT_TYPE_STRING`) with none.
    fn type_name(&self) -> &str {
        match self.outputs.as_slice() {
            [output] => output.type_name.as_deref().unwrap_or_default(),
            [] => "color3",
            _ => "multioutput",
        }
    }

    /// Whether `node` authors no input this definition lacks or types
    /// differently (`InterfaceElement::hasExactInputMatch`).
    fn has_exact_input_match(&self, node: &ShaderNode) -> bool {
        node.inputs.iter().all(|input| {
            self.input(&input.name)
                .is_some_and(|declared| declared.type_name == input.type_name)
        })
    }
}

/// How a node's definition is looked up: which of OpenUSD's two paths
/// translates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// A material's shader node (`_Context::AddShaderNode`): every
    /// candidate must match the node's inputs.
    MaterialShader,
    /// A node in a node graph, or outside any material (`_GetNodeDef`):
    /// beyond the document's own definitions, shader-typed nodes match
    /// without comparing inputs.
    Graph,
}

/// The definition chosen for a node.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NodeDefMatch<'a> {
    /// The `<nodedef>` name, the node's `info:id`.
    pub(crate) name: &'a str,
    /// Its interface.
    pub(crate) def: &'a ResolvedNodeDef,
    /// Whether the translated document declares it, rather than the
    /// standard library.
    pub(crate) in_document: bool,
}

/// Index of in-document `<nodedef>` elements and of the standard library
/// definitions the document's nodes could use.
#[derive(Clone, Debug, Default)]
pub(crate) struct NodeDefIndex {
    by_name: HashMap<String, ResolvedNodeDef>,
    /// Document definitions by node category, in document order.
    by_category: HashMap<String, Vec<String>>,
    /// Standard library definitions of the document's node categories and
    /// `nodedef` attributes, by name.
    standard: HashMap<String, ResolvedNodeDef>,
    /// Standard library definitions by node category, in library order.
    standard_by_category: HashMap<String, Vec<String>>,
    /// Whether the document may use definitions it does not hold
    /// ([`Self::may_lack_definitions`]).
    may_lack_definitions: bool,
}

impl NodeDefIndex {
    /// Builds an index from all `<nodedef>` elements in `doc`, resolving
    /// `inherit="..."` chains and rejecting cycles.
    pub(crate) fn build(doc: &MtlxDocument) -> Result<Self, MtlxError> {
        // The first of several definitions with one name wins, as
        // `Document::importLibrary` skips a later duplicate.
        let mut raw: HashMap<&str, &NodeDef> = HashMap::new();
        for def in &doc.node_defs {
            raw.entry(def.name.as_str()).or_insert(def);
        }

        let mut index = Self::default();
        let mut visiting = HashSet::new();

        for def in &doc.node_defs {
            if !index.by_name.contains_key(def.name.as_str()) {
                resolve_one(def.name.as_str(), &raw, &mut visiting, &mut index)?;
            }
        }
        // Candidates in document order, each name once.
        let mut listed = HashSet::new();
        for def in &doc.node_defs {
            if let Some(node) = index.by_name.get(&def.name).and_then(|d| d.node.as_deref())
                && listed.insert(def.name.as_str())
            {
                // `MaterialX` indexes a definition by its qualified node
                // (`DocumentCache::rebuild`).
                let category = qualify(def.namespace.as_deref(), node).into_owned();
                index
                    .by_category
                    .entry(category)
                    .or_default()
                    .push(def.name.clone());
            }
        }
        index.may_lack_definitions = doc.includes.iter().any(|include| !include.merged)
            || doc
                .version
                .as_deref()
                .is_some_and(|version| document_version(version) < (1, 39));

        // The standard library, read once for each category and definition
        // name the document's nodes use.
        let graph_nodes = doc.node_graphs.iter().flat_map(|graph| &graph.nodes);
        for node in doc.nodes.iter().chain(graph_nodes) {
            if !index.standard_by_category.contains_key(&node.category) {
                let mut names = Vec::new();
                for def in standard_node_defs(&node.category) {
                    let name = def.name().into_owned();
                    names.push(name.clone());
                    index.standard.insert(name, ResolvedNodeDef::standard(def));
                }
                index
                    .standard_by_category
                    .insert(node.category.clone(), names);
            }
            if let Some(name) = &node.node_def
                && !index.standard.contains_key(name)
                && let Some(def) = standard_node_def(name)
            {
                index
                    .standard
                    .insert(name.clone(), ResolvedNodeDef::standard(def));
            }
        }

        Ok(index)
    }

    /// The definition of `node`, as OpenUSD chooses it (`_GetNodeDef` or
    /// `_Context::AddShaderNode` in `pxr/usd/usdMtlx/reader.cpp`, per
    /// `lookup`); `None` when no definition matches.
    ///
    /// 1. A `nodedef="..."` the document declares; without one, the first
    ///    document definition `MaterialX`'s `Node::getNodeDef` accepts.
    /// 2. `_FindMatchingNodeDef` over the document's definitions.
    /// 3. The standard library definition the `nodedef` attribute names.
    /// 4. `_FindMatchingNodeDef` over the standard library.
    pub(crate) fn resolve(&self, node: &ShaderNode, lookup: Lookup) -> Option<NodeDefMatch<'_>> {
        let document = |name: &String| self.document_match(name);
        let in_category = |category: &str| {
            self.by_category
                .get(category)
                .map_or(&[][..], Vec::as_slice)
        };
        let candidates = in_category(&node.category);

        if let Some(explicit) = &node.node_def {
            if let Some(found) = self.document_match(explicit) {
                return Some(found);
            }
        } else {
            // `Node::getNodeDef`: the definitions of the category qualified
            // with the node's namespace, then of the category as written.
            let qualified = match qualify(node.namespace.as_deref(), &node.category) {
                Cow::Owned(qualified) => in_category(qualified.as_str()),
                Cow::Borrowed(_) => &[][..],
            };
            if let Some(found) = qualified
                .iter()
                .chain(candidates)
                .filter_map(document)
                .find(|found| {
                    node_get_node_def_accepts(found.def, node)
                        && found.def.has_exact_input_match(node)
                })
            {
                return Some(found);
            }
        }

        // `_GetNodeDef` matches the four shader types by category alone.
        let compare_inputs = lookup == Lookup::MaterialShader
            || !matches!(
                node.type_name.as_deref(),
                Some("surfaceshader" | "displacementshader" | "volumeshader" | "lightshader")
            );
        if let Some(found) =
            find_matching_node_def(candidates.iter().filter_map(document), node, compare_inputs)
        {
            return Some(found);
        }

        if let Some(found) = node
            .node_def
            .as_deref()
            .and_then(|name| self.standard_match(name))
        {
            return Some(found);
        }
        let standard = self
            .standard_by_category
            .get(node.category.as_str())
            .map_or(&[][..], Vec::as_slice);
        find_matching_node_def(
            standard.iter().filter_map(|name| self.standard_match(name)),
            node,
            compare_inputs,
        )
    }

    /// Whether a node no definition matches may still have one the
    /// document cannot show: it names `<xi:include>`s it has not merged
    /// ([`IncludeDirective::merged`](crate::IncludeDirective::merged)), as
    /// [`MtlxFileFormat`](crate::MtlxFileFormat) leaves them for sublayers,
    /// or it still predates `MaterialX` 1.39, whose nodes OpenUSD upgrades
    /// (`Document::upgradeVersion`) before matching them: reading
    /// upgrades a 1.38 document ([`crate::upgrade`]), not an older one.
    /// OpenUSD reads each included file into the document
    /// (`UsdMtlxReadDocument`, `pxr/usd/usdMtlx/utils.cpp`), so such a node
    /// is kept, without an `info:id`, rather than taken for one no
    /// definition exists for.
    pub(crate) const fn may_lack_definitions(&self) -> bool {
        self.may_lack_definitions
    }

    fn document_match<'s>(&'s self, name: &str) -> Option<NodeDefMatch<'s>> {
        let (name, def) = self.by_name.get_key_value(name)?;
        Some(NodeDefMatch {
            name: name.as_str(),
            def,
            in_document: true,
        })
    }

    fn standard_match<'s>(&'s self, name: &str) -> Option<NodeDefMatch<'s>> {
        let (name, def) = self.standard.get_key_value(name)?;
        Some(NodeDefMatch {
            name: name.as_str(),
            def,
            in_document: false,
        })
    }
}

/// Whether `MaterialX`'s `Node::getNodeDef` accepts `def` for `node` before
/// comparing inputs: its default (empty) target matches any definition,
/// the versions agree (`NodeDef::isVersionCompatible`) and so do the types.
fn node_get_node_def_accepts(def: &ResolvedNodeDef, node: &ShaderNode) -> bool {
    let version = node.version.as_deref().unwrap_or_default();
    let compatible = def.version.as_deref().unwrap_or_default() == version
        || (def.default_version && version.is_empty());
    compatible && def.type_name() == node.type_name.as_deref().unwrap_or_default()
}

/// OpenUSD's `_FindMatchingNodeDef` (`pxr/usd/usdMtlx/reader.cpp`) over
/// `candidates` in declaration order: target, inputs (when
/// `compare_inputs`), type, then version. A node without a valid version
/// takes the definition explicitly marked as the default, else the last
/// candidate not marked either way; a node with one takes the first
/// definition of that version.
fn find_matching_node_def<'a>(
    candidates: impl Iterator<Item = NodeDefMatch<'a>>,
    node: &ShaderNode,
    compare_inputs: bool,
) -> Option<NodeDefMatch<'a>> {
    let wanted = sdr_version(node.version.as_deref());
    let node_type = node.type_name.as_deref().unwrap_or_default();
    let mut result = None;
    for candidate in candidates {
        let def = candidate.def;
        if !target_strings_match(node.target.as_deref(), def.target.as_deref())
            || (compare_inputs && !def.has_exact_input_match(node))
            || def.type_name() != node_type
        {
            continue;
        }
        match wanted {
            None if !def.default_version => result = Some(candidate),
            None => return Some(candidate),
            Some(version) if sdr_version(def.version.as_deref()) == Some(version) => {
                return Some(candidate);
            }
            Some(_) => {}
        }
    }
    result
}

/// `version` as `SdrVersion` parses it (`_ParseVersionString` in
/// `pxr/usd/sdr/declare.cpp`): `major` or `major.minor`, each read by
/// `std::stoi`, neither negative and not both zero; `None` for a missing
/// or invalid version, which `UsdMtlxGetVersion` treats as the default.
fn sdr_version(version: Option<&str>) -> Option<(i32, i32)> {
    let version = version?;
    let (major, read) = stoi(version)?;
    let parsed = if read == version.len() {
        (major, 0)
    } else {
        let rest = version[read..].strip_prefix('.')?;
        let (minor, read) = stoi(rest)?;
        if read != rest.len() {
            return None;
        }
        (major, minor)
    };
    (parsed.0 >= 0 && parsed.1 >= 0 && parsed != (0, 0)).then_some(parsed)
}

/// `std::stoi`: leading white space, an optional sign and at least one
/// decimal digit, within `int`; the value and the bytes read, `None` where
/// it throws.
pub(crate) fn stoi(text: &str) -> Option<(i32, usize)> {
    let start = text.len()
        - text
            .trim_start_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r'])
            .len();
    let rest = &text[start..];
    let sign = usize::from(rest.starts_with(['+', '-']));
    let digits = rest[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let end = start + sign + digits;
    Some((text[start..end].parse().ok()?, end))
}

/// A document's `version` as `MaterialX`'s `getVersionIntegers` reads it
/// (`source/MaterialXCore/Interface.cpp`): `major` or `major.minor`, and
/// `(0, 0)` for anything else.
pub(crate) fn document_version(version: &str) -> (i32, i32) {
    let parts: Vec<&str> = version.split('.').filter(|part| !part.is_empty()).collect();
    let component = |part: &str| stoi(part).map(|(value, _)| value);
    match parts.as_slice() {
        [major] => component(major).map(|major| (major, 0)),
        [major, minor] => component(major).zip(component(minor)),
        _ => None,
    }
    .unwrap_or((0, 0))
}

/// `MaterialX`'s `targetStringsMatch`: an empty target matches any, else
/// the comma or space separated lists share a name.
fn target_strings_match(left: Option<&str>, right: Option<&str>) -> bool {
    match (
        left.filter(|t| !t.is_empty()),
        right.filter(|t| !t.is_empty()),
    ) {
        (Some(left), Some(right)) => {
            target_names(left).any(|name| target_names(right).any(|other| other == name))
        }
        _ => true,
    }
}

fn target_names(text: &str) -> impl Iterator<Item = &str> {
    text.split([',', ' ']).filter(|name| !name.is_empty())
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
        version: def.version.clone(),
        default_version: def.is_default_version,
        target: def.target.clone(),
        inputs,
        outputs,
    };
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
    if child.doc.as_deref().is_some_and(|doc| !doc.is_empty()) {
        base.doc = child.doc.clone();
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

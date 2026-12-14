// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader nodes (`layerstack_schemas::sdr`) for `MaterialX` node
//! definitions, as OpenUSD's `usdMtlx` Sdr plugins make them.
//!
//! [`standard_shader_nodes_with`] gives a node for every `<nodedef>` of the
//! bundled `MaterialX` 1.39.5 standard library, which a build of OpenUSD
//! with `MaterialX` registers, from the library's attribute table
//! ([`MaterialXAttributes`]; [`standard_shader_nodes`] reads the embedded
//! one); [`shader_nodes`] the nodes a document declares; and
//! [`shader_node_for`] the node a `Shader` prim's `mtlx` source asset names.
//! Each goes into a caller's [`ShaderNodeRegistry`]: the registry of
//! OpenUSD's own nodes ([`ShaderNodeRegistry::openusd`]) has no `MaterialX`
//! nodes until a host adds them, as OpenUSD's `usdMtlx` plugin adds them
//! to its registry.
//!
//! A node is what `UsdMtlxDiscoveryPlugin` (`pxr/usd/usdMtlx/discovery.cpp`)
//! discovers and `UsdMtlxParserPlugin` (`parser.cpp`) parses:
//!
//! - its identifier is the `<nodedef>` name, its function the `node`
//!   attribute, its shading system `mtlx`, and its name the shortest name
//!   along its `inherit` chain (`_ComputeNameMapping`), so versions of a
//!   node share a name;
//! - its version is its `version` when Sdr reads one (`UsdMtlxGetVersion`),
//!   marked default by `isdefaultversion="true"`, and an invalid default
//!   version without one;
//! - its metadata (`ParseElement`): `context` from its type (the `context`
//!   of the document's `<typedef>` of it with `semantic="shader"`, else of
//!   the standard library's: `surface`, `displacement`, `volume` or
//!   `light`; else `pattern`), `label` its
//!   `node`, `category` and `mtlxNodeType` its type, `help` its `doc`,
//!   `__SDR__target` its `target`, `role` its `nodegroup` (`texture2d` and
//!   `texture3d` read `texture`), and `primvars` (from its name, its
//!   node-graph implementation, `internalgeomprops` and its inputs'
//!   `defaultgeomprop`s, the primary UV set standing for `UV0`:
//!   [`ShaderNodeOptions::primary_uv_name`]);
//! - its properties (`ShaderBuilder::AddProperty`): each input, then each
//!   output, `getActiveInputs` order, typed by `UsdMtlxGetUsdType`
//!   (`utils.cpp`) with the default its `value` (an output's `default`)
//!   reads as; an input's `uiname`, `doc` and `uifolder` are its label,
//!   help and page, its `ui*` range, units and `defaultgeomprop` are kept
//!   and copied to its hints, and its `enum`/`enumvalues` are its options;
//!   an input's or output's `colorspace` is kept when it differs from its
//!   `<nodedef>`'s active one.
//!
//! A node's origin ([`ShaderNode::origin`]) is the document it was read
//! from, or for a bundled node the library file that defines it
//! (`libraries/stdlib/stdlib_defs.mtlx` of `MaterialX` 1.39.5).
//!
//! A document's node-graph implementations are found as `MaterialX` finds
//! them ([`MtlxDocument::node_def_graph`]): its `<nodegraph nodedef>`s and
//! the graphs its `<implementation nodegraph>`s name. A document is read
//! on its own, as `usdMtlx` reads a file on its search path or a source
//! asset (`UsdMtlxReadDocument`): with its includes merged
//! ([`resolve_includes_with`](crate::resolve_includes_with)), without the
//! standard library. Includes left unmerged are reported
//! ([`DocumentShaderNodes::unresolved_includes`]), since a definition may
//! inherit ports from them.
//!
//! The bundled library's node-graph implementations are not bundled; its
//! attribute table records the nodes of each that the parser reads
//! ([`MaterialXNodeDefAttributes::graph_nodes`]).
//!
//! A document's first `<nodedef>` of a name is kept, its includes' before
//! its own, as `MaterialX` reads it; an included one is named by the
//! include anchored to the document ([`create_identifier`]), as `usdMtlx`
//! anchors an include before it reads it.
//!
//! What this does not reproduce: definition URIs name the document
//! ([`MtlxDocument::source_uri`]; empty for the bundled library, where
//! OpenUSD names the library file in its install), or the include
//! anchored, where OpenUSD names the resolved file. A document older than
//! 1.39 is read as written, without `MaterialX`'s upgrade, and reported
//! ([`DocumentNodeIssue::OlderVersion`]). An included document's
//! `namespace` does not qualify its names. Values are read as
//! [`parse_mtlx_value`] reads them for translation, which wants commas
//! between a vector's components (`MaterialX` also splits on spaces) and
//! reads matrices in double precision (`MaterialX` reads `float`); a type
//! `MaterialX` has no value type for (`color3array`, `surfaceshader`)
//! keeps its text, as `Value::createValueFromStrings` does.

use alloc::{format, string::String, sync::Arc, vec::Vec};

use hashbrown::{HashMap, HashSet};
use layerstack::{TokenInterner, Value, asset::create_identifier};
use layerstack_schemas::materialx::{
    MaterialXAttributes, MaterialXNodeDef, MaterialXNodeDefAttributes, MaterialXPortSignature,
    standard_library,
};
#[cfg(doc)]
use layerstack_schemas::sdr::ShaderNodeRegistry;
use layerstack_schemas::sdr::{
    NodeOrigin, SdrMetadata, SdrOption, ShaderNode, ShaderNodeHeader, ShaderPropertyDef,
    ShaderPropertyType, SourceAssetRequest, Version, node_keys, property_keys,
};

use crate::{
    model::{IncludeDirective, MtlxDocument, NodeDef, NodeGraph, PortInput, PortOutput, TypeDef},
    types::{MtlxType, parse_mtlx_value},
};

/// The shading system of every `MaterialX` node (`_tokens->mtlx`,
/// `discovery.cpp`).
pub const SHADING_SYSTEM: &str = "mtlx";

/// The version of the bundled `MaterialX` libraries.
const LIBRARY_VERSION: &str = "1.39.5";

/// How [`standard_shader_nodes`], [`shader_nodes`] and [`shader_node_for`]
/// describe nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShaderNodeOptions {
    /// The primary UV set's name, which a node's primvars name for a `UV0`
    /// geometric property and for the texture coordinates a `texcoord` or
    /// image node of its node graph reads (default `"st"`). OpenUSD reads
    /// it from its `USDMTLX_PRIMARY_UV_NAME` setting, else
    /// `UsdUtilsGetPrimaryUVSetName()`, which is `st`
    /// (`_GetPrimaryUvSetName`, `parser.cpp`).
    pub primary_uv_name: String,
}

impl Default for ShaderNodeOptions {
    fn default() -> Self {
        Self {
            primary_uv_name: String::from("st"),
        }
    }
}

impl ShaderNodeOptions {
    /// Sets the primary UV set's name ([`Self::primary_uv_name`]).
    #[must_use]
    pub fn with_primary_uv_name(mut self, name: impl Into<String>) -> Self {
        self.primary_uv_name = name.into();
        self
    }
}

/// The nodes a document's `<nodedef>`s describe ([`shader_nodes`],
/// [`shader_node_for`]), and what may be missing from them.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DocumentShaderNodes {
    /// The nodes, in the document's order.
    pub nodes: Vec<ShaderNode>,
    /// Each `<xi:include>` not supplied, at any depth: the loader of
    /// [`resolve_includes_with`](crate::resolve_includes_with) did not
    /// give its document, or it was not called. In document order, an
    /// include's own after it. An included document may declare a
    /// definition the nodes inherit ports from: fetch it, merge it and read
    /// the nodes again.
    pub unresolved_includes: Vec<UnresolvedInclude>,
    /// What else the nodes may lack.
    pub issues: Vec<DocumentNodeIssue>,
}

/// An `<xi:include>` whose document was not supplied
/// ([`DocumentShaderNodes::unresolved_includes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedInclude {
    /// The document that includes it: the document read's
    /// [`MtlxDocument::source_uri`] (`None` when it has none), or the
    /// `href` of the include that brought it in, as its including document
    /// authors it.
    pub document: Option<String>,
    /// The include's `href`, as `document` authors it.
    pub href: String,
}

/// What a node of [`DocumentShaderNodes`] may lack, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DocumentNodeIssue {
    /// `node_def` inherits from `inherit`, which the document does not
    /// declare: its node lacks the ports it would inherit, as `MaterialX`'s
    /// `getActiveInputs` stops there.
    UnknownInherit {
        /// The `<nodedef>`.
        node_def: String,
        /// The `inherit` it names.
        inherit: String,
    },
    /// `node_def`'s `inherit` chain comes back to a definition it passed
    /// (`MaterialX` raises an error): its node has the ports up to there.
    CyclicInherit {
        /// The `<nodedef>`.
        node_def: String,
    },
    /// The document declares no `<nodedef>` named `name`, the
    /// sub-identifier of a source-asset request ([`shader_node_for`]);
    /// `None` when the request has none.
    MissingDefinition {
        /// The sub-identifier.
        name: Option<String>,
    },
    /// The document is `MaterialX` `version`, older than 1.39, which
    /// `MaterialX` upgrades as OpenUSD reads it (`Document::upgradeVersion`)
    /// and this crate does not: its nodes may lack what the upgrade gives
    /// them (a 1.36 `<nodedef>`'s `out`, from its `type`).
    OlderVersion {
        /// The document's `version`.
        version: String,
    },
}

impl core::fmt::Display for DocumentNodeIssue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownInherit { node_def, inherit } => write!(
                f,
                "`<nodedef name=\"{node_def}\">` inherits from `{inherit}`, which the document does not declare"
            ),
            Self::CyclicInherit { node_def } => write!(
                f,
                "`<nodedef name=\"{node_def}\">` has a cyclic `inherit` chain"
            ),
            Self::MissingDefinition { name: Some(name) } => {
                write!(f, "the document declares no `<nodedef name=\"{name}\">`")
            }
            Self::MissingDefinition { name: None } => {
                f.write_str("the request names no `<nodedef>`: it has no sub-identifier")
            }
            Self::OlderVersion { version } => write!(
                f,
                "the document is MaterialX {version}, read without the upgrade to 1.39"
            ),
        }
    }
}

/// The longest array literal a default is read from.
const MAX_ARRAY: usize = 1 << 16;

/// The port attributes `AddProperty` keeps as metadata for an input, in
/// the order it reads them, and the metadata key each is kept under.
const INPUT_METADATA: &[(&str, &str)] = &[
    ("uiname", property_keys::LABEL),
    ("doc", property_keys::HELP),
    ("uifolder", property_keys::PAGE),
    ("uimin", "uimin"),
    ("uimax", "uimax"),
    ("uisoftmin", "uisoftmin"),
    ("uisoftmax", "uisoftmax"),
    ("uistep", "uistep"),
    ("unit", "unit"),
    ("unittype", "unittype"),
    ("defaultgeomprop", "defaultgeomprop"),
];

/// A `<nodedef>` as the parser reads it, from either source.
struct Definition<'a> {
    name: &'a str,
    node: &'a str,
    version: Option<&'a str>,
    default_version: bool,
    /// `NodeDef::getType`.
    type_name: &'a str,
    doc: Option<&'a str>,
    target: Option<&'a str>,
    node_group: Option<&'a str>,
    internal_geom_props: Option<&'a str>,
    /// Inputs then outputs, in `getActiveInputs`/`getActiveOutputs` order.
    inputs: Vec<Port<'a>>,
    outputs: Vec<Port<'a>>,
    /// `context`, from its type's `<typedef>`.
    context: &'a str,
    /// The nodes its node-graph implementation has that the parser reads.
    graph: GraphReads<'a>,
    definition_uri: Arc<str>,
    origin: NodeOrigin,
}

/// The nodes of a definition's node-graph implementation that
/// `ParseElement` reads for its primvars.
#[derive(Default)]
struct GraphReads<'a> {
    /// Each `geompropvalue` node with a `geomprop` input: the input's value
    /// (empty when connected) and whether the node is a `vector2`.
    geomprops: Vec<(&'a str, bool)>,
    /// Whether it has a `texcoord` node.
    texcoord: bool,
    /// Whether it has an `image` or `tiledimage` node.
    image: bool,
}

impl<'a> GraphReads<'a> {
    /// What `graph` has that the parser reads: its own nodes, as
    /// `NodeGraph::getNodes(category)` gives them.
    fn of(graph: &'a NodeGraph) -> Self {
        let mut reads = Self::default();
        for node in &graph.nodes {
            let geomprop = node
                .inputs
                .iter()
                .find(|input| input.name == "geomprop")
                .map(|input| input.value.as_deref().unwrap_or_default());
            reads.read(
                &node.category,
                node.type_name.as_deref().unwrap_or_default(),
                geomprop,
            );
        }
        reads
    }

    /// What the bundled library's table records of a standard
    /// definition's graph ([`MaterialXNodeDefAttributes::graph_nodes`]).
    fn of_standard(attributes: &MaterialXNodeDefAttributes<'a>) -> Self {
        let mut reads = Self::default();
        for node in attributes.graph_nodes() {
            reads.read(node.category, node.type_name, node.geomprop);
        }
        reads
    }

    /// Reads a node of the graph: its category, its type and, for a
    /// `geompropvalue`, its `geomprop` input's value when it has the input.
    fn read(&mut self, category: &str, type_name: &str, geomprop: Option<&'a str>) {
        match category {
            "geompropvalue" => {
                if let Some(geomprop) = geomprop {
                    self.geomprops.push((geomprop, type_name == "vector2"));
                }
            }
            "texcoord" => self.texcoord = true,
            "image" | "tiledimage" => self.image = true,
            _ => {}
        }
    }

    /// The primvars `ParseElement` reads from the graph, and whether one of
    /// them is a texture coordinate, which keeps a `UV0` input from adding
    /// the primary UV set again: each `geompropvalue`'s (a `vector2` one
    /// is a texture coordinate), then the primary UV set for a `texcoord`
    /// node, or for an image node when no texture coordinate was read.
    fn primvars(&self, primary_uv: &str) -> (Vec<String>, bool) {
        let mut primvars: Vec<String> = self
            .geomprops
            .iter()
            .map(|(name, _)| String::from(*name))
            .collect();
        let mut texcoord = self.geomprops.iter().any(|(_, vector2)| *vector2);
        if self.texcoord || (!texcoord && self.image) {
            primvars.push(String::from(primary_uv));
            texcoord = true;
        }
        (primvars, texcoord)
    }
}

/// A port of a [`Definition`]: its name, `MaterialX` type and attributes.
struct Port<'a> {
    name: &'a str,
    type_name: &'a str,
    attributes: Vec<(&'static str, &'a str)>,
    /// The active color space of the `<nodedef>` declaring it, which may
    /// be an ancestor (`getParent()->getActiveColorSpace()`).
    parent_color_space: &'a str,
    /// The active `fileprefix` of a document's input, which `usdMtlx`
    /// joins to a `filename` value (`mx::flattenFilenames`) before reading
    /// it.
    file_prefix: Option<&'a str>,
}

impl Port<'_> {
    /// The attribute `key`, empty when not authored, as `getAttribute`
    /// reads it.
    fn get(&self, key: &str) -> &str {
        self.attributes
            .iter()
            .find(|(name, _)| *name == key)
            .map_or("", |(_, value)| value)
    }
}

/// The Sdr type, USD type, array size and dynamic-array flag
/// `UsdMtlxGetUsdType` gives a `MaterialX` type (`utils.cpp`): `None` for
/// the Sdr type of a type only Sdf knows (`boolean`, `matrix33`, the
/// geometry name and vector array types), and `None` altogether for a type
/// it does not know (the shader types but `surfaceshader`, closures,
/// custom types).
fn usd_type(mtlx_type: &str) -> Option<(Option<&'static str>, &'static str, usize)> {
    Some(match mtlx_type {
        "boolean" => (None, "bool", 0),
        "color3array" => (Some("color"), "color3f[]", 0),
        "color3" => (Some("color"), "color3f", 0),
        "color4array" => (Some("color4"), "color4f[]", 0),
        "color4" => (Some("color4"), "color4f", 0),
        "filename" => (Some("string"), "asset", 0),
        "floatarray" => (Some("float"), "float[]", 0),
        "float" => (Some("float"), "float", 0),
        "geomnamearray" => (None, "string[]", 0),
        "geomname" => (None, "string", 0),
        "integerarray" => (Some("int"), "int[]", 0),
        "integer" => (Some("int"), "int", 0),
        "matrix33" => (None, "matrix3d", 0),
        "matrix44" => (Some("matrix"), "matrix4d", 0),
        "stringarray" => (Some("string"), "string[]", 0),
        "string" => (Some("string"), "string", 0),
        "surfaceshader" => (Some("terminal"), "token", 0),
        "vector2array" => (None, "float2[]", 0),
        "vector2" => (Some("float"), "float2", 2),
        "vector3array" => (None, "float3[]", 0),
        "vector3" => (Some("float"), "float3", 3),
        "vector4array" => (None, "float4[]", 0),
        "vector4" => (Some("float"), "float4", 4),
        _ => return None,
    })
}

/// `text` split as `UsdMtlxSplitStringArray` splits it: on commas, empty
/// items dropped (`mx::splitString`) and spaces trimmed.
fn split_array(text: &str) -> Vec<&str> {
    text.split(',')
        .filter(|item| !item.is_empty())
        .map(|item| item.trim_matches(' '))
        .collect()
}

/// `ParseOptions` (`parser.cpp`): an option per `enum` label, its value
/// the matching `enumvalues` item; values of a vector type, split apart
/// by the commas between their components, are grouped back, and values
/// that do not match the labels are dropped.
fn options(port: &Port<'_>) -> Vec<SdrOption> {
    let labels = port.get("enum");
    if labels.is_empty() {
        return Vec::new();
    }
    let labels = split_array(labels);
    let mut values: Vec<String> = split_array(port.get("enumvalues"))
        .into_iter()
        .map(String::from)
        .collect();
    if !values.is_empty() && values.len() != labels.len() {
        if values.len() > labels.len() && values.len().is_multiple_of(labels.len()) {
            let stride = values.len() / labels.len();
            // `mx::ARRAY_PREFERRED_SEPARATOR`.
            values = values
                .chunks(stride)
                .map(|chunk| chunk.join(", "))
                .collect();
        } else {
            values.clear();
        }
    }
    labels
        .iter()
        .enumerate()
        .map(|(at, label)| SdrOption {
            name: Arc::from(*label),
            value: Arc::from(values.get(at).map_or("", String::as_str)),
        })
        .collect()
}

/// `ShaderBuilder::AddProperty` (`parser.cpp`). `primvars` is the node's
/// list for an input, `None` for an output.
fn property(
    port: &Port<'_>,
    is_output: bool,
    primvars: Option<(&mut Vec<String>, bool, &str)>,
    tokens: &TokenInterner,
) -> ShaderPropertyDef {
    let mut metadata = SdrMetadata::new();
    let mut default = None;
    let read_default = || {
        let text = port.get(if is_output { "default" } else { "value" });
        if text.is_empty() {
            return None;
        }
        // `Value::createValueFromStrings` reads a type it has no value
        // type for (`color3array`, `vector2array`, `surfaceshader`, ...)
        // as a string, which `_GetUsdValue` keeps.
        if !matches!(
            port.type_name,
            "integer"
                | "boolean"
                | "float"
                | "color3"
                | "color4"
                | "vector2"
                | "vector3"
                | "vector4"
                | "matrix33"
                | "matrix44"
                | "string"
                | "filename"
                | "integerarray"
                | "booleanarray"
                | "floatarray"
                | "stringarray"
        ) {
            return Some(Value::String(Arc::from(text)));
        }
        parse_mtlx_value(
            &MtlxType::parse(port.type_name),
            text,
            port.file_prefix,
            MAX_ARRAY,
            tokens,
        )
        .ok()
    };
    let (ty, array_size) = match usd_type(port.type_name) {
        // Not found: the Sdf type if there is one, else the MaterialX
        // type itself; only `bool` and `matrix3d` keep a default.
        None => (ShaderPropertyType::parse(port.type_name), 0),
        Some((None, sdf_type, _)) => {
            if matches!(sdf_type, "bool" | "matrix3d") {
                default = read_default();
                metadata.insert(property_keys::SDR_USD_DEFINITION_TYPE, sdf_type);
            }
            (ShaderPropertyType::parse(sdf_type), 0)
        }
        Some((Some(sdr_type), sdf_type, array_size)) => {
            if sdf_type.ends_with("[]") {
                metadata.insert(property_keys::IS_DYNAMIC_ARRAY, "");
            }
            if sdf_type == "asset" {
                metadata.insert(property_keys::IS_ASSET_IDENTIFIER, "");
            }
            default = read_default();
            (ShaderPropertyType::parse(sdr_type), array_size)
        }
    };
    if is_output {
        let default_input = port.get("defaultinput");
        if !default_input.is_empty() {
            metadata.insert(property_keys::DEFAULT_INPUT, default_input);
        }
    } else {
        let target = port.get("target");
        if !target.is_empty() {
            metadata.insert(property_keys::TARGET, target);
        }
    }
    let color_space = port.get("colorspace");
    if !color_space.is_empty() && color_space != port.parent_color_space {
        metadata.insert(property_keys::COLORSPACE, color_space);
    }
    if let Some((primvars, texcoord_added, primary_uv)) = primvars {
        // An input that reads a geometric property unless connected: Sdr
        // counts it as always read.
        match port.get("defaultgeomprop") {
            "" => {}
            "UV0" if texcoord_added => {}
            "UV0" => primvars.push(String::from(primary_uv)),
            name => primvars.push(String::from(name)),
        }
    }
    let mut hints = SdrMetadata::new();
    let mut options_list = Vec::new();
    if !is_output {
        for &(attribute, key) in INPUT_METADATA {
            let value = port.get(attribute);
            if !value.is_empty() && !metadata.contains(key) {
                metadata.insert(key, value);
            }
        }
        if !metadata.contains(property_keys::HELP)
            && let Some(unit) = metadata.get("unit")
        {
            let help = format!("Unit is {unit}.");
            metadata.insert(property_keys::HELP, help);
        }
        hints = metadata
            .iter()
            .filter(|(key, _)| !property_keys::ALL.contains(key))
            .collect();
        options_list = options(port);
    }
    let def = if is_output {
        ShaderPropertyDef::output(port.name, ty)
    } else {
        ShaderPropertyDef::input(port.name, ty)
    };
    let def = def
        .with_array_size(array_size)
        .with_metadata(metadata)
        .with_hints(hints)
        .with_options(options_list);
    match default {
        Some(value) => def.with_default(value),
        None => def,
    }
}

/// The context a node of type `type_name` has in a document with
/// `type_defs` (`ParseElement`): the `context` of the document's
/// `<typedef>` of the type when it has `semantic="shader"` and a context
/// (`GetContext`), else that of the standard library's
/// ([`standard_context`]).
fn context<'a>(type_name: &'a str, type_defs: &'a [TypeDef]) -> &'a str {
    type_defs
        .iter()
        .find(|def| def.name == type_name)
        .filter(|def| def.semantic.as_deref() == Some("shader"))
        .and_then(|def| def.context.as_deref())
        .filter(|context| !context.is_empty())
        .unwrap_or_else(|| standard_context(type_name))
}

/// The context a node of type `type_name` has from the standard library's
/// `<typedef>`s: the `context` of those with `semantic="shader"`
/// (`stdlib_defs.mtlx`), else `pattern`.
fn standard_context(type_name: &str) -> &'static str {
    match type_name {
        "surfaceshader" => "surface",
        "displacementshader" => "displacement",
        "volumeshader" => "volume",
        "lightshader" => "light",
        _ => "pattern",
    }
}

/// `UsdMtlxGetVersion`: the `version` Sdr reads (an invalid default one
/// when absent or unreadable), default when `isdefaultversion="true"`.
fn version(text: Option<&str>, default_version: bool) -> Version {
    let parsed = text.map(Version::parse).filter(Version::is_valid);
    match parsed {
        None => Version::INVALID.as_default(),
        Some(version) if default_version => version.as_default(),
        Some(version) => version,
    }
}

/// `ParseElement` (`parser.cpp`) with the discovery result of
/// `_DiscoverNodes` (`discovery.cpp`): the node for `def`, named `name`.
fn shader_node(
    def: &Definition<'_>,
    name: &str,
    options: &ShaderNodeOptions,
    tokens: &TokenInterner,
) -> ShaderNode {
    let mut header = ShaderNodeHeader::new(def.name, SHADING_SYSTEM);
    header.version = version(def.version, def.default_version);
    header.name = Arc::from(name);
    header.function = Arc::from(def.node);
    parsed_node(def, header, SdrMetadata::new(), options, tokens)
}

/// `ParseElement` (`parser.cpp`) with the discovery result's `header` and
/// `metadata`: the node for `def`.
fn parsed_node(
    def: &Definition<'_>,
    mut header: ShaderNodeHeader,
    mut metadata: SdrMetadata,
    options: &ShaderNodeOptions,
    tokens: &TokenInterner,
) -> ShaderNode {
    header.definition_uri = def.definition_uri.clone();
    header.implementation_uri = def.definition_uri.clone();
    header.origin = def.origin.clone();

    metadata.insert(node_keys::CONTEXT, def.context);
    metadata.insert(node_keys::LABEL, def.node);
    metadata.insert(node_keys::CATEGORY, def.type_name);
    metadata.insert("mtlxNodeType", def.type_name);
    let mut set = |key: &str, value: Option<&str>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            metadata.insert(key, value);
        }
    };
    set(node_keys::HELP, def.doc);
    set(node_keys::TARGET, def.target);
    set(
        node_keys::ROLE,
        def.node_group.map(|group| match group {
            "texture2d" | "texture3d" => "texture",
            group => group,
        }),
    );

    let primary_uv = options.primary_uv_name.as_str();
    let mut primvars = Vec::new();
    if def.name.starts_with("ND_geompropvalue") {
        primvars.push(String::from("$geomprop"));
    }
    if def.name == "ND_texcoord_vector2" {
        primvars.push(String::from(primary_uv));
    }
    let (graph_primvars, graph_texcoord) = def.graph.primvars(primary_uv);
    primvars.extend(graph_primvars);
    if let Some(props) = def.internal_geom_props.filter(|props| !props.is_empty()) {
        primvars.extend(split_array(props).into_iter().map(|name| match name {
            "UV0" => String::from(primary_uv),
            name => String::from(name),
        }));
    }
    let mut properties = Vec::new();
    for input in &def.inputs {
        properties.push(property(
            input,
            false,
            Some((&mut primvars, graph_texcoord, primary_uv)),
            tokens,
        ));
    }
    for output in &def.outputs {
        properties.push(property(output, true, None, tokens));
    }
    // Kept when the joined list has text (`TfStringJoin`): a graph's lone
    // `geompropvalue` read through an interface input names nothing.
    let primvars = primvars.join("|");
    if !primvars.is_empty() {
        metadata.insert(node_keys::PRIMVARS, primvars);
    }
    ShaderNode::new(header, properties, metadata)
}

/// `_ComputeNameMapping` (`discovery.cpp`): for each definition along an
/// `inherit` chain, the shortest name along the chain.
fn name_mapping<'a>(
    definitions: impl Iterator<Item = (&'a str, Option<&'a str>)> + Clone,
) -> HashMap<&'a str, &'a str> {
    let parent = |name: &str| {
        definitions
            .clone()
            .find(|(other, _)| *other == name)
            .and_then(|(_, inherit)| inherit)
    };
    let mut mapping: HashMap<&str, &str> = HashMap::new();
    for (name, inherit) in definitions.clone() {
        if inherit.is_none() {
            continue;
        }
        let mut chain = Vec::from([name]);
        let mut current = name;
        while let Some(next) = parent(current) {
            if chain.contains(&next) || !definitions.clone().any(|(other, _)| other == next) {
                break;
            }
            chain.push(next);
            current = next;
        }
        let shortest = chain
            .iter()
            .copied()
            .reduce(|best, name| if name.len() < best.len() { name } else { best })
            .unwrap_or(name);
        for member in chain {
            match mapping.get(member) {
                Some(known) if known.len() <= shortest.len() => {}
                _ => {
                    mapping.insert(member, shortest);
                }
            }
        }
    }
    mapping
}

/// The attributes of the standard port `port` this reads.
const PORT_ATTRIBUTES: &[&str] = &[
    "colorspace",
    "default",
    "defaultgeomprop",
    "defaultinput",
    "doc",
    "enum",
    "enumvalues",
    "target",
    "uifolder",
    "uimax",
    "uimin",
    "uiname",
    "uisoftmax",
    "uisoftmin",
    "uistep",
    "unit",
    "unittype",
    "value",
];

/// A bundled definition as the parser reads it, with its attributes from
/// `table`: its own ports first, then inherited ones (`getActiveInputs`
/// walks the definition before its ancestors).
fn standard_definition<'a>(
    def: &MaterialXNodeDef,
    name: &'a str,
    table: &MaterialXAttributes<'a>,
) -> Definition<'a> {
    let ports = |ports: &mut dyn Iterator<Item = MaterialXPortSignature>| {
        let (mut own, inherited): (Vec<_>, Vec<_>) = ports
            .map(|port| {
                let found = table.port(&port);
                let attributes = PORT_ATTRIBUTES
                    .iter()
                    .filter_map(|key| found.get(key).map(|value| (*key, value)))
                    .collect();
                (
                    found.is_inherited(),
                    Port {
                        name: port.name,
                        type_name: port.type_name,
                        attributes,
                        // The library's ports that author a `colorspace`
                        // are in documents with none of their own.
                        parent_color_space: "",
                        file_prefix: None,
                    },
                )
            })
            .partition(|(inherited, _)| !inherited);
        own.extend(inherited);
        own.into_iter().map(|(_, port)| port).collect::<Vec<_>>()
    };
    let attributes = table.node_def(def);
    Definition {
        name,
        node: def.node(),
        version: def.version(),
        default_version: def.is_default_version(),
        type_name: def.type_name(),
        doc: attributes.get("doc"),
        target: attributes.get("target"),
        node_group: attributes.get("nodegroup"),
        internal_geom_props: attributes.get("internalgeomprops"),
        inputs: ports(&mut def.inputs()),
        outputs: ports(&mut def.outputs()),
        context: standard_context(def.type_name()),
        graph: GraphReads::of_standard(&attributes),
        definition_uri: Arc::from(""),
        origin: NodeOrigin::Bundled {
            library: Arc::from("MaterialX"),
            version: Arc::from(LIBRARY_VERSION),
            relative_path: Arc::from(attributes.source_file().unwrap_or_default()),
        },
    }
}

/// A node for every `<nodedef>` of the bundled `MaterialX` 1.39.5 standard
/// library ([`standard_library`]), in its order, as a build of OpenUSD
/// with `MaterialX` registers them (`UsdMtlxGetDocument("")`), from the
/// embedded attribute table ([`MaterialXAttributes::standard`]).
///
/// Add them to a registry with OpenUSD's own nodes:
///
/// ```
/// use layerstack_mtlx::sdr::ShaderNodeOptions;
/// use layerstack_schemas::sdr::ShaderNodeRegistry;
///
/// let mut registry = ShaderNodeRegistry::openusd();
/// let nodes = layerstack_mtlx::standard_shader_nodes(&ShaderNodeOptions::default());
/// let update = registry.register_all(nodes);
/// assert!(update.conflicts.is_empty());
/// let image = registry.node("ND_image_color3", "mtlx").expect("a standard node");
/// assert_eq!(image.input("file").map(|file| file.is_asset_identifier()), Some(true));
/// ```
#[cfg(feature = "materialx-attributes")]
#[must_use]
pub fn standard_shader_nodes(options: &ShaderNodeOptions) -> Vec<ShaderNode> {
    standard_shader_nodes_with(&MaterialXAttributes::standard(), options)
}

/// An identifier absent from the bundled `MaterialX` library.
#[cfg(feature = "materialx-attributes")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownNodeDef {
    /// The first unrecognized `info:id`, in request order.
    pub identifier: String,
}

#[cfg(feature = "materialx-attributes")]
impl core::fmt::Display for UnknownNodeDef {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "unknown standard MaterialX node definition `{}`",
            self.identifier
        )
    }
}

#[cfg(feature = "materialx-attributes")]
impl core::error::Error for UnknownNodeDef {}

/// Describes only the requested standard shader nodes, once each in library
/// order. Pass the `info:id` identifiers found in a layer. The nodes retain
/// the names, inherited ports and defaults they have in the complete library.
/// No other nodes or port descriptions are built.
///
/// # Errors
///
/// Returns [`UnknownNodeDef`] for the first missing identifier, so a caller
/// can correct the request or load a document before changing its registry.
///
/// ```
/// use layerstack_mtlx::standard_shader_nodes_for;
/// use layerstack_schemas::sdr::ShaderNodeRegistry;
///
/// let mut registry = ShaderNodeRegistry::openusd();
/// let nodes = standard_shader_nodes_for(&["ND_image_color3", "ND_texcoord_vector2"], &Default::default())?;
/// let update = registry.register_all(nodes);
/// assert!(update.conflicts.is_empty());
/// assert_eq!(update.added.len(), 2);
/// # Ok::<(), layerstack_mtlx::sdr::UnknownNodeDef>(())
/// ```
#[cfg(feature = "materialx-attributes")]
pub fn standard_shader_nodes_for(
    identifiers: &[&str],
    options: &ShaderNodeOptions,
) -> Result<Vec<ShaderNode>, UnknownNodeDef> {
    if identifiers.is_empty() {
        return Ok(Vec::new());
    }
    let mut missing: HashSet<_> = identifiers.iter().copied().collect();
    let table = MaterialXAttributes::standard();
    let mut selected = Vec::with_capacity(missing.len());
    // Only a few definitions inherit. Their names can affect either end
    // of the chain even if the other end was not requested.
    let mut links = Vec::new();
    for def in standard_library() {
        if let Some(parent) = table.node_def(&def).get("inherit") {
            links.push((def.name(), parent));
        }
        // For short requests compare packed names directly, without
        // allocating a String for each of the hundreds of other nodes.
        let found = if identifiers.len() <= 8 {
            let name = missing.iter().copied().find(|name| def.is_named(name));
            name.and_then(|name| missing.take(name))
        } else {
            missing.take(def.name().as_ref())
        };
        if let Some(name) = found {
            selected.push((def, name));
        }
    }
    if let Some(&identifier) = identifiers.iter().find(|&&id| missing.contains(id)) {
        return Err(UnknownNodeDef {
            identifier: identifier.into(),
        });
    }
    // The embedded library contains each referenced parent. Put the
    // child entries first so a parent can have its own parent.
    let mapping = name_mapping(
        links
            .iter()
            .map(|(child, parent)| (child.as_ref(), Some(*parent)))
            .chain(links.iter().map(|(_, parent)| (*parent, None))),
    );
    Ok(build_standard_nodes(&table, options, selected, &mapping))
}

/// [`standard_shader_nodes`] with the library's attributes (labels, help,
/// pages, ranges, options, defaults) from `table`, such as a copy read at
/// run time ([`MaterialXAttributes::parse`]) by a build without the
/// embedded one. The signatures are always embedded, so only these nodes
/// need the table; translating `.mtlx` does not.
#[must_use]
pub fn standard_shader_nodes_with(
    table: &MaterialXAttributes<'_>,
    options: &ShaderNodeOptions,
) -> Vec<ShaderNode> {
    let names: Vec<_> = standard_library().map(|def| (def, def.name())).collect();
    let mapping = name_mapping(
        names
            .iter()
            .map(|(def, name)| (name.as_ref(), table.node_def(def).get("inherit"))),
    );
    build_standard_nodes(
        table,
        options,
        names.iter().map(|(def, name)| (*def, name.as_ref())),
        &mapping,
    )
}

fn build_standard_nodes<'a>(
    table: &MaterialXAttributes<'_>,
    options: &ShaderNodeOptions,
    nodes: impl IntoIterator<Item = (MaterialXNodeDef, &'a str)>,
    mapping: &HashMap<&str, &str>,
) -> Vec<ShaderNode> {
    let tokens = TokenInterner::default();
    nodes
        .into_iter()
        .map(|(def, name)| {
            let definition = standard_definition(&def, name, table);
            let sdr_name = mapping.get(name).copied().unwrap_or(name);
            shader_node(&definition, sdr_name, options, &tokens)
        })
        .collect()
}

/// The attributes of a document's input this reads, declared by a
/// `<nodedef>` whose active color space is `parent_color_space`.
fn input_port<'a>(input: &'a PortInput, parent_color_space: &'a str) -> Port<'a> {
    let range = &input.ui_range;
    let attributes = [
        ("value", &input.value),
        ("uiname", &input.ui_name),
        ("doc", &input.doc),
        ("uifolder", &input.ui_folder),
        ("uimin", &range.min),
        ("uimax", &range.max),
        ("uisoftmin", &range.soft_min),
        ("uisoftmax", &range.soft_max),
        ("uistep", &range.step),
        ("unit", &input.unit),
        ("unittype", &input.unit_type),
        ("defaultgeomprop", &input.default_geom_prop),
        ("enum", &input.enum_names),
        ("enumvalues", &input.enum_values),
        ("target", &input.target),
        // `Element::getColorSpace`: the input's own attribute.
        ("colorspace", &input.explicit_color_space),
    ]
    .into_iter()
    .filter_map(|(key, value)| value.as_deref().map(|value| (key, value)))
    .collect();
    Port {
        name: &input.name,
        type_name: input.type_name.as_deref().unwrap_or_default(),
        attributes,
        parent_color_space,
        file_prefix: input.file_prefix.as_deref(),
    }
}

/// The attributes of a document's output this reads, declared by a
/// `<nodedef>` whose active color space is `parent_color_space`.
fn output_port<'a>(output: &'a PortOutput, parent_color_space: &'a str) -> Port<'a> {
    let attributes = [
        ("default", &output.default),
        ("defaultinput", &output.default_input),
        // `Element::getColorSpace`: the output's own attribute.
        ("colorspace", &output.explicit_color_space),
    ]
    .into_iter()
    .filter_map(|(key, value)| value.as_deref().map(|value| (key, value)))
    .collect();
    Port {
        name: &output.name,
        type_name: output.type_name.as_deref().unwrap_or_default(),
        attributes,
        parent_color_space,
        // `flattenFilenames` rewrites values; an output's is its `default`.
        file_prefix: None,
    }
}

/// `def` of `document` as the parser reads it: its ports and its
/// ancestors' in the document, the nearest declaration of each, as
/// `getActiveInputs` and `getActiveOutputs` walk them. An `inherit` the
/// document does not declare, or one that comes back, ends the walk and
/// is reported to `issues`.
fn document_definition<'a>(
    document: &'a MtlxDocument,
    def: &'a NodeDef,
    issues: &mut Vec<DocumentNodeIssue>,
) -> Definition<'a> {
    let mut chain: Vec<&NodeDef> = Vec::from([def]);
    while let Some(inherit) = chain.last().and_then(|last| last.inherit.as_deref()) {
        let Some(parent) = document
            .node_defs
            .iter()
            .find(|other| other.name == inherit)
        else {
            issues.push(DocumentNodeIssue::UnknownInherit {
                node_def: def.name.clone(),
                inherit: String::from(inherit),
            });
            break;
        };
        if chain.iter().any(|known| core::ptr::eq(*known, parent)) {
            issues.push(DocumentNodeIssue::CyclicInherit {
                node_def: def.name.clone(),
            });
            break;
        }
        chain.push(parent);
    }
    let mut inputs: Vec<Port<'a>> = Vec::new();
    let mut outputs: Vec<Port<'a>> = Vec::new();
    for member in &chain {
        let color_space = member.color_space.as_deref().unwrap_or_default();
        for input in &member.inputs {
            if !inputs.iter().any(|known| known.name == input.name) {
                inputs.push(input_port(input, color_space));
            }
        }
        for output in &member.outputs {
            if !outputs.iter().any(|known| known.name == output.name) {
                outputs.push(output_port(output, color_space));
            }
        }
    }
    let type_name = match outputs.as_slice() {
        [output] => output.type_name,
        [] => def.type_name.as_deref().unwrap_or("color3"),
        _ => "multioutput",
    };
    // `NodeDef::getImplementation`, when a node graph: `ParseElement`
    // reads the geometric properties its nodes read.
    let graph = document
        .node_def_graph(&def.name)
        .map(GraphReads::of)
        .unwrap_or_default();
    // `UsdMtlxGetSourceURI`: the element's, else its document's. An
    // included element's is the include anchored to the document, as
    // `usdMtlx` anchors an include before reading it (`CreateIdentifier`
    // in `_ReadFromString`, `utils.cpp`): documents in two directories
    // that include `lib.mtlx` include two documents.
    let location = document.source_uri.as_deref().unwrap_or_default();
    let definition_uri: Arc<str> = match def.source_uri.as_deref() {
        Some(href) => {
            create_identifier(href, location, |_| true).map_or_else(|| Arc::from(href), Arc::from)
        }
        None => Arc::from(location),
    };
    Definition {
        name: &def.name,
        node: def.node.as_deref().unwrap_or_default(),
        version: def.version.as_deref(),
        default_version: def.is_default_version,
        type_name,
        doc: def.doc.as_deref(),
        target: def.target.as_deref(),
        node_group: def.node_group.as_deref(),
        internal_geom_props: def.internal_geom_props.as_deref(),
        inputs,
        outputs,
        context: context(type_name, &document.type_defs),
        graph,
        origin: if definition_uri.is_empty() {
            NodeOrigin::Unrecorded
        } else {
            NodeOrigin::File {
                uri: definition_uri.clone(),
            }
        },
        definition_uri,
    }
}

/// [`DocumentNodeIssue::OlderVersion`] for a document older than 1.39.
fn older_version(document: &MtlxDocument) -> Option<DocumentNodeIssue> {
    let version = document.version.as_deref()?;
    let mut parts = version.split('.').map(|part| part.trim().parse::<u32>());
    let major = parts.next()?.ok()?;
    let minor = parts.next().and_then(Result::ok).unwrap_or(0);
    ((major, minor) < (1, 39)).then(|| DocumentNodeIssue::OlderVersion {
        version: String::from(version),
    })
}

/// The includes of `document` not supplied, at any depth.
fn unresolved_includes(document: &MtlxDocument) -> Vec<UnresolvedInclude> {
    fn walk(
        including: Option<&str>,
        includes: &[IncludeDirective],
        out: &mut Vec<UnresolvedInclude>,
    ) {
        for include in includes.iter().filter(|include| !include.merged) {
            // Unmerged with no directives of its own: never read. Read, it
            // is unmerged for an include of its own.
            if include.includes.is_empty() {
                out.push(UnresolvedInclude {
                    document: including.map(String::from),
                    href: include.href.clone(),
                });
            } else {
                walk(Some(&include.href), &include.includes, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(document.source_uri.as_deref(), &document.includes, &mut out);
    out
}

/// A node for every `<nodedef>` `document` declares (its included
/// documents' too, once merged), in its order, as OpenUSD's `usdMtlx`
/// discovers them in a `.mtlx` file on its search path
/// (`PXR_MTLX_PLUGIN_SEARCH_PATHS`), with the includes it has not merged
/// and what the nodes may lack ([`DocumentShaderNodes`]).
///
/// Merge the includes first
/// ([`resolve_includes_with`](crate::resolve_includes_with)), with
/// documents the host fetched: a definition that inherits from one it
/// does not see lacks the inherited ports.
///
/// ```
/// use layerstack_mtlx::sdr::ShaderNodeOptions;
///
/// let document = layerstack_mtlx::parse_mtlx(r#"<materialx version="1.39">
///   <nodedef name="ND_glow" node="glow" nodegroup="texture2d">
///     <input name="strength" type="float" value="0.5" uiname="Strength" uimin="0" />
///     <output name="out" type="color3" />
///   </nodedef>
/// </materialx>"#)?;
/// let read = layerstack_mtlx::shader_nodes(&document, &ShaderNodeOptions::default());
/// assert!(read.unresolved_includes.is_empty() && read.issues.is_empty());
/// let strength = read.nodes[0].input("strength").expect("an input");
/// assert_eq!(strength.label(), "Strength");
/// assert_eq!(strength.hints().get("uimin"), Some("0"));
/// assert_eq!(read.nodes[0].role(), "texture");
/// # Ok::<(), layerstack_mtlx::MtlxError>(())
/// ```
#[must_use]
pub fn shader_nodes(document: &MtlxDocument, options: &ShaderNodeOptions) -> DocumentShaderNodes {
    let tokens = TokenInterner::default();
    // The first `<nodedef>` of a name, as `MaterialX` reads a document:
    // its includes' first, in order (`Document::importLibrary`), then its
    // own (`elementFromXml`), each skipping a name it already has.
    let mut names = HashSet::new();
    let defs: Vec<&NodeDef> = document
        .node_defs
        .iter()
        .filter(|def| names.insert(def.name.as_str()))
        .collect();
    let mapping = name_mapping(
        defs.iter()
            .map(|def| (def.name.as_str(), def.inherit.as_deref())),
    );
    let mut issues: Vec<DocumentNodeIssue> = older_version(document).into_iter().collect();
    let nodes = defs
        .into_iter()
        .map(|def| {
            let definition = document_definition(document, def, &mut issues);
            let name = mapping.get(def.name.as_str()).copied().unwrap_or(&def.name);
            shader_node(&definition, name, options, &tokens)
        })
        .collect();
    DocumentShaderNodes {
        nodes,
        unresolved_includes: unresolved_includes(document),
        issues,
    }
}

/// The node `document`, the `MaterialX` document a `Shader` prim's source
/// asset names, defines for `request`, as OpenUSD parses an `mtlx` source
/// asset on a lookup (`SdrRegistry::GetShaderNodeFromAsset`,
/// `UsdMtlxParserPlugin::ParseShaderNode` in `parser.cpp`): register it
/// under the request's key ([`SourceAssetRequest::key`],
/// [`ShaderNodeRegistry::register_source`]) for the next lookup to find.
///
/// The host resolves and reads the asset, parses it, merges its includes
/// and sets its [`MtlxDocument::source_uri`] to the resolved location,
/// as `UsdMtlxReadDocument` reads it (without the standard library). The
/// definition is the `<nodedef>` the request's sub-identifier names; it
/// is described as [`shader_nodes`] describes it, with these differences,
/// which follow OpenUSD's discovery result for an asset:
///
/// - its name is the last segment of the document's location
///   (`library.mtlx`), its function empty and its version invalid;
/// - its shading system is the request's;
/// - its metadata has `__SDR__implementationName`, the sub-identifier,
///   and not the request's `sdrMetadata`, which the parser replaces;
/// - its identifier is the sub-identifier: OpenUSD's is a hash of the
///   request, which here is its
///   [`SourceKey`](layerstack_schemas::sdr::SourceKey).
///
/// The result has at most one node; without one, an issue says why
/// ([`DocumentNodeIssue::MissingDefinition`]). A request without a
/// sub-identifier has none: the parser looks for a definition named after
/// the hashed identifier, which no document declares. OpenUSD's parser
/// makes no node from `mtlx` source code for the same reason.
///
/// ```
/// use layerstack_mtlx::sdr::{ShaderNodeOptions, shader_node_for};
/// use layerstack_schemas::assets::AssetReference;
/// use layerstack_schemas::sdr::{SdrMetadata, ShaderNodeRegistry, SourceAssetRequest};
///
/// // What a `Shader` prim names (`Shader::implementation("mtlx")`).
/// let request = SourceAssetRequest {
///     asset: AssetReference { asset_path: String::from("library.mtlx"), source: None },
///     authoring_layer: None,
///     anchored_identifier: None,
///     sub_identifier: Some("ND_glow".into()),
///     shading_system: "mtlx".into(),
///     sdr_metadata: SdrMetadata::new(),
/// };
/// // The host resolves and reads `library.mtlx`.
/// let mut document = layerstack_mtlx::parse_mtlx(r#"<materialx version="1.39">
///   <nodedef name="ND_glow" node="glow">
///     <input name="strength" type="float" value="0.5" />
///     <output name="out" type="color3" />
///   </nodedef>
/// </materialx>"#)?;
/// document.source_uri = Some(String::from("/assets/library.mtlx"));
///
/// let read = shader_node_for(&document, &request, &ShaderNodeOptions::default());
/// let node = read.nodes.into_iter().next().expect("the node");
/// assert_eq!((node.identifier(), node.name()), ("ND_glow", "library.mtlx"));
/// let mut registry = ShaderNodeRegistry::new();
/// registry.register_source(request.key(), node);
/// assert!(registry.node_by_source(&request.key()).is_some());
/// # Ok::<(), layerstack_mtlx::MtlxError>(())
/// ```
#[must_use]
pub fn shader_node_for(
    document: &MtlxDocument,
    request: &SourceAssetRequest,
    options: &ShaderNodeOptions,
) -> DocumentShaderNodes {
    let mut read = DocumentShaderNodes {
        unresolved_includes: unresolved_includes(document),
        issues: older_version(document).into_iter().collect(),
        ..DocumentShaderNodes::default()
    };
    let name = request
        .sub_identifier
        .as_deref()
        .filter(|name| !name.is_empty());
    let def = name.and_then(|name| document.node_defs.iter().find(|def| def.name == name));
    let Some(def) = def else {
        read.issues.push(DocumentNodeIssue::MissingDefinition {
            name: name.map(String::from),
        });
        return read;
    };
    let definition = document_definition(document, def, &mut read.issues);
    let location = document.source_uri.as_deref().unwrap_or_default();
    // `TfGetBaseName(resolvedUri)`.
    let base_name = location.rsplit(['/', '\\']).next().unwrap_or_default();
    // The discovery result `GetShaderNodeFromAsset` makes, with the
    // metadata the parser replaces the request's with.
    // An empty requested system is the parser's (`thisShadingSystem`).
    let shading_system = if request.shading_system.is_empty() {
        Arc::from(SHADING_SYSTEM)
    } else {
        request.shading_system.clone()
    };
    let mut header = ShaderNodeHeader::new(def.name.as_str(), shading_system);
    header.name = Arc::from(base_name);
    let mut metadata = SdrMetadata::new();
    metadata.insert(node_keys::IMPLEMENTATION_NAME, def.name.as_str());
    read.nodes.push(parsed_node(
        &definition,
        header,
        metadata,
        options,
        &TokenInterner::default(),
    ));
    read
}

#[cfg(test)]
mod tests {
    use alloc::{string::String, sync::Arc, vec::Vec};

    use layerstack::{TokenInterner, Value};
    use layerstack_schemas::assets::AssetReference;
    #[cfg(feature = "materialx-attributes")]
    use layerstack_schemas::materialx::standard_library;
    use layerstack_schemas::sdr::{
        NodeOrigin, SdrMetadata, ShaderNode, ShaderPropertyType, SourceAssetRequest, node_keys,
        property_keys,
    };
    #[cfg(feature = "materialx-attributes")]
    use layerstack_schemas::sdr::{ShaderNodeRegistry, VersionFilter};

    #[cfg(feature = "materialx-attributes")]
    use super::standard_shader_nodes;
    use super::{
        DocumentNodeIssue, ShaderNodeOptions, UnresolvedInclude, shader_node_for, shader_nodes,
    };
    use crate::{Included, MtlxDocument, MtlxOptions, parse_mtlx, resolve_includes_with};

    fn find<'a>(nodes: &'a [ShaderNode], identifier: &str) -> &'a ShaderNode {
        nodes
            .iter()
            .find(|node| node.identifier() == identifier)
            .expect("a node")
    }

    fn texts(items: &[Arc<str>]) -> Vec<&str> {
        items.iter().map(|item| &**item).collect()
    }

    fn options(node: &ShaderNode, input: &str) -> Vec<(String, String)> {
        node.input(input)
            .expect("an input")
            .options()
            .iter()
            .map(|option| (String::from(&*option.name), String::from(&*option.value)))
            .collect()
    }

    #[cfg(feature = "materialx-attributes")]
    #[test]
    fn selecting_standard_nodes_preserves_full_library_names_and_ports() {
        let options = ShaderNodeOptions::default().with_primary_uv_name("uv");
        let all = standard_shader_nodes(&options);
        let ids = ["ND_UsdUVTexture_23", "ND_image_color3", "ND_image_color3"];
        let nodes = super::standard_shader_nodes_for(&ids, &options).unwrap();
        assert_eq!(nodes.len(), 2);
        assert!(
            nodes
                .iter()
                .eq(all.iter().filter(|node| ids.contains(&node.identifier())))
        );
        assert!(
            super::standard_shader_nodes_for(&[], &options)
                .unwrap()
                .is_empty()
        );
        let unknown =
            super::standard_shader_nodes_for(&["ND_image_color3", "missing", "other"], &options)
                .unwrap_err();
        assert_eq!(unknown.identifier, "missing");

        let reversed: Vec<_> = all.iter().rev().map(ShaderNode::identifier).collect();
        assert_eq!(
            super::standard_shader_nodes_for(&reversed, &options).unwrap(),
            all
        );
    }

    /// Checked by hand against the library's XML (`stdlib_defs.mtlx`,
    /// `pbrlib`, `bxdf`) and `parser.cpp`.
    #[cfg(feature = "materialx-attributes")]
    #[test]
    fn standard_nodes_read_as_usdmtlx_parses_them() {
        let nodes = standard_shader_nodes(&ShaderNodeOptions::default());
        assert_eq!(nodes.len(), standard_library().count());

        // `<nodedef name="ND_image_color3" node="image" nodegroup="texture2d">`
        let image = find(&nodes, "ND_image_color3");
        assert_eq!(image.shading_system(), "mtlx");
        assert_eq!(image.function(), "image");
        assert_eq!(image.name(), "ND_image_color3");
        assert!(!image.version().is_valid() && image.version().is_default());
        assert_eq!(image.context(), "pattern");
        assert_eq!(image.label(), "image");
        assert_eq!(image.category(), "color3");
        assert_eq!(image.metadata().get("mtlxNodeType"), Some("color3"));
        assert_eq!(image.role(), "texture");
        // `texcoord` reads `UV0` unless connected.
        assert_eq!(texts(image.primvars()), ["st"]);
        let file = image.input("file").expect("file");
        assert_eq!(*file.ty(), ShaderPropertyType::String);
        assert!(file.is_asset_identifier());
        assert_eq!(file.sdf_type().sdf_type().type_name(), "asset");
        assert_eq!(file.label(), "Filename");
        let default = image.input("default").expect("default");
        assert_eq!(*default.ty(), ShaderPropertyType::Color);
        assert_eq!(default.default_value(), Some(&Value::Vec3f([0.0; 3])));
        let texcoord = image.input("texcoord").expect("texcoord");
        assert_eq!(
            (texcoord.ty(), texcoord.array_size()),
            (&ShaderPropertyType::Float, 2)
        );
        assert_eq!(texcoord.sdf_type().sdf_type().type_name(), "float2");
        assert_eq!(texcoord.default_value(), None);
        assert_eq!(texcoord.hints().get("defaultgeomprop"), Some("UV0"));
        assert_eq!(
            options(image, "uaddressmode"),
            ["constant", "clamp", "periodic", "mirror"]
                .map(|name| (String::from(name), String::new()))
        );
        let mode = image.input("uaddressmode").expect("uaddressmode");
        assert_eq!(
            mode.default_value(),
            Some(&Value::String("periodic".into()))
        );
        let out = image.output("out").expect("out");
        assert_eq!(out.default_value(), Some(&Value::Vec3f([0.0; 3])));

        // `rotate` has a unit and no `doc`: its help names the unit.
        let colorimage = find(&nodes, "ND_gltf_colorimage");
        let rotate = colorimage.input("rotate").expect("rotate");
        assert_eq!(rotate.help(), "Unit is degree.");
        assert_eq!(rotate.page(), "Image");
        let hints: Vec<_> = rotate.hints().iter().collect();
        assert_eq!(
            hints,
            [
                ("uimax", "360"),
                ("uimin", "0"),
                ("unit", "degree"),
                ("unittype", "angle")
            ]
        );

        // `enum="OPAQUE, MASK, BLEND" enumvalues="0, 1, 2"`; `version="2.0.1"`
        // is no Sdr version.
        let gltf = find(&nodes, "ND_gltf_pbr_surfaceshader");
        assert_eq!(gltf.context(), "surface");
        assert!(!gltf.version().is_valid() && gltf.version().is_default());
        assert_eq!(
            options(gltf, "alpha_mode"),
            [("OPAQUE", "0"), ("MASK", "1"), ("BLEND", "2")]
                .map(|(name, value)| (String::from(name), String::from(value)))
        );

        // Versions of a node share the shortest name along `inherit`.
        let texture = find(&nodes, "ND_UsdUVTexture_23");
        assert_eq!(texture.name(), "ND_UsdUVTexture");
        assert_eq!(texture.version().text(), "2.3");
        assert!(texture.version().is_default());
        let older = find(&nodes, "ND_UsdUVTexture");
        assert_eq!(older.version().text(), "2.2");
        assert!(!older.version().is_default());
        let surface = find(&nodes, "ND_standard_surface_surfaceshader");
        let inputs: Vec<&str> = surface.inputs().take(3).map(|input| input.name()).collect();
        // Its own inputs first, then those of `ND_standard_surface_surfaceshader_100`.
        assert_eq!(inputs, ["base", "base_color", "diffuse_roughness"]);
        assert_eq!(
            find(&nodes, "ND_standard_surface_surfaceshader_100").name(),
            "ND_standard_surface_surfaceshader"
        );
        let thin = surface.input("thin_walled").expect("thin_walled");
        assert_eq!(*thin.ty(), ShaderPropertyType::Other("bool".into()));
        assert_eq!(thin.sdf_type().sdf_type().type_name(), "bool");
        assert_eq!(thin.default_value(), Some(&Value::Bool(false)));
        assert_eq!(
            surface.output("out").map(|out| out.ty().clone()),
            Some(ShaderPropertyType::Terminal)
        );

        // `ND_geompropvalue*` reads the primvar its `geomprop` names.
        let reader = find(&nodes, "ND_geompropvalue_vector2");
        assert_eq!(texts(reader.additional_primvar_properties()), ["geomprop"]);

        // `matrix33` has only an Sdf type, which keeps its default.
        let constant = find(&nodes, "ND_constant_matrix33");
        let value = constant.input("value").expect("value");
        assert_eq!(value.sdf_type().sdf_type().type_name(), "matrix3d");
        assert_eq!(
            value.metadata().get(property_keys::SDR_USD_DEFINITION_TYPE),
            Some("matrix3d")
        );
        assert!(matches!(value.default_value(), Some(Value::Matrix3d(_))));

        // `ND_artistic_ior` authors `colorspace="lin_rec709"`, which the
        // library document (no color space of its own) keeps.
        let artistic = find(&nodes, "ND_artistic_ior");
        assert_eq!(
            artistic
                .input("reflectivity")
                .and_then(|input| input.metadata().get(property_keys::COLORSPACE)),
            Some("lin_rec709")
        );
        // An output's `defaultinput`, a flag in Sdr's metadata.
        let dot = find(&nodes, "ND_dot_float");
        assert!(dot.output("out").is_some_and(|out| out.is_default_input()));

        // Each names the library file that defines it.
        assert_eq!(
            find(&nodes, "ND_image_color3").origin(),
            &NodeOrigin::Bundled {
                library: Arc::from("MaterialX"),
                version: Arc::from("1.39.5"),
                relative_path: Arc::from("libraries/stdlib/stdlib_defs.mtlx"),
            }
        );
        assert!(nodes.iter().all(|node| matches!(
            node.origin(),
            NodeOrigin::Bundled { relative_path, .. } if relative_path.starts_with("libraries/")
        )));

        // The registry tells versions apart by name.
        let mut registry = ShaderNodeRegistry::new();
        let update = registry.register_all(nodes);
        assert!(update.conflicts.is_empty(), "{:?}", update.conflicts);
        let default = registry
            .node_by_name("ND_UsdUVTexture", &["mtlx"], VersionFilter::DefaultOnly)
            .expect("the default version");
        assert_eq!(default.identifier(), "ND_UsdUVTexture_23");
    }

    #[test]
    fn document_nodes_read_as_usdmtlx_parses_them() {
        let mut document = parse_mtlx(
            r#"<materialx version="1.39" colorspace="lin_rec709">
  <nodedef name="ND_ramp_base" node="ramp" version="1">
    <input name="mode" type="vector2" value="0, 0" enum="low, high" enumvalues="0, 0, 1, 1" />
    <input name="tint" type="color3" value="1, 1, 1" colorspace="lin_rec709" />
    <output name="out" type="color3" />
  </nodedef>
  <nodedef name="ND_ramp_newer" node="ramp" version="2" isdefaultversion="true" inherit="ND_ramp_base"
           nodegroup="texture3d" target="glsl" internalgeomprops="UV0, Pref">
    <input name="tint" type="color3" value="0.5, 0.5, 0.5" colorspace="srgb_texture" target="osl"
           enum="a,b,c" enumvalues="1,2" />
    <input name="count" type="integer" value="3" unit="meter" doc="How many." />
    <input name="names" type="geomname" value="body" />
    <output name="out" type="color3" defaultinput="tint" default="0, 0, 0" />
  </nodedef>
  <nodedef name="ND_tinted" node="tinted" colorspace="srgb_texture">
    <input name="shade" type="color3" value="1, 1, 1" colorspace="srgb_texture" />
    <input name="stops" type="color3array" value="0, 0, 0, 1, 1, 1" />
    <output name="out" type="color3" />
  </nodedef>
  <nodegraph name="NG_ramp" nodedef="ND_ramp_newer">
    <geompropvalue name="reader" type="vector2"><input name="geomprop" type="string" value="uv1" /></geompropvalue>
    <image name="texture" type="color3" />
    <output name="out" type="color3" nodename="texture" />
  </nodegraph>
</materialx>"#,
        )
        .expect("a document");
        document.source_uri = Some(String::from("ramps.mtlx"));
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        assert!(read.issues.is_empty() && read.unresolved_includes.is_empty());
        let nodes = read.nodes;
        assert_eq!(nodes.len(), 3);
        let newer = find(&nodes, "ND_ramp_newer");
        assert_eq!(newer.name(), "ND_ramp_base");
        assert_eq!(newer.version().text(), "2");
        assert!(newer.version().is_default());
        assert_eq!(newer.definition_uri(), "ramps.mtlx");
        assert_eq!(
            newer.origin(),
            &NodeOrigin::File {
                uri: Arc::from("ramps.mtlx")
            }
        );
        assert_eq!(newer.role(), "texture");
        assert_eq!(newer.metadata().get("__SDR__target"), Some("glsl"));
        // The graph's `geompropvalue` (a texture coordinate, so the image
        // adds none), then `internalgeomprops`.
        assert_eq!(texts(newer.primvars()), ["uv1", "st", "Pref"]);
        // Its own inputs, then the inherited `mode`.
        let names: Vec<&str> = newer.inputs().map(|input| input.name()).collect();
        assert_eq!(names, ["tint", "count", "names", "mode"]);
        let tint = newer.input("tint").expect("tint");
        assert_eq!(
            tint.metadata().get(property_keys::COLORSPACE),
            Some("srgb_texture")
        );
        assert_eq!(tint.metadata().get(property_keys::TARGET), Some("osl"));
        // Values that do not match the labels are dropped.
        assert_eq!(
            options(newer, "tint"),
            ["a", "b", "c"].map(|name| (String::from(name), String::new()))
        );
        // Vector values split by their commas are grouped back.
        assert_eq!(
            options(newer, "mode"),
            [("low", "0, 0"), ("high", "1, 1")]
                .map(|(name, value)| (String::from(name), String::from(value)))
        );
        let count = newer.input("count").expect("count");
        assert_eq!(count.help(), "How many.");
        assert_eq!(count.default_value(), Some(&Value::Int(3)));
        // `geomname` is Sdf's `string`, with no default.
        let geometry = newer.input("names").expect("names");
        assert_eq!(*geometry.ty(), ShaderPropertyType::String);
        assert_eq!(geometry.default_value(), None);
        let out = newer.output("out").expect("out");
        assert!(out.is_default_input());
        assert_eq!(out.default_value(), Some(&Value::Vec3f([0.0; 3])));

        // The document's own color space is not repeated.
        let base = find(&nodes, "ND_ramp_base");
        assert_eq!(
            base.input("tint")
                .and_then(|tint| tint.metadata().get(property_keys::COLORSPACE)),
            None
        );
        assert!(!base.version().is_default());
        assert_eq!(base.context(), "pattern");
        // Nor the definition's: the color space an input repeats is its
        // `<nodedef>`'s active one.
        let tinted = find(&nodes, "ND_tinted");
        assert_eq!(
            tinted
                .input("shade")
                .and_then(|shade| shade.metadata().get(property_keys::COLORSPACE)),
            None
        );
        // `MaterialX` has no value type for `color3array`: its default
        // stays text, as `_GetUsdValue` keeps it, and the Sdf default is
        // the empty `color3f[]`.
        let stops = tinted.input("stops").expect("stops");
        assert_eq!(
            stops.default_value(),
            Some(&Value::String(Arc::from("0, 0, 0, 1, 1, 1")))
        );
        assert_eq!(
            stops
                .sdf_default_text()
                .and_then(Value::array_ref)
                .map(|array| array.len()),
            Some(0)
        );
    }

    /// `GetContext` (`parser.cpp`): the document's `<typedef>` with
    /// `semantic="shader"` and a context, then the standard library's,
    /// then `pattern`.
    #[test]
    fn document_typedefs_give_the_context_first() {
        let document = parse_mtlx(
            r#"<materialx version="1.39">
  <typedef name="toonshader" semantic="shader" context="toon" />
  <typedef name="surfaceshader" semantic="shader" context="lit" />
  <typedef name="displacementshader" semantic="shader" />
  <typedef name="lightshader" semantic="color" context="ignored" />
  <nodedef name="ND_toon" node="toon"><output name="out" type="toonshader" /></nodedef>
  <nodedef name="ND_lit" node="lit"><output name="out" type="surfaceshader" /></nodedef>
  <nodedef name="ND_bump" node="bump"><output name="out" type="displacementshader" /></nodedef>
  <nodedef name="ND_lamp" node="lamp"><output name="out" type="lightshader" /></nodedef>
  <nodedef name="ND_fog" node="fog"><output name="out" type="volumeshader" /></nodedef>
  <nodedef name="ND_mask" node="mask"><output name="out" type="float" /></nodedef>
</materialx>"#,
        )
        .expect("a document");
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        let contexts: Vec<&str> = read.nodes.iter().map(ShaderNode::context).collect();
        assert_eq!(
            contexts,
            ["toon", "lit", "displacement", "light", "volume", "pattern"]
        );
    }

    /// `AddProperty` keeps an output's `colorspace` too, when it differs
    /// from the active color space of the `<nodedef>` declaring it.
    #[test]
    fn outputs_keep_their_color_space() {
        let document = parse_mtlx(
            r#"<materialx version="1.39" colorspace="lin_rec709">
  <nodedef name="ND_base" node="base" colorspace="acescg">
    <output name="out" type="color3" colorspace="acescg" />
    <output name="raw" type="color3" colorspace="srgb_texture" />
  </nodedef>
  <nodedef name="ND_child" node="child" inherit="ND_base">
    <output name="extra" type="color3" colorspace="acescg" />
  </nodedef>
</materialx>"#,
        )
        .expect("a document");
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        let color_space = |node: &str, output: &str| {
            find(&read.nodes, node)
                .output(output)
                .and_then(|output| output.metadata().get(property_keys::COLORSPACE))
                .map(String::from)
        };
        assert_eq!(color_space("ND_base", "out"), None);
        assert_eq!(
            color_space("ND_base", "raw").as_deref(),
            Some("srgb_texture")
        );
        // The child's own output against the document's color space; the
        // inherited ones against their declaring definition's.
        assert_eq!(color_space("ND_child", "extra").as_deref(), Some("acescg"));
        assert_eq!(color_space("ND_child", "out"), None);
        assert_eq!(
            color_space("ND_child", "raw").as_deref(),
            Some("srgb_texture")
        );
    }

    /// `NodeDef::getImplementation` resolves an `<implementation
    /// nodegraph>` to its graph, whose nodes give primvars; the primary UV
    /// set's name is an option; and a lone empty primvar is no `primvars`.
    #[test]
    fn graph_primvars_follow_the_definitions_implementation() {
        let document = parse_mtlx(
            r#"<materialx version="1.39">
  <nodedef name="ND_linked" node="linked" internalgeomprops="UV0">
    <input name="uv" type="vector2" defaultgeomprop="UV0" />
    <output name="out" type="color3" />
  </nodedef>
  <implementation name="IM_linked" nodedef="ND_linked" nodegraph="NG_linked" />
  <nodegraph name="NG_linked">
    <texcoord name="coords" type="vector2" />
    <output name="out" type="color3" nodename="coords" />
  </nodegraph>
  <nodedef name="ND_coded" node="coded">
    <input name="uv" type="vector2" defaultgeomprop="UV0" />
    <output name="out" type="color3" />
  </nodedef>
  <implementation name="IM_coded" nodedef="ND_coded" file="coded.glsl" target="genglsl" />
  <nodegraph name="NG_coded" nodedef="ND_coded">
    <geompropvalue name="reader" type="float"><input name="geomprop" type="string" value="mask" /></geompropvalue>
    <output name="out" type="color3" nodename="reader" />
  </nodegraph>
  <nodedef name="ND_reader" node="reader">
    <input name="name" type="string" value="" />
    <output name="out" type="float" />
  </nodedef>
  <nodegraph name="NG_reader" nodedef="ND_reader">
    <geompropvalue name="reader" type="float"><input name="geomprop" type="string" interfacename="name" /></geompropvalue>
    <output name="out" type="float" nodename="reader" />
  </nodegraph>
</materialx>"#,
        )
        .expect("a document");
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        // The graph's `texcoord`, then `internalgeomprops`; the input's
        // `UV0` adds nothing once the graph read a texture coordinate.
        assert_eq!(
            texts(find(&read.nodes, "ND_linked").primvars()),
            ["st", "st"]
        );
        // Implemented first by source code: only the input's `UV0`.
        assert_eq!(texts(find(&read.nodes, "ND_coded").primvars()), ["st"]);
        let reader = find(&read.nodes, "ND_reader");
        assert_eq!(reader.metadata().get(node_keys::PRIMVARS), None);

        let uv = ShaderNodeOptions::default().with_primary_uv_name("uv0");
        let read = shader_nodes(&document, &uv);
        assert_eq!(
            texts(find(&read.nodes, "ND_linked").primvars()),
            ["uv0", "uv0"]
        );
        assert_eq!(texts(find(&read.nodes, "ND_coded").primvars()), ["uv0"]);
    }

    #[cfg(feature = "materialx-attributes")]
    /// The library's node-graph implementations give primvars as a
    /// document's do: `NG_latlongimage` and the triplanar projections'
    /// graphs read an image with no texture coordinate, so the primary UV
    /// set comes before `internalgeomprops`; `IMP_UsdPrimvarReader_float`'s
    /// `geompropvalue` reads its interface, so it gives no name.
    #[test]
    fn standard_nodes_read_their_node_graphs() {
        let nodes = standard_shader_nodes(&ShaderNodeOptions::default());
        assert_eq!(texts(find(&nodes, "ND_latlongimage").primvars()), ["st"]);
        assert_eq!(
            texts(find(&nodes, "ND_triplanarprojection_color3").primvars()),
            ["st", "Pobject", "Nobject"]
        );
        let reader = find(&nodes, "ND_UsdPrimvarReader_float");
        assert_eq!(reader.metadata().get(node_keys::PRIMVARS), None);
        let uv = ShaderNodeOptions::default().with_primary_uv_name("uv0");
        let nodes = standard_shader_nodes(&uv);
        assert_eq!(texts(find(&nodes, "ND_latlongimage").primvars()), ["uv0"]);
    }

    #[cfg(feature = "materialx-attributes")]
    #[test]
    fn the_primary_uv_set_is_an_option_for_the_standard_library() {
        let uv = ShaderNodeOptions::default().with_primary_uv_name("uv0");
        let nodes = standard_shader_nodes(&uv);
        assert_eq!(
            texts(find(&nodes, "ND_texcoord_vector2").primvars()),
            ["uv0"]
        );
        assert_eq!(texts(find(&nodes, "ND_image_color3").primvars()), ["uv0"]);
    }

    /// A document's unmerged includes are reported, as are the inherited
    /// ports its definitions cannot see.
    #[test]
    fn documents_report_what_their_nodes_may_lack() {
        let document = parse_mtlx(
            r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="base.mtlx" />
  <nodedef name="ND_child" node="child" inherit="ND_base">
    <input name="gain" type="float" value="1" />
    <output name="out" type="float" />
  </nodedef>
  <nodedef name="ND_a" node="loop" inherit="ND_b"><output name="out" type="float" /></nodedef>
  <nodedef name="ND_b" node="loop" inherit="ND_a"><input name="x" type="float" /></nodedef>
</materialx>"#,
        )
        .expect("a document");
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        assert_eq!(
            read.unresolved_includes,
            [UnresolvedInclude {
                document: None,
                href: String::from("base.mtlx"),
            }]
        );
        assert_eq!(
            read.issues,
            [
                DocumentNodeIssue::UnknownInherit {
                    node_def: String::from("ND_child"),
                    inherit: String::from("ND_base"),
                },
                DocumentNodeIssue::CyclicInherit {
                    node_def: String::from("ND_a"),
                },
                DocumentNodeIssue::CyclicInherit {
                    node_def: String::from("ND_b"),
                },
            ]
        );
        let names: Vec<&str> = find(&read.nodes, "ND_a")
            .inputs()
            .map(|input| input.name())
            .collect();
        assert_eq!(names, ["x"]);
    }

    /// `document` at `uri`, its includes read from `files`.
    fn with_includes(document: &str, uri: &str, files: &[(&str, &str)]) -> MtlxDocument {
        let mut document = parse_mtlx(document).expect("a document");
        document.source_uri = Some(String::from(uri));
        resolve_includes_with(&mut document, &MtlxOptions::default(), |include| {
            Ok(files
                .iter()
                .find(|(name, _)| *name == include.href)
                .map(|(name, text)| Included::new(*name, *text)))
        })
        .expect("includes");
        document
    }

    /// Every include not supplied is reported, however deep, naming the
    /// document that includes it.
    #[test]
    fn unresolved_includes_name_their_including_document() {
        let include = |hrefs: &[&str]| {
            let mut text = String::from(
                r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">"#,
            );
            for href in hrefs {
                text.push_str(&alloc::format!(r#"<xi:include href="{href}" />"#));
            }
            text + "</materialx>"
        };
        let (a, c) = (include(&["b.mtlx", "c.mtlx"]), include(&[]));
        let document = with_includes(
            &include(&["a.mtlx", "d.mtlx"]),
            "/x/main.mtlx",
            &[("a.mtlx", &a), ("c.mtlx", &c)],
        );
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        let unresolved = |document: &str, href: &str| UnresolvedInclude {
            document: Some(String::from(document)),
            href: String::from(href),
        };
        assert_eq!(
            read.unresolved_includes,
            [
                unresolved("a.mtlx", "b.mtlx"),
                unresolved("/x/main.mtlx", "d.mtlx")
            ]
        );
    }

    /// An included definition is named by the include anchored to the
    /// document, as `usdMtlx` anchors it: two documents including
    /// `lib.mtlx` from two directories include two documents. The first
    /// `<nodedef>` of a name is kept, the include's before the document's,
    /// as `MaterialX` reads them.
    #[test]
    fn included_definitions_are_anchored_and_named_once() {
        let library = r#"<materialx version="1.39">
  <nodedef name="ND_dup" node="included"><output name="out" type="float" /></nodedef>
</materialx>"#;
        let document = r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib.mtlx" />
  <nodedef name="ND_dup" node="own"><output name="out" type="float" /></nodedef>
  <nodedef name="ND_twice" node="first"><output name="out" type="float" /></nodedef>
  <nodedef name="ND_twice" node="second"><output name="out" type="float" /></nodedef>
</materialx>"#;
        let options = ShaderNodeOptions::default();
        let origin = |uri: &str| NodeOrigin::File {
            uri: Arc::from(uri),
        };
        let read = shader_nodes(
            &with_includes(document, "/x/main.mtlx", &[("lib.mtlx", library)]),
            &options,
        );
        let nodes: Vec<(&str, &str)> = read
            .nodes
            .iter()
            .map(|node| (node.identifier(), node.function()))
            .collect();
        assert_eq!(nodes, [("ND_dup", "included"), ("ND_twice", "first")]);
        let dup = find(&read.nodes, "ND_dup");
        assert_eq!(dup.definition_uri(), "/x/lib.mtlx");
        assert_eq!(dup.origin(), &origin("/x/lib.mtlx"));
        let dotted = document.replace("\"lib.mtlx\"", "\"./lib.mtlx\"");
        let other = shader_nodes(
            &with_includes(&dotted, "/y/main.mtlx", &[("./lib.mtlx", library)]),
            &options,
        );
        assert_eq!(
            find(&other.nodes, "ND_dup").origin(),
            &origin("/y/lib.mtlx")
        );
    }

    /// `usdMtlx` joins a `filename` value to its active `fileprefix`
    /// (`mx::flattenFilenames`) unless it is absolute.
    #[test]
    fn filename_defaults_take_their_file_prefix() {
        let document = parse_mtlx(
            r#"<materialx version="1.39" fileprefix="textures/">
  <nodedef name="ND_tex" node="tex">
    <input name="file" type="filename" value="a.exr" />
    <input name="absolute" type="filename" value="/abs/b.exr" />
    <output name="out" type="color3" />
  </nodedef>
</materialx>"#,
        )
        .expect("a document");
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        assert!(read.issues.is_empty());
        let node = &read.nodes[0];
        let tokens = TokenInterner::default();
        let default = |name: &str| {
            node.input(name)
                .and_then(|input| input.sdf_default_value(&tokens))
        };
        assert_eq!(
            default("file"),
            Some(Value::Asset(Arc::from("textures/a.exr")))
        );
        assert_eq!(
            default("absolute"),
            Some(Value::Asset(Arc::from("/abs/b.exr")))
        );
    }

    /// A document older than 1.39 is read as written, and says so.
    #[test]
    fn an_older_document_is_reported() {
        let document = parse_mtlx(
            r#"<materialx version="1.36">
  <nodedef name="ND_f" node="f" type="float"><input name="gain" type="float" /></nodedef>
</materialx>"#,
        )
        .expect("a document");
        let read = shader_nodes(&document, &ShaderNodeOptions::default());
        assert_eq!(read.nodes[0].outputs().count(), 0);
        assert_eq!(
            read.issues,
            [DocumentNodeIssue::OlderVersion {
                version: String::from("1.36")
            }]
        );
    }

    fn request(sub_identifier: Option<&str>) -> SourceAssetRequest {
        let mut sdr_metadata = SdrMetadata::new();
        sdr_metadata.insert(node_keys::ROLE, "requested");
        SourceAssetRequest {
            asset: AssetReference {
                asset_path: String::from("./lib/glow.mtlx"),
                source: None,
            },
            authoring_layer: Some(Arc::from("/scene/shot.usda")),
            anchored_identifier: None,
            sub_identifier: sub_identifier.map(Arc::from),
            shading_system: Arc::from("mtlx"),
            sdr_metadata,
        }
    }

    /// `GetShaderNodeFromAsset` and `UsdMtlxParserPlugin::ParseShaderNode`:
    /// the sub-identifier names the definition; the discovery result names
    /// the node after the file, with no function, an invalid version and
    /// `__SDR__implementationName` as its only metadata, replacing the
    /// request's.
    #[test]
    fn a_source_asset_request_names_its_definition() {
        let mut document = parse_mtlx(
            r#"<materialx version="1.39">
  <nodedef name="ND_glow" node="glow" version="2" isdefaultversion="true" nodegroup="texture2d">
    <input name="strength" type="float" value="0.5" />
    <output name="out" type="color3" />
  </nodedef>
  <nodedef name="ND_glow_v3" node="glow" version="3" inherit="ND_glow" />
</materialx>"#,
        )
        .expect("a document");
        document.source_uri = Some(String::from("/assets/lib/glow.mtlx"));
        let options = ShaderNodeOptions::default();
        let read = shader_node_for(&document, &request(Some("ND_glow_v3")), &options);
        assert!(read.issues.is_empty(), "{:?}", read.issues);
        let [node] = read.nodes.as_slice() else {
            panic!("one node: {:?}", read.nodes);
        };
        assert_eq!(node.identifier(), "ND_glow_v3");
        assert_eq!(node.name(), "glow.mtlx");
        assert_eq!(node.function(), "");
        assert!(!node.version().is_valid() && !node.version().is_default());
        assert_eq!(node.shading_system(), "mtlx");
        assert_eq!(node.definition_uri(), "/assets/lib/glow.mtlx");
        assert_eq!(
            node.metadata().get(node_keys::IMPLEMENTATION_NAME),
            Some("ND_glow_v3")
        );
        // `ParseElement` still reads the definition: its own label (its
        // `nodegroup` is not inherited) and the inherited input. The
        // request's role is gone: the role falls back to the name.
        assert_eq!(node.label(), "glow");
        assert_eq!(node.role(), "glow.mtlx");
        assert_eq!(
            node.input("strength").map(|input| input.name()),
            Some("strength")
        );

        // No system asked for is the parser's, `mtlx`.
        let mut any = request(Some("ND_glow"));
        any.shading_system = Arc::from("");
        let read = shader_node_for(&document, &any, &options);
        assert_eq!(read.nodes[0].shading_system(), "mtlx");

        for (name, expected) in [(None, None), (Some("ND_missing"), Some("ND_missing"))] {
            let read = shader_node_for(&document, &request(name), &options);
            assert!(read.nodes.is_empty());
            assert_eq!(
                read.issues,
                [DocumentNodeIssue::MissingDefinition {
                    name: expected.map(String::from),
                }]
            );
        }
    }
}

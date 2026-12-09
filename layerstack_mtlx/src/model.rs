// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Parsed `MaterialX` document intermediate representation (IR).
//!
//! Represents the XML elements of a `.mtlx` file (`MaterialX` 1.38/1.39) cleanly
//! before lowering to a [`layerstack::Layer`].

use alloc::{string::String, vec::Vec};

use crate::error::MtlxDiagnostic;

/// A parsed `MaterialX` (`.mtlx`) document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MtlxDocument {
    /// Where the document was read from, as `MaterialX`'s
    /// `Element::getSourceUri` records it: the layer identifier for a
    /// document [`MtlxFileFormat`](crate::MtlxFileFormat) reads, `None` for
    /// text parsed without one. Set it before [`translate_document`] when the
    /// document has a location; translation authors it as the source asset
    /// of local custom nodes ([`NodeDef::source_uri`]).
    ///
    /// [`translate_document`]: crate::translate_document
    pub source_uri: Option<String>,
    /// Declared `version` attribute on `<materialx>` (for example `"1.39"`),
    /// after the upgrade a 1.38 document is read with: `"1.39"` then.
    pub version: Option<String>,
    /// The `version` a document was written with when reading upgraded it
    /// from `MaterialX` 1.38 to 1.39, as `MaterialX`'s reader does
    /// (`Document::upgradeVersion`); `None` for a document read as
    /// written. Documents older than 1.38 are read as written.
    pub upgraded_from: Option<String>,
    /// Warnings from reading the XML, such as a namespace prefix used
    /// without a declaration; translation reports them first in
    /// [`MtlxReadResult::diagnostics`](crate::MtlxReadResult::diagnostics).
    pub diagnostics: Vec<MtlxDiagnostic>,
    /// Document-level `colorspace` attribute (for example `"lin_rec709"`).
    pub color_space: Option<String>,
    /// Document-level `cms` (color management system) attribute (for example
    /// `"ocio"`).
    pub cms: Option<String>,
    /// Document-level `cmsconfig` (color management configuration URI) attribute.
    pub cms_config: Option<String>,
    /// Document-level `fileprefix` attribute.
    pub file_prefix: Option<String>,
    /// Document-level `namespace` attribute.
    pub namespace: Option<String>,
    /// `<xi:include href="..." />` directives encountered in document order.
    pub includes: Vec<IncludeDirective>,
    /// `<typedef>` declarations in document order.
    pub type_defs: Vec<TypeDef>,
    /// `<nodedef>` declarations in document order.
    pub node_defs: Vec<NodeDef>,
    /// Top-level `<nodegraph>` elements in document order.
    pub node_graphs: Vec<NodeGraph>,
    /// What implements the document's node definitions, in document order:
    /// each `<implementation>` element, and each `<nodegraph>` with a
    /// `nodedef` attribute. `MaterialX` gathers the same elements, in the
    /// same order, for `NodeDef::getImplementation`
    /// ([`Self::node_def_implementation`]).
    pub implementations: Vec<Implementation>,
    /// Top-level shader and material nodes (such as `<standard_surface>`,
    /// `<open_pbr_surface>`, `<surfacematerial>`, `<volumematerial>`).
    pub nodes: Vec<ShaderNode>,
    /// Top-level `<output>` elements in document order: the outputs of the
    /// implicit node graph OpenUSD's `usdMtlx` makes of the document's
    /// top-level nodes (`_NodeGraphBuilder::_ConnectTerminals` over the
    /// document).
    pub outputs: Vec<PortOutput>,
    /// Top-level `<look>` elements in document order.
    pub looks: Vec<Look>,
    /// Top-level `<collection>` elements in document order.
    pub collections: Vec<Collection>,
    /// Top-level `<propertyset>` elements in document order.
    pub property_sets: Vec<PropertySet>,
    /// Top-level `<variantset>` elements in document order.
    pub variant_sets: Vec<VariantSet>,
}

impl MtlxDocument {
    /// Merges elements from an included `MaterialX` document into `self`.
    ///
    /// Included `<typedef>`, `<nodedef>`, `<nodegraph>`, `<implementation>`,
    /// node, `<output>`, `<look>`, `<collection>`,
    /// `<propertyset>`, and `<variantset>` entries are prepended, as
    /// `MaterialX` imports a document's includes ahead of its own elements.
    /// Both are kept: reading a document with its includes
    /// ([`crate::parse_mtlx_with_includes`]) drops an element named as one
    /// read before it, as `MaterialX`'s `importLibrary` does.
    /// Included `<nodedef>`s without a [`NodeDef::source_uri`] take the
    /// included document's [`MtlxDocument::source_uri`], as `MaterialX`'s
    /// `Document::importLibrary` keeps each element's source.
    pub fn merge_include(&mut self, mut included: Self) {
        if let Some(uri) = &included.source_uri {
            for def in &mut included.node_defs {
                def.source_uri.get_or_insert_with(|| uri.clone());
            }
        }
        included.type_defs.append(&mut self.type_defs);
        self.type_defs = included.type_defs;

        included.node_defs.append(&mut self.node_defs);
        self.node_defs = included.node_defs;

        included.node_graphs.append(&mut self.node_graphs);
        self.node_graphs = included.node_graphs;

        included.implementations.append(&mut self.implementations);
        self.implementations = included.implementations;

        included.nodes.append(&mut self.nodes);
        self.nodes = included.nodes;

        included.outputs.append(&mut self.outputs);
        self.outputs = included.outputs;

        included.looks.append(&mut self.looks);
        self.looks = included.looks;

        included.collections.append(&mut self.collections);
        self.collections = included.collections;

        included.property_sets.append(&mut self.property_sets);
        self.property_sets = included.property_sets;

        included.variant_sets.append(&mut self.variant_sets);
        self.variant_sets = included.variant_sets;
    }

    /// What implements the `<nodedef>` named `node_def`, as `MaterialX`'s
    /// `NodeDef::getImplementation()` (no target) finds it: the first of
    /// [`Self::implementations`] naming it, whatever its target. Unlike a
    /// renderer's lookup, it does not prefer a target's implementation.
    ///
    /// `MaterialX` 1.39.5: `source/MaterialXCore/Definition.cpp`
    /// (`NodeDef::getImplementation`) and `Document.cpp`
    /// (`Document::getMatchingImplementations`).
    #[must_use]
    pub fn node_def_implementation(&self, node_def: &str) -> Option<&Implementation> {
        self.implementations
            .iter()
            .find(|implementation| implementation.node_def.as_deref() == Some(node_def))
    }

    /// The node graph that implements the `<nodedef>` named `node_def`:
    /// its implementation ([`Self::node_def_implementation`]) when that is
    /// a `<nodegraph>`, or an `<implementation nodegraph="...">` naming a
    /// graph of the document, which `NodeDef::getImplementation` resolves
    /// to the graph. `None` when it is implemented by source code, or not
    /// at all.
    #[must_use]
    pub fn node_def_graph(&self, node_def: &str) -> Option<&NodeGraph> {
        let graph = match &self.node_def_implementation(node_def)?.source {
            ImplementationSource::NodeGraph(name) | ImplementationSource::LinkedNodeGraph(name) => {
                name
            }
            ImplementationSource::Code { .. } => return None,
        };
        self.node_graphs.iter().find(|other| other.name == *graph)
    }

    /// The `<nodedef>` the node graph `graph` implements, as `MaterialX`'s
    /// `NodeGraph::getNodeDef` finds it: the definition its `nodedef`
    /// attribute names, when the document declares it; else the one the
    /// last `<implementation nodegraph="...">` naming the graph names.
    /// `None` when neither names a definition of the document.
    ///
    /// `MaterialX` 1.39.5: `source/MaterialXCore/Node.cpp`
    /// (`NodeGraph::getNodeDef`).
    #[must_use]
    pub fn node_graph_definition(&self, graph: &NodeGraph) -> Option<&NodeDef> {
        let find = |name: &str| self.node_defs.iter().find(|def| def.name == name);
        if let Some(def) = graph.node_def.as_deref().and_then(find) {
            return Some(def);
        }
        self.implementations
            .iter()
            .rfind(|implementation| {
                matches!(
                    &implementation.source,
                    ImplementationSource::LinkedNodeGraph(name) if *name == graph.name
                )
            })
            .and_then(|implementation| implementation.node_def.as_deref())
            .and_then(find)
    }
}

/// An `<xi:include href="..." />` directive inside a `MaterialX` document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncludeDirective {
    /// Referenced relative or absolute `.mtlx` path.
    pub href: String,
    /// Whether [`resolve_includes_with`](crate::resolve_includes_with)
    /// merged the included document, and every document it includes, into
    /// this one. Translation keeps a node no known `<nodedef>` matches while
    /// any include is unmerged, since that include may define it.
    pub merged: bool,
    /// The included document's own `<xi:include>`s, once
    /// [`resolve_includes_with`](crate::resolve_includes_with) read it;
    /// empty before, or when the loader did not supply it.
    pub includes: Vec<Self>,
}

/// A `<typedef>` element declaring a `MaterialX` data type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeDef {
    /// The type's name (for example `"surfaceshader"`).
    pub name: String,
    /// Optional `semantic="..."` (for example `"shader"` or `"color"`).
    pub semantic: Option<String>,
    /// Optional `context="..."`: the shading context of a type with
    /// `semantic="shader"` (for example `"surface"`).
    pub context: Option<String>,
}

/// A `<nodedef>` element declaring a `MaterialX` node interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeDef {
    /// Unique `NodeDef` name (for example `"ND_standard_surface_surfaceshader"`).
    pub name: String,
    /// Node category name (for example `"standard_surface"`).
    pub node: Option<String>,
    /// Optional `nodegroup` classification (for example `"pbr"` or `"texture2d"`).
    pub node_group: Option<String>,
    /// Optional parent `<nodedef>` name inherited via `inherit="..."`.
    pub inherit: Option<String>,
    /// Legacy shorthand output `type="..."` when no `<output>` child is given.
    pub type_name: Option<String>,
    /// Optional `version="..."`, compared with a node's own `version` when
    /// choosing its definition.
    pub version: Option<String>,
    /// Whether `isdefaultversion="true"` marks this as its node's default
    /// version, which a node without a `version` may choose. `MaterialX`'s
    /// `Node::getNodeDef` takes the first definition without a `version`
    /// just as readily, so the flag decides only among definitions that
    /// all have one (`NodeDef::isVersionCompatible`, and OpenUSD's
    /// `_FindMatchingNodeDef` after it).
    pub is_default_version: bool,
    /// The `namespace` in scope (`Element::getQualifiedName`): the
    /// element's own, else that of the nearest element above it with one
    /// (its node graph, the document). A definition of `node="n"` with
    /// namespace `ns` defines the category `ns:n`, as `MaterialX` indexes
    /// it; a node's category is looked up qualified with its namespace,
    /// then as written (`Node::getNodeDef`).
    pub namespace: Option<String>,
    /// Optional `target="..."`: the renderers (comma or space separated) the
    /// definition is for; `None` for all.
    pub target: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
    /// The active color space: its own non-empty `colorspace`, else its
    /// document's (`Element::getActiveColorSpace`).
    pub color_space: Option<String>,
    /// Optional `internalgeomprops="..."`: the geometric properties (comma
    /// separated) its implementation reads without an input naming them.
    pub internal_geom_props: Option<String>,
    /// Declared input ports.
    pub inputs: Vec<PortInput>,
    /// Declared output ports.
    pub outputs: Vec<PortOutput>,
    /// The document this definition was read from when it differs from the
    /// one being translated, such as an `<xi:include>`d file
    /// ([`MtlxDocument::merge_include`]); `None` for a definition of the
    /// document itself.
    pub source_uri: Option<String>,
}

/// An element that implements a `<nodedef>`
/// ([`MtlxDocument::implementations`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Implementation {
    /// The element's name: the `<implementation>`'s, or the `<nodegraph>`'s.
    pub name: String,
    /// The `<nodedef>` it implements (`nodedef="..."`); `None` for an
    /// `<implementation>` without one.
    pub node_def: Option<String>,
    /// Optional `target="..."`: the renderer the implementation is for;
    /// `None` for all.
    pub target: Option<String>,
    /// What the implementation is.
    pub source: ImplementationSource,
}

/// What an [`Implementation`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImplementationSource {
    /// A `<nodegraph nodedef="...">`, this graph of
    /// [`MtlxDocument::node_graphs`].
    NodeGraph(String),
    /// An `<implementation nodegraph="...">`, which names the graph that
    /// implements the definition.
    LinkedNodeGraph(String),
    /// An `<implementation>` naming source code: the `file` it is in and
    /// the `function` it calls, as authored.
    Code {
        /// Optional `file="..."`.
        file: Option<String>,
        /// Optional `function="..."`.
        function: Option<String>,
    },
}

/// A `<nodegraph>` element grouping shader nodes with explicit interface inputs
/// and outputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeGraph {
    /// `NodeGraph` name.
    pub name: String,
    /// Optional `nodedef` implemented by this functional node graph.
    pub node_def: Option<String>,
    /// Effective `fileprefix` at this node graph scope.
    pub file_prefix: Option<String>,
    /// Effective `colorspace` at this node graph scope.
    pub color_space: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
    /// Interface `<input>` ports published on the `NodeGraph` prim.
    pub inputs: Vec<PortInput>,
    /// Internal shader nodes inside the node graph.
    pub nodes: Vec<ShaderNode>,
    /// Output `<output>` ports published on the `NodeGraph` prim.
    pub outputs: Vec<PortOutput>,
}

/// A shader or material node element (such as `<standard_surface>`,
/// `<open_pbr_surface>`, `<image>`, `<surfacematerial>`, `<volumematerial>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderNode {
    /// XML tag name (node category), e.g. `"standard_surface"`, `"image"`,
    /// `"surfacematerial"`.
    pub category: String,
    /// The `namespace` in scope (`Element::getQualifiedName`): the
    /// element's own, else that of the nearest element above it with one
    /// (its node graph, the document). A definition of `node="n"` with
    /// namespace `ns` defines the category `ns:n`, as `MaterialX` indexes
    /// it; a node's category is looked up qualified with its namespace,
    /// then as written (`Node::getNodeDef`).
    pub namespace: Option<String>,
    /// Element `name` attribute.
    pub name: String,
    /// Optional `type` attribute (e.g. `"surfaceshader"`, `"color3"`, `"material"`).
    pub type_name: Option<String>,
    /// Optional explicit `nodedef` attribute.
    pub node_def: Option<String>,
    /// Optional `version="..."` of the definition the node asks for.
    pub version: Option<String>,
    /// Optional `target="..."` the node's definition must be for.
    pub target: Option<String>,
    /// Effective `fileprefix` at this node scope.
    pub file_prefix: Option<String>,
    /// Effective `colorspace` at this node scope.
    pub color_space: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
    /// Node `<input>` elements.
    pub inputs: Vec<PortInput>,
    /// Node `<output>` elements (present on `multioutput` nodes).
    pub outputs: Vec<PortOutput>,
}

impl ShaderNode {
    /// Returns whether this node is a material terminal element
    /// (`<surfacematerial>` or `<volumematerial>`).
    #[must_use]
    pub fn is_material(&self) -> bool {
        matches!(self.category.as_str(), "surfacematerial" | "volumematerial")
            || self.type_name.as_deref() == Some("material")
    }
}

/// An `<input>` element on a `<nodedef>`, `<nodegraph>`, or shader/material node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortInput {
    /// Input port name.
    pub name: String,
    /// Declared `MaterialX` type name.
    pub type_name: Option<String>,
    /// Literal `value="..."` attribute, if authored.
    pub value: Option<String>,
    /// Upstream sibling node connection (`nodename="..."`).
    pub node_name: Option<String>,
    /// Upstream node graph connection (`nodegraph="..."`).
    pub node_graph: Option<String>,
    /// Enclosing node graph interface input connection (`interfacename="..."`).
    pub interface_name: Option<String>,
    /// Specific output port name on the connected node or node graph (`output="..."`).
    pub output: Option<String>,
    /// Channel swizzle specifier (`channels="..."`), if present.
    pub channels: Option<String>,
    /// Effective `colorspace` attribute on this input (explicit or inherited).
    pub color_space: Option<String>,
    /// Whether `colorspace` was explicitly authored on this input element.
    pub explicit_color_space: Option<String>,
    /// Effective `fileprefix` for `filename` values.
    pub file_prefix: Option<String>,
    /// Optional physical unit (`unit="..."`). Parsed for inspection only:
    /// like OpenUSD's reader, translation authors nothing for it.
    pub unit: Option<String>,
    /// Optional physical unit type (`unittype="..."`). Parsed for inspection
    /// only, like [`Self::unit`].
    pub unit_type: Option<String>,
    /// Optional default geometric property (`defaultgeomprop="..."`).
    pub default_geom_prop: Option<String>,
    /// Whether `uniform="true"` was specified.
    pub uniform: bool,
    /// Optional UI display name (`uiname="..."`).
    pub ui_name: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
    /// Optional help text (`helptext="..."`), which translation authors as
    /// the input's documentation unless [`Self::doc`] is also authored.
    pub help_text: Option<String>,
    /// Optional UI folder (`uifolder="..."`), `/` separating nested folders.
    pub ui_folder: Option<String>,
    /// Optional UI range and step (`uimin`, `uimax`, `uisoftmin`,
    /// `uisoftmax`, `uistep`), as authored.
    pub ui_range: UiRange,
    /// Optional enumeration labels (`enum="..."`, comma separated).
    pub enum_names: Option<String>,
    /// Optional values of the enumeration labels (`enumvalues="..."`).
    pub enum_values: Option<String>,
    /// Optional `target="..."`: the renderers the input applies to.
    pub target: Option<String>,
}

/// The UI range of an input, each bound as authored (`"0.0"`, `"0,0,0"`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiRange {
    /// `uimin="..."`.
    pub min: Option<String>,
    /// `uimax="..."`.
    pub max: Option<String>,
    /// `uisoftmin="..."`.
    pub soft_min: Option<String>,
    /// `uisoftmax="..."`.
    pub soft_max: Option<String>,
    /// `uistep="..."`.
    pub step: Option<String>,
}

/// An `<output>` element on a `<nodedef>`, `<nodegraph>`, or multi-output node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortOutput {
    /// Output port name.
    pub name: String,
    /// Declared `MaterialX` type name.
    pub type_name: Option<String>,
    /// Literal `value="..."` attribute, if authored.
    pub value: Option<String>,
    /// Default fallback literal (`default="..."`).
    pub default: Option<String>,
    /// Default pass-through input (`defaultinput="..."`).
    pub default_input: Option<String>,
    /// Internal node connection (`nodename="..."`).
    pub node_name: Option<String>,
    /// Upstream node graph connection (`nodegraph="..."`).
    pub node_graph: Option<String>,
    /// Enclosing node graph interface input (`interfacename="..."`).
    pub interface_name: Option<String>,
    /// Specific output port name on the connected node (`output="..."`).
    pub output: Option<String>,
    /// Channel swizzle specifier (`channels="..."`), if present.
    pub channels: Option<String>,
    /// The `colorspace` authored on this output element, as
    /// `Element::getColorSpace` reads it.
    pub explicit_color_space: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
}

/// A `<look>` element assigning materials and properties to geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    /// Look name.
    pub name: String,
    /// Optional inherited look (`inherit="..."`).
    pub inherit: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
    /// `<materialassign>` bindings inside this look.
    pub material_assigns: Vec<MaterialAssign>,
}

/// A `<materialassign>` element inside a `<look>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialAssign {
    /// Assignment element name.
    pub name: String,
    /// Name of the referenced `<surfacematerial>` / `<volumematerial>`.
    pub material: String,
    /// Optional geometry path pattern (`geom="..."`).
    pub geom: Option<String>,
    /// Optional collection name (`collection="..."`).
    pub collection: Option<String>,
    /// Optional `exclusive="true"` flag.
    pub exclusive: bool,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
    /// `<variantassign>` selections inside this material assignment.
    pub variant_assigns: Vec<VariantAssign>,
}

/// A `<variantassign>` element inside a `<materialassign>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantAssign {
    /// Assignment name.
    pub name: String,
    /// Target variant set name (`variantset="..."`).
    pub variant_set: String,
    /// Selected variant name (`variant="..."`).
    pub variant: String,
}

/// A `<collection>` element grouping geometry path patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    /// Collection name.
    pub name: String,
    /// Included geometry patterns (`includegeom="..."`).
    pub include_geom: Option<String>,
    /// Excluded geometry patterns (`excludegeom="..."`).
    pub exclude_geom: Option<String>,
    /// Included child collection names (`includecollection="..."`).
    pub include_collection: Option<String>,
    /// Optional documentation string (`doc="..."`).
    pub doc: Option<String>,
}

/// A `<propertyset>` element grouping `<property>` values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertySet {
    /// Property set name.
    pub name: String,
    /// Properties within this set.
    pub properties: Vec<MtlxProperty>,
}

/// A `<property>` element inside a `<propertyset>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtlxProperty {
    /// Property name.
    pub name: String,
    /// Optional target renderer/application (`target="..."`).
    pub target: Option<String>,
    /// Declared `MaterialX` type name.
    pub type_name: Option<String>,
    /// Literal value string.
    pub value: Option<String>,
}

/// A `<variantset>` element containing named `<variant>` overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantSet {
    /// Variant set name.
    pub name: String,
    /// Variants inside the set.
    pub variants: Vec<Variant>,
}

/// A `<variant>` element inside a `<variantset>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    /// Variant name.
    pub name: String,
    /// Overridden `<input>` values for this variant.
    pub inputs: Vec<PortInput>,
}

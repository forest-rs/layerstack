// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! XML parser for `MaterialX` (`.mtlx`) documents over [`roxmltree`].
//!
//! Enforces explicit resource limits ([`MtlxOptions`]), disables DTD entity
//! expansion (`allow_dtd: false`), and propagates hierarchical `fileprefix` and
//! `colorspace` attributes per the `MaterialX` 1.39 specification.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use hashbrown::HashSet;
use roxmltree::{Document, Node, ParsingOptions};

use crate::{
    MtlxOptions,
    error::{MtlxError, MtlxErrorKind},
    model::{
        Collection, Implementation, ImplementationSource, IncludeDirective, Look, MaterialAssign,
        MtlxDocument, MtlxProperty, NodeDef, NodeGraph, PortInput, PortOutput, PropertySet,
        ShaderNode, TypeDef, UiRange, Variant, VariantAssign, VariantSet,
    },
};

/// The W3C `XInclude` namespace URI used by `<xi:include href="..." />`.
const XINCLUDE_NS: &str = "http://www.w3.org/2001/XInclude";

/// Inherited lexical attributes propagated down the XML hierarchy.
#[derive(Clone, Debug, Default)]
struct ScopeContext {
    file_prefix: Option<String>,
    color_space: Option<String>,
}

impl ScopeContext {
    /// `MaterialX` 1.39 §Element Attributes (`Element::getActiveFilePrefix`,
    /// `Element::getActiveColorSpace`; OpenUSD `test_ExpandFilePrefix`):
    /// an inner non-empty `fileprefix` or `colorspace` overrides an outer one.
    fn child(&self, node: Node<'_, '_>) -> Self {
        let file_prefix = attr(node, "fileprefix")
            .filter(|p| !p.is_empty())
            .map(ToString::to_string)
            .or_else(|| self.file_prefix.clone());
        let color_space = attr(node, "colorspace")
            .filter(|cs| !cs.is_empty())
            .map(ToString::to_string)
            .or_else(|| self.color_space.clone());
        Self {
            file_prefix,
            color_space,
        }
    }
}

/// Parses a `.mtlx` XML string into a typed [`MtlxDocument`].
///
/// # Errors
///
/// Returns [`MtlxError`] when resource limits are exceeded, the XML is
/// malformed, DTD declarations are present, or the root element is not
/// `<materialx>`.
pub fn parse_mtlx_with_options(
    xml: &str,
    options: &MtlxOptions,
) -> Result<MtlxDocument, MtlxError> {
    if xml.len() > options.max_bytes {
        return Err(MtlxError::new(
            MtlxErrorKind::LimitExceeded,
            format!(
                "MaterialX input size {} bytes exceeds limit of {} bytes",
                xml.len(),
                options.max_bytes
            ),
        ));
    }

    let nodes_limit = u32::try_from(options.max_elements.saturating_mul(4)).unwrap_or(u32::MAX);
    let parse_opts = ParsingOptions {
        allow_dtd: false,
        nodes_limit,
        entity_resolver: None,
    };
    let doc = Document::parse_with_options(xml, parse_opts).map_err(|err| {
        let pos = err.pos();
        let kind = match err {
            roxmltree::Error::NodesLimitReached => MtlxErrorKind::LimitExceeded,
            roxmltree::Error::DtdDetected => MtlxErrorKind::Unsupported,
            _ => MtlxErrorKind::Xml,
        };
        MtlxError::new(kind, err.to_string()).at_position(pos.row, pos.col)
    })?;

    let root = doc.root_element();
    if root.tag_name().name() != "materialx" {
        let pos = doc.text_pos_at(root.range().start);
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidRoot,
            format!(
                "expected `<materialx>` root element, found `<{}>`",
                root.tag_name().name()
            ),
        )
        .at_position(pos.row, pos.col));
    }

    let mut parser = XmlParser {
        doc: &doc,
        options,
        element_count: 1,
    };
    parser.parse_root(root)
}

/// Resolves `<xi:include href="..." />` directives transitively using a
/// caller-provided loader callback, merging included elements into `doc`.
///
/// Included elements come first, in include order, then the document's
/// own, as `MaterialX`'s `documentFromXml` imports them. Each directive
/// the loader supplies is marked [`IncludeDirective::merged`], and keeps
/// the included document's own directives
/// ([`IncludeDirective::includes`]).
///
/// Detects include cycles using the normalized `href` key and enforces
/// `options.max_include_depth`. Each included document's
/// [`MtlxDocument::source_uri`] is the `href` of the include in `doc` it
/// came through, as authored, however deeply it is nested: `MaterialX`'s
/// `readFromXmlFile` records the first of an include's parent `href`s
/// (`source/MaterialXFormat/XmlIo.cpp`). Its `<nodedef>`s keep it after the
/// merge ([`MtlxDocument::merge_include`]).
///
/// # Errors
///
/// Returns [`MtlxErrorKind::CyclicReference`] on an include cycle,
/// [`MtlxErrorKind::LimitExceeded`] if include nesting exceeds
/// `options.max_include_depth`, or any error returned by `load` or the parser.
pub fn resolve_includes_with<F>(
    doc: &mut MtlxDocument,
    options: &MtlxOptions,
    mut load: F,
) -> Result<(), MtlxError>
where
    F: FnMut(&str) -> Result<Option<String>, MtlxError>,
{
    let mut active = HashSet::new();
    let mut loaded = HashSet::new();
    resolve_includes_inner(doc, options, 0, &mut active, &mut loaded, &mut load)
}

/// The loader of [`resolve_includes_with`], taken as `dyn` so that the
/// traversal compiles once however many loaders call it.
type Loader<'l> = dyn FnMut(&str) -> Result<Option<String>, MtlxError> + 'l;

fn resolve_includes_inner(
    doc: &mut MtlxDocument,
    options: &MtlxOptions,
    depth: usize,
    active: &mut HashSet<String>,
    loaded: &mut HashSet<String>,
    load: &mut Loader<'_>,
) -> Result<(), MtlxError> {
    if doc.includes.is_empty() {
        return Ok(());
    }
    if depth >= options.max_include_depth {
        return Err(MtlxError::new(
            MtlxErrorKind::LimitExceeded,
            format!(
                "`xi:include` nesting exceeds limit of {}",
                options.max_include_depth
            ),
        ));
    }

    let mut children = Vec::new();
    for index in 0..doc.includes.len() {
        let href = doc.includes[index].href.clone();
        if active.contains(&href) {
            return Err(MtlxError::new(
                MtlxErrorKind::CyclicReference,
                format!("cyclic `xi:include` involving `{href}`"),
            )
            .at_element(&href));
        }
        if loaded.contains(&href) {
            doc.includes[index].merged = true;
            continue;
        }
        let Some(xml) = load(&href)? else {
            continue;
        };
        active.insert(href.clone());
        let mut child = parse_mtlx_with_options(&xml, options)?;
        // A nested document takes the source of the top-level include it
        // came through, which `doc` already carries.
        child.source_uri = if depth == 0 {
            Some(href.clone())
        } else {
            doc.source_uri.clone()
        };
        resolve_includes_inner(&mut child, options, depth + 1, active, loaded, load)?;
        active.remove(&href);
        doc.includes[index].merged = child.includes.iter().all(|include| include.merged);
        doc.includes[index].includes = core::mem::take(&mut child.includes);
        loaded.insert(href);
        children.push(child);
    }
    // `MaterialX` imports the included documents in order, ahead of the
    // document's own elements (`documentFromXml`): merging the last first
    // leaves them in that order.
    for child in children.into_iter().rev() {
        doc.merge_include(child);
    }
    Ok(())
}

struct XmlParser<'a, 'input> {
    doc: &'a Document<'input>,
    options: &'a MtlxOptions,
    element_count: usize,
}

impl<'a, 'input> XmlParser<'a, 'input> {
    fn enter_element(&mut self, node: Node<'a, 'input>, depth: usize) -> Result<(), MtlxError> {
        if depth > self.options.max_depth {
            return Err(self.error_at(
                node,
                MtlxErrorKind::LimitExceeded,
                format!(
                    "XML element nesting exceeds limit of {}",
                    self.options.max_depth
                ),
            ));
        }
        self.element_count += 1;
        if self.element_count > self.options.max_elements {
            return Err(self.error_at(
                node,
                MtlxErrorKind::LimitExceeded,
                format!(
                    "XML element count exceeds limit of {}",
                    self.options.max_elements
                ),
            ));
        }
        Ok(())
    }

    fn error_at(
        &self,
        node: Node<'a, 'input>,
        kind: MtlxErrorKind,
        message: impl Into<String>,
    ) -> MtlxError {
        let pos = self.doc.text_pos_at(node.range().start);
        MtlxError::new(kind, message).at_position(pos.row, pos.col)
    }

    fn require_attr(&self, node: Node<'a, 'input>, key: &str) -> Result<String, MtlxError> {
        match attr(node, key) {
            Some(v) if !v.is_empty() => Ok(v.to_string()),
            _ => Err(self.error_at(
                node,
                MtlxErrorKind::InvalidIdentifier,
                format!(
                    "element `<{}>` is missing required `{key}` attribute",
                    node.tag_name().name()
                ),
            )),
        }
    }

    fn parse_root(&mut self, root: Node<'a, 'input>) -> Result<MtlxDocument, MtlxError> {
        let ctx = ScopeContext::default().child(root);
        let mut out = MtlxDocument {
            version: attr(root, "version").map(ToString::to_string),
            color_space: ctx.color_space.clone(),
            cms: attr(root, "cms").map(ToString::to_string),
            cms_config: attr(root, "cmsconfig").map(ToString::to_string),
            file_prefix: ctx.file_prefix.clone(),
            namespace: attr(root, "namespace").map(ToString::to_string),
            ..MtlxDocument::default()
        };

        for child in root.children().filter(Node::is_element) {
            self.enter_element(child, 1)?;
            let tag = child.tag_name();
            let is_include = tag.name() == "include"
                && (tag.namespace() == Some(XINCLUDE_NS) || tag.namespace().is_none());
            if is_include {
                let href = self.require_attr(child, "href")?;
                out.includes.push(IncludeDirective {
                    href,
                    merged: false,
                    includes: Vec::new(),
                });
                continue;
            }

            match tag.name() {
                "nodedef" => out.node_defs.push(self.parse_nodedef(child, &ctx, 1)?),
                "nodegraph" => {
                    let graph = self.parse_nodegraph(child, &ctx, 1)?;
                    // `MaterialX` maps a non-empty `nodedef` only.
                    if graph
                        .node_def
                        .as_deref()
                        .is_some_and(|name| !name.is_empty())
                    {
                        out.implementations.push(Implementation {
                            name: graph.name.clone(),
                            node_def: graph.node_def.clone(),
                            target: attr(child, "target").map(ToString::to_string),
                            source: ImplementationSource::NodeGraph(graph.name.clone()),
                        });
                    }
                    out.node_graphs.push(graph);
                }
                "implementation" => out.implementations.push(self.parse_implementation(child)?),
                "look" => out.looks.push(self.parse_look(child, 1)?),
                "collection" => out.collections.push(self.parse_collection(child)?),
                "propertyset" => out.property_sets.push(self.parse_propertyset(child, 1)?),
                "variantset" => out
                    .variant_sets
                    .push(self.parse_variantset(child, &ctx, 1)?),
                // Non-structural library declarations that do not emit USD prims:
                // geompropdef, targetdef, unitdef, unittypedef,
                // tokendef, attributedef, geominfo, lookgroup, backdrop,
                // comment.
                "typedef" => out.type_defs.push(TypeDef {
                    name: self.require_attr(child, "name")?,
                    semantic: attr(child, "semantic").map(ToString::to_string),
                    context: attr(child, "context").map(ToString::to_string),
                }),
                "geompropdef" | "targetdef" | "unitdef" | "unittypedef" | "tokendef"
                | "attributedef" | "geominfo" | "lookgroup" | "backdrop" => {}
                // Everything else at document root is a shader or material node
                // (e.g. `<surfacematerial>`, `<volumematerial>`,
                // `<standard_surface>`, `<open_pbr_surface>`, `<UsdPreviewSurface>`,
                // `<image>`, or any custom node category).
                _ => out.nodes.push(self.parse_shader_node(child, &ctx, 1)?),
            }
        }

        Ok(out)
    }

    fn parse_nodedef(
        &mut self,
        node: Node<'a, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<NodeDef, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(node);
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();

        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth + 1)?;
            match child.tag_name().name() {
                "input" => inputs.push(self.parse_input(child, &ctx)?),
                "output" => outputs.push(self.parse_output(child)?),
                _ => {}
            }
        }

        Ok(NodeDef {
            name,
            node: attr(node, "node").map(ToString::to_string),
            node_group: attr(node, "nodegroup").map(ToString::to_string),
            inherit: attr(node, "inherit").map(ToString::to_string),
            type_name: attr(node, "type").map(ToString::to_string),
            version: attr(node, "version").map(ToString::to_string),
            is_default_version: attr(node, "isdefaultversion") == Some("true"),
            target: attr(node, "target").map(ToString::to_string),
            doc: attr(node, "doc").map(ToString::to_string),
            color_space: ctx.color_space,
            internal_geom_props: attr(node, "internalgeomprops").map(ToString::to_string),
            inputs,
            outputs,
            source_uri: None,
        })
    }

    fn parse_nodegraph(
        &mut self,
        node: Node<'a, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<NodeGraph, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(node);
        let mut inputs = Vec::new();
        let mut nodes = Vec::new();
        let mut outputs = Vec::new();

        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth + 1)?;
            match child.tag_name().name() {
                "input" => inputs.push(self.parse_input(child, &ctx)?),
                "output" => outputs.push(self.parse_output(child)?),
                "backdrop" => {}
                _ => nodes.push(self.parse_shader_node(child, &ctx, depth + 1)?),
            }
        }

        Ok(NodeGraph {
            name,
            node_def: attr(node, "nodedef").map(ToString::to_string),
            file_prefix: ctx.file_prefix,
            color_space: ctx.color_space,
            doc: attr(node, "doc").map(ToString::to_string),
            inputs,
            nodes,
            outputs,
        })
    }

    fn parse_implementation(&self, node: Node<'a, 'input>) -> Result<Implementation, MtlxError> {
        let name = self.require_attr(node, "name")?;
        // `NodeDef::getImplementation` reads an `<implementation>` naming
        // a node graph as that graph (`Implementation::hasNodeGraph`).
        let source = match attr(node, "nodegraph").filter(|graph| !graph.is_empty()) {
            Some(graph) => ImplementationSource::LinkedNodeGraph(graph.to_string()),
            None => ImplementationSource::Code {
                file: attr(node, "file").map(ToString::to_string),
                function: attr(node, "function").map(ToString::to_string),
            },
        };
        Ok(Implementation {
            name,
            node_def: attr(node, "nodedef")
                .filter(|name| !name.is_empty())
                .map(ToString::to_string),
            target: attr(node, "target").map(ToString::to_string),
            source,
        })
    }

    fn parse_shader_node(
        &mut self,
        node: Node<'a, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<ShaderNode, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(node);
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();

        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth + 1)?;
            match child.tag_name().name() {
                "input" => inputs.push(self.parse_input(child, &ctx)?),
                "output" => outputs.push(self.parse_output(child)?),
                _ => {}
            }
        }

        Ok(ShaderNode {
            category: node.tag_name().name().to_string(),
            name,
            type_name: attr(node, "type").map(ToString::to_string),
            node_def: attr(node, "nodedef").map(ToString::to_string),
            version: attr(node, "version").map(ToString::to_string),
            target: attr(node, "target").map(ToString::to_string),
            file_prefix: ctx.file_prefix,
            color_space: ctx.color_space,
            doc: attr(node, "doc").map(ToString::to_string),
            inputs,
            outputs,
        })
    }

    fn parse_input(
        &self,
        node: Node<'a, 'input>,
        parent_ctx: &ScopeContext,
    ) -> Result<PortInput, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(node);
        let explicit_color_space = attr(node, "colorspace").map(ToString::to_string);
        Ok(PortInput {
            name,
            type_name: attr(node, "type").map(ToString::to_string),
            value: attr(node, "value").map(ToString::to_string),
            node_name: attr(node, "nodename").map(ToString::to_string),
            node_graph: attr(node, "nodegraph").map(ToString::to_string),
            interface_name: attr(node, "interfacename").map(ToString::to_string),
            output: attr(node, "output").map(ToString::to_string),
            channels: attr(node, "channels").map(ToString::to_string),
            color_space: ctx.color_space,
            explicit_color_space,
            file_prefix: ctx.file_prefix,
            unit: attr(node, "unit").map(ToString::to_string),
            unit_type: attr(node, "unittype").map(ToString::to_string),
            default_geom_prop: attr(node, "defaultgeomprop").map(ToString::to_string),
            uniform: matches!(attr(node, "uniform"), Some("true" | "1")),
            ui_name: attr(node, "uiname").map(ToString::to_string),
            doc: attr(node, "doc").map(ToString::to_string),
            help_text: attr(node, "helptext").map(ToString::to_string),
            ui_folder: attr(node, "uifolder").map(ToString::to_string),
            ui_range: UiRange {
                min: attr(node, "uimin").map(ToString::to_string),
                max: attr(node, "uimax").map(ToString::to_string),
                soft_min: attr(node, "uisoftmin").map(ToString::to_string),
                soft_max: attr(node, "uisoftmax").map(ToString::to_string),
                step: attr(node, "uistep").map(ToString::to_string),
            },
            enum_names: attr(node, "enum").map(ToString::to_string),
            enum_values: attr(node, "enumvalues").map(ToString::to_string),
            target: attr(node, "target").map(ToString::to_string),
        })
    }

    fn parse_output(&self, node: Node<'a, 'input>) -> Result<PortOutput, MtlxError> {
        let name = self.require_attr(node, "name")?;
        Ok(PortOutput {
            name,
            type_name: attr(node, "type").map(ToString::to_string),
            value: attr(node, "value").map(ToString::to_string),
            default: attr(node, "default").map(ToString::to_string),
            default_input: attr(node, "defaultinput").map(ToString::to_string),
            node_name: attr(node, "nodename").map(ToString::to_string),
            node_graph: attr(node, "nodegraph").map(ToString::to_string),
            interface_name: attr(node, "interfacename").map(ToString::to_string),
            output: attr(node, "output").map(ToString::to_string),
            channels: attr(node, "channels").map(ToString::to_string),
            explicit_color_space: attr(node, "colorspace").map(ToString::to_string),
            doc: attr(node, "doc").map(ToString::to_string),
        })
    }

    fn parse_look(&mut self, node: Node<'a, 'input>, depth: usize) -> Result<Look, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let mut material_assigns = Vec::new();
        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth + 1)?;
            if child.tag_name().name() == "materialassign" {
                let assign_name = self.require_attr(child, "name")?;
                let material = self.require_attr(child, "material")?;
                let mut variant_assigns = Vec::new();
                for vchild in child.children().filter(Node::is_element) {
                    self.enter_element(vchild, depth + 2)?;
                    if vchild.tag_name().name() == "variantassign" {
                        let va_name = self.require_attr(vchild, "name")?;
                        let variant_set = self.require_attr(vchild, "variantset")?;
                        let variant = self.require_attr(vchild, "variant")?;
                        variant_assigns.push(VariantAssign {
                            name: va_name,
                            variant_set,
                            variant,
                        });
                    }
                }
                material_assigns.push(MaterialAssign {
                    name: assign_name,
                    material,
                    geom: attr(child, "geom").map(ToString::to_string),
                    collection: attr(child, "collection").map(ToString::to_string),
                    exclusive: matches!(attr(child, "exclusive"), Some("true" | "1")),
                    doc: attr(child, "doc").map(ToString::to_string),
                    variant_assigns,
                });
            }
        }
        Ok(Look {
            name,
            inherit: attr(node, "inherit").map(ToString::to_string),
            doc: attr(node, "doc").map(ToString::to_string),
            material_assigns,
        })
    }

    fn parse_collection(&self, node: Node<'a, 'input>) -> Result<Collection, MtlxError> {
        let name = self.require_attr(node, "name")?;
        Ok(Collection {
            name,
            include_geom: attr(node, "includegeom").map(ToString::to_string),
            exclude_geom: attr(node, "excludegeom").map(ToString::to_string),
            include_collection: attr(node, "includecollection").map(ToString::to_string),
            doc: attr(node, "doc").map(ToString::to_string),
        })
    }

    fn parse_propertyset(
        &mut self,
        node: Node<'a, 'input>,
        depth: usize,
    ) -> Result<PropertySet, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let mut properties = Vec::new();
        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth + 1)?;
            if child.tag_name().name() == "property" {
                let prop_name = self.require_attr(child, "name")?;
                properties.push(MtlxProperty {
                    name: prop_name,
                    target: attr(child, "target").map(ToString::to_string),
                    type_name: attr(child, "type").map(ToString::to_string),
                    value: attr(child, "value").map(ToString::to_string),
                });
            }
        }
        Ok(PropertySet { name, properties })
    }

    fn parse_variantset(
        &mut self,
        node: Node<'a, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<VariantSet, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(node);
        let mut variants = Vec::new();
        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth + 1)?;
            if child.tag_name().name() == "variant" {
                let var_name = self.require_attr(child, "name")?;
                let vctx = ctx.child(child);
                let mut inputs = Vec::new();
                for vchild in child.children().filter(Node::is_element) {
                    self.enter_element(vchild, depth + 2)?;
                    if vchild.tag_name().name() == "input" {
                        inputs.push(self.parse_input(vchild, &vctx)?);
                    }
                }
                variants.push(Variant {
                    name: var_name,
                    inputs,
                });
            }
        }
        Ok(VariantSet { name, variants })
    }
}

fn attr<'a>(node: Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.attribute(name)
}

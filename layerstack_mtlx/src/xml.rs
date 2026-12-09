// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! XML parser for `MaterialX` (`.mtlx`) documents over [`roxmltree`].
//!
//! Enforces explicit resource limits ([`MtlxOptions`]), disables DTD entity
//! expansion (`allow_dtd: false`), and propagates hierarchical `fileprefix` and
//! `colorspace` attributes per the `MaterialX` 1.39 specification.

use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{cell::Cell, ops::Range};
use hashbrown::HashSet;
use roxmltree::{Document, Node, ParsingOptions, TextPos};

use crate::{
    MtlxOptions,
    error::{MtlxDiagnostic, MtlxError, MtlxErrorKind},
    model::{
        Collection, Implementation, ImplementationSource, IncludeDirective, Look, MaterialAssign,
        MtlxDocument, MtlxProperty, NodeDef, NodeGraph, PortInput, PortOutput, PropertySet,
        ShaderNode, TypeDef, UiRange, Variant, VariantAssign, VariantSet,
    },
    tree::{Attribute, ElementId, Name, Tree},
    upgrade,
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
    fn child<'t, 'input: 't>(&self, lowering: &Lowering<'t, 'input>, node: At<'t, 'input>) -> Self {
        let file_prefix = lowering
            .attr(node, "fileprefix")
            .filter(|p| !p.is_empty())
            .map(ToString::to_string)
            .or_else(|| self.file_prefix.clone());
        let color_space = lowering
            .attr(node, "colorspace")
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
/// A `MaterialX` 1.38 document is upgraded to 1.39 as `MaterialX`'s reader
/// upgrades it (`Document::upgradeVersion`; [`MtlxDocument::upgraded_from`]);
/// its `<xi:include>`s are recorded, not read: to have its upgrade see what
/// they bring in, as `MaterialX`'s does, read it with
/// [`parse_mtlx_with_includes`].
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
    parse_document(xml, options, None, Nesting::ROOT)
}

/// An `<xi:include>` a loader is asked to read ([`parse_mtlx_with_includes`],
/// [`resolve_includes_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IncludeRequest<'a> {
    /// The `href` as authored.
    pub href: &'a str,
    /// Where the document authoring the include was read from: the
    /// [`Included::location`] the loader gave it, or `None` for the
    /// document the read began with. A loader reading through an asset
    /// resolver anchors a relative `href` to it, as OpenUSD's `usdMtlx`
    /// does for a document it reads from an asset (`_ReadFromAsset`,
    /// `pxr/usd/usdMtlx/utils.cpp`).
    pub parent: Option<&'a str>,
    /// Where the include of the document the read began with that this
    /// one is nested in was read from: `None` for an include that
    /// document authors. A loader reading loose files searches as
    /// `MaterialX`'s `readFromXmlFile` does, and as `usdMtlx` reads a file
    /// on disk: the directory of `top`, then that of the document the read
    /// began with, never that of a deeper `parent`
    /// (`source/MaterialXFormat/XmlIo.cpp`, `xmlDocumentFromFile`
    /// prepending each top-level include's directory to the search path).
    pub top: Option<&'a str>,
}

/// A document a loader read for an `<xi:include>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Included {
    /// Where it was read from, as the loader names locations: the
    /// [`IncludeRequest::parent`] of the includes it authors, and the key
    /// an include cycle, and a document included twice, are found by. A
    /// loader with no locations of its own gives the `href`.
    pub location: String,
    /// Its text.
    pub text: String,
}

impl Included {
    /// The document `text`, read from `location`.
    #[must_use]
    pub fn new(location: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            location: location.into(),
            text: text.into(),
        }
    }
}

/// Parses a `.mtlx` XML string and the documents its `<xi:include>`s name,
/// transitively, as `MaterialX`'s `readFromXmlString` does: `load` gives
/// the document an include names, read where its parent document anchors
/// it ([`IncludeRequest`]), or `None` to leave it unread, as
/// [`resolve_includes_with`] takes it.
///
/// The included documents are read first, as `documentFromXml` imports
/// them, so that a 1.38 document's upgrade sees what they bring in where
/// its result depends on them: the type of a node a `channels` attribute
/// reads, and the names a new node must not take. An element of the
/// document named as one an include brought in is skipped, as `MaterialX`
/// skips it. The upgrade does not rewrite the included elements, which
/// `MaterialX`'s does, so that its 1.38 rules reach included 1.39
/// elements. For a document of any other version, this is
/// [`parse_mtlx_with_options`] followed by [`resolve_includes_with`].
///
/// # Errors
///
/// What [`parse_mtlx_with_options`] and [`resolve_includes_with`] return.
pub fn parse_mtlx_with_includes<F>(
    xml: &str,
    options: &MtlxOptions,
    mut load: F,
) -> Result<MtlxDocument, MtlxError>
where
    F: FnMut(IncludeRequest<'_>) -> Result<Option<Included>, MtlxError>,
{
    let mut includes = Includes {
        options,
        active: HashSet::new(),
        loaded: HashSet::new(),
        load: &mut load,
    };
    parse_document(xml, options, Some(&mut includes), Nesting::ROOT)
}

/// Where a document sits among the includes of the read.
#[derive(Clone, Copy)]
struct Nesting<'a> {
    /// How deeply it is included: `0` for the document the read began with.
    depth: usize,
    /// The `href` and location of the include of the outermost document it
    /// came through.
    top: Option<(&'a str, &'a str)>,
    /// Where the loader read it.
    location: Option<&'a str>,
}

impl Nesting<'_> {
    /// The document the read began with.
    const ROOT: Self = Self {
        depth: 0,
        top: None,
        location: None,
    };
}

/// Reads one document, with its includes when `includes` loads them, at
/// `nesting`.
fn parse_document(
    xml: &str,
    options: &MtlxOptions,
    includes: Option<&mut Includes<'_, '_>>,
    nesting: Nesting<'_>,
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

    let mut declared = String::new();
    let (doc, undeclared) = parse_xml(xml, options, &mut declared)?;

    let root = doc.root_element();
    if root.tag_name().name() != "materialx" {
        let pos = undeclared.position(&doc, root.range().start);
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidRoot,
            format!(
                "expected `<materialx>` root element, found `<{}>`",
                root.tag_name().name()
            ),
        )
        .at_position(pos.row, pos.col));
    }

    let lowering = Lowering {
        doc: &doc,
        undeclared: &undeclared,
        options,
        element_count: Cell::new(1),
    };
    // `Document::getVersionIntegers` reads the `version` attribute as
    // written, without a prefix.
    let version = root
        .attributes()
        .find(|attribute| attribute.namespace().is_none() && attribute.name() == "version");
    if version.is_none_or(|version| !upgrade::upgrades(version.value())) {
        // A current document is lowered as it is read.
        let mut document = lowering.parse_root(At::Xml(root))?;
        document.diagnostics = undeclared.diagnostics();
        if let Some(includes) = includes {
            let children = includes.load_all(&mut document.includes, nesting)?;
            merge_includes(&mut document, children);
        }
        return Ok(document);
    }

    let mut reader = TreeReader {
        doc: &doc,
        undeclared: &undeclared,
        options,
        element_count: 1,
    };
    let mut directives = reader.include_directives(root)?;
    let children = match includes {
        Some(includes) => includes.load_all(&mut directives, nesting)?,
        None => Vec::new(),
    };
    let mut document = {
        let mut tree = Tree::new(TreeReader::attributes(&doc, root).1, root.range().start);
        for child in &children {
            graft_document(&mut tree, child);
        }
        reader.read_children(&mut tree, Tree::ROOT, root, 1)?;
        let upgraded_from = upgrade::upgrade_version(&mut tree)?;
        let mut document = lowering.parse_root(At::Tree(&tree, Tree::ROOT))?;
        document.upgraded_from = upgraded_from;
        document
    };
    document.includes = directives;
    document.diagnostics = undeclared.diagnostics();
    merge_includes(&mut document, children);
    Ok(document)
}

/// The namespace URI an undeclared prefix is declared with, the prefix
/// following it.
const UNDECLARED_PREFIX_NS: &str = "urn:layerstack-mtlx:undeclared-prefix:";

/// How many undeclared prefixes a document may use: finding each costs a
/// parse of the document.
const MAX_UNDECLARED_PREFIXES: usize = 16;

/// The namespace prefixes a document uses without declaring them.
///
/// `MaterialX` reads documents with pugixml, which does no namespace
/// processing: `<npr_test:toon_shade>` is an element whose category is
/// `npr_test:toon_shade`, as `MaterialX` writes a node of a
/// namespace-qualified definition (a `<nodedef namespace="npr_test">`),
/// and no declaration of `npr_test` is needed. `roxmltree` refuses an
/// undeclared prefix, so such a document is parsed with each one declared
/// on the root element as [`UNDECLARED_PREFIX_NS`] followed by the prefix,
/// and the reader names the elements and attributes in that namespace as
/// written. Each prefix is reported as a warning. Positions are those of
/// the text as written. A document that declares its prefixes is parsed as
/// it is, and its prefixed names keep their local names.
#[derive(Debug, Default)]
struct UndeclaredPrefixes {
    /// Each prefix, and where it first appears.
    prefixes: Vec<(String, TextPos)>,
    /// Where the declarations were inserted, and how many characters they
    /// take.
    inserted: Option<(TextPos, u32)>,
}

impl UndeclaredPrefixes {
    /// The text of `xml` with each prefix it uses undeclared declared on
    /// its root element, and those prefixes.
    fn declare(
        xml: &str,
        options: &MtlxOptions,
        parse_error: impl Fn(roxmltree::Error) -> MtlxError,
    ) -> Result<(String, Self), MtlxError> {
        let Some(at) = root_name_end(xml) else {
            return Err(MtlxError::new(
                MtlxErrorKind::Xml,
                "no root element to declare namespace prefixes on",
            ));
        };
        let mut undeclared = Self {
            prefixes: Vec::new(),
            inserted: Some((text_pos(xml, at), 0)),
        };
        let mut text = String::from(xml);
        loop {
            let err = match Document::parse_with_options(&text, parsing_options(options)) {
                Ok(_) => return Ok((text, undeclared)),
                Err(err) => err,
            };
            let pos = undeclared.original(err.pos());
            let roxmltree::Error::UnknownNamespace(prefix, _) = &err else {
                return Err(parse_error(err).at_position(pos.row, pos.col));
            };
            if undeclared.prefixes.len() >= MAX_UNDECLARED_PREFIXES
                || undeclared.prefixes.iter().any(|(known, _)| known == prefix)
            {
                return Err(parse_error(err).at_position(pos.row, pos.col));
            }
            let declaration = format!(" xmlns:{prefix}=\"{UNDECLARED_PREFIX_NS}{prefix}\"");
            text.insert_str(at, &declaration);
            let chars = u32::try_from(declaration.chars().count()).unwrap_or(u32::MAX);
            if let Some((_, inserted)) = &mut undeclared.inserted {
                *inserted = inserted.saturating_add(chars);
            }
            undeclared.prefixes.push((prefix.clone(), pos));
        }
    }

    /// Whether the document declares every prefix it uses.
    fn is_empty(&self) -> bool {
        self.prefixes.is_empty()
    }

    /// The prefix a namespace URI declares undeclared.
    fn prefix_of(uri: &str) -> Option<&str> {
        uri.strip_prefix(UNDECLARED_PREFIX_NS)
    }

    /// A position in the parsed text, as a position in the text as written.
    fn original(&self, pos: TextPos) -> TextPos {
        match self.inserted {
            Some((at, chars)) if pos.row == at.row && pos.col > at.col => {
                TextPos::new(pos.row, pos.col.saturating_sub(chars).max(at.col))
            }
            _ => pos,
        }
    }

    /// The position of `offset` in the parsed `doc`, in the text as
    /// written.
    fn position(&self, doc: &Document<'_>, offset: usize) -> TextPos {
        self.original(doc.text_pos_at(offset))
    }

    /// A warning for each undeclared prefix, in document order.
    fn diagnostics(&self) -> Vec<MtlxDiagnostic> {
        let mut prefixes: Vec<_> = self.prefixes.iter().collect();
        prefixes.sort_by_key(|(_, pos)| (pos.row, pos.col));
        prefixes
            .into_iter()
            .map(|(prefix, pos)| {
                MtlxDiagnostic::warning(
                    None,
                    format!(
                        "namespace prefix `{prefix}` is used without a declaration, first \
                         at {}:{}; its names are read as written (`{prefix}:...`), as \
                         MaterialX reads them",
                        pos.row, pos.col
                    ),
                )
            })
            .collect()
    }
}

/// The `roxmltree` options `options` asks for: no DTD, and a node limit
/// (elements with their attributes and text) of four per element.
fn parsing_options<'input>(options: &MtlxOptions) -> ParsingOptions<'input> {
    ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::try_from(options.max_elements.saturating_mul(4)).unwrap_or(u32::MAX),
        entity_resolver: None,
    }
}

/// The byte offset just past the root element's name in `xml`, skipping
/// the XML declaration, processing instructions and comments before it.
fn root_name_end(xml: &str) -> Option<usize> {
    let mut from = 0;
    loop {
        let start = from + xml[from..].find('<')?;
        let rest = &xml[start..];
        if rest.starts_with("<?") {
            from = start + rest.find("?>")? + 2;
        } else if rest.starts_with("<!--") {
            from = start + rest.find("-->")? + 3;
        } else if rest.starts_with("<!") {
            return None;
        } else {
            let name = rest[1..].find(|c: char| c.is_whitespace() || c == '/' || c == '>')?;
            return Some(start + 1 + name);
        }
    }
}

/// The row and column (in characters) of byte `offset` in `text`, as
/// `roxmltree` counts them.
fn text_pos(text: &str, offset: usize) -> TextPos {
    let before = &text[..offset];
    let row = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let line = before
        .rfind('\n')
        .map_or(before, |newline| &before[newline + 1..]);
    let col = line.chars().count() + 1;
    TextPos::new(
        u32::try_from(row).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}

/// Parses `xml`: as written when it declares its namespace prefixes, else
/// as `declared` holds it, with them declared (`UndeclaredPrefixes`).
fn parse_xml<'d>(
    xml: &'d str,
    options: &MtlxOptions,
    declared: &'d mut String,
) -> Result<(Document<'d>, UndeclaredPrefixes), MtlxError> {
    let parse_error = |err: roxmltree::Error| {
        let pos = err.pos();
        let kind = match err {
            roxmltree::Error::NodesLimitReached => MtlxErrorKind::LimitExceeded,
            roxmltree::Error::DtdDetected => MtlxErrorKind::Unsupported,
            _ => MtlxErrorKind::Xml,
        };
        MtlxError::new(kind, err.to_string()).at_position(pos.row, pos.col)
    };
    match Document::parse_with_options(xml, parsing_options(options)) {
        Ok(doc) => Ok((doc, UndeclaredPrefixes::default())),
        Err(roxmltree::Error::UnknownNamespace(..)) => {
            let (text, undeclared) = UndeclaredPrefixes::declare(xml, options, parse_error)?;
            *declared = text;
            let doc = Document::parse_with_options(declared, parsing_options(options))
                .map_err(parse_error)?;
            Ok((doc, undeclared))
        }
        Err(err) => Err(parse_error(err)),
    }
}

/// Reads a 1.38 document into an element [`Tree`] for its upgrade,
/// enforcing the depth and element limits on every element and setting
/// the document's `<xi:include>`s aside. Names are kept as written
/// ([`crate::tree`]).
struct TreeReader<'a, 'input> {
    doc: &'a Document<'input>,
    undeclared: &'a UndeclaredPrefixes,
    options: &'a MtlxOptions,
    element_count: usize,
}

/// Whether `node` is an `<xi:include>` (or an unqualified `<include>`);
/// `xi` undeclared names it too, as `MaterialX` names it.
fn is_include(node: Node<'_, '_>) -> bool {
    let tag = node.tag_name();
    tag.name() == "include"
        && (tag.namespace() == Some(XINCLUDE_NS)
            || tag.namespace().is_none()
            || tag.namespace().and_then(UndeclaredPrefixes::prefix_of) == Some("xi"))
}

/// The tag of `node` as written, after `<`.
fn written_tag<'a>(doc: &'a Document<'_>, node: Node<'_, '_>) -> (Range<usize>, &'a str) {
    let start = node.range().start + 1;
    let text: &'a str = doc.input_text();
    let len = text
        .get(start..)
        .and_then(|rest| rest.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>'))
        .unwrap_or(0);
    (start..start + len, &text[start..start + len])
}

impl<'a, 'input: 'a> TreeReader<'a, 'input> {
    fn error_at(&self, node: Node<'a, 'input>, kind: MtlxErrorKind, message: String) -> MtlxError {
        let pos = self.undeclared.position(self.doc, node.range().start);
        MtlxError::new(kind, message).at_position(pos.row, pos.col)
    }

    /// A name as written, at `range` of the text, in namespace
    /// `namespace` and of local part `local`: the lowering reads it by
    /// that local part, as by its written name when the prefix is
    /// undeclared.
    fn name(
        doc: &'a Document<'input>,
        range: Range<usize>,
        namespace: Option<&str>,
        local: &'a str,
    ) -> Name<'a> {
        let text: &'a str = doc.input_text();
        let written = text.get(range).unwrap_or(local);
        let local = if namespace.and_then(UndeclaredPrefixes::prefix_of).is_some() {
            0
        } else {
            written.len().saturating_sub(local.len())
        };
        Name {
            written: Cow::Borrowed(written),
            local,
        }
    }

    /// The element's category as written: the tag after `<`.
    fn category(doc: &'a Document<'input>, node: Node<'a, 'input>) -> Name<'a> {
        let tag = node.tag_name();
        Self::name(doc, written_tag(doc, node).0, tag.namespace(), tag.name())
    }

    /// The element's attributes as written, its `name` apart, and where
    /// the `name` attribute was among them.
    fn attributes(
        doc: &'a Document<'input>,
        node: Node<'a, 'input>,
    ) -> (Option<(Name<'a>, usize)>, Vec<Attribute<'a>>) {
        let mut name = None;
        let mut attributes = Vec::new();
        for attribute in node.attributes() {
            let written = Self::name(
                doc,
                attribute.range_qname(),
                attribute.namespace(),
                attribute.name(),
            );
            if written.written == "name" {
                name = Some((Name::plain(attribute.value()), attributes.len()));
            } else {
                attributes.push(Attribute {
                    name: written,
                    value: Cow::Borrowed(attribute.value()),
                });
            }
        }
        (name, attributes)
    }

    /// The `<xi:include>` directives among the root's children.
    fn include_directives(
        &self,
        root: Node<'a, 'input>,
    ) -> Result<Vec<IncludeDirective>, MtlxError> {
        let mut includes = Vec::new();
        for child in root.children().filter(|child| is_include(*child)) {
            let href = child.attribute("href").filter(|href| !href.is_empty());
            let Some(href) = href else {
                return Err(self.error_at(
                    child,
                    MtlxErrorKind::InvalidIdentifier,
                    String::from("element `<include>` is missing required `href` attribute"),
                ));
            };
            includes.push(IncludeDirective {
                href: href.to_string(),
                merged: false,
                includes: Vec::new(),
            });
        }
        Ok(includes)
    }

    /// Reads `node`'s children under `parent`, as `elementFromXml` does:
    /// includes are skipped, as is a child whose name a sibling has.
    fn read_children(
        &mut self,
        tree: &mut Tree<'a>,
        parent: ElementId,
        node: Node<'a, 'input>,
        depth: usize,
    ) -> Result<(), MtlxError> {
        for child in node.children().filter(Node::is_element) {
            self.enter_element(child, depth)?;
            if depth == 1 && is_include(child) {
                continue;
            }
            let (name, attributes) = Self::attributes(self.doc, child);
            let (name, name_at) = match name {
                Some((name, at)) => (Some(name), at),
                None => (None, attributes.len()),
            };
            let category = Self::category(self.doc, child);
            let offset = child.range().start;
            if let Some(id) = tree.push_read(parent, category, name, name_at, attributes, offset) {
                self.read_children(tree, id, child, depth + 1)?;
            }
        }
        Ok(())
    }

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
}

/// Adds what an included document brings in to `tree`, as foreign
/// elements ([`crate::tree`]): every top-level element by name, and of
/// nodes and graphs what a connection to them reads (types, ports and the
/// graphs' nodes).
fn graft_document<'a>(tree: &mut Tree<'a>, included: &'a MtlxDocument) {
    let root = Tree::ROOT;
    for def in &included.type_defs {
        tree.push_foreign(root, "typedef", def.name.as_str(), Vec::new());
    }
    for def in &included.node_defs {
        tree.push_foreign(root, "nodedef", def.name.as_str(), Vec::new());
    }
    for graph in &included.node_graphs {
        let Some(id) = tree.push_foreign(root, "nodegraph", graph.name.as_str(), Vec::new()) else {
            continue;
        };
        for input in &graph.inputs {
            graft_input(tree, id, input);
        }
        for node in &graph.nodes {
            graft_node(tree, id, node);
        }
        for output in &graph.outputs {
            graft_output(tree, id, output);
        }
    }
    for implementation in &included.implementations {
        if !matches!(implementation.source, ImplementationSource::NodeGraph(_)) {
            tree.push_foreign(
                root,
                "implementation",
                implementation.name.as_str(),
                Vec::new(),
            );
        }
    }
    for node in &included.nodes {
        graft_node(tree, root, node);
    }
    for output in &included.outputs {
        graft_output(tree, root, output);
    }
    for look in &included.looks {
        tree.push_foreign(root, "look", look.name.as_str(), Vec::new());
    }
    for collection in &included.collections {
        tree.push_foreign(root, "collection", collection.name.as_str(), Vec::new());
    }
    for set in &included.property_sets {
        tree.push_foreign(root, "propertyset", set.name.as_str(), Vec::new());
    }
    for set in &included.variant_sets {
        tree.push_foreign(root, "variantset", set.name.as_str(), Vec::new());
    }
}

/// The attributes of a grafted element that are set.
fn grafted<'a>(attributes: &[(&'static str, &'a Option<String>)]) -> Vec<Attribute<'a>> {
    attributes
        .iter()
        .filter_map(|(key, value)| {
            Some(Attribute {
                name: Name::plain(*key),
                value: Cow::Borrowed(value.as_deref()?),
            })
        })
        .collect()
}

fn graft_node<'a>(tree: &mut Tree<'a>, parent: ElementId, node: &'a ShaderNode) {
    let attributes = grafted(&[("type", &node.type_name)]);
    let Some(id) = tree.push_foreign(
        parent,
        node.category.as_str(),
        node.name.as_str(),
        attributes,
    ) else {
        return;
    };
    for input in &node.inputs {
        graft_input(tree, id, input);
    }
    for output in &node.outputs {
        graft_output(tree, id, output);
    }
}

fn graft_input<'a>(tree: &mut Tree<'a>, parent: ElementId, input: &'a PortInput) {
    let attributes = grafted(&[
        ("type", &input.type_name),
        ("value", &input.value),
        ("nodename", &input.node_name),
        ("nodegraph", &input.node_graph),
        ("interfacename", &input.interface_name),
        ("output", &input.output),
    ]);
    tree.push_foreign(parent, "input", input.name.as_str(), attributes);
}

fn graft_output<'a>(tree: &mut Tree<'a>, parent: ElementId, output: &'a PortOutput) {
    let attributes = grafted(&[
        ("type", &output.type_name),
        ("nodename", &output.node_name),
        ("nodegraph", &output.node_graph),
        ("interfacename", &output.interface_name),
        ("output", &output.output),
    ]);
    tree.push_foreign(parent, "output", output.name.as_str(), attributes);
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
/// `load` is given each include with the location of the document
/// authoring it ([`IncludeRequest`]), and names where it read the included
/// document ([`Included::location`]). Detects include cycles, and documents
/// included twice, by that location, and enforces
/// `options.max_include_depth`. Each included document's
/// [`MtlxDocument::source_uri`] is the `href` of the include in `doc` it
/// came through, as authored, however deeply it is nested: `MaterialX`'s
/// `readFromXmlFile` records the first of an include's parent `href`s
/// (`source/MaterialXFormat/XmlIo.cpp`). Its `<nodedef>`s keep it after the
/// merge ([`MtlxDocument::merge_include`]).
///
/// `doc` is read already: when it was upgraded from 1.38, its upgrade did
/// not see the included elements. [`parse_mtlx_with_includes`] reads the
/// includes first, as `MaterialX` does.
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
    F: FnMut(IncludeRequest<'_>) -> Result<Option<Included>, MtlxError>,
{
    let mut includes = Includes {
        options,
        active: HashSet::new(),
        loaded: HashSet::new(),
        load: &mut load,
    };
    let children = includes.load_all(&mut doc.includes, Nesting::ROOT)?;
    merge_includes(doc, children);
    Ok(())
}

/// The loader of [`resolve_includes_with`], taken as `dyn` so that the
/// traversal compiles once however many loaders call it.
type Loader<'l> = dyn FnMut(IncludeRequest<'_>) -> Result<Option<Included>, MtlxError> + 'l;

/// The include traversal: the loader, and the locations of the documents
/// being read and read already.
struct Includes<'o, 'l> {
    options: &'o MtlxOptions,
    active: HashSet<String>,
    loaded: HashSet<String>,
    load: &'o mut Loader<'l>,
}

impl Includes<'_, '_> {
    /// Reads each document `includes` name that `load` supplies, with its
    /// own includes, for the document at `nesting`; marks the directives.
    fn load_all(
        &mut self,
        includes: &mut [IncludeDirective],
        nesting: Nesting<'_>,
    ) -> Result<Vec<MtlxDocument>, MtlxError> {
        let depth = nesting.depth;
        let mut children = Vec::new();
        if includes.is_empty() {
            return Ok(children);
        }
        if depth >= self.options.max_include_depth {
            return Err(MtlxError::new(
                MtlxErrorKind::LimitExceeded,
                format!(
                    "`xi:include` nesting exceeds limit of {}",
                    self.options.max_include_depth
                ),
            ));
        }
        for include in includes {
            let href = include.href.clone();
            let request = IncludeRequest {
                href: &href,
                parent: nesting.location,
                top: nesting.top.map(|(_, location)| location),
            };
            let Some(Included {
                location,
                text: xml,
            }) = (self.load)(request)?
            else {
                continue;
            };
            if self.active.contains(&location) {
                return Err(MtlxError::new(
                    MtlxErrorKind::CyclicReference,
                    format!("cyclic `xi:include` involving `{location}`"),
                )
                .at_element(&href));
            }
            if self.loaded.contains(&location) {
                include.merged = true;
                continue;
            }
            // A nested document takes the source of the top-level include
            // it came through.
            let top = nesting.top.unwrap_or((&href, &location));
            let source = String::from(top.0);
            self.active.insert(location.clone());
            let options = self.options;
            let mut child = parse_document(
                &xml,
                options,
                Some(self),
                Nesting {
                    depth: depth + 1,
                    top: Some(top),
                    location: Some(&location),
                },
            )?;
            child.source_uri = Some(source);
            self.active.remove(&location);
            include.merged = child.includes.iter().all(|include| include.merged);
            include.includes = core::mem::take(&mut child.includes);
            self.loaded.insert(location);
            children.push(child);
        }
        Ok(children)
    }
}

/// `MaterialX` imports the included documents in order, ahead of the
/// document's own elements (`documentFromXml`): merging the last first
/// leaves them in that order.
///
/// The children of a document share one namespace, and the first element
/// of a name wins: `importLibrary` skips an element named as one the
/// document has already, so an earlier include's beats a later one's, and
/// an include's beats the document's own, whatever their categories
/// (`source/MaterialXCore/Document.cpp`, `Document::importLibrary`;
/// `XmlIo.cpp`, `elementFromXml` skipping a duplicate name). An included
/// element with no `fileprefix` of its own nor its document's takes the
/// including document's, as `importLibrary` copies only the library's
/// own `fileprefix` onto each element it imports.
fn merge_includes(doc: &mut MtlxDocument, mut children: Vec<MtlxDocument>) {
    if children.is_empty() {
        return;
    }
    let mut seen: HashSet<String> = HashSet::new();
    for child in &mut children {
        retain_named(child, &|name| !seen.contains(name));
        each_name(child, &mut |name| {
            seen.insert(String::from(name));
        });
        if let Some(prefix) = &doc.file_prefix {
            inherit_file_prefix(child, prefix);
        }
    }
    retain_named(doc, &|name| !seen.contains(name));
    for child in children.into_iter().rev() {
        doc.merge_include(child);
    }
}

/// Keeps the children of `doc` whose names `keep`.
pub(crate) fn retain_named(doc: &mut MtlxDocument, keep: &dyn Fn(&str) -> bool) {
    doc.type_defs.retain(|element| keep(&element.name));
    doc.node_defs.retain(|element| keep(&element.name));
    doc.node_graphs.retain(|element| keep(&element.name));
    doc.implementations.retain(|element| keep(&element.name));
    doc.nodes.retain(|element| keep(&element.name));
    doc.outputs.retain(|element| keep(&element.name));
    doc.looks.retain(|element| keep(&element.name));
    doc.collections.retain(|element| keep(&element.name));
    doc.property_sets.retain(|element| keep(&element.name));
    doc.variant_sets.retain(|element| keep(&element.name));
}

/// Calls `visit` with the name of each child of `doc`.
pub(crate) fn each_name(doc: &MtlxDocument, visit: &mut dyn FnMut(&str)) {
    doc.type_defs
        .iter()
        .for_each(|element| visit(&element.name));
    doc.node_defs
        .iter()
        .for_each(|element| visit(&element.name));
    doc.node_graphs
        .iter()
        .for_each(|element| visit(&element.name));
    doc.implementations
        .iter()
        .for_each(|element| visit(&element.name));
    doc.nodes.iter().for_each(|element| visit(&element.name));
    doc.outputs.iter().for_each(|element| visit(&element.name));
    doc.looks.iter().for_each(|element| visit(&element.name));
    doc.collections
        .iter()
        .for_each(|element| visit(&element.name));
    doc.property_sets
        .iter()
        .for_each(|element| visit(&element.name));
    doc.variant_sets
        .iter()
        .for_each(|element| visit(&element.name));
}

/// Gives each element of `doc` with no active `fileprefix` `prefix`.
fn inherit_file_prefix(doc: &mut MtlxDocument, prefix: &str) {
    let inherit = |active: &mut Option<String>| {
        active.get_or_insert_with(|| String::from(prefix));
    };
    let inputs = |inputs: &mut [PortInput]| {
        for input in inputs {
            inherit(&mut input.file_prefix);
        }
    };
    let node = |node: &mut ShaderNode| {
        inherit(&mut node.file_prefix);
        inputs(&mut node.inputs);
    };
    for graph in &mut doc.node_graphs {
        inherit(&mut graph.file_prefix);
        inputs(&mut graph.inputs);
        graph.nodes.iter_mut().for_each(node);
    }
    doc.nodes.iter_mut().for_each(node);
}

/// An element the lowering reads: one of the parsed XML, for a document
/// read as written, or of the upgraded [`Tree`] of a 1.38 one.
#[derive(Clone, Copy)]
enum At<'t, 'input> {
    Xml(Node<'t, 'input>),
    Tree(&'t Tree<'t>, ElementId),
}

/// The element children of an [`At`], in order; a tree's foreign
/// elements are not the document's own, and are left out.
enum Children<'t, 'input> {
    Xml(roxmltree::Children<'t, 'input>),
    Tree(&'t Tree<'t>, core::slice::Iter<'t, ElementId>),
}

impl<'t, 'input> Iterator for Children<'t, 'input> {
    type Item = At<'t, 'input>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Xml(children) => children.find(Node::is_element).map(At::Xml),
            Self::Tree(tree, children) => children
                .by_ref()
                .copied()
                .find(|&id| !tree.is_foreign(id))
                .map(|id| At::Tree(tree, id)),
        }
    }
}

/// Lowers a document to the typed [`MtlxDocument`]: the parsed XML of one
/// read as written, enforcing the depth and element limits on the elements
/// it reads, or the upgraded tree of a 1.38 one, whose reading enforced
/// them. Either way categories and attributes are looked up by local name.
struct Lowering<'t, 'input> {
    doc: &'t Document<'input>,
    undeclared: &'t UndeclaredPrefixes,
    options: &'t MtlxOptions,
    element_count: Cell<usize>,
}

impl<'t, 'input: 't> Lowering<'t, 'input> {
    fn children(&self, at: At<'t, 'input>) -> Children<'t, 'input> {
        match at {
            At::Xml(node) => Children::Xml(node.children()),
            At::Tree(tree, id) => Children::Tree(tree, tree.children(id).iter()),
        }
    }

    /// The category: the local name, or the name as written under an
    /// undeclared prefix.
    fn category(&self, at: At<'t, 'input>) -> &'t str {
        match at {
            At::Xml(node)
                if node
                    .tag_name()
                    .namespace()
                    .and_then(UndeclaredPrefixes::prefix_of)
                    .is_some() =>
            {
                written_tag(self.doc, node).1
            }
            At::Xml(node) => node.tag_name().name(),
            At::Tree(tree, id) => tree.local_category(id),
        }
    }

    /// The first attribute of local name `key`; one under an undeclared
    /// prefix goes by its name as written.
    fn attr(&self, at: At<'t, 'input>, key: &str) -> Option<&'t str> {
        match at {
            At::Xml(node) if self.undeclared.is_empty() => node.attribute(key),
            At::Xml(node) => node
                .attributes()
                .find(|attribute| {
                    attribute.name() == key
                        && attribute
                            .namespace()
                            .and_then(UndeclaredPrefixes::prefix_of)
                            .is_none()
                })
                .map(|attribute| attribute.value()),
            At::Tree(tree, id) => tree.local_attribute(id, key),
        }
    }

    /// `Element::getNamespace` at or above `at`: the nearest non-empty
    /// `namespace`.
    fn namespace_in_scope(&self, at: At<'t, 'input>) -> Option<String> {
        let namespace = match at {
            At::Xml(node) => node.ancestors().filter(Node::is_element).find_map(|node| {
                self.attr(At::Xml(node), "namespace")
                    .filter(|ns| !ns.is_empty())
            }),
            At::Tree(tree, id) => {
                let mut current = Some(id);
                let mut found = None;
                while let Some(element) = current {
                    if let Some(namespace) = tree
                        .local_attribute(element, "namespace")
                        .filter(|ns| !ns.is_empty())
                    {
                        found = Some(namespace);
                        break;
                    }
                    current = tree.parent(element);
                }
                found
            }
        };
        namespace.map(ToString::to_string)
    }

    fn error_at(
        &self,
        at: At<'t, 'input>,
        kind: MtlxErrorKind,
        message: impl Into<String>,
    ) -> MtlxError {
        let offset = match at {
            At::Xml(node) => node.range().start,
            At::Tree(tree, id) => tree.offset(id),
        };
        let pos = self.undeclared.position(self.doc, offset);
        MtlxError::new(kind, message).at_position(pos.row, pos.col)
    }

    /// Counts an element of the parsed XML against the limits, at nesting
    /// `depth`.
    fn enter_element(&self, at: At<'t, 'input>, depth: usize) -> Result<(), MtlxError> {
        if matches!(at, At::Tree(..)) {
            return Ok(());
        }
        if depth > self.options.max_depth {
            return Err(self.error_at(
                at,
                MtlxErrorKind::LimitExceeded,
                format!(
                    "XML element nesting exceeds limit of {}",
                    self.options.max_depth
                ),
            ));
        }
        let count = self.element_count.get() + 1;
        self.element_count.set(count);
        if count > self.options.max_elements {
            return Err(self.error_at(
                at,
                MtlxErrorKind::LimitExceeded,
                format!(
                    "XML element count exceeds limit of {}",
                    self.options.max_elements
                ),
            ));
        }
        Ok(())
    }

    fn require_attr(&self, node: At<'t, 'input>, key: &str) -> Result<String, MtlxError> {
        match self.attr(node, key) {
            Some(v) if !v.is_empty() => Ok(v.to_string()),
            _ => Err(self.error_at(
                node,
                MtlxErrorKind::InvalidIdentifier,
                format!(
                    "element `<{}>` is missing required `{key}` attribute",
                    self.category(node)
                ),
            )),
        }
    }

    fn parse_root(&self, root: At<'t, 'input>) -> Result<MtlxDocument, MtlxError> {
        let ctx = ScopeContext::default().child(self, root);
        let mut out = MtlxDocument {
            version: self.attr(root, "version").map(ToString::to_string),
            color_space: ctx.color_space.clone(),
            cms: self.attr(root, "cms").map(ToString::to_string),
            cms_config: self.attr(root, "cmsconfig").map(ToString::to_string),
            file_prefix: ctx.file_prefix.clone(),
            namespace: self.attr(root, "namespace").map(ToString::to_string),
            ..MtlxDocument::default()
        };

        for child in self.children(root) {
            self.enter_element(child, 1)?;
            if let At::Xml(node) = child
                && is_include(node)
            {
                let href = self.require_attr(child, "href")?;
                out.includes.push(IncludeDirective {
                    href,
                    merged: false,
                    includes: Vec::new(),
                });
                continue;
            }
            match self.category(child) {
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
                            target: self.attr(child, "target").map(ToString::to_string),
                            source: ImplementationSource::NodeGraph(graph.name.clone()),
                        });
                    }
                    out.node_graphs.push(graph);
                }
                "implementation" => out.implementations.push(self.parse_implementation(child)?),
                "output" => out.outputs.push(self.parse_output(child)?),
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
                    semantic: self.attr(child, "semantic").map(ToString::to_string),
                    context: self.attr(child, "context").map(ToString::to_string),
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
        &self,
        node: At<'t, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<NodeDef, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(self, node);
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();

        for child in self.children(node) {
            self.enter_element(child, depth + 1)?;
            match self.category(child) {
                "input" => inputs.push(self.parse_input(child, &ctx)?),
                "output" => outputs.push(self.parse_output(child)?),
                _ => {}
            }
        }

        Ok(NodeDef {
            name,
            node: self.attr(node, "node").map(ToString::to_string),
            node_group: self.attr(node, "nodegroup").map(ToString::to_string),
            inherit: self.attr(node, "inherit").map(ToString::to_string),
            type_name: self.attr(node, "type").map(ToString::to_string),
            version: self.attr(node, "version").map(ToString::to_string),
            is_default_version: self.attr(node, "isdefaultversion") == Some("true"),
            namespace: self.namespace_in_scope(node),
            target: self.attr(node, "target").map(ToString::to_string),
            doc: self.attr(node, "doc").map(ToString::to_string),
            color_space: ctx.color_space,
            internal_geom_props: self
                .attr(node, "internalgeomprops")
                .map(ToString::to_string),
            inputs,
            outputs,
            source_uri: None,
        })
    }

    fn parse_nodegraph(
        &self,
        node: At<'t, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<NodeGraph, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(self, node);
        let mut inputs = Vec::new();
        let mut nodes = Vec::new();
        let mut outputs = Vec::new();

        for child in self.children(node) {
            self.enter_element(child, depth + 1)?;
            match self.category(child) {
                "input" => inputs.push(self.parse_input(child, &ctx)?),
                "output" => outputs.push(self.parse_output(child)?),
                "backdrop" => {}
                _ => nodes.push(self.parse_shader_node(child, &ctx, depth + 1)?),
            }
        }

        Ok(NodeGraph {
            name,
            node_def: self.attr(node, "nodedef").map(ToString::to_string),
            file_prefix: ctx.file_prefix,
            color_space: ctx.color_space,
            doc: self.attr(node, "doc").map(ToString::to_string),
            inputs,
            nodes,
            outputs,
        })
    }

    fn parse_implementation(&self, node: At<'t, 'input>) -> Result<Implementation, MtlxError> {
        let name = self.require_attr(node, "name")?;
        // `NodeDef::getImplementation` reads an `<implementation>` naming
        // a node graph as that graph (`Implementation::hasNodeGraph`).
        let source = match self
            .attr(node, "nodegraph")
            .filter(|graph| !graph.is_empty())
        {
            Some(graph) => ImplementationSource::LinkedNodeGraph(graph.to_string()),
            None => ImplementationSource::Code {
                file: self.attr(node, "file").map(ToString::to_string),
                function: self.attr(node, "function").map(ToString::to_string),
            },
        };
        Ok(Implementation {
            name,
            node_def: self
                .attr(node, "nodedef")
                .filter(|name| !name.is_empty())
                .map(ToString::to_string),
            target: self.attr(node, "target").map(ToString::to_string),
            source,
        })
    }

    fn parse_shader_node(
        &self,
        node: At<'t, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<ShaderNode, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(self, node);
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();

        for child in self.children(node) {
            self.enter_element(child, depth + 1)?;
            match self.category(child) {
                "input" => inputs.push(self.parse_input(child, &ctx)?),
                "output" => outputs.push(self.parse_output(child)?),
                _ => {}
            }
        }

        Ok(ShaderNode {
            category: self.category(node).to_string(),
            namespace: self.namespace_in_scope(node),
            name,
            type_name: self.attr(node, "type").map(ToString::to_string),
            node_def: self.attr(node, "nodedef").map(ToString::to_string),
            version: self.attr(node, "version").map(ToString::to_string),
            target: self.attr(node, "target").map(ToString::to_string),
            file_prefix: ctx.file_prefix,
            color_space: ctx.color_space,
            doc: self.attr(node, "doc").map(ToString::to_string),
            inputs,
            outputs,
        })
    }

    fn parse_input(
        &self,
        node: At<'t, 'input>,
        parent_ctx: &ScopeContext,
    ) -> Result<PortInput, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(self, node);
        let explicit_color_space = self.attr(node, "colorspace").map(ToString::to_string);
        Ok(PortInput {
            name,
            type_name: self.attr(node, "type").map(ToString::to_string),
            value: self.attr(node, "value").map(ToString::to_string),
            node_name: self.attr(node, "nodename").map(ToString::to_string),
            node_graph: self.attr(node, "nodegraph").map(ToString::to_string),
            interface_name: self.attr(node, "interfacename").map(ToString::to_string),
            output: self.attr(node, "output").map(ToString::to_string),
            channels: self.attr(node, "channels").map(ToString::to_string),
            color_space: ctx.color_space,
            explicit_color_space,
            file_prefix: ctx.file_prefix,
            unit: self.attr(node, "unit").map(ToString::to_string),
            unit_type: self.attr(node, "unittype").map(ToString::to_string),
            default_geom_prop: self.attr(node, "defaultgeomprop").map(ToString::to_string),
            uniform: matches!(self.attr(node, "uniform"), Some("true" | "1")),
            ui_name: self.attr(node, "uiname").map(ToString::to_string),
            doc: self.attr(node, "doc").map(ToString::to_string),
            help_text: self.attr(node, "helptext").map(ToString::to_string),
            ui_folder: self.attr(node, "uifolder").map(ToString::to_string),
            ui_range: UiRange {
                min: self.attr(node, "uimin").map(ToString::to_string),
                max: self.attr(node, "uimax").map(ToString::to_string),
                soft_min: self.attr(node, "uisoftmin").map(ToString::to_string),
                soft_max: self.attr(node, "uisoftmax").map(ToString::to_string),
                step: self.attr(node, "uistep").map(ToString::to_string),
            },
            enum_names: self.attr(node, "enum").map(ToString::to_string),
            enum_values: self.attr(node, "enumvalues").map(ToString::to_string),
            target: self.attr(node, "target").map(ToString::to_string),
        })
    }

    fn parse_output(&self, node: At<'t, 'input>) -> Result<PortOutput, MtlxError> {
        let name = self.require_attr(node, "name")?;
        Ok(PortOutput {
            name,
            type_name: self.attr(node, "type").map(ToString::to_string),
            value: self.attr(node, "value").map(ToString::to_string),
            default: self.attr(node, "default").map(ToString::to_string),
            default_input: self.attr(node, "defaultinput").map(ToString::to_string),
            node_name: self.attr(node, "nodename").map(ToString::to_string),
            node_graph: self.attr(node, "nodegraph").map(ToString::to_string),
            interface_name: self.attr(node, "interfacename").map(ToString::to_string),
            output: self.attr(node, "output").map(ToString::to_string),
            channels: self.attr(node, "channels").map(ToString::to_string),
            explicit_color_space: self.attr(node, "colorspace").map(ToString::to_string),
            doc: self.attr(node, "doc").map(ToString::to_string),
        })
    }

    fn parse_look(&self, node: At<'t, 'input>, depth: usize) -> Result<Look, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let mut material_assigns = Vec::new();
        for child in self.children(node) {
            self.enter_element(child, depth + 1)?;
            if self.category(child) == "materialassign" {
                let assign_name = self.require_attr(child, "name")?;
                let material = self.require_attr(child, "material")?;
                let mut variant_assigns = Vec::new();
                for vchild in self.children(child) {
                    self.enter_element(vchild, depth + 2)?;
                    if self.category(vchild) == "variantassign" {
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
                    geom: self.attr(child, "geom").map(ToString::to_string),
                    collection: self.attr(child, "collection").map(ToString::to_string),
                    exclusive: matches!(self.attr(child, "exclusive"), Some("true" | "1")),
                    doc: self.attr(child, "doc").map(ToString::to_string),
                    variant_assigns,
                });
            }
        }
        Ok(Look {
            name,
            inherit: self.attr(node, "inherit").map(ToString::to_string),
            doc: self.attr(node, "doc").map(ToString::to_string),
            material_assigns,
        })
    }

    fn parse_collection(&self, node: At<'t, 'input>) -> Result<Collection, MtlxError> {
        let name = self.require_attr(node, "name")?;
        Ok(Collection {
            name,
            include_geom: self.attr(node, "includegeom").map(ToString::to_string),
            exclude_geom: self.attr(node, "excludegeom").map(ToString::to_string),
            include_collection: self
                .attr(node, "includecollection")
                .map(ToString::to_string),
            doc: self.attr(node, "doc").map(ToString::to_string),
        })
    }

    fn parse_propertyset(
        &self,
        node: At<'t, 'input>,
        depth: usize,
    ) -> Result<PropertySet, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let mut properties = Vec::new();
        for child in self.children(node) {
            self.enter_element(child, depth + 1)?;
            if self.category(child) == "property" {
                let prop_name = self.require_attr(child, "name")?;
                properties.push(MtlxProperty {
                    name: prop_name,
                    target: self.attr(child, "target").map(ToString::to_string),
                    type_name: self.attr(child, "type").map(ToString::to_string),
                    value: self.attr(child, "value").map(ToString::to_string),
                });
            }
        }
        Ok(PropertySet { name, properties })
    }

    fn parse_variantset(
        &self,
        node: At<'t, 'input>,
        parent_ctx: &ScopeContext,
        depth: usize,
    ) -> Result<VariantSet, MtlxError> {
        let name = self.require_attr(node, "name")?;
        let ctx = parent_ctx.child(self, node);
        let mut variants = Vec::new();
        for child in self.children(node) {
            self.enter_element(child, depth + 1)?;
            if self.category(child) == "variant" {
                let var_name = self.require_attr(child, "name")?;
                let vctx = ctx.child(self, child);
                let mut inputs = Vec::new();
                for vchild in self.children(child) {
                    self.enter_element(vchild, depth + 2)?;
                    if self.category(vchild) == "input" {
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

#[cfg(test)]
mod tests {
    extern crate std;

    use alloc::{
        format,
        string::{String, ToString},
        vec::Vec,
    };
    use std::fs;

    use super::{TreeReader, parse_xml};
    use crate::{
        MtlxOptions,
        tree::{ElementId, Tree},
        upgrade,
    };

    /// The upgrade oracle's fixtures (`layerstack_conformance`).
    const FIXTURES: &str = "../layerstack_conformance/fixtures/materialx_upgrade";

    /// The element tree of `xml`, upgraded when `upgrade`, as one line per
    /// element: its category, name and attributes as written, in order,
    /// indented by depth.
    fn tree_lines(xml: &str, upgrade: bool) -> Vec<String> {
        let options = MtlxOptions::default();
        let mut declared = String::new();
        let (doc, undeclared) = parse_xml(xml, &options, &mut declared).expect("parse");
        let mut reader = TreeReader {
            doc: &doc,
            undeclared: &undeclared,
            options: &options,
            element_count: 1,
        };
        let root = doc.root_element();
        let mut tree = Tree::new(TreeReader::attributes(&doc, root).1, root.range().start);
        reader
            .read_children(&mut tree, Tree::ROOT, root, 1)
            .expect("read");
        if upgrade {
            upgrade::upgrade_version(&mut tree).expect("upgrade");
        }
        let mut lines = Vec::new();
        push_lines(&tree, Tree::ROOT, 0, &mut lines);
        lines
    }

    fn push_lines(tree: &Tree<'_>, id: ElementId, depth: usize, lines: &mut Vec<String>) {
        let mut line = format!(
            "{:indent$}<{} {}",
            "",
            tree.category(id),
            tree.name(id),
            indent = depth * 2
        );
        for (key, value) in tree.attributes(id) {
            line.push_str(&format!(" {key}={value:?}"));
        }
        lines.push(line);
        for &child in tree.children(id) {
            push_lines(tree, child, depth + 1, lines);
        }
    }

    #[test]
    fn upgraded_trees_match_materialx_element_for_element() {
        // The oracle's documents, as `MaterialX` 1.39.5 writes them: every
        // element, attribute and child in order. Typed reading drops what
        // the translation does not use; this does not.
        let mut names: Vec<_> = fs::read_dir(FIXTURES)
            .expect("fixtures")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .to_string()
            })
            .filter(|name| name.ends_with(".mtlx"))
            .collect();
        names.sort();
        let mut compared = 0;
        for name in names {
            let source = fs::read_to_string(format!("{FIXTURES}/{name}")).expect("fixture");
            let oracle = fs::read_to_string(format!("{FIXTURES}/upgraded/{name}")).expect("oracle");
            // Included elements are compared typed, by the conformance
            // test, which reads them.
            if oracle.starts_with("UPGRADE FAILED") || source.contains("xi:include") {
                continue;
            }
            let ours = tree_lines(&source, true);
            let theirs = tree_lines(&oracle, false);
            let first = ours.iter().zip(&theirs).position(|(a, b)| a != b);
            assert!(
                first.is_none() && ours.len() == theirs.len(),
                "{name}: at element {first:?}:\n ours   {:?}\n theirs {:?}",
                first.map(|at| &ours[at]),
                first.map(|at| &theirs[at]),
            );
            compared += 1;
        }
        assert!(compared > 10, "only {compared} fixtures compared");
    }
}

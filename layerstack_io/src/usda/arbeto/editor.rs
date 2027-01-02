// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Sibling prim and property editing. The caller owns the file and all gaps.

use super::{LayerSyntax, limits, read_node, validate};
use crate::usda::{ReadResult, Span, diagnostic::Diagnostic, too_large};
use ::arbeto::{
    Document, DocumentChange, DocumentError, RegionAnchor, Span as ByteSpan, SyntaxChange,
    SyntaxNode,
};
use alloc::{string::ToString, vec::Vec};
use core::{fmt, ops::Range};

mod live;
use layerstack::{AssetResolver, LayerId, PathInterner, TokenInterner};

#[allow(
    unreachable_pub,
    clippy::allow_attributes_without_reason,
    reason = "the generated module also offers unused whole-input entry points"
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/editor.rs"));
}

/// Shared USDA grammar for editing sibling prims and their properties. Build once per application.
///
/// ```rust
/// use layerstack_io::usda::arbeto::{parse, PrimParser};
///
/// let parser = PrimParser::default();
/// let file = parse("#usda 1.0\ndef \"A\" {}\ndef \"B\" {}\n").unwrap();
/// let mut index = parser.index(&file);
/// let revision = index.document().revision();
/// let edit = index.replace(revision, 0, "def \"Longer\" {}").unwrap();
/// assert_eq!(edit.parsed, 0..1);
/// assert_eq!(index.document().region(1).unwrap().root().text(), "def \"B\" {}");
/// ```
pub struct PrimParser(generated::Language);

impl fmt::Debug for PrimParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimParser").finish_non_exhaustive()
    }
}

impl Default for PrimParser {
    fn default() -> Self {
        Self(generated::Language::new().expect("grammar checked by build.rs"))
    }
}

impl PrimParser {
    /// Build an independent editable region for each direct root prim.
    /// Nested prims, variants and comments stay with their enclosing root.
    /// Opening parses each region once and then the layer syntax may be dropped.
    #[must_use]
    pub fn index(&self, layer: &LayerSyntax<'_>) -> PrimIndex<'_> {
        let root = layer.0.matched().expect("complete layer");
        PrimIndex {
            document: self.open(root.text(), root, generated::Root::Prim),
        }
    }

    /// Index the direct children of the prim starting at the given byte.
    ///
    /// For a scene under one large `World`, pass the start of its `def`
    /// token. A change to one child then leaves its siblings alone. Returns
    /// `None` if no prim starts there. The index retains file coordinates.
    /// [`PrimIndex::read`] emits an isolated fragment rooted at the child.
    #[must_use]
    pub fn index_children(&self, layer: &LayerSyntax<'_>, start: usize) -> Option<PrimIndex<'_>> {
        let parent = body(layer, start)?;
        Some(PrimIndex {
            document: self.open(layer.root().text(), parent, generated::Root::Prim),
        })
    }

    /// Index the direct attributes and relationships of the prim at byte
    /// `start`. An array is parsed once on opening and retained when another
    /// property changes. Nested prims and variant branches have their own
    /// scopes. Returns `None` for a non-prim start.
    ///
    /// ```rust
    /// use layerstack_io::usda::arbeto::{parse, PrimParser};
    /// let file = parse("#usda 1.0\ndef Mesh \"M\" {\nint[] ids = [1, 2]\nint x = 3\n}\n").unwrap();
    /// let parser = PrimParser::default();
    /// let mut properties = parser.index_properties(&file, 10).unwrap();
    /// let edit = properties.replace(properties.document().revision(), 1, "int x = 4").unwrap();
    /// assert_eq!(edit.parsed, 1..2);
    /// assert_eq!(edit.reused_bytes, "int[] ids = [1, 2]".len());
    /// ```
    #[must_use]
    pub fn index_properties(
        &self,
        layer: &LayerSyntax<'_>,
        start: usize,
    ) -> Option<PropertyIndex<'_>> {
        let parent = body(layer, start)?;
        let source = layer.root().text();
        Some(PropertyIndex {
            document: self.open(source, parent, generated::Root::Property),
            start: parent.span().start,
            trailing: source.len() - parent.span().end,
        })
    }

    fn open(
        &self,
        source: &str,
        parent: SyntaxNode<'_, 'static, '_>,
        entry: generated::Root,
    ) -> Document<'_, 'static> {
        let spans: Vec<_> = parent
            .named_children()
            .filter(|node| match entry {
                generated::Root::Prim => node.is_rule("prim"),
                generated::Root::Property => {
                    node.is_rule("attribute") || node.is_rule("relationship")
                }
            })
            .map(|node| node.span())
            .collect();
        let mut document = self.0.document_with_limits(entry, limits());
        document
            .update(0, source, &spans)
            .expect("ordered subranges of one layer");
        document
    }
}

fn body<'t, 's>(layer: &'t LayerSyntax<'s>, start: usize) -> Option<SyntaxNode<'t, 'static, 's>> {
    layer
        .root()
        .path_to_offset(start)
        .find(|node| node.span().start == start && node.is_rule("prim"))?
        .child_by_rule("body")
}

fn check_size(bytes: usize, removed: usize, inserted: usize) -> Result<(), DocumentError> {
    bytes
        .checked_sub(removed)
        .and_then(|n| n.checked_add(inserted))
        .filter(|&n| !too_large(n))
        .map(|_| ())
        .ok_or(DocumentError::OffsetOverflow)
}

fn check_replacement(
    document: &Document<'_, 'static>,
    index: usize,
    text: &str,
) -> Result<(), DocumentError> {
    let old = document
        .region(index)
        .ok_or(DocumentError::UnknownRegion { index })?;
    check_size(document.source_len(), old.root().text().len(), text.len())
}

/// Editable declarations in one prim body, in file byte coordinates.
///
/// This index checks syntax only. A whole-file parse is still needed to
/// check the surrounding body, including separators and nesting limits.
/// Rebuild if an edit changes scope or introduces a new child prim.
pub struct PropertyIndex<'a> {
    document: Document<'a, 'static>,
    start: usize,
    trailing: usize,
}

impl fmt::Debug for PropertyIndex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PropertyIndex")
            .field("revision", &self.document.revision())
            .field("bytes", &self.document.source_len())
            .finish_non_exhaustive()
    }
}

impl<'a> PropertyIndex<'a> {
    /// Inspect property syntax, errors and current file offsets.
    #[must_use]
    pub fn document(&self) -> &Document<'a, 'static> {
        &self.document
    }

    /// Replace one declaration without its separator or trailing comment.
    /// Invalid syntax is retained for inspection while typing.
    ///
    /// # Errors
    ///
    /// A stale revision, invalid index, parser limit or oversized layer rejects the edit.
    pub fn replace(
        &mut self,
        revision: u64,
        index: usize,
        text: &str,
    ) -> Result<DocumentChange, DocumentError> {
        check_replacement(&self.document, index, text)?;
        self.document.replace_region(revision, index, text)
    }

    /// Track a property through edits to its siblings. Advance the anchor
    /// through each successful change and use [`Document::resolve`] to read
    /// its current span. Replacing the property itself retires the anchor.
    pub fn anchor(&mut self, index: usize) -> Option<RegionAnchor> {
        self.document.anchor_region(index)
    }

    /// Like [`Self::replace`], also compare the old and new property syntax.
    /// Returns `None` for identical text. The USDA grammar uses explicit
    /// separators, so even whitespace changes may affect syntax.
    ///
    /// A spelling change can alter the value. Check [`Self::document`] for
    /// syntax errors before lowering and validate any semantic changes.
    ///
    /// # Errors
    ///
    /// A stale revision, invalid index, parser limit or oversized layer rejects the edit.
    pub fn replace_with_diff(
        &mut self,
        revision: u64,
        index: usize,
        text: &str,
    ) -> Result<(DocumentChange, Option<SyntaxChange>), DocumentError> {
        check_replacement(&self.document, index, text)?;
        self.document
            .replace_region_with_diff(revision, index, text)
    }

    /// Insert, delete or reframe complete properties inside this prim.
    /// Supply the old property indices and file bytes, including any affected
    /// separators. The new property spans are relative to `inserted`, excluding
    /// separators. The host must preserve valid gaps and scope. Child prims,
    /// variants and order statements are invisible to this index.
    ///
    /// # Errors
    ///
    /// Edits outside the body, oversized layers and errors from
    /// [the document](Document::splice_regions) leave the index intact.
    pub fn splice(
        &mut self,
        revision: u64,
        range: Range<usize>,
        removed: ByteSpan,
        inserted: &str,
        spans: &[ByteSpan],
    ) -> Result<DocumentChange, DocumentError> {
        let len = self.document.source_len();
        if removed.start < self.start
            || removed.start > removed.end
            || removed.end > len - self.trailing
        {
            return Err(DocumentError::InvalidSplice {
                start: range.start,
                end: range.end,
                removed,
            });
        }
        check_size(len, removed.end - removed.start, inserted.len())?;
        self.document
            .splice_regions(revision, range, removed, inserted, spans)
    }
}

/// An editable index of sibling prims in file coordinates.
///
/// Rebuild from a new [`super::parse`] when a change adds or removes a
/// sibling, affects a gap, or changes the layer metadata or root order.
pub struct PrimIndex<'a> {
    document: Document<'a, 'static>,
}

impl fmt::Debug for PrimIndex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimIndex")
            .field("revision", &self.document.revision())
            .field("bytes", &self.document.source_len())
            .finish_non_exhaustive()
    }
}

impl<'a> PrimIndex<'a> {
    /// Inspect syntax, locate an edit with [`Document::region_for_edit`] or
    /// read a region's errors at its current file offset.
    #[must_use]
    pub fn document(&self) -> &Document<'a, 'static> {
        &self.document
    }

    /// Replace the complete text of one prim, excluding adjacent trivia.
    /// Invalid syntax is retained while typing. The region reports grammar
    /// errors. [`Self::read`] also checks identifiers and reserved type names.
    ///
    /// # Errors
    ///
    /// A stale revision, invalid index or oversized file leaves the index unchanged.
    pub fn replace(
        &mut self,
        revision: u64,
        index: usize,
        text: &str,
    ) -> Result<DocumentChange, DocumentError> {
        check_replacement(&self.document, index, text)?;
        self.document.replace_region(revision, index, text)
    }

    /// Emit just this prim and its descendants into an isolated authored layer.
    /// Diagnostics use file offsets. This omits layer metadata, sibling prims
    /// and composition, so keep the last good scene when a read reports errors.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic for a missing region or invalid syntax.
    pub fn read(
        &self,
        index: usize,
        id: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
        resolver: &mut dyn AssetResolver,
    ) -> Result<ReadResult, Diagnostic> {
        self.read_under(index, id, tokens, paths, resolver, None)
    }

    fn read_under(
        &self,
        index: usize,
        id: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
        resolver: &mut dyn AssetResolver,
        parent: Option<layerstack::PathId>,
    ) -> Result<ReadResult, Diagnostic> {
        let region = self
            .document
            .region(index)
            .ok_or_else(|| Diagnostic::error(Span::new(0, 0), "unknown prim"))?;
        if let Some(error) = region.errors().next() {
            return Err(Diagnostic::error(
                Span::new(error.span.start as u32, error.span.end as u32),
                error.to_string(),
            ));
        }
        let root = region.root();
        let start = root.span().start as u32;
        let node = root.child_by_rule("prim").ok_or_else(|| {
            Diagnostic::error(Span::new(start, start), "expected one complete prim")
        })?;
        validate(node)?;
        let mut result = read_node(node, id, tokens, paths, resolver, parent);
        for diagnostic in result
            .lower_diagnostics
            .iter_mut()
            .chain(&mut result.emitted.diagnostics)
        {
            diagnostic.span.start += start;
            diagnostic.span.end += start;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usda::{arbeto::parse, read_usda, save_usda};
    use layerstack::NoAssets;

    #[test]
    fn a_relocated_mesh_payload_keeps_its_identity_while_a_scalar_is_edited() {
        use ::arbeto::SyntaxChangeKind;
        let source = r#"#usda 1.0
def Mesh "M" {
    double size = 1
    point3f[] points = [(1, 2, 3)]
}
"#;
        let parser = PrimParser::default();
        let mut props = parser
            .index_properties(&parse(source).unwrap(), 10)
            .unwrap();
        let points = props.anchor(1).unwrap();
        let start = source.find("point3f").unwrap();
        let buffer = props
            .document()
            .resolve(&points)
            .unwrap()
            .root()
            .text()
            .as_ptr();
        let value = source.find("1\n").unwrap();
        let (edit, diff) = props
            .replace_with_diff(points.revision(), 0, "double size = 2.5")
            .unwrap();
        let diff = diff.unwrap();
        assert_eq!(diff.kind, SyntaxChangeKind::Spelling);
        assert_eq!(diff.old, ByteSpan::new(value, value + 1));
        assert_eq!(diff.new, ByteSpan::new(value, value + 3));
        let points = points.advance(&edit).unwrap();
        let at = start + 2;
        let extra = "int count = 1; ";
        let splice = props
            .splice(
                points.revision(),
                1..1,
                ByteSpan::new(at, at),
                extra,
                &[ByteSpan::new(0, "int count = 1".len())],
            )
            .unwrap();
        assert!(props.document().error_regions().next().is_none());
        let points = points.advance(&splice).unwrap();
        let node = props.document().resolve(&points).unwrap().root();
        assert_eq!(points.index(), 2);
        assert_eq!(node.span().start, at + extra.len());
        assert_eq!(node.text().as_ptr(), buffer);

        let (edit, diff) = props
            .replace_with_diff(points.revision(), 0, "double size = ?")
            .unwrap();
        assert_eq!(diff.unwrap().kind, SyntaxChangeKind::Structure);
        assert!(
            props
                .document()
                .region(0)
                .unwrap()
                .root()
                .contains_recovery()
        );
        let points = points.advance(&edit).unwrap();
        assert!(
            !props
                .document()
                .resolve(&points)
                .unwrap()
                .root()
                .contains_recovery()
        );
    }

    #[test]
    fn edit_a_mesh_property_without_reparsing_geometry_or_nested_scopes() {
        let parser = PrimParser::default();
        let source = r#"#usda 1.0
def "World" {
    def Mesh "Mesh" {
        point3f[] points = [(1, 2, 3), (4, 5, 6)]
        def "Child" {
            int inside = 2
        }
        double size = 1 # 雪
        rel owner = </World>
    }
}
"#;
        let at = source.find("def Mesh").unwrap();
        let layer = parse(source).unwrap();
        assert!(parser.index_properties(&layer, at + 1).is_none());
        let mut props = parser.index_properties(&layer, at).unwrap();
        let doc = props.document();
        assert_eq!(doc.regions().len(), 3);
        assert!(doc.regions().all(|r| !r.has_errors()));
        let points = doc.region(0).unwrap().root().text().as_ptr();
        let rev = doc.revision();
        let damaged = "double size = ?";
        let change = props.replace(rev, 1, damaged).unwrap();
        assert_eq!(change.parsed_bytes, damaged.len());
        assert_eq!(change.parsed, 1..2);
        let region = props.document().region(1).unwrap();
        assert!(region.has_errors());
        assert!(region.errors().next().unwrap().span.start >= source.find("double size").unwrap());
        assert!(matches!(
            props.replace(rev, 1, "int x"),
            Err(DocumentError::StaleRevision { .. })
        ));
        let fixed = "double size = 123.5";
        props
            .replace(props.document().revision(), 1, fixed)
            .unwrap();
        let mut edited = source.replace("double size = 1", fixed);
        let before = edited.find("rel owner").unwrap();
        let inserted = "int count = 2; ";
        let edit = props
            .splice(
                props.document().revision(),
                2..2,
                ByteSpan::new(before, before),
                inserted,
                &[ByteSpan::new(0, inserted.len() - 2)],
            )
            .unwrap();
        assert_eq!(edit.parsed, 2..3);
        edited.insert_str(before, inserted);
        let fresh = parser
            .index_properties(&parse(&edited).unwrap(), at)
            .unwrap();
        assert_eq!(props.document().source_len(), edited.len());
        assert_eq!(props.document().regions().len(), 4);
        for (a, b) in props.document().regions().zip(fresh.document().regions()) {
            assert!(!a.has_errors());
            assert_eq!(a.root().span(), b.root().span());
            assert_eq!(a.root().text(), b.root().text());
        }
        props
            .splice(
                props.document().revision(),
                2..3,
                ByteSpan::new(before, before + inserted.len()),
                "",
                &[],
            )
            .unwrap();
        let doc = props.document();
        assert_eq!(doc.region(0).unwrap().root().text().as_ptr(), points);
        assert_eq!(doc.region(2).unwrap().root().span().start, before);
        assert_eq!(doc.region(2).unwrap().root().text(), "rel owner = </World>");
    }

    #[test]
    fn an_empty_body_can_accept_a_property_but_not_a_header_edit() {
        let parser = PrimParser::default();
        let source = "#usda 1.0\ndef \"A\" {}\n";
        let mut props = parser
            .index_properties(&parse(source).unwrap(), 10)
            .unwrap();
        let rev = props.document().revision();
        let inserted = "int n = 1\n";
        let spans = [ByteSpan::new(0, inserted.len() - 1)];
        for at in [0, source.len()] {
            assert!(matches!(
                props.splice(rev, 0..0, ByteSpan::new(at, at), inserted, &spans),
                Err(DocumentError::InvalidSplice { .. })
            ));
        }
        let at = source.find('}').unwrap();
        props
            .splice(rev, 0..0, ByteSpan::new(at, at), inserted, &spans)
            .unwrap();
        let first = props.document().region(0).unwrap();
        assert_eq!(first.root().span().start, at);
        assert!(!first.has_errors());
    }

    #[test]
    fn change_one_root_and_compare_the_authored_result_with_a_fresh_read() {
        let parser = PrimParser::default();
        let prefix = "#usda 1.0\r\n(defaultPrim = \"A\")\r\n# 雪\r\n";
        let old = "def \"A\" {\n    def \"Child\" {}\n}";
        let new = r#"def "A" {
    def "Child" {
        string note = "def } {"
        double x.timeSamples = { 0: 1, 2: 5 }
    }
}"#;
        let gap = "\n/* def \"Other\" {} */\n";
        let tail = "over \"B\" {}";
        let file = alloc::format!("{prefix}{old}{gap}{tail}");
        let mut index = parser.index(&parse(&file).unwrap());
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        assert_eq!(index.document().regions().len(), 2);
        let at = file.find("Child").unwrap();
        assert_eq!(
            index
                .document()
                .region_for_edit(::arbeto::Span::new(at, at + 5)),
            Some(0)
        );
        assert_eq!(
            index.document().region_for_edit(::arbeto::Span::new(1, 2)),
            None
        );
        let mut revision = index.document().revision();
        for replacement in [new, old] {
            let change = index.replace(revision, 0, replacement).unwrap();
            assert_eq!(change.parsed, 0..1);
            assert_eq!(change.parsed_bytes, replacement.len());
            assert_eq!(change.reused_bytes, tail.len());
            assert!(
                matches!(
                    index.replace(revision, 0, old),
                    Err(DocumentError::StaleRevision { .. })
                ),
                "stale edit"
            );
            revision = change.revision;
            let retained = index.document().region(1).unwrap().root();
            assert_eq!(retained.text(), tail);
            assert_eq!(
                retained.span().start,
                prefix.len() + replacement.len() + gap.len()
            );
            let changed = index
                .read(0, LayerId(1), &tokens, &paths, &mut NoAssets)
                .unwrap();
            let fresh = read_usda(
                &alloc::format!("#usda 1.0\n{replacement}"),
                LayerId(1),
                &tokens,
                &paths,
                &mut NoAssets,
            );
            assert!(!changed.has_errors(), "{:?}", changed.diagnostics().next());
            assert_eq!(
                save_usda(&changed.emitted.layer, &tokens, &paths).unwrap(),
                save_usda(&fresh.emitted.layer, &tokens, &paths).unwrap()
            );
        }
    }

    #[test]
    fn index_children_at_their_original_offsets() {
        let text = r#"#usda 1.0
def "World" {
    string note = "def"
    def "A" {
        def "Nested" {}
    }
    def "B" {}
}
"#;
        let layer = parse(text).unwrap();
        let parser = PrimParser::default();
        assert!(
            parser
                .index_children(&layer, text.find("note").unwrap())
                .is_none(),
            "a property is not a prim"
        );
        let mut index = parser
            .index_children(&layer, text.find("def").unwrap())
            .unwrap();
        assert_eq!(index.document().regions().len(), 2);
        let at = text.find("Nested").unwrap();
        assert_eq!(
            index
                .document()
                .region_for_edit(::arbeto::Span::new(at, at)),
            Some(0)
        );
        let old = index.document().region(0).unwrap().root();
        let replacement = r#"def "Changed" {}"#;
        let expected = alloc::string::String::from(text).replace(old.text(), replacement);
        let change = index
            .replace(index.document().revision(), 0, replacement)
            .unwrap();
        assert_eq!(change.parsed, 0..1);
        let fresh = parse(&expected).unwrap();
        let sibling = index.document().region(1).unwrap().root();
        assert_eq!(sibling.span().start, expected.find(r#"def "B""#).unwrap());
        assert_eq!(
            sibling.child_by_rule("prim").unwrap(),
            fresh
                .root()
                .walk()
                .find(|node| node.is_rule("prim") && node.span() == sibling.span())
                .unwrap()
        );
    }

    #[test]
    fn a_retained_error_moves_with_the_file_and_can_be_repaired() {
        let parser = PrimParser::default();
        let mut index = parser.index(&parse("#usda 1.0\ndef \"A\" {}\ndef \"B\" {}").unwrap());
        let bad = "def \"B\" {\n    int broken = ?\n}";
        let first = index.replace(index.document().revision(), 1, bad).unwrap();
        let before = index
            .document()
            .region(1)
            .unwrap()
            .errors()
            .next()
            .unwrap()
            .span;
        let second = index.replace(first.revision, 0, "def \"ABC\" {}").unwrap();
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let error = index
            .read(1, LayerId(1), &tokens, &paths, &mut NoAssets)
            .unwrap_err();
        assert_eq!(error.span.start as usize, before.start + 2);
        let valid = "def \"B\" {\n    int fixed = 42\n}";
        index.replace(second.revision, 1, valid).unwrap();
        assert!(
            !index
                .read(1, LayerId(1), &tokens, &paths, &mut NoAssets)
                .unwrap()
                .has_errors(),
            "fixed prim"
        );
    }
}

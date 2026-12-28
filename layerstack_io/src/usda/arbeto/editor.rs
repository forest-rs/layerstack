// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Sibling prim editing. The caller owns the file and all gaps between prims.

use super::{LayerSyntax, limits, read_node, validate};
use crate::usda::{ReadResult, Span, diagnostic::Diagnostic, too_large};
use ::arbeto::{Document, DocumentChange, DocumentError};
use alloc::{string::ToString, vec::Vec};
use core::fmt;

mod live;
use layerstack::{AssetResolver, LayerId, PathInterner, TokenInterner};

#[allow(
    unreachable_pub,
    clippy::allow_attributes_without_reason,
    reason = "the generated module also offers unused whole-input entry points"
)]
mod prim {
    include!(concat!(env!("OUT_DIR"), "/prim.rs"));
}

/// Shared USDA grammar for editing sibling prims. Build once per application.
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
pub struct PrimParser(prim::Language);

impl fmt::Debug for PrimParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimParser").finish_non_exhaustive()
    }
}

impl Default for PrimParser {
    fn default() -> Self {
        Self(prim::Language::new().expect("grammar checked by build.rs"))
    }
}

impl PrimParser {
    /// Build an independent editable region for each direct root prim.
    /// Nested prims, variants and comments stay with their enclosing root.
    /// Opening parses each region once and then the layer syntax may be dropped.
    #[must_use]
    pub fn index(&self, layer: &LayerSyntax<'_>) -> PrimIndex<'_> {
        let root = layer.0.matched().expect("complete layer");
        self.siblings(root.text(), root)
    }

    /// Index the direct children of the prim starting at the given byte.
    ///
    /// For a scene under one large `World`, pass the start of its `def`
    /// token. A change to one child then leaves its siblings alone. Returns
    /// `None` if no prim starts there. The index retains file coordinates.
    /// [`PrimIndex::read`] emits an isolated fragment rooted at the child.
    #[must_use]
    pub fn index_children(&self, layer: &LayerSyntax<'_>, start: usize) -> Option<PrimIndex<'_>> {
        let root = layer.root();
        let body = root
            .path_to_offset(start)
            .find(|node| node.span().start == start && node.is_rule("prim"))?
            .child_by_rule("body")?;
        Some(self.siblings(root.text(), body))
    }

    fn siblings(
        &self,
        source: &str,
        parent: ::arbeto::SyntaxNode<'_, 'static, '_>,
    ) -> PrimIndex<'_> {
        let spans: Vec<_> = parent
            .named_children()
            .filter(|node| node.is_rule("prim"))
            .map(|node| node.span())
            .collect();
        let mut document = self.0.document_with_limits(limits());
        document
            .update(0, source, &spans)
            .expect("ordered subranges of one layer");
        PrimIndex {
            document,
            bytes: source.len(),
        }
    }
}

/// An editable index of sibling prims in file coordinates.
///
/// Rebuild from a new [`super::parse`] when a change adds or removes a
/// sibling, affects a gap, or changes the layer metadata or root order.
pub struct PrimIndex<'a> {
    document: Document<'a, 'static>,
    bytes: usize,
}

impl fmt::Debug for PrimIndex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimIndex")
            .field("revision", &self.document.revision())
            .field("bytes", &self.bytes)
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
        let old = self
            .document
            .region(index)
            .ok_or(DocumentError::UnknownRegion { index })?;
        let bytes = (self.bytes - old.root().text().len())
            .checked_add(text.len())
            .filter(|&len| !too_large(len))
            .ok_or(DocumentError::OffsetOverflow)?;
        let update = self.document.replace_region(revision, index, text)?;
        self.bytes = bytes;
        Ok(update)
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

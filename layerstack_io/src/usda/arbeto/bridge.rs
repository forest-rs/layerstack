// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Map grammar productions onto the nodes that Layerstack's lowerer reads.
//! Tokenize delimiters and other gaps once. The lowerer consumes spans
//! and significant tokens. Trivia stays in the original lossless syntax.

use crate::usda::{
    Span,
    cst::{SyntaxKind as Kind, SyntaxTree, TreeBuilder},
    lexer::Lexer,
    read::{self, PreparedKey, PreparedValues},
};
use arbeto::SyntaxNode;

#[allow(
    unreachable_pub,
    clippy::allow_attributes_without_reason,
    reason = "generated parser entry points are private to this frontend"
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/import.rs"));
}

pub(super) use generated::Rule;
mod import;
pub(super) use import::reduce;

fn kind(name: Rule) -> Option<Kind> {
    Some(match name {
        Rule::File => Kind::SourceFile,
        Rule::Header => Kind::Header,
        Rule::LayerMetadata => Kind::LayerMetadata,
        Rule::LayerEntry => Kind::LayerMetaEntry,
        Rule::Sublayers => Kind::SubLayersList,
        Rule::Sublayer => Kind::SubLayerItem,
        Rule::Relocates => Kind::RelocatesMap,
        Rule::Relocation => Kind::RelocateEntry,
        Rule::Prim => Kind::PrimDef,
        Rule::PrimMetadata | Rule::PropertyMetadata => Kind::PrimMetadata,
        Rule::PrimEntry => Kind::PrimMetaEntry,
        Rule::Body => Kind::PrimBody,
        Rule::Attribute => Kind::AttributeDef,
        Rule::Relationship => Kind::RelationshipDef,
        Rule::VariantSet => Kind::VariantSetDef,
        Rule::Branch => Kind::VariantBranch,
        Rule::Order | Rule::RootOrder => Kind::ReorderStmt,
        Rule::Asset => Kind::AssetRef,
        Rule::Path => Kind::PathRef,
        Rule::Namespaced | Rule::Qualified => Kind::NamespacedName,
        Rule::Value | Rule::Function => Kind::ValueExpr,
        Rule::Tuple => Kind::TupleValue,
        Rule::Array => Kind::ArrayValue,
        Rule::Edit => Kind::ArrayEditValue,
        Rule::Instruction => Kind::ArrayEditInstruction,
        Rule::Index => Kind::ArrayEditIndex,
        Rule::Dictionary | Rule::Substitutions => Kind::DictionaryValue,
        Rule::Entry | Rule::Substitution => Kind::DictionaryEntry,
        Rule::SampleMap => Kind::TimeSampleMap,
        Rule::Sample => Kind::TimeSampleEntry,
        Rule::Arc => Kind::ArcRef,
        Rule::Arcs => Kind::ArcList,
        Rule::Paths | Rule::PathList => Kind::PathList,
        Rule::Names => Kind::NameList,
        Rule::Selections => Kind::VariantSelections,
        Rule::Selection => Kind::VariantSelectionEntry,
        Rule::PropertyEntry => Kind::MetadataEntry,
        Rule::Connection => Kind::ConnectionSuffix,
        Rule::Samples => Kind::TimeSamplesSuffix,
        Rule::Spline => Kind::SplineSuffix,
        Rule::DefaultField => Kind::DefaultSuffix,
        Rule::Parameters | Rule::Offsets => Kind::LayerOffsetParams,
        Rule::Ident
        | Rule::Name
        | Rule::Coordinate
        | Rule::Declaration
        | Rule::TypeName
        | Rule::List
        | Rule::Entries
        | Rule::Contents => return None,
    })
}

// Only defaults and time samples carry the 'authored' binding. An
// attribute's metadata can contain unrelated arrays with other types.
struct NumericAttribute<'a> {
    statement: u32,
    name: &'a str,
    width: usize,
    sample: Option<usize>,
}

struct Projection<'a> {
    text: &'a str,
    base: usize,
    cursor: u32,
    tree: TreeBuilder,
    numeric: Option<NumericAttribute<'a>>,
}

// Preserve file offsets even when a header or a token gap begins mid-file.
fn significant(text: &str, span: Span) -> impl Iterator<Item = (Kind, Span)> {
    let mut lexer = Lexer::new(span.text(text));
    core::iter::from_fn(move || {
        lexer.skip_trivia();
        let token = lexer.next()?;
        Some((
            Kind::from(token.kind),
            Span::new(span.start + token.span.start, span.start + token.span.end),
        ))
    })
}

impl<'a> Projection<'a> {
    fn new(text: &'a str, base: usize) -> Self {
        Self {
            text,
            base,
            cursor: 0,
            tree: TreeBuilder::with_capacity(text.len() as u32, 16),
            numeric: None,
        }
    }

    fn tokens_to(&mut self, end: u32) {
        let begin = self.cursor;
        if begin == end {
            return;
        }
        for (kind, span) in significant(self.text, Span::new(begin, end)) {
            self.tree.token(kind, span);
        }
        self.cursor = end;
    }

    // The lowerer reads these productions by span alone. Keep path and
    // asset validation there (AOUSD Core §8 and §16.2). A PathRef leaf is
    // untrusted here: both Arbeto readers use LowerCtx::new(text, false).
    fn try_leaf(&mut self, kind: Kind, span: Span) -> bool {
        if !matches!(
            kind,
            Kind::Ident | Kind::NamespacedName | Kind::AssetRef | Kind::PathRef
        ) {
            return false;
        }
        self.tokens_to(span.start);
        self.tree.token(kind, span);
        self.cursor = span.end;
        true
    }

    fn open(&mut self, kind: Kind, start: u32, array_type: Option<&'a str>) {
        self.tokens_to(start);
        self.tree.start_node(kind, start);
        if kind == Kind::AttributeDef {
            self.numeric = array_type.and_then(|name| {
                Some(NumericAttribute {
                    statement: start,
                    name,
                    width: read::numeric_width(name)?,
                    sample: None,
                })
            });
        } else if kind == Kind::TimeSampleEntry
            && let Some(attr) = &mut self.numeric
        {
            // Count blocked samples too. Emission keys by source ordinal.
            attr.sample = Some(attr.sample.map_or(0, |i| i + 1));
        }
    }

    fn close(&mut self, kind: Kind, end: u32) {
        if kind == Kind::AttributeDef {
            self.numeric = None;
        }
        self.tokens_to(end);
        self.tree.finish_node(end);
    }

    // The source tree remains lossless. Reuse the streaming reader's native
    // buffer and deferred conversion diagnostics (AOUSD Core §6.2, §16.2).
    // Only elide the private lowering subtree if both readers agree exactly
    // on its extent. Otherwise lower the original generic value.
    fn prepare_array(&mut self, span: Span, arrays: &mut PreparedValues) -> bool {
        let Some(attr) = &self.numeric else {
            return false;
        };
        let start = span.start;
        let Some((array, _)) = read::scan_array::<true>(self.text, start, attr.name, attr.width)
        else {
            return false;
        };
        if array.span.end != span.end {
            return false;
        }
        self.insert_array(array, arrays);
        true
    }

    fn insert_array(&mut self, array: read::PreparedValue, arrays: &mut PreparedValues) {
        let attr = self.numeric.as_ref().expect("typed array field");
        let span = array.span;
        let start = span.start;
        let key = PreparedKey::new(attr.statement, attr.sample);
        self.open(Kind::ValueExpr, start, None);
        self.tree.start_node(Kind::ArrayValue, start);
        self.cursor = array.span.end;
        self.tree.finish_node(self.cursor);
        self.close(Kind::ValueExpr, span.end);
        arrays.insert(key, array);
    }

    fn push(&mut self, node: SyntaxNode<'_, '_, 'a>, arrays: &mut PreparedValues) {
        let mapped = if node.element().binding_name == Some("component") {
            Some(Kind::ValueExpr)
        } else {
            node.name().and_then(Rule::from_name).and_then(kind)
        };
        let start = (node.span().start - self.base) as u32;
        let end = (node.span().end - self.base) as u32;
        if mapped == Some(Kind::ValueExpr)
            && node.element().binding_name == Some("authored")
            && node.text().starts_with('[')
            && self.prepare_array(Span::new(start, end), arrays)
        {
            return;
        }
        if let Some(k) = mapped {
            if self.try_leaf(k, Span::new(start, end)) {
                return;
            }
            let array_type =
                if k == Kind::AttributeDef && node.child_by_rule("array-type").is_some() {
                    node.child_by_rule("type-name").map(|n| n.text())
                } else {
                    None
                };
            self.open(k, start, array_type);
        }
        for child in node.named_children() {
            self.push(child, arrays);
        }
        if let Some(k) = mapped {
            self.close(k, end);
        }
    }
}

pub(super) fn project(root: SyntaxNode<'_, '_, '_>) -> (SyntaxTree, PreparedValues) {
    let len = u32::try_from(root.text().len()).expect("checked USDA length");
    let mut projection = Projection::new(root.text(), root.span().start);
    // A region has no layer header. Supply only the structural parent
    // that the existing layer lowerer expects, without synthesizing text.
    let fragment = root.is_rule("prim");
    if fragment {
        projection.tree.start_node(Kind::SourceFile, 0);
    }
    let mut arrays = PreparedValues::default();
    projection.push(root, &mut arrays);
    if fragment {
        projection.tree.finish_node(len);
    }
    (projection.tree.finish(), arrays)
}

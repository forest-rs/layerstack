// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Experimental USDA import and lossless editing (feature `arbeto`).
//!
//! Use [`parse`] when an editor needs syntax as well as authored values.
//! The generated grammar handles structure. Layerstack's existing lowering
//! and emitter handle types, schema interpretation and asset resolution.
//! Use [`read()`] for import without retaining editable syntax. For streaming
//! statement dispatch and error recovery, use [`super::read_usda`].
//!
//! For repeated edits, use [`PrimParser::index`] for root prims or
//! [`PrimParser::index_children`] for siblings under one parent. The host
//! keeps the file text. Each replacement gives [`PrimIndex`] one complete
//! prim and retains all other regions, including their diagnostics.
//! Pass the transaction from [`PrimIndex::attribute_edits`] to
//! [`layerstack::LiveStage::apply`] to update attribute values and get an undo.
//!
//! For a small change inside a large mesh, [`PrimParser::index_properties`]
//! isolates direct attributes and relationships. This is a syntax index.
//! The host owns separators and must synchronize any overlapping prim index.
//!
//! The experimental frontend has one combined nesting limit of 64 for
//! prim bodies, variant branches and values. It stops at the first syntax
//! failure. It does not replicate the streaming reader's error recovery.
//!
//! ```rust
//! use layerstack::{LayerId, NoAssets, PathInterner, TokenInterner};
//! use layerstack_io::usda::arbeto;
//!
//! let text = "#usda 1.0\ndef Xform \"World\" {\n    double radius = 2\n}\n";
//! let syntax = arbeto::parse(text).unwrap();
//! assert_eq!(syntax.root().find_rule("number").unwrap().text(), "2");
//! let tokens = TokenInterner::default();
//! let paths = PathInterner::default();
//! let layer = syntax.read(LayerId(1), &tokens, &paths, &mut NoAssets);
//! assert!(!layer.has_errors());
//! ```

mod bridge;
mod editor;
pub use editor::{PrimIndex, PrimParser, PropertyIndex};

use super::{ReadResult, ReadStats, Span, diagnostic::Diagnostic, emit, lower, read};
use ::arbeto::{Parse, ParseLimits, ReduceError, SyntaxNode};
use alloc::string::ToString;
use layerstack::{AssetResolver, LayerId, PathInterner, TokenInterner};

#[allow(
    unreachable_pub,
    clippy::allow_attributes_without_reason,
    reason = "generated parser entry points are private to this frontend"
)]
mod file {
    include!(concat!(env!("OUT_DIR"), "/file.rs"));
}

/// A complete lossless layer. Its text and byte coordinates refer to the input.
#[derive(Debug)]
pub struct LayerSyntax<'s>(Parse<'static, 's>);

/// Recognize one complete layer, including its header.
///
/// # Errors
///
/// Returns a byte diagnostic for a syntax mismatch, an oversized source or
/// excessive nesting. The generated parser reports the furthest attempted
/// match, which can include a rejected alternative. Semantic diagnostics
/// are available from [`LayerSyntax::read`].
pub fn parse(source: &str) -> Result<LayerSyntax<'_>, Diagnostic> {
    if super::too_large(source.len()) {
        return Err(read::too_large_diagnostic(source.len()));
    }
    file::parse_with_limits(source, 0, limits())
        .map_err(|error| {
            let offset = match error {
                ReduceError::WorkLimit { offset }
                | ReduceError::Cycle { offset }
                | ReduceError::NoMatch { offset }
                | ReduceError::NestingLimit { offset } => offset,
                _ => source.len(),
            };
            let width = source
                .get(offset..)
                .and_then(|text| text.chars().next())
                .map_or(0, char::len_utf8);
            Diagnostic::error(
                Span::new(offset as u32, (offset + width) as u32),
                error.to_string(),
            )
        })
        .and_then(|tree| {
            validate(tree.root())?;
            Ok(LayerSyntax(tree))
        })
}

// Reuse the reader's keyword set and Unicode XID tables instead of expanding
// them into the generated grammar (AOUSD Core §16.2, Identifier).
fn validate(root: SyntaxNode<'_, 'static, '_>) -> Result<(), Diagnostic> {
    // Attribute type names only occur in declarations. Inside a value
    // the grammar already checks every ASCII identifier, so a byte scan
    // can skip a whole mesh even when the rest of the file uses Unicode.
    if root.is_rule("value") && root.text().is_ascii() {
        return Ok(());
    }
    if let Some(rule) = root.name().and_then(bridge::Rule::from_name)
        && let Some(message) = name_error(rule, root.text())
    {
        return Err(Diagnostic::error(
            Span::new(root.span().start as u32, root.span().end as u32),
            message,
        ));
    }
    for child in root.named_children() {
        validate(child)?;
    }
    Ok(())
}

fn name_error(rule: bridge::Rule, text: &str) -> Option<&'static str> {
    match rule {
        bridge::Rule::Ident if !text.is_ascii() && !super::ident::is_identifier(text) => {
            Some("invalid USDA identifier")
        }
        bridge::Rule::TypeName if super::parser::keyword_in_type(text).is_some() => {
            Some("expected an attribute type, found a keyword")
        }
        _ => None,
    }
}

fn limits() -> ParseLimits {
    // One combined ceiling for prim, variant and value nesting.
    ParseLimits::default().with_nesting(super::parser::MAX_VALUE_DEPTH)
}

impl<'s> LayerSyntax<'s> {
    /// The lossless Arbeto root. Its leaves reproduce the input in order.
    #[must_use]
    pub fn root(&self) -> SyntaxNode<'_, 'static, 's> {
        self.0.root()
    }

    /// Emit an authored layer from this syntax without parsing USDA again.
    /// Numeric arrays can feed Layerstack's native buffers directly. The
    /// returned statistics count the private lowering tree, excluding the
    /// retained Arbeto syntax available from [`Self::root`].
    /// As with [`super::read_usda`], check [`ReadResult::diagnostics`] before use.
    pub fn read(
        &self,
        id: LayerId,
        tokens: &TokenInterner,
        paths: &PathInterner,
        resolver: &mut dyn AssetResolver,
    ) -> ReadResult {
        read_node(
            self.0.matched().expect("complete layer"),
            id,
            tokens,
            paths,
            resolver,
            None,
        )
    }
}

/// Import a layer without keeping editable syntax.
///
/// Dense numeric defaults and time samples go directly from their source
/// ranges into native buffers. The reader checks the file before resolving
/// assets, then lowers one layer metadata entry or prim statement at a time.
/// Simple attributes bypass the lowering tree. Variant sets remain complete
/// statements. [`ReadStats::syntax_nodes`] counts peak lowering nodes and
/// excludes the file's reduction records. The generated parser has no token
/// lookahead buffer. If a candidate needs the full grammar, [`parse`] can
/// retry the file before emission.
/// Check [`ReadResult::diagnostics`] for semantic errors.
///
/// ```rust
/// use layerstack::{LayerId, NoAssets, PathInterner, TokenInterner};
/// use layerstack_io::usda::arbeto;
///
/// let source = r#"#usda 1.0
/// def Mesh "M" {
///     point3f[] points = [(1, 2, 3), (4, 5, 6)]
/// }
/// "#;
/// let tokens = TokenInterner::default();
/// let paths = PathInterner::default();
/// let result = arbeto::read(source, LayerId(1), &tokens, &paths, &mut NoAssets).unwrap();
/// assert!(!result.has_errors());
/// assert_eq!(result.stats.numeric_elements, 2);
/// ```
///
/// # Errors
///
/// Returns the same syntax diagnostics as [`parse`].
pub fn read(
    source: &str,
    id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
) -> Result<ReadResult, Diagnostic> {
    if super::too_large(source.len()) {
        return Err(read::too_large_diagnostic(source.len()));
    }
    if let Some(import) = bridge::reduce(source) {
        Ok(import.emit(emit::LayerImport::new(id, tokens, paths, resolver, None)))
    } else {
        Ok(parse(source)?.read(id, tokens, paths, resolver))
    }
}

fn read_node(
    node: SyntaxNode<'_, 'static, '_>,
    id: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    resolver: &mut dyn AssetResolver,
    parent: Option<layerstack::PathId>,
) -> ReadResult {
    let text = node.text();
    let (tree, arrays) = bridge::project(node);
    let parsed = lower::lower(&tree, text);
    let stats = ReadStats {
        tokens: tree.nodes().iter().filter(|n| n.kind.is_token()).count(),
        syntax_nodes: tree.len(),
        numeric_arrays: arrays.arrays(),
        numeric_elements: arrays.elements(),
    };
    ReadResult {
        emitted: emit::emit_ast(
            &parsed.layer,
            id,
            tokens,
            paths,
            resolver,
            None,
            arrays,
            parent,
        ),
        lower_diagnostics: parsed.diagnostics,
        parse_diagnostics: alloc::vec::Vec::new(),
        stats,
    }
}

#[cfg(all(test, feature = "std"))]
mod corpus;

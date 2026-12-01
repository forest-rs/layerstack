// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Path expressions: sets of prim and property paths, as OpenUSD's
//! `SdfPathExpression` describes them (a collection's
//! `membershipExpression`, for one).
//!
//! A [`PathExpression`] combines [`PathPattern`]s and
//! [`ExpressionReference`]s with set operators. From tightest to loosest:
//! complement (`~`), implied union (juxtaposition, `a b`), union (`+`),
//! intersection (`&`) and difference (`-`); binary operators associate to
//! the left, and parentheses group.
//!
//! A pattern is a literal path prefix followed by components: prim name
//! globs (`*`, `?`, `[a-z]`, `[!a-z]`), `//` for any number of prims
//! between, a trailing property glob (`.name*`), and predicates in braces
//! (`{isa:Mesh}`, see [`PredicateExpression`]), which a caller-supplied
//! [`Predicates`] library evaluates. `/World//*.points` names every
//! `points` property below `/World`; `//{kind:component}` every prim whose
//! predicate holds.
//!
//! A reference names another expression: `%_` the next weaker opinion's
//! ([`PathExpression::compose_over`]), `%/Path:name` and `%:name` a named
//! one, resolved by a caller-supplied [`ReferenceResolver`]
//! ([`PathExpression::resolve_complete`]).
//!
//! To match paths, make a [`PathMatcher`] from a complete expression (all
//! prefixes absolute, no references) and a predicate library
//! ([`PathExpression::matcher`]). A match is a [`MatchResult`]: whether the
//! path matches, and whether every descendant of the path matches the same
//! way ([`Constancy`]), which lets a traversal skip subtrees. A
//! [`Searcher`] matches paths in depth-first order incrementally.
//!
//! ```
//! use layerstack::path_expression::{NoPredicates, PathExpression};
//! use layerstack::{InMemoryStore, TargetPath};
//!
//! let mut store = InMemoryStore::default();
//! let pebble = store.path("/World/Rocks/Pebble");
//! let points = store.tokens().intern("points");
//!
//! let expression = PathExpression::parse("/World//Peb* - /World/Rocks/Pebble.points").unwrap();
//! assert_eq!(expression.text(), "/World//Peb* - /World/Rocks/Pebble.points");
//! let matcher = expression.matcher(&NoPredicates).unwrap();
//! assert!(matcher.matches(&NoPredicates, &store, TargetPath::Prim(pebble)).value);
//! let property = TargetPath::Property(layerstack::PropertyPath::new(pebble, points));
//! assert!(!matcher.matches(&NoPredicates, &store, property).value);
//! ```
//!
//! Text is written as `SdfPathExpression::GetText` writes it: operators
//! spaced, parentheses only where precedence needs them, predicate
//! arguments normalized.
//!
//! OpenUSD: `pxr/usd/sdf/pathExpression.h`, `pathPattern.h`,
//! `predicateExpression.h` and `pathExpressionEval.h`. AOUSD Core defines
//! the path expression value type (§16.3.10.14) but not its grammar or
//! evaluation; this module follows OpenUSD 26.11.

mod eval;
mod glob;
mod parse;
mod predicate;
mod prefix;
pub(crate) mod value;

pub(crate) use value::{Fold, Stop, anchor_fresh_values, fold_at_time, fold_default};

use alloc::{
    collections::{VecDeque, vec_deque},
    string::String,
    vec::Vec,
};
use core::fmt;
use core::hash::Hash;
use core::ops::ControlFlow;

use hashbrown::HashSet;

pub use eval::{
    Constancy, MatchResult, MatcherError, NoPredicates, PathMatcher, Predicates, Searcher,
};
pub use parse::ParseError;
pub use predicate::{
    ArgValue, CallKind, PredicateArg, PredicateBindError, PredicateCall, PredicateExpression,
    PredicateNode, PredicateOp,
};

use prefix::{Rebuild, Step, concat, walk};

/// A binary set operator, tightest binding first.
///
/// OpenUSD: `SdfPathExpression::Op`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SetOp {
    /// Juxtaposition, `a b`: union binding tighter than `+`.
    ImpliedUnion,
    /// `a + b`.
    Union,
    /// `a & b`.
    Intersection,
    /// `a - b`.
    Difference,
}

impl SetOp {
    fn text(self) -> &'static str {
        match self {
            Self::ImpliedUnion => " ",
            Self::Union => " + ",
            Self::Intersection => " & ",
            Self::Difference => " - ",
        }
    }
}

/// A node of a [`PathExpression`], as [`PathExpression::nodes`] lists them.
///
/// OpenUSD: `SdfPathExpression::Op`, with the pattern or reference.
#[derive(Clone, Debug, PartialEq)]
pub enum ExpressionNode {
    /// A path pattern: an operand.
    Pattern(PathPattern),
    /// A reference to another expression: an operand.
    Reference(ExpressionReference),
    /// Complement (`~`), followed by the nodes of its operand.
    Complement,
    /// A binary set operator, followed by the nodes of its left operand,
    /// then those of its right.
    Op(SetOp),
}

impl ExpressionNode {
    fn arity(&self) -> usize {
        match self {
            Self::Pattern(_) | Self::Reference(_) => 0,
            Self::Complement => 1,
            Self::Op(_) => 2,
        }
    }

    /// Binding strength for writing, tightest first, as
    /// `SdfPathExpression::Op` orders its operators.
    fn rank(&self) -> u8 {
        match self {
            Self::Pattern(_) | Self::Reference(_) => 0,
            Self::Complement => 1,
            Self::Op(SetOp::ImpliedUnion) => 2,
            Self::Op(SetOp::Union) => 3,
            Self::Op(SetOp::Intersection) => 4,
            Self::Op(SetOp::Difference) => 5,
        }
    }
}

/// Whether the operator a walk is at is written in
/// parentheses: under a tighter operator, or as the right operand of the
/// same one, since operators associate to the left. OpenUSD: the
/// `parenthesize` test of `GetText`.
fn grouped(step: &Step<'_, ExpressionNode>) -> bool {
    let Some((parent, parent_done)) = step.parent else {
        return false;
    };
    let rank = step.node.rank();
    parent.rank() < rank || (parent.rank() == rank && parent_done == 1)
}

/// An operand of a [`PathExpression`], owned, for rebuilding.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Atom {
    Pattern(PathPattern),
    Reference(ExpressionReference),
}

/// A path expression: a set of prim and property paths.
///
/// The empty expression matches nothing ([`PathExpression::nothing`]);
/// `//` matches everything ([`PathExpression::everything`]). Combining
/// expressions simplifies them as OpenUSD does: `~~a` is `a`, `a + //` is
/// `//`, `a & //` is `a`, and an empty operand drops out.
///
/// It is stored flat, as OpenUSD stores it: operators, patterns and
/// references in prefix order ([`PathExpression::nodes`]), so every
/// operation on it (parsing, building, composing, matching, writing,
/// comparing, dropping) works on an expression of any depth without
/// recursion.
///
/// OpenUSD: `SdfPathExpression`.
#[derive(Clone, Default, PartialEq)]
pub struct PathExpression {
    /// Operators and operands in prefix order.
    nodes: VecDeque<ExpressionNode>,
}

/// A path pattern: a literal path prefix, then pattern components.
///
/// OpenUSD: `SdfPathPattern`.
#[derive(Clone, Debug, PartialEq)]
pub struct PathPattern {
    prefix: Prefix,
    components: Vec<PatternComponent>,
    is_property: bool,
}

/// A pattern's literal prefix: a prim path, absolute or relative (`.`,
/// `..`, `Name/Other`), optionally ending in a property.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Prefix {
    pub(crate) absolute: bool,
    /// Prim names; a relative prefix may start with `..` entries.
    pub(crate) prims: Vec<String>,
    pub(crate) property: Option<String>,
}

/// A component of a [`PathPattern`] after its literal prefix.
///
/// OpenUSD: `SdfPathPattern::Component`.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternComponent {
    /// The name or glob it matches; empty for a stretch (`//`) or a bare
    /// predicate (`{pred}`, matching any name).
    pub text: String,
    /// The predicate the matched object must satisfy.
    pub predicate: Option<PredicateExpression>,
    /// Whether `text` is a literal name rather than a glob.
    pub literal: bool,
}

impl PatternComponent {
    /// Whether it is a stretch, `//`: any number of prims.
    #[must_use]
    pub fn is_stretch(&self) -> bool {
        self.text.is_empty() && self.predicate.is_none()
    }

    fn stretch() -> Self {
        Self {
            text: String::new(),
            predicate: None,
            literal: false,
        }
    }
}

/// A reference to another path expression: `%_`, `%:name`, `%/Path:name`,
/// or a relative `%../Path:name`.
///
/// OpenUSD: `SdfPathExpression::ExpressionReference`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExpressionReference {
    path: Option<RefPath>,
    name: String,
}

/// The prim path of an [`ExpressionReference`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RefPath {
    pub(crate) absolute: bool,
    /// Prim names; a relative path starts with one or more `..`.
    pub(crate) prims: Vec<String>,
}

impl ExpressionReference {
    /// `%_`: the next weaker expression.
    #[must_use]
    pub fn weaker() -> Self {
        Self {
            path: None,
            name: "_".into(),
        }
    }

    /// Whether it is `%_`.
    #[must_use]
    pub fn is_weaker(&self) -> bool {
        self.path.is_none() && self.name == "_"
    }

    /// The name of the expression it references (`_` for `%_`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The prim names of an absolute reference path, root first; `None`
    /// when no path is authored (`%:name`, `%_`) or the path is relative.
    #[must_use]
    pub fn absolute_path(&self) -> Option<&[String]> {
        self.path
            .as_ref()
            .filter(|path| path.absolute)
            .map(|path| path.prims.as_slice())
    }

    /// Whether a path is authored (`%/Path:name`, `%../Path:name`).
    #[must_use]
    pub fn has_path(&self) -> bool {
        self.path.is_some()
    }

    fn write(&self, out: &mut String) {
        out.push('%');
        if let Some(path) = &self.path {
            if path.absolute {
                write_absolute(out, &path.prims);
            } else {
                out.push_str(&path.prims.join("/"));
            }
        }
        if !self.is_weaker() {
            out.push(':');
        }
        out.push_str(&self.name);
    }
}

impl fmt::Display for ExpressionReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        self.write(&mut out);
        f.write_str(&out)
    }
}

fn write_absolute(out: &mut String, prims: &[String]) {
    if prims.is_empty() {
        out.push('/');
    }
    for name in prims {
        out.push('/');
        out.push_str(name);
    }
}

impl Prefix {
    fn is_reflexive(&self) -> bool {
        !self.absolute && self.prims.is_empty() && self.property.is_none()
    }

    fn is_absolute_root(&self) -> bool {
        self.absolute && self.prims.is_empty() && self.property.is_none()
    }

    /// The prefix as `SdfPath::GetAsString` writes it.
    fn write(&self, out: &mut String) {
        if self.absolute {
            write_absolute(out, &self.prims);
        } else if self.prims.is_empty() {
            out.push('.');
        } else {
            out.push_str(&self.prims.join("/"));
        }
        if let Some(property) = &self.property {
            out.push('.');
            out.push_str(property);
        }
    }
}

impl PathPattern {
    /// Matches exactly the absolute prim or property path interned in `store`.
    /// The pattern owns its literal names and can be used with another store.
    #[must_use]
    pub fn from_target(path: crate::TargetPath, store: &dyn crate::LayerStore) -> Self {
        let tokens = store.tokens();
        let property = path
            .property_path()
            .map(|p| String::from(tokens.resolve(p.property())));
        Self {
            is_property: property.is_some(),
            prefix: Prefix {
                absolute: true,
                prims: store
                    .paths()
                    .resolve(path.prim_path())
                    .segments()
                    .iter()
                    .map(|&name| String::from(tokens.resolve(name)))
                    .collect(),
                property,
            },
            components: Vec::new(),
        }
    }

    /// Extends a prim pattern with a trailing `//` to include its descendants.
    /// A property has no descendants and keeps its exact pattern.
    #[must_use]
    pub fn with_descendants(mut self) -> Self {
        self.append_child(String::new(), None);
        self
    }

    /// `//`: every path.
    ///
    /// OpenUSD: `SdfPathPattern::Everything`.
    #[must_use]
    pub fn everything() -> Self {
        Self {
            prefix: Prefix {
                absolute: true,
                ..Prefix::default()
            },
            components: Vec::from([PatternComponent::stretch()]),
            is_property: false,
        }
    }

    /// Whether its prefix is absolute.
    #[must_use]
    pub fn is_absolute(&self) -> bool {
        self.prefix.absolute
    }

    /// Whether it is [`PathPattern::everything`], without making one.
    fn is_everything(&self) -> bool {
        self.prefix.is_absolute_root()
            && !self.is_property
            && matches!(&self.components[..], [only] if *only == PatternComponent::stretch())
    }

    /// The prim names of its literal prefix, root first; a relative prefix
    /// may start with `..` entries.
    #[must_use]
    pub fn prefix_prims(&self) -> &[String] {
        &self.prefix.prims
    }

    /// The property its literal prefix ends in, if any.
    #[must_use]
    pub fn prefix_property(&self) -> Option<&str> {
        self.prefix.property.as_deref()
    }

    /// Its components after the literal prefix.
    #[must_use]
    pub fn components(&self) -> &[PatternComponent] {
        &self.components
    }

    /// Whether it matches only properties.
    #[must_use]
    pub fn is_property(&self) -> bool {
        self.is_property
    }

    /// Whether it starts with `//` at the absolute root, so it matches
    /// anywhere.
    ///
    /// OpenUSD: `SdfPathPattern::HasLeadingStretch`.
    #[must_use]
    pub fn has_leading_stretch(&self) -> bool {
        self.prefix.is_absolute_root() && self.components.first().is_some_and(|c| c.is_stretch())
    }

    fn has_trailing_stretch(&self) -> bool {
        !self.is_property
            && self
                .components
                .last()
                .is_some_and(PatternComponent::is_stretch)
    }

    /// Appends a prim component, into the prefix while it is still literal.
    ///
    /// OpenUSD: `SdfPathPattern::AppendChild`.
    fn append_child(&mut self, text: String, predicate: Option<PredicateExpression>) {
        if self.is_property
            || (text.is_empty() && predicate.is_none() && self.has_trailing_stretch())
        {
            return;
        }
        let literal = crate::ident::is_identifier(&text);
        if (literal || text == "..") && predicate.is_none() && self.components.is_empty() {
            self.prefix.prims.push(text);
        } else {
            self.components.push(PatternComponent {
                text,
                predicate,
                literal,
            });
        }
    }

    /// Appends the property component, into the prefix while it is still
    /// literal.
    ///
    /// OpenUSD: `SdfPathPattern::AppendProperty`.
    fn append_property(&mut self, text: String, predicate: Option<PredicateExpression>) {
        if self.is_property || (text.is_empty() && predicate.is_none()) {
            return;
        }
        let literal = !text.is_empty() && text.split(':').all(crate::ident::is_identifier);
        if literal && predicate.is_none() && self.components.is_empty() {
            self.prefix.property = Some(text);
        } else {
            if self.has_trailing_stretch() {
                self.append_child("*".into(), None);
            }
            self.components.push(PatternComponent {
                text,
                predicate,
                literal,
            });
        }
        self.is_property = true;
    }

    /// The pattern's text, as `SdfPathPattern::GetText` writes it.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, false);
        out
    }

    /// Writes the text after what `out` holds, as if alone: OpenUSD
    /// writes each pattern into its own string, so a `~` or an operator
    /// before it does not count as a path element (`~*` is not `~/*`).
    fn write(&self, out: &mut String, lossless: bool) {
        let start = out.len();
        if self.prefix.is_reflexive() {
            if self
                .components
                .first()
                .is_none_or(PatternComponent::is_stretch)
            {
                out.push('.');
            }
        } else {
            self.prefix.write(out);
        }
        let absolute_root = self.prefix.is_absolute_root();
        let count = self.components.len();
        for (i, component) in self.components.iter().enumerate() {
            if component.is_stretch() {
                out.push_str(if i == 0 && absolute_root { "/" } else { "//" });
                continue;
            }
            if i + 1 == count && self.is_property {
                out.push('.');
            } else if out.len() > start && !out.ends_with('/') {
                out.push('/');
            }
            out.push_str(&component.text);
            if let Some(predicate) = &component.predicate {
                out.push('{');
                predicate.write(out, lossless);
                out.push('}');
            }
        }
    }
}

impl PathExpression {
    /// Parses expression text; empty text is the empty expression. Blanks
    /// around the expression are skipped, and a line end ends it, as
    /// OpenUSD stops reading there; blank text does not parse.
    ///
    /// OpenUSD: `SdfPathExpression(std::string)`, whose grammar this follows
    /// exactly. As there, names in patterns and references are ASCII.
    ///
    /// # Errors
    ///
    /// [`ParseError`] with the byte offset where parsing failed. Groups,
    /// predicates and `not`s nest to any depth, as in OpenUSD.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        parse::parse_expression(text)
    }

    /// The empty expression, which matches nothing.
    #[must_use]
    pub fn nothing() -> Self {
        Self::default()
    }

    /// `//`, which matches every path.
    #[must_use]
    pub fn everything() -> Self {
        Self::pattern(PathPattern::everything())
    }

    /// `%_`, the next weaker expression.
    #[must_use]
    pub fn weaker() -> Self {
        Self::reference(ExpressionReference::weaker())
    }

    /// The expression of one pattern.
    ///
    /// OpenUSD: `SdfPathExpression::MakeAtom`.
    #[must_use]
    pub fn pattern(pattern: PathPattern) -> Self {
        Self {
            nodes: VecDeque::from([ExpressionNode::Pattern(pattern)]),
        }
    }

    /// The expression of one reference.
    ///
    /// OpenUSD: `SdfPathExpression::MakeAtom`.
    #[must_use]
    pub fn reference(reference: ExpressionReference) -> Self {
        Self {
            nodes: VecDeque::from([ExpressionNode::Reference(reference)]),
        }
    }

    fn atom(atom: Atom) -> Self {
        match atom {
            Atom::Pattern(pattern) => Self::pattern(pattern),
            Atom::Reference(reference) => Self::reference(reference),
        }
    }

    /// Its nodes in prefix order: each operator before the nodes of its
    /// operands, a left operand's before the right's; empty for the empty
    /// expression. Reversed, the list is in postfix order with right
    /// operands first, which rebuilds the expression with a stack: push
    /// each operand, and let each operator pop its left operand, then its
    /// right.
    ///
    /// ```
    /// use layerstack::path_expression::{ExpressionNode, PathExpression, SetOp};
    ///
    /// let expression = PathExpression::parse("/A - ~/B").unwrap();
    /// let nodes: Vec<_> = expression.nodes().collect();
    /// assert!(matches!(
    ///     nodes[..],
    ///     [
    ///         ExpressionNode::Op(SetOp::Difference),
    ///         ExpressionNode::Pattern(_),
    ///         ExpressionNode::Complement,
    ///         ExpressionNode::Pattern(_),
    ///     ]
    /// ));
    /// ```
    ///
    /// OpenUSD: `SdfPathExpression::Walk` visits the same order.
    pub fn nodes(&self) -> impl DoubleEndedIterator<Item = &ExpressionNode> + ExactSizeIterator {
        self.nodes.iter()
    }

    /// Its patterns, left to right.
    pub fn patterns(&self) -> impl DoubleEndedIterator<Item = &PathPattern> {
        self.nodes.iter().filter_map(|node| match node {
            ExpressionNode::Pattern(pattern) => Some(pattern),
            _ => None,
        })
    }

    /// Its references, left to right.
    pub fn references(&self) -> impl DoubleEndedIterator<Item = &ExpressionReference> {
        self.nodes.iter().filter_map(|node| match node {
            ExpressionNode::Reference(reference) => Some(reference),
            _ => None,
        })
    }

    /// Whether it is the empty expression, which matches nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    fn is_everything(&self) -> bool {
        matches!(
            self.nodes.as_slices(),
            ([ExpressionNode::Pattern(pattern)], []) if pattern.is_everything()
        )
    }

    /// The set complement of `operand`, simplified: `~~a` is `a`, and
    /// nothing and everything swap.
    ///
    /// OpenUSD: `SdfPathExpression::MakeComplement`.
    #[must_use]
    pub fn complement(mut operand: Self) -> Self {
        if operand.is_empty() {
            Self::everything()
        } else if operand.is_everything() {
            Self::nothing()
        } else {
            if operand.nodes.front() == Some(&ExpressionNode::Complement) {
                operand.nodes.pop_front();
            } else {
                operand.nodes.push_front(ExpressionNode::Complement);
            }
            operand
        }
    }

    /// `left op right`, simplified when an operand is nothing or
    /// everything.
    ///
    /// OpenUSD: `SdfPathExpression::MakeOp`.
    #[must_use]
    pub fn op(op: SetOp, left: Self, right: Self) -> Self {
        let (mut op, mut right) = (op, right);
        let trivial = |e: &Self| e.is_empty() || e.is_everything();
        if op == SetOp::Difference && (trivial(&left) || trivial(&right)) {
            op = SetOp::Intersection;
            right = Self::complement(right);
        }
        let intersection = op == SetOp::Intersection;
        if left.is_empty() {
            if intersection { Self::nothing() } else { right }
        } else if right.is_empty() {
            if intersection { Self::nothing() } else { left }
        } else if left.is_everything() {
            if intersection {
                right
            } else {
                Self::everything()
            }
        } else if right.is_everything() {
            if intersection {
                left
            } else {
                Self::everything()
            }
        } else {
            let mut nodes = concat(left.nodes, right.nodes);
            nodes.push_front(ExpressionNode::Op(op));
            Self { nodes }
        }
    }

    /// Whether every pattern prefix and reference path is absolute.
    ///
    /// OpenUSD: `SdfPathExpression::IsAbsolute`.
    #[must_use]
    pub fn is_absolute(&self) -> bool {
        self.patterns().all(|pattern| pattern.prefix.absolute)
            && self
                .references()
                .all(|reference| reference.path.as_ref().is_none_or(|path| path.absolute))
    }

    /// Whether it contains references to other expressions.
    ///
    /// OpenUSD: `SdfPathExpression::ContainsExpressionReferences`.
    #[must_use]
    pub fn contains_references(&self) -> bool {
        self.references().next().is_some()
    }

    /// Whether it contains `%_`.
    ///
    /// OpenUSD: `SdfPathExpression::ContainsWeakerExpressionReference`.
    #[must_use]
    pub fn contains_weaker_reference(&self) -> bool {
        self.references().any(ExpressionReference::is_weaker)
    }

    /// Whether it can be matched: absolute, and without references.
    ///
    /// OpenUSD: `SdfPathExpression::IsComplete`.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        !self.contains_references() && self.is_absolute()
    }

    /// Rebuilds the expression, replacing each pattern and reference by
    /// `atom`'s expression, left to right, and simplifying as
    /// [`PathExpression::op`] does.
    pub(crate) fn rebuild(self, atom: &mut dyn FnMut(Atom) -> Self) -> Self {
        let mut rebuild = Rebuilding::new(self);
        while let Some(next) = rebuild.next() {
            rebuild.push(atom(next));
        }
        rebuild.finish()
    }

    /// Replaces each reference with the expression `resolve` gives for it,
    /// left to right; patterns stay.
    ///
    /// OpenUSD: `SdfPathExpression::ResolveReferences`.
    #[must_use]
    pub fn resolve_references(
        &self,
        resolve: &mut impl FnMut(&ExpressionReference) -> Self,
    ) -> Self {
        self.clone().rebuild(&mut |atom| match atom {
            Atom::Reference(reference) => resolve(&reference),
            atom => Self::atom(atom),
        })
    }

    /// Replaces every `%_` with `weaker`.
    ///
    /// OpenUSD: `SdfPathExpression::ComposeOver`.
    #[must_use]
    pub fn compose_over(&self, weaker: &Self) -> Self {
        self.resolve_references(&mut |reference| {
            if reference.is_weaker() {
                weaker.clone()
            } else {
                Self::reference(reference.clone())
            }
        })
    }

    /// [`PathExpression::compose_over`], taking both expressions: the last
    /// `%_` takes `weaker` itself, the others copies.
    pub(crate) fn compose_over_owned(self, weaker: Self) -> Self {
        let mut left = self.references().filter(|r| r.is_weaker()).count();
        if left == 0 {
            return self;
        }
        let mut weaker = Some(weaker);
        self.rebuild(&mut |atom| match atom {
            Atom::Reference(reference) if reference.is_weaker() => {
                left -= 1;
                let copy = if left == 0 {
                    weaker.take()
                } else {
                    weaker.clone()
                };
                copy.unwrap_or_default()
            }
            atom => Self::atom(atom),
        })
    }

    /// Resolves every named reference, recursively, into a complete
    /// expression: each reference becomes the expression `resolver` finds
    /// for it, with that expression's own references resolved in turn.
    ///
    /// `%_` becomes nothing, as does a reference `resolver` finds nothing
    /// for and a reference back to an expression being resolved (a cycle);
    /// both are reported. `origin` identifies this expression to the
    /// resolver, which resolves `%:name` against it.
    ///
    /// OpenUSD: `UsdCollectionAPI::ResolveCompleteMembershipExpression`,
    /// which substitutes nothing for a missing collection and for the
    /// second visit of a collection on a reference cycle.
    pub fn resolve_complete<R: ReferenceResolver>(
        &self,
        origin: R::Key,
        resolver: &mut R,
    ) -> ResolvedExpression<R::Key> {
        let mut out = ResolvedExpression {
            expression: Self::nothing(),
            referenced: Vec::new(),
            problems: Vec::new(),
        };
        // The expressions being resolved, outermost first, each with its
        // key: a reference resolves depth first, without recursion.
        let mut visiting = HashSet::new();
        let mut seen = HashSet::new();
        visiting.insert(origin.clone());
        let mut frames = Vec::from([(origin, Rebuilding::new(self.clone()))]);
        while let Some((from, frame)) = frames.last_mut() {
            let Some(atom) = frame.next() else {
                let Some((key, frame)) = frames.pop() else {
                    break;
                };
                let resolved = frame.finish();
                match frames.last_mut() {
                    Some((_, parent)) => {
                        // Another branch may reach the same expression again.
                        visiting.remove(&key);
                        parent.push(resolved);
                    }
                    None => out.expression = resolved,
                }
                continue;
            };
            let reference = match atom {
                Atom::Reference(reference) => reference,
                pattern @ Atom::Pattern(_) => {
                    frame.push(Self::atom(pattern));
                    continue;
                }
            };
            if reference.is_weaker() || reference.name.is_empty() {
                frame.push(Self::nothing());
                continue;
            }
            let Some((key, target)) = resolver.resolve(from, &reference) else {
                out.problems.push(ReferenceProblem::Missing {
                    from: from.clone(),
                    reference,
                });
                frame.push(Self::nothing());
                continue;
            };
            if !visiting.insert(key.clone()) {
                out.problems.push(ReferenceProblem::Cycle {
                    from: from.clone(),
                    reference,
                    target: key,
                });
                frame.push(Self::nothing());
                continue;
            }
            if seen.insert(key.clone()) {
                out.referenced.push(key.clone());
            }
            frames.push((key, Rebuilding::new(target)));
        }
        out
    }

    /// Makes relative pattern prefixes and reference paths absolute at the
    /// prim whose names are `anchor`; one that climbs above the root with
    /// `..` matches nothing.
    ///
    /// OpenUSD: `SdfPathExpression::MakeAbsolute`.
    #[must_use]
    pub fn make_absolute(&self, anchor: &[String]) -> Self {
        value::anchor_and_map(self.clone(), anchor, &[])
    }

    // Namespace edits replace literal path prefixes, preserving wildcard
    // components and predicates. Relative expressions are anchored at their
    // original author before that author moves. OpenUSD UsdNamespaceEditor;
    // AOUSD Core §8 (paths), §10 (namespace mapping).
    pub(crate) fn edit_namespace(
        &self,
        source: &[String],
        source_property: Option<&str>,
        destination: &[String],
        destination_property: Option<&str>,
        anchor: &[String],
        owner_moves: bool,
    ) -> Self {
        let absolute = self.make_absolute(anchor);
        let edited = absolute.clone().rebuild(&mut |atom| match atom {
            Atom::Pattern(mut pattern) => {
                if let Some(property) = source_property {
                    if pattern.prefix.prims == source
                        && pattern.prefix.property.as_deref() == Some(property)
                    {
                        pattern.prefix.prims = destination.to_vec();
                        pattern.prefix.property = destination_property.map(String::from);
                    }
                } else if let Some(suffix) = pattern.prefix.prims.strip_prefix(source) {
                    let mut prims = destination.to_vec();
                    prims.extend_from_slice(suffix);
                    pattern.prefix.prims = prims;
                }
                Self::pattern(pattern)
            }
            Atom::Reference(mut reference) => {
                if let Some(path) = &mut reference.path {
                    // Expression references store a prim path and a separate
                    // expression name. Native property namespace edits do not
                    // rewrite that name; prim moves replace its path prefix.
                    if source_property.is_none()
                        && let Some(suffix) = path.prims.strip_prefix(source)
                    {
                        let mut prims = destination.to_vec();
                        prims.extend_from_slice(suffix);
                        path.prims = prims;
                    }
                }
                Self::reference(reference)
            }
        });
        if edited == absolute && !owner_moves {
            self.clone()
        } else {
            edited
        }
    }

    /// This expression without the patterns and references that name
    /// `source` (a prim path, with everything beneath it) or, with
    /// `source_property`, that property: what is left when namespace
    /// editing deletes the object. Removing an operand simplifies as
    /// [`PathExpression::op`] does, so `~/A` without `/A` matches
    /// everything. Relative patterns are anchored at `anchor` first; an
    /// expression that names nothing deleted is returned unchanged.
    ///
    /// OpenUSD: `SdfPathExpression::ReplacePrefix` with an empty
    /// replacement, as `UsdNamespaceEditor` deletes.
    pub(crate) fn remove_namespace(
        &self,
        source: &[String],
        source_property: Option<&str>,
        anchor: &[String],
    ) -> Self {
        let absolute = self.make_absolute(anchor);
        let names = |prims: &[String], property: Option<&str>| match source_property {
            Some(name) => prims == source && property == Some(name),
            None => prims.starts_with(source),
        };
        let edited = absolute.clone().rebuild(&mut |atom| match atom {
            Atom::Pattern(pattern)
                if names(&pattern.prefix.prims, pattern.prefix.property.as_deref()) =>
            {
                Self::nothing()
            }
            Atom::Reference(reference)
                if source_property.is_none()
                    && reference
                        .path
                        .as_ref()
                        .is_some_and(|path| path.prims.starts_with(source)) =>
            {
                Self::nothing()
            }
            atom => Self::atom(atom),
        });
        if edited == absolute {
            self.clone()
        } else {
            edited
        }
    }

    /// The literal prefixes of its patterns, and the prim paths of its
    /// expression references, made absolute at the prim whose names are
    /// `anchor`, left to right, each as prim names and a property name:
    /// the paths [`Self::edit_namespace`] and [`Self::remove_namespace`]
    /// look for.
    pub(crate) fn absolute_prefixes(
        &self,
        anchor: &[String],
    ) -> Vec<(Vec<String>, Option<String>)> {
        let absolute = self.make_absolute(anchor);
        let mut out = Vec::new();
        for node in absolute.nodes() {
            match node {
                ExpressionNode::Pattern(pattern) if pattern.prefix.absolute => {
                    out.push((
                        pattern.prefix.prims.clone(),
                        pattern.prefix.property.clone(),
                    ));
                }
                ExpressionNode::Reference(reference) => {
                    if let Some(path) = reference.path.as_ref().filter(|path| path.absolute) {
                        out.push((path.prims.clone(), None));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The expression's text, as `SdfPathExpression::GetText` writes it.
    ///
    /// That text does not always parse back to the same expression:
    /// OpenUSD writes the predicate argument `true` as `1` (an integer when
    /// read back) and `2.0` as `2`.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, false);
        out
    }

    /// Text that parses back to this expression: [`PathExpression::text`],
    /// except that boolean predicate arguments are written `true` and
    /// `false`, integral floats with `.0`, strings with only the escapes
    /// the grammar reads (`\n`, not a newline in triple quotes; a string
    /// with other control characters unquoted as `\xHH` bytes, not cut at
    /// a NUL), and a bare predicate call before
    /// a parenthesized group in parentheses (`{(a) (b or c)}`, which
    /// OpenUSD writes `{a (b or c)}`, a call of `a`). Composed
    /// `pathExpression` values are stored this way.
    #[must_use]
    pub fn lossless_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, true);
        out
    }

    /// Writes the text, as `SdfPathExpression::GetText` does: operators
    /// spaced, parentheses only where precedence needs them.
    fn write(&self, out: &mut String, lossless: bool) {
        let _ = walk(&self.nodes, ExpressionNode::arity, &mut |step| {
            let (node, done) = (step.node, step.done);
            match node {
                ExpressionNode::Pattern(pattern) => pattern.write(out, lossless),
                ExpressionNode::Reference(reference) => reference.write(out),
                _ if done == 0 => {
                    if grouped(&step) {
                        out.push('(');
                    }
                    if *node == ExpressionNode::Complement {
                        out.push('~');
                    }
                }
                ExpressionNode::Op(op) if done == 1 => out.push_str(op.text()),
                _ => {
                    if done == node.arity() && grouped(&step) {
                        out.push(')');
                    }
                }
            }
            ControlFlow::Continue(())
        });
    }

    /// Links its predicates with `predicates` into a matcher.
    ///
    /// OpenUSD: `SdfMakePathExpressionEval`.
    ///
    /// # Errors
    ///
    /// [`MatcherError`] when the expression is not complete
    /// ([`PathExpression::is_complete`]), a predicate call does not bind,
    /// or a glob is malformed. OpenUSD makes an empty evaluator then, which
    /// matches nothing.
    pub fn matcher<P: Predicates>(
        &self,
        predicates: &P,
    ) -> Result<PathMatcher<P::Call>, MatcherError> {
        PathMatcher::new(self, predicates)
    }
}

impl fmt::Debug for PathExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PathExpression")
            .field(&self.lossless_text())
            .finish()
    }
}

impl fmt::Display for PathExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text())
    }
}

impl core::str::FromStr for PathExpression {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

/// Finds the expressions that references name, for
/// [`PathExpression::resolve_complete`].
pub trait ReferenceResolver {
    /// What identifies an expression (for collections, the prim and the
    /// collection name).
    type Key: Clone + Eq + Hash + fmt::Debug;

    /// The expression `reference`, found in the expression `from`, names,
    /// and its key; `None` when there is none.
    fn resolve(
        &mut self,
        from: &Self::Key,
        reference: &ExpressionReference,
    ) -> Option<(Self::Key, PathExpression)>;
}

/// A complete expression [`PathExpression::resolve_complete`] resolved,
/// with what it read.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ResolvedExpression<K> {
    /// The expression with every reference resolved.
    pub expression: PathExpression,
    /// The keys of the expressions it read, in the order it read them.
    pub referenced: Vec<K>,
    /// References resolved to nothing, and why.
    pub problems: Vec<ReferenceProblem<K>>,
}

/// A reference [`PathExpression::resolve_complete`] resolved to nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReferenceProblem<K> {
    /// The resolver found no expression for it.
    Missing {
        /// The expression the reference is in.
        from: K,
        /// The reference.
        reference: ExpressionReference,
    },
    /// It names an expression being resolved, which would recurse forever.
    Cycle {
        /// The expression the reference is in.
        from: K,
        /// The reference.
        reference: ExpressionReference,
        /// The expression it names.
        target: K,
    },
}

/// A [`PathExpression`] being rebuilt, operand by operand, left to right
/// ([`prefix::Rebuild`]).
struct Rebuilding {
    nodes: vec_deque::IntoIter<ExpressionNode>,
    /// Operators by their set operation; `None` for complement.
    rebuild: Rebuild<Option<SetOp>, PathExpression>,
}

impl Rebuilding {
    fn new(expression: PathExpression) -> Self {
        Self {
            nodes: expression.nodes.into_iter(),
            rebuild: Rebuild::new(),
        }
    }

    /// The next operand, whose replacement [`Self::push`] takes.
    fn next(&mut self) -> Option<Atom> {
        for node in self.nodes.by_ref() {
            match node {
                ExpressionNode::Pattern(pattern) => return Some(Atom::Pattern(pattern)),
                ExpressionNode::Reference(reference) => return Some(Atom::Reference(reference)),
                ExpressionNode::Complement => self.rebuild.open(None, 1),
                ExpressionNode::Op(op) => self.rebuild.open(Some(op), 2),
            }
        }
        None
    }

    /// The replacement of the operand [`Self::next`] gave.
    fn push(&mut self, value: PathExpression) {
        self.rebuild.push(value, &mut |op, values| {
            let right = values.pop().unwrap_or_default();
            match op {
                Some(op) => {
                    let left = values.pop().unwrap_or_default();
                    PathExpression::op(op, left, right)
                }
                None => PathExpression::complement(right),
            }
        });
    }

    fn finish(self) -> PathExpression {
        self.rebuild.finish().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;

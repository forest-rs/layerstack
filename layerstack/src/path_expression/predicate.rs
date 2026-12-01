// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Predicate expressions: the braced tests in a path pattern
//! (`{isa:Mesh}`, `{kind(component, strict=true) and not abstract}`).
//!
//! OpenUSD: `pxr/usd/sdf/predicateExpression.h`.

use alloc::{
    collections::VecDeque,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;
use core::ops::ControlFlow;

use super::prefix::{Step, concat, walk};

/// A logical operator of a predicate expression, tightest binding first.
///
/// OpenUSD: `SdfPredicateExpression::Op`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PredicateOp {
    /// Juxtaposition, `a b`: an `and` binding tighter than the keyword.
    ImpliedAnd,
    /// `a and b`.
    And,
    /// `a or b`.
    Or,
}

/// A predicate expression: calls combined with `not`, `and` and `or`.
///
/// It is stored flat, as OpenUSD stores it: operators and calls in prefix
/// order ([`PredicateExpression::nodes`]), so it can be any depth without
/// recursion. Building one ([`PredicateExpression::call`], `!` for `not`,
/// [`PredicateExpression::op`]) keeps the operands as given: `not not a`
/// stays.
///
/// OpenUSD: `SdfPredicateExpression`.
#[derive(Clone, PartialEq)]
pub struct PredicateExpression {
    /// Operators and calls in prefix order.
    pub(super) nodes: VecDeque<PredicateNode>,
}

/// A node of a [`PredicateExpression`], as [`PredicateExpression::nodes`]
/// lists them.
///
/// OpenUSD: `SdfPredicateExpression::Op`, with the call.
#[derive(Clone, Debug, PartialEq)]
pub enum PredicateNode {
    /// A call: an operand.
    Call(PredicateCall),
    /// `not`, followed by the nodes of its operand.
    Not,
    /// A binary operator, followed by the nodes of its left operand, then
    /// those of its right.
    Op(PredicateOp),
}

impl PredicateNode {
    /// How many operands it takes.
    pub(super) fn arity(&self) -> usize {
        match self {
            Self::Call(_) => 0,
            Self::Not => 1,
            Self::Op(_) => 2,
        }
    }

    /// Binding strength for writing, tightest first, as
    /// `SdfPredicateExpression::Op` orders its operators.
    fn rank(&self) -> u8 {
        match self {
            Self::Call(_) => 0,
            Self::Not => 1,
            Self::Op(PredicateOp::ImpliedAnd) => 2,
            Self::Op(PredicateOp::And) => 3,
            Self::Op(PredicateOp::Or) => 4,
        }
    }
}

/// Whether the operator a walk is at is written in
/// parentheses: under a tighter operator, or as the right operand of the
/// same one, since operators associate to the left. OpenUSD: the
/// `parenthesize` test of `GetText`.
fn grouped(step: &Step<'_, PredicateNode>) -> bool {
    let Some((parent, parent_done)) = step.parent else {
        return false;
    };
    let rank = step.node.rank();
    parent.rank() < rank || (parent.rank() == rank && parent_done == 1)
}

/// How a predicate call is written.
///
/// OpenUSD: `SdfPredicateExpression::FnCall::Kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// Just the name: `defined`.
    Bare,
    /// Name, colon, comma-separated positional arguments: `isa:Mesh,Xform`.
    Colon,
    /// Name and parenthesized positional then keyword arguments:
    /// `kind(component, strict=true)`.
    Paren,
}

/// A call of a predicate function.
///
/// OpenUSD: `SdfPredicateExpression::FnCall`.
#[derive(Clone, Debug, PartialEq)]
pub struct PredicateCall {
    /// How it is written.
    pub kind: CallKind,
    /// The function's name.
    pub name: String,
    /// Its arguments, positional ones first.
    pub args: Vec<PredicateArg>,
}

/// A predicate call argument.
///
/// OpenUSD: `SdfPredicateExpression::FnArg`.
#[derive(Clone, Debug, PartialEq)]
pub struct PredicateArg {
    /// The keyword, for a keyword argument (`strict=true`).
    pub name: Option<String>,
    /// The value.
    pub value: ArgValue,
}

/// A predicate argument's value, typed as the parser reads it: `true`
/// and `false` are booleans, `12` an integer, `1.5`, `1e3` and `inf`
/// floats, anything else (quoted or not) a string.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    /// `true` or `false`.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A floating-point number.
    Float(f64),
    /// A string.
    String(String),
}

impl ArgValue {
    /// The value as OpenUSD converts it to a `bool` parameter: booleans as
    /// they are, numbers by whether they are non-zero; strings do not
    /// convert.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::Int(i) => Some(*i != 0),
            Self::Float(f) => Some(*f != 0.0),
            Self::String(_) => None,
        }
    }

    /// The string, for a string value.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// The value as `Sdf_FileIOUtility::StringFromVtValue` writes it:
    /// booleans as `1` and `0`, floats in shortest form, strings quoted.
    /// `lossless` writes booleans as `true` and `false`, integral floats
    /// with `.0`, and strings with escapes the parser reads back, so the
    /// text parses back to the same values ([`quote_lossless`]).
    fn write(&self, out: &mut String, lossless: bool) {
        match self {
            Self::Bool(b) if lossless => out.push_str(if *b { "true" } else { "false" }),
            Self::Bool(b) => out.push(if *b { '1' } else { '0' }),
            Self::Int(i) => out.push_str(&i.to_string()),
            Self::Float(f) => {
                let text = shortest_double(*f);
                let integral = !text.contains(['.', 'e', 'n']);
                out.push_str(&text);
                if lossless && integral {
                    out.push_str(".0");
                }
            }
            Self::String(s) if lossless => quote_lossless(s, out),
            Self::String(s) => quote(s, out),
        }
    }
}

/// Why a predicate library did not bind a call.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PredicateBindError {
    /// The library has no function of the call's name.
    Unknown {
        /// The function's name.
        name: String,
    },
    /// The function exists but its arguments do not fit it.
    InvalidArguments {
        /// The function's name.
        name: String,
        /// What does not fit, for a person.
        reason: String,
    },
}

impl fmt::Display for PredicateBindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { name } => {
                write!(f, "cannot bind predicate `{name}`: no such predicate")
            }
            Self::InvalidArguments { name, reason } => {
                write!(f, "cannot bind predicate `{name}`: {reason}")
            }
        }
    }
}

impl core::error::Error for PredicateBindError {}

impl PredicateBindError {
    /// The library has no function `name`.
    #[must_use]
    pub fn unknown(name: &str) -> Self {
        Self::Unknown { name: name.into() }
    }

    /// The arguments of a call to `name` do not fit it, as `reason` says.
    #[must_use]
    pub fn invalid_arguments(name: &str, reason: impl Into<String>) -> Self {
        Self::InvalidArguments {
            name: name.into(),
            reason: reason.into(),
        }
    }

    /// The name of the function that did not bind.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Unknown { name } | Self::InvalidArguments { name, .. } => name,
        }
    }
}

impl PredicateExpression {
    /// The expression of one call.
    ///
    /// OpenUSD: `SdfPredicateExpression::MakeCall`.
    #[must_use]
    pub fn call(call: PredicateCall) -> Self {
        Self {
            nodes: VecDeque::from([PredicateNode::Call(call)]),
        }
    }

    /// `left op right`.
    ///
    /// OpenUSD: `SdfPredicateExpression::MakeOp`.
    #[must_use]
    pub fn op(op: PredicateOp, left: Self, right: Self) -> Self {
        let mut nodes = concat(left.nodes, right.nodes);
        nodes.push_front(PredicateNode::Op(op));
        Self { nodes }
    }

    /// Its nodes in prefix order: each operator before the nodes of its
    /// operands, a left operand's before the right's. Reversed, the list
    /// is in postfix order with right operands first, which rebuilds the
    /// expression with a stack: push each call, and let each operator pop
    /// its left operand, then its right.
    ///
    /// OpenUSD: `SdfPredicateExpression::Walk` visits the same order.
    pub fn nodes(&self) -> impl DoubleEndedIterator<Item = &PredicateNode> + ExactSizeIterator {
        self.nodes.iter()
    }

    /// Its calls, left to right.
    pub fn calls(&self) -> impl DoubleEndedIterator<Item = &PredicateCall> {
        self.nodes.iter().filter_map(|node| match node {
            PredicateNode::Call(call) => Some(call),
            _ => None,
        })
    }

    /// The expression's text, as `SdfPredicateExpression::GetText` writes
    /// it.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, false);
        out
    }

    /// Writes the text; `lossless` writes arguments so they parse back to
    /// the same types (see [`ArgValue`]), and keeps bare calls apart from
    /// a parenthesized group after them.
    ///
    /// A bare call, a blank, then `(` reads as a call with arguments:
    /// OpenUSD 26.11 writes `(a) (b or c)` as `a (b or c)`, which then
    /// fails to parse. Lossless text puts such a call in parentheses, and
    /// with it any run of bare calls joined by implied `and`s before it
    /// (`(x) (a) (b or c)`), since each then precedes a `(` too.
    pub(crate) fn write(&self, out: &mut String, lossless: bool) {
        // The byte ranges of the bare calls just written, each a blank
        // after the one before.
        let mut bare: Vec<(usize, usize)> = Vec::new();
        let _ = walk(&self.nodes, PredicateNode::arity, &mut |step| {
            let (node, done) = (step.node, step.done);
            match node {
                PredicateNode::Call(call) => {
                    let start = out.len();
                    call.write(out, lossless);
                    if lossless && call.kind == CallKind::Bare {
                        if !bare
                            .last()
                            .is_some_and(|last| one_blank(out, last.1, start))
                        {
                            bare.clear();
                        }
                        bare.push((start, out.len()));
                    }
                }
                _ if done == 0 => {
                    if grouped(&step) {
                        if bare
                            .last()
                            .is_some_and(|last| one_blank(out, last.1, out.len()))
                        {
                            parenthesize(out, &bare);
                        }
                        bare.clear();
                        out.push('(');
                    }
                    if *node == PredicateNode::Not {
                        out.push_str("not ");
                    }
                }
                PredicateNode::Op(op) if done == 1 => out.push_str(match op {
                    PredicateOp::ImpliedAnd => " ",
                    PredicateOp::And => " and ",
                    PredicateOp::Or => " or ",
                }),
                _ => {
                    if done == node.arity() && grouped(&step) {
                        out.push(')');
                    }
                }
            }
            ControlFlow::Continue(())
        });
    }
}

impl core::ops::Not for PredicateExpression {
    type Output = Self;

    /// `not self`.
    ///
    /// OpenUSD: `SdfPredicateExpression::MakeNot`.
    fn not(mut self) -> Self {
        self.nodes.push_front(PredicateNode::Not);
        self
    }
}

impl fmt::Debug for PredicateExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = String::new();
        self.write(&mut text, true);
        f.debug_tuple("PredicateExpression").field(&text).finish()
    }
}

/// Whether `out` has exactly one blank from `end` to `next`.
fn one_blank(out: &str, end: usize, next: usize) -> bool {
    next == end + 1 && out.as_bytes().get(end) == Some(&b' ')
}

/// Rewrites the bare calls at `ranges` of `out`, each a blank after the
/// one before and the last a blank before the end, in parentheses.
fn parenthesize(out: &mut String, ranges: &[(usize, usize)]) {
    let Some(&(first, _)) = ranges.first() else {
        return;
    };
    let tail = out.split_off(first);
    for &(start, end) in ranges {
        out.push('(');
        out.push_str(&tail[start - first..end - first]);
        out.push_str(") ");
    }
}

impl PredicateCall {
    fn write(&self, out: &mut String, lossless: bool) {
        out.push_str(&self.name);
        match self.kind {
            CallKind::Bare => {}
            CallKind::Colon => {
                for (i, arg) in self.args.iter().enumerate() {
                    out.push(if i == 0 { ':' } else { ',' });
                    arg.value.write(out, lossless);
                }
            }
            CallKind::Paren => {
                out.push('(');
                for (i, arg) in self.args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if let Some(name) = &arg.name {
                        out.push_str(name);
                        out.push('=');
                    }
                    arg.value.write(out, lossless);
                }
                out.push(')');
            }
        }
    }

    /// Its keyword argument `name`'s value, if given.
    #[must_use]
    pub fn keyword(&self, name: &str) -> Option<&ArgValue> {
        self.args
            .iter()
            .find(|arg| arg.name.as_deref() == Some(name))
            .map(|arg| &arg.value)
    }

    /// Its positional arguments' values.
    pub fn positional(&self) -> impl Iterator<Item = &ArgValue> {
        self.args
            .iter()
            .filter(|arg| arg.name.is_none())
            .map(|arg| &arg.value)
    }
}

/// Quotes `text` as `Sdf_FileIOUtility::Quote` does: double quotes unless
/// the text has `"` and no `'`, triple quotes around newlines, escapes
/// for the quote, `\`, `\r`, `\t` and other unprintable ASCII. Like
/// OpenUSD, which walks the string as a C string, it stops at a NUL.
///
/// The parser reads neither triple quotes nor `\x` escapes in quotes, so
/// this text does not always read back; [`quote_lossless`] does.
fn quote(text: &str, out: &mut String) {
    let quote = if text.contains('"') && !text.contains('\'') {
        '\''
    } else {
        '"'
    };
    let triple = text.contains('\n');
    let open = if triple { 3 } else { 1 };
    for _ in 0..open {
        out.push(quote);
    }
    for c in text.chars().take_while(|c| *c != '\0') {
        match c {
            '\n' if triple => out.push('\n'),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii() && !(' '..='~').contains(&c) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    for _ in 0..open {
        out.push(quote);
    }
}

/// Writes `text` so that the predicate grammar reads it back
/// (`PredArgString`): in double quotes, with the escapes the grammar
/// accepts in quotes (`\"`, `\\`, `\b`, `\f`, `\n`, `\r`, `\t`) and
/// everything else as is. A control character that has no such escape
/// cannot be quoted at all; the text is then written unquoted, each byte
/// as `\xHH`, which an unquoted string unescapes.
fn quote_lossless(text: &str, out: &mut String) {
    let quotable = |c: char| c >= ' ' || matches!(c, '\u{8}' | '\u{c}' | '\n' | '\r' | '\t');
    if !text.chars().all(quotable) {
        for byte in text.bytes() {
            out.push_str(&format!("\\x{byte:02x}"));
        }
        return;
    }
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `value` in shortest round-trip form, as `TfStringify(double)` writes it
/// (double-conversion's `ToShortest`, decimal for decimal exponents from
/// -6 to 14, the even candidate on a tie, `inf`, `-inf` and `nan`;
/// [`crate::float_text`]).
fn shortest_double(value: f64) -> String {
    let mut out = String::new();
    crate::float_text::push_double(&mut out, value);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_print_as_openusd_prints_them() {
        for (value, text) in [
            (1.5, "1.5"),
            (1e5, "100000"),
            (1e14, "100000000000000"),
            (1e15, "1e15"),
            (1.25e20, "1.25e20"),
            (1e-7, "1e-7"),
            (0.000_001, "0.000001"),
            (2.0, "2"),
            (-3.25, "-3.25"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            assert_eq!(shortest_double(value), text, "{value}");
        }
    }

    #[test]
    fn strings_quote_as_openusd_quotes_them() {
        let quoted = |text: &str| {
            let mut out = String::new();
            quote(text, &mut out);
            out
        };
        assert_eq!(quoted("x y"), "\"x y\"");
        assert_eq!(quoted("q\""), "'q\"'");
        assert_eq!(quoted("x\"y'z"), "\"x\\\"y'z\"");
        assert_eq!(quoted("tab\there"), "\"tab\\there\"");
        assert_eq!(quoted("line\nnext"), "\"\"\"line\nnext\"\"\"");
        assert_eq!(quoted(""), "\"\"");
    }
}

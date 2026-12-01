// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The path expression grammar, ported rule for rule from OpenUSD's PEG
//! grammars (`pxr/usd/sdf/pathExpression.cpp`, `pathPatternParser.h`,
//! `predicateExpressionParser.h`), including where they commit (a rule
//! that fails after committing fails the whole parse) and where they
//! backtrack.
//!
//! Each rule returns `Ok(Some(_))` when it matches, `Ok(None)` when it does
//! not (and the caller backtracks), and `Err` when the parse fails.
//!
//! The parser does not recurse: groups keep their own stack ([`Infix`]),
//! as `Sdf_PathExprBuilder` and `SdfPredicateExprBuilder` do, so text of
//! any depth parses, as in OpenUSD, which has no nesting limit.

use alloc::{borrow::ToOwned, string::String, vec::Vec};
use core::fmt;

use super::{
    ArgValue, CallKind, ExpressionReference, PathExpression, PathPattern, PredicateArg,
    PredicateCall, PredicateExpression, PredicateOp, Prefix, RefPath, SetOp,
};

/// Why path expression text did not parse.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseError {
    /// The byte offset where parsing failed.
    pub offset: usize,
    /// What was expected there.
    pub message: &'static str,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ill-formed path expression at byte {}: {}",
            self.offset, self.message
        )
    }
}

#[cfg(feature = "std")]
impl std::error::Error for ParseError {}

type Rule<T> = Result<Option<T>, ParseError>;

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// PEGTL's `identifier_other`: ASCII letters, digits and `_`.
fn is_ident_other(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

const RESERVED: [&str; 6] = ["not", "and", "or", "inf", "true", "false"];

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    fn error(&self, message: &'static str) -> ParseError {
        ParseError {
            offset: self.pos,
            message,
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_str(&mut self, s: &str) -> bool {
        if self.rest().starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    /// `star<blank>`; whether any were skipped.
    fn blanks(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(is_blank) {
            self.pos += 1;
        }
        self.pos > start
    }

    /// PEGTL's `keyword`: the word, not followed by `identifier_other`.
    fn keyword(&mut self, word: &str) -> bool {
        if self.rest().starts_with(word) && !self.peek_at(word.len()).is_some_and(is_ident_other) {
            self.pos += word.len();
            true
        } else {
            false
        }
    }

    /// PEGTL's `identifier`: an ASCII letter or `_`, then `identifier_other`.
    fn identifier(&mut self) -> Option<&'a str> {
        let start = self.pos;
        if !self
            .peek()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        {
            return None;
        }
        self.pos += 1;
        while self.peek().is_some_and(is_ident_other) {
            self.pos += 1;
        }
        Some(&self.text[start..self.pos])
    }

    /// An identifier that is not a reserved word (`PredFuncName`,
    /// `PredKWArgName`).
    fn name(&mut self) -> Option<&'a str> {
        let start = self.pos;
        match self.identifier() {
            Some(name) if !RESERVED.contains(&name) => Some(name),
            _ => {
                self.pos = start;
                None
            }
        }
    }

    // ── Path expressions ─────────────────────────────────────────────

    /// `PathExpr`: factors joined by explicit operators or blanks, reduced
    /// by precedence (`Sdf_PathExprBuilder`).
    fn path_expr(&mut self) -> Rule<PathExpression> {
        self.infix::<PathGrammar>()
    }

    /// Parses factors joined by operators, explicit or implied by blanks,
    /// with parenthesized groups as factors, without recursing: each open
    /// group is a [`Group`] on a stack.
    fn infix<G: Infix>(&mut self) -> Rule<G::Expr> {
        let mut groups: Vec<Group<G>> = Vec::from([Group::new(None)]);
        let mut next = Next::Factor(Before::First);
        loop {
            let (op, value) = match next {
                Next::Factor(before) => match G::factor(self)? {
                    Some(Factor::Done(value)) => (before.op::<G>(), value),
                    Some(Factor::Group(wrap)) => {
                        if let Some(group) = groups.last_mut() {
                            group.pending = before.op::<G>();
                        }
                        groups.push(Group::new(Some(wrap)));
                        next = Next::Factor(Before::First);
                        continue;
                    }
                    None => match before {
                        Before::First if groups.len() == 1 => return Ok(None),
                        Before::First => return Err(self.error(G::AFTER_OPEN)),
                        Before::Explicit(_) => return Err(self.error(G::AFTER_OPERATOR)),
                        // `ImpliedUnionStep` and `ImpliedAndStep` match only
                        // when a factor follows the blanks.
                        Before::Implied(save) => {
                            self.pos = save;
                            next = Next::Close;
                            continue;
                        }
                    },
                },
                Next::Close => {
                    let Some(group) = groups.pop() else {
                        return Ok(None);
                    };
                    let (wrap, value) = group.finish();
                    let Some(parent) = groups.last_mut() else {
                        return Ok(value);
                    };
                    self.blanks();
                    if !self.eat(b')') {
                        return Err(self.error(G::CLOSE));
                    }
                    let (Some(wrap), Some(value)) = (wrap, value) else {
                        return Err(self.error(G::AFTER_OPEN));
                    };
                    (parent.pending.take(), G::wrap(wrap, value))
                }
            };
            if let Some(group) = groups.last_mut() {
                group.push(op, value);
            }
            // An explicit operator commits to a factor (`PathExprStep`,
            // `PredExprStep`); blanks join one if it follows.
            let save = self.pos;
            self.blanks();
            if let Some(op) = G::operator(self) {
                self.blanks();
                next = Next::Factor(Before::Explicit(op));
                continue;
            }
            self.pos = save;
            next = if self.blanks() {
                Next::Factor(Before::Implied(save))
            } else {
                Next::Close
            };
        }
    }

    /// Runs `rule` and rewinds, as PEGTL's `at` does.
    fn lookahead<T>(&mut self, rule: impl FnOnce(&mut Self) -> Rule<T>) -> Rule<T> {
        let save = self.pos;
        let result = rule(self);
        self.pos = save;
        result
    }

    /// `PathFactor`: an optional `~`, then an atom: a reference, a pattern
    /// or a parenthesized group (`PathExprAtom`).
    fn path_factor(&mut self) -> Rule<Factor<PathExpression, bool>> {
        let save = self.pos;
        self.blanks();
        let complement = self.eat(b'~');
        if complement {
            self.blanks();
        } else {
            self.pos = save;
        }
        let atom = if let Some(reference) = self.expression_reference()? {
            PathExpression::reference(reference)
        } else if let Some(pattern) = self.path_pattern()? {
            PathExpression::pattern(pattern)
        } else if self.eat(b'(') {
            self.blanks();
            return Ok(Some(Factor::Group(complement)));
        } else {
            self.pos = save;
            return Ok(None);
        };
        Ok(Some(Factor::Done(if complement {
            PathExpression::complement(atom)
        } else {
            atom
        })))
    }

    /// `ExpressionReference`: `%_`, or `%` and a path and name.
    fn expression_reference(&mut self) -> Rule<ExpressionReference> {
        if self.peek() != Some(b'%') {
            return Ok(None);
        }
        // `WeakerRef`: `%_` not followed by `identifier_other` or `:`.
        if self.rest().starts_with("%_")
            && !self
                .peek_at(2)
                .is_some_and(|b| is_ident_other(b) || b == b':')
        {
            self.pos += 2;
            return Ok(Some(ExpressionReference::weaker()));
        }
        self.pos += 1;
        let start = self.pos;
        if self.eat(b'/') {
            // `AbsExpressionRefPath`.
            self.ref_path_and_name()?;
        } else {
            // `RelExpressionRefPath`: `..` segments, then a path or a name.
            self.dot_dots(|_| {});
            if self.eat(b'/') {
                self.ref_path_and_name()?;
            } else {
                self.ref_name()?;
            }
        }
        let text = &self.text[start..self.pos];
        let (path, name) = text.rsplit_once(':').unwrap_or(("", text));
        let path = if path.is_empty() {
            None
        } else if let Some(names) = path.strip_prefix('/') {
            Some(RefPath {
                absolute: true,
                prims: names.split('/').map(ToOwned::to_owned).collect(),
            })
        } else {
            Some(RefPath {
                absolute: false,
                prims: path.split('/').map(ToOwned::to_owned).collect(),
            })
        };
        Ok(Some(ExpressionReference {
            path,
            name: name.to_owned(),
        }))
    }

    /// `ExpressionRefPathAndName`: identifiers separated by `/`, then
    /// `:name`.
    fn ref_path_and_name(&mut self) -> Result<(), ParseError> {
        if self.identifier().is_none() {
            return Err(self.error("expected expression reference path after '/'"));
        }
        while self.eat(b'/') {
            if self.identifier().is_none() {
                return Err(self.error("expected identifier"));
            }
        }
        self.ref_name()
    }

    /// `ExpressionRefName`: `:` and an identifier.
    fn ref_name(&mut self) -> Result<(), ParseError> {
        if !self.eat(b':') || self.identifier().is_none() {
            return Err(self.error("expected identifier"));
        }
        Ok(())
    }

    /// `DotDots`: `..` then more `/..`; calls `each` per `..`.
    fn dot_dots(&mut self, mut each: impl FnMut(&mut Self)) -> bool {
        if !self.eat_str("..") {
            return false;
        }
        each(self);
        loop {
            let save = self.pos;
            if self.eat(b'/') && self.eat_str("..") {
                each(self);
            } else {
                self.pos = save;
                return true;
            }
        }
    }

    // ── Path patterns ────────────────────────────────────────────────

    /// `PathPattern`.
    fn path_pattern(&mut self) -> Rule<PathPattern> {
        let mut pattern = PathPattern {
            prefix: Prefix::default(),
            components: Vec::new(),
            is_property: false,
        };
        if self.peek() == Some(b'/') {
            // `AbsPathPattern` commits: a separator, then elements.
            pattern.prefix.absolute = true;
            if self.eat_str("//") {
                pattern.append_child(String::new(), None);
            } else {
                self.pos += 1;
            }
            self.pattern_elems(&mut pattern)?;
            return Ok(Some(pattern));
        }
        if self.dot_dots(|_| pattern.append_child("..".into(), None)) {
            if self.eat_str("//") {
                // `DotDotsStretchTail`.
                pattern.append_child(String::new(), None);
                self.pattern_elems(&mut pattern)?;
            } else if self.peek() == Some(b'/') && self.peek_at(1) != Some(b'/') {
                // `DotDotsStep` commits to elements.
                self.pos += 1;
                if self.pattern_elems(&mut pattern)?.is_none() {
                    return Err(self.error("expected path pattern element after '/'"));
                }
            }
            return Ok(Some(pattern));
        }
        if self.pattern_elems(&mut pattern)?.is_some() {
            return Ok(Some(pattern));
        }
        if self.eat(b'.') {
            // `ReflexiveRelative`, optionally `//` and elements.
            if self.eat_str("//") {
                pattern.append_child(String::new(), None);
                self.pattern_elems(&mut pattern)?;
            }
            return Ok(Some(pattern));
        }
        Ok(None)
    }

    /// `PathPatternElems`: prim elements joined by `/` or `//`, then a
    /// property element or a trailing `//`.
    fn pattern_elems(&mut self, pattern: &mut PathPattern) -> Rule<()> {
        let Some((text, predicate)) = self.pattern_elem(false)? else {
            return Ok(None);
        };
        pattern.append_child(text, predicate);
        loop {
            // `StretchStep`: `//`, when an element follows.
            if self.rest().starts_with("//") {
                let found = self.lookahead(|p| {
                    p.pos += 2;
                    p.pattern_elem(false)
                })?;
                if found.is_some() {
                    self.pos += 2;
                    pattern.append_child(String::new(), None);
                    let (text, predicate) = self
                        .pattern_elem(false)?
                        .ok_or_else(|| self.error("expected path pattern element"))?;
                    pattern.append_child(text, predicate);
                    continue;
                }
            }
            // `PrimPatStep`: a single `/` commits to an element.
            if self.peek() == Some(b'/') && self.peek_at(1) != Some(b'/') {
                self.pos += 1;
                let Some((text, predicate)) = self.pattern_elem(false)? else {
                    return Err(self.error("expected path pattern element"));
                };
                pattern.append_child(text, predicate);
                continue;
            }
            break;
        }
        if self.eat(b'.') {
            let Some((text, predicate)) = self.pattern_elem(true)? else {
                return Err(self.error("expected property pattern element after '.'"));
            };
            pattern.append_property(text, predicate);
        } else if self.eat_str("//") {
            pattern.append_child(String::new(), None);
        }
        Ok(Some(()))
    }

    /// `PrimPathPatternElem` or `PropPathPatternElem`: glob text, then an
    /// optional predicate; or a predicate alone.
    fn pattern_elem(&mut self, property: bool) -> Rule<(String, Option<PredicateExpression>)> {
        let start = self.pos;
        loop {
            match self.peek() {
                Some(b'[') => {
                    // `BracketClass` commits to its content and `]`.
                    self.pos += 1;
                    let content = self.pos;
                    while self.peek().is_some_and(|b| {
                        is_ident_other(b) || matches!(b, b'!' | b'-' | b'?' | b'*')
                    }) {
                        self.pos += 1;
                    }
                    if self.pos == content || !self.eat(b']') {
                        return Err(self.error("expected ']' to close bracket class"));
                    }
                }
                Some(b)
                    if is_ident_other(b) || b == b'?' || b == b'*' || (property && b == b':') =>
                {
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let text = self.text[start..self.pos].to_owned();
        let predicate = self.braced_predicate()?;
        if text.is_empty() && predicate.is_none() {
            return Ok(None);
        }
        Ok(Some((text, predicate)))
    }

    /// `BracedPredExpr`: `{` commits to a predicate expression and `}`.
    fn braced_predicate(&mut self) -> Rule<PredicateExpression> {
        if !self.eat(b'{') {
            return Ok(None);
        }
        self.blanks();
        let Some(predicate) = self.infix::<PredicateGrammar>()? else {
            return Err(self.error("expected predicate expression"));
        };
        self.blanks();
        if !self.eat(b'}') {
            return Err(self.error("expected '}' to close predicate expression"));
        }
        Ok(Some(predicate))
    }

    // ── Predicate expressions ────────────────────────────────────────

    /// `PredFactor`: any number of `not`, then an atom: a colon, paren or
    /// bare call, or a parenthesized group (`PredAtom`).
    fn pred_factor(&mut self) -> Rule<Factor<PredicateExpression, usize>> {
        let save = self.pos;
        let mut nots = 0;
        self.blanks();
        if self.keyword("not") {
            nots = 1;
            loop {
                let before = self.pos;
                if self.blanks() && self.keyword("not") {
                    nots += 1;
                } else {
                    self.pos = before;
                    break;
                }
            }
            self.blanks();
        } else {
            self.pos = save;
        }
        let start = self.pos;
        let atom = if let Some(name) = self.name() {
            if self.eat(b':') {
                // `PredColonCall` commits to its arguments.
                let args = self.colon_args()?;
                call(CallKind::Colon, name, args)
            } else {
                let after_name = self.pos;
                self.blanks();
                if self.eat(b'(') {
                    // `PredParenCall` commits to its arguments and `)`.
                    self.blanks();
                    let args = self.paren_args()?;
                    self.blanks();
                    if !self.eat(b')') {
                        return Err(self.error("expected ')' to close function call"));
                    }
                    call(CallKind::Paren, name, args)
                } else {
                    self.pos = after_name;
                    call(CallKind::Bare, name, Vec::new())
                }
            }
        } else {
            self.pos = start;
            if self.eat(b'(') {
                self.blanks();
                return Ok(Some(Factor::Group(nots)));
            }
            self.pos = save;
            return Ok(None);
        };
        Ok(Some(Factor::Done(PredicateGrammar::wrap(nots, atom))))
    }

    /// `PredColonArgs`: values separated by `,`.
    fn colon_args(&mut self) -> Result<Vec<PredicateArg>, ParseError> {
        let mut args = Vec::new();
        let Some(value) = self.arg_value()? else {
            return Err(self.error("expected argument list after ':'"));
        };
        args.push(positional(value));
        while self.eat(b',') {
            let Some(value) = self.arg_value()? else {
                return Err(self.error("expected argument value"));
            };
            args.push(positional(value));
        }
        Ok(args)
    }

    /// `OptSpacedComma`.
    fn comma(&mut self) -> bool {
        let save = self.pos;
        self.blanks();
        if self.eat(b',') {
            self.blanks();
            true
        } else {
            self.pos = save;
            false
        }
    }

    /// `PredKWArgPrefix`: a name and `=`.
    fn keyword_prefix(&mut self) -> Option<&'a str> {
        let save = self.pos;
        let name = self.name()?;
        self.blanks();
        if self.eat(b'=') {
            self.blanks();
            Some(name)
        } else {
            self.pos = save;
            None
        }
    }

    /// `PredParenArgs`: positional arguments, then keyword arguments.
    fn paren_args(&mut self) -> Result<Vec<PredicateArg>, ParseError> {
        let mut args = Vec::new();
        // `list<PredParenPosArg, OptSpacedComma>`.
        loop {
            let save = self.pos;
            if !args.is_empty() && !self.comma() {
                break;
            }
            let value = if self.lookahead(|p| Ok(p.keyword_prefix()))?.is_some() {
                None
            } else {
                self.arg_value()?
            };
            match value {
                Some(value) => args.push(positional(value)),
                None => {
                    self.pos = save;
                    break;
                }
            }
        }
        // Keyword arguments: after positional ones, a comma commits to
        // them.
        let committed = !args.is_empty() && self.comma();
        if !args.is_empty() && !committed {
            return Ok(args);
        }
        let save = self.pos;
        match self.keyword_arg()? {
            Some(arg) => args.push(arg),
            None if committed => return Err(self.error("expected keyword argument after ','")),
            None => {
                self.pos = save;
                return Ok(args);
            }
        }
        while self.comma() {
            let Some(arg) = self.keyword_arg()? else {
                return Err(self.error("expected keyword argument after ','"));
            };
            args.push(arg);
        }
        Ok(args)
    }

    /// `PredKWArg`: a name and `=` commit to a value.
    fn keyword_arg(&mut self) -> Rule<PredicateArg> {
        let Some(name) = self.keyword_prefix() else {
            return Ok(None);
        };
        let Some(value) = self.arg_value()? else {
            return Err(self.error("expected argument value after '='"));
        };
        Ok(Some(PredicateArg {
            name: Some(name.to_owned()),
            value,
        }))
    }

    /// `PredArgVal`: a float, an integer, a boolean or a string.
    fn arg_value(&mut self) -> Rule<ArgValue> {
        let start = self.pos;
        if let Some(value) = self.arg_float()? {
            return Ok(Some(ArgValue::Float(value)));
        }
        self.pos = start;
        if let Some(value) = self.arg_int() {
            return Ok(Some(ArgValue::Int(value)));
        }
        self.pos = start;
        if self.keyword("true") {
            return Ok(Some(ArgValue::Bool(true)));
        }
        if self.keyword("false") {
            return Ok(Some(ArgValue::Bool(false)));
        }
        self.arg_string().map(|s| s.map(ArgValue::String))
    }

    fn digits(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
        self.pos > start
    }

    /// `PredArgFloat`.
    fn arg_float(&mut self) -> Rule<f64> {
        let start = self.pos;
        let negative = self.eat(b'-');
        if self.keyword("inf") {
            return Ok(Some(if negative {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }));
        }
        if !self.digits() {
            return Ok(None);
        }
        let exponent = |p: &mut Self| -> Result<bool, ParseError> {
            if !matches!(p.peek(), Some(b'e' | b'E')) {
                return Ok(false);
            }
            p.pos += 1;
            if matches!(p.peek(), Some(b'-' | b'+')) {
                p.pos += 1;
            }
            if !p.digits() {
                return Err(p.error("expected digits"));
            }
            Ok(true)
        };
        if self.eat(b'.') {
            // `Frac` commits to digits.
            if !self.digits() {
                return Err(self.error("expected digits"));
            }
            exponent(self)?;
        } else if !exponent(self)? {
            return Ok(None);
        }
        Ok(self.text[start..self.pos].parse().ok())
    }

    /// `PredArgInt`, when it fits an `i64`.
    fn arg_int(&mut self) -> Option<i64> {
        let start = self.pos;
        self.eat(b'-');
        if !self.digits() {
            return None;
        }
        self.text[start..self.pos].parse().ok()
    }

    /// `PredArgString`: quoted, or a run of unquoted characters (possibly
    /// empty).
    fn arg_string(&mut self) -> Rule<String> {
        if let Some(quote @ (b'"' | b'\'')) = self.peek() {
            self.pos += 1;
            let start = self.pos;
            loop {
                let Some(c) = self.rest().chars().next() else {
                    return Err(self.error("expected closing quote"));
                };
                if c == char::from(quote) {
                    break;
                }
                if c == '\\' {
                    self.pos += 1;
                    let escaped = self.peek();
                    if !escaped.is_some_and(|b| {
                        b == quote || matches!(b, b'\\' | b'b' | b'f' | b'n' | b'r' | b't')
                    }) {
                        return Err(self.error("expected escape character after '\\'"));
                    }
                    self.pos += 1;
                } else if u32::from(c) < 0x20 {
                    return Err(self.error("expected closing quote"));
                } else {
                    self.pos += c.len_utf8();
                }
            }
            let body = &self.text[start..self.pos];
            self.pos += 1;
            return Ok(Some(unescape(body)));
        }
        let start = self.pos;
        while self.peek().is_some_and(|b| {
            is_ident_other(b)
                || matches!(
                    b,
                    b'~' | b'!'
                        | b'@'
                        | b'#'
                        | b'$'
                        | b'%'
                        | b'^'
                        | b'&'
                        | b'*'
                        | b'-'
                        | b'+'
                        | b'='
                        | b'|'
                        | b'\\'
                        | b'.'
                        | b'?'
                        | b'/'
                )
        }) {
            self.pos += 1;
        }
        Ok(Some(unescape(&self.text[start..self.pos])))
    }
}

fn positional(value: ArgValue) -> PredicateArg {
    PredicateArg { name: None, value }
}

fn call(kind: CallKind, name: &str, args: Vec<PredicateArg>) -> PredicateExpression {
    PredicateExpression::call(PredicateCall {
        kind,
        name: name.to_owned(),
        args,
    })
}

/// Processes backslash escapes as `TfEscapeStringReplaceChar` does.
fn unescape(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        match bytes[i] {
            b'a' => out.push(0x07),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(0x0b),
            b'x' => {
                let mut n: u8 = 0;
                let mut digits = 0;
                while digits < 2 && bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit) {
                    i += 1;
                    let digit =
                        u8::try_from(char::from(bytes[i]).to_digit(16).unwrap_or(0)).unwrap_or(0);
                    n = n.wrapping_mul(16).wrapping_add(digit);
                    digits += 1;
                }
                out.push(n);
            }
            b'0'..=b'7' => {
                let mut n: u8 = 0;
                let mut digits = 0;
                i -= 1;
                while digits < 3 && bytes.get(i + 1).is_some_and(|b| (b'0'..=b'7').contains(b)) {
                    i += 1;
                    n = n.wrapping_mul(8).wrapping_add(bytes[i] - b'0');
                    digits += 1;
                }
                out.push(n);
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// What a factor starts.
enum Factor<T, W> {
    /// A whole factor.
    Done(T),
    /// A parenthesized group, with what applies to its value once it
    /// closes.
    Group(W),
}

/// What [`Parser::infix`] parses next.
enum Next<O> {
    /// A factor, after what.
    Factor(Before<O>),
    /// The end of the innermost group.
    Close,
}

/// What precedes a factor.
enum Before<O> {
    /// Nothing: it is its group's first.
    First,
    /// An explicit operator.
    Explicit(O),
    /// Blanks, from this offset: an implied operator, if a factor follows.
    Implied(usize),
}

impl<O: Copy> Before<O> {
    fn op<G: Infix<Op = O>>(&self) -> Option<O> {
        match self {
            Self::First => None,
            Self::Explicit(op) => Some(*op),
            Self::Implied(_) => Some(G::IMPLIED),
        }
    }
}

/// A grammar of factors joined by binary operators, grouped by
/// parentheses: `PathExpr` and `PredExpr`.
trait Infix {
    /// What it parses.
    type Expr;
    /// Its binary operators, tightest binding first.
    type Op: Copy + Ord;
    /// What a factor applies to the group it opens: `~` or `not`s.
    type Wrap;
    /// The operator blanks imply.
    const IMPLIED: Self::Op;
    /// The error when a group is empty.
    const AFTER_OPEN: &'static str;
    /// The error when an operator has no right operand.
    const AFTER_OPERATOR: &'static str;
    /// The error when a group does not close.
    const CLOSE: &'static str;

    /// A factor, or the `(` of a group.
    fn factor(parser: &mut Parser<'_>) -> Rule<Factor<Self::Expr, Self::Wrap>>;
    /// An explicit operator, consumed.
    fn operator(parser: &mut Parser<'_>) -> Option<Self::Op>;
    /// `left op right`.
    fn combine(op: Self::Op, left: Self::Expr, right: Self::Expr) -> Self::Expr;
    /// `wrap` applied to a group's value.
    fn wrap(wrap: Self::Wrap, expr: Self::Expr) -> Self::Expr;
}

/// A group being parsed, as `Sdf_PathExprBuilder` keeps one per open
/// parenthesis: its operands and pending operators, reduced by precedence.
struct Group<G: Infix> {
    operands: Vec<G::Expr>,
    ops: Vec<G::Op>,
    /// What applies to its value when it closes; `None` at the top.
    wrap: Option<G::Wrap>,
    /// The operator before the group factor being parsed in it.
    pending: Option<G::Op>,
}

impl<G: Infix> Group<G> {
    fn new(wrap: Option<G::Wrap>) -> Self {
        Self {
            operands: Vec::new(),
            ops: Vec::new(),
            wrap,
            pending: None,
        }
    }

    /// Pushes `value`, after `op`, first reducing the pending operators
    /// that bind at least as tightly (left associativity).
    fn push(&mut self, op: Option<G::Op>, value: G::Expr) {
        if let Some(op) = op {
            while let Some(&top) = self.ops.last()
                && top <= op
            {
                self.ops.pop();
                self.reduce(top);
            }
            self.ops.push(op);
        }
        self.operands.push(value);
    }

    fn reduce(&mut self, op: G::Op) {
        if let (Some(right), Some(left)) = (self.operands.pop(), self.operands.pop()) {
            self.operands.push(G::combine(op, left, right));
        }
    }

    /// Its wrap and value.
    fn finish(mut self) -> (Option<G::Wrap>, Option<G::Expr>) {
        while let Some(op) = self.ops.pop() {
            self.reduce(op);
        }
        (self.wrap, self.operands.pop())
    }
}

/// `PathExpr`.
struct PathGrammar;

impl Infix for PathGrammar {
    type Expr = PathExpression;
    type Op = SetOp;
    /// Whether the group is complemented.
    type Wrap = bool;
    const IMPLIED: SetOp = SetOp::ImpliedUnion;
    const AFTER_OPEN: &'static str = "expected path expression after '('";
    const AFTER_OPERATOR: &'static str = "expected path expression after operator";
    const CLOSE: &'static str = "expected ')' to close expression group";

    fn factor(parser: &mut Parser<'_>) -> Rule<Factor<PathExpression, bool>> {
        parser.path_factor()
    }

    fn operator(parser: &mut Parser<'_>) -> Option<SetOp> {
        let op = match parser.peek()? {
            b'+' => SetOp::Union,
            b'&' => SetOp::Intersection,
            b'-' => SetOp::Difference,
            _ => return None,
        };
        parser.pos += 1;
        Some(op)
    }

    fn combine(op: SetOp, left: PathExpression, right: PathExpression) -> PathExpression {
        PathExpression::op(op, left, right)
    }

    fn wrap(complement: bool, expr: PathExpression) -> PathExpression {
        if complement {
            PathExpression::complement(expr)
        } else {
            expr
        }
    }
}

/// `PredExpr`.
struct PredicateGrammar;

impl Infix for PredicateGrammar {
    type Expr = PredicateExpression;
    type Op = PredicateOp;
    /// How many `not`s apply to the group.
    type Wrap = usize;
    const IMPLIED: PredicateOp = PredicateOp::ImpliedAnd;
    const AFTER_OPEN: &'static str = "expected predicate expression after '('";
    const AFTER_OPERATOR: &'static str = "expected predicate expression after operator";
    const CLOSE: &'static str = "expected ')' to close predicate expression group";

    fn factor(parser: &mut Parser<'_>) -> Rule<Factor<PredicateExpression, usize>> {
        parser.pred_factor()
    }

    fn operator(parser: &mut Parser<'_>) -> Option<PredicateOp> {
        if parser.keyword("and") {
            Some(PredicateOp::And)
        } else if parser.keyword("or") {
            Some(PredicateOp::Or)
        } else {
            None
        }
    }

    fn combine(
        op: PredicateOp,
        left: PredicateExpression,
        right: PredicateExpression,
    ) -> PredicateExpression {
        PredicateExpression::op(op, left, right)
    }

    fn wrap(nots: usize, mut expr: PredicateExpression) -> PredicateExpression {
        for _ in 0..nots {
            expr = !expr;
        }
        expr
    }
}

/// Parses path expression text (see [`PathExpression::parse`]).
pub(super) fn parse_expression(text: &str) -> Result<PathExpression, ParseError> {
    if text.is_empty() {
        return Ok(PathExpression::nothing());
    }
    let mut parser = Parser::new(text);
    parser.blanks();
    let Some(expression) = parser.path_expr()? else {
        return Err(parser.error("expected path expression"));
    };
    parser.blanks();
    // `eolf`: the end, or a line end, after which OpenUSD stops reading.
    if parser.peek().is_some() && !parser.eat(b'\n') && !parser.eat_str("\r\n") {
        return Err(parser.error("expected end of path expression"));
    }
    Ok(expression)
}

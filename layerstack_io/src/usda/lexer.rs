// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tokenizer for the USDA text format.
//!
//! Produces a stream of [`Token`]s with [`Span`] information from a USDA
//! source string. Every byte of the input is accounted for — whitespace,
//! comments, and punctuation all produce tokens, enabling lossless CST
//! construction.
//!
//! Spec: AOUSD Core §16.2.

use crate::usda::Span;

// ── Token kinds ────────────────────────────────────────────────────────

/// The kind of a lexical token.
///
/// Whitespace and comments are preserved as distinct token kinds so the
/// CST can reconstruct the original source byte-for-byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TokenKind {
    // ── Trivia (whitespace + comments) ──────────────────────────────
    /// Contiguous spaces and/or tabs (no newlines).
    Whitespace,
    /// A newline sequence: `\n`, `\r`, or `\r\n`.
    Newline,
    /// A Python-style comment: `# ...` to end of line.
    PythonComment,
    /// A C++ single-line comment: `// ...` to end of line.
    CppComment,
    /// A C-style block comment: `/* ... */`.
    BlockComment,

    // ── Literals ────────────────────────────────────────────────────
    /// A numeric literal (integer or float, including `inf`, `-inf`, `nan`).
    Number,
    /// A single-line single-quoted string: `'...'`.
    SingleQuoteString,
    /// A single-line double-quoted string: `"..."`.
    DoubleQuoteString,
    /// A multi-line single-quoted string: `'''...'''`.
    MultilineSingleQuoteString,
    /// A multi-line double-quoted string: `"""..."""`.
    MultilineDoubleQuoteString,
    /// An asset path: `@...@`, or `@@@...@@@` when the path holds `@`.
    AssetPath,

    // ── Identifiers and keywords ────────────────────────────────────
    /// An identifier or keyword (e.g., `def`, `over`, `class`, `int`,
    /// user-defined names). Keywords are distinguished from identifiers
    /// during parsing, not lexing.
    Ident,

    // ── Punctuation ─────────────────────────────────────────────────
    /// `(`
    LeftParen,
    /// `)`
    RightParen,
    /// `[`
    LeftBracket,
    /// `]`
    RightBracket,
    /// `{`
    LeftBrace,
    /// `}`
    RightBrace,
    /// `<`
    LeftAngle,
    /// `>`
    RightAngle,
    /// `&`
    Ampersand,
    /// `*`
    Asterisk,
    /// `:`
    Colon,
    /// `,`
    Comma,
    /// `.`
    Dot,
    /// `=`
    Equals,
    /// `-`
    Minus,
    /// `+`
    Plus,
    /// `#` when not starting a comment (e.g., in `#usda`).
    /// In practice, `#` at the start of a line begins a comment or
    /// the layer header; the parser decides.
    Pound,
    /// `;`
    Semicolon,

    // ── Special ─────────────────────────────────────────────────────
    /// An unrecognized byte sequence (error recovery).
    Error,
}

/// A token with its kind and source span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// What kind of token this is.
    pub kind: TokenKind,
    /// Byte range in the source text.
    pub span: Span,
}

impl Token {
    /// Extracts the token's text from the source.
    #[inline]
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        self.span.text(source)
    }
}

// ── Lexer ──────────────────────────────────────────────────────────────

/// A numeric component before its sign and target type are applied.
pub(super) enum Component<'a> {
    /// The width distinguishes signed zero from other spellings of zero.
    Unsigned {
        value: u64,
        width: u32,
    },
    /// Includes integers too large for a u64, which USDA reads as doubles.
    Real(&'a str),
    Word(&'a str),
}

/// A USDA tokenizer.
///
/// Iterates over a source string, yielding [`Token`]s. All bytes are
/// covered — the concatenation of every token's text reproduces the
/// original input.
#[derive(Clone, Debug)]
pub struct Lexer<'a> {
    source: &'a str,
    bytes: &'a [u8],
    pos: u32,
}

impl<'a> Lexer<'a> {
    /// Creates a new lexer for the given source text.
    ///
    /// # Panics
    ///
    /// If `source` is longer than
    /// [`MAX_SOURCE_LEN`](crate::usda::MAX_SOURCE_LEN), which the lexer's
    /// `u32` offsets cannot address; the readers refuse such a source
    /// before lexing it.
    pub fn new(source: &'a str) -> Self {
        assert!(
            !crate::usda::too_large(source.len()),
            "a USDA source of {} bytes is longer than the lexer addresses",
            source.len()
        );
        Self {
            source,
            bytes: source.as_bytes(),
            pos: 0,
        }
    }

    /// Peeks at the next byte without consuming it.
    #[inline(always)]
    pub(super) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos as usize).copied()
    }

    /// Peeks at the byte `n` positions ahead.
    #[inline(always)]
    fn peek_at(&self, n: u32) -> Option<u8> {
        // Checked, so that lookahead from the end of the longest source
        // reads nothing rather than overflowing, whatever the width of
        // `usize` (32 bits on wasm32, where `u32::MAX` is `usize::MAX`).
        let at = self.pos.checked_add(n)?;
        self.bytes.get(at as usize).copied()
    }

    /// Advances the position by `n` bytes.
    #[inline(always)]
    fn advance(&mut self, n: u32) {
        self.pos += n;
    }

    pub(crate) fn at_offset(source: &'a str, offset: u32) -> Self {
        Self {
            source,
            bytes: source.as_bytes(),
            pos: offset,
        }
    }

    /// Produces a token from `start` to the current position.
    #[inline(always)]
    fn token(&self, kind: TokenKind, start: u32) -> Token {
        Token {
            kind,
            span: Span::new(start, self.pos),
        }
    }

    /// Skip trivia, reporting line breaks outside block comments.
    #[inline(always)]
    pub(super) fn skip_trivia(&mut self) -> bool {
        let mut broken = false;
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' => self.advance(1),
                b'\n' | b'\r' => {
                    broken = true;
                    self.advance(1);
                }
                b'#' => {
                    self.lex_python_comment(self.pos);
                }
                b'/' if self.peek_at(1) == Some(b'/') => {
                    self.lex_cpp_comment(self.pos);
                }
                b'/' if self.peek_at(1) == Some(b'*') => {
                    self.lex_block_comment(self.pos);
                }
                _ => break,
            }
        }
        broken
    }

    /// Consume one ASCII delimiter, returning its end offset.
    #[inline(always)]
    pub(super) fn eat(&mut self, byte: u8) -> Option<u32> {
        debug_assert!(byte.is_ascii(), "a delimiter occupies one UTF-8 byte");
        if self.peek() != Some(byte) {
            return None;
        }
        self.advance(1);
        Some(self.pos)
    }

    /// Accumulate digits during scanning so an integer needs no second pass.
    #[inline(always)]
    pub(super) fn component(&mut self) -> Option<Component<'a>> {
        let start = self.pos;
        if !self.starts_number(self.peek()?) {
            let token = self.next()?;
            return (token.kind == TokenKind::Ident)
                .then(|| Component::Word(token.text(self.source)));
        }
        let mut magnitude = Some(0_u64);
        let integer = self.scan_number(|digit| {
            magnitude = magnitude.and_then(|n| n.checked_mul(10)?.checked_add(u64::from(digit)));
        });
        if integer && let Some(value) = magnitude {
            Some(Component::Unsigned {
                value,
                width: self.pos - start,
            })
        } else {
            Some(Component::Real(
                &self.source[start as usize..self.pos as usize],
            ))
        }
    }

    /// Lexes a contiguous run of whitespace (spaces and tabs, no newlines).
    fn lex_whitespace(&mut self, start: u32) -> Token {
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' => self.advance(1),
                _ => break,
            }
        }
        self.token(TokenKind::Whitespace, start)
    }

    /// Lexes a newline: `\n`, `\r\n`, or bare `\r`.
    fn lex_newline(&mut self, start: u32) -> Token {
        let b = self.bytes[start as usize];
        if b == b'\r' && self.peek_at(1) == Some(b'\n') {
            self.advance(2);
        } else {
            self.advance(1);
        }
        self.token(TokenKind::Newline, start)
    }

    /// Lexes a Python-style comment: `# ...` to end of line.
    fn lex_python_comment(&mut self, start: u32) -> Token {
        self.advance(1); // skip `#`
        while let Some(b) = self.peek() {
            if b == b'\n' || b == b'\r' {
                break;
            }
            self.advance(1);
        }
        self.token(TokenKind::PythonComment, start)
    }

    /// Lexes a C++ single-line comment: `// ...` to end of line.
    fn lex_cpp_comment(&mut self, start: u32) -> Token {
        self.advance(2); // skip `//`
        while let Some(b) = self.peek() {
            if b == b'\n' || b == b'\r' {
                break;
            }
            self.advance(1);
        }
        self.token(TokenKind::CppComment, start)
    }

    /// Lexes a C-style block comment: `/* ... */`.
    fn lex_block_comment(&mut self, start: u32) -> Token {
        self.advance(2); // skip `/*`
        loop {
            match self.peek() {
                None => break, // unterminated — error recovery
                Some(b'*') if self.peek_at(1) == Some(b'/') => {
                    self.advance(2);
                    break;
                }
                _ => self.advance(1),
            }
        }
        self.token(TokenKind::BlockComment, start)
    }

    #[inline(always)]
    fn starts_number(&self, first: u8) -> bool {
        first.is_ascii_digit()
            || (first == b'.' && self.peek_at(1).is_some_and(|b| b.is_ascii_digit()))
    }

    /// Scan one unsigned number, feeding leading digits to the consumer.
    /// Returns true for an integer spelling. A sign is a separate token.
    #[inline(always)]
    fn scan_number(&mut self, mut digit: impl FnMut(u8)) -> bool {
        while let Some(b @ b'0'..=b'9') = self.peek() {
            digit(b - b'0');
            self.advance(1);
        }
        let mut integer = true;
        if self.eat(b'.').is_some() {
            // A trailing dot with no digits is valid too.
            integer = false;
            self.eat_digits();
        }
        if let Some(b'e' | b'E') = self.peek() {
            integer = false;
            self.advance(1);
            if let Some(b'+' | b'-') = self.peek() {
                self.advance(1);
            }
            self.eat_digits();
        }
        integer
    }

    /// Consumes a run of ASCII digits.
    #[inline(always)]
    fn eat_digits(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.advance(1);
        }
    }

    /// Lexes a single-quoted string (single-line or multi-line).
    fn lex_single_quote_string(&mut self, start: u32) -> Token {
        if self.peek_at(1) == Some(b'\'') && self.peek_at(2) == Some(b'\'') {
            self.lex_multiline_string(start, b'\'', TokenKind::MultilineSingleQuoteString)
        } else {
            self.lex_singleline_string(start, b'\'', TokenKind::SingleQuoteString)
        }
    }

    /// Lexes a double-quoted string (single-line or multi-line).
    fn lex_double_quote_string(&mut self, start: u32) -> Token {
        if self.peek_at(1) == Some(b'"') && self.peek_at(2) == Some(b'"') {
            self.lex_multiline_string(start, b'"', TokenKind::MultilineDoubleQuoteString)
        } else {
            self.lex_singleline_string(start, b'"', TokenKind::DoubleQuoteString)
        }
    }

    /// Lexes a single-line string delimited by `quote`.
    fn lex_singleline_string(&mut self, start: u32, quote: u8, kind: TokenKind) -> Token {
        self.advance(1); // opening quote
        loop {
            match self.peek() {
                None | Some(b'\n') | Some(b'\r') => break, // unterminated
                Some(b'\\') => self.advance_escape(),
                Some(b) if b == quote => {
                    self.advance(1);
                    break;
                }
                _ => self.advance(1),
            }
        }
        self.token(kind, start)
    }

    /// Lexes a multi-line string delimited by triple `quote`.
    fn lex_multiline_string(&mut self, start: u32, quote: u8, kind: TokenKind) -> Token {
        self.advance(3); // opening triple quote
        loop {
            match self.peek() {
                None => break, // unterminated
                Some(b'\\') => self.advance_escape(),
                Some(b)
                    if b == quote
                        && self.peek_at(1) == Some(quote)
                        && self.peek_at(2) == Some(quote) =>
                {
                    self.advance(3);
                    break;
                }
                _ => self.advance(1),
            }
        }
        self.token(kind, start)
    }

    /// Lexes an asset path as one token, since its text is not USDA tokens
    /// (it may hold `//`, `#`, quotes or spaces).
    ///
    /// `@path@` ends at the next `@`. `@@@path@@@` may hold `@` and escapes
    /// `@@@` as `\@@@`; it ends at the first unescaped `@@@`, and one or two
    /// further `@` before that belong to the path. Neither form spans lines.
    ///
    /// Spec: AOUSD Core §16.2.9; OpenUSD's `AssetRef`
    /// (`pxr/usd/sdf/textFileFormatParser.h`).
    fn lex_asset_path(&mut self, start: u32) -> Token {
        let at = |lexer: &Self, n: u32| lexer.peek_at(n) == Some(b'@');
        if at(self, 1) && at(self, 2) {
            self.advance(3);
            loop {
                match self.peek() {
                    None | Some(b'\n' | b'\r') => break, // unterminated
                    Some(b'\\') if at(self, 1) && at(self, 2) && at(self, 3) => self.advance(4),
                    Some(b'@') if at(self, 1) && at(self, 2) => {
                        let mut n = 3;
                        while n < 5 && at(self, n) {
                            n += 1;
                        }
                        self.advance(n);
                        break;
                    }
                    _ => self.advance(1),
                }
            }
        } else {
            self.advance(1);
            loop {
                match self.peek() {
                    None | Some(b'\n' | b'\r') => break, // unterminated
                    Some(b'@') => {
                        self.advance(1);
                        break;
                    }
                    _ => self.advance(1),
                }
            }
        }
        self.token(TokenKind::AssetPath, start)
    }

    /// Lexes an identifier or keyword.
    fn lex_ident(&mut self, start: u32) -> Token {
        let len = identifier_len(&self.source[self.pos as usize..]);
        self.advance(u32::try_from(len).expect("identifier fits the source span"));
        self.token(TokenKind::Ident, start)
    }

    /// Decodes the current UTF-8 character at `self.pos`.
    /// Advances past a backslash and the character it escapes, which may
    /// take several bytes or be missing at the end of the source, where
    /// skipping two bytes ran past it and the token's text could not be
    /// sliced.
    fn advance_escape(&mut self) {
        self.advance(1);
        if (self.pos as usize) < self.bytes.len() {
            let escaped = self.current_char().len_utf8() as u32;
            self.advance(escaped);
        }
    }

    fn current_char(&self) -> char {
        let remaining = &self.source[self.pos as usize..];
        remaining.chars().next().unwrap_or('\0')
    }
}

/// Byte length of the USD identifier at the start, zero if none.
/// The ASCII part of XID is independent of the Unicode tables.
pub(crate) fn identifier_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let Some(&first) = bytes.first() else {
        return 0;
    };
    let mut end = if first.is_ascii() {
        if first != b'_' && !first.is_ascii_alphabetic() {
            return 0;
        }
        1
    } else {
        let c = text.chars().next().expect("nonempty");
        if !crate::usda::ident::is_start(c) {
            return 0;
        }
        c.len_utf8()
    };
    while let Some(&b) = bytes.get(end) {
        if b.is_ascii_alphanumeric() || b == b'_' {
            end += 1;
        } else if b.is_ascii() {
            break;
        } else {
            let c = text[end..].chars().next().expect("character boundary");
            if !crate::usda::ident::is_continue(c) {
                break;
            }
            end += c.len_utf8();
        }
    }
    end
}

impl Iterator for Lexer<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let b = self.peek()?;
        let start = self.pos;

        let tok = match b {
            // Whitespace (spaces/tabs).
            b' ' | b'\t' => self.lex_whitespace(start),

            // Newlines.
            b'\n' | b'\r' => self.lex_newline(start),

            // `#` — could be a comment or the layer header `#usda`.
            // We lex it as a comment; the parser can check if the first
            // comment token is actually the header.
            b'#' => self.lex_python_comment(start),

            // `/` — could be `//` comment, `/*` block comment, or
            // standalone `/` (path separator in PathRef).
            b'/' => match self.peek_at(1) {
                Some(b'/') => self.lex_cpp_comment(start),
                Some(b'*') => self.lex_block_comment(start),
                _ => {
                    self.advance(1);
                    // `/` doesn't have its own token kind in the grammar —
                    // it only appears inside path references which are
                    // parsed at a higher level. Emit as Error for now;
                    // the parser handles path parsing.
                    self.token(TokenKind::Error, start)
                }
            },

            // Strings.
            b'\'' => self.lex_single_quote_string(start),
            b'"' => self.lex_double_quote_string(start),

            // Numbers.
            b @ (b'0'..=b'9' | b'.') if self.starts_number(b) => {
                self.scan_number(|_| {});
                self.token(TokenKind::Number, start)
            }

            // Punctuation.
            b'(' => {
                self.advance(1);
                self.token(TokenKind::LeftParen, start)
            }
            b')' => {
                self.advance(1);
                self.token(TokenKind::RightParen, start)
            }
            b'[' => {
                self.advance(1);
                self.token(TokenKind::LeftBracket, start)
            }
            b']' => {
                self.advance(1);
                self.token(TokenKind::RightBracket, start)
            }
            b'{' => {
                self.advance(1);
                self.token(TokenKind::LeftBrace, start)
            }
            b'}' => {
                self.advance(1);
                self.token(TokenKind::RightBrace, start)
            }
            b'<' => {
                self.advance(1);
                self.token(TokenKind::LeftAngle, start)
            }
            b'>' => {
                self.advance(1);
                self.token(TokenKind::RightAngle, start)
            }
            b'@' => self.lex_asset_path(start),
            b'&' => {
                self.advance(1);
                self.token(TokenKind::Ampersand, start)
            }
            b'*' => {
                self.advance(1);
                self.token(TokenKind::Asterisk, start)
            }
            b':' => {
                self.advance(1);
                self.token(TokenKind::Colon, start)
            }
            b',' => {
                self.advance(1);
                self.token(TokenKind::Comma, start)
            }
            b'.' => {
                self.advance(1);
                self.token(TokenKind::Dot, start)
            }
            b'=' => {
                self.advance(1);
                self.token(TokenKind::Equals, start)
            }
            b'-' => {
                self.advance(1);
                self.token(TokenKind::Minus, start)
            }
            b'+' => {
                self.advance(1);
                self.token(TokenKind::Plus, start)
            }
            b';' => {
                self.advance(1);
                self.token(TokenKind::Semicolon, start)
            }

            // Identifiers (ASCII fast path, then Unicode).
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.lex_ident(start),

            // Non-ASCII: check for Unicode XID_Start.
            _ if b >= 0x80 => {
                let ch = self.current_char();
                if crate::usda::ident::is_start(ch) {
                    self.lex_ident(start)
                } else {
                    // Skip the full character.
                    self.advance(ch.len_utf8() as u32);
                    self.token(TokenKind::Error, start)
                }
            }

            // Unrecognized byte.
            _ => {
                self.advance(1);
                self.token(TokenKind::Error, start)
            }
        };

        Some(tok)
    }
}

// ── Convenience ────────────────────────────────────────────────────────

/// Tokenizes the entire source into a `Vec` of tokens.
///
/// Useful for testing and for parsers that want random access to the
/// token stream.
///
/// # Panics
///
/// If `source` is longer than
/// [`MAX_SOURCE_LEN`](crate::usda::MAX_SOURCE_LEN), as [`Lexer::new`].
pub fn tokenize(source: &str) -> alloc::vec::Vec<Token> {
    Lexer::new(source).collect()
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: tokenize and return `(kind, text)` pairs.
    fn tok(source: &str) -> alloc::vec::Vec<(TokenKind, &str)> {
        tokenize(source)
            .iter()
            .map(|t| (t.kind, t.text(source)))
            .collect()
    }

    /// Helper: tokenize, filter trivia, return `(kind, text)` pairs.
    fn tok_no_trivia(source: &str) -> alloc::vec::Vec<(TokenKind, &str)> {
        tok(source)
            .into_iter()
            .filter(|(k, _)| {
                !matches!(
                    k,
                    TokenKind::Whitespace
                        | TokenKind::Newline
                        | TokenKind::PythonComment
                        | TokenKind::CppComment
                        | TokenKind::BlockComment
                )
            })
            .collect()
    }

    /// Lookahead from the last byte of the longest source the reader
    /// takes stays in range: the lexer looks up to three bytes past its
    /// position (`\\@@@` in an asset path). A short source stands in for
    /// the end of the long one, since peeking past the bytes reads none.
    #[test]
    fn lookahead_at_the_end_of_the_longest_source_does_not_overflow() {
        let last = u32::try_from(crate::usda::MAX_SOURCE_LEN - 1).unwrap();
        let lexer = Lexer::at_offset("", last);
        for n in 0..=3 {
            assert_eq!(lexer.peek_at(n), None);
        }
    }

    /// A backslash ending the source inside a string (a minimized fuzz
    /// input ends `@./FergusC\`) once ended the token a byte past the
    /// source, and slicing its text panicked; an escaped character of
    /// several bytes is skipped whole.
    #[test]
    fn escapes_end_on_character_boundaries() {
        for (source, text) in [
            ("\"a\\", "\"a\\"),
            ("'''a\\", "'''a\\"),
            ("\"\\\u{e9}\"", "\"\\\u{e9}\""),
            ("'''\\\u{1f600}'''", "'''\\\u{1f600}'''"),
        ] {
            let tokens = tok(source);
            assert_eq!(tokens.len(), 1, "{source:?}: {tokens:?}");
            assert_eq!(tokens[0].1, text);
        }
    }

    // ── Whitespace and newlines ─────────────────────────────────────

    #[test]
    fn whitespace_spaces_and_tabs() {
        let tokens = tok("  \t ");
        assert_eq!(tokens, [(TokenKind::Whitespace, "  \t ")]);
    }

    #[test]
    fn newline_lf() {
        let tokens = tok("\n");
        assert_eq!(tokens, [(TokenKind::Newline, "\n")]);
    }

    #[test]
    fn newline_crlf() {
        let tokens = tok("\r\n");
        assert_eq!(tokens, [(TokenKind::Newline, "\r\n")]);
    }

    #[test]
    fn newline_cr() {
        let tokens = tok("\r");
        assert_eq!(tokens, [(TokenKind::Newline, "\r")]);
    }

    #[test]
    fn mixed_whitespace_and_newlines() {
        let tokens = tok("  \n\t");
        assert_eq!(
            tokens,
            [
                (TokenKind::Whitespace, "  "),
                (TokenKind::Newline, "\n"),
                (TokenKind::Whitespace, "\t"),
            ]
        );
    }

    // ── Comments ────────────────────────────────────────────────────

    #[test]
    fn python_comment() {
        let tokens = tok("# hello world\n");
        assert_eq!(
            tokens,
            [
                (TokenKind::PythonComment, "# hello world"),
                (TokenKind::Newline, "\n"),
            ]
        );
    }

    #[test]
    fn cpp_single_line_comment() {
        let tokens = tok("// comment\n");
        assert_eq!(
            tokens,
            [
                (TokenKind::CppComment, "// comment"),
                (TokenKind::Newline, "\n"),
            ]
        );
    }

    #[test]
    fn block_comment() {
        let tokens = tok("/* block */");
        assert_eq!(tokens, [(TokenKind::BlockComment, "/* block */")]);
    }

    #[test]
    fn block_comment_multiline() {
        let tokens = tok("/* line1\nline2 */");
        assert_eq!(tokens, [(TokenKind::BlockComment, "/* line1\nline2 */")]);
    }

    #[test]
    fn block_comment_unterminated() {
        let tokens = tok("/* oops");
        assert_eq!(tokens, [(TokenKind::BlockComment, "/* oops")]);
    }

    // ── Numbers ─────────────────────────────────────────────────────

    #[test]
    fn integer() {
        let tokens = tok_no_trivia("42");
        assert_eq!(tokens, [(TokenKind::Number, "42")]);
    }

    #[test]
    fn float_with_fraction() {
        let tokens = tok_no_trivia("3.14");
        assert_eq!(tokens, [(TokenKind::Number, "3.14")]);
    }

    #[test]
    fn float_dot_leading() {
        let tokens = tok_no_trivia(".5");
        assert_eq!(tokens, [(TokenKind::Number, ".5")]);
    }

    #[test]
    fn float_trailing_dot() {
        let tokens = tok_no_trivia("42.");
        assert_eq!(tokens, [(TokenKind::Number, "42.")]);
    }

    #[test]
    fn float_exponent() {
        let tokens = tok_no_trivia("1e10");
        assert_eq!(tokens, [(TokenKind::Number, "1e10")]);
    }

    #[test]
    fn float_exponent_signed() {
        let tokens = tok_no_trivia("2.5E-3");
        assert_eq!(tokens, [(TokenKind::Number, "2.5E-3")]);
    }

    #[test]
    fn negative_number_is_two_tokens() {
        let tokens = tok_no_trivia("-42");
        assert_eq!(tokens, [(TokenKind::Minus, "-"), (TokenKind::Number, "42")]);
    }

    // ── Strings ─────────────────────────────────────────────────────

    #[test]
    fn double_quote_string() {
        let tokens = tok_no_trivia(r#""hello""#);
        assert_eq!(tokens, [(TokenKind::DoubleQuoteString, r#""hello""#)]);
    }

    #[test]
    fn single_quote_string() {
        let tokens = tok_no_trivia("'world'");
        assert_eq!(tokens, [(TokenKind::SingleQuoteString, "'world'")]);
    }

    #[test]
    fn string_with_escape() {
        let tokens = tok_no_trivia(r#""he\"llo""#);
        assert_eq!(tokens, [(TokenKind::DoubleQuoteString, r#""he\"llo""#)]);
    }

    #[test]
    fn multiline_double_quote_string() {
        let tokens = tok_no_trivia("\"\"\"multi\nline\"\"\"");
        assert_eq!(
            tokens,
            [(
                TokenKind::MultilineDoubleQuoteString,
                "\"\"\"multi\nline\"\"\""
            )]
        );
    }

    #[test]
    fn multiline_single_quote_string() {
        let tokens = tok_no_trivia("'''multi\nline'''");
        assert_eq!(
            tokens,
            [(TokenKind::MultilineSingleQuoteString, "'''multi\nline'''")]
        );
    }

    #[test]
    fn unterminated_string() {
        let tokens = tok_no_trivia("\"oops\n");
        // Unterminated string ends at newline.
        assert_eq!(tokens, [(TokenKind::DoubleQuoteString, "\"oops")]);
    }

    // ── Identifiers ─────────────────────────────────────────────────

    #[test]
    fn simple_ident() {
        let tokens = tok_no_trivia("foo_bar");
        assert_eq!(tokens, [(TokenKind::Ident, "foo_bar")]);
    }

    #[test]
    fn keyword_lexed_as_ident() {
        // Keywords are distinguished from identifiers during parsing.
        let tokens = tok_no_trivia("def over class");
        assert_eq!(
            tokens,
            [
                (TokenKind::Ident, "def"),
                (TokenKind::Ident, "over"),
                (TokenKind::Ident, "class"),
            ]
        );
    }

    #[test]
    fn identifiers_use_xid_tables() {
        // U+0301 (combining acute) is XID_Continue; U+00B2 (superscript two)
        // is alphanumeric but not XID_Continue, so it ends the identifier.
        let tokens = tok_no_trivia("cafe\u{301} x\u{b2}");
        assert_eq!(
            tokens,
            [
                (TokenKind::Ident, "cafe\u{301}"),
                (TokenKind::Ident, "x"),
                (TokenKind::Error, "\u{b2}"),
            ],
            "identifier boundaries"
        );
    }

    #[test]
    fn underscore_ident() {
        let tokens = tok_no_trivia("_private __dunder");
        assert_eq!(
            tokens,
            [
                (TokenKind::Ident, "_private"),
                (TokenKind::Ident, "__dunder"),
            ]
        );
    }

    // ── Punctuation ─────────────────────────────────────────────────

    #[test]
    fn all_punctuation() {
        let tokens = tok_no_trivia("()[]{}< >&*:,.=-+;");
        let kinds: alloc::vec::Vec<_> = tokens.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            [
                TokenKind::LeftParen,
                TokenKind::RightParen,
                TokenKind::LeftBracket,
                TokenKind::RightBracket,
                TokenKind::LeftBrace,
                TokenKind::RightBrace,
                TokenKind::LeftAngle,
                TokenKind::RightAngle,
                TokenKind::Ampersand,
                TokenKind::Asterisk,
                TokenKind::Colon,
                TokenKind::Comma,
                TokenKind::Dot,
                TokenKind::Equals,
                TokenKind::Minus,
                TokenKind::Plus,
                TokenKind::Semicolon,
            ]
        );
    }

    // ── Asset paths ─────────────────────────────────────────────────

    /// Each asset path is one token, as OpenUSD's `AssetRef` rule reads it.
    #[test]
    fn asset_paths() {
        for (source, token) in [
            ("@a.usd@", "@a.usd@"),
            ("@@", "@@"),
            ("@http://host/a b#c\"d'.usd@", "@http://host/a b#c\"d'.usd@"),
            ("@@@cfg@x.ocio@@@", "@@@cfg@x.ocio@@@"),
            (r"@@@a\@@@b@@@", r"@@@a\@@@b@@@"),
            // One or two further `@` before the closing three belong to
            // the path.
            ("@@@a@@@@@ x", "@@@a@@@@@"),
            ("@@@a@@@@ x", "@@@a@@@@"),
        ] {
            assert_eq!(
                tok_no_trivia(source)[0],
                (TokenKind::AssetPath, token),
                "{source}"
            );
        }
        // An asset path does not span lines.
        assert_eq!(tok("@a\nb@")[0], (TokenKind::AssetPath, "@a"));
    }

    // ── Lossless round-trip ─────────────────────────────────────────

    #[test]
    fn lossless_roundtrip() {
        let source = "#usda 1.0\n(\n    subLayers = [\n        @./sub.usd@\n    ]\n)\n\ndef \"Foo\" {\n    int bar = 42\n}\n";
        let tokens = tokenize(source);
        let reconstructed: alloc::string::String = tokens.iter().map(|t| t.text(source)).collect();
        assert_eq!(reconstructed, source);
    }

    // ── Realistic snippets ──────────────────────────────────────────

    #[test]
    fn layer_header() {
        let tokens = tok("#usda 1.0");
        // `#usda 1.0` lexes as: PythonComment "#usda 1.0"
        // (the parser will recognize this special comment as the header)
        assert_eq!(tokens, [(TokenKind::PythonComment, "#usda 1.0")]);
    }

    #[test]
    fn prim_def() {
        let tokens = tok_no_trivia("def Mesh \"myMesh\" { }");
        assert_eq!(
            tokens,
            [
                (TokenKind::Ident, "def"),
                (TokenKind::Ident, "Mesh"),
                (TokenKind::DoubleQuoteString, "\"myMesh\""),
                (TokenKind::LeftBrace, "{"),
                (TokenKind::RightBrace, "}"),
            ]
        );
    }

    #[test]
    fn attribute_with_value() {
        let tokens = tok_no_trivia("float3 extent = (1.0, 2.0, 3.0)");
        assert_eq!(
            tokens,
            [
                (TokenKind::Ident, "float3"),
                (TokenKind::Ident, "extent"),
                (TokenKind::Equals, "="),
                (TokenKind::LeftParen, "("),
                (TokenKind::Number, "1.0"),
                (TokenKind::Comma, ","),
                (TokenKind::Number, "2.0"),
                (TokenKind::Comma, ","),
                (TokenKind::Number, "3.0"),
                (TokenKind::RightParen, ")"),
            ]
        );
    }

    #[test]
    fn reference_metadata() {
        let tokens = tok_no_trivia("references = @./model.usd@</Root>");
        assert_eq!(
            tokens,
            [
                (TokenKind::Ident, "references"),
                (TokenKind::Equals, "="),
                (TokenKind::AssetPath, "@./model.usd@"),
                (TokenKind::LeftAngle, "<"),
                (TokenKind::Error, "/"), // standalone `/`
                (TokenKind::Ident, "Root"),
                (TokenKind::RightAngle, ">"),
            ]
        );
    }

    // ── Error recovery ──────────────────────────────────────────────

    #[test]
    fn error_token_for_unknown_byte() {
        let tokens = tok_no_trivia("\x01");
        assert_eq!(tokens, [(TokenKind::Error, "\x01")]);
    }

    #[test]
    fn continues_after_error() {
        let tokens = tok_no_trivia("\x01 foo");
        assert_eq!(
            tokens,
            [(TokenKind::Error, "\x01"), (TokenKind::Ident, "foo")]
        );
    }
}

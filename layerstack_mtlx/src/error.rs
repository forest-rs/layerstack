// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Error and diagnostic types for `MaterialX` parsing and USD translation.

use alloc::string::String;
use core::fmt;

/// Categorizes why parsing or translating a `MaterialX` document failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MtlxErrorKind {
    /// XML syntax error reported by the XML parser.
    Xml,
    /// Document root element is missing or is not `<materialx>`.
    InvalidRoot,
    /// Input exceeded an explicit resource limit (`MtlxOptions` byte, depth,
    /// element, or array-length cap).
    LimitExceeded,
    /// An element or port name is missing or invalid.
    InvalidIdentifier,
    /// A literal attribute value does not match its declared `MaterialX` type.
    InvalidValue,
    /// An attribute or port declares an unsupported or unknown `MaterialX` type
    /// in strict mode.
    UnknownType,
    /// A `nodename`, `nodegraph`, `interfacename`, or `output` connection
    /// references a target that cannot be resolved.
    InvalidConnection,
    /// Two sibling elements in the same scope share a name.
    DuplicateName,
    /// A `<nodedef>` inheritance chain or `<xi:include>` graph contains a cycle.
    CyclicReference,
    /// Input bytes are not valid UTF-8 or request an unsupported construct.
    Unsupported,
}

/// An error returned while parsing a `.mtlx` document or lowering it to a
/// [`layerstack::Layer`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MtlxError {
    /// High-level error category.
    pub kind: MtlxErrorKind,
    /// Human-readable description of what went wrong.
    pub message: String,
    /// Optional 1-based line number in the XML source.
    pub line: Option<u32>,
    /// Optional 1-based column number in the XML source.
    pub column: Option<u32>,
    /// Optional element or port context (for example, `SR_paint.base_color`).
    pub element: Option<String>,
}

impl MtlxError {
    /// Creates a new error with the given kind and message.
    #[must_use]
    pub fn new(kind: MtlxErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
            element: None,
        }
    }

    /// Attaches 1-based line and column coordinates to this error.
    #[must_use]
    pub const fn at_position(mut self, line: u32, column: u32) -> Self {
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    /// Attaches an element or port name for diagnostic context.
    #[must_use]
    pub fn at_element(mut self, element: impl Into<String>) -> Self {
        self.element = Some(element.into());
        self
    }
}

impl fmt::Display for MtlxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let (Some(line), Some(column)) = (self.line, self.column) {
            write!(f, "mtlx:{line}:{column}: ")?;
        } else {
            write!(f, "mtlx: ")?;
        }
        if let Some(element) = &self.element {
            write!(f, "`{element}`: ")?;
        }
        f.write_str(&self.message)
    }
}

impl core::error::Error for MtlxError {}

/// Severity level of a non-fatal translation diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DiagnosticSeverity {
    /// Informational note (for example, an unresolved external include recorded
    /// in [`crate::ExternalDependencies`]).
    Note,
    /// Potential interoperability issue that did not prevent translation.
    Warning,
}

/// A non-fatal diagnostic emitted while parsing or translating a `.mtlx` file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MtlxDiagnostic {
    /// Diagnostic severity.
    pub severity: DiagnosticSeverity,
    /// Optional element or port context.
    pub element: Option<String>,
    /// Human-readable diagnostic message.
    pub message: String,
}

impl MtlxDiagnostic {
    /// Creates a warning diagnostic.
    #[must_use]
    pub fn warning(element: Option<String>, message: impl Into<String>) -> Self {
        Self {
            severity: DiagnosticSeverity::Warning,
            element,
            message: message.into(),
        }
    }

    /// Creates a note diagnostic.
    #[must_use]
    pub fn note(element: Option<String>, message: impl Into<String>) -> Self {
        Self {
            severity: DiagnosticSeverity::Note,
            element,
            message: message.into(),
        }
    }
}

impl fmt::Display for MtlxDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.severity {
            DiagnosticSeverity::Note => "note",
            DiagnosticSeverity::Warning => "warning",
        };
        if let Some(element) = &self.element {
            write!(f, "{level}: `{element}`: {}", self.message)
        } else {
            write!(f, "{level}: {}", self.message)
        }
    }
}

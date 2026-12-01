// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Parse diagnostics for error reporting and recovery.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

use crate::usda::Span;
use crate::usda::metadata::MetadataRejection;

/// Severity of a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// A fatal error. When parsing, the resulting AST may be incomplete;
    /// when emitting, the emitted layer does not represent authored content
    /// (for example unsupported relocates), so composition results will differ
    /// from the source's intent.
    Error,
    /// A non-fatal warning.
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
        })
    }
}

/// A diagnostic message with source location.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    /// The source span this diagnostic refers to.
    pub span: Span,
    /// Human-readable message.
    pub message: String,
    /// Severity level.
    pub severity: Severity,
    /// The metadata statement refused, for a diagnostic that refuses one:
    /// the field, its type and why, without parsing the message.
    pub metadata: Option<Box<MetadataRejection>>,
}

/// Writes `severity at bytes start..end: message`.
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}: {}", self.severity, self.span, self.message)
    }
}

impl Diagnostic {
    /// Creates a new error diagnostic.
    pub fn error(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            severity: Severity::Error,
            metadata: None,
        }
    }

    /// Creates a new warning diagnostic.
    pub fn warning(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            severity: Severity::Warning,
            metadata: None,
        }
    }

    /// The diagnostic, naming the metadata statement it refuses.
    #[must_use]
    pub fn with_metadata(mut self, rejection: MetadataRejection) -> Self {
        self.metadata = Some(Box::new(rejection));
        self
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Errors from writing a USDC file.

use alloc::string::String;
use core::fmt;

use crate::usda::save::LayerSaveError;
use crate::usda::writer::WriteError;

use super::document::FieldType;
use crate::usdc::value_type::SpecForm;

/// Why a crate file could not be written.
///
/// Every check runs before any output is produced, so an error never leaves a
/// partial file behind.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UsdcWriteError {
    /// A path is relative, or outside the absolute path grammar the writer
    /// parses: `SdfPath`'s, without the `-` it allows in a variant set name
    /// or the blanks it allows around a variant selection's braces and `=`.
    InvalidPath {
        /// The rejected path text.
        path: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A spec's form does not fit its path: the pseudo-root must be `/`,
    /// prims need a prim path, variant sets a variant set path (`/P{v=}`),
    /// variants a variant path (`/P{v=x}`), attributes and relationships a
    /// property path.
    SpecPathMismatch {
        /// The spec path.
        path: String,
        /// The spec form.
        form: SpecForm,
    },
    /// A spec form the writer does not produce (connection, relationship
    /// target, mapper and expression specs; OpenUSD derives
    /// connection and target specs from `connectionPaths` / `targetPaths`
    /// instead of storing them).
    UnsupportedSpecForm {
        /// The spec path.
        path: String,
        /// The spec form.
        form: SpecForm,
    },
    /// A sparse edit has an unsupported descriptor or mismatched literal.
    InvalidArrayEdit {
        /// Owning spec path.
        path: String,
        /// Owning field.
        field: String,
    },
    /// Two specs share a path.
    DuplicateSpec {
        /// The repeated path.
        path: String,
    },
    /// There is no pseudo-root spec at `/`.
    MissingPseudoRoot,
    /// A spec's owner has no spec: the prim or variant (or, for a root
    /// prim, the pseudo-root) of a prim, variant set or property, or the
    /// variant set of a variant.
    MissingParent {
        /// The orphaned spec's path.
        path: String,
    },
    /// A spec has two fields with the same name.
    DuplicateField {
        /// The spec path.
        path: String,
        /// The repeated field name.
        field: String,
    },
    /// A field name is empty.
    InvalidFieldName {
        /// The spec path.
        path: String,
    },
    /// A field name, string, token, asset path or dictionary key contains
    /// NUL. The token table is NUL-delimited and OpenUSD strings end at
    /// NUL, so such text cannot be stored.
    NulInText {
        /// The spec path.
        path: String,
        /// The field holding the text.
        field: String,
    },
    /// A dictionary has two entries with the same key.
    DuplicateDictionaryKey {
        /// The spec path.
        path: String,
        /// The field holding the dictionary.
        field: String,
        /// The repeated key.
        key: String,
    },
    /// A list op is not one OpenUSD can hold: an explicit list combined
    /// with prepended, appended or deleted items, or an item repeated within
    /// one list.
    InvalidListOp {
        /// The spec path.
        path: String,
        /// The field holding the list op.
        field: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// Time samples whose times are not finite and strictly increasing.
    InvalidTimeSamples {
        /// The spec path.
        path: String,
        /// The field holding the samples.
        field: String,
    },
    /// The authored document is invalid; the USDA writer rejects it too.
    Document(WriteError),
    /// The authored layer cannot be saved; its USDA save fails the same way.
    Save(LayerSaveError),
    /// A field the crate stores as a type this writer does not encode: an
    /// attribute's `displayUnit`, which OpenUSD holds as a `TfEnum` of its
    /// units (`SdfGetUnitFromName`, `pxr/usd/sdf/types.cpp`), and a
    /// relationship's legacy `default`, an `SdfPath`, which no crate value
    /// type holds: OpenUSD 26.11's own writer posts that it attempted to
    /// pack an unsupported type, writes an invalid value in its place and
    /// then fails to read it back (`CrateFile::_PackValue`,
    /// `_UnpackValue`, `pxr/usd/sdf/crateFile.cpp`).
    UnencodedField {
        /// Path of the owning spec.
        path: String,
        /// The field.
        key: String,
    },
    /// A document's metadata value does not have the field's registered
    /// type (a `float` or integer for a `double` field, for example).
    MetadataType {
        /// Path of the owning spec.
        path: String,
        /// The metadata key.
        key: String,
        /// The registered type.
        expected: FieldType,
    },
    /// The layer exceeds a limit of the format: more than `u32::MAX - 1`
    /// tokens, strings, paths, fields or field set entries, or a file larger
    /// than the 48-bit offsets of value representations can address.
    TooLarge,
}

impl fmt::Display for UsdcWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArrayEdit { path, field } => write!(
                f,
                "{path}#{field}: invalid array edit descriptor or literal"
            ),
            Self::InvalidPath { path, reason } => {
                write!(f, "`{}` is not a valid path: {reason}", path.escape_debug())
            }
            Self::SpecPathMismatch { path, form } => {
                write!(
                    f,
                    "{path}: {} spec cannot have this path",
                    form.article_name()
                )
            }
            Self::UnsupportedSpecForm { path, form } => {
                write!(f, "{path}: {} specs are not written", form.name())
            }
            Self::DuplicateSpec { path } => write!(f, "{path}: duplicate spec"),
            Self::MissingPseudoRoot => write!(f, "no pseudo-root spec at /"),
            Self::MissingParent { path } => write!(f, "{path}: parent has no spec"),
            Self::DuplicateField { path, field } => {
                write!(
                    f,
                    "{path}: the field `{}` is repeated",
                    field.escape_debug()
                )
            }
            Self::InvalidFieldName { path } => write!(f, "{path}: empty field name"),
            Self::NulInText { path, field } => write!(f, "{path}: {field} contains NUL"),
            Self::DuplicateDictionaryKey { path, field, key } => {
                write!(
                    f,
                    "{path}: {field} repeats the dictionary key `{}`",
                    key.escape_debug()
                )
            }
            Self::InvalidListOp {
                path,
                field,
                reason,
            } => write!(f, "{path}: {field}: {reason}"),
            Self::InvalidTimeSamples { path, field } => {
                write!(f, "{path}: {field}: times are not finite and increasing")
            }
            Self::Document(e) => write!(f, "{e}"),
            Self::Save(e) => write!(f, "{e}"),
            Self::UnencodedField { path, key } => {
                write!(f, "{path}: the crate writer does not encode `{key}`")
            }
            Self::MetadataType {
                path,
                key,
                expected,
            } => write!(f, "{path}: `{key}` needs {} value", expected.article_name()),
            Self::TooLarge => write!(f, "layer exceeds the crate format's limits"),
        }
    }
}

impl core::error::Error for UsdcWriteError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Document(e) => Some(e),
            Self::Save(e) => Some(e),
            _ => None,
        }
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::string::String;
use core::fmt;

#[allow(unused_imports, reason = "referenced by doc links")]
use super::{Document, Prim};

// ── Errors ──────────────────────────────────────────────────────────────

/// Why a [`Document`] could not be written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteError {
    /// USDA would regenerate an `AutoEase` tangent and change its stored data.
    StaleAutoEaseTangent {
        /// Attribute path.
        path: String,
    },
    /// Payloads cannot carry reference custom data.
    PayloadCustomData {
        /// Path of the owning prim.
        path: String,
    },
    /// Knot metadata has duplicate/orphan times or was not converted to writer values.
    InvalidSplineCustomData {
        /// Attribute path.
        path: String,
    },
    /// A prim name, property name, type name or metadata key is not a valid
    /// identifier (§7.3.3).
    InvalidName {
        /// Path of the offending object.
        path: String,
        /// The rejected name.
        name: String,
    },
    /// Two siblings (prims, attributes or metadata keys on one owner) share
    /// a name.
    Duplicate {
        /// Path of the second occurrence (metadata keys appended after `#`).
        path: String,
    },
    /// An attribute's type name is not a USD attribute value type (this
    /// includes `dictionary`, which is only valid for metadata).
    UnknownType {
        /// Attribute path.
        path: String,
        /// The rejected type name.
        type_name: String,
    },
    /// An attribute's value does not have the element type, arity or
    /// array-ness its declared type requires.
    TypeMismatch {
        /// Attribute path.
        path: String,
        /// The declared type name.
        type_name: String,
    },
    /// An asset path is empty where one is required, or holds a control
    /// character (a line break, NUL, DEL or a C1 control), which OpenUSD's
    /// `SdfAssetPath` refuses to read.
    InvalidAssetPath {
        /// Path of the owning object.
        path: String,
        /// The rejected asset path.
        asset_path: String,
    },
    /// A string, token or dictionary key contains NUL, which USD text
    /// cannot represent.
    NulInString {
        /// Path of the owning object.
        path: String,
    },
    /// A relationship target or connection is not an absolute path of
    /// identifiers (`/A/B` or `/A/B.ns:prop`).
    InvalidTargetPath {
        /// Path of the owning property.
        path: String,
        /// The rejected target.
        target: String,
    },
    /// A list-op metadata value, connection list or target list is empty,
    /// mixes an explicit list with edits, or appears where USDA has no
    /// list-op syntax (layer metadata); or an arc list
    /// repeats an item within one operation.
    InvalidListOp {
        /// Path of the owning object, with the metadata key after `#`.
        path: String,
    },
    /// A dictionary entry holds a list op, which a crate file stores but
    /// USDA text cannot: OpenUSD writes the list op's `TfStringify` text
    /// after an empty type name (` a = SdfIntListOp(Prepended Items: [1])`,
    /// `Sdf_FileIOUtility::_WriteDictionary`), which its own text parser
    /// refuses. Only the text writer refuses it.
    DictionaryListOp {
        /// Path of the owning object, with the field after `#`
        /// (`/P#customData`).
        path: String,
        /// The entry's key path in the field's dictionary, nested keys
        /// joined by `/` (`d/x`).
        key: String,
    },
    /// A value block (`None`) appears outside an attribute default.
    MisplacedBlock {
        /// Path of the owning object, with the metadata key after `#`.
        path: String,
    },
    /// A metadata key USDA spells with dedicated syntax: composition arcs,
    /// sublayers and relocates, which are written from their own members
    /// ([`Prim::references`], [`Document::sublayers`],
    /// [`Document::relocates`], ...) as are the variant fields
    /// ([`Prim::variant_selections`] and [`Prim::variant_set_names`]), and
    /// what this writer does not produce: a bare-spelled `permission`,
    /// `symmetryFunction` or `displayUnit` whose value that spelling cannot
    /// hold, and a substitution map that is not a dictionary of strings.
    /// A quoted `key = value` statement would not parse.
    ReservedMetadata {
        /// Path of the owning object.
        path: String,
        /// The metadata key.
        key: String,
    },
    /// The `comment` metadata is not a string or token.
    CommentNotText {
        /// Path of the owning object.
        path: String,
    },
    /// An attribute's sample times are not finite and strictly increasing.
    InvalidTimeSamples {
        /// Attribute path.
        path: String,
    },
    /// A spline has a knot whose own curve type differs from the spline's,
    /// which USDA cannot write (USDC can). OpenUSD evaluates every segment
    /// with the spline's curve type.
    KnotCurveType {
        /// Attribute path.
        path: String,
    },
    /// An arc's prim path is not an absolute prim path of identifiers.
    InvalidArcPath {
        /// Path of the prim that authors the arc.
        path: String,
        /// The rejected prim path.
        target: String,
    },
    /// A layer offset is not finite.
    InvalidLayerOffset {
        /// Path of the owning object (`/` for a sublayer).
        path: String,
    },
    /// A variant set has no variants, which USDA cannot write.
    EmptyVariantSet {
        /// Variant set path (`/P{v=}`).
        path: String,
    },
    /// A variant's prim spec is not an untyped `over`, which a variant
    /// cannot hold.
    InvalidVariant {
        /// Variant path (`/P{v=x}`).
        path: String,
    },
    /// An empty explicit `variantSets` list, which USDA has no spelling
    /// for: OpenUSD's text parser takes only a name or a non-empty list
    /// there, and OpenUSD's own writer leaves the value out. The crate
    /// format holds it.
    EmptyExplicitVariantSets {
        /// Path of the prim or variant (`/P`, `/P{v=x}`).
        path: String,
    },
    /// The sink of [`Document::write_usda_to`] refused text after the
    /// document validated, and holds an incomplete prefix of it. The sink
    /// keeps its own error.
    Sink,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName { path, name } => write!(
                f,
                "{path}: `{}` is not a valid identifier",
                name.escape_debug()
            ),
            Self::Duplicate { path } => write!(f, "{path}: duplicate name"),
            Self::UnknownType { path, type_name } => {
                write!(f, "{path}: `{type_name}` is not a USD attribute value type")
            }
            Self::TypeMismatch { path, type_name } => {
                write!(
                    f,
                    "{path}: the value is not a `{type_name}`, the declared type"
                )
            }
            Self::InvalidAssetPath {
                path,
                asset_path: asset,
            } => {
                write!(
                    f,
                    "{path}: the asset path `{}` has no USDA quoting",
                    asset.escape_debug()
                )
            }
            Self::NulInString { path } => write!(f, "{path}: string contains NUL"),
            Self::InvalidTargetPath { path, target } => {
                write!(
                    f,
                    "{path}: `{}` is not a valid target path",
                    target.escape_debug()
                )
            }
            Self::InvalidListOp { path } => write!(f, "{path}: invalid list op"),
            Self::DictionaryListOp { path, key } => write!(
                f,
                "{path}: dictionary entry `{key}` holds a list op, which USDA text cannot hold"
            ),
            Self::MisplacedBlock { path } => {
                write!(f, "{path}: a value block is only an attribute default")
            }
            Self::ReservedMetadata { path, key } => {
                write!(
                    f,
                    "{path}: `{key}` needs USDA syntax this writer does not produce"
                )
            }
            Self::CommentNotText { path } => write!(f, "{path}: comment is not text"),
            Self::InvalidTimeSamples { path } => {
                write!(f, "{path}: sample times are not finite and increasing")
            }
            Self::KnotCurveType { path } => {
                write!(f, "{path}: a spline knot's own curve type has no USDA form")
            }
            Self::InvalidArcPath { path, target } => {
                write!(
                    f,
                    "{path}: the arc path `{}` is not an absolute prim path",
                    target.escape_debug()
                )
            }
            Self::StaleAutoEaseTangent { path } => write!(
                f,
                "{path}: USDA would regenerate an authored AutoEase tangent"
            ),
            Self::PayloadCustomData { path } => {
                write!(f, "{path}: payloads cannot carry custom data")
            }
            Self::InvalidSplineCustomData { path } => {
                write!(f, "{path}: invalid or unconverted spline knot metadata")
            }
            Self::InvalidLayerOffset { path } => write!(f, "{path}: layer offset is not finite"),
            Self::EmptyVariantSet { path } => write!(f, "{path}: variant set has no variants"),
            Self::InvalidVariant { path } => {
                write!(f, "{path}: a variant's prim spec is not an untyped over")
            }
            Self::EmptyExplicitVariantSets { path } => {
                write!(f, "{path}: USDA cannot write an empty explicit variantSets")
            }
            Self::Sink => f.write_str("the text sink refused the written text"),
        }
    }
}

impl core::error::Error for WriteError {}

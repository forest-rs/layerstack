// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Document model: layers, prim specs, and composition arcs.
//!
//! Spec: AOUSD Core §6–§7 (scene description data model and opinions), plus §10
//! for arc-related fields (variants/references).

use crate::sort;
use crate::sorted::SortedSet;
use alloc::{boxed::Box, string::String, sync::Arc, vec::Vec};
use core::{
    fmt,
    hash::{Hash, Hasher},
};

use hashbrown::HashMap;

use crate::{
    array_edit::ArrayEdit,
    interner::TokenId,
    interner::TokenInterner,
    listop::{ListOp, SparseListOp},
    path::{
        Path, PathError, PathId, PathInterner, PropertyPath, PropertyPathError, TargetPath,
        TargetPathError,
    },
    prim_index::OpinionValue,
    property::{PropertyEntry, PropertySpec, PropertyType},
    spec_path::{SpecPath, SpecPathError, VariantSelectionSite},
};

use crate::entries;

mod store;
#[cfg(test)]
mod tests;
mod variants;

pub use store::*;
pub use variants::*;

/// Identifies a layer by stable ID.
///
/// IDs are split in two ranges. Below [`LayerId::FIRST_DERIVED`] are the
/// IDs hosts and stores hand out themselves, such as those of anonymous and
/// session layers. From it up are the IDs a loader derives from the
/// identifiers of the layers it reads: `layerstack_io` gives a layer it
/// names by identifier a fixed hash of that identifier, so the same
/// identifier gets the same ID in every open, on any number of threads, on
/// every platform and in every process. A host allocating its own IDs
/// should keep them below `FIRST_DERIVED`; a loader steps past any ID
/// already in use rather than reuse it, but a layer it reads may then get
/// another ID than it gets in an open without the host's layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub u64);

impl LayerId {
    /// The first ID of the range loaders derive from layer identifiers
    /// (2^63); every ID below it is free for hosts and stores to hand out.
    pub const FIRST_DERIVED: Self = Self(1 << 63);

    /// The layer of a reference or payload whose asset path could not be
    /// resolved (see [`Reference::unresolved`]).
    ///
    /// No layer store holds a layer with this ID: such an arc targets no
    /// layer stack, contributes nothing, and composition reports it as
    /// [`CompositionError::UnresolvedAsset`]. Importers use it so that a
    /// failed resolution keeps the arc instead of dropping it or retargeting
    /// it at another layer.
    ///
    /// [`CompositionError::UnresolvedAsset`]: crate::CompositionError::UnresolvedAsset
    pub const UNRESOLVED: Self = Self(u64::MAX);
}

/// Prim specifier: determines how a prim spec contributes to composition.
///
/// Spec: AOUSD Core §7.6 (specifier field), §12.2.1 (specifier resolution).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Specifier {
    /// Concretely defining (`def`). The prim is fully defined.
    Def,
    /// Non-defining (`over`). Provides opinions without defining a new prim.
    Over,
    /// Abstractly defining (`class`). Defines a prim template not meant for
    /// direct use.
    Class,
}

/// A plain value that can be resolved by the kernel.
///
/// Covers scalar types (§6.2) and dimensioned types (§6.3): vectors,
/// matrices, and quaternions.
///
/// Spec: AOUSD Core §6.2–§6.3 (scene description data types), §16.3.10
/// (value type encoding).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Value {
    /// Blocks weaker time samples, splines and clips while allowing weaker
    /// defaults. OpenUSD `SdfAnimationBlock`, `UsdAttribute::BlockAnimation`.
    AnimationBlock,
    /// No value.
    Null,
    /// A boolean (`bool`). Spec: §6.2.
    Bool(bool),
    /// An unsigned 8-bit integer (`uchar`). Spec: §6.2.
    UChar(u8),
    /// A signed 32-bit integer (`int`). Spec: §6.2.
    Int(i32),
    /// An unsigned 32-bit integer (`uint`). Spec: §6.2.
    UInt(u32),
    /// A signed 64-bit integer (`int64`). Spec: §6.2.
    Int64(i64),
    /// An unsigned 64-bit integer (`uint64`). Spec: §6.2.
    UInt64(u64),
    /// An IEEE 754 half-precision float (`half`), stored as raw bits.
    ///
    /// Spec: §6.2, §16.3.10.8 (IEEE 754-2008).
    Half(u16),
    /// A 32-bit float (`float`). Spec: §6.2.
    Float(f32),
    /// A 64-bit float (`double`). Spec: §6.2.
    Double(f64),
    /// A UTF-8 string (`string`). Spec: §6.2.
    String(Arc<str>),
    /// A token (interned string, `token`). Spec: §6.2.
    Token(TokenId),
    /// An asset path, distinct from a plain string.
    ///
    /// Asset paths undergo variable substitution and resolution (§9).
    /// They are used for layer references, texture paths, and other
    /// external resource identifiers.
    ///
    /// Spec: §6.2 (asset type), §9 (asset resolution).
    Asset(Arc<str>),
    /// A path expression (`pathExpression`), as its text.
    ///
    /// OpenUSD's `SdfPathExpression` (used for example by
    /// `CollectionAPI`'s `membershipExpression`) is not evaluated here.
    /// Composition anchors each opinion's relative patterns at the prim that
    /// authors it and maps its paths into the stage namespace, and a `%_`
    /// splices in the next weaker opinion's expression; the resolved text is
    /// written as `SdfPathExpression::GetText` writes it.
    ///
    /// Spec: AOUSD Core §16.3.10.14 (crate encoding); the type itself is an
    /// OpenUSD extension (`pxr/usd/sdf/pathExpression.h`).
    PathExpression(Arc<str>),
    /// A value OpenUSD keeps as the text its USDA parser recorded, an
    /// `SdfUnregisteredValue` holding a string: a metadata value no schema
    /// registers and inference gives no type (a bare identifier, `foo`),
    /// or the value of an attribute whose type name no type registers. It
    /// is written back as that text.
    ///
    /// OpenUSD: `SdfUnregisteredValue`, `Sdf_ParserValueContext`'s recorded
    /// string (`pxr/usd/sdf/parserValueContext.cpp`).
    Unregistered(Arc<str>),
    /// An `SdfPath` value as the text it was authored with: the legacy
    /// default of a relationship (`rel r.default = </A>`), which OpenUSD's
    /// parser keeps without anchoring a relative path. It holds text, not
    /// a parsed [`crate::Path`], since a relative path has no prim to
    /// anchor to here.
    ///
    /// OpenUSD: `SdfFieldKeys->Default` holding an `SdfPath`
    /// (`TextParserAction<PathRef>`, `pxr/usd/sdf/textFileFormatParser.cpp`).
    PathText(Arc<str>),
    /// A time code value (`timecode`), semantically a time in frames.
    ///
    /// Spec: §6.2.
    TimeCode(f64),
    /// A length of time in time codes (`duration`, `GfDuration`).
    ///
    /// Held as a plain number. Value resolution reads it through a layer
    /// offset's scale but not its offset, as OpenUSD 26.11 does
    /// (`SdfLayerOffset::operator*(GfDuration)`,
    /// `Usd_ApplyLayerOffsetToValue` in `pxr/usd/usd/valueUtils.h`), and a
    /// value clip scales it by its time mapping's slope. Values carry no
    /// arithmetic, so nothing relates it to [`Value::TimeCode`] the way
    /// `GfTimeCode - GfTimeCode` gives a `GfDuration` (`pxr/base/gf/timeCode.h`).
    ///
    /// Spec: AOUSD Core §12.3.2.1 (layer offsets). §6.2 lists no duration
    /// type; this is an OpenUSD
    /// extension (`pxr/base/gf/duration.h`, `SdfValueTypeNames->Duration`).
    Duration(f64),

    // ── Vectors (§6.3) ─────────────────────────────────────────────────
    //
    // Row vectors that pre-multiply matrices. Stored inline.
    /// 2-component `f64` vector (`double2`). Spec: §6.3.
    Vec2d([f64; 2]),
    /// 3-component `f64` vector (`double3`). Spec: §6.3.
    Vec3d([f64; 3]),
    /// 4-component `f64` vector (`double4`). Spec: §6.3.
    Vec4d([f64; 4]),
    /// 2-component `f32` vector (`float2`). Spec: §6.3.
    Vec2f([f32; 2]),
    /// 3-component `f32` vector (`float3`). Spec: §6.3.
    Vec3f([f32; 3]),
    /// 4-component `f32` vector (`float4`). Spec: §6.3.
    Vec4f([f32; 4]),
    /// 2-component half vector (`half2`), stored as raw bits. Spec: §6.3.
    Vec2h([u16; 2]),
    /// 3-component half vector (`half3`), stored as raw bits. Spec: §6.3.
    Vec3h([u16; 3]),
    /// 4-component half vector (`half4`), stored as raw bits. Spec: §6.3.
    Vec4h([u16; 4]),
    /// 2-component `i32` vector (`int2`). Spec: §6.3.
    Vec2i([i32; 2]),
    /// 3-component `i32` vector (`int3`). Spec: §6.3.
    Vec3i([i32; 3]),
    /// 4-component `i32` vector (`int4`). Spec: §6.3.
    Vec4i([i32; 4]),

    // ── Matrices (§6.3) ────────────────────────────────────────────────
    //
    // Row-major, `f64` only. Translations live in the last row.
    // Boxed to avoid bloating the enum (matrix4d = 128 bytes).
    /// 2×2 `f64` matrix (`matrix2d`), row-major. Spec: §6.3.
    Matrix2d(Box<[f64; 4]>),
    /// 3×3 `f64` matrix (`matrix3d`), row-major. Spec: §6.3.
    Matrix3d(Box<[f64; 9]>),
    /// 4×4 `f64` matrix (`matrix4d`), row-major. Spec: §6.3.
    Matrix4d(Box<[f64; 16]>),

    // ── Quaternions (§6.3) ─────────────────────────────────────────────
    //
    // Storage order is (imaginary, real) = (i, j, k, r).
    // Display order per §16.3.10.22 is (r, i, j, k).
    /// `f64` quaternion (`quatd`), stored as `[i, j, k, r]`. Spec: §6.3.
    Quatd([f64; 4]),
    /// `f32` quaternion (`quatf`), stored as `[i, j, k, r]`. Spec: §6.3.
    Quatf([f32; 4]),
    /// Half quaternion (`quath`), stored as `[i, j, k, r]` in raw bits. Spec: §6.3.
    Quath([u16; 4]),

    /// Opaque bytes tagged with a type name.
    Opaque {
        /// The (interned) type name for these bytes.
        type_name: TokenId,
        /// The opaque payload.
        bytes: Arc<[u8]>,
    },
    /// Value block sentinel — suppresses weaker opinions.
    ///
    /// When encountered during value resolution, all weaker opinions are
    /// skipped and the fallback value is returned instead.
    ///
    /// Spec: AOUSD Core §12.3 (value blocking), §16.3.10.16 (`ValueBlock` type).
    Blocked,
    /// An ordered sequence of values (tuples and arrays).
    ///
    /// Stores fixed-size tuples (e.g. `(1.0, 2.0, 3.0)` from a `float3`
    /// attribute) and arrays no native buffer holds: heterogeneous ones and
    /// arrays of asset paths or path expressions. Readers hold numeric,
    /// token and string arrays as [`Self::TypedArray`]; [`Self::array`]
    /// packs elements into one. Type semantics are carried externally by
    /// the attribute's type name, not by the value itself.
    ///
    /// Spec: AOUSD Core §6.2 (scene description data types).
    Array(Vec<Self>),
    /// Shared homogeneous numeric, token or string array, with native
    /// element storage.
    ///
    /// Cloning shares the buffer; mutation uses copy-on-write. USD aliases
    /// remain on the property type. See [`crate::TypedArray`].
    TypedArray(crate::TypedArray),
    /// A dictionary of string-keyed entries, maintaining insertion order.
    ///
    /// An entry holds what a metadata field holds ([`FieldValue`]): almost
    /// always a plain value ([`FieldValue::Value`], read with
    /// [`FieldValue::as_value`]), but OpenUSD's `VtDictionary` holds any
    /// value, and its crate files store and read entries holding list ops
    /// (`CrateFile::_PackValue`, `pxr/usd/sdf/crateFile.cpp`), so an entry
    /// may hold one of [`FieldValue`]'s list ops.
    ///
    /// Dictionary-valued fields use combining semantics during value
    /// resolution: dictionaries from multiple opinions are recursively
    /// merged rather than using strongest-wins. A list-op entry is a leaf,
    /// which the stronger opinion's entry replaces whole, as
    /// `VtDictionaryOverRecursive` does.
    ///
    /// Spec: AOUSD Core §6.2 (dictionary type), §6.6.2.1 (dictionary
    /// combining), §12.2.5 (dictionary-valued metadata combining).
    Dictionary(Vec<(Arc<str>, FieldValue)>),
    /// A sparse array edit composed over a weaker array opinion.
    ///
    /// Resolved attribute values never expose this directly; it exists in
    /// authored scene description and during composition.
    ArrayEdit(ArrayEdit),
    /// A shared sparse edit retaining its actual array value type.
    ///
    /// Unlike an attribute declaration, this tag survives literal-free
    /// programs and inconsistent source declarations. See [`crate::TypedArrayEdit`].
    TypedArrayEdit(Arc<crate::TypedArrayEdit>),
    /// An authored value an adapter decodes on its first read (see
    /// [`crate::DeferredValue`]).
    ///
    /// Read it with [`Self::try_materialize`] or [`Self::materialized`]:
    /// the decoded value is what an eager read produces. Value resolution
    /// reads through it, so composed queries never return it unless it
    /// failed to decode, and the checked queries
    /// ([`crate::Attribute::try_get`]) report that failure.
    Deferred(crate::DeferredValue),
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        if matches!(self, Self::Deferred(_)) || matches!(other, Self::Deferred(_)) {
            // A value that fails to decode equals nothing, as a failed
            // retained array does.
            return match (self.try_materialize(), other.try_materialize()) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
        }
        if matches!(self, Self::Array(_) | Self::TypedArray(_))
            && matches!(other, Self::Array(_) | Self::TypedArray(_))
            && let (Some(a), Some(b)) = (self.array_ref(), other.array_ref())
        {
            // No elements carry a logical kind in content equality. Storage
            // kind still matters for typed reads, writing and authored guards.
            if a.is_empty() && b.is_empty() {
                return true;
            }
            if let (Some(a), Some(b)) = (a.typed(), b.typed()) {
                return a == b;
            }
            return a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| *a == *b);
        }
        match (self, other) {
            (Self::Null, Self::Null)
            | (Self::Blocked, Self::Blocked)
            | (Self::AnimationBlock, Self::AnimationBlock) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::UChar(a), Self::UChar(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::UInt(a), Self::UInt(b)) => a == b,
            (Self::Int64(a), Self::Int64(b)) => a == b,
            (Self::UInt64(a), Self::UInt64(b)) => a == b,
            (Self::Half(a), Self::Half(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Double(a), Self::Double(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Token(a), Self::Token(b)) => a == b,
            (Self::Asset(a), Self::Asset(b)) => a == b,
            (Self::PathExpression(a), Self::PathExpression(b)) => a == b,
            (Self::Unregistered(a), Self::Unregistered(b)) => a == b,
            (Self::PathText(a), Self::PathText(b)) => a == b,
            (Self::TimeCode(a), Self::TimeCode(b)) => a == b,
            (Self::Duration(a), Self::Duration(b)) => a == b,
            (Self::Vec2f(a), Self::Vec2f(b)) => a == b,
            (Self::Vec3f(a), Self::Vec3f(b)) => a == b,
            (Self::Vec4f(a), Self::Vec4f(b)) => a == b,
            (Self::Vec2d(a), Self::Vec2d(b)) => a == b,
            (Self::Vec3d(a), Self::Vec3d(b)) => a == b,
            (Self::Vec4d(a), Self::Vec4d(b)) => a == b,
            (Self::Vec2h(a), Self::Vec2h(b)) => a == b,
            (Self::Vec3h(a), Self::Vec3h(b)) => a == b,
            (Self::Vec4h(a), Self::Vec4h(b)) => a == b,
            (Self::Vec2i(a), Self::Vec2i(b)) => a == b,
            (Self::Vec3i(a), Self::Vec3i(b)) => a == b,
            (Self::Vec4i(a), Self::Vec4i(b)) => a == b,
            (Self::Quatf(a), Self::Quatf(b)) => a == b,
            (Self::Quatd(a), Self::Quatd(b)) => a == b,
            (Self::Quath(a), Self::Quath(b)) => a == b,
            (Self::Matrix2d(a), Self::Matrix2d(b)) => a == b,
            (Self::Matrix3d(a), Self::Matrix3d(b)) => a == b,
            (Self::Matrix4d(a), Self::Matrix4d(b)) => a == b,
            (Self::Dictionary(a), Self::Dictionary(b)) => a == b,
            (Self::ArrayEdit(a), Self::ArrayEdit(b)) => a == b,
            (Self::TypedArrayEdit(a), Self::TypedArrayEdit(b)) => a == b,
            (
                Self::Opaque {
                    type_name: at,
                    bytes: ab,
                },
                Self::Opaque {
                    type_name: bt,
                    bytes: bb,
                },
            ) => at == bt && ab == bb,
            _ => false,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => write!(f, "null"),
            Self::Bool(v) => write!(f, "{v}"),
            Self::UChar(v) => write!(f, "{v}"),
            Self::Int(v) => write!(f, "{v}"),
            Self::UInt(v) => write!(f, "{v}"),
            Self::Int64(v) => write!(f, "{v}"),
            Self::UInt64(v) => write!(f, "{v}"),
            Self::Half(v) => write!(f, "half(0x{v:04x})"),
            Self::Float(v) => write!(f, "{v}"),
            Self::Double(v) => write!(f, "{v}"),
            Self::String(v) => write!(f, "{v}"),
            Self::Token(v) => write!(f, "token({v:?})"),
            Self::Asset(v) => write!(f, "@{v}@"),
            Self::PathExpression(v) => write!(f, "pathExpression({v:?})"),
            Self::Unregistered(v) => write!(f, "unregistered({v:?})"),
            Self::PathText(v) => write!(f, "<{v}>"),
            Self::TimeCode(v) | Self::Duration(v) => write!(f, "{v}"),
            // Vectors
            Self::Vec2d(v) => write!(f, "({}, {})", v[0], v[1]),
            Self::Vec3d(v) => write!(f, "({}, {}, {})", v[0], v[1], v[2]),
            Self::Vec4d(v) => write!(f, "({}, {}, {}, {})", v[0], v[1], v[2], v[3]),
            Self::Vec2f(v) => write!(f, "({}, {})", v[0], v[1]),
            Self::Vec3f(v) => write!(f, "({}, {}, {})", v[0], v[1], v[2]),
            Self::Vec4f(v) => write!(f, "({}, {}, {}, {})", v[0], v[1], v[2], v[3]),
            Self::Vec2h(v) => write!(f, "(half(0x{:04x}), half(0x{:04x}))", v[0], v[1]),
            Self::Vec3h(v) => {
                write!(
                    f,
                    "(half(0x{:04x}), half(0x{:04x}), half(0x{:04x}))",
                    v[0], v[1], v[2]
                )
            }
            Self::Vec4h(v) => {
                write!(
                    f,
                    "(half(0x{:04x}), half(0x{:04x}), half(0x{:04x}), half(0x{:04x}))",
                    v[0], v[1], v[2], v[3]
                )
            }
            Self::Vec2i(v) => write!(f, "({}, {})", v[0], v[1]),
            Self::Vec3i(v) => write!(f, "({}, {}, {})", v[0], v[1], v[2]),
            Self::Vec4i(v) => write!(f, "({}, {}, {}, {})", v[0], v[1], v[2], v[3]),
            // Matrices (row-major flat array)
            Self::Matrix2d(m) => fmt_matrix(f, m.as_slice(), 2),
            Self::Matrix3d(m) => fmt_matrix(f, m.as_slice(), 3),
            Self::Matrix4d(m) => fmt_matrix(f, m.as_slice(), 4),
            // Quaternions — display order is (r, i, j, k) per §16.3.10.22.
            Self::Quatd(q) => write!(f, "({}, {}, {}, {})", q[3], q[0], q[1], q[2]),
            Self::Quatf(q) => write!(f, "({}, {}, {}, {})", q[3], q[0], q[1], q[2]),
            Self::Quath(q) => {
                write!(
                    f,
                    "(half(0x{:04x}), half(0x{:04x}), half(0x{:04x}), half(0x{:04x}))",
                    q[3], q[0], q[1], q[2]
                )
            }
            Self::Opaque { type_name, bytes } => {
                write!(f, "opaque({type_name:?}, {} bytes)", bytes.len())
            }
            Self::AnimationBlock => f.write_str("AnimationBlock"),
            Self::Blocked => write!(f, "blocked"),
            Self::TypedArray(items) => {
                write!(f, "[")?;
                for (i, v) in items.values().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "]")
            }
            Self::Array(items) => {
                write!(f, "[")?;
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "]")
            }
            Self::Dictionary(entries) => {
                write!(f, "{{")?;
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                write!(f, "}}")
            }
            Self::ArrayEdit(edit) => write!(f, "edit({} ops)", edit.ops.len()),
            Self::TypedArrayEdit(edit) => write!(f, "edit({} ops)", edit.edit().ops.len()),
            Self::Deferred(deferred) => match deferred.try_materialize() {
                Ok(value) => write!(f, "{value}"),
                Err(error) => write!(f, "undecodable({error})"),
            },
        }
    }
}

/// Formats a row-major matrix as nested tuples: `((r0c0, r0c1), (r1c0, r1c1))`.
fn fmt_matrix(f: &mut fmt::Formatter<'_>, m: &[f64], cols: usize) -> fmt::Result {
    write!(f, "(")?;
    for row in 0..cols {
        if row > 0 {
            write!(f, ", ")?;
        }
        write!(f, "(")?;
        for col in 0..cols {
            if col > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", m[row * cols + col])?;
        }
        write!(f, ")")?;
    }
    write!(f, ")")
}

impl Value {
    /// Stores an edit with its actual array value type, independently of the
    /// attribute declaration. Clones share the immutable program and type.
    #[must_use]
    pub fn typed_array_edit(edit: ArrayEdit, value_type: PropertyType) -> Self {
        Self::TypedArrayEdit(Arc::new(crate::TypedArrayEdit::new(edit, value_type)))
    }

    /// Borrows either an untagged generic or a typed sparse edit program.
    #[must_use]
    pub fn array_edit_ref(&self) -> Option<&ArrayEdit> {
        match self {
            Self::ArrayEdit(edit) => Some(edit),
            Self::TypedArrayEdit(edit) => Some(edit.edit()),
            _ => None,
        }
    }

    /// The actual type of a tagged edit. Generic host-authored programs have
    /// no type tag and return `None`.
    #[must_use]
    pub fn array_edit_type(&self) -> Option<&PropertyType> {
        match self {
            Self::TypedArrayEdit(edit) => Some(edit.value_type()),
            _ => None,
        }
    }

    /// Packs a homogeneous numeric, token or string array into native
    /// storage. Heterogeneous arrays, and asset path and path expression
    /// arrays, keep their general value representation.
    ///
    /// Spec: AOUSD Core §6.2–§6.3 (array values).
    #[must_use]
    pub fn array(values: Vec<Self>) -> Self {
        Self::array_with_element(values, None)
    }

    /// Packs an array, using `element` to retain the kind of an empty buffer.
    /// Nonempty arrays keep their actual scalar kind; incompatible elements
    /// stay heterogeneous rather than being coerced or discarded.
    #[must_use]
    pub fn array_with_element(values: Vec<Self>, element: Option<&Self>) -> Self {
        Self::array_from_iter(values, element)
    }

    /// Builds an array directly from scalar elements, without retaining an
    /// intermediate heterogeneous buffer for homogeneous numeric data.
    /// `element` supplies the kind only when the iterator is empty.
    #[must_use]
    pub fn array_from_iter(values: impl IntoIterator<Item = Self>, element: Option<&Self>) -> Self {
        let mut values = values.into_iter();
        match values.next() {
            Some(first) => {
                let kind = first.clone();
                crate::TypedArray::pack_iter(&kind, &mut core::iter::once(first).chain(values))
            }
            None => element.map_or_else(
                || Self::Array(Vec::new()),
                |kind| crate::TypedArray::pack_iter(kind, &mut core::iter::empty()),
            ),
        }
    }

    /// Borrows an array without expanding native buffers into scalar values.
    ///
    /// Retain the resolved value, then borrow its native slice. Numeric array
    /// resolution shares the source buffer; this loop copies no points:
    ///
    /// ```
    /// use layerstack::{InMemoryStore, Layer, LayerId, PrimSpec, PropertySpec, PropertyType,
    ///     Stage, StageOptions, Time, Value};
    /// let mut store = InMemoryStore::default();
    /// let prim = store.path("/Mesh");
    /// let points = store.tokens().intern("points");
    /// let mut layer = Layer::new(LayerId(1));
    /// layer.insert_prim(prim, PrimSpec::def().with_property(points,
    ///     PropertySpec::typed_attribute(PropertyType::parse("point3f[]").unwrap())
    ///         .with_default(Value::from(vec![[1.0_f32, 2.0, 3.0]]))));
    /// store.insert_layer(layer);
    /// let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    /// let points = stage.view(&store).attribute("/Mesh.points").unwrap();
    /// let value = points.get(Time::Default).unwrap().value;
    /// let array = value.array_ref().unwrap();
    /// let points = array.typed().unwrap().as_vec3f().unwrap();
    /// assert_eq!(points[0], [1.0, 2.0, 3.0]);
    /// ```
    #[must_use]
    pub fn array_ref(&self) -> Option<crate::ArrayRef<'_>> {
        match self {
            Self::Array(values) => Some(crate::ArrayRef::Values(values)),
            Self::TypedArray(values) => values.try_materialize().ok().map(crate::ArrayRef::Typed),
            Self::Deferred(deferred) => deferred.try_materialize().ok()?.array_ref(),
            _ => None,
        }
    }

    /// Borrows this value, decoding a [`Self::Deferred`] one first.
    ///
    /// Every other value is returned as it is, retained numeric arrays
    /// included (see [`crate::TypedArray::try_materialize`]). A deferred
    /// value decodes once; later reads borrow the cached value.
    ///
    /// # Errors
    ///
    /// The cached decode failure of a deferred value.
    pub fn try_materialize(&self) -> Result<&Self, &crate::ArrayReadError> {
        match self {
            Self::Deferred(deferred) => deferred.try_materialize(),
            value => Ok(value),
        }
    }

    /// Borrows this value, decoding a [`Self::Deferred`] one first, as
    /// [`Self::try_materialize`] does.
    ///
    /// A deferred value that fails to decode is returned as it is: it is of
    /// no value type, so a typed read of it finds nothing, as a typed read
    /// of a failed retained array does. Use [`Self::try_materialize`] to
    /// tell that failure from a value of another type.
    #[must_use]
    pub fn materialized(&self) -> &Self {
        self.try_materialize().unwrap_or(self)
    }

    /// Whether two values have identical representations, including float bits.
    ///
    /// Unlike `PartialEq`, unchanged NaNs compare equal and positive and negative
    /// zero remain distinct. Typed empty arrays retain their element kind here;
    /// an untyped empty array has a different authored representation. Applies recursively to arrays, dictionaries and
    /// sparse edits. Useful for retained-result comparison and authored guards.
    #[must_use]
    pub fn same_representation(&self, other: &Self) -> bool {
        crate::edit::same::Same::same(self, other)
    }

    /// Creates a dictionary of `entries`, in their order, each a plain
    /// [`Value`] or any other [`FieldValue`].
    ///
    /// Spec: AOUSD Core §6.2 (dictionary type).
    pub fn dictionary<K: Into<Arc<str>>, V: Into<FieldValue>>(
        entries: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        Self::Dictionary(
            entries
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        )
    }

    /// Creates a string value.
    pub fn string(s: impl Into<Arc<str>>) -> Self {
        Self::String(s.into())
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Self::String(Arc::from(s))
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Self::Int(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int64(v)
    }
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Self::Float(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Double(v)
    }
}

/// Exposes [`Value::Dictionary`] nesting to `opinionated`'s dictionary kernel.
///
/// `layerstack` keeps its own [`Value`] representation and USD opinion
/// selection; the recursive combining algorithm itself is `opinionated`'s.
/// An entry holding a list op composes over a weaker list op of its kind
/// ([`FieldValue::compose_over`]); any other leaf is replaced.
pub(crate) struct ValueDictionaries;

impl opinionated::DictionaryAdapter<Arc<str>, FieldValue> for ValueDictionaries {
    fn entries<'v>(&self, value: &'v FieldValue) -> Option<&'v [(Arc<str>, FieldValue)]> {
        match value {
            FieldValue::Value(Value::Dictionary(entries)) => Some(entries),
            _ => None,
        }
    }

    fn dictionary(&self, entries: Vec<(Arc<str>, FieldValue)>) -> FieldValue {
        FieldValue::Value(Value::Dictionary(entries))
    }

    fn compose(&self, stronger: &FieldValue, weaker: &FieldValue) -> Option<FieldValue> {
        stronger.compose_over(weaker)
    }
}

/// Combines two dictionaries per §6.6.2.1 (dictionary combining).
///
/// Rules:
/// - Keys present on only one side are kept.
/// - For a key on both sides the stronger value wins, unless both values are
///   dictionaries, which combine recursively, or list ops of one kind, which
///   compose ([`FieldValue::compose_over`]), as OpenUSD 26.11's
///   `VtDictionaryOverRecursive` composes the values at a key
///   (`VtValueTryComposeOver`).
/// - The result is ordered by key at every nesting level, including nested
///   dictionaries contributed by only one side, matching OpenUSD's
///   `VtDictionary`.
///
/// Delegates to [`opinionated::combine_dictionaries`].
///
/// Spec: AOUSD Core §6.6.2.1, §12.2.5.
#[must_use]
pub fn combine_dictionaries(
    stronger: &[(Arc<str>, FieldValue)],
    weaker: &[(Arc<str>, FieldValue)],
) -> Vec<(Arc<str>, FieldValue)> {
    opinionated::combine_dictionaries(&ValueDictionaries, stronger, weaker)
}

/// Combines a chain of dictionary opinions in strength order (strongest first).
///
/// The chain folds strongest-first, `((d0 ∪ d1) ∪ d2) ∪ …`. Combining is not
/// associative when a key holds a dictionary in one opinion and a
/// non-dictionary in another, and the spec does not say how a chain is folded,
/// so OpenUSD governs (AOUSD Core §4.2): `MetadataValueComposer` in
/// `pxr/usd/usd/stage.cpp` composes the stronger partial result over each
/// weaker opinion via `VtDictionaryOverRecursive`, list ops of one kind at a
/// key composing as [`combine_dictionaries`] composes them. A schema
/// fallback is the last, weakest element of the chain. The result is
/// ordered by key at every nesting level, including for a single-opinion
/// chain.
///
/// The result is a resolved value: each list op in it, at any depth, is the
/// explicit list op of the items it gives an empty list, as
/// `MetadataValueComposer::Finalize` composes it over `VtBackground`
/// (`SdfListOp`'s registered `VtValueTryComposeOver`,
/// `pxr/usd/sdf/listOp.cpp`).
///
/// Delegates to [`opinionated::combine_dictionary_chain`].
///
/// Spec: AOUSD Core §6.6.2.1 (dictionary combining), §12.2.5.
#[must_use]
pub fn combine_dictionary_chain(
    opinions: impl IntoIterator<Item = impl AsRef<[(Arc<str>, FieldValue)]>>,
) -> Vec<(Arc<str>, FieldValue)> {
    let mut combined = opinionated::combine_dictionary_chain(&ValueDictionaries, opinions);
    finalize_dictionary(&mut combined);
    combined
}

/// Makes each list op in `entries`, at any depth, the explicit list op of
/// the items it gives an empty list, as `MetadataValueComposer::Finalize`
/// does (see [`combine_dictionary_chain`]).
pub(crate) fn finalize_dictionary(entries: &mut [(Arc<str>, FieldValue)]) {
    for (_, entry) in entries {
        match entry {
            FieldValue::Value(Value::Dictionary(nested)) => finalize_dictionary(nested),
            FieldValue::Value(_) => {}
            list_op => list_op.finalize(),
        }
    }
}

/// A named field entry: one authored metadata field on a layer, prim,
/// variant or property spec.
///
/// Properties are not fields: they are stored as [`PropertySpec`]s in
/// [`PrimSpec::properties`] and [`VariantSpec::properties`].
///
/// Spec: AOUSD Core §7.4 (metadata fields).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldEntry {
    /// The interned field name.
    pub name: TokenId,
    /// The field value.
    pub value: FieldValue,
}

/// The value of one authored metadata field, or of one dictionary entry
/// ([`Value::Dictionary`]).
///
/// A field or an entry holds a plain [`Value`] or a list op, as an
/// OpenUSD `VtValue` in scene description or in a `VtDictionary` may; an
/// attribute's value is a [`Value`] alone. In a dictionary a list op
/// composes over a weaker list op of its kind and resolves to an explicit
/// one ([`combine_dictionary_chain`]).
///
/// List ops are stored out of line: most fields hold a [`Value`], and a
/// field no larger than one keeps every [`FieldEntry`] and composed
/// opinion small.
///
/// Spec: AOUSD Core §7.4 (metadata fields), §12.2 (metadata resolution),
/// §6.2 (dictionary type).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FieldValue {
    /// A plain value (strongest wins; dictionaries combine).
    Value(Value),
    /// A list-op field over tokens (resolved by chaining), such as
    /// `apiSchemas`. The authored and composed fields share this list.
    ///
    /// Construct a token list field with `FieldValue::from(list)` or
    /// `FieldValue::TokenListOp(Arc::new(list))`. Code editing a matched
    /// list can use `Arc::make_mut` to preserve other snapshots.
    TokenListOp(Arc<ListOp<TokenId>>),
    /// A list-op field over target paths (resolved by chaining).
    ///
    /// Spec: AOUSD Core §12.4 (`ListOps`), applied to path lists.
    PathListOp(Box<ListOp<TargetPath>>),
    /// A list-op field over strings (`stringlistop`), such as `clipSets`.
    StringListOp(Box<ListOp<Arc<str>>>),
    /// A list-op field over `int` values (`intlistop`).
    IntListOp(Box<ListOp<i32>>),
    /// A list-op field over `uint` values (`uintlistop`).
    UIntListOp(Box<ListOp<u32>>),
    /// A list-op field over `int64` values (`int64listop`), such as
    /// `PointInstancer`'s `inactiveIds`.
    Int64ListOp(Box<ListOp<i64>>),
    /// A list-op field over `uint64` values (`uint64listop`).
    UInt64ListOp(Box<ListOp<u64>>),
    /// A list-op field no schema registers, its items the text OpenUSD's
    /// parser records for each statement's list, brackets dropped
    /// (`prepend key = [1, 2.5]` holds `1, 2.5`).
    ///
    /// OpenUSD: `SdfUnregisteredValueListOp` (`_KeyValueMetadataEnd`,
    /// `pxr/usd/sdf/textParserHelpers.cpp`).
    UnregisteredListOp(Box<ListOp<Arc<str>>>),
}

impl FieldValue {
    /// The plain value this holds, or `None` for a list op.
    #[must_use]
    pub fn as_value(&self) -> Option<&Value> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    /// The plain value this holds, or `None` for a list op.
    #[must_use]
    pub fn into_value(self) -> Option<Value> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    /// This list op composed over `weaker`, a list op of the same kind, as
    /// `SdfListOp::ApplyOperations(const SdfListOp&)` composes them; `None`
    /// for a plain value, list ops of different kinds, or ones no single
    /// list op composes to (an add or a reorder), where the stronger value
    /// stands as it is, as OpenUSD's registered `VtValueTryComposeOver`
    /// keeps it (`pxr/usd/sdf/listOp.cpp`).
    ///
    /// Spec: AOUSD Core §6.6.3 (list ops).
    #[must_use]
    pub fn compose_over(&self, weaker: &Self) -> Option<Self> {
        Some(match (self, weaker) {
            (Self::TokenListOp(s), Self::TokenListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::PathListOp(s), Self::PathListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::StringListOp(s), Self::StringListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::IntListOp(s), Self::IntListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::UIntListOp(s), Self::UIntListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::Int64ListOp(s), Self::Int64ListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::UInt64ListOp(s), Self::UInt64ListOp(w)) => Self::from(s.compose_over(w)?),
            (Self::UnregisteredListOp(s), Self::UnregisteredListOp(w)) => {
                Self::UnregisteredListOp(Box::new(s.compose_over(w)?))
            }
            _ => return None,
        })
    }

    /// Replaces a list op with the explicit list op of the items it gives
    /// an empty list; a plain value is left as it is.
    fn finalize(&mut self) {
        fn explicit<T: Clone + Eq + Hash>(op: &mut ListOp<T>) {
            *op = ListOp::explicit(op.apply_to(&[]));
        }
        match self {
            Self::Value(_) => {}
            Self::TokenListOp(op) => *op = Arc::new(ListOp::explicit(op.apply_to(&[]))),
            Self::PathListOp(op) => explicit(op),
            Self::StringListOp(op) => explicit(op),
            Self::IntListOp(op) => explicit(op),
            Self::UIntListOp(op) => explicit(op),
            Self::Int64ListOp(op) => explicit(op),
            Self::UInt64ListOp(op) => explicit(op),
            Self::UnregisteredListOp(op) => explicit(op),
        }
    }

    /// Returns `true` for the list-op variants.
    ///
    /// Reference and payload list ops are composition arcs and live in
    /// [`PrimSpec::references`] and [`PrimSpec::payloads`].
    #[must_use]
    pub fn is_list_op(&self) -> bool {
        !matches!(self, Self::Value(_))
    }
}

/// Formats a plain value as [`Value`]'s `Display` does, and a list op as
/// its kind and items (`int list op ListOp { .. }`), for diagnostics.
impl fmt::Display for FieldValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(value) => write!(f, "{value}"),
            Self::TokenListOp(op) => write!(f, "token list op {op:?}"),
            Self::PathListOp(op) => write!(f, "path list op {op:?}"),
            Self::StringListOp(op) => write!(f, "string list op {op:?}"),
            Self::IntListOp(op) => write!(f, "int list op {op:?}"),
            Self::UIntListOp(op) => write!(f, "uint list op {op:?}"),
            Self::Int64ListOp(op) => write!(f, "int64 list op {op:?}"),
            Self::UInt64ListOp(op) => write!(f, "uint64 list op {op:?}"),
            Self::UnregisteredListOp(op) => write!(f, "unregistered list op {op:?}"),
        }
    }
}

impl From<ListOp<TokenId>> for FieldValue {
    fn from(op: ListOp<TokenId>) -> Self {
        Self::TokenListOp(Arc::new(op))
    }
}

impl From<ListOp<TargetPath>> for FieldValue {
    fn from(op: ListOp<TargetPath>) -> Self {
        Self::PathListOp(Box::new(op))
    }
}

impl From<ListOp<Arc<str>>> for FieldValue {
    fn from(op: ListOp<Arc<str>>) -> Self {
        Self::StringListOp(Box::new(op))
    }
}

impl From<ListOp<i32>> for FieldValue {
    fn from(op: ListOp<i32>) -> Self {
        Self::IntListOp(Box::new(op))
    }
}

impl From<ListOp<u32>> for FieldValue {
    fn from(op: ListOp<u32>) -> Self {
        Self::UIntListOp(Box::new(op))
    }
}

impl From<ListOp<i64>> for FieldValue {
    fn from(op: ListOp<i64>) -> Self {
        Self::Int64ListOp(Box::new(op))
    }
}

impl From<ListOp<u64>> for FieldValue {
    fn from(op: ListOp<u64>) -> Self {
        Self::UInt64ListOp(Box::new(op))
    }
}

impl From<Value> for FieldValue {
    fn from(v: Value) -> Self {
        Self::Value(v)
    }
}

impl From<&str> for FieldValue {
    fn from(s: &str) -> Self {
        Self::Value(Value::string(s))
    }
}

impl From<bool> for FieldValue {
    fn from(v: bool) -> Self {
        Self::Value(Value::Bool(v))
    }
}

impl From<i32> for FieldValue {
    fn from(v: i32) -> Self {
        Self::Value(Value::Int(v))
    }
}

impl From<i64> for FieldValue {
    fn from(v: i64) -> Self {
        Self::Value(Value::Int64(v))
    }
}

impl From<f32> for FieldValue {
    fn from(v: f32) -> Self {
        Self::Value(Value::Float(v))
    }
}

impl From<f64> for FieldValue {
    fn from(v: f64) -> Self {
        Self::Value(Value::Double(v))
    }
}

/// Interpolation method for time-varying attribute resolution.
///
/// The default is [`InterpolationType::Linear`], as for an OpenUSD stage
/// (`UsdStage::GetInterpolationType` returns `UsdInterpolationTypeLinear`
/// until `SetInterpolationType` changes it; `pxr/usd/usd/stage.cpp`).
///
/// Spec: AOUSD Core §12.5 (interpolation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum InterpolationType {
    /// Step function — value holds until the next time sample.
    Held,
    /// Linearly interpolate between bracketing samples.
    /// Non-numeric types fall back to held.
    #[default]
    Linear,
}

/// A time offset/scale pair for retiming (§16.3.10.20, §12.3.2.1).
///
/// The offset places a layer's local timeline on the timeline of the layer
/// or arc that includes it: `outerTime = localTime * scale + offset`, the
/// convention of OpenUSD's `SdfLayerOffset`. [`LayerOffset::compose`]
/// concatenates offsets along a sublayer or arc chain (§10.3.1.1), and
/// [`LayerOffset::map_time`] maps a query time back into the layer.
/// The identity (no-op) is `{ offset: 0.0, scale: 1.0 }`.
///
/// `Eq` is implemented via bitwise comparison of the `f64` fields, which is
/// correct for list-op identity matching (two references with different
/// offsets are distinct list-op entries).
#[derive(Clone, Copy, Debug)]
pub struct LayerOffset {
    /// Time offset in frames.
    pub offset: f64,
    /// Time scale factor (must be positive and non-zero).
    pub scale: f64,
}

impl PartialEq for LayerOffset {
    fn eq(&self, other: &Self) -> bool {
        self.offset.to_bits() == other.offset.to_bits()
            && self.scale.to_bits() == other.scale.to_bits()
    }
}

impl Eq for LayerOffset {}

/// Hashes the bits [`PartialEq`] compares.
impl Hash for LayerOffset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.offset.to_bits().hash(state);
        self.scale.to_bits().hash(state);
    }
}

impl Default for LayerOffset {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl LayerOffset {
    /// The identity (no-op) layer offset.
    pub const IDENTITY: Self = Self {
        offset: 0.0,
        scale: 1.0,
    };

    /// Returns `true` if this is the identity (no-op) offset.
    #[must_use]
    pub fn is_identity(self) -> bool {
        self.offset == 0.0 && self.scale == 1.0
    }

    /// Maps a stage time to a layer-local time.
    ///
    /// This is the inverse of the offset's local-to-stage map:
    /// `localTime = (stageTime - offset) / scale`. OpenUSD value resolution
    /// applies `SdfLayerOffset::GetInverse()` to the query time the same way
    /// (`_GetInterpolatingTimeSamples` in `pxr/usd/usd/stage.cpp`), so a
    /// sublayer authored with `(offset = 10)` plays its local frame 0 at stage
    /// frame 10.
    ///
    /// Spec: §12.3.2.1 (layer offset and scale), §10.3.1.1 (offsets concatenate
    /// by applying the outer scale to the inner offset). The worked example in
    /// §12.3.2.1 applies the forward map to the query time instead, which
    /// contradicts OpenUSD; this follows OpenUSD.
    #[must_use]
    pub fn map_time(self, time: f64) -> f64 {
        (time - self.offset) / self.scale
    }

    /// Composes two offsets: `self` is the outer, `inner` is the inner.
    ///
    /// The result maps time as if `inner` were applied first, then `self`.
    #[must_use]
    pub fn compose(self, inner: Self) -> Self {
        Self {
            offset: self.offset + self.scale * inner.offset,
            scale: self.scale * inner.scale,
        }
    }
}

/// One entry of a layer's `layerRelocates` metadata: the prim at `source`
/// moves to `target` in the namespace of every layer stack holding the
/// layer, or is removed when `target` is `None`.
///
/// Entries are kept as authored. Composition validates them against each
/// other when it computes a layer stack's relocation table, and reports and
/// ignores the invalid ones (see [`crate::CompositionError`]).
///
/// Spec: AOUSD Core §7.6.1.2.4 (`layerRelocates`), §10.3.2.6 (relocates).
/// OpenUSD: `SdfRelocate` (`pxr/usd/sdf/types.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Relocate {
    /// The absolute prim path whose opinions move.
    pub source: PathId,
    /// The absolute prim path they move to, or `None` (authored `<>`) to
    /// remove the source prim from namespace.
    pub target: Option<PathId>,
}

/// A sublayer entry with an optional time offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SublayerEntry {
    /// The sublayer's layer ID, or [`LayerId::UNRESOLVED`] when no layer
    /// is resolved for its asset path (see [`SublayerEntry::unresolved`]).
    pub layer: LayerId,
    /// Time offset applied to this sublayer (§12.3.2.1).
    pub offset: LayerOffset,
    /// The authored asset path, as written in the layer's `subLayers`
    /// (not the resolved location); `None` for an entry built without one.
    /// An unresolved sublayer always has it (see
    /// [`SublayerEntry::unresolved`]).
    pub asset_path: Option<String>,
}

impl SublayerEntry {
    /// Creates a sublayer entry with no time offset.
    pub fn new(layer: LayerId) -> Self {
        Self::with_offset(layer, LayerOffset::IDENTITY)
    }

    /// Creates a sublayer entry with a time offset.
    pub fn with_offset(layer: LayerId, offset: LayerOffset) -> Self {
        Self {
            layer,
            offset,
            asset_path: None,
        }
    }

    /// Creates a sublayer entry for the authored asset path `asset`, which
    /// resolved to `layer`.
    pub fn with_asset(layer: LayerId, asset: impl Into<String>, offset: LayerOffset) -> Self {
        Self {
            layer,
            offset,
            asset_path: Some(asset.into()),
        }
    }

    /// Creates a sublayer entry for `asset` with no layer resolved: the way
    /// to author a sublayer by asset path, and how an importer keeps one
    /// whose resolution failed.
    ///
    /// The entry keeps its place and authored asset path, and its layer is
    /// [`LayerId::UNRESOLVED`]. Gathering the layer stack resolves it
    /// through the store ([`LayerStore::asset_availability`]), relative to
    /// the layer naming it: a layer the store binds the path to takes its
    /// place; a path the store has no answer for is asked for
    /// ([`Stage::asset_requests`](crate::Stage::asset_requests), which
    /// `layerstack_io::StageDocument` loads at open and after
    /// `StageDocument::apply`); one the store confirmed missing
    /// ([`InMemoryStore::mark_asset_missing`], as importers record a failed
    /// resolution) is skipped and reported as
    /// [`CompositionError::UnresolvedSublayer`], keeping the rest of the
    /// layer stack.
    ///
    /// Spec: AOUSD Core §9.4 (relative asset paths), §10.3.1 (sublayers),
    /// §10.6 (composition errors). OpenUSD opens each sublayer as it
    /// computes the layer stack and reports one it cannot open as
    /// `PcpErrorInvalidSublayerPath` (`PcpLayerStack::_BuildLayerStack`,
    /// `pxr/usd/pcp/layerStack.cpp`).
    ///
    /// [`CompositionError::UnresolvedSublayer`]: crate::CompositionError::UnresolvedSublayer
    pub fn unresolved(asset: impl Into<String>, offset: LayerOffset) -> Self {
        Self {
            layer: LayerId::UNRESOLVED,
            offset,
            asset_path: Some(asset.into()),
        }
    }

    /// Returns `true` when no layer is resolved for this sublayer's asset
    /// path (see [`SublayerEntry::unresolved`]): gathering the layer stack
    /// resolves it through the store.
    ///
    /// A sublayer whose asset path is a variable expression
    /// ([`SublayerEntry::is_expression`]) is kept unresolved by importers:
    /// gathering the layer stack evaluates it (see
    /// [`LayerStack::gather`](crate::LayerStack::gather)).
    #[must_use]
    pub fn is_unresolved(&self) -> bool {
        self.layer == LayerId::UNRESOLVED
    }

    /// Returns `true` when this sublayer's asset path is a variable
    /// expression ([`crate::variable_expression::is_expression`]).
    #[must_use]
    pub fn is_expression(&self) -> bool {
        self.asset_path
            .as_deref()
            .is_some_and(crate::variable_expression::is_expression)
    }

    /// Returns the layer this sublayer of `anchor` names as the store
    /// resolves it: its layer, or for one with no layer resolved
    /// ([`SublayerEntry::is_unresolved`]) the layer `store` binds its asset
    /// path to relative to `anchor` ([`LayerStore::asset_layer`]), as
    /// gathering the layer stack takes it. `None` while the store binds
    /// none, and for a variable expression, which only gathering the layer
    /// stack evaluates.
    ///
    /// Spec: AOUSD Core §9.4 (relative asset paths), §10.3.1 (sublayers).
    pub(crate) fn stored_layer(&self, store: &dyn LayerStore, anchor: LayerId) -> Option<LayerId> {
        if !self.is_unresolved() {
            return Some(self.layer);
        }
        if self.is_expression() {
            return None;
        }
        store.asset_layer(anchor, self.asset_path.as_deref()?)
    }
}

impl From<LayerId> for SublayerEntry {
    fn from(layer: LayerId) -> Self {
        Self::new(layer)
    }
}

/// A composition reference arc.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ReferenceTarget {
    /// Target a concrete prim path.
    Prim(PathId),
    /// No authored prim path: target the prim named by the referenced
    /// layer's `defaultPrim` (see [`Layer::default_prim_path`]).
    ///
    /// For an external arc (`@./asset.usda@`) that is the asset's root
    /// layer; for an internal arc (`<>`) it is the root layer of the layer
    /// stack containing the arc (see [`ReferenceSource::Layer`]). When the
    /// layer has no usable `defaultPrim`, or no prim spec exists at the path
    /// it names, the arc contributes nothing and composition reports
    /// [`CompositionError::UnresolvedDefaultPrim`].
    ///
    /// Spec: AOUSD Core §10.3.2.1 (references: "If no prim path is
    /// specified, the path to the prim specified by the defaultPrim field in
    /// the specified layer is assumed"), §10.3.2.2 (payloads are references
    /// that may be unloaded). OpenUSD: `_EvalRefOrPayloadArcs` in
    /// `pxr/usd/pcp/primIndex.cpp`.
    ///
    /// [`CompositionError::UnresolvedDefaultPrim`]: crate::CompositionError::UnresolvedDefaultPrim
    DefaultPrim,
}

/// Where a reference or payload arc leads: the layer stack it targets, or
/// the asset path composition resolves to find it.
///
/// [`Reference::source`] reads it. Each variant names the one layer it
/// means: the layer the arc targets ([`Self::Layer`]), or the layer that
/// authors it, which a path is resolved relative to (`anchor`).
///
/// Spec: AOUSD Core §9.4 (asset paths are anchored to the layer that
/// authors them), §10.3.2.1 (references), §10.3.2.2 (payloads).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceSource<'a> {
    /// The layer stack whose root layer is `layer`, which the store holds.
    /// `asset_path` is the asset path the arc was authored with, which
    /// writers write back; `None` for an arc made by layer id alone.
    ///
    /// An arc with no `asset_path` whose `layer` is the layer that authors it is
    /// internal (`</Prim>`, `<>`): it targets the layer stack containing
    /// the site that authors it, not that layer alone, so an internal arc
    /// authored in a sublayer reads every layer of the stack. Composition
    /// anchors it to that stack's root layer.
    ///
    /// Spec: AOUSD Core §10.3.2.1 ("the layer stack containing the
    /// reference is assumed"). OpenUSD: `_EvalRefOrPayloadArcs` in
    /// `pxr/usd/pcp/primIndex.cpp`.
    Layer {
        /// The root layer of the targeted layer stack.
        layer: LayerId,
        /// The authored asset path, if the arc has one.
        asset_path: Option<&'a str>,
    },
    /// An asset path the importer left for composition to resolve relative
    /// to `anchor` ([`Reference::deferred`]): composition asks the store for
    /// it ([`LayerStore::asset_availability`]) and follows the arc to the
    /// layer the host loaded, or lists it in
    /// [`Stage::asset_requests`](crate::Stage::asset_requests) until then.
    Asset {
        /// The layer that authors the arc.
        anchor: LayerId,
        /// The authored asset path.
        path: &'a str,
    },
    /// A variable expression (`` `"./${NAME}.usd"` ``) composition evaluates
    /// with the authoring layer stack's expression variables, then resolves
    /// relative to `anchor` ([`Reference::expression`]).
    Expression {
        /// The layer that authors the arc.
        anchor: LayerId,
        /// The authored expression.
        text: &'a str,
    },
    /// An asset path whose resolution failed ([`Reference::unresolved`]):
    /// the arc contributes nothing, and composition reports it as
    /// [`CompositionError::UnresolvedAsset`](crate::CompositionError::UnresolvedAsset).
    Unresolved {
        /// The authored asset path.
        path: &'a str,
    },
}

/// A composition reference or payload arc.
///
/// Its [`source`](Self::source) says where it leads; the constructors make
/// each kind: [`Reference::new`] and [`Reference::to_default_prim`] (a
/// layer by id, or an internal arc), [`Reference::with_asset`] and
/// [`Reference::with_asset_default_prim`] (a layer and the asset path it
/// was authored with), [`Reference::deferred`], [`Reference::expression`]
/// and [`Reference::unresolved`].
#[derive(Clone, Debug)]
#[doc(alias = "SdfReference")]
pub struct Reference {
    /// The layer the arc's source names: the targeted layer for a resolved
    /// arc, the authoring layer for a deferred or expression arc,
    /// [`LayerId::UNRESOLVED`] for an unresolved one
    /// ([`ReferenceSource`] tells them apart).
    pub(crate) layer: LayerId,
    /// The authored target within that layer/document.
    pub target: ReferenceTarget,
    /// The authored asset path, or expression.
    pub(crate) asset: Option<String>,
    /// Time offset applied across this reference boundary (§12.3.2.1).
    pub layer_offset: LayerOffset,
    /// Authored reference custom data (AOUSD Core §16.2.17.5). Payloads have none.
    pub custom_data: Vec<(Arc<str>, FieldValue)>,
    /// Whether the importer left `asset` for composition to resolve,
    /// relative to `layer` (see [`Reference::deferred`]).
    pub(crate) deferred: bool,
}

/// Whether two dictionaries hold the same entries: the same keys, in any
/// order, each with the same value, and a value that is itself a
/// dictionary compared the same way at any depth. A dictionary has no
/// entry order (OpenUSD's `VtDictionary` is a map sorted by key, and its
/// `operator==` compares the entries), while one read from text keeps the
/// order it was written in. Other values compare as authored state, bit
/// for bit.
///
/// Spec: AOUSD Core §6.2 (dictionary), §16.2.17.5 (reference custom data).
fn same_entries(a: &[(Arc<str>, FieldValue)], b: &[(Arc<str>, FieldValue)]) -> bool {
    use crate::edit::same::Same;
    a.len() == b.len()
        && a.iter().all(|(key, value)| {
            b.iter()
                .find(|(other, _)| other == key)
                .is_some_and(|(_, other)| match (value, other) {
                    (
                        FieldValue::Value(Value::Dictionary(value)),
                        FieldValue::Value(Value::Dictionary(other)),
                    ) => same_entries(value, other),
                    _ => value.same(other),
                })
        })
}

// Reference list identity must be reflexive even for metadata NaNs, just as
// LayerOffset compares authored bits, and custom data is a dictionary, whose
// entries have no order at any depth (OpenUSD's `SdfReference::operator==`
// compares the `VtDictionary`). AOUSD Core §10.3.2.1, §16.2.17.5.
impl PartialEq for Reference {
    fn eq(&self, other: &Self) -> bool {
        self.layer == other.layer
            && self.deferred == other.deferred
            && self.target == other.target
            && self.asset == other.asset
            && self.layer_offset == other.layer_offset
            && same_entries(&self.custom_data, &other.custom_data)
    }
}
impl Eq for Reference {}

/// Hashes what [`PartialEq`] compares, except custom data's entries, which
/// it compares in any order: only their count is hashed. List ops hash
/// long reference lists to apply them in linear time.
impl Hash for Reference {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.layer.hash(state);
        self.deferred.hash(state);
        self.target.hash(state);
        self.asset.hash(state);
        self.layer_offset.hash(state);
        self.custom_data.len().hash(state);
    }
}

/// Makes the arcs of `op` that name one of `layers` by id, and author an
/// asset path, resolve through the bindings of `anchor`, the layer
/// authoring them ([`Reference::deferred`]).
fn defer_list_arcs(op: &mut SparseListOp<Reference>, anchor: LayerId, layers: &SortedSet<LayerId>) {
    let Some(op) = op.get_mut() else {
        return;
    };
    for list in op.lists_mut() {
        for arc in list.iter_mut() {
            if !arc.deferred
                && arc.asset.is_some()
                && !arc.is_expression()
                && layers.contains(&arc.layer)
            {
                arc.layer = anchor;
                arc.deferred = true;
            }
        }
    }
}

/// [`defer_list_arcs`] for the arcs of the branches of `sets`, nested sets
/// included.
fn defer_variant_arcs(sets: &mut VariantSets, anchor: LayerId, layers: &SortedSet<LayerId>) {
    for (_, set) in sets.iter_mut() {
        for (_, variant) in set.variants.iter_mut() {
            defer_list_arcs(&mut variant.references, anchor, layers);
            defer_list_arcs(&mut variant.payloads, anchor, layers);
            defer_variant_arcs(&mut variant.variant_sets, anchor, layers);
        }
    }
}

impl Reference {
    /// Where the arc leads: the layer it targets, or the asset path or
    /// expression composition resolves relative to the layer that authors
    /// it (see [`ReferenceSource`]).
    ///
    /// ```
    /// use layerstack::{LayerId, LayerOffset, Reference, ReferenceSource, ReferenceTarget};
    ///
    /// let asset = Reference::with_asset_default_prim(LayerId(2), "./rock.usda");
    /// assert_eq!(
    ///     asset.source(),
    ///     ReferenceSource::Layer { layer: LayerId(2), asset_path: Some("./rock.usda") },
    /// );
    /// let deferred = Reference::deferred(
    ///     LayerId(1), "./plant.usda", ReferenceTarget::DefaultPrim, LayerOffset::IDENTITY,
    /// );
    /// assert_eq!(
    ///     deferred.source(),
    ///     ReferenceSource::Asset { anchor: LayerId(1), path: "./plant.usda" },
    /// );
    /// ```
    #[must_use]
    pub fn source(&self) -> ReferenceSource<'_> {
        let asset = self.asset.as_deref();
        if self.layer == LayerId::UNRESOLVED {
            ReferenceSource::Unresolved {
                path: asset.unwrap_or_default(),
            }
        } else if self.deferred {
            ReferenceSource::Asset {
                anchor: self.layer,
                path: asset.unwrap_or_default(),
            }
        } else if self.is_expression() {
            ReferenceSource::Expression {
                anchor: self.layer,
                text: asset.unwrap_or_default(),
            }
        } else {
            ReferenceSource::Layer {
                layer: self.layer,
                asset_path: asset,
            }
        }
    }

    /// An arc from `source` to `target`, with no layer offset or custom
    /// data: the constructor that takes any [`ReferenceSource`].
    #[must_use]
    pub fn from_source(source: ReferenceSource<'_>, target: ReferenceTarget) -> Self {
        let (layer, asset, deferred) = match source {
            ReferenceSource::Layer {
                layer,
                asset_path: asset,
            } => (layer, asset, false),
            ReferenceSource::Asset { anchor, path } => (anchor, Some(path), true),
            ReferenceSource::Expression { anchor, text } => (anchor, Some(text), false),
            ReferenceSource::Unresolved { path } => (LayerId::UNRESOLVED, Some(path), false),
        };
        Self {
            layer,
            target,
            asset: asset.map(String::from),
            layer_offset: LayerOffset::IDENTITY,
            custom_data: Vec::new(),
            deferred,
        }
    }

    /// The arc with its source replaced by `source`, keeping its target,
    /// layer offset and custom data: for a tool that rewrites where arcs
    /// lead, such as one that localizes assets.
    #[must_use]
    pub fn with_source(self, source: ReferenceSource<'_>) -> Self {
        let Self {
            target,
            layer_offset,
            custom_data,
            ..
        } = self;
        Self {
            layer_offset,
            custom_data,
            ..Self::from_source(source, target)
        }
    }

    /// The asset path the arc was authored with, whatever its source: the
    /// path of a resolved, deferred or unresolved arc, or the expression
    /// text. `None` for an arc made by layer id alone, or an internal one.
    #[must_use]
    pub fn asset_path(&self) -> Option<&str> {
        self.asset.as_deref()
    }

    /// Sets the layer offset applied across the arc.
    #[must_use]
    pub fn with_layer_offset(mut self, layer_offset: LayerOffset) -> Self {
        self.layer_offset = layer_offset;
        self
    }

    /// Sets the authored custom data, preserving it through unresolved arcs.
    pub fn with_custom_data(mut self, custom_data: Vec<(Arc<str>, FieldValue)>) -> Self {
        self.custom_data = custom_data;
        self
    }

    /// Creates a reference to the prim at `prim_path` in the layer stack
    /// whose root layer is `layer`, with no asset path
    /// ([`ReferenceSource::Layer`]).
    ///
    /// With `layer` set to the layer that authors it, the arc is internal.
    pub fn new(layer: LayerId, prim_path: PathId) -> Self {
        Self {
            layer,
            target: ReferenceTarget::Prim(prim_path),
            asset: None,
            layer_offset: LayerOffset::IDENTITY,
            custom_data: Vec::new(),
            deferred: false,
        }
    }

    /// Creates a reference to the prim at `prim_path` in the layer stack
    /// whose root layer is `layer`, the layer `asset` resolved to
    /// ([`ReferenceSource::Layer`]).
    pub fn with_asset(layer: LayerId, prim_path: PathId, asset: impl Into<String>) -> Self {
        Self {
            layer,
            target: ReferenceTarget::Prim(prim_path),
            asset: Some(asset.into()),
            layer_offset: LayerOffset::IDENTITY,
            custom_data: Vec::new(),
            deferred: false,
        }
    }

    /// Creates a reference to the `defaultPrim` of `layer`, with no asset
    /// path ([`ReferenceSource::Layer`]); internal (`<>`) when `layer` is
    /// the layer that authors it.
    pub fn to_default_prim(layer: LayerId) -> Self {
        Self {
            layer,
            target: ReferenceTarget::DefaultPrim,
            asset: None,
            layer_offset: LayerOffset::IDENTITY,
            custom_data: Vec::new(),
            deferred: false,
        }
    }

    /// Creates a reference to the `defaultPrim` of `layer`, the layer
    /// `asset` resolved to ([`ReferenceSource::Layer`]).
    pub fn with_asset_default_prim(layer: LayerId, asset: impl Into<String>) -> Self {
        Self {
            layer,
            target: ReferenceTarget::DefaultPrim,
            asset: Some(asset.into()),
            layer_offset: LayerOffset::IDENTITY,
            custom_data: Vec::new(),
            deferred: false,
        }
    }

    /// Creates a reference or payload to `asset` whose resolution failed
    /// ([`ReferenceSource::Unresolved`]).
    ///
    /// The arc keeps its authored asset path, target and offset, and its
    /// layer is [`LayerId::UNRESOLVED`]: it has no target, contributes
    /// nothing, and composition reports it as
    /// [`CompositionError::UnresolvedAsset`].
    ///
    /// Spec: AOUSD Core §10.3.2.1 ("If a layer stack cannot be computed for
    /// a reference's layer asset path, it is a composition error and that
    /// reference is ignored").
    ///
    /// [`CompositionError::UnresolvedAsset`]: crate::CompositionError::UnresolvedAsset
    pub fn unresolved(
        asset: impl Into<String>,
        target: ReferenceTarget,
        layer_offset: LayerOffset,
    ) -> Self {
        Self {
            layer: LayerId::UNRESOLVED,
            target,
            asset: Some(asset.into()),
            layer_offset,
            custom_data: Vec::new(),
            deferred: false,
        }
    }

    /// Creates a reference or payload, authored in `anchor`, whose asset path
    /// `asset` is a variable expression such as `` `"./${NAME}.usd"` ``
    /// ([`ReferenceSource::Expression`]).
    ///
    /// The arc targets no layer stack as authored
    /// ([`Reference::is_unresolved`]): composition evaluates `asset` with
    /// the expression variables of the layer stack that authors the arc,
    /// resolves the resulting path relative to `anchor`
    /// ([`LayerStore::asset_layer`]) and follows the arc there. An
    /// expression that evaluates to nothing drops the arc; one that fails
    /// to evaluate drops it and is reported as
    /// [`CompositionError::VariableExpressionError`].
    ///
    /// Spec: AOUSD Core §10.3.2.1 (references), §10.3.2.2 (payloads).
    /// OpenUSD: `_PcpComposeSiteReferencesOrPayloads` in
    /// `pxr/usd/pcp/composeSite.cpp`.
    ///
    /// [`CompositionError::VariableExpressionError`]: crate::CompositionError::VariableExpressionError
    pub fn expression(
        anchor: LayerId,
        asset: impl Into<String>,
        target: ReferenceTarget,
        layer_offset: LayerOffset,
    ) -> Self {
        Self {
            layer: anchor,
            target,
            asset: Some(asset.into()),
            layer_offset,
            custom_data: Vec::new(),
            deferred: false,
        }
    }

    /// Creates a reference or payload, authored in `anchor`, whose asset path
    /// `asset` the importer leaves for composition to resolve
    /// ([`ReferenceSource::Asset`]).
    ///
    /// An importer may defer an arc that composition might never follow,
    /// such as one inside a variant branch, so that opening a stage reads
    /// only the layers its selections reach. The arc targets no layer stack
    /// as authored ([`Reference::is_unresolved`]): composition asks the
    /// store for `asset` relative to `anchor`
    /// ([`LayerStore::asset_availability`]) and follows the arc to the layer
    /// the host loaded. An asset the host confirmed missing is reported as
    /// [`CompositionError::UnresolvedAsset`]; one the host has not examined
    /// contributes nothing yet and is listed by
    /// [`Stage::asset_requests`](crate::Stage::asset_requests), for the host
    /// to load and compose again.
    ///
    /// Spec: AOUSD Core §10.3.2.1 (references), §10.3.2.2 (payloads),
    /// §10.3.2.5 (only the selected variant contributes). OpenUSD opens the
    /// layer of each arc it composes, in `_EvalRefOrPayloadArcs`
    /// (`pxr/usd/pcp/primIndex.cpp`).
    ///
    /// [`CompositionError::UnresolvedAsset`]: crate::CompositionError::UnresolvedAsset
    pub fn deferred(
        anchor: LayerId,
        asset: impl Into<String>,
        target: ReferenceTarget,
        layer_offset: LayerOffset,
    ) -> Self {
        Self {
            layer: anchor,
            target,
            asset: Some(asset.into()),
            layer_offset,
            custom_data: Vec::new(),
            deferred: true,
        }
    }

    /// Returns `true` when this arc's asset path is a variable expression
    /// (see [`Reference::expression`]).
    #[must_use]
    pub fn is_expression(&self) -> bool {
        self.asset
            .as_deref()
            .is_some_and(crate::variable_expression::is_expression)
    }

    /// Returns `true` when this arc targets no layer stack as authored: its
    /// asset path could not be resolved (see [`Reference::unresolved`]), it
    /// is a variable expression that composition has yet to evaluate
    /// ([`Reference::is_expression`]), or the importer deferred it
    /// ([`Reference::deferred`]).
    #[must_use]
    pub fn is_unresolved(&self) -> bool {
        self.layer == LayerId::UNRESOLVED || self.deferred || self.is_expression()
    }

    /// Returns the root layer of the layer stack this arc targets as the
    /// store resolves it: its layer, or for a deferred arc
    /// ([`Reference::deferred`]) the layer `store` records for its asset
    /// ([`LayerStore::asset_layer`]), `None` while it records none.
    pub(crate) fn stored_target_layer(&self, store: &dyn LayerStore) -> Option<LayerId> {
        if self.deferred {
            store.asset_layer(self.layer, self.asset.as_deref().unwrap_or_default())
        } else {
            Some(self.layer)
        }
    }

    /// Returns the prim path this arc targets in the layer stack rooted at
    /// its [`ReferenceSource::Layer`]: the authored path, or the path named by that
    /// layer's `defaultPrim` for a [`ReferenceTarget::DefaultPrim`] target.
    ///
    /// Returns `None` when the arc's asset is unresolved
    /// ([`Reference::is_unresolved`]), or when the target is `DefaultPrim`
    /// and the layer is not in `store` or has no usable `defaultPrim` (see
    /// [`Layer::default_prim_path`]). A returned path need not have a prim
    /// spec.
    ///
    /// Spec: AOUSD Core §10.3.2.1 (an omitted prim path assumes the
    /// `defaultPrim` of the specified layer).
    pub fn target_path(&self, store: &dyn LayerStore) -> Option<PathId> {
        if self.is_unresolved() {
            return None;
        }
        match self.target {
            ReferenceTarget::Prim(path) => Some(path),
            ReferenceTarget::DefaultPrim => {
                let default_prim = store.layer(self.layer)?.default_prim?;
                let value = String::from(store.tokens().resolve(default_prim));
                let segments: Vec<TokenId> = default_prim_names(&value)?
                    .into_iter()
                    .map(|name| store.tokens().intern(name))
                    .collect();
                Some(store.paths().intern(Path::root().join(&segments)))
            }
        }
    }
}

/// Opinions for a prim at a path.
///
/// The fields most prim specs author are held inline. Those few author
/// (inherits and specializes, variant sets and selections, reorder
/// statements and the variant branch a spec is authored in) are held out
/// of line in a [`RarePrimFields`], allocated once one of them is
/// authored: read them through the accessors of the same names, which
/// read as empty when none is authored, and author them through
/// [`PrimSpec::rare_mut`].
#[derive(Clone, Debug, Default)]
#[doc(alias = "SdfPrimSpec")]
pub struct PrimSpec {
    /// The prim specifier (`def`, `over`, or `class`).
    ///
    /// Spec: AOUSD Core §7.6 (specifier field), §12.2.1 (specifier resolution).
    pub specifier: Option<Specifier>,
    /// The prim type name (e.g. `Xform`, `Mesh`, `Scope`).
    ///
    /// Type name resolution uses strongest-defining-opinion-wins: the first
    /// opinion (in strength order) with a non-`None` type name determines the
    /// composed type.
    ///
    /// Spec: AOUSD Core §7.6 (typeName field), §12.2.3 (type name resolution).
    pub type_name: Option<TokenId>,
    /// Authored metadata fields not modeled by a dedicated member, in
    /// authored order: for example `kind`, `apiSchemas`, `hidden`,
    /// `customData`, `assetInfo`, `displayName`, `documentation` and
    /// `comment`.
    ///
    /// Spec: AOUSD Core §7.6.2 (prim spec fields).
    pub fields: Vec<FieldEntry>,
    /// Authored property specs, in authored order (`propertyChildren`).
    ///
    /// Spec: AOUSD Core §7.6.2.2.2 (`propertyChildren`), §7.3.7.
    pub properties: Vec<PropertyEntry>,
    /// Authored child prim names in this layer, in file order.
    ///
    /// This is used as a deterministic baseline for child ordering. Child
    /// ordering is then further refined by applying `prim_order` (`reorder
    /// nameChildren`) opinions across the prim stack.
    ///
    /// Spec: AOUSD Core §11 (stage population) and supplemental suite child
    /// ordering tests (e.g. `BasicListEditingWithInherits_root`).
    pub authored_children: Vec<TokenId>,
    /// References arcs (a `ListOp` chain across the layer stack).
    pub references: SparseListOp<Reference>,
    /// Payloads arcs (a `ListOp` chain across the layer stack).
    ///
    /// Payloads are structurally identical to references but support deferred
    /// loading. When loaded, they behave like references with the same namespace
    /// mapping. Their position in LIVERPS is between References and Specializes.
    ///
    /// Spec: AOUSD Core §10 (payloads arc, §5.1.22).
    pub payloads: SparseListOp<Reference>,
    /// Whether this prim is instanceable.
    ///
    /// When `true` and the prim has a direct composition arc that contributes
    /// specs (a reference, payload, inherit, specialize or variant),
    /// descendant local opinions are stripped — only opinions from composition
    /// arc targets survive. This enables prototype sharing for identical
    /// composition structures.
    ///
    /// Spec: AOUSD Core §11 (instancing), §5.1.14 (instanceable).
    pub instanceable: Option<bool>,
    /// Whether this prim is active.
    ///
    /// When `false`, the prim stays on the composed stage but all its
    /// namespace descendants are excluded from it. The strongest opinion
    /// wins.
    ///
    /// Spec: AOUSD Core §7.6 (active metadata), §11 (stage population).
    pub active: Option<bool>,
    /// The rarely authored fields, `None` until one is authored. Crate
    /// code borrows it directly where it needs another field mutably at
    /// the same time.
    pub(crate) rare: Option<Box<RarePrimFields>>,
}

/// The fields of a [`PrimSpec`] few prim specs author, held out of line
/// so that a prim spec authoring none of them does not carry their
/// storage.
///
/// A spec allocates them once one is authored ([`PrimSpec::rare_mut`]);
/// fields emptied again stay allocated and read, and compare, as
/// unauthored.
///
/// Spec: AOUSD Core §7.6.2 (prim spec fields).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RarePrimFields {
    /// Inherits arcs (a `ListOp` chain across the layer stack).
    ///
    /// Spec: AOUSD Core §10 (inherits arc), with ordering via §12.4 (`ListOps`).
    pub inherits: SparseListOp<PathId>,
    /// Specializes arcs (a `ListOp` chain across the layer stack).
    ///
    /// Specializes is similar to inherits but sits at the weakest position in
    /// LIVERPS. Unlike references, specializes propagates through all levels of
    /// referencing.
    ///
    /// Spec: AOUSD Core §10 (specializes arc, §5.1.33), with ordering via §12.4 (`ListOps`).
    pub specializes: SparseListOp<PathId>,
    /// Authored variant selections (set -> chosen variant).
    pub variant_selections: VariantSelections,
    /// Authored variant sets of this prim spec (`/P{v=}`), keyed by set
    /// name, in the order they were added (OpenUSD's
    /// `variantSetChildren`). Sets nested in a branch belong to that branch's
    /// [`VariantSpec::variant_sets`]; [`PrimSpec::variant_branches`] walks
    /// them all.
    ///
    /// Spec: AOUSD Core §7.3.6 (prim specs contain variant set specs).
    pub variant_sets: VariantSets,
    /// The `variantSetNames` list op of this prim spec (`variantSets` in
    /// USDA), as authored.
    ///
    /// Composition evaluates only the sets a site lists: the list ops of
    /// its specs applied weakest to strongest across the layer stack. A
    /// variant set spec in [`PrimSpec::variant_sets`] that no list names
    /// contributes nothing, and a listed set without one contributes no
    /// opinions. The composed order is the evaluation order of the sets.
    ///
    /// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`), §12.4 (list ops),
    /// §10.5 (variant selection). OpenUSD: `PcpComposeSiteVariantSets` in
    /// `pxr/usd/pcp/composeSite.cpp`.
    pub variant_set_names: SparseListOp<TokenId>,
    /// Authored property ordering (`reorder properties = [...]`).
    ///
    /// OpenUSD sorts composed property names and then applies the strongest
    /// `propertyOrder` opinion (`UsdPrim::ApplyPropertyOrder` in
    /// `pxr/usd/usd/prim.cpp`).
    pub property_order: Option<Vec<TokenId>>,
    /// Optional child ordering (aka `primOrder` in the supplemental suite).
    ///
    /// This is used during stage population to produce deterministic, authored
    /// child ordering (rather than purely lexicographic ordering).
    ///
    /// Spec: AOUSD Core §11 (stage population), plus the supplemental
    /// parser’s `primOrder` field (`reorder nameChildren = [...]`).
    pub prim_order: Option<Vec<TokenId>>,
    /// Variant selections required to reach this concrete prim spec in its
    /// defining layer.
    ///
    /// This preserves composed provenance for prims authored beneath variant
    /// branches so descendant local opinions can retain their variant-qualified
    /// source identity.
    pub outer_variant_sites: Vec<VariantSelectionSite>,
}

/// Compares the authored opinions: rare fields allocated but emptied
/// compare equal to rare fields never authored.
impl PartialEq for PrimSpec {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            specifier,
            type_name,
            fields,
            properties,
            authored_children,
            references,
            payloads,
            instanceable,
            active,
            rare,
        } = self;
        let rare_eq = match (rare.as_deref(), other.rare.as_deref()) {
            (Some(a), Some(b)) => a == b,
            (Some(only), None) | (None, Some(only)) => only.is_empty(),
            (None, None) => true,
        };
        *specifier == other.specifier
            && *type_name == other.type_name
            && *fields == other.fields
            && *properties == other.properties
            && *authored_children == other.authored_children
            && *references == other.references
            && *payloads == other.payloads
            && *instanceable == other.instanceable
            && *active == other.active
            && rare_eq
    }
}

impl RarePrimFields {
    /// Whether none of the fields is authored: each reads as it does on a
    /// prim spec that never allocated them.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let Self {
            inherits,
            specializes,
            variant_selections,
            variant_sets,
            variant_set_names,
            property_order,
            prim_order,
            outer_variant_sites,
        } = self;
        inherits.is_empty()
            && specializes.is_empty()
            && variant_selections.is_empty()
            && variant_sets.is_empty()
            && variant_set_names.is_empty()
            && property_order.is_none()
            && prim_order.is_none()
            && outer_variant_sites.is_empty()
    }
}

/// No variant sets, for a prim spec authoring none.
static NO_VARIANT_SETS: VariantSets = VariantSets::new();

/// An empty path list op, for a prim spec authoring no inherits or
/// specializes.
const NO_PATHS: &ListOp<PathId> = &ListOp::new();

/// An empty token list op, for a prim spec authoring no `variantSetNames`.
const NO_TOKENS: &ListOp<TokenId> = &ListOp::new();

impl PrimSpec {
    /// [`Layer::defer_arcs_to`] for this spec's arcs, those of its variant
    /// branches included, authored in `anchor`.
    fn defer_arcs_to(&mut self, anchor: LayerId, layers: &SortedSet<LayerId>) {
        defer_list_arcs(&mut self.references, anchor, layers);
        defer_list_arcs(&mut self.payloads, anchor, layers);
        if let Some(rare) = self.rare.as_deref_mut() {
            defer_variant_arcs(&mut rare.variant_sets, anchor, layers);
        }
    }

    /// The rarely authored fields, if this spec has allocated them: `None`
    /// when it authors none of them (see [`RarePrimFields`]).
    #[inline]
    #[must_use]
    pub fn rare(&self) -> Option<&RarePrimFields> {
        self.rare.as_deref()
    }

    /// The rarely authored fields to author into, allocated first if this
    /// spec has none.
    #[inline]
    pub fn rare_mut(&mut self) -> &mut RarePrimFields {
        self.rare.get_or_insert_with(Box::default)
    }

    /// The rarely authored fields to edit in place, if this spec has
    /// allocated them: `None`, and no allocation, otherwise. Edits that
    /// only remove or rewrite opinions use this rather than
    /// [`Self::rare_mut`].
    #[inline]
    pub fn authored_rare_mut(&mut self) -> Option<&mut RarePrimFields> {
        self.rare.as_deref_mut()
    }

    /// Inherits arcs (a `ListOp` chain across the layer stack), empty when
    /// none is authored.
    ///
    /// Spec: AOUSD Core §10 (inherits arc), with ordering via §12.4 (`ListOps`).
    #[inline]
    #[must_use]
    pub fn inherits(&self) -> &ListOp<PathId> {
        self.rare.as_deref().map_or(NO_PATHS, |rare| &rare.inherits)
    }

    /// Specializes arcs (a `ListOp` chain across the layer stack), empty
    /// when none is authored.
    ///
    /// Spec: AOUSD Core §10 (specializes arc, §5.1.33), with ordering via §12.4 (`ListOps`).
    #[inline]
    #[must_use]
    pub fn specializes(&self) -> &ListOp<PathId> {
        self.rare
            .as_deref()
            .map_or(NO_PATHS, |rare| &rare.specializes)
    }

    /// The authored variant selections (set -> chosen variant), `None` when
    /// none is authored.
    ///
    /// Unlike the other accessors this does not read as an empty map: a
    /// hash map has no empty value to borrow without allocating one.
    #[inline]
    #[must_use]
    pub fn variant_selections(&self) -> Option<&VariantSelections> {
        self.rare
            .as_deref()
            .map(|rare| &rare.variant_selections)
            .filter(|selections| !selections.is_empty())
    }

    /// The variant authored as selected in `set`, if any.
    #[inline]
    #[must_use]
    pub fn variant_selection(&self, set: TokenId) -> Option<TokenId> {
        self.rare
            .as_deref()
            .and_then(|rare| rare.variant_selections.get(set))
    }

    /// The variant sets of this prim spec (see
    /// [`RarePrimFields::variant_sets`]), empty when none is authored.
    ///
    /// Spec: AOUSD Core §7.3.6 (prim specs contain variant set specs).
    #[inline]
    #[must_use]
    pub fn variant_sets(&self) -> &VariantSets {
        self.rare
            .as_deref()
            .map_or(&NO_VARIANT_SETS, |rare| &rare.variant_sets)
    }

    /// The `variantSetNames` list op of this prim spec (see
    /// [`RarePrimFields::variant_set_names`]), empty when none is authored.
    ///
    /// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`).
    #[inline]
    #[must_use]
    pub fn variant_set_names(&self) -> &ListOp<TokenId> {
        self.rare
            .as_deref()
            .map_or(NO_TOKENS, |rare| &rare.variant_set_names)
    }

    /// The authored property ordering (`reorder properties = [...]`), if
    /// any.
    ///
    /// OpenUSD sorts composed property names and then applies the strongest
    /// `propertyOrder` opinion (`UsdPrim::ApplyPropertyOrder` in
    /// `pxr/usd/usd/prim.cpp`).
    #[inline]
    #[must_use]
    pub fn property_order(&self) -> Option<&[TokenId]> {
        self.rare.as_deref()?.property_order.as_deref()
    }

    /// The authored child ordering (`reorder nameChildren = [...]`), if
    /// any.
    ///
    /// Spec: AOUSD Core §11 (stage population), plus the supplemental
    /// parser’s `primOrder` field.
    #[inline]
    #[must_use]
    pub fn prim_order(&self) -> Option<&[TokenId]> {
        self.rare.as_deref()?.prim_order.as_deref()
    }

    /// The variant selections required to reach this prim spec in its
    /// defining layer, outermost first: empty for a spec outside variant
    /// branches (see [`RarePrimFields::outer_variant_sites`]).
    #[inline]
    #[must_use]
    pub fn outer_variant_sites(&self) -> &[VariantSelectionSite] {
        self.rare
            .as_deref()
            .map_or(&[], |rare| &rare.outer_variant_sites)
    }

    /// Sets the authored child ordering (`reorder nameChildren`; builder,
    /// consuming); see [`Self::prim_order`].
    pub fn with_prim_order(mut self, order: Vec<TokenId>) -> Self {
        self.rare_mut().prim_order = Some(order);
        self
    }

    /// Sets the variant branch this prim spec is authored in (builder,
    /// consuming); see [`Self::outer_variant_sites`].
    pub fn with_outer_variant_sites(mut self, sites: Vec<VariantSelectionSite>) -> Self {
        if !sites.is_empty() || self.rare.is_some() {
            self.rare_mut().outer_variant_sites = sites;
        }
        self
    }
}

impl PrimSpec {
    /// Creates a prim spec with `specifier = def`.
    pub fn def() -> Self {
        Self {
            specifier: Some(Specifier::Def),
            ..Self::default()
        }
    }

    /// Creates a prim spec with `specifier = over`.
    pub fn over() -> Self {
        Self {
            specifier: Some(Specifier::Over),
            ..Self::default()
        }
    }

    /// Creates a prim spec with `specifier = class`.
    pub fn class() -> Self {
        Self {
            specifier: Some(Specifier::Class),
            ..Self::default()
        }
    }

    /// Sets the prim type name (builder, consuming).
    ///
    /// Spec: AOUSD Core §7.6 (typeName field).
    pub fn with_type_name(mut self, type_name: TokenId) -> Self {
        self.type_name = Some(type_name);
        self
    }

    /// Inserts or replaces a field value, returning `&mut Self` for chaining.
    pub fn set_field(&mut self, token: TokenId, value: impl Into<FieldValue>) -> &mut Self {
        entries::set_field(&mut self.fields, token, value.into());
        self
    }

    /// Inserts or replaces a field value (builder, consuming).
    pub fn with_field(mut self, token: TokenId, value: impl Into<FieldValue>) -> Self {
        entries::set_field(&mut self.fields, token, value.into());
        self
    }

    /// Returns an authored metadata field, if present.
    #[must_use]
    pub fn field(&self, token: TokenId) -> Option<&FieldValue> {
        entries::field(&self.fields, token)
    }

    /// Inserts or replaces a property spec, returning `&mut Self` for
    /// chaining. A replaced property keeps its authored position.
    pub fn set_property(&mut self, name: TokenId, spec: PropertySpec) -> &mut Self {
        entries::set_property(&mut self.properties, name, spec);
        self
    }

    /// Inserts or replaces a property spec (builder, consuming).
    pub fn with_property(mut self, name: TokenId, spec: PropertySpec) -> Self {
        entries::set_property(&mut self.properties, name, spec);
        self
    }

    /// Returns the authored property named `name`, if present.
    #[must_use]
    pub fn property(&self, name: TokenId) -> Option<&PropertySpec> {
        entries::property(&self.properties, name)
    }

    /// Returns the authored property named `name` mutably, if present.
    pub fn property_mut(&mut self, name: TokenId) -> Option<&mut PropertySpec> {
        entries::property_mut(&mut self.properties, name)
    }

    /// Removes the property named `name`, returning its spec.
    pub fn remove_property(&mut self, name: TokenId) -> Option<PropertySpec> {
        entries::remove_property(&mut self.properties, name)
    }

    /// Appends a reference arc.
    pub fn add_reference(&mut self, reference: Reference) -> &mut Self {
        self.references.make_mut().append.push(reference);
        self
    }

    /// Appends a reference arc (builder, consuming).
    pub fn with_reference(mut self, reference: Reference) -> Self {
        self.references.make_mut().append.push(reference);
        self
    }

    /// Appends an inherit arc.
    pub fn add_inherit(&mut self, path: PathId) -> &mut Self {
        self.rare_mut().inherits.make_mut().append.push(path);
        self
    }

    /// Appends an inherit arc (builder, consuming).
    pub fn with_inherit(mut self, path: PathId) -> Self {
        self.rare_mut().inherits.make_mut().append.push(path);
        self
    }

    /// Appends a payload arc.
    pub fn add_payload(&mut self, payload: Reference) -> &mut Self {
        self.payloads.make_mut().append.push(payload);
        self
    }

    /// Appends a payload arc (builder, consuming).
    pub fn with_payload(mut self, payload: Reference) -> Self {
        self.payloads.make_mut().append.push(payload);
        self
    }

    /// Appends a specialize arc.
    pub fn add_specialize(&mut self, path: PathId) -> &mut Self {
        self.rare_mut().specializes.make_mut().append.push(path);
        self
    }

    /// Appends a specialize arc (builder, consuming).
    pub fn with_specialize(mut self, path: PathId) -> Self {
        self.rare_mut().specializes.make_mut().append.push(path);
        self
    }

    /// Sets the authored children list (builder, consuming).
    pub fn with_children(mut self, children: Vec<TokenId>) -> Self {
        self.authored_children = children;
        self
    }

    /// Marks this prim as instanceable (or not).
    pub fn with_instanceable(mut self, instanceable: bool) -> Self {
        self.instanceable = Some(instanceable);
        self
    }

    /// Marks this prim as active (or not).
    ///
    /// When `false`, the prim stays on the composed stage but all its
    /// namespace descendants are excluded from it.
    ///
    /// Spec: AOUSD Core §7.6 (active metadata).
    pub fn with_active(mut self, active: bool) -> Self {
        self.active = Some(active);
        self
    }

    /// Iterates every variant spec of this prim spec, those of the variant
    /// sets nested in a branch included, each before the sets nested in
    /// it.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs may contain variant set
    /// specs).
    pub fn variant_branches(&self) -> VariantBranches<'_> {
        VariantBranches::new(self.variant_sets(), None)
    }

    /// Iterates the variant specs `selections` (set → variant) selects:
    /// the selected branch of each of this prim spec's sets, then of each
    /// set nested in a selected branch. A branch whose enclosing branch is
    /// not selected is not visited, whatever its own set selects.
    ///
    /// Spec: AOUSD Core §10.3.2.5 (only the selected variant contributes).
    pub fn selected_variant_branches<'a>(
        &'a self,
        selections: &'a VariantSelections,
    ) -> VariantBranches<'a> {
        VariantBranches::new(self.variant_sets(), Some(selections))
    }

    /// Returns the variant spec at `chain` (outermost first) below this
    /// prim spec: `[(a, x), (b, y)]` names `{a=x}{b=y}`. `None` for an
    /// empty chain or one this prim spec does not author.
    #[must_use]
    pub fn variant_spec(&self, chain: &[(TokenId, TokenId)]) -> Option<&VariantSpec> {
        variant_spec_in(self.variant_sets(), chain)
    }

    /// Returns the variant spec at `chain` mutably (see
    /// [`PrimSpec::variant_spec`]).
    pub fn variant_spec_mut(&mut self, chain: &[(TokenId, TokenId)]) -> Option<&mut VariantSpec> {
        variant_spec_in_mut(&mut self.authored_rare_mut()?.variant_sets, chain)
    }

    /// Returns the variant sets held at `chain` below this prim spec, with
    /// the `variantSetNames` list op of the spec holding them: this prim
    /// spec's own for an empty chain, otherwise those nested in the variant
    /// spec it names.
    #[must_use]
    pub fn variant_sets_in(
        &self,
        chain: &[(TokenId, TokenId)],
    ) -> Option<(&VariantSets, &ListOp<TokenId>)> {
        if chain.is_empty() {
            return Some((self.variant_sets(), self.variant_set_names()));
        }
        let spec = self.variant_spec(chain)?;
        Some((&spec.variant_sets, &spec.variant_set_names))
    }
}

/// Splits a `defaultPrim` value into the prim names of the path it names,
/// none for `.` (the pseudo-root), or returns `None` when it does not name
/// a prim path (see [`Layer::default_prim_path`]).
pub(crate) fn default_prim_names(value: &str) -> Option<Vec<&str>> {
    if value == "." {
        return Some(Vec::new());
    }
    let relative = value.strip_prefix('/').unwrap_or(value);
    if relative.is_empty() {
        return None;
    }
    let names: Vec<&str> = relative.split('/').collect();
    names
        .iter()
        .all(|name| crate::ident::is_identifier(name))
        .then_some(names)
}

/// The prim specs of a layer inside variant branches, by prim path
/// ([`Layer::variant_prims`]): for each path, one spec per branch that
/// authors it, each identified by its [`PrimSpec::outer_variant_sites`].
///
/// Paths come in no particular order; [`Layer::prim_specs_in_order`] lists
/// every spec in namespace order. Two views are equal when they hold the
/// same specs at the same paths, in the same order at each path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VariantPrims<'a>(&'a HashMap<PathId, Vec<PrimSpec>>);

impl<'a> VariantPrims<'a> {
    /// The specs at `path`, one per branch that authors it.
    #[must_use]
    pub fn get(self, path: &PathId) -> Option<&'a [PrimSpec]> {
        self.0.get(path).map(Vec::as_slice)
    }

    /// The number of paths.
    #[must_use]
    pub fn len(self) -> usize {
        self.0.len()
    }

    /// Whether no variant branch authors a prim spec.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// The paths and their specs, in no particular order.
    pub fn iter(self) -> impl ExactSizeIterator<Item = (&'a PathId, &'a [PrimSpec])> {
        self.0.iter().map(|(path, specs)| (path, specs.as_slice()))
    }

    /// The paths, in no particular order.
    pub fn keys(self) -> impl ExactSizeIterator<Item = &'a PathId> {
        self.0.keys()
    }

    /// The specs at each path, in no particular order of paths.
    pub fn values(self) -> impl ExactSizeIterator<Item = &'a [PrimSpec]> {
        self.0.values().map(Vec::as_slice)
    }
}

/// The prim specs of a layer outside variant branches, keyed by prim path
/// ([`Layer::prims`]), read and changed as a map of them.
///
/// Each spec stays where it was placed until it is removed: a layer
/// growing to more paths moves no spec, and a reader placing a spec it
/// built moves none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerPrims {
    specs: HashMap<PathId, Box<PrimSpec>>,
}

/// An iterator over the paths and specs of a [`LayerPrims`], in no
/// particular order.
#[derive(Clone, Debug)]
pub struct LayerPrimsIter<'a>(hashbrown::hash_map::Iter<'a, PathId, Box<PrimSpec>>);

impl<'a> Iterator for LayerPrimsIter<'a> {
    type Item = (&'a PathId, &'a PrimSpec);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(path, spec)| (path, &**spec))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for LayerPrimsIter<'_> {}

impl core::iter::FusedIterator for LayerPrimsIter<'_> {}

/// An iterator over the paths and specs of a [`LayerPrims`], for editing,
/// in no particular order.
#[derive(Debug)]
pub struct LayerPrimsIterMut<'a>(hashbrown::hash_map::IterMut<'a, PathId, Box<PrimSpec>>);

impl<'a> Iterator for LayerPrimsIterMut<'a> {
    type Item = (&'a PathId, &'a mut PrimSpec);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(path, spec)| (path, &mut **spec))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for LayerPrimsIterMut<'_> {}

impl core::iter::FusedIterator for LayerPrimsIterMut<'_> {}

/// The paths and specs a [`LayerPrims`] held, in no particular order.
#[derive(Debug)]
pub struct LayerPrimsIntoIter(hashbrown::hash_map::IntoIter<PathId, Box<PrimSpec>>);

impl Iterator for LayerPrimsIntoIter {
    type Item = (PathId, PrimSpec);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(path, spec)| (path, *spec))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for LayerPrimsIntoIter {}

impl core::iter::FusedIterator for LayerPrimsIntoIter {}

impl LayerPrims {
    /// The spec at `path`, if there is one.
    #[must_use]
    pub fn get(&self, path: &PathId) -> Option<&PrimSpec> {
        self.specs.get(path).map(|spec| &**spec)
    }

    /// The spec at `path` for editing, if there is one.
    pub fn get_mut(&mut self, path: &PathId) -> Option<&mut PrimSpec> {
        self.specs.get_mut(path).map(|spec| &mut **spec)
    }

    /// Whether a spec is at `path`.
    #[must_use]
    pub fn contains_key(&self, path: &PathId) -> bool {
        self.specs.contains_key(path)
    }

    /// The number of specs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// Whether there are no specs.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// The paths and specs, in no particular order.
    pub fn iter(&self) -> LayerPrimsIter<'_> {
        LayerPrimsIter(self.specs.iter())
    }

    /// The paths and specs for editing, in no particular order.
    pub fn iter_mut(&mut self) -> LayerPrimsIterMut<'_> {
        LayerPrimsIterMut(self.specs.iter_mut())
    }

    /// Consumes the map and yields each path and its boxed spec in no
    /// particular order. Pass these pairs to [`Layer::insert_prims`] to
    /// transfer specs without moving them out of their allocations.
    ///
    /// As with [`Layer::prims`], this covers only the primary specs.
    /// Paths and tokens must still belong to the destination's interners.
    pub fn into_boxed_iter(self) -> impl ExactSizeIterator<Item = (PathId, Box<PrimSpec>)> {
        self.specs.into_iter()
    }

    /// The paths, in no particular order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &PathId> {
        self.specs.keys()
    }

    /// The specs, in no particular order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &PrimSpec> {
        self.specs.values().map(|spec| &**spec)
    }

    /// The specs for editing, in no particular order.
    pub fn values_mut(&mut self) -> impl ExactSizeIterator<Item = &mut PrimSpec> {
        self.specs.values_mut().map(|spec| &mut **spec)
    }

    /// Places `spec` at `path`, returning the spec it replaces.
    pub fn insert(&mut self, path: PathId, spec: PrimSpec) -> Option<PrimSpec> {
        self.insert_boxed(path, Box::new(spec)).map(|spec| *spec)
    }

    /// Removes the spec at `path`, returning it.
    pub fn remove(&mut self, path: &PathId) -> Option<PrimSpec> {
        self.remove_boxed(path).map(|spec| *spec)
    }

    /// Keeps only the specs `keep` accepts.
    pub fn retain(&mut self, mut keep: impl FnMut(&PathId, &mut PrimSpec) -> bool) {
        self.specs.retain(|path, spec| keep(path, spec));
    }

    /// Removes every spec.
    pub fn clear(&mut self) {
        self.specs.clear();
    }

    /// Makes room for `additional` more specs.
    pub fn reserve(&mut self, additional: usize) {
        self.specs.reserve(additional);
    }

    /// [`LayerPrims::insert`], moving the spec where it is.
    pub(crate) fn insert_boxed(
        &mut self,
        path: PathId,
        spec: Box<PrimSpec>,
    ) -> Option<Box<PrimSpec>> {
        self.specs.insert(path, spec)
    }

    /// [`LayerPrims::remove`], leaving the spec where it is.
    pub(crate) fn remove_boxed(&mut self, path: &PathId) -> Option<Box<PrimSpec>> {
        self.specs.remove(path)
    }

    /// The map entry at `path`.
    pub(crate) fn entry(
        &mut self,
        path: PathId,
    ) -> hashbrown::hash_map::Entry<'_, PathId, Box<PrimSpec>, hashbrown::DefaultHashBuilder> {
        self.specs.entry(path)
    }
}

impl<'a> IntoIterator for &'a LayerPrims {
    type Item = (&'a PathId, &'a PrimSpec);
    type IntoIter = LayerPrimsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for LayerPrims {
    type Item = (PathId, PrimSpec);
    type IntoIter = LayerPrimsIntoIter;

    fn into_iter(self) -> Self::IntoIter {
        LayerPrimsIntoIter(self.specs.into_iter())
    }
}

impl<'a> IntoIterator for &'a mut LayerPrims {
    type Item = (&'a PathId, &'a mut PrimSpec);
    type IntoIter = LayerPrimsIterMut<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl core::ops::Index<&PathId> for LayerPrims {
    type Output = PrimSpec;

    fn index(&self, path: &PathId) -> &PrimSpec {
        self.get(path).expect("no prim spec at the path")
    }
}

/// A document layer.
///
/// Its content is read through accessors such as [`Layer::prims`] and
/// changed only through methods, each recording its change (see
/// [`Layer::generation`]), so a live stage drawing on the layer sees every
/// edit.
///
/// Two layers are equal when their content is: the [`Layer::generation`]
/// and [`Layer::structural_generation`] counters are not compared.
#[derive(Clone, Debug)]
#[doc(alias = "SdfLayer")]
pub struct Layer {
    /// Stable identifier for this layer.
    pub(crate) id: LayerId,
    /// Ordered sublayer includes. The layer itself is always stronger than its sublayers.
    pub(crate) sublayers: Vec<SublayerEntry>,
    /// How many `subLayerOffsets` the layer was read with, when that is
    /// not its number of sublayers (see [`Layer::unpaired_sublayer_offsets`]).
    pub(crate) unpaired_sublayer_offsets: Option<usize>,
    /// The authored `defaultPrim` token: the prim that references and
    /// payloads with no authored prim path target in this layer.
    ///
    /// The token is kept as authored, so a value that names no prim path is
    /// still visible; [`Layer::default_prim_path`] converts it.
    ///
    /// Spec: AOUSD Core §7.6.1.2.3 (`defaultPrim`), §10.3.2.1 (references).
    pub(crate) default_prim: Option<TokenId>,
    /// All other authored layer metadata, in authored order: for example
    /// `upAxis`, `metersPerUnit`, `timeCodesPerSecond`, `framesPerSecond`,
    /// `startTimeCode`, `endTimeCode`, `customLayerData`, `documentation`
    /// and `comment`.
    ///
    /// Spec: AOUSD Core §7.6.1 (layer spec fields), §12.2.7 (layer metadata
    /// is read from the root layer, not composed).
    pub(crate) metadata: Vec<FieldEntry>,
    /// The authored `layerRelocates` entries, in authored order, or `None`
    /// when the layer authors no `layerRelocates` field. An authored but
    /// empty field (`relocates = {}`) is kept, as OpenUSD keeps it
    /// (`SdfLayer::HasRelocates`).
    ///
    /// Spec: AOUSD Core §7.6.1.2.4 (`layerRelocates`), §10.3.2.6
    /// (relocates are computed per layer stack from every layer's entries).
    pub(crate) relocates: Option<Vec<Relocate>>,
    /// Prim specs keyed by prim path.
    ///
    /// Each path holds one spec here: the spec authored outside any variant
    /// branch if there is one, otherwise the first spec ingested for it.
    /// Specs authored for the same path inside other variant branches are
    /// kept in [`Layer::variant_prims`]; see [`Layer::prim_specs`].
    pub(crate) prims: LayerPrims,
    /// Further prim specs at a path already in [`Layer::prims`], each
    /// authored inside a different variant branch and identified by its
    /// [`PrimSpec::outer_variant_sites`].
    ///
    /// Branches of one variant set may author the same descendant
    /// (`/Model{lod=high}Geom` and `/Model{lod=low}Geom`); each branch keeps
    /// its own spec so composition can use the selected one.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs contain their own prim specs),
    /// §10.5 (only the selected variant contributes).
    pub(crate) variant_prims: HashMap<PathId, Vec<PrimSpec>>,
    /// Counts the edits made to this layer (see [`Layer::generation`]).
    pub(crate) generation: u64,
    /// Counts the edits that may change namespace or arcs (see
    /// [`Layer::structural_generation`]).
    pub(crate) structure: u64,
    pub(crate) change_history: crate::change_history::History<LayerChange>,
    /// The [`Layer::generation`] at which a reader found that no prim spec
    /// authors a reference or payload ([`Layer::note_no_reference_arcs`]);
    /// stale, and so unused, once the layer changes.
    pub(crate) no_reference_arcs: Option<u64>,
}

/// Authored paths in one change. Most editing methods touch exactly one.
#[derive(Clone, Debug)]
pub(crate) enum ChangedPaths {
    Unknown,
    One(PathId),
    Batch(Vec<PathId>),
}

impl From<Option<Vec<PathId>>> for ChangedPaths {
    fn from(paths: Option<Vec<PathId>>) -> Self {
        match paths {
            None => Self::Unknown,
            Some(v) => match v.as_slice() {
                [path] => Self::One(*path),
                _ => Self::Batch(v),
            },
        }
    }
}

impl ChangedPaths {
    fn as_slice(&self) -> Option<&[PathId]> {
        match self {
            Self::Unknown => None,
            Self::One(path) => Some(core::slice::from_ref(path)),
            Self::Batch(paths) => Some(paths),
        }
    }
}

/// Bounded authored evidence, independent of each stage's synchronization cursor.
#[derive(Clone, Debug)]
pub(crate) struct LayerChange {
    generation: u64,
    paths: ChangedPaths,
    /// Changed prims whose specs only support existing children, as an
    /// inert `over` created for an edit beneath it does: their own prim
    /// indexes change, not the namespace beneath them (see
    /// [`Layer::changed_supports_since`]).
    scope_ignored: Vec<PathId>,
    /// Whether the batch changed only the layers the layer's sublayers are
    /// bound to (see [`Layer::changed_layer_stack_only_since`]).
    layer_stack: bool,
}
impl crate::change_history::Record for LayerChange {
    fn revision(&self) -> u64 {
        self.generation
    }
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + match &self.paths {
                ChangedPaths::Batch(paths) => paths.capacity() * size_of::<PathId>(),
                _ => 0,
            }
            + self.scope_ignored.capacity() * size_of::<PathId>()
    }
    fn items(&self) -> usize {
        self.paths.as_slice().map_or(0, <[_]>::len)
    }
}

impl PartialEq for Layer {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            id,
            sublayers,
            unpaired_sublayer_offsets,
            default_prim,
            metadata,
            prims,
            variant_prims,
            relocates,
            generation: _,
            structure: _,
            change_history: _,
            no_reference_arcs: _,
        } = self;
        *id == other.id
            && *sublayers == other.sublayers
            && *unpaired_sublayer_offsets == other.unpaired_sublayer_offsets
            && *default_prim == other.default_prim
            && *metadata == other.metadata
            && *prims == other.prims
            && *variant_prims == other.variant_prims
            && *relocates == other.relocates
    }
}

impl Layer {
    /// Rewrites every layer id this layer stores through `map`: its own
    /// [`Layer::id`], its sublayers', and those of the references and
    /// payloads of its prim and variant specs, nested variants included.
    ///
    /// A reader that numbers layers in another order than it reads them
    /// renumbers them with this; mapping a layer to
    /// [`LayerId::UNRESOLVED`] makes its arcs unresolved, keeping their
    /// asset paths. Records a structural change of the whole layer.
    pub fn map_layer_ids(&mut self, map: impl Fn(LayerId) -> LayerId) {
        fn arcs(op: &mut ListOp<Reference>, map: &dyn Fn(LayerId) -> LayerId) {
            for arc in op.lists_mut().flatten() {
                arc.layer = map(arc.layer);
            }
        }
        fn variant_sets(sets: &mut VariantSets, map: &dyn Fn(LayerId) -> LayerId) {
            for variant in sets.values_mut().flat_map(|set| set.variants.values_mut()) {
                if let Some(op) = variant.references.get_mut() {
                    arcs(op, map);
                }
                if let Some(op) = variant.payloads.get_mut() {
                    arcs(op, map);
                }
                variant_sets(&mut variant.variant_sets, map);
            }
        }
        // Renumbering changes no spec's arcs: a layer known to author none
        // stays known to, and its specs need no visit.
        let without_arcs = self.known_without_reference_arcs();
        self.touch_structure();
        self.id = map(self.id);
        for sublayer in &mut self.sublayers {
            sublayer.layer = map(sublayer.layer);
        }
        if without_arcs {
            self.no_reference_arcs = Some(self.generation);
            return;
        }
        let specs = self
            .prims
            .values_mut()
            .chain(self.variant_prims.values_mut().flatten());
        for spec in specs {
            if let Some(op) = spec.references.get_mut() {
                arcs(op, &map);
            }
            if let Some(op) = spec.payloads.get_mut() {
                arcs(op, &map);
            }
            if let Some(rare) = spec.authored_rare_mut() {
                variant_sets(&mut rare.variant_sets, &map);
            }
        }
    }

    /// Creates an empty layer with no sublayers or prims.
    pub fn new(id: LayerId) -> Self {
        Self {
            id,
            sublayers: Vec::new(),
            unpaired_sublayer_offsets: None,
            default_prim: None,
            metadata: Vec::new(),
            relocates: None,
            prims: LayerPrims::default(),
            variant_prims: HashMap::new(),
            generation: 0,
            structure: 0,
            change_history: crate::change_history::History::default(),
            no_reference_arcs: None,
        }
    }

    /// Records that no prim spec of this layer, in or out of a variant
    /// branch, authors a reference or payload, as the layer now is.
    ///
    /// A reader that ingested none says so after building the layer, so
    /// the passes that visit every spec's arcs ([`Layer::map_layer_ids`],
    /// a loader looking for asset paths authored as expressions) can skip
    /// the visit. The note lapses with the layer's next change
    /// ([`Layer::generation`]): an edit, a replaced spec, a reload.
    pub fn note_no_reference_arcs(&mut self) {
        debug_assert!(
            !self.authors_reference_arcs_in_specs(),
            "a layer noted as authoring no reference or payload authors one"
        );
        self.no_reference_arcs = Some(self.generation);
    }

    /// Whether this layer is known to author no reference or payload in
    /// any prim spec: a reader noted so ([`Layer::note_no_reference_arcs`])
    /// and the layer has not changed since. `false` says nothing either
    /// way.
    #[must_use]
    pub fn known_without_reference_arcs(&self) -> bool {
        self.no_reference_arcs == Some(self.generation)
    }

    /// Whether some prim spec, in or out of a variant branch, authors a
    /// reference or payload, found by visiting every spec.
    fn authors_reference_arcs_in_specs(&self) -> bool {
        fn arcs(references: &ListOp<Reference>, payloads: &ListOp<Reference>) -> bool {
            !references.is_empty() || !payloads.is_empty()
        }
        fn in_sets(sets: &VariantSets) -> bool {
            sets.values()
                .flat_map(|set| set.variants.values())
                .any(|variant| {
                    arcs(&variant.references, &variant.payloads) || in_sets(&variant.variant_sets)
                })
        }
        self.prims
            .values()
            .chain(self.variant_prims.values().flatten())
            .any(|spec| arcs(&spec.references, &spec.payloads) || in_sets(spec.variant_sets()))
    }

    /// Returns this layer's stable identifier in its store.
    #[must_use]
    pub fn id(&self) -> LayerId {
        self.id
    }

    /// Returns the ordered sublayer includes, strongest first. The layer
    /// itself is always stronger than its sublayers.
    ///
    /// Spec: AOUSD Core §7.6.1.2.1 (`subLayers`), §7.6.1.2.2
    /// (`subLayerOffsets`), §10.3.1 (sublayers).
    /// OpenUSD: `SdfLayer::GetSubLayerPaths` and `GetSubLayerOffsets`.
    #[must_use]
    pub fn sublayers(&self) -> &[SublayerEntry] {
        &self.sublayers
    }

    /// Returns the sublayer includes for editing.
    ///
    /// Records a structural change of the whole layer (see
    /// [`Layer::structural_generation`]): sublayers change the layer stack.
    /// Each sublayer then has its own offset again, so this clears
    /// [`Layer::unpaired_sublayer_offsets`].
    pub fn sublayers_mut(&mut self) -> &mut Vec<SublayerEntry> {
        self.touch_structure();
        self.unpaired_sublayer_offsets = None;
        &mut self.sublayers
    }

    /// How many `subLayerOffsets` the layer was read with, when that is
    /// not its number of sublayers; `None` when they pair.
    ///
    /// Only a USDC layer can author the two fields apart. OpenUSD 26.11
    /// then gives every sublayer the identity offset and reports
    /// `PcpErrorInvalidSublayerAndOffsetCount` (`_BuildLayerStack`,
    /// `pxr/usd/pcp/layerStack.cpp`); a reader does the same here, and
    /// composition reports [`InvalidSublayerAndOffsetCount`] for each layer
    /// stack holding the layer.
    ///
    /// Spec: AOUSD Core §7.6.1.2.2 (`subLayerOffsets` parallels
    /// `subLayers`), §12.3.2.1 (sublayer offsets).
    ///
    /// [`InvalidSublayerAndOffsetCount`]: crate::InvalidSublayerAndOffsetCount
    #[must_use]
    pub fn unpaired_sublayer_offsets(&self) -> Option<usize> {
        self.unpaired_sublayer_offsets
    }

    /// Records how many `subLayerOffsets` a reader found for this layer's
    /// sublayers, when that is not their number (see
    /// [`Layer::unpaired_sublayer_offsets`]); `None` when they pair.
    pub fn set_unpaired_sublayer_offsets(&mut self, offsets: Option<usize>) -> &mut Self {
        self.touch_structure();
        self.unpaired_sublayer_offsets = offsets;
        self
    }

    /// Returns the authored `defaultPrim` token: the prim that references
    /// and payloads with no authored prim path target in this layer.
    ///
    /// The token is kept as authored, so a value that names no prim path is
    /// still visible; [`Layer::default_prim_path`] converts it.
    ///
    /// Spec: AOUSD Core §7.6.1.2.3 (`defaultPrim`), §10.3.2.1 (references).
    /// OpenUSD: `SdfLayer::GetDefaultPrim`.
    #[must_use]
    pub fn default_prim(&self) -> Option<TokenId> {
        self.default_prim
    }

    /// Authors (`Some`) or clears (`None`) the `defaultPrim` token.
    ///
    /// Records a structural change of the whole layer: arcs into this layer
    /// may target a different prim.
    ///
    /// Spec: AOUSD Core §7.6.1.2.3 (`defaultPrim`). OpenUSD:
    /// `SdfLayer::SetDefaultPrim` and `ClearDefaultPrim`.
    pub fn set_default_prim(&mut self, default_prim: Option<TokenId>) {
        self.touch_structure();
        self.default_prim = default_prim;
    }

    /// Returns every other authored layer metadata field, in authored
    /// order: for example `upAxis`, `metersPerUnit`, `timeCodesPerSecond`,
    /// `framesPerSecond`, `startTimeCode`, `endTimeCode`,
    /// `customLayerData`, `documentation` and `comment`.
    /// [`Layer::metadata`] looks one field up.
    ///
    /// Spec: AOUSD Core §7.6.1 (layer spec fields), §12.2.7 (layer metadata
    /// is read from the root layer, not composed).
    #[must_use]
    pub fn metadata_fields(&self) -> &[FieldEntry] {
        &self.metadata
    }

    /// Returns the layer metadata fields for editing.
    ///
    /// Records a structural change of the whole layer, as
    /// [`Layer::set_metadata`] does.
    pub fn metadata_fields_mut(&mut self) -> &mut Vec<FieldEntry> {
        self.touch_structure();
        &mut self.metadata
    }

    /// Returns the authored `layerRelocates` entries, in authored order.
    ///
    /// Spec: AOUSD Core §7.6.1.2.4 (`layerRelocates`), §10.3.2.6
    /// (relocates are computed per layer stack from every layer's entries).
    /// OpenUSD: `SdfLayer::GetRelocates`.
    /// Empty when the layer authors no `layerRelocates` field, or an
    /// empty one ([`Layer::has_relocates`] tells them apart).
    #[must_use]
    pub fn relocates(&self) -> &[Relocate] {
        self.relocates.as_deref().unwrap_or_default()
    }

    /// Whether the layer authors a `layerRelocates` field, even an empty
    /// one.
    ///
    /// Spec: AOUSD Core §7.6.1.2.4 (`layerRelocates`). OpenUSD:
    /// `SdfLayer::HasRelocates`.
    #[must_use]
    pub fn has_relocates(&self) -> bool {
        self.relocates.is_some()
    }

    /// Returns the `layerRelocates` entries for editing, authoring the
    /// field (empty) when the layer has none.
    ///
    /// Records a structural change of the whole layer: relocates move
    /// namespace across the layer stack.
    pub fn relocates_mut(&mut self) -> &mut Vec<Relocate> {
        self.touch_structure();
        self.relocates.get_or_insert_with(Vec::new)
    }

    /// Removes the `layerRelocates` field. OpenUSD:
    /// `SdfLayer::ClearRelocates`.
    ///
    /// Records a structural change of the whole layer.
    pub fn clear_relocates(&mut self) {
        self.touch_structure();
        self.relocates = None;
    }

    /// Returns the prim specs keyed by prim path.
    ///
    /// Each path holds one spec here: the spec authored outside any variant
    /// branch if there is one, otherwise the first spec ingested for it.
    /// Specs authored for the same path inside other variant branches are
    /// in [`Layer::variant_prims`]; [`Layer::prim_specs`] visits both.
    #[must_use]
    pub fn prims(&self) -> &LayerPrims {
        &self.prims
    }

    /// Returns the [`Layer::prims`] spec at `path`, if this layer authors
    /// one.
    ///
    /// OpenUSD: `SdfLayer::GetPrimAtPath` for a path without variant
    /// selections.
    #[must_use]
    pub fn prim(&self, path: PathId) -> Option<&PrimSpec> {
        self.prims.get(&path)
    }

    /// Returns the [`Layer::prims`] spec at `path` for editing, if this
    /// layer authors one.
    ///
    /// Records a structural change confined to `path` when the spec exists:
    /// the caller may change its children, arcs or variant sets as well as
    /// its opinions.
    pub fn prim_mut(&mut self, path: PathId) -> Option<&mut PrimSpec> {
        if self.prims.contains_key(&path) {
            self.record_change(true, ChangedPaths::One(path));
        }
        self.prims.get_mut(&path)
    }

    /// Removes the [`Layer::prims`] spec at `path` and returns it; specs of
    /// other variant branches at `path` ([`Layer::variant_prims`]) stay.
    ///
    /// Records a structural change confined to `path` when a spec was
    /// removed. This removes one spec only: its parent's child list and
    /// the specs beneath it are left as they are.
    pub fn remove_prim(&mut self, path: PathId) -> Option<PrimSpec> {
        let removed = self.prims.remove(&path)?;
        self.record_change(true, ChangedPaths::One(path));
        Some(removed)
    }

    /// Returns the prim specs for bulk editing, as a reader building a
    /// layer does.
    ///
    /// Records a structural change of the whole layer, which composes a
    /// live stage drawing on it anew; [`Layer::prim_mut`],
    /// [`Layer::insert_prim`] and [`Layer::remove_prim`] record changes
    /// confined to one path.
    pub fn prims_mut(&mut self) -> &mut LayerPrims {
        self.touch_structure();
        &mut self.prims
    }

    /// Returns the further prim specs at paths already in [`Layer::prims`],
    /// each authored inside a different variant branch and identified by
    /// its [`PrimSpec::outer_variant_sites`].
    ///
    /// Branches of one variant set may author the same descendant
    /// (`/Model{lod=high}Geom` and `/Model{lod=low}Geom`); each branch keeps
    /// its own spec so composition can use the selected one.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs contain their own prim specs),
    /// §10.5 (only the selected variant contributes).
    #[must_use]
    pub fn variant_prims(&self) -> VariantPrims<'_> {
        VariantPrims(&self.variant_prims)
    }

    /// Every prim spec of this layer, those inside variant branches
    /// included, in namespace order: by path ([`PathInterner::cmp_paths`],
    /// parents before children), the spec outside any branch first at each
    /// path, then branch specs by their enclosing selections. The order
    /// depends only on the layer's content, not on how it was built. Each
    /// spec's properties keep their authored order
    /// ([`PrimSpec::properties`]); sort them by name for an order that does
    /// not depend on authoring either.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs contain their own prim
    /// specs), §8 (namespace).
    #[must_use]
    pub fn prim_specs_in_order(
        &self,
        paths: &PathInterner,
        tokens: &TokenInterner,
    ) -> Vec<(PathId, &PrimSpec)> {
        let mut specs: Vec<(PathId, &PrimSpec)> = self
            .prims
            .iter()
            .map(|(path, spec)| (*path, spec))
            .chain(
                self.variant_prims
                    .iter()
                    .flat_map(|(path, specs)| specs.iter().map(move |spec| (*path, spec))),
            )
            .collect();
        let site = |spec: &PrimSpec| {
            spec.outer_variant_sites()
                .iter()
                .map(|s| {
                    (
                        paths.resolve(s.host_path).depth(),
                        tokens.resolve(s.set),
                        tokens.resolve(s.variant),
                    )
                })
                .collect::<Vec<_>>()
        };
        sort::sort_by(&mut specs, |(a, x), (b, y)| {
            paths
                .cmp_paths(*a, *b, tokens)
                .then_with(|| site(x).cmp(&site(y)))
        });
        specs
    }

    /// The layer's time rate: authored `timeCodesPerSecond`, otherwise
    /// `framesPerSecond`, otherwise 24. This is a layer-local value; composition
    /// converts child-layer time into parent time through their rate ratio.
    ///
    /// Returns authored numerical metadata as given. Hosts can validate rates
    /// before composition; this accessor does not sanitize invalid opinions.
    /// Spec: AOUSD Core §7.6.1 (layer metadata), §12.3.2.1 (layer time).
    /// OpenUSD: `SdfLayer::GetTimeCodesPerSecond`.
    #[must_use]
    pub fn time_codes_per_second(&self, tokens: &TokenInterner) -> f64 {
        let rate = |name| {
            let field = entries::field(&self.metadata, tokens.lookup(name)?)?;
            match field {
                FieldValue::Value(Value::Double(v)) => Some(*v),
                FieldValue::Value(Value::Float(v)) => Some(f64::from(*v)),
                FieldValue::Value(Value::Int(v)) => Some(f64::from(*v)),
                _ => None,
            }
        };
        rate("timeCodesPerSecond")
            .or_else(|| rate("framesPerSecond"))
            .unwrap_or(24.0)
    }

    /// Returns this layer's generation: a counter that every edit made
    /// through the layer's own methods moves forward.
    ///
    /// A host records the generation when it prepares an edit and checks it
    /// when it applies the edit, so an edit prepared against content that
    /// has changed since fails even when the value it would overwrite is
    /// back to what it was.
    ///
    /// The count only moves forward and is not part of the layer's content:
    /// it is not saved, and [`PartialEq`] ignores it.
    ///
    /// Every mutating method records its change, so no edit can bypass the
    /// counter: the `_mut` accessors record theirs before handing out the
    /// reference. Changes confined to known prim paths
    /// ([`Layer::prim_mut`], [`Layer::insert_prim`], [`Layer::property_mut`]
    /// and the like) keep those paths for independently synchronized live
    /// stages; the default budget retains up to 64 such batches and 1 MiB.
    /// Unscoped changes ([`Layer::prims_mut`], [`Layer::touch`]) and expired
    /// history conservatively invalidate the stage.
    ///
    /// OpenUSD reports the same edits as `SdfNotice::LayersDidChange`.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Changes this layer's authored-evidence retention budget and evicts old
    /// evidence immediately. A stage behind the retained history recovers through
    /// conservative recomposition when synchronized; layer content is unchanged.
    pub fn set_change_history_budget(&mut self, budget: crate::ChangeHistoryBudget) {
        self.change_history.set_budget(budget);
    }
    /// Forgets the authored evidence retained so far, as a reader does once
    /// it has built a layer from a file: its edits built the layer before
    /// any stage could see it, so no stage needs them. A stage that did see
    /// an older generation of the layer recovers through conservative
    /// recomposition, as after any history expiry; layer content and
    /// generations are unchanged.
    pub fn forget_change_history(&mut self) {
        self.change_history.clear();
    }
    /// Current authored-evidence budget.
    pub fn change_history_budget(&self) -> crate::ChangeHistoryBudget {
        self.change_history.budget()
    }
    /// Authored-evidence memory and cumulative retention work.
    pub fn change_history_stats(&self) -> crate::ChangeHistoryStats {
        self.change_history.stats()
    }

    /// Returns this layer's structural generation: a counter that the
    /// edits made through the layer's own methods move forward when they
    /// may change more than opinion values: add or remove prim specs,
    /// child lists, composition arcs, variant sets or layer metadata.
    ///
    /// Every edit that moves it also moves [`Layer::generation`]. A stage
    /// that finds only [`Layer::generation`] moved can recompose the prims
    /// drawing on the layer; one that finds this moved must recompose its
    /// namespace.
    ///
    /// OpenUSD tells these apart in `SdfChangeList` entries: a spec added or
    /// removed, or a composition field changed, is a significant change that
    /// resyncs prims; a field value change only changes the prims' info.
    #[must_use]
    pub fn structural_generation(&self) -> u64 {
        self.structure
    }

    /// Moves [`Layer::generation`] and [`Layer::structural_generation`]
    /// forward, recording an edit of unknown kind.
    ///
    /// The layer's mutating methods record their own changes; this is for
    /// a host that wants every stage drawing on the layer to compose it
    /// anew, as if all of it had changed.
    pub fn touch(&mut self) {
        self.touch_structure();
    }

    /// Moves both counters forward, for an edit that may change namespace
    /// or arcs.
    pub(crate) fn touch_structure(&mut self) {
        self.record_change(true, None);
    }

    /// Records an atomic authored batch. Unknown edits invalidate history precision.
    pub(crate) fn record_change(&mut self, structural: bool, paths: impl Into<ChangedPaths>) {
        self.record_scoped_change(structural, paths.into(), Vec::new());
    }

    /// Records an atomic authored batch whose changed prims `scope_ignored`
    /// (among `paths`) only support existing children.
    pub(crate) fn record_scoped_change(
        &mut self,
        structural: bool,
        paths: ChangedPaths,
        scope_ignored: Vec<PathId>,
    ) {
        self.generation += 1;
        self.structure += u64::from(structural);
        self.change_history.record(LayerChange {
            generation: self.generation,
            paths,
            scope_ignored,
            layer_stack: false,
        });
    }

    /// Records a structural batch that changed only the layers the layer's
    /// sublayers are bound to, as binding an asset path a sublayer names
    /// does: the layer stacks holding the layer gain or lose those layers,
    /// and nothing else of it changed. Its prim evidence is unknown, as
    /// for [`Self::touch_structure`], to readers that do not ask
    /// [`Self::changed_layer_stack_only_since`].
    pub(crate) fn record_layer_stack_change(&mut self) {
        self.generation += 1;
        self.structure += 1;
        self.change_history.record(LayerChange {
            generation: self.generation,
            paths: ChangedPaths::Unknown,
            scope_ignored: Vec::new(),
            layer_stack: true,
        });
    }

    /// Whether every batch since `generation` changed only the layers the
    /// layer's sublayers are bound to ([`Self::record_layer_stack_change`]),
    /// and at least one did; false after history expiry.
    pub(crate) fn changed_layer_stack_only_since(&self, generation: u64) -> bool {
        generation < self.generation
            && self
                .change_history
                .front()
                .is_some_and(|front| front.generation <= generation + 1)
            && self
                .change_history
                .iter()
                .filter(|change| change.generation > generation)
                .all(|change| change.layer_stack)
    }

    /// Complete authored prim evidence, or None after unknown writes/history expiry.
    pub(crate) fn changed_paths_since(&self, generation: u64) -> Option<Vec<PathId>> {
        self.changed_paths(generation, false)
    }

    pub(crate) fn changed_scopes_since(&self, generation: u64) -> Option<Vec<PathId>> {
        self.changed_paths(generation, true)
    }

    /// The changed prims since `generation` whose specs only support
    /// existing children, left out of [`Self::changed_scopes_since`]: their
    /// own prim indexes change, the namespace beneath them does not. None
    /// after unknown writes or history expiry.
    pub(crate) fn changed_supports_since(&self, generation: u64) -> Option<Vec<PathId>> {
        self.changed_paths(generation, true)?;
        let mut paths: Vec<PathId> = self
            .change_history
            .iter()
            .filter(|c| c.generation > generation)
            .flat_map(|c| c.scope_ignored.iter().copied())
            .collect();
        sort::sort_unstable(&mut paths);
        paths.dedup();
        Some(paths)
    }

    fn changed_paths(&self, generation: u64, scoped: bool) -> Option<Vec<PathId>> {
        if generation == self.generation {
            return Some(Vec::new());
        }
        if generation > self.generation || self.change_history.front()?.generation > generation + 1
        {
            return None;
        }
        let mut paths = Vec::new();
        for change in self
            .change_history
            .iter()
            .filter(|c| c.generation > generation)
        {
            paths.extend(
                change
                    .paths
                    .as_slice()?
                    .iter()
                    .copied()
                    .filter(|p| !scoped || !change.scope_ignored.contains(p)),
            );
        }
        sort::sort_unstable(&mut paths);
        paths.dedup();
        Some(paths)
    }

    /// Inserts a prim spec at the given path, replacing the spec authored in
    /// the same variant branch context ([`PrimSpec::outer_variant_sites`]).
    ///
    /// A spec from a different branch context is kept next to the existing
    /// one (see [`Layer::variant_prims`]) instead of replacing it; a spec
    /// authored outside any variant branch takes the [`Layer::prims`] slot.
    pub fn insert_prim(&mut self, path: PathId, spec: PrimSpec) {
        self.record_change(true, ChangedPaths::One(path));
        self.place_prim(path, Box::new(spec));
    }

    /// Inserts each of `specs` as [`Layer::insert_prim`] does, as one
    /// change: the layer's generation advances once, recording every path.
    /// A format reading a whole layer inserts its specs this way, so the
    /// prim map grows once, to the number of specs, rather than as they
    /// arrive, and the layer's history holds one change for the read. A
    /// boxed spec stays where it is. See [`LayerPrims::into_boxed_iter`].
    pub fn insert_prims<S: Into<Box<PrimSpec>>>(
        &mut self,
        specs: impl IntoIterator<Item = (PathId, S)>,
    ) {
        let specs = specs.into_iter();
        // Grown once, by as many specs as may come: a reader filtering
        // its specs knows only that many.
        let (fewest, most) = specs.size_hint();
        let most = most.unwrap_or(fewest);
        self.prims.reserve(most);
        let mut paths = Vec::with_capacity(most);
        for (path, spec) in specs {
            paths.push(path);
            self.place_prim(path, spec.into());
        }
        if !paths.is_empty() {
            self.record_change(true, Some(paths));
        }
    }

    /// Places `spec` at `path` as [`Layer::insert_prim`] does, recording no
    /// change.
    fn place_prim(&mut self, path: PathId, spec: Box<PrimSpec>) {
        // One lookup: a read places every spec of a layer this way.
        let mut slot = match self.prims.entry(path) {
            hashbrown::hash_map::Entry::Vacant(slot) => {
                slot.insert(spec);
                return;
            }
            hashbrown::hash_map::Entry::Occupied(slot) => slot,
        };
        if slot.get().outer_variant_sites() == spec.outer_variant_sites() {
            slot.insert(spec);
        } else if !spec.outer_variant_sites().is_empty() {
            insert_branch_spec(self.variant_prims.entry(path).or_default(), *spec);
        } else {
            let displaced = slot.insert(spec);
            insert_branch_spec(self.variant_prims.entry(path).or_default(), *displaced);
        }
    }

    /// Inserts `spec` at the prim path `path` as [`Layer::insert_prim`] does,
    /// and lists its name after its parent's children when they do not list
    /// it yet. A missing parent spec is created as an `over` (the
    /// pseudo-root's holding children alone) and listed in turn.
    ///
    /// A layer built outside a store, as a file format builds one, keeps the
    /// namespace its specs describe this way, so it can be written: a spec
    /// its parent does not list has no place in a USDA or USDC layer.
    /// Specs inside variant branches go through [`Layer::insert_prim`].
    ///
    /// OpenUSD: `SdfCreatePrimInLayer` and `SdfPrimSpec::New`. AOUSD Core
    /// §7 (prim specs and their children).
    pub fn define_prim(&mut self, path: PathId, spec: PrimSpec, paths: &PathInterner) {
        self.insert_prim(path, spec);
        let mut child = path;
        while let Some(parent) = paths.parent(child) {
            let Some(name) = paths.resolve(child).leaf() else {
                return;
            };
            let created = !self.prims.contains_key(&parent);
            if created {
                let specifier = paths.parent(parent).map(|_| Specifier::Over);
                self.insert_prim(
                    parent,
                    PrimSpec {
                        specifier,
                        ..PrimSpec::default()
                    },
                );
            }
            let parent_spec = self.prims.get_mut(&parent).expect("inserted above");
            if parent_spec.authored_children.contains(&name) {
                return;
            }
            parent_spec.authored_children.push(name);
            self.record_change(true, ChangedPaths::One(parent));
            if !created {
                return;
            }
            child = parent;
        }
    }

    /// Returns the absolute prim path named by [`Layer::default_prim`], or
    /// `None` when `defaultPrim` is not authored or is not a prim path.
    ///
    /// The token is a root prim name (`Model`) or a prim path, either
    /// absolute (`/Model/Geo`) or relative to the pseudo-root (`Model/Geo`),
    /// or `.`, which names the pseudo-root (`/`). Every name must be an
    /// identifier ([`crate::ident::is_identifier`]), so property paths, `..`
    /// and other `.` components, and `/` itself are not prim paths.
    ///
    /// A path through a variant selection (`Model{v=x}Geo`) is `None` too:
    /// OpenUSD converts it to the variant path `/Model{v=x}Geo`, which a
    /// [`Path`] cannot hold and which names no prim on a stage.
    ///
    /// Spec: AOUSD Core §7.6.1.2.3 ("If it starts with /, it is already an
    /// absolute path. Otherwise, it's a path relative to /"). OpenUSD:
    /// `SdfLayer::ConvertDefaultPrimTokenToPath` (`pxr/usd/sdf/layer.cpp`).
    ///
    /// ```
    /// use layerstack::{Layer, LayerId, TokenInterner};
    ///
    /// let mut tokens = TokenInterner::default();
    /// let mut layer = Layer::new(LayerId(1));
    /// layer.set_default_prim(Some(tokens.intern("Model/Geo")));
    /// let path = layer.default_prim_path(&mut tokens).unwrap();
    /// assert_eq!(path.display(&tokens), "/Model/Geo");
    ///
    /// layer.set_default_prim(Some(tokens.intern("Model.attr")));
    /// assert!(layer.default_prim_path(&mut tokens).is_none());
    /// ```
    pub fn default_prim_path(&self, tokens: &TokenInterner) -> Option<Path> {
        let value = String::from(tokens.resolve(self.default_prim?));
        let segments: Vec<TokenId> = default_prim_names(&value)?
            .into_iter()
            .map(|name| tokens.intern(name))
            .collect();
        Some(Path::root().join(&segments))
    }

    /// Makes this layer's arcs and sublayers that name one of `layers` by
    /// id, and author an asset path, resolve through the store's bindings
    /// instead ([`Reference::deferred`], [`SublayerEntry::unresolved`]),
    /// recording no change: they keep their asset paths, and compose the
    /// same while the bindings name the same layers
    /// ([`InMemoryStore::release_layers`]).
    pub(crate) fn defer_arcs_to(&mut self, layers: &SortedSet<LayerId>) {
        let anchor = self.id;
        for sublayer in &mut self.sublayers {
            if sublayer.asset_path.is_some() && layers.contains(&sublayer.layer) {
                sublayer.layer = LayerId::UNRESOLVED;
            }
        }
        for (_, spec) in self.prims.iter_mut() {
            spec.defer_arcs_to(anchor, layers);
        }
        for specs in self.variant_prims.values_mut() {
            for spec in specs {
                spec.defer_arcs_to(anchor, layers);
            }
        }
    }

    /// Whether an arc composition has yet to resolve names `asset`: an
    /// unresolved sublayer (or one authored as an expression), or a
    /// deferred reference or payload of a prim or variant spec.
    fn names_deferred_asset(&self, asset: &str) -> bool {
        if self.sublayers.iter().any(|sublayer| {
            sublayer.is_unresolved()
                && (sublayer.is_expression() || sublayer.asset_path.as_deref() == Some(asset))
        }) {
            return true;
        }
        let asset = crate::asset::FormatArgs::strip(asset);
        let names = |op: &ListOp<Reference>| {
            op.items().any(|arc| {
                arc.deferred
                    && arc
                        .asset
                        .as_deref()
                        .is_some_and(|named| crate::asset::FormatArgs::strip(named) == asset)
            })
        };
        self.prims
            .values()
            .chain(self.variant_prims.values().flatten())
            .any(|spec| {
                names(&spec.references)
                    || names(&spec.payloads)
                    || spec.variant_branches().any(|branch| {
                        names(&branch.spec.references) || names(&branch.spec.payloads)
                    })
            })
    }

    /// Whether every one of `assets` is named by a sublayer bound to no
    /// layer yet, and by no deferred arc: binding them changes the layer
    /// stacks holding this layer alone.
    fn names_only_as_sublayers(&self, assets: &[&str]) -> bool {
        let sublayer_named = |asset: &str| {
            self.sublayers.iter().any(|sublayer| {
                sublayer.is_unresolved()
                    && !sublayer.is_expression()
                    && sublayer.asset_path.as_deref() == Some(asset)
            })
        };
        if !assets.iter().all(|asset| sublayer_named(asset)) {
            return false;
        }
        let assets: Vec<&str> = assets
            .iter()
            .map(|asset| crate::asset::FormatArgs::strip(asset))
            .collect();
        let named = |op: &ListOp<Reference>| {
            op.items().any(|arc| {
                arc.deferred
                    && arc.asset.as_deref().is_some_and(|asset| {
                        assets.contains(&crate::asset::FormatArgs::strip(asset))
                    })
            })
        };
        !self
            .prims
            .values()
            .chain(self.variant_prims.values().flatten())
            .any(|spec| {
                named(&spec.references)
                    || named(&spec.payloads)
                    || spec.variant_branches().any(|branch| {
                        named(&branch.spec.references) || named(&branch.spec.payloads)
                    })
            })
    }

    /// Returns the paths of the prim specs whose deferred references or
    /// payloads ([`Reference::deferred`]) name one of `assets`, in their own
    /// lists or in their variant branches, sorted; `None` when some asset
    /// is named by no deferred arc, whose binding no prim path bounds, or
    /// may be one of the layer's sublayers by asset path
    /// ([`SublayerEntry::unresolved`]), whose binding changes the layer
    /// stacks holding the layer.
    fn deferred_arc_paths(&self, assets: &[&str]) -> Option<Vec<PathId>> {
        if self.known_without_reference_arcs()
            || self.sublayers.iter().any(|sublayer| {
                sublayer.is_unresolved()
                    && (sublayer.is_expression()
                        || sublayer
                            .asset_path
                            .as_deref()
                            .is_some_and(|asset| assets.contains(&asset)))
            })
        {
            return None;
        }
        // A dynamic payload asks for its asset with the arguments
        // composition gave it (`crate::dynamic_format`): an arc names the
        // assets of its path whatever their arguments.
        let assets: Vec<&str> = assets
            .iter()
            .map(|asset| crate::asset::FormatArgs::strip(asset))
            .collect();
        let mut named = alloc::vec![false; assets.len()];
        let mut names = |op: &ListOp<Reference>| {
            let mut any = false;
            for arc in op.items().filter(|arc| arc.deferred) {
                let Some(asset) = arc.asset.as_deref() else {
                    continue;
                };
                let asset = crate::asset::FormatArgs::strip(asset);
                for (at, wanted) in assets.iter().enumerate() {
                    if *wanted == asset {
                        named[at] = true;
                        any = true;
                    }
                }
            }
            any
        };
        let mut paths: Vec<PathId> = Vec::new();
        let specs = self.prims.iter().chain(
            self.variant_prims
                .iter()
                .flat_map(|(path, specs)| specs.iter().map(move |spec| (path, spec))),
        );
        for (path, spec) in specs {
            // Every list is visited, so each asset any of them names is
            // counted.
            let mut found = names(&spec.references);
            found |= names(&spec.payloads);
            for branch in spec.variant_branches() {
                found |= names(&branch.spec.references);
                found |= names(&branch.spec.payloads);
            }
            if found {
                paths.push(*path);
            }
        }
        if !named.iter().all(|named| *named) {
            return None;
        }
        sort::sort_unstable(&mut paths);
        paths.dedup();
        Some(paths)
    }

    /// Returns every prim spec this layer authors at `path`: the
    /// [`Layer::prims`] spec, then those of other variant branches.
    pub fn prim_specs(&self, path: PathId) -> impl Iterator<Item = &PrimSpec> {
        self.prims
            .get(&path)
            .into_iter()
            .chain(self.variant_prims.get(&path).into_iter().flatten())
    }

    /// Returns the prim spec at `path` authored in the variant branch
    /// context `sites` (empty for a spec outside any branch).
    #[must_use]
    pub fn prim_spec_in(&self, path: PathId, sites: &[VariantSelectionSite]) -> Option<&PrimSpec> {
        self.prim_specs(path)
            .find(|spec| spec.outer_variant_sites() == sites)
    }

    /// Returns the prim specs at `path` authored directly inside the
    /// variant branch `branch`: those whose innermost enclosing selection
    /// ([`PrimSpec::outer_variant_sites`]) is `branch`, whatever branches
    /// enclose it in turn.
    ///
    /// For a child `C` of the prim hosting `branch` this is the spec at
    /// `/P{v=x}C` (and, for a variant set nested in another branch of `P`,
    /// at `/P{a=y}{v=x}C`); for a deeper descendant it is the spec at
    /// `/P{v=x}C/G`.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs contain prim specs).
    pub fn branch_prim_specs(
        &self,
        path: PathId,
        branch: VariantSelectionSite,
    ) -> impl Iterator<Item = &PrimSpec> {
        self.prim_specs(path)
            .filter(move |spec| spec.outer_variant_sites().last() == Some(&branch))
    }

    /// Returns the prim specs at `path` authored directly in a branch of
    /// `host`'s variant sets (the innermost of their
    /// [`PrimSpec::outer_variant_sites`] is hosted on `host`) whose every
    /// enclosing branch hosted on `host` `selections` (set → variant, for
    /// `host`) selects.
    ///
    /// A variant set nested in another branch of `host` may reuse its branch
    /// names under several outer branches (`/P{a=x}{b=y}C` and
    /// `/P{a=z}{b=y}C`); only the spec whose outer branches are selected
    /// too is returned, never one selected by its innermost branch alone.
    /// Branches hosted on other prims (`/A{v=x}P{a=y}C` has one on `/A`) are
    /// not checked here; callers check them against those hosts'
    /// selections.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs may contain variant set
    /// specs), §10.3.2.5 (only the selected variant contributes).
    pub fn selected_branch_prim_specs<'a>(
        &'a self,
        path: PathId,
        host: PathId,
        selections: &'a VariantSelections,
    ) -> impl Iterator<Item = &'a PrimSpec> {
        self.prim_specs(path).filter(move |spec| {
            spec.outer_variant_sites()
                .last()
                .is_some_and(|site| site.host_path == host)
                && spec
                    .outer_variant_sites()
                    .iter()
                    .filter(|site| site.host_path == host)
                    .all(|site| selections.get(site.set) == Some(site.variant))
        })
    }

    /// Returns the prim spec a composed opinion source names: the spec at
    /// `lookup_path` whose variant branch context matches every variant
    /// selection in `spec_path` enclosing that prim.
    ///
    /// Selections on the prim itself (`/P{v=b}`) name one of that spec's
    /// variants, not another spec, so they do not take part. When no spec
    /// has exactly that context (for example a source whose spec path was
    /// remapped across an arc), the [`Layer::prims`] spec is returned.
    ///
    /// Spec: AOUSD Core §7.3.6, §10.5.
    pub(crate) fn source_prim_spec(
        &self,
        lookup_path: PathId,
        spec_path: &SpecPath,
        paths: &PathInterner,
    ) -> Option<&PrimSpec> {
        if self.variant_prims.get(&lookup_path).is_none() {
            return self.prims.get(&lookup_path);
        }
        self.branch_prim_spec(lookup_path, spec_path, paths)
            .or_else(|| self.prims.get(&lookup_path))
    }

    /// Returns the prim spec at `lookup_path` authored in exactly the
    /// variant branch context the selections in `spec_path` enclosing that
    /// prim name, or `None` when this layer authors none there.
    ///
    /// Unlike [`Layer::source_prim_spec`] this never falls back to another
    /// branch's spec: a spec path outside any branch names only a spec
    /// outside any branch, and `/P{v=b}C` only the spec the branch `v=b`
    /// of `/P` holds.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs contain their own prim
    /// specs), §10.3.2.5 (only the selected variant contributes).
    pub(crate) fn branch_prim_spec(
        &self,
        lookup_path: PathId,
        spec_path: &SpecPath,
        paths: &PathInterner,
    ) -> Option<&PrimSpec> {
        if !spec_path.has_variant_selections() {
            return self.prim_spec_in(lookup_path, &[]);
        }
        let depth = paths.resolve(lookup_path).depth();
        let sites: Vec<_> = spec_path
            .variant_selection_sites()
            .take_while(|site| paths.resolve(site.host_path).depth() < depth)
            .collect();
        self.prim_spec_in(lookup_path, &sites)
    }

    /// Returns the variant spec at the variant-qualified `spec_path`
    /// (`/P{a=x}`, `/P{a=x}{b=y}`, or `/A{v=x}P{a=y}` for a set on a prim
    /// inside a branch), or `None` when this layer authors none there or
    /// `spec_path` does not end in a variant selection. A property suffix
    /// is ignored.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs may contain variant set
    /// specs), §7.6.7 (variant specs). OpenUSD addresses each `SdfVariantSpec`
    /// by such a path (`SdfPath::IsPrimVariantSelectionPath`,
    /// `pxr/usd/sdf/variantSpec.h`).
    #[must_use]
    pub fn variant_spec_at(
        &self,
        spec_path: &SpecPath,
        paths: &PathInterner,
    ) -> Option<&VariantSpec> {
        let chain = spec_path.variant_chain();
        if chain.is_empty() {
            return None;
        }
        self.branch_prim_spec(spec_path.prim_path(), spec_path, paths)?
            .variant_spec(&chain)
    }

    /// Returns the variant sets of the prim or variant spec at the
    /// variant-qualified `spec_path`, with its `variantSetNames`: those
    /// of the prim spec for `/P` (or `/A{v=x}P`), those nested in the
    /// variant spec for `/P{a=x}`. `None` when this layer authors no spec
    /// there.
    ///
    /// Spec: AOUSD Core §7.3.6 (prim and variant specs contain variant set
    /// specs). OpenUSD: `SdfPrimSpec::GetVariantSets` and
    /// `SdfVariantSpec::GetVariantSets`.
    #[must_use]
    pub fn variant_sets_at(
        &self,
        spec_path: &SpecPath,
        paths: &PathInterner,
    ) -> Option<(&VariantSets, &ListOp<TokenId>)> {
        let chain = spec_path.variant_chain();
        self.branch_prim_spec(spec_path.prim_path(), spec_path, paths)?
            .variant_sets_in(&chain)
    }

    /// Returns an authored layer metadata field, if present.
    #[must_use]
    pub fn metadata(&self, key: TokenId) -> Option<&FieldValue> {
        entries::field(&self.metadata, key)
    }

    /// Returns the expression variables this layer authors in its
    /// `expressionVariables` metadata; empty when it authors none.
    ///
    /// Strings, booleans, integers and arrays of one of those convert to
    /// [`VariableValue::Value`](crate::variable_expression::VariableValue),
    /// an authored `None` to `VariableValue::None`, and any other value to
    /// `VariableValue::Unsupported`. Only the root layer of a layer stack
    /// provides its variables (see [`crate::variable_expression`]).
    ///
    /// Spec: AOUSD Core §7.6.1.7 reserves `expressionVariables`. OpenUSD:
    /// `SdfLayer::GetExpressionVariables`.
    #[must_use]
    pub fn expression_variables(
        &self,
        tokens: &TokenInterner,
    ) -> crate::variable_expression::ExpressionVariables {
        crate::expression_variables::layer_expression_variables(self, tokens)
    }

    /// Inserts or replaces a layer metadata field.
    pub fn set_metadata(&mut self, key: TokenId, value: impl Into<FieldValue>) -> &mut Self {
        self.touch_structure();
        entries::set_field(&mut self.metadata, key, value.into());
        self
    }

    /// Inserts or replaces a property spec by concrete [`PropertyPath`].
    ///
    /// If the owning prim does not yet exist in this layer, a default
    /// [`PrimSpec`] is created first, which is a structural edit (see
    /// [`Layer::structural_generation`]).
    pub fn set_property(&mut self, property_path: PropertyPath, spec: PropertySpec) -> &mut Self {
        self.record_change(
            !self.prims.contains_key(&property_path.prim_path()),
            ChangedPaths::One(property_path.prim_path()),
        );
        self.prims
            .entry(property_path.prim_path())
            .or_default()
            .set_property(property_path.property(), spec);
        self
    }

    /// Returns the property spec at `property_path`, if authored in this
    /// layer.
    #[must_use]
    pub fn property(&self, property_path: PropertyPath) -> Option<&PropertySpec> {
        self.prims
            .get(&property_path.prim_path())?
            .property(property_path.property())
    }

    /// Returns the property spec at `property_path` mutably, if authored in
    /// this layer.
    ///
    /// Moves [`Layer::generation`] forward, since the caller may write
    /// through the reference.
    pub fn property_mut(&mut self, property_path: PropertyPath) -> Option<&mut PropertySpec> {
        self.record_change(false, ChangedPaths::One(property_path.prim_path()));
        self.prims
            .get_mut(&property_path.prim_path())?
            .property_mut(property_path.property())
    }
}

/// Inserts `spec` into a list of branch specs, replacing the one from the
/// same branch context.
fn insert_branch_spec(specs: &mut Vec<PrimSpec>, spec: PrimSpec) {
    match specs
        .iter_mut()
        .find(|existing| existing.outer_variant_sites() == spec.outer_variant_sites())
    {
        Some(existing) => *existing = spec,
        None => specs.push(spec),
    }
}

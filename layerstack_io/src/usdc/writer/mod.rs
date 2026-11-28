// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! USDC (crate) writer.
//!
//! [`write_crate`] serializes a list of [`Spec`]s — each a path, a
//! [`SpecForm`] and named [`Field`]s holding crate-level [`Value`]s — into
//! the binary crate format that [`crate::usdc::read_usdc`] and OpenUSD read.
//! This layer knows nothing about any authoring model: callers state every
//! field (`specifier`, `typeName`, `primChildren`, `properties`, `default`,
//! metadata, ...) explicitly, as OpenUSD's `Sdf_CrateData` stores them.
//! [`write_document`] is such a caller: it lowers an authored
//! [`usda::writer::Document`](crate::usda::writer::Document) to the specs OpenUSD's text parser
//! stores for the same document's USDA. [`save_usdc`] saves an authored
//! [`layerstack::Layer`] one spec body at a time using the shared authored
//! layer traversal ([`usda::save`](crate::usda::save)).
//!
//! # Format
//!
//! The file is laid out as OpenUSD writes it (`pxr/usd/sdf/crateFile.cpp`,
//! `CrateFile::_Write`): an 88-byte bootstrap header, the value data, the
//! six structural sections (TOKENS, STRINGS, FIELDS, FIELDSETS, PATHS,
//! SPECS) and the table of contents. Tokens are LZ4-compressed; field token
//! indexes, field sets, the path tree and the spec table are integer-coded
//! and compressed; field value representations are LZ4-compressed.
//!
//! Values follow OpenUSD's encoding choices: scalars that fit in
//! four bytes are inlined in the value representation (including doubles
//! exactly representable as `float`, and vectors or diagonal matrices whose
//! components fit `int8`); integer arrays of 16 or more elements are
//! integer-coded, and floating-point arrays of 16 or more are stored as
//! coded integers or as a lookup table when that applies. Two deliberate
//! differences keep values exact where OpenUSD's choice would not: a
//! `-0.0` component never selects an integer encoding (which would store
//! `+0`), and lookup tables compare elements by bit pattern.
//!
//! Output is deterministic: the same specs always produce the same bytes.
//! Specs are laid out in `Sdf_CrateData::Save` order (prim paths in
//! `SdfPath` order, then properties grouped by name), whatever order they
//! are given in; fields keep the given order; dictionaries are written in
//! key order, as `VtDictionary` holds them. Identical values, including nested
//! dictionaries and recursive sample maps, share their encoded payloads.
//! Sharing is bitwise: signed zeros and distinct NaN payloads remain distinct.
//!
//! # Version
//!
//! Files are written as crate version 0.8.0
//! ([`CrateVersion::NEW_FILE_DEFAULT`]), OpenUSD's default for new files
//! (`DEFAULT_NEW_VERSION`, `USD_WRITE_NEW_USDC_FILES_AS_VERSION`), and
//! upgraded only when a value needs a newer one, as OpenUSD's
//! `RequestWriteVersionUpgrade` does: `timecode` values require 0.9.0
//! ([`CrateVersion::TIMECODES`]), splines require 0.12.0
//! ([`CrateVersion::SPLINES`]) and `duration` values 0.16.0
//! ([`CrateVersion::DURATIONS`]). Consumers must support the version required
//! by the authored values; accepting older crate files does not establish
//! support for splines.
//!
//! Spec: AOUSD Core §16.3 (crate file format).

mod array_dedup;
mod compress;
pub mod document;
mod encode;
mod error;
mod path;
mod specs;
#[cfg(test)]
mod tests;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

pub use document::{FieldType, save_usdc, write_document};
pub use error::UsdcWriteError;
pub use layerstack::doc::Specifier;

pub use crate::usdc::value_type::SpecForm;
use crate::usdc::version::CrateVersion;

/// A spec: path, form and fields.
///
/// `path` is `/` for the pseudo-root ([`SpecForm::PseudoRoot`]), a prim path
/// such as `/Root/Mesh` or `/Root{lod=high}Mesh` (a prim inside a variant)
/// for [`SpecForm::Prim`], a variant set path such as `/Root{lod=}` for
/// [`SpecForm::VariantSet`], a variant path such as `/Root{lod=high}` for
/// [`SpecForm::Variant`], or a property path such as `/Root/Mesh.points` or
/// `/Root{lod=high}.points` for [`SpecForm::Attribute`] and
/// [`SpecForm::Relationship`].
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    /// Absolute path.
    pub path: String,
    /// What kind of spec this is.
    pub form: SpecForm,
    /// Fields, in the order they are stored.
    pub fields: Vec<Field>,
}

impl Spec {
    /// Creates a spec without fields.
    pub fn new(path: impl Into<String>, form: SpecForm) -> Self {
        Self {
            path: path.into(),
            form,
            fields: Vec::new(),
        }
    }

    /// Appends a field.
    #[must_use]
    pub fn with_field(mut self, name: impl Into<String>, value: Value) -> Self {
        self.fields.push(Field::new(name, value));
        self
    }
}

/// A named field of a spec (e.g. `typeName`, `default`, `kind`).
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// Field name, as OpenUSD stores it (`SdfFieldKeys`, e.g.
    /// `documentation` for USDA's `doc`).
    pub name: String,
    /// Field value.
    pub value: Value,
}

impl Field {
    /// Creates a field.
    pub fn new(name: impl Into<String>, value: Value) -> Self {
        Self {
            name: name.into(),
            value,
        }
    }
}

/// Attribute variability (`SdfVariability`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variability {
    /// May vary over time.
    #[default]
    Varying,
    /// Does not vary over time (`uniform`).
    Uniform,
}

/// Spec permission (`SdfPermission`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Permission {
    /// Public.
    #[default]
    Public,
    /// Private.
    Private,
}

/// An `SdfListOp`: either an explicit list, or prepended, appended,
/// deleted, added (the legacy `add`) and ordered (reordered) items.
///
/// Spec: AOUSD Core §12.4 (list ops), §16.3.10 (list op encoding).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListOp<T> {
    /// `Some` makes the list op explicit (possibly with no items).
    pub explicit: Option<Vec<T>>,
    /// Prepended items.
    pub prepended: Vec<T>,
    /// Appended items.
    pub appended: Vec<T>,
    /// Deleted items.
    pub deleted: Vec<T>,
    /// Added items: the legacy `add`, inserted when absent.
    pub added: Vec<T>,
    /// Ordered items: the order a `reorder` moves the items it names into.
    pub reordered: Vec<T>,
}

impl<T> ListOp<T> {
    /// An explicit list op (`rel r = [...]`, `x.connect = [...]`).
    pub fn explicit(items: Vec<T>) -> Self {
        Self {
            explicit: Some(items),
            prepended: Vec::new(),
            appended: Vec::new(),
            deleted: Vec::new(),
            added: Vec::new(),
            reordered: Vec::new(),
        }
    }

    /// A list op that prepends `items` (`prepend apiSchemas = [...]`).
    pub fn prepend(items: Vec<T>) -> Self {
        Self {
            explicit: None,
            prepended: items,
            appended: Vec::new(),
            deleted: Vec::new(),
            added: Vec::new(),
            reordered: Vec::new(),
        }
    }
}

/// An `SdfReference` or `SdfPayload`: an authored asset path (empty for an
/// internal arc), a prim path (empty for the `defaultPrim`) and a layer
/// offset and a reference's authored `customData`. Payloads have no custom data.
///
/// Spec: AOUSD Core §10.3.2.1 (references), §10.3.2.2 (payloads),
/// §16.3.10 (reference and payload encoding).
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    /// Authored reference custom data; payload arcs require an empty dictionary.
    pub custom_data: Vec<(String, Value)>,
    /// The asset path as authored; empty for an internal arc.
    pub asset_path: String,
    /// An absolute prim path, or empty for the target layer's
    /// `defaultPrim`.
    pub prim_path: String,
    /// The layer offset's time offset.
    pub offset: f64,
    /// The layer offset's time scale.
    pub scale: f64,
}

/// A crate value.
///
/// Scalar and array variants are named after OpenUSD's value types; math
/// types store components in file order (row-major matrices, quaternions as
/// imaginary `i, j, k` then real). Half-precision values are IEEE 754
/// binary16 bit patterns. Paths in list ops are absolute path strings.
///
/// Spec: AOUSD Core §16.3.10 (value types).
#[derive(Clone, Debug, PartialEq)]
#[allow(missing_docs, reason = "variants are named after the value types")]
#[non_exhaustive]
pub enum Value {
    /// `SdfValueBlock` (`None` in USDA).
    Block,
    /// Native default-time animation block.
    AnimationBlock,
    Bool(bool),
    UChar(u8),
    Int(i32),
    UInt(u32),
    Int64(i64),
    UInt64(u64),
    Half(u16),
    Float(f32),
    Double(f64),
    /// `SdfTimeCode`; requires crate version 0.9.0.
    TimeCode(f64),
    /// `GfDuration`; requires crate version 0.16.0.
    Duration(f64),
    String(String),
    Token(String),
    /// `SdfAssetPath`.
    Asset(String),
    /// `SdfPathExpression`, requiring crate version 0.10.
    PathExpression(String),
    /// Array of `SdfPathExpression` values.
    PathExpressionArray(Vec<String>),
    /// Ordered layer relocates (`SdfRelocates`), requiring crate version 0.11
    /// unless empty.
    Relocates(Vec<(String, String)>),
    /// Native sparse edit, requiring crate version 0.14.
    ArrayEdit {
        /// Homogeneous array containing the instruction literals. Its element
        /// type carries the edit type, including when this array is empty.
        literals: Box<Self>,
        /// Ordered native instructions; literal indices refer to `literals`.
        instructions: Vec<crate::usdc::value_rep::CrateArrayEditOp>,
    },
    Specifier(Specifier),
    Variability(Variability),
    Permission(Permission),
    Vec2h([u16; 2]),
    Vec3h([u16; 3]),
    Vec4h([u16; 4]),
    Vec2f([f32; 2]),
    Vec3f([f32; 3]),
    Vec4f([f32; 4]),
    Vec2d([f64; 2]),
    Vec3d([f64; 3]),
    Vec4d([f64; 4]),
    Vec2i([i32; 2]),
    Vec3i([i32; 3]),
    Vec4i([i32; 4]),
    Quath([u16; 4]),
    Quatf([f32; 4]),
    Quatd([f64; 4]),
    Matrix2d([[f64; 2]; 2]),
    Matrix3d([[f64; 3]; 3]),
    Matrix4d([[f64; 4]; 4]),
    BoolArray(Vec<bool>),
    UCharArray(Vec<u8>),
    IntArray(Vec<i32>),
    UIntArray(Vec<u32>),
    Int64Array(Vec<i64>),
    UInt64Array(Vec<u64>),
    HalfArray(Vec<u16>),
    FloatArray(Vec<f32>),
    DoubleArray(Vec<f64>),
    /// `SdfTimeCode[]`; requires crate version 0.9.0.
    TimeCodeArray(Vec<f64>),
    /// `GfDuration[]`; requires crate version 0.16.0.
    DurationArray(Vec<f64>),
    StringArray(Vec<String>),
    TokenArray(Vec<String>),
    AssetArray(Vec<String>),
    Vec2hArray(Vec<[u16; 2]>),
    Vec3hArray(Vec<[u16; 3]>),
    Vec4hArray(Vec<[u16; 4]>),
    Vec2fArray(Vec<[f32; 2]>),
    Vec3fArray(Vec<[f32; 3]>),
    Vec4fArray(Vec<[f32; 4]>),
    Vec2dArray(Vec<[f64; 2]>),
    Vec3dArray(Vec<[f64; 3]>),
    Vec4dArray(Vec<[f64; 4]>),
    Vec2iArray(Vec<[i32; 2]>),
    Vec3iArray(Vec<[i32; 3]>),
    Vec4iArray(Vec<[i32; 4]>),
    QuathArray(Vec<[u16; 4]>),
    QuatfArray(Vec<[f32; 4]>),
    QuatdArray(Vec<[f64; 4]>),
    Matrix2dArray(Vec<[[f64; 2]; 2]>),
    Matrix3dArray(Vec<[[f64; 3]; 3]>),
    Matrix4dArray(Vec<[[f64; 4]; 4]>),
    /// `VtDictionary`: string keys (unique) to values.
    Dictionary(Vec<(String, Self)>),
    /// `std::vector<TfToken>` (e.g. `primChildren`, `properties`).
    TokenVector(Vec<String>),
    /// `SdfTokenListOp` (e.g. `apiSchemas`).
    TokenListOp(ListOp<String>),
    /// `SdfStringListOp` (e.g. `variantSetNames`, `clipSets`).
    StringListOp(ListOp<String>),
    /// `SdfIntListOp`.
    IntListOp(ListOp<i32>),
    /// `SdfUIntListOp`.
    UIntListOp(ListOp<u32>),
    /// `SdfInt64ListOp` (e.g. `inactiveIds`).
    Int64ListOp(ListOp<i64>),
    /// `SdfUInt64ListOp`.
    UInt64ListOp(ListOp<u64>),
    /// `SdfPathListOp` (e.g. `targetPaths`, `connectionPaths`,
    /// `inheritPaths`, `specializes`).
    PathListOp(ListOp<String>),
    /// `SdfReferenceListOp` (the `references` field).
    ReferenceListOp(ListOp<Reference>),
    /// `SdfPayloadListOp` (the `payload` field). An explicit list op of no
    /// payload or of one external payload is written as an [`Self::Payload`],
    /// as OpenUSD writes it.
    PayloadListOp(ListOp<Reference>),
    /// `SdfPayload`: one payload, or none when its asset and prim paths are
    /// both empty.
    Payload(Reference),
    /// `std::vector<std::string>` (e.g. `subLayers`).
    StringVector(Vec<String>),
    /// `std::vector<SdfLayerOffset>` (e.g. `subLayerOffsets`): `(offset,
    /// scale)` pairs.
    LayerOffsetVector(Vec<(f64, f64)>),
    /// `SdfVariantSelectionMap` (the `variantSelection` field): variant set
    /// names, each once, with the selected variant; written in set name
    /// order.
    VariantSelectionMap(Vec<(String, String)>),
    /// `SdfTimeSampleMap` (the `timeSamples` field): times, strictly
    /// increasing, with their values ([`Value::Block`] for a blocked
    /// sample).
    TimeSamples(Vec<(f64, Self)>),
    /// `SdfUnregisteredValue`: what OpenUSD's text parser stores for a
    /// metadata field no schema registers, wrapping the parsed value (a
    /// `VtDictionary` for a dictionary literal, an
    /// [`Self::UnregisteredValueListOp`] for a list op).
    #[allow(
        clippy::enum_variant_names,
        reason = "OpenUSD's name, `SdfUnregisteredValue`; checked only when the module is internal"
    )]
    UnregisteredValue(Box<Self>),
    /// `SdfUnregisteredValueListOp`: a list op whose items are each the
    /// USDA text of a value (an `SdfUnregisteredValue` holding a string,
    /// such as `"a"` or `1`), what OpenUSD's text parser stores, inside an
    /// [`Self::UnregisteredValue`], for list-op metadata no schema
    /// registers (`prepend key = ["a", 1]`).
    UnregisteredValueListOp(ListOp<String>),
    /// `TsSpline` (the `spline` field); requires crate version 0.12.0.
    ///
    /// Spec: AOUSD Core §16.3.10.33 (spline encoding).
    Spline(
        layerstack::spline::SplineData,
        Vec<(f64, Vec<(String, Self)>)>,
    ),
}

/// Serializes `specs` as a USDC file.
///
/// Exactly one spec must be the pseudo-root at `/`, and every other spec's
/// owner must have a spec: a prim or variant for a prim, variant set or
/// property (the pseudo-root for a root prim), and its variant set for a
/// variant. Children lists (`primChildren`, `properties`,
/// `variantSetChildren`, `variantChildren`) are fields like any other: the
/// writer stores what it is given.
///
/// # Errors
///
/// Returns a [`UsdcWriteError`] for an invalid or unsupported path or spec
/// form, a duplicate spec or field, a missing pseudo-root or parent, text
/// containing NUL, a duplicate dictionary key, an invalid list op, or a
/// layer beyond the format's limits. Nothing is produced in that case.
pub fn write_crate(specs: &[Spec]) -> Result<Vec<u8>, UsdcWriteError> {
    encode::write(specs)
}

/// The crate version [`write_crate`] writes for `specs`:
/// [`CrateVersion::NEW_FILE_DEFAULT`], or the newer version a field's value
/// needs: [`CrateVersion::TIMECODES`] for a `timecode` value,
/// [`CrateVersion::DURATIONS`] for a `duration` value, and the versions of
/// splines, path expressions, relocates and array edits.
pub fn required_version(specs: &[Spec]) -> CrateVersion {
    encode::required_version(specs)
}

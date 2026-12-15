// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Primvar discovery, constant inheritance and indexed value flattening.
//!
//! OpenUSD: `UsdGeomPrimvar` and `UsdGeomPrimvarsAPI`. Value and metadata
//! composition remain the core's responsibility (AOUSD Core §12.2–12.5).
//!
//! When inspecting authored specs, check for [`INDICES_SUFFIX`] on the full
//! attribute name before removing [`PRIMVARS_NAMESPACE`].
//! Look up [`INTERPOLATION`] and [`ELEMENT_SIZE`] on the value attribute.
//!
//! ```
//! use layerstack_schemas::primvar::{PRIMVARS_NAMESPACE, INDICES_SUFFIX};
//!
//! let name = "primvars:paint:st:indices";
//! let attribute = name.strip_suffix(INDICES_SUFFIX).unwrap();
//! assert_eq!(attribute.strip_prefix(PRIMVARS_NAMESPACE), Some("paint:st"));
//! ```
//!
//! Constant primvars inherit and indexed primvars flatten through a checked read.
//!
//! ```
//! use std::sync::Arc;
//! use layerstack::{EditTarget, InMemoryStore, Layer, LayerId, LiveStage,
//!     PropertyType, StageOptions, Value};
//! use layerstack::Time;
//! use layerstack_schemas::{PrimView, Scene, SchemaEdit, usd_geom::{Mesh, Xform}};
//! let mut store = InMemoryStore::default();
//! let layer = LayerId(1);
//! store.insert_layer(Layer::new(layer));
//! let world = store.path("/World");
//! let path = store.path("/World/Mesh");
//! let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
//! let mut live = LiveStage::compose(&mut store, layer,
//!     StageOptions { schemas: Some(schemas), ..Default::default() });
//! let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(layer)).unwrap();
//! Xform::define(&mut edit, world)?.create_primvar(&mut edit, "tint",
//!     PropertyType::parse("float").unwrap())?.set(&mut edit, Value::Float(0.7))?;
//! Mesh::define(&mut edit, path)?.create_indexed_primvar(&mut edit, "weight",
//!     PropertyType::parse("float[]").unwrap(),
//!     Value::array(vec![Value::Float(0.25), Value::Float(0.75)]), &[1, 0], "vertex", 1)?;
//! let transaction = edit.finish();
//! live.apply(&mut store, &transaction).expect("valid authored transaction");
//! // Inspect the authored metadata without interning new tokens.
//! use layerstack_schemas::primvar::{INTERPOLATION, ELEMENT_SIZE};
//! let tokens = store.tokens();
//! let spec = store.layer(layer).unwrap().prim(path).unwrap()
//!     .property(tokens.lookup("primvars:weight").unwrap()).unwrap();
//! for key in [INTERPOLATION, ELEMENT_SIZE] {
//!     assert!(tokens.lookup(key).and_then(|id| spec.metadata(id)).is_some());
//! }
//! let scene = Scene::new(live.stage(), &store);
//! let mesh = PrimView::new(scene, path);
//! assert_eq!(mesh.find_primvar_with_inheritance("tint").unwrap().value(Time::Default)?,
//!     Some(Value::Float(0.7)));
//! let weight = mesh.primvars().into_iter().find(|p| p.name() == "weight").unwrap();
//! let flattened = weight.compute_flattened(Time::Default)?;
//! assert_eq!(flattened, Some(Value::array(vec![Value::Float(0.75), Value::Float(0.25)])));
//! // `?` preserves invalid-index and retained-decode errors rather than
//! // interpreting an unreadable array as a missing primvar.
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use crate::diagnostic::{Describe, Names, with_store};
use crate::{
    MetadataError, PrimEdit, PrimView, Scene, SchemaEdit,
    usd_geom::{PointBased, PointBasedEdit},
};
use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::ops::Range;
use layerstack::Time;
use layerstack::sort;
use layerstack::{ArrayReadError, PathId, PropertyPath, PropertyType, TargetPath, Value};

/// Prefix of a primvar attribute name, including the trailing colon in `primvars:`.
pub const PRIMVARS_NAMESPACE: &str = "primvars:";

/// Suffix appended to the full value attribute name to form its indices attribute,
/// as in `primvars:st:indices`.
pub const INDICES_SUFFIX: &str = ":indices";

/// Attribute metadata key for the interpolation token. See [`PrimvarInterpolation`].
pub const INTERPOLATION: &str = "interpolation";

/// Attribute metadata key for the integer number of values per element.
/// See [`Primvar::element_size`] for the composed value.
pub const ELEMENT_SIZE: &str = "elementSize";

/// A composed `primvars:*` attribute, excluding the `:indices` sidecar.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "UsdGeomPrimvar")]
pub struct Primvar<'a> {
    prim: PrimView<'a>,
    name: &'a str,
}

/// The interpolation of geometry primvars and point-based normals.
/// OpenUSD: `UsdGeomPrimvar::IsValidInterpolation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimvarInterpolation {
    /// One value for the whole prim.
    Constant,
    /// One value per element, such as a mesh face or a curve.
    Uniform,
    /// Piecewise linear values at the geometry's varying sites, one per point on meshes.
    Varying,
    /// Values at the points or control vertices, interpolated like the surface.
    /// For `subdivisionScheme = "none"`, meshes interpolate these like [`Self::Varying`].
    Vertex,
    /// One value per face corner, allowing seams without duplicating points.
    FaceVarying,
}

impl PrimvarInterpolation {
    /// The USD token for this interpolation.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Uniform => "uniform",
            Self::Varying => "varying",
            Self::Vertex => "vertex",
            Self::FaceVarying => "faceVarying",
        }
    }

    /// The interpolation named by an exact USD token.
    #[must_use]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "constant" => Some(Self::Constant),
            "uniform" => Some(Self::Uniform),
            "varying" => Some(Self::Varying),
            "vertex" => Some(Self::Vertex),
            "faceVarying" => Some(Self::FaceVarying),
            _ => None,
        }
    }
}

impl PointBasedEdit {
    /// Sets the `interpolation` metadata on the `normals` attribute.
    /// This can create the schema-defined attribute spec before authoring
    /// its values, including on a prim just defined in `edit`.
    ///
    /// OpenUSD: `UsdGeomPointBased::SetNormalsInterpolation`. AOUSD Core
    /// §12.2.5 (metadata), §13.3.1 (typed schema properties).
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError`] if `normals` or its metadata field is
    /// unavailable, or the field cannot be written on the declared property.
    #[doc(alias = "UsdGeomPointBased::SetNormalsInterpolation")]
    #[doc(alias = "SetNormalsInterpolation")]
    pub fn set_normals_interpolation(
        &self,
        edit: &mut SchemaEdit<'_>,
        interpolation: PrimvarInterpolation,
    ) -> Result<&Self, MetadataError> {
        let token = edit.tokens().intern(interpolation.token());
        self.write_property_metadata(
            edit,
            PointBased::NORMALS,
            INTERPOLATION,
            Value::Token(token),
        )?;
        Ok(self)
    }
}

/// Invalid primvar declaration or indexed data.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PrimvarError {
    /// The owning prim does not exist.
    MissingPrim(PathId),
    /// A name is empty, malformed or reserves the indices suffix.
    InvalidName(String),
    /// An existing property has an incompatible kind or type.
    TypeMismatch(String),
    /// Interpolation must be one of the five geometry interpolation tokens.
    InvalidInterpolation(String),
    /// Element size must be positive.
    InvalidElementSize(i32),
    /// An indexed array has no readable int-array indices at the requested time.
    MissingIndices,
    /// An index does not address a complete element in the value array.
    InvalidIndex {
        /// Position in the indices array.
        position: usize,
        /// The invalid authored index.
        index: i32,
    },
    /// Retained values or indices failed to decode; no flattened result is emitted.
    Decode {
        /// The failed attribute path.
        property: PropertyPath,
        /// The original source error.
        error: ArrayReadError,
    },
    /// Reserved legacy error; ID-target reads are now supported.
    IdTargetUnsupported,
}
impl PrimvarError {
    /// Stable diagnostic code used by both native and WebAssembly readers.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingIndices => "primvar.indices",
            Self::InvalidIndex { .. } => "primvar.index",
            Self::Decode { .. } => "value.decode",
            Self::MissingPrim(_) => "prim.not_found",
            _ => "primvar.invalid",
        }
    }

    /// The error in words, its prim or attribute written as a path with
    /// `store`, the store the stage was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(
        &'a self,
        store: &'a dyn layerstack::LayerStore,
    ) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }

    /// Why, without the operation: shared with the errors that wrap this one.
    pub(crate) fn reason(
        &self,
        f: &mut core::fmt::Formatter<'_>,
        names: Names<'_>,
    ) -> core::fmt::Result {
        match self {
            Self::MissingPrim(path) => write!(f, "no prim is at {}", names.path(*path)),
            Self::InvalidName(name) => write!(
                f,
                "`{name}` is empty, malformed or ends in the reserved `:indices` suffix"
            ),
            Self::TypeMismatch(name) => {
                write!(
                    f,
                    "`{name}` already exists with an incompatible kind or type"
                )
            }
            Self::InvalidInterpolation(name) => write!(
                f,
                "`{name}` is not a geometry interpolation (`constant`, `uniform`, `vertex`, \
                 `varying` or `faceVarying`)"
            ),
            Self::InvalidElementSize(size) => {
                write!(f, "the element size {size} is not positive")
            }
            Self::MissingIndices => f.write_str(
                "the indexed primvar has no readable `int[]` indices at the requested time",
            ),
            Self::InvalidIndex { position, index } => write!(
                f,
                "the index {index} at position {position} does not address a complete element \
                 of the values"
            ),
            Self::Decode { property, error } => {
                write!(f, "cannot decode {}: {error}", names.property(*property))
            }
            Self::IdTargetUnsupported => f.write_str("id-target primvars cannot be read"),
        }
    }
}
impl Describe for PrimvarError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("invalid primvar: ")?;
        self.reason(f, names)
    }
}
impl core::fmt::Display for PrimvarError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for PrimvarError {}

/// Validated immutable primvar values and their optional index mapping.
/// Native values and indices retain shared storage. Validation allocates no
/// expanded value array; `element_range` maps an output element to source values.
/// Nonindexed arrays and scalars pass through as individual source values.
#[derive(Clone, Debug)]
pub struct PrimvarValues {
    values: Value,
    indices: Option<Arc<Vec<i32>>>,
    width: usize,
    len: usize,
}
impl PrimvarValues {
    /// Source values, before indexed expansion. Use checked/shared conversions
    /// from `value` to borrow or retain matching native numeric storage.
    #[must_use]
    pub fn values(&self) -> &Value {
        &self.values
    }
    /// Validated index storage; absent for scalars and nonindexed arrays.
    #[must_use]
    pub fn indices(&self) -> Option<&Arc<Vec<i32>>> {
        self.indices.as_ref()
    }
    /// Values selected per output element. Nonindexed data has width one.
    #[must_use]
    pub fn element_size(&self) -> usize {
        self.width
    }
    /// Number of output elements before element-size expansion.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }
    /// Whether no output elements exist.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Validated source range for an output element. None means `element` is
    /// outside the output mapping; indexed ranges always fit the source array.
    /// A scalar has one range, `0..1`, selecting the scalar itself.
    #[must_use]
    pub fn element_range(&self, element: usize) -> Option<Range<usize>> {
        if element >= self.len {
            return None;
        }
        let index = self.indices.as_ref().map_or(element, |indices| {
            usize::try_from(indices[element]).expect("validated index")
        });
        let start = index * self.width;
        Some(start..start + self.width)
    }
    /// Materializes the expanded indexed array. Nonindexed data retains its
    /// existing storage; native kinds survive empty indexed results.
    #[must_use]
    pub fn compute_flattened(&self) -> Value {
        if self.indices.is_none() {
            return self.values.clone();
        }
        let array = self.values.array_ref().expect("validated indexed array");
        let kind = array
            .typed()
            .map(layerstack::TypedArray::element_kind)
            .or_else(|| array.get(0).map(|v| v.into_owned()));
        let values = (0..self.len)
            .flat_map(|i| self.element_range(i).expect("valid element"))
            .map(|i| array.get(i).expect("validated source range").into_owned())
            .collect();
        Value::array_with_element(values, kind.as_ref())
    }
}

pub(crate) fn indices_name(attribute: &str) -> String {
    [attribute, INDICES_SUFFIX].concat()
}

fn full_name(name: &str) -> String {
    if name.starts_with(PRIMVARS_NAMESPACE) {
        name.to_string()
    } else {
        [PRIMVARS_NAMESPACE, name].concat()
    }
}
fn valid_name(name: &str) -> bool {
    name.starts_with(PRIMVARS_NAMESPACE)
        && !name.ends_with(INDICES_SUFFIX)
        && name.split(':').all(|part| {
            !part.is_empty()
                && !part.as_bytes()[0].is_ascii_digit()
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}
impl<'a> Primvar<'a> {
    /// Looks up a declared primvar by base name or full namespaced name.
    #[must_use]
    pub fn new(scene: &Scene<'a>, path: PathId, name: &str) -> Option<Self> {
        let name = full_name(name);
        let prim = PrimView::new(*scene, path);
        if !valid_name(&name) || !prim.has_attribute(&name) {
            return None;
        }
        let token = scene.store().tokens().lookup(&name)?;
        Some(Self {
            prim,
            name: scene.store().tokens().resolve(token),
        })
    }
    /// Full attribute path, including the primvar namespace.
    #[must_use]
    pub fn property(&self) -> PropertyPath {
        self.prim
            .property_path(self.name)
            .expect("existing primvar")
    }
    /// The name without the `primvars:` prefix; nested namespaces are retained.
    #[must_use]
    pub fn name(&self) -> &'a str {
        self.name
            .strip_prefix(PRIMVARS_NAMESPACE)
            .expect("validated name")
    }
    /// Composed interpolation; unauthored interpolation is `constant`.
    #[must_use]
    #[doc(alias = "UsdGeomPrimvar::GetInterpolation")]
    #[doc(alias = "GetInterpolation")]
    pub fn interpolation(&self) -> &'a str {
        self.prim
            .property_metadata(self.name)
            .and_then(|m| m.interpolation())
            .unwrap_or("constant")
    }
    /// Values per indexed element; unauthored element size is one.
    #[must_use]
    #[doc(alias = "UsdGeomPrimvar::GetElementSize")]
    #[doc(alias = "GetElementSize")]
    pub fn element_size(&self) -> i32 {
        self.prim
            .property_metadata(self.name)
            .and_then(|m| m.element_size())
            .unwrap_or(1)
    }
    /// The declared placeholder index for unauthored elements, or -1.
    /// Flattening preserves its indexed value; it does not remove placeholders.
    #[must_use]
    pub fn unauthored_values_index(&self) -> i32 {
        self.prim
            .property_metadata(self.name)
            .and_then(|m| m.unauthored_values_index())
            .unwrap_or(-1)
    }
    /// Whether any effective authored value exists, including animation.
    /// Schema fallbacks and blocked defaults do not count.
    #[must_use]
    pub fn has_authored_value(&self) -> bool {
        self.prim.has_authored_value(self.name)
    }
    /// Whether the indices attribute has an effective authored value.
    #[must_use]
    #[doc(alias = "UsdGeomPrimvar::IsIndexed")]
    #[doc(alias = "IsIndexed")]
    pub fn is_indexed(&self) -> bool {
        self.prim.has_authored_value(&indices_name(self.name))
    }
    /// The composed indices at `time`, retaining shared native storage.
    /// Legacy storage or sparse composition can materialize; `as_ref().clone()`
    /// makes an explicit mutable copy.
    #[must_use]
    #[doc(alias = "UsdGeomPrimvar::GetIndices")]
    #[doc(alias = "GetIndices")]
    pub fn indices(&self, time: Time) -> Option<Arc<Vec<i32>>> {
        let value = self.prim.raw_value(&indices_name(self.name), time)?;
        crate::value::read_int_array_shared(&value, self.prim.scene().store().tokens())
    }
    fn string_type(&self) -> Option<bool> {
        let property = self.prim.scene().property(self.property())?;
        let ty = property
            .declaration()
            .and_then(|p| p.type_name)
            .or_else(|| property.definition().and_then(|p| p.type_name.clone()))?;
        matches!(ty.default_scalar(), Value::String(_)).then_some(ty.is_array())
    }
    /// Whether a string or string-array primvar has an `:idFrom` relationship.
    /// A defined relationship overrides the attribute even when it has no targets.
    #[must_use]
    pub fn is_id_target(&self) -> bool {
        let scene = self.prim.scene();
        self.string_type().is_some()
            && scene
                .stage()
                .prim(self.prim.path(), scene.store())
                .and_then(|p| p.relationship(&format!("{}:idFrom", self.name)))
                .is_some()
    }
    /// Reads the composed value, resolving string ID targets through forwarded
    /// relationship targets. Scalar strings require exactly one terminal target.
    /// OpenUSD 26.11 string arrays require multiple targets and return the first.
    /// Empty or ambiguous targets, or forwarding that meets a target path error
    /// ([`layerstack::RelationshipTargets::is_ok`]), return `None`, without
    /// retrying the local value.
    ///
    /// OpenUSD: `UsdGeomPrimvar::Get`; AOUSD Core §12.4 (relationship resolution).
    #[doc(alias = "UsdGeomPrimvar::Get")]
    #[doc(alias = "Get")]
    pub fn value(&self, time: Time) -> Result<Option<Value>, PrimvarError> {
        if self.is_id_target() {
            let scene = self.prim.scene();
            let targets = scene
                .stage()
                .prim(self.prim.path(), scene.store())
                .and_then(|p| p.relationship(&format!("{}:idFrom", self.name)))
                .expect("defined ID relationship")
                .resolve_forwarded_targets();
            let is_ok = targets.is_ok();
            let targets = targets.targets;
            let is_array = self.string_type().expect("string ID primvar");
            let valid = is_ok
                && if is_array {
                    targets.len() > 1
                } else {
                    targets.len() == 1
                };
            return Ok(valid.then(|| {
                let value = Value::string(
                    targets[0].display(scene.store().paths(), scene.store().tokens()),
                );
                if is_array {
                    Value::array(alloc::vec![value])
                } else {
                    value
                }
            }));
        }
        Ok(self.prim.raw_value(self.name, time))
    }
    /// Sorted, unique stage-time samples of the value and, when indexed, indices.
    /// Includes effective clip samples and sparse contributions from the core.
    /// OpenUSD: `UsdGeomPrimvar::GetTimeSamples`; AOUSD Core §12.3.2.
    #[must_use]
    #[doc(alias = "UsdGeomPrimvar::GetTimeSamples")]
    #[doc(alias = "GetTimeSamples")]
    pub fn sample_times(&self) -> Vec<f64> {
        let scene = self.prim.scene();
        let sample_times = |path| {
            scene
                .attribute(path)
                .map(layerstack::Attribute::sample_times)
                .unwrap_or_default()
        };
        let mut times = sample_times(self.property());
        if self.is_indexed()
            && let Some(indices) = self.prim.property_path(&indices_name(self.name))
        {
            times.extend(sample_times(indices));
            sort::sort_by(&mut times, f64::total_cmp);
            times.dedup_by(|a, b| a.total_cmp(b).is_eq());
        }
        times
    }
    /// Sample times within inclusive stage-time bounds. Reversed or NaN bounds
    /// return an empty set; infinite bounds select the corresponding full range.
    #[must_use]
    pub fn sample_times_in_interval(&self, start: f64, end: f64) -> Vec<f64> {
        self.sample_times_in_range(start..=end)
    }
    /// Value and index sample times within open, closed or unbounded stage-time bounds.
    /// Filters [`Self::sample_times`] without adding evaluation times or brackets.
    /// NaN bounds and reversed intervals select no samples.
    #[must_use]
    pub fn sample_times_in_range(&self, interval: impl core::ops::RangeBounds<f64>) -> Vec<f64> {
        let mut times = self.sample_times();
        times.retain(|time| interval.contains(time));
        times
    }
    /// Whether effective values or indexed indices might vary at numeric times.
    /// Multiple samples or a spline count even when their values agree.
    #[must_use]
    #[doc(alias = "UsdGeomPrimvar::ValueMightBeTimeVarying")]
    #[doc(alias = "ValueMightBeTimeVarying")]
    pub fn might_be_time_varying(&self) -> bool {
        let scene = self.prim.scene();
        let varies = |path| {
            scene
                .attribute(path)
                .is_some_and(layerstack::Attribute::might_be_time_varying)
        };
        varies(self.property())
            || (self.is_indexed()
                && self
                    .prim
                    .property_path(&indices_name(self.name))
                    .is_some_and(varies))
    }
    /// Captures values and optional indices, validating every index before any
    /// consumer expands vertices. No flattened array is allocated. Numeric
    /// storage remains shared; interpolation or legacy conversions may allocate.
    /// ID-target reads, scalar passthrough and blocked indices match flattening.
    /// Decode failures retain the original property path and error.
    /// OpenUSD: `UsdGeomPrimvar::ComputeFlattened`; AOUSD Core §12.3–12.5.
    pub fn validated_values(&self, time: Time) -> Result<Option<PrimvarValues>, PrimvarError> {
        self.validated_values_by(time, |v, _| Some(v.clone()))
    }
    // Typed internal consumers keep conversion in USD source selection while
    // sharing the same indexed-value validation and native-buffer retention.
    // AOUSD Core §12.3–12.5; OpenUSD `UsdAttribute::Get<T>` default-time retry.
    pub(crate) fn validated_values_by(
        &self,
        time: Time,
        decode: impl Fn(&Value, &'a layerstack::TokenInterner) -> Option<Value>,
    ) -> Result<Option<PrimvarValues>, PrimvarError> {
        let property = self.property();
        let mut value = if self.is_id_target() {
            self.value(time)?
        } else {
            self.prim
                .try_read_value(self.name, time, decode)
                .map_err(|error| PrimvarError::Decode { property, error })?
        };
        if let Some(Value::TypedArray(array)) = &mut value {
            *array = array
                .try_materialize()
                .map_err(|error| PrimvarError::Decode {
                    property,
                    error: error.clone(),
                })?
                .clone();
        }
        let Some(value) = value else {
            return Ok(None);
        };
        let Some(array) = value.array_ref().filter(|_| self.is_indexed()) else {
            let len = value.array_ref().map_or(1, |array| array.len());
            return Ok(Some(PrimvarValues {
                values: value,
                indices: None,
                width: 1,
                len,
            }));
        };
        let size = self.element_size();
        let width = usize::try_from(size)
            .ok()
            .filter(|&v| v > 0)
            .ok_or(PrimvarError::InvalidElementSize(size))?;
        let name = indices_name(self.name);
        let property = self.prim.property_path(&name).expect("indexed sidecar");
        let indices = self
            .prim
            .try_read_value(&name, time, crate::value::read_int_array_shared)
            .map_err(|error| PrimvarError::Decode { property, error })?
            .ok_or(PrimvarError::MissingIndices)?;
        for (position, index) in indices.iter().copied().enumerate() {
            usize::try_from(index)
                .ok()
                .and_then(|i| i.checked_mul(width))
                .filter(|&i| i.checked_add(width).is_some_and(|end| end <= array.len()))
                .ok_or(PrimvarError::InvalidIndex { position, index })?;
        }
        let len = indices.len();
        Ok(Some(PrimvarValues {
            values: value,
            indices: Some(indices),
            width,
            len,
        }))
    }
    /// Expands each index into `element_size` consecutive values. Scalars and
    /// nonindexed arrays pass through. Invalid indices or decode errors return
    /// no partial array. Use `validated_values` to consume the mapping directly.
    #[doc(alias = "UsdGeomPrimvar::ComputeFlattened")]
    #[doc(alias = "ComputeFlattened")]
    pub fn compute_flattened(&self, time: Time) -> Result<Option<Value>, PrimvarError> {
        self.validated_values(time)
            .map(|value| value.map(|v| v.compute_flattened()))
    }
}

impl<'a> PrimView<'a> {
    /// Declared primvars, including schema properties; excludes indices and
    /// relationships. Results are sorted by full property name. Only
    /// properties in the `primvars:` namespace are primvars: a property
    /// `normals` (`UsdGeomPointBased`'s) is not `primvars:normals`, though
    /// [`Primvar::new`] takes either spelling of a primvar's name.
    ///
    /// OpenUSD: `UsdGeomPrimvarsAPI::GetPrimvars`.
    #[must_use]
    pub fn primvars(&self) -> Vec<Primvar<'a>> {
        let scene = self.scene();
        let mut result: Vec<_> = self
            .prim()
            .map(layerstack::Prim::property_names)
            .unwrap_or_default()
            .into_iter()
            .filter(|name| name.starts_with(PRIMVARS_NAMESPACE))
            .filter_map(|name| Primvar::new(&scene, self.path(), name))
            .collect();
        sort::sort_by_key(&mut result, |p| p.name);
        result
    }
    /// Finds the nearest value-producing primvar. Only authored constant
    /// ancestor primvars inherit; a nearer authored nonconstant one stops the
    /// search. Blocks and fallback-only properties do not stop inheritance.
    /// OpenUSD: `UsdGeomPrimvarsAPI::FindPrimvarWithInheritance`.
    #[must_use]
    pub fn find_primvar_with_inheritance(&self, name: &str) -> Option<Primvar<'a>> {
        let scene = self.scene();
        if !self.prim().is_some() {
            return None;
        }
        let local = Primvar::new(&scene, self.path(), name);
        if local.is_some_and(|p| p.has_authored_value()) {
            return local;
        }
        let mut at = scene.parent(self.path());
        while let Some(path) = at {
            at = scene.parent(path);
            if at.is_none() {
                break;
            }
            if let Some(primvar) =
                Primvar::new(&scene, path, name).filter(Primvar::has_authored_value)
            {
                return (primvar.interpolation() == "constant").then_some(primvar);
            }
        }
        local
    }
    /// Authored primvar declarations, including declarations without values.
    /// Schema-only properties are excluded; names are sorted. As
    /// [`Self::primvars`], only `primvars:` properties are primvars.
    ///
    /// OpenUSD: `UsdGeomPrimvarsAPI::GetAuthoredPrimvars`.
    #[must_use]
    pub fn authored_primvars(&self) -> Vec<Primvar<'a>> {
        let scene = self.scene();
        let mut result: Vec<_> = self
            .prim()
            .map(layerstack::Prim::authored_property_names)
            .unwrap_or_default()
            .into_iter()
            .filter(|name| name.starts_with(PRIMVARS_NAMESPACE))
            .filter_map(|name| Primvar::new(&scene, self.path(), name))
            .collect();
        sort::sort_by_key(&mut result, |p| p.name);
        result
    }
    /// Local primvars with an effective authored value, excluding blocked and
    /// fallback-only declarations. Animation-only values count.
    #[must_use]
    pub fn primvars_with_authored_values(&self) -> Vec<Primvar<'a>> {
        self.authored_primvars()
            .into_iter()
            .filter(Primvar::has_authored_value)
            .collect()
    }
    /// Authored primvar declarations whose attributes have a value source.
    /// Schema fallbacks on authored declarations and animation-only sources
    /// count; an ID relationship alone does not supply an attribute value.
    /// OpenUSD: `UsdGeomPrimvarsAPI::GetPrimvarsWithValues`.
    #[must_use]
    pub fn primvars_with_values(&self) -> Vec<Primvar<'a>> {
        self.authored_primvars()
            .into_iter()
            .filter(|p| p.prim.has_value(p.name))
            .collect()
    }
    /// Constant authored primvars available to children, sorted by name.
    /// Authored nonconstant values remove an ancestor of the same name; blocked
    /// or unvalued declarations leave ancestor inheritance intact.
    /// OpenUSD: `FindInheritablePrimvars`; AOUSD Core §12.2–12.5.
    #[must_use]
    pub fn inheritable_primvars(&self) -> Vec<Primvar<'a>> {
        if !self.prim().is_some() {
            return Vec::new();
        }
        let mut paths = Vec::new();
        let mut at = Some(self.path());
        while let Some(path) = at {
            at = self.scene().parent(path);
            if at.is_some() {
                paths.push(path);
            }
        }
        let mut inherited = Vec::new();
        for path in paths.into_iter().rev() {
            if let Some(updated) =
                PrimView::new(self.scene(), path).incrementally_inheritable_primvars(&inherited)
            {
                inherited = updated;
            }
        }
        inherited
    }
    /// Updates the parent's inherited set with this prim's authored values.
    /// `None` means unchanged, allowing callers to reuse the parent's allocation;
    /// `Some([])` means local nonconstant values removed all inherited names.
    /// Pass a set from the parent's `inheritable_primvars` or this method, using
    /// the same immutable scene. Recompute after stage or store edits.
    /// OpenUSD: `FindIncrementallyInheritablePrimvars`; AOUSD Core §12.2–12.5.
    #[must_use]
    pub fn incrementally_inheritable_primvars(
        &self,
        inherited: &[Primvar<'a>],
    ) -> Option<Vec<Primvar<'a>>> {
        if !self.prim().is_some() {
            return (!inherited.is_empty()).then(Vec::new);
        }
        self.merge_inherited_primvars(inherited, false)
    }
    fn merge_inherited_primvars(
        &self,
        inherited: &[Primvar<'a>],
        accept_all: bool,
    ) -> Option<Vec<Primvar<'a>>> {
        let mut updated: Option<Vec<Primvar<'a>>> = None;
        for pv in self.primvars_with_authored_values() {
            let current = updated.as_deref().unwrap_or(inherited);
            let found = current.iter().position(|p| p.name == pv.name);
            let keep = accept_all || pv.interpolation() == "constant";
            match (found, keep) {
                (Some(index), true) => {
                    if current[index].property() != pv.property() {
                        updated.get_or_insert_with(|| inherited.to_vec())[index] = pv;
                    }
                }
                (Some(index), false) => {
                    updated
                        .get_or_insert_with(|| inherited.to_vec())
                        .remove(index);
                }
                (None, true) => updated.get_or_insert_with(|| inherited.to_vec()).push(pv),
                (None, false) => {}
            }
        }
        if let Some(values) = &mut updated {
            sort::sort_by_key(values, |p| p.name);
        }
        updated
    }
    /// Local and inherited authored values using a reusable parent set instead
    /// of walking ancestors. Local values of any interpolation override it.
    /// The input must come from the parent's inheritable query in this scene.
    #[must_use]
    pub fn primvars_with_inheritance_from(&self, inherited: &[Primvar<'a>]) -> Vec<Primvar<'a>> {
        if !self.prim().is_some() {
            return Vec::new();
        }
        self.merge_inherited_primvars(inherited, true)
            .unwrap_or_else(|| inherited.to_vec())
    }
    /// Finds one local or inherited primvar without walking ancestors. A local
    /// authored value wins; otherwise a matching inherited value wins, else the
    /// local declaration is returned (it may have only a fallback or no value).
    #[must_use]
    pub fn find_primvar_with_inheritance_from(
        &self,
        name: &str,
        inherited: &[Primvar<'a>],
    ) -> Option<Primvar<'a>> {
        if !self.prim().is_some() {
            return None;
        }
        let local = Primvar::new(&self.scene(), self.path(), name);
        if local.is_some_and(|p| p.has_authored_value()) {
            return local;
        }
        let name = full_name(name);
        inherited.iter().copied().find(|p| p.name == name).or(local)
    }
    /// All value-producing local or inherited primvars, sorted by name.
    #[must_use]
    pub fn primvars_with_inheritance(&self) -> Vec<Primvar<'a>> {
        let inherited = self
            .scene()
            .parent(self.path())
            .map(|parent| PrimView::new(self.scene(), parent).inheritable_primvars())
            .unwrap_or_default();
        self.primvars_with_inheritance_from(&inherited)
    }
}

/// Authors one primvar through an explicit mapped transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrimvarEdit {
    prim: PathId,
    name: String,
}
impl PrimEdit {
    /// A handle authoring the primvar `name` (its base name or full
    /// `primvars:` name) of this prim, if the prim has it as an attribute
    /// as `edit` leaves it: declared on the stage, defined by its schemas,
    /// or created earlier in `edit`. `None` for an invalid name or no such
    /// attribute. The handle authors through this prim, so it is as
    /// editable as this handle is ([`SchemaEdit::can_edit`]).
    ///
    /// OpenUSD: `UsdGeomPrimvarsAPI::GetPrimvar`.
    #[doc(alias = "GetPrimvar")]
    #[doc(alias = "UsdGeomPrimvarsAPI::GetPrimvar")]
    pub fn primvar(&self, edit: &mut SchemaEdit<'_>, name: &str) -> Option<PrimvarEdit> {
        let name = full_name(name);
        (valid_name(&name) && edit.attribute_type(self.path(), &name).is_some()).then(|| {
            PrimvarEdit {
                prim: self.path(),
                name,
            }
        })
    }
    /// Creates and authors an indexed array primvar as one fallible child group.
    /// Invalid names, metadata or sidecars append no edits.
    ///
    /// Pass `None` for `element_size` to leave its metadata unauthored in
    /// this operation. An existing opinion still composes, with 1 as the
    /// fallback. A positive integer explicitly authors the size.
    ///
    /// Spec: AOUSD Core §7.6.4 (attribute metadata). OpenUSD:
    /// `UsdGeomPrimvarsAPI::CreatePrimvar`.
    pub fn create_indexed_primvar(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        ty: PropertyType,
        value: Value,
        indices: &[i32],
        interpolation: &str,
        element_size: impl Into<Option<i32>>,
    ) -> Result<PrimvarEdit, PrimvarError> {
        self.create_indexed_primvar_shared(
            edit,
            name,
            ty,
            value,
            Arc::new(indices.to_vec()),
            interpolation,
            element_size,
        )
    }

    /// Like [`Self::create_indexed_primvar`], retaining the caller's shared
    /// index allocation. Useful when replaying an owned edit batch.
    pub fn create_indexed_primvar_shared(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        ty: PropertyType,
        value: Value,
        indices: Arc<Vec<i32>>,
        interpolation: &str,
        element_size: impl Into<Option<i32>>,
    ) -> Result<PrimvarEdit, PrimvarError> {
        edit.group(|edit| {
            let pv = self.create_primvar(edit, name, ty)?;
            pv.set_interpolation(edit, interpolation)?;
            if let Some(size) = element_size.into() {
                pv.set_element_size(edit, size)?;
            }
            pv.set(edit, value)?;
            pv.set_indices_shared(edit, indices)?;
            Ok(pv)
        })
    }
    /// Creates and authors a nonindexed primvar, blocking any existing indices
    /// in the target layer so weaker indexing cannot leak into the new value.
    /// Invalid declarations or metadata append no edits.
    ///
    /// Pass `None` for `element_size` to leave its metadata unauthored in
    /// this operation. An existing opinion still composes, with 1 as the
    /// fallback. A positive integer explicitly authors the size.
    ///
    /// Spec: AOUSD Core §7.6.4 (attribute metadata). OpenUSD:
    /// `UsdGeomPrimvarsAPI::CreatePrimvar`.
    pub fn create_nonindexed_primvar(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        ty: PropertyType,
        value: Value,
        interpolation: &str,
        element_size: impl Into<Option<i32>>,
    ) -> Result<PrimvarEdit, PrimvarError> {
        edit.group(|edit| {
            let pv = self.create_primvar(edit, name, ty)?;
            pv.set_interpolation(edit, interpolation)?;
            if let Some(size) = element_size.into() {
                pv.set_element_size(edit, size)?;
            }
            pv.set(edit, value)?;
            if pv.validate(edit)?.is_array() {
                pv.block_indices(edit)?;
            }
            Ok(pv)
        })
    }
    /// Creates a noncustom primvar, preserving existing compatible declarations.
    /// Invalid names, missing prims and incompatible properties append no edits.
    pub fn create_primvar(
        &self,
        edit: &mut SchemaEdit<'_>,
        name: &str,
        ty: PropertyType,
    ) -> Result<PrimvarEdit, PrimvarError> {
        let name = full_name(name);
        if !valid_name(&name) {
            return Err(PrimvarError::InvalidName(name));
        }
        if !edit.exists(self.path()) {
            return Err(PrimvarError::MissingPrim(self.path()));
        }
        if let Some(kind) = edit.property_kind(self.path(), &name) {
            if kind != layerstack::PropertyKind::Attribute
                || edit.attribute_type(self.path(), &name).is_none_or(|old| {
                    old.type_name() != ty.type_name() || old.is_array() != ty.is_array()
                })
            {
                return Err(PrimvarError::TypeMismatch(name));
            }
        } else {
            edit.create_attribute(self.path(), &name, ty);
        }
        Ok(PrimvarEdit {
            prim: self.path(),
            name,
        })
    }
}
impl PrimvarEdit {
    /// Blocks this value and, for arrays, its indices in the edit target,
    /// clearing local samples and splines. An indices block is created even
    /// when no sidecar exists, preventing later weaker indices from leaking in.
    /// Declaration and other metadata remain intact.
    /// OpenUSD: `UsdGeomPrimvarsAPI::BlockPrimvar`; AOUSD Core §12.3.6.
    pub fn block(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, PrimvarError> {
        let ty = self.validate(edit)?;
        if ty.is_array() {
            self.block_indices(edit)?;
        }
        edit.block_attribute(self.prim, &self.name);
        Ok(self)
    }
    /// Blocks array indices in the target layer, creating a noncustom `int[]`
    /// sidecar if needed to mask future weaker indexing. Local animation is
    /// cleared. Scalar primvars and relationship sidecars append no edits.
    pub fn block_indices(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, PrimvarError> {
        if !self.validate(edit)?.is_array() {
            return Err(PrimvarError::TypeMismatch(self.name.clone()));
        }
        let indices = indices_name(&self.name);
        match edit.property_kind(self.prim, &indices) {
            Some(layerstack::PropertyKind::Attribute) => {}
            Some(_) => return Err(PrimvarError::TypeMismatch(indices)),
            None => edit.create_attribute(
                self.prim,
                &indices,
                PropertyType::parse("int[]").expect("a registered value type"),
            ),
        }
        edit.block_attribute(self.prim, &indices);
        Ok(self)
    }
    /// Removes this primvar and its indices specs from the edit target only.
    /// Weaker declarations can reappear. An ID relationship is an independent
    /// property and is retained, matching `RemovePrimvar`.
    pub fn remove(&self, edit: &mut SchemaEdit<'_>) -> Result<&Self, PrimvarError> {
        self.validate(edit)?;
        edit.remove_property(self.prim, &self.name);
        let indices = indices_name(&self.name);
        if edit.property_kind(self.prim, &indices) == Some(layerstack::PropertyKind::Attribute) {
            edit.remove_property(self.prim, &indices);
        }
        Ok(self)
    }
    /// Authors the string primvar's ID relationship through the edit target.
    /// `None` targets this prim. Targets need not exist; prim and property paths
    /// are mapped by the core transaction. Other attribute types append no edits.
    /// OpenUSD: `UsdGeomPrimvar::SetIdTarget`; AOUSD Core §12.4.
    pub fn set_id_target(
        &self,
        edit: &mut SchemaEdit<'_>,
        target: Option<TargetPath>,
    ) -> Result<&Self, PrimvarError> {
        let ty = self.validate(edit)?;
        if !matches!(ty.default_scalar(), Value::String(_)) {
            return Err(PrimvarError::TypeMismatch(self.name.clone()));
        }
        let name = format!("{}:idFrom", self.name);
        match edit.property_kind(self.prim, &name) {
            Some(layerstack::PropertyKind::Relationship) => {}
            Some(_) => return Err(PrimvarError::TypeMismatch(name)),
            None => edit.create_relationship(self.prim, &name),
        }
        edit.set_targets(
            self.prim,
            &name,
            &[target.unwrap_or(TargetPath::Prim(self.prim))],
        );
        Ok(self)
    }
    fn validate(&self, edit: &mut SchemaEdit<'_>) -> Result<PropertyType, PrimvarError> {
        if !edit.exists(self.prim) {
            return Err(PrimvarError::MissingPrim(self.prim));
        }
        edit.attribute_type(self.prim, &self.name)
            .ok_or_else(|| PrimvarError::TypeMismatch(self.name.clone()))
    }
    /// Authors a default; the core validates its value type when committing.
    pub fn set(&self, edit: &mut SchemaEdit<'_>, value: Value) -> Result<&Self, PrimvarError> {
        self.validate(edit)?;
        edit.set_value(self.prim, &self.name, None, value);
        Ok(self)
    }
    /// Authors a sample in stage time through the edit target.
    pub fn set_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        time: f64,
        value: Value,
    ) -> Result<&Self, PrimvarError> {
        self.validate(edit)?;
        edit.set_value(self.prim, &self.name, Some(time), value);
        Ok(self)
    }
    /// Authors one of the five valid interpolation tokens.
    pub fn set_interpolation(
        &self,
        edit: &mut SchemaEdit<'_>,
        interpolation: &str,
    ) -> Result<&Self, PrimvarError> {
        if PrimvarInterpolation::from_token(interpolation).is_none() {
            return Err(PrimvarError::InvalidInterpolation(
                interpolation.to_string(),
            ));
        }
        self.validate(edit)?;
        let token = edit.tokens().intern(interpolation);
        edit.set_property_metadata(self.prim, &self.name, INTERPOLATION, Value::Token(token));
        Ok(self)
    }
    /// Authors a positive element size.
    pub fn set_element_size(
        &self,
        edit: &mut SchemaEdit<'_>,
        size: i32,
    ) -> Result<&Self, PrimvarError> {
        if size <= 0 {
            return Err(PrimvarError::InvalidElementSize(size));
        }
        self.validate(edit)?;
        edit.set_property_metadata(self.prim, &self.name, ELEMENT_SIZE, Value::Int(size));
        Ok(self)
    }
    /// Authors the default indices of an array-valued primvar.
    ///
    /// OpenUSD: `UsdGeomPrimvar::SetIndices` at the default time.
    ///
    /// Spec: AOUSD Core §7.6.4.1.3 (`default`).
    pub fn set_indices(
        &self,
        edit: &mut SchemaEdit<'_>,
        indices: &[i32],
    ) -> Result<&Self, PrimvarError> {
        self.set_indices_owned(edit, indices.to_vec())
    }
    /// [`Self::set_indices`] as a time sample at the time code `time`,
    /// mapped through the edit target.
    pub fn set_indices_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        time: f64,
        indices: &[i32],
    ) -> Result<&Self, PrimvarError> {
        self.set_indices_owned_at(edit, time, indices.to_vec())
    }
    /// Transfers a default index vector without copying its allocation or
    /// capacity. Allocates only a shared owner.
    pub fn set_indices_owned(
        &self,
        edit: &mut SchemaEdit<'_>,
        indices: Vec<i32>,
    ) -> Result<&Self, PrimvarError> {
        self.set_indices_shared(edit, Arc::new(indices))
    }
    /// [`Self::set_indices_owned`] as a time sample at the time code `time`,
    /// mapped through the edit target.
    pub fn set_indices_owned_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        time: f64,
        indices: Vec<i32>,
    ) -> Result<&Self, PrimvarError> {
        self.set_indices_shared_at(edit, time, Arc::new(indices))
    }
    /// Transfers a shared default index buffer without copying or
    /// allocating elements. Indices are checked against values when
    /// flattening or publishing a mesh.
    pub fn set_indices_shared(
        &self,
        edit: &mut SchemaEdit<'_>,
        indices: Arc<Vec<i32>>,
    ) -> Result<&Self, PrimvarError> {
        self.write_indices(edit, None, indices)
    }
    /// [`Self::set_indices_shared`] as a time sample at the time code
    /// `time`, mapped through the edit target.
    pub fn set_indices_shared_at(
        &self,
        edit: &mut SchemaEdit<'_>,
        time: f64,
        indices: Arc<Vec<i32>>,
    ) -> Result<&Self, PrimvarError> {
        self.write_indices(edit, Some(time), indices)
    }
    /// Authors `indices` as the default, or the sample at `time`.
    fn write_indices(
        &self,
        edit: &mut SchemaEdit<'_>,
        time: Option<f64>,
        indices: Arc<Vec<i32>>,
    ) -> Result<&Self, PrimvarError> {
        if !self.validate(edit)?.is_array() {
            return Err(PrimvarError::TypeMismatch(self.name.clone()));
        }
        let name = indices_name(&self.name);
        let ty = PropertyType::parse("int[]").expect("a registered value type");
        if let Some(old) = edit.attribute_type(self.prim, &name) {
            if old != ty {
                return Err(PrimvarError::TypeMismatch(name));
            }
        } else if edit.property_kind(self.prim, &name).is_some() {
            return Err(PrimvarError::TypeMismatch(name));
        } else {
            edit.create_attribute(self.prim, &name, ty);
        }
        let value = crate::value::write_int_array_shared(indices, edit.tokens());
        edit.set_value(self.prim, &name, time, value);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usd_geom::{Mesh, MeshEdit};
    use alloc::vec;
    use layerstack::{
        EditTarget, FieldValue, InMemoryStore, Layer, LayerId, LiveStage, MetadataEditReason,
        MetadataTarget, PropertyDeclaration, PropertyKind, StageOptions, Variability,
    };

    fn edit_fixture() -> (InMemoryStore, LiveStage, EditTarget, PathId) {
        let mut store = InMemoryStore::default();
        let root = LayerId(1);
        let path = store.path("/Mesh");
        store.insert_layer(Layer::new(root));
        let options = StageOptions {
            schemas: Some(Arc::new(crate::registry(
                &[crate::Domain::UsdGeom],
                store.tokens(),
            ))),
            ..Default::default()
        };
        let live = LiveStage::compose(&mut store, root, options);
        (store, live, EditTarget::for_layer(root), path)
    }

    #[test]
    fn indexed_primvar_creation_retains_the_supplied_index_buffer() {
        let (mut store, mut live, target, path) = edit_fixture();
        let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
        let mesh = Mesh::define(&mut edit, path).unwrap();
        let indices = Arc::new(vec![1, 0]);
        mesh.create_indexed_primvar_shared(
            &mut edit,
            "weight",
            PropertyType::parse("float[]").unwrap(),
            Value::array(vec![Value::Float(1.), Value::Float(2.)]),
            Arc::clone(&indices),
            "vertex",
            1,
        )
        .unwrap();
        let txn = edit.finish();
        live.apply(&mut store, &txn).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let var = Primvar::new(&scene, path, "weight").unwrap();
        assert!(Arc::ptr_eq(&indices, &var.indices(Time::Default).unwrap()));
    }

    #[test]
    fn primvar_creation_can_leave_element_size_unauthored() {
        let (mut store, mut live, target, path) = edit_fixture();
        let mut edit = SchemaEdit::new(live.stage(), &mut store, target.clone()).unwrap();
        let mesh = Mesh::define(&mut edit, path).unwrap();
        let ty = PropertyType::parse("float[]").unwrap();
        let values = || Value::array(vec![Value::Float(1.), Value::Float(2.)]);
        mesh.create_indexed_primvar(
            &mut edit,
            "indexed",
            ty.clone(),
            values(),
            &[0],
            "vertex",
            None,
        )
        .unwrap();
        mesh.create_nonindexed_primvar(&mut edit, "plain", ty.clone(), values(), "vertex", None)
            .unwrap();
        mesh.create_indexed_primvar(&mut edit, "pair", ty.clone(), values(), &[0], "vertex", 2)
            .unwrap();
        mesh.create_nonindexed_primvar(&mut edit, "pair", ty, values(), "vertex", None)
            .unwrap();
        let txn = edit.finish();
        live.apply(&mut store, &txn).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let prim = store.layer(target.layer()).unwrap().prim(path).unwrap();
        let key = store.tokens().intern("elementSize");
        for (name, size, indexed) in [
            ("indexed", None, true),
            ("plain", None, false),
            ("pair", Some(2), false),
        ] {
            let property = prim
                .property(store.tokens().intern(alloc::format!("primvars:{name}")))
                .unwrap();
            assert_eq!(
                property.metadata(key),
                size.map(|v| FieldValue::Value(Value::Int(v))).as_ref()
            );
            let pv = Primvar::new(&scene, path, name).unwrap();
            assert_eq!(pv.element_size(), size.unwrap_or(1));
            assert_eq!(pv.is_indexed(), indexed);
        }
    }

    #[test]
    fn geometry_interpolation_tokens_round_trip() {
        for (value, token) in [
            (PrimvarInterpolation::Constant, "constant"),
            (PrimvarInterpolation::Uniform, "uniform"),
            (PrimvarInterpolation::Varying, "varying"),
            (PrimvarInterpolation::Vertex, "vertex"),
            (PrimvarInterpolation::FaceVarying, "faceVarying"),
        ] {
            assert_eq!(value.token(), token);
            assert_eq!(PrimvarInterpolation::from_token(token), Some(value));
        }
        for token in ["", "linear", "FaceVarying"] {
            assert_eq!(PrimvarInterpolation::from_token(token), None);
        }
    }

    #[test]
    fn authors_normals_interpolation_before_values_on_a_pending_mesh() {
        let (mut store, mut live, target, path) = edit_fixture();
        let normal_array = Arc::new(vec![[0., 0., 1.]; 3]);
        let mut edit = SchemaEdit::new(live.stage(), &mut store, target.clone()).unwrap();
        Mesh::define(&mut edit, path)
            .unwrap()
            .set_normals_interpolation(&mut edit, PrimvarInterpolation::FaceVarying)
            .unwrap()
            .set_normals_shared(&mut edit, Arc::clone(&normal_array));
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
        let mesh = Mesh::get(&Scene::new(live.stage(), &store), path).unwrap();
        assert_eq!(
            mesh.property_metadata(PointBased::NORMALS)
                .unwrap()
                .interpolation(),
            Some("faceVarying")
        );
        let normals = store.property_path("/Mesh.normals");
        let authored = store
            .layer(target.layer())
            .unwrap()
            .property(normals)
            .unwrap();
        assert_eq!(
            authored.type_name.as_ref().unwrap().type_name(),
            "normal3f[]"
        );
        assert_eq!(authored.variability, Variability::Varying);
        assert!(!authored.custom);

        let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
        MeshEdit::new(&edit, path)
            .unwrap()
            .unwrap()
            .set_normals_interpolation(&mut edit, PrimvarInterpolation::Vertex)
            .unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
        let mesh = Mesh::get(&Scene::new(live.stage(), &store), path).unwrap();
        assert_eq!(
            mesh.property_metadata(PointBased::NORMALS)
                .unwrap()
                .interpolation(),
            Some("vertex")
        );
        assert!(Arc::ptr_eq(&mesh.normals().unwrap(), &normal_array));
    }

    #[test]
    fn refuses_normals_interpolation_on_a_relationship_without_adding_edits() {
        let (mut store, live, target, path) = edit_fixture();
        let property = store.property_path("/Mesh.normals");
        let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
        let mesh = Mesh::define(&mut edit, path).unwrap();
        assert!(edit.declare_property(
            property,
            &PropertyDeclaration {
                kind: PropertyKind::Relationship,
                type_name: None,
                variability: Variability::Uniform,
                custom: false,
            }
        ));
        let before = edit.transaction().clone();
        assert!(matches!(
            mesh.set_normals_interpolation(&mut edit, PrimvarInterpolation::Uniform),
            Err(MetadataError::Field(error))
                if error.target == MetadataTarget::Relationship
                    && error.reason == MetadataEditReason::NotForSpec
        ));
        assert_eq!(edit.transaction(), &before);
    }
}

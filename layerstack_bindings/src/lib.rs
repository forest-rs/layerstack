// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared, safe representations for native and WebAssembly language bindings.
//! The adapters own foreign handles and wire formats. This crate describes
//! materialized USD values without copying their storage and identifies
//! authored reference and payload list entries in the edit target.
#![no_std]

extern crate alloc;

use alloc::sync::Arc;
use core::slice;
use layerstack::{
    ArcKind, Contribution, EditTarget, IgnoreCause, Layer, LayerStore, ListOp, OpinionRole, PathId,
    PathInterner, PropertyField, Reference, SpecPath, TokenId, TypedArray, Value, ValueType,
    value_clips::{
        ClipAssetRole, ClipAssetStatus, ClipAssetUnavailable, ClipDemandReason, ClipEvalError,
        ClipIssueKind,
    },
};

/// Classify a concrete absolute USD path: 1 for a prim or pseudo-root,
/// 2 for a property, 0 for other path text. AOUSD Core §7.3.3 and §7.4.
#[must_use]
pub fn path_kind(path: &str) -> u8 {
    let prim = |text: &str| {
        text == "/"
            || text
                .strip_prefix('/')
                .is_some_and(|segments| segments.split('/').all(layerstack::ident::is_identifier))
    };
    if prim(path) {
        1
    } else if layerstack::PropertyPath::split(path).is_ok_and(|(owner, property)| {
        prim(owner) && property.split(':').all(layerstack::ident::is_identifier)
    }) {
        2
    } else {
        0
    }
}

/// The name of a clip asset's role; `""` for a role this build does not
/// name.
#[must_use]
pub fn clip_role(role: ClipAssetRole) -> &'static str {
    match role {
        ClipAssetRole::Value => "value",
        ClipAssetRole::Manifest => "manifest",
        ClipAssetRole::TemplateCandidate => "templateCandidate",
        _ => "",
    }
}

/// The name of why a clip query needs an asset; `""` for a reason this
/// build does not name.
#[must_use]
pub fn clip_demand_reason(reason: ClipDemandReason) -> &'static str {
    match reason {
        ClipDemandReason::Manifest => "manifest",
        ClipDemandReason::AutomaticManifest => "automaticManifest",
        ClipDemandReason::ActiveInterval => "activeInterval",
        ClipDemandReason::LowerInterpolationBound => "lowerInterpolationBound",
        ClipDemandReason::UpperInterpolationBound => "upperInterpolationBound",
        ClipDemandReason::TemplateSchedule => "templateSchedule",
        ClipDemandReason::MissingValueSearch => "missingValueSearch",
        ClipDemandReason::StrongerSourceComposition => "strongerSourceComposition",
        ClipDemandReason::SingleClipSamples => "singleClipSamples",
        _ => "",
    }
}

/// The code of a clip set's preparation issue; `""` for a kind this build
/// does not name.
#[must_use]
pub fn clip_issue_code(kind: &ClipIssueKind) -> &'static str {
    match kind {
        ClipIssueKind::InvalidMetadata(_) => "invalidMetadata",
        ClipIssueKind::InvalidTemplate => "invalidTemplate",
        ClipIssueKind::UnresolvedTemplate => "unresolvedTemplate",
        ClipIssueKind::UnsupportedSpline => "unsupportedSpline",
        ClipIssueKind::InvalidSchedule => "invalidSchedule",
        ClipIssueKind::AssetExpression { .. } => "assetExpression",
        _ => "",
    }
}

/// The code of a clip evaluation error; `""` for one this build does not
/// name.
#[must_use]
pub fn clip_eval_code(error: ClipEvalError) -> &'static str {
    match error {
        ClipEvalError::EmptySchedule => "emptySchedule",
        ClipEvalError::InvalidActivation => "invalidActivation",
        ClipEvalError::InvalidTimeMapping => "invalidTimeMapping",
        ClipEvalError::InvalidSamples => "invalidSamples",
        ClipEvalError::InvalidQuery => "invalidQuery",
        ClipEvalError::UnsupportedSpline => "unsupportedSpline",
        ClipEvalError::InvalidSpline => "invalidSpline",
        _ => "",
    }
}

/// Residency of a planned value-clip source.
#[must_use]
pub fn clip_status(status: ClipAssetStatus) -> &'static str {
    match status {
        ClipAssetStatus::Loaded(_) => "loaded",
        ClipAssetStatus::Unavailable(ClipAssetUnavailable::Missing) => "missing",
        ClipAssetStatus::Unavailable(ClipAssetUnavailable::NotResident(_)) => "notResident",
        ClipAssetStatus::Unavailable(_) => "unanswered",
    }
}

/// The name of an arc kind, as records give it.
#[must_use]
pub fn arc_name(arc: ArcKind) -> &'static str {
    match arc {
        ArcKind::Local => "local",
        ArcKind::Inherits => "inherits",
        ArcKind::Variants => "variants",
        ArcKind::Relocates => "relocates",
        ArcKind::References => "references",
        ArcKind::Payloads => "payloads",
        ArcKind::Specializes => "specializes",
    }
}

/// Stable role and detail for a consulted opinion (AOUSD Core §12.3).
/// The empty detail means that no contribution or cause applies.
#[must_use]
pub fn opinion_role(role: &OpinionRole) -> (&'static str, &'static str) {
    match role {
        OpinionRole::Contributed(contribution) => (
            "contributed",
            match contribution {
                Contribution::Value => "value",
                Contribution::ArrayEdit => "arrayEdit",
                Contribution::Dictionary(_) => "dictionary",
                Contribution::ListEdit => "listEdit",
                // A contribution this build does not name.
                _ => "",
            },
        ),
        OpinionRole::Block => ("block", ""),
        OpinionRole::Ignored(cause) => (
            "ignored",
            match cause {
                IgnoreCause::Shadowed => "shadowed",
                IgnoreCause::CutOffByBlock => "cutOffByBlock",
                IgnoreCause::Incompatible => "incompatible",
                // A cause this build does not name.
                _ => "",
            },
        ),
    }
}

/// Shared predicate for stage traversal and child navigation (AOUSD Core
/// §11.3.3 and §11.5). Both the default and all-prims predicates stop at
/// native instance roots unless the caller opts into instance proxies.
#[must_use]
pub fn prim_predicate(include_all: bool, instance_proxies: bool) -> layerstack::PrimPredicate {
    let mut predicate = if include_all {
        layerstack::PrimPredicate::ALL
    } else {
        layerstack::PrimPredicate::DEFAULT
    };
    predicate.traverse_instance_proxies = instance_proxies;
    predicate
}

/// Composed property paths connected to an attribute, in list order.
pub fn connection_paths<'a>(
    attribute: layerstack::Attribute<'a>,
    store: &'a dyn LayerStore,
) -> impl Iterator<Item = alloc::string::String> + 'a {
    attribute
        .connections()
        .into_iter()
        .map(move |target| target.display(store.paths(), store.tokens()))
}

/// Finds the existing reference or payload at the edit target's mapped spec
/// path. Matches the authored asset path, target, layer offset and custom data.
///
/// OpenUSD's `UsdReferences::AddReference` moves an existing list item.
/// A resolved reference can carry a different layer identity from a new
/// reference constructed from the same asset path. Reuse the stored item so
/// list equality moves it without creating a duplicate. Search only the
/// authoring layer because each layer anchors its own asset paths.
///
/// See AOUSD Core §10.3.2.1 (reference fields), §12.3.2.1 (layer offsets),
/// §12.4 (list operations) and §16.2.17.5 (reference custom data).
#[must_use]
pub fn held_arc(
    store: &dyn LayerStore,
    target: &EditTarget,
    path: PathId,
    payload: bool,
    wanted: &Reference,
) -> Option<Reference> {
    let paths = store.paths();
    let site = target.map_to_spec_path(path, paths)?;
    let list = authored_arcs(store.layer(target.layer())?, &site, paths, payload)?;
    let wanted_asset = wanted.asset_path();
    list.explicit
        .iter()
        .flatten()
        .chain(&list.prepend)
        .chain(&list.append)
        .chain(&list.add)
        .chain(&list.delete)
        .filter(|item| {
            item.target == wanted.target
                && item.layer_offset == wanted.layer_offset
                && item.asset_path() == wanted_asset
        })
        .find(|item| {
            // The item with the custom data wanted is the item itself.
            let mut named = (*item).clone();
            named.custom_data.clone_from(&wanted.custom_data);
            named == **item
        })
        .cloned()
}

/// Returns the reference or payload list authored on a prim or variant spec.
#[must_use]
pub fn authored_arcs<'l>(
    layer: &'l Layer,
    site: &SpecPath,
    paths: &PathInterner,
    payload: bool,
) -> Option<&'l ListOp<Reference>> {
    let (references, payloads) = match layer.prim_at(site) {
        Some(prim) => (&prim.references, &prim.payloads),
        None => {
            let variant = layer.variant_spec_at(site, paths)?;
            (&variant.references, &variant.payloads)
        }
    };
    Some(if payload { payloads } else { references })
}

/// Field spelling and optional metadata key for a change notice (AOUSD Core §12).
#[must_use]
pub fn property_field(field: PropertyField) -> (&'static str, Option<TokenId>) {
    match field {
        PropertyField::Default => ("default", None),
        PropertyField::Animation => ("animation", None),
        PropertyField::TimeSamples => ("timeSamples", None),
        PropertyField::Targets => ("targets", None),
        PropertyField::Metadata(key) => ("metadata", Some(key)),
        _ => ("other", None),
    }
}

/// Scalar storage for the native ABI. A bool uses a byte at the boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Storage {
    /// Boolean, represented as a zero or one byte.
    Bool = 1,
    /// Unsigned byte.
    U8 = 2,
    /// Signed 32-bit integer.
    I32 = 3,
    /// Unsigned 32-bit integer.
    U32 = 4,
    /// Signed 64-bit integer.
    I64 = 5,
    /// Unsigned 64-bit integer.
    U64 = 6,
    /// Raw IEEE binary16 bits.
    HalfBits = 7,
    /// IEEE binary32.
    F32 = 8,
    /// IEEE binary64.
    F64 = 9,
}

/// Borrowed, native-endian components of a materialized USD value.
#[derive(Clone, Copy, Debug)]
pub enum Components<'a> {
    /// Boolean, represented as a zero or one byte.
    Bool(&'a [bool]),
    /// Unsigned byte.
    U8(&'a [u8]),
    /// Signed 32-bit integer.
    I32(&'a [i32]),
    /// Unsigned 32-bit integer.
    U32(&'a [u32]),
    /// Signed 64-bit integer.
    I64(&'a [i64]),
    /// Unsigned 64-bit integer.
    U64(&'a [u64]),
    /// Raw IEEE binary16 bits.
    HalfBits(&'a [u16]),
    /// IEEE binary32.
    F32(&'a [f32]),
    /// IEEE binary64.
    F64(&'a [f64]),
}

impl Components<'_> {
    /// Exact byte length of the borrowed scalar slice.
    #[must_use]
    pub fn byte_len(self) -> usize {
        match self {
            Self::Bool(data) => size_of_val(data),
            Self::U8(data) => size_of_val(data),
            Self::I32(data) => size_of_val(data),
            Self::U32(data) => size_of_val(data),
            Self::I64(data) => size_of_val(data),
            Self::U64(data) => size_of_val(data),
            Self::HalfBits(data) => size_of_val(data),
            Self::F32(data) => size_of_val(data),
            Self::F64(data) => size_of_val(data),
        }
    }

    /// Start of the borrowed buffer, valid for the lifetime of its backing value.
    pub fn pointer(self) -> *const core::ffi::c_void {
        match self {
            Self::Bool(data) => data.as_ptr().cast(),
            Self::U8(data) => data.as_ptr().cast(),
            Self::I32(data) => data.as_ptr().cast(),
            Self::U32(data) => data.as_ptr().cast(),
            Self::I64(data) => data.as_ptr().cast(),
            Self::U64(data) => data.as_ptr().cast(),
            Self::HalfBits(data) => data.as_ptr().cast(),
            Self::F32(data) => data.as_ptr().cast(),
            Self::F64(data) => data.as_ptr().cast(),
        }
    }
}

/// The storage shape of a single value or a homogeneous array.
#[derive(Debug)]
pub struct Parts<'a> {
    /// Storage type, independent of the declared role.
    pub kind: ValueType,
    /// Number of logical elements.
    pub elements: usize,
    /// Whether the source was an array, including length zero or one.
    pub is_array: bool,
    /// All components in element order.
    pub data: Components<'a>,
}

// AOUSD Core §6.2–§6.3: the storage kind and shape describe the native
// scalars. PropertyType independently retains the declared role.
macro_rules! native_numeric {
    (
        scalar: $( $s:ident => $s_store:ident ),* $(,)?;
        tuple: $( $v:ident => $kind:ident, $v_store:ident, $n:literal ),* $(,)?
    ) => {
        /// Scalar encoding of a numeric USD type.
        #[must_use]
        pub fn storage(kind: ValueType) -> Option<Storage> {
            match kind.storage() {
                $( ValueType::$s => Some(Storage::$s_store), )*
                $( ValueType::$kind => Some(Storage::$v_store), )*
                _ => None,
            }
        }

        /// Borrows flat components without decoding a deferred array.
        #[must_use]
        pub fn array_parts(array: &TypedArray) -> Option<Parts<'_>> {
            let (kind, data) = match array {
                $( TypedArray::$s(items) => (ValueType::$s, Components::$s_store(items)), )*
                $( TypedArray::$v(items) => (ValueType::$kind, Components::$v_store(items.as_flattened())), )*
                _ => return None,
            };
            Some(Parts { kind, elements: array.len(), is_array: true, data })
        }

        /// Borrows materialized numeric data, preserving its tuple shape.
        #[must_use]
        pub fn parts(value: &Value) -> Option<Parts<'_>> {
            let (kind, data) = match value {
                $( Value::$s(item) => (ValueType::$s, Components::$s_store(slice::from_ref(item))), )*
                $( Value::$v(items) => (ValueType::$kind, Components::$v_store(items.as_slice())), )*
                Value::TypedArray(array) => return array_parts(array),
                _ => return None,
            };
            Some(Parts { kind, elements: 1, is_array: false, data })
        }

        /// Copies a flat buffer into a USD value. Rejects incompatible storage
        /// or incomplete elements, including multiple values for a scalar.
        #[must_use]
        pub fn make(kind: ValueType, is_array: bool, data: Components<'_>) -> Option<Value> {
            Some(match (kind.storage(), data) {
                $( (ValueType::$s, Components::$s_store(items)) => {
                    if is_array {
                        Value::TypedArray(TypedArray::$s(Arc::new(items.to_vec())))
                    } else {
                        let [item] = items else { return None };
                        Value::$s(*item)
                    }
                } )*
                $( (ValueType::$kind, Components::$v_store(items)) => {
                    let (items, remainder) = items.as_chunks::<$n>();
                    if !remainder.is_empty() { return None; }
                    if is_array {
                        Value::TypedArray(TypedArray::$v(Arc::new(items.to_vec())))
                    } else {
                        let [item] = items else { return None };
                        Value::$v((*item).into())
                    }
                } )*
                _ => return None,
            })
        }
    };
}

native_numeric! {
    scalar:
        Bool => Bool, UChar => U8, Int => I32, UInt => U32, Int64 => I64,
        UInt64 => U64, Half => HalfBits, Float => F32, Double => F64,
        TimeCode => F64, Duration => F64;
    tuple:
        Vec2i => Int2, I32, 2, Vec3i => Int3, I32, 3, Vec4i => Int4, I32, 4,
        Vec2h => Half2, HalfBits, 2, Vec3h => Half3, HalfBits, 3, Vec4h => Half4, HalfBits, 4,
        Vec2f => Float2, F32, 2, Vec3f => Float3, F32, 3, Vec4f => Float4, F32, 4,
        Vec2d => Double2, F64, 2, Vec3d => Double3, F64, 3, Vec4d => Double4, F64, 4,
        Quath => Quath, HalfBits, 4, Quatf => Quatf, F32, 4, Quatd => Quatd, F64, 4,
        Matrix2d => Matrix2d, F64, 4, Matrix3d => Matrix3d, F64, 9, Matrix4d => Matrix4d, F64, 16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_arrays_preserve_shape_even_when_empty() {
        for data in [&[][..], &[1., 2., 3.][..], &[1., 2., 3., 4., 5., 6.][..]] {
            let value = make(ValueType::Float3, true, Components::F32(data)).unwrap();
            let view = parts(&value).unwrap();
            assert!(view.is_array);
            assert_eq!(view.kind, ValueType::Float3);
            assert_eq!(view.elements, data.len() / 3);
            assert_eq!(view.data.byte_len(), size_of_val(data));
            assert!(matches!(view.data, Components::F32(slice) if slice == data));
        }
    }

    #[test]
    fn rejects_incomplete_tuples_wrong_storage_and_wrong_scalar_counts() {
        assert!(make(ValueType::Float3, true, Components::F32(&[1., 2.])).is_none());
        assert!(make(ValueType::Float3, true, Components::F64(&[1., 2., 3.])).is_none());
        assert!(make(ValueType::Float3, false, Components::F32(&[])).is_none());
        assert!(make(ValueType::Float, false, Components::F32(&[1., 2.])).is_none());
    }
}

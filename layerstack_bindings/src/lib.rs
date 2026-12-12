// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared, safe representations for native and WebAssembly language bindings.
//! The adapters own foreign handles and wire formats. This crate describes
//! materialized USD values without copying their storage.
#![no_std]

extern crate alloc;

use alloc::sync::Arc;
use core::slice;
use layerstack::{PropertyField, TokenId, TypedArray, Value, ValueType};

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

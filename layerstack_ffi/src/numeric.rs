// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact numeric storage shared across native binding values.

use std::slice;

use layerstack::{PropertyType, Time, TypedArray, Value, ValueType};

use crate::document::{Document, FAILED, Failure, INVALID_ARGUMENT};

/// Scalar storage for the native ABI. A bool uses a byte at the boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Storage {
    Bool = 1,
    U8 = 2,
    I32 = 3,
    U32 = 4,
    I64 = 5,
    U64 = 6,
    HalfBits = 7,
    F32 = 8,
    F64 = 9,
}

impl Storage {
    pub(crate) fn from_code(code: u32) -> Result<Self, Failure> {
        Ok(match code {
            1 => Self::Bool,
            2 => Self::U8,
            3 => Self::I32,
            4 => Self::U32,
            5 => Self::I64,
            6 => Self::U64,
            7 => Self::HalfBits,
            8 => Self::F32,
            9 => Self::F64,
            _ => return Err(Failure::argument("unknown numeric component storage")),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Components<'a> {
    Bool(&'a [bool]),
    U8(&'a [u8]),
    I32(&'a [i32]),
    U32(&'a [u32]),
    I64(&'a [i64]),
    U64(&'a [u64]),
    HalfBits(&'a [u16]),
    F32(&'a [f32]),
    F64(&'a [f64]),
}

impl Components<'_> {
    pub(crate) fn pointer(self) -> *const std::ffi::c_void {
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

#[derive(Debug)]
pub(crate) struct Numeric {
    pub(crate) property_type: PropertyType,
    pub(crate) value: Value,
    pub(crate) layout: Layout,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub(crate) storage: Storage,
    pub(crate) components: usize,
    pub(crate) dimensions: &'static [usize],
    pub(crate) elements: usize,
}

struct Parts<'a> {
    kind: ValueType,
    elements: usize,
    is_array: bool,
    data: Components<'a>,
}

// AOUSD Core §6.2–§6.3: the storage kind and shape describe the native
// scalars. PropertyType independently retains the declared role.
macro_rules! native_numeric {
    (
        scalar: $( $s:ident => $s_store:ident ),* $(,)?;
        tuple: $( $v:ident => $kind:ident, $v_store:ident, $n:literal ),* $(,)?
    ) => {
        fn storage(kind: ValueType) -> Option<Storage> {
            match kind {
                $( ValueType::$s => Some(Storage::$s_store), )*
                $( ValueType::$kind => Some(Storage::$v_store), )*
                _ => None,
            }
        }

        fn parts(value: &Value) -> Option<Parts<'_>> {
            let (kind, data) = match value {
                $( Value::$s(item) => (ValueType::$s, Components::$s_store(slice::from_ref(item))), )*
                $( Value::$v(items) => (ValueType::$kind, Components::$v_store(items.as_slice())), )*
                Value::TypedArray(array) => {
                    let (kind, data) = match array {
                        $( TypedArray::$s(items) => (ValueType::$s, Components::$s_store(items)), )*
                        $( TypedArray::$v(items) => (ValueType::$kind, Components::$v_store(items.as_flattened())), )*
                        _ => return None,
                    };
                    return Some(Parts { kind, elements: array.len(), is_array: true, data });
                }
                _ => return None,
            };
            Some(Parts { kind, elements: 1, is_array: false, data })
        }

        fn make(kind: ValueType, is_array: bool, data: Components<'_>) -> Option<Value> {
            Some(match (kind, data) {
                $( (ValueType::$s, Components::$s_store(items)) => {
                    if is_array {
                        Value::TypedArray(TypedArray::$s(std::sync::Arc::new(items.to_vec())))
                    } else {
                        Value::$s(*items.first()?)
                    }
                } )*
                $( (ValueType::$kind, Components::$v_store(items)) => {
                    let (items, remainder) = items.as_chunks::<$n>();
                    debug_assert!(remainder.is_empty());
                    if is_array {
                        Value::TypedArray(TypedArray::$v(std::sync::Arc::new(items.to_vec())))
                    } else {
                        Value::$v((*items.first()?).into())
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

pub(crate) fn read(document: &Document, path: &str, time: Time) -> Result<Numeric, Failure> {
    let attr = document
        .view()
        .attribute(path)
        .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
    let name = attr
        .type_name()
        .ok_or_else(|| Failure::unsupported("attribute has no declared type"))?;
    let property_type = parse_type(name)?;
    let resolved = attr
        .get(time)
        .ok_or_else(|| Failure::missing("value.not_found", path))?;
    Numeric::snapshot(property_type, resolved.value)
}

pub(crate) fn parse_type(name: &str) -> Result<PropertyType, Failure> {
    let property_type = PropertyType::parse(name)
        .map_err(|_| Failure::unsupported(format!("unknown numeric type {name}")))?;
    registered_storage(&property_type)?;
    Ok(property_type)
}

fn registered_storage(property_type: &PropertyType) -> Result<(ValueType, Storage), Failure> {
    property_type
        .value_type()
        .and_then(|kind| storage(kind.storage()).map(|scalar| (kind, scalar)))
        .ok_or_else(|| {
            Failure::unsupported(format!(
                "{} has no flat numeric storage",
                property_type.type_name()
            ))
        })
}

pub(crate) fn validate(
    property_type: &PropertyType,
    scalar: Storage,
    scalar_count: usize,
) -> Result<(), Failure> {
    let (kind, expected) = registered_storage(property_type)?;
    let components = kind.dimensions().iter().product::<usize>();
    if scalar != expected {
        return Err(Failure::new(
            INVALID_ARGUMENT,
            "value.storage",
            format!(
                "{} requires {expected:?} components",
                property_type.type_name()
            ),
        ));
    }
    if !scalar_count.is_multiple_of(components)
        || (!property_type.is_array() && scalar_count != components)
    {
        return Err(Failure::new(
            INVALID_ARGUMENT,
            "value.shape",
            format!(
                "{} requires {components} components per element",
                property_type.type_name()
            ),
        ));
    }
    Ok(())
}

impl Numeric {
    pub(crate) fn from_components(
        property_type: PropertyType,
        data: Components<'_>,
    ) -> Result<Self, Failure> {
        // The ABI has checked the scalar buffer's storage and size before
        // constructing this borrowed slice.
        let (kind, _) = registered_storage(&property_type)?;
        let value = make(kind.storage(), property_type.is_array(), data)
            .ok_or_else(|| Failure::argument("numeric type and components differ"))?;
        Self::snapshot(property_type, value)
    }

    fn snapshot(property_type: PropertyType, value: Value) -> Result<Self, Failure> {
        let (kind, storage) = registered_storage(&property_type)?;
        let decode = |error: &layerstack::ArrayReadError| {
            Failure::new(FAILED, "value.decode", error.to_string())
        };
        let value = match value.try_materialize().map_err(decode)? {
            Value::TypedArray(array) => {
                Value::TypedArray(array.try_materialize().map_err(decode)?.clone())
            }
            Value::Array(items) if property_type.is_array() => Value::array_from_iter(
                items.iter().cloned(),
                property_type.default_array_element().as_ref(),
            ),
            value => value.clone(),
        };
        let layout = match parts(&value) {
            Some(parts)
                if parts.kind == kind.storage() && parts.is_array == property_type.is_array() =>
            {
                Layout {
                    storage,
                    components: kind.dimensions().iter().product(),
                    dimensions: kind.dimensions(),
                    elements: parts.elements,
                }
            }
            _ => {
                return Err(Failure::new(
                    FAILED,
                    "value.type",
                    format!(
                        "resolved value does not have {} storage",
                        property_type.type_name()
                    ),
                ));
            }
        };
        Ok(Self {
            property_type,
            value,
            layout,
        })
    }

    pub(crate) fn data(&self) -> Components<'_> {
        parts(&self.value)
            .expect("numeric snapshot has validated storage")
            .data
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Values across the boundary: composed values as the wrapper receives
//! them ([`encode`]), and values the wrapper sends for edits ([`decode`]).
//!
//! A value is the record `[type, tag, ...]`, `type` its value type name
//! (`float`, `point3f[]`) and `tag` its shape:
//!
//! - `"s"`, `[type, "s", value]`: a scalar. Numbers are numbers, `int64`
//!   and `uint64` are `bigint`s, text types (`string`, `token`, `asset`,
//!   `pathExpression`, `pathText`, and `unregistered` for metadata text kept
//!   unparsed) are strings, and a `half` is its `float` value.
//! - `"t"`, `[type, "t", numbers]`: a vector, matrix (row-major) or
//!   quaternion (stored imaginary first, `[i, j, k, r]`).
//! - `"a"`, `[type, "a", scalar, components, length, data]`: an array,
//!   `data` an [`ArrayHandle`] on its `length * components` scalars (half
//!   floats as raw bits, `bool` as bytes), which stay in Wasm memory, or,
//!   for text, a list of strings.
//! - `"d"`, `[type, "d", [[key, value], ...]]`: a dictionary.
//! - `"l"`, `[type, "l", [value, ...]]`: a list no buffer holds.
//! - `"x"`, `[type, "x"]`: a value the bindings do not represent.
//!
//! A value the wrapper sends is a [`ValueInput`]: a value type name and
//! its scalars in one buffer, in the layout `encode` produces (tuples
//! flattened, matrices row-major, quaternions `[i, j, k, r]`, half floats
//! as numbers or as raw bits), so a value read can be sent back as it is;
//! an [`ArrayHandle`] read is sent back as it is, sharing its buffer.
//!
//! Spec: AOUSD Core §6.2–§6.3 (scene description data types).

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};
use layerstack::sort;

use layerstack::{
    FieldValue, StringArray, TokenInterner, TypedArray, Value, ValueRole, ValueType, half,
};

use crate::{array::ArrayHandle, error::Error, wire::Wire};

/// `value` as a value record, its type named `type_name` when the attribute
/// declares one; `None` for no value (a block or `Null`).
pub(crate) fn encode(
    value: &Value,
    type_name: Option<&str>,
    tokens: &TokenInterner,
) -> Result<Option<Wire>, Error> {
    let named = |default: &str| String::from(type_name.unwrap_or(default));
    let scalar = |default: &str, value: Wire| {
        Wire::List(vec![Wire::Text(named(default)), Wire::text("s"), value])
    };
    let tuple = |default: &str, items: Vec<f64>| {
        Wire::List(vec![
            Wire::Text(named(default)),
            Wire::text("t"),
            Wire::List(items.into_iter().map(Wire::Number).collect()),
        ])
    };
    let halves = |bits: &[u16]| bits.iter().map(|b| f64::from(half::to_f32(*b))).collect();
    let floats = |items: &[f32]| items.iter().map(|v| f64::from(*v)).collect();
    let ints = |items: &[i32]| items.iter().map(|v| f64::from(*v)).collect();
    Ok(Some(match value {
        Value::AnimationBlock | Value::Null | Value::Blocked => return Ok(None),
        Value::Bool(v) => scalar("bool", Wire::Bool(*v)),
        Value::UChar(v) => scalar("uchar", Wire::Number(f64::from(*v))),
        Value::Int(v) => scalar("int", Wire::Number(f64::from(*v))),
        Value::UInt(v) => scalar("uint", Wire::Number(f64::from(*v))),
        Value::Int64(v) => scalar("int64", Wire::Int64(*v)),
        Value::UInt64(v) => scalar("uint64", Wire::UInt64(*v)),
        Value::Half(v) => scalar("half", Wire::Number(f64::from(half::to_f32(*v)))),
        Value::Float(v) => scalar("float", Wire::Number(f64::from(*v))),
        Value::Double(v) => scalar("double", Wire::Number(*v)),
        Value::TimeCode(v) => scalar("timecode", Wire::Number(*v)),
        Value::Duration(v) => scalar("duration", Wire::Number(*v)),
        Value::String(v) => scalar("string", Wire::text(&**v)),
        Value::Token(v) => scalar("token", Wire::text(tokens.resolve(*v))),
        Value::Asset(v) => scalar("asset", Wire::text(&**v)),
        Value::PathExpression(v) => scalar("pathExpression", Wire::text(&**v)),
        // The text OpenUSD keeps for metadata it has no type for, and a
        // relationship's legacy path default.
        Value::Unregistered(v) => scalar("unregistered", Wire::text(&**v)),
        Value::PathText(v) => scalar("pathText", Wire::text(&**v)),
        Value::Vec2d(v) => tuple("double2", v.to_vec()),
        Value::Vec3d(v) => tuple("double3", v.to_vec()),
        Value::Vec4d(v) => tuple("double4", v.to_vec()),
        Value::Vec2f(v) => tuple("float2", floats(v)),
        Value::Vec3f(v) => tuple("float3", floats(v)),
        Value::Vec4f(v) => tuple("float4", floats(v)),
        Value::Vec2h(v) => tuple("half2", halves(v)),
        Value::Vec3h(v) => tuple("half3", halves(v)),
        Value::Vec4h(v) => tuple("half4", halves(v)),
        Value::Vec2i(v) => tuple("int2", ints(v)),
        Value::Vec3i(v) => tuple("int3", ints(v)),
        Value::Vec4i(v) => tuple("int4", ints(v)),
        Value::Matrix2d(v) => tuple("matrix2d", v.to_vec()),
        Value::Matrix3d(v) => tuple("matrix3d", v.to_vec()),
        Value::Matrix4d(v) => tuple("matrix4d", v.to_vec()),
        Value::Quatd(v) => tuple("quatd", v.to_vec()),
        Value::Quatf(v) => tuple("quatf", floats(v)),
        Value::Quath(v) => tuple("quath", halves(v)),
        Value::TypedArray(array) => encode_array(array, type_name, tokens)?,
        Value::Array(items) => encode_list(items, type_name, tokens)?,
        Value::Dictionary(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (key, value) in entries {
                let value = match value {
                    FieldValue::Value(value) => encode(value, None, tokens)?.unwrap_or(Wire::Null),
                    list_op => opaque(list_op_type_name(list_op)),
                };
                out.push(Wire::List(vec![Wire::text(&**key), value]));
            }
            Wire::List(vec![
                Wire::Text(named("dictionary")),
                Wire::text("d"),
                Wire::List(out),
            ])
        }
        Value::Deferred(deferred) => {
            let value = deferred
                .try_materialize()
                .map_err(|error| Error::new("value.decode", error.to_string()))?;
            return encode(value, type_name, tokens);
        }
        Value::Opaque {
            type_name: opaque, ..
        } => Wire::List(vec![
            Wire::Text(String::from(type_name.unwrap_or(tokens.resolve(*opaque)))),
            Wire::text("x"),
        ]),
        Value::ArrayEdit(_) | Value::TypedArrayEdit(_) => {
            Wire::List(vec![Wire::Text(named("arrayEdit")), Wire::text("x")])
        }
        // A value this build does not encode reads as opaque.
        _ => opaque(type_name.unwrap_or("unknown")),
    }))
}

/// The type name of a dictionary entry's list op (`intListOp`), which reads
/// as opaque: a crate file stores list ops in dictionaries
/// (`CrateFile::_PackValue`), but the bindings do not represent them.
fn list_op_type_name(value: &FieldValue) -> &'static str {
    match value {
        FieldValue::TokenListOp(_) => "tokenListOp",
        FieldValue::PathListOp(_) => "pathListOp",
        FieldValue::StringListOp(_) => "stringListOp",
        FieldValue::IntListOp(_) => "intListOp",
        FieldValue::UIntListOp(_) => "uintListOp",
        FieldValue::Int64ListOp(_) => "int64ListOp",
        FieldValue::UInt64ListOp(_) => "uint64ListOp",
        FieldValue::UnregisteredListOp(_) => "unregisteredListOp",
        _ => "unknown",
    }
}

/// The record of a value the wrapper cannot represent, typed `type_name`.
pub(crate) fn opaque(type_name: &str) -> Wire {
    Wire::List(vec![Wire::Text(String::from(type_name)), Wire::text("x")])
}

/// The array record of `array`: a numeric array's buffer as an
/// [`ArrayHandle`] (shared, not copied), a text array's elements as
/// strings.
fn encode_array(
    array: &TypedArray,
    type_name: Option<&str>,
    tokens: &TokenInterner,
) -> Result<Wire, Error> {
    let array = array
        .try_materialize()
        .map_err(|error| Error::new("value.decode", error.to_string()))?;
    let length = array.len();
    if let Some(handle) = ArrayHandle::new(type_name, array) {
        let Wire::List(mut record) = handle.layout() else {
            unreachable!("a layout is a list")
        };
        record.insert(1, Wire::text("a"));
        record.push(Wire::Array(handle));
        return Ok(Wire::List(record));
    }
    let (default, data) = match array {
        TypedArray::Token(items) => (
            "token[]",
            items
                .iter()
                .map(|t| Wire::text(tokens.resolve(*t)))
                .collect(),
        ),
        TypedArray::String(items) => ("string[]", items.iter().map(Wire::text).collect()),
        _ => {
            return Err(Error::new(
                "value.decode",
                "a retained array materialized to another retained array",
            ));
        }
    };
    Ok(Wire::List(vec![
        Wire::Text(String::from(type_name.unwrap_or(default))),
        Wire::text("a"),
        Wire::text("string"),
        Wire::Number(1.0),
        Wire::Number(length as f64),
        Wire::List(data),
    ]))
}

/// The value type name of a list of text elements all of one kind
/// (`asset[]` for `SdfAssetPath`s); `None` for an empty list, or one of
/// mixed or other elements, whose elements name no one type.
fn text_list_type_name(items: &[Value]) -> Option<&'static str> {
    let name = |item: &Value| match item {
        Value::Asset(_) => Some("asset[]"),
        Value::PathExpression(_) => Some("pathExpression[]"),
        Value::String(_) => Some("string[]"),
        Value::Token(_) => Some("token[]"),
        _ => None,
    };
    let first = name(items.first()?)?;
    items[1..]
        .iter()
        .all(|item| name(item) == Some(first))
        .then_some(first)
}

/// A list no buffer holds: text elements (an `asset[]`) as a text array,
/// anything else element by element.
///
/// Without a declared type (a dictionary's entry), a text list is named
/// by its elements, as a buffer-backed array is by its buffer: an
/// `asset[]` entry reads as `asset[]`, and sent back as read it decodes
/// to the list it was, so a dictionary holding one compares equal to
/// itself (a reference's custom data names the reference, OpenUSD's
/// `SdfReference::operator==`). AOUSD Core §6.2–§6.3, §16.2.17.5.
fn encode_list(
    items: &[Value],
    type_name: Option<&str>,
    tokens: &TokenInterner,
) -> Result<Wire, Error> {
    // Schema fallbacks may hold an untyped empty array. The attribute's
    // declaration still determines the array's scalar storage and layout.
    // AOUSD Core §6.2–§6.3 and §13.3.1.
    if items.is_empty()
        && let Some(name) = type_name
        && let Some((ty, true)) = ValueType::parse(name)
        && !matches!(
            ty.storage(),
            ValueType::String | ValueType::Token | ValueType::Asset | ValueType::PathExpression
        )
        && let Ok(Value::TypedArray(array)) = decode(
            &ValueInput {
                type_name: name.into(),
                data: InputData::Numbers(Vec::new()),
            },
            tokens,
        )
    {
        return encode_array(&array, type_name, tokens);
    }
    let text: Option<Vec<Wire>> = items
        .iter()
        .map(|item| match item {
            Value::Asset(text) | Value::String(text) | Value::PathExpression(text) => {
                Some(Wire::text(&**text))
            }
            Value::Token(token) => Some(Wire::text(tokens.resolve(*token))),
            _ => None,
        })
        .collect();
    let name = String::from(
        type_name
            .or_else(|| text_list_type_name(items))
            .unwrap_or("list"),
    );
    if let Some(text) = text {
        return Ok(Wire::List(vec![
            Wire::Text(name),
            Wire::text("a"),
            Wire::text("string"),
            Wire::Number(1.0),
            Wire::Number(text.len() as f64),
            Wire::List(text),
        ]));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(encode(item, None, tokens)?.unwrap_or(Wire::Null));
    }
    Ok(Wire::List(vec![
        Wire::Text(name),
        Wire::text("l"),
        Wire::List(out),
    ]))
}

/// A value the wrapper sends: its value type name (`double`, `color3f`,
/// `point3f[]`) and its scalars.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ValueInput {
    /// The value type name, roles and `[]` included.
    pub(crate) type_name: String,
    /// The scalars, flattened.
    pub(crate) data: InputData,
}

/// The scalars of a [`ValueInput`], in the buffer the wrapper filled.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum InputData {
    /// Numbers: any numeric type, integers checked to be exact and in
    /// range, `bool` as 0 or 1.
    Numbers(Vec<f64>),
    /// A `Float32Array`: any floating-point type, kept exact for `float`.
    Floats(Vec<f32>),
    /// `bigint`s: any integer type, checked to be in range.
    Int64(Vec<i64>),
    /// `bigint`s from a `BigUint64Array`: any integer type, checked to be
    /// in range.
    UInt64(Vec<u64>),
    /// Half floats as raw bits (a `Uint16Array`), for the half types.
    HalfBits(Vec<u16>),
    /// Text, for `string`, `token`, `asset` and `pathExpression`.
    Text(Vec<String>),
    /// A pinned numeric array ([`ArrayHandle`]), for an array type: its
    /// buffer is shared when the type's storage is the array's, and
    /// converted as its scalars would be otherwise.
    Shared(TypedArray),
    /// A `dictionary`'s entries: each key and the batch slot holding its
    /// value, filled before the dictionary's ([`decode_slot`]).
    Dictionary(Vec<DictionaryEntry>),
}

/// One entry of a dictionary [`ValueInput`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DictionaryEntry {
    /// The key.
    pub(crate) key: String,
    /// The slot of its value in the batch.
    pub(crate) slot: u32,
}

impl InputData {
    fn len(&self) -> usize {
        match self {
            Self::Numbers(items) => items.len(),
            Self::Floats(items) => items.len(),
            Self::Int64(items) => items.len(),
            Self::UInt64(items) => items.len(),
            Self::HalfBits(items) => items.len(),
            Self::Text(items) => items.len(),
            Self::Shared(array) => array.len(),
            Self::Dictionary(entries) => entries.len(),
        }
    }

    /// What the buffer holds, in words, for errors.
    fn describe(&self) -> &'static str {
        match self {
            Self::Numbers(_) => "numbers",
            Self::Floats(_) => "a Float32Array",
            Self::Int64(_) | Self::UInt64(_) => "bigints",
            Self::HalfBits(_) => "half float bits",
            Self::Text(_) => "strings",
            Self::Shared(_) => "an array handle",
            Self::Dictionary(_) => "dictionary entries",
        }
    }
}

/// The largest integer a JavaScript number holds exactly (2^53 - 1).
const SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The layerstack value `input` names: a scalar, a tuple of its type's
/// component count, or an array of any length of those, tokens interned
/// in `tokens`.
///
/// Spec: AOUSD Core §6.2 (scalar types), §6.3 (dimensioned types), §6.5
/// (roles change meaning, not storage).
///
/// # Errors
///
/// - `value.unknown_type`: no registered value type has the name
///   (OpenUSD's `Sdf_ValueTypeRegistry`); `value.unsupported` for
///   `opaque` and `group`, which hold no value.
/// - `value.kind`: the buffer holds the wrong kind of scalar, such as
///   strings for a `float` or numbers for a `token`.
/// - `value.shape`: a scalar or tuple with the wrong number of components,
///   or an array whose length is not a multiple of them.
/// - `value.range`: a number that is not exactly an integer of the type
///   (including one past 2^53, which a number does not hold exactly: send
///   a `bigint`), a `bool` other than 0 or 1, or a finite number a `float`
///   or `half` overflows.
pub(crate) fn decode(input: &ValueInput, tokens: &TokenInterner) -> Result<Value, Error> {
    let name = input.type_name.as_str();
    let Some((value_type, is_array)) = ValueType::parse(name) else {
        return Err(Error::new(
            "value.unknown_type",
            format!(
                "`{name}` is not a registered value type name, such as `double3` or `point3f[]`"
            ),
        ));
    };
    match &input.data {
        InputData::Shared(array) => return decode_shared(input, is_array, array, tokens),
        InputData::Dictionary(_) => return Err(kind_error(&input.data, name)),
        _ => {}
    }
    let storage = value_type.storage();
    let components = components(storage);
    if components == 0 {
        return Err(Error::new(
            "value.unsupported",
            format!("`{name}` holds no value"),
        ));
    }
    let length = input.data.len();
    let fits = if is_array {
        length.is_multiple_of(components)
    } else {
        length == components
    };
    if !fits {
        let expected = if is_array {
            format!("a multiple of {components}")
        } else {
            format!("{components}")
        };
        return Err(Error::new(
            "value.shape",
            format!("`{name}` takes {expected} scalars, but {length} were sent"),
        ));
    }
    let data = &input.data;
    use ValueType as T;
    let value = match (storage, is_array) {
        (T::Bool, false) => Value::Bool(bools(data, name)?[0]),
        (T::Bool, true) => Value::TypedArray(TypedArray::Bool(Arc::new(bools(data, name)?))),
        (T::UChar, false) => Value::UChar(ints(data, name)?[0]),
        (T::UChar, true) => Value::TypedArray(TypedArray::UChar(Arc::new(ints(data, name)?))),
        (T::Int, false) => Value::Int(ints(data, name)?[0]),
        (T::Int, true) => Value::TypedArray(TypedArray::Int(Arc::new(ints(data, name)?))),
        (T::UInt, false) => Value::UInt(ints(data, name)?[0]),
        (T::UInt, true) => Value::TypedArray(TypedArray::UInt(Arc::new(ints(data, name)?))),
        (T::Int64, false) => Value::Int64(ints(data, name)?[0]),
        (T::Int64, true) => Value::TypedArray(TypedArray::Int64(Arc::new(ints(data, name)?))),
        (T::UInt64, false) => Value::UInt64(ints(data, name)?[0]),
        (T::UInt64, true) => Value::TypedArray(TypedArray::UInt64(Arc::new(ints(data, name)?))),
        (T::Half, false) => Value::Half(halves(data, name)?[0]),
        (T::Half, true) => Value::TypedArray(TypedArray::Half(Arc::new(halves(data, name)?))),
        (T::Float, false) => Value::Float(floats(data, name)?[0]),
        (T::Float, true) => Value::TypedArray(TypedArray::Float(Arc::new(floats(data, name)?))),
        (T::Double, false) => Value::Double(doubles(data, name)?[0]),
        (T::Double, true) => Value::TypedArray(TypedArray::Double(Arc::new(doubles(data, name)?))),
        (T::TimeCode, false) => Value::TimeCode(doubles(data, name)?[0]),
        (T::TimeCode, true) => {
            Value::TypedArray(TypedArray::TimeCode(Arc::new(doubles(data, name)?)))
        }
        (T::Duration, false) => Value::Duration(doubles(data, name)?[0]),
        (T::Duration, true) => {
            Value::TypedArray(TypedArray::Duration(Arc::new(doubles(data, name)?)))
        }
        (T::Int2, false) => Value::Vec2i(tuple(&ints(data, name)?)),
        (T::Int3, false) => Value::Vec3i(tuple(&ints(data, name)?)),
        (T::Int4, false) => Value::Vec4i(tuple(&ints(data, name)?)),
        (T::Half2, false) => Value::Vec2h(tuple(&halves(data, name)?)),
        (T::Half3, false) => Value::Vec3h(tuple(&halves(data, name)?)),
        (T::Half4, false) => Value::Vec4h(tuple(&halves(data, name)?)),
        (T::Quath, false) => Value::Quath(tuple(&halves(data, name)?)),
        (T::Float2, false) => Value::Vec2f(tuple(&floats(data, name)?)),
        (T::Float3, false) => Value::Vec3f(tuple(&floats(data, name)?)),
        (T::Float4, false) => Value::Vec4f(tuple(&floats(data, name)?)),
        (T::Quatf, false) => Value::Quatf(tuple(&floats(data, name)?)),
        (T::Double2, false) => Value::Vec2d(tuple(&doubles(data, name)?)),
        (T::Double3, false) => Value::Vec3d(tuple(&doubles(data, name)?)),
        (T::Double4, false) => Value::Vec4d(tuple(&doubles(data, name)?)),
        (T::Quatd, false) => Value::Quatd(tuple(&doubles(data, name)?)),
        (T::Matrix2d, false) => Value::Matrix2d(Box::new(tuple(&doubles(data, name)?))),
        (T::Matrix3d, false) => Value::Matrix3d(Box::new(tuple(&doubles(data, name)?))),
        (T::Matrix4d, false) => Value::Matrix4d(Box::new(tuple(&doubles(data, name)?))),
        (T::Int2, true) => {
            Value::TypedArray(TypedArray::Vec2i(Arc::new(tuples(&ints(data, name)?))))
        }
        (T::Int3, true) => {
            Value::TypedArray(TypedArray::Vec3i(Arc::new(tuples(&ints(data, name)?))))
        }
        (T::Int4, true) => {
            Value::TypedArray(TypedArray::Vec4i(Arc::new(tuples(&ints(data, name)?))))
        }
        (T::Half2, true) => {
            Value::TypedArray(TypedArray::Vec2h(Arc::new(tuples(&halves(data, name)?))))
        }
        (T::Half3, true) => {
            Value::TypedArray(TypedArray::Vec3h(Arc::new(tuples(&halves(data, name)?))))
        }
        (T::Half4, true) => {
            Value::TypedArray(TypedArray::Vec4h(Arc::new(tuples(&halves(data, name)?))))
        }
        (T::Quath, true) => {
            Value::TypedArray(TypedArray::Quath(Arc::new(tuples(&halves(data, name)?))))
        }
        (T::Float2, true) => {
            Value::TypedArray(TypedArray::Vec2f(Arc::new(tuples(&floats(data, name)?))))
        }
        (T::Float3, true) => {
            Value::TypedArray(TypedArray::Vec3f(Arc::new(tuples(&floats(data, name)?))))
        }
        (T::Float4, true) => {
            Value::TypedArray(TypedArray::Vec4f(Arc::new(tuples(&floats(data, name)?))))
        }
        (T::Quatf, true) => {
            Value::TypedArray(TypedArray::Quatf(Arc::new(tuples(&floats(data, name)?))))
        }
        (T::Double2, true) => {
            Value::TypedArray(TypedArray::Vec2d(Arc::new(tuples(&doubles(data, name)?))))
        }
        (T::Double3, true) => {
            Value::TypedArray(TypedArray::Vec3d(Arc::new(tuples(&doubles(data, name)?))))
        }
        (T::Double4, true) => {
            Value::TypedArray(TypedArray::Vec4d(Arc::new(tuples(&doubles(data, name)?))))
        }
        (T::Quatd, true) => {
            Value::TypedArray(TypedArray::Quatd(Arc::new(tuples(&doubles(data, name)?))))
        }
        (T::Matrix2d, true) => Value::TypedArray(TypedArray::Matrix2d(Arc::new(tuples(&doubles(
            data, name,
        )?)))),
        (T::Matrix3d, true) => Value::TypedArray(TypedArray::Matrix3d(Arc::new(tuples(&doubles(
            data, name,
        )?)))),
        (T::Matrix4d, true) => Value::TypedArray(TypedArray::Matrix4d(Arc::new(tuples(&doubles(
            data, name,
        )?)))),
        (T::String, false) => Value::String(Arc::from(texts(data, name)?[0].as_str())),
        (T::String, true) => Value::TypedArray(TypedArray::String(Arc::new(
            texts(data, name)?.iter().collect::<StringArray>(),
        ))),
        (T::Token, false) => Value::Token(tokens.intern(&texts(data, name)?[0])),
        (T::Token, true) => Value::TypedArray(TypedArray::Token(
            texts(data, name)?
                .iter()
                .map(|text| tokens.intern(text))
                .collect(),
        )),
        (T::Asset, false) => Value::Asset(Arc::from(texts(data, name)?[0].as_str())),
        (T::PathExpression, false) => {
            Value::PathExpression(Arc::from(texts(data, name)?[0].as_str()))
        }
        // OpenUSD's `SdfAssetPath` and `SdfPathExpression` arrays have no
        // buffer type here: they are lists of their scalars.
        (T::Asset, true) => Value::Array(
            texts(data, name)?
                .iter()
                .map(|text| Value::Asset(Arc::from(text.as_str())))
                .collect(),
        ),
        (T::PathExpression, true) => Value::Array(
            texts(data, name)?
                .iter()
                .map(|text| Value::PathExpression(Arc::from(text.as_str())))
                .collect(),
        ),
        _ => {
            return Err(Error::new(
                "value.unsupported",
                format!("`{name}` holds no value"),
            ));
        }
    };
    Ok(value)
}

/// How deep dictionaries may nest in one value: deeper is refused, which
/// also stops a batch whose dictionary slots name each other.
const DICTIONARY_DEPTH: usize = 32;

/// The value in slot `slot` of `slots`, as [`decode`] makes it, with a
/// `dictionary`'s entries read from the slots they name: each entry is a
/// value of its own type, and the dictionary is ordered by key, as
/// OpenUSD's `VtDictionary` is.
///
/// Spec: AOUSD Core §6.6.2 (dictionary values).
///
/// # Errors
///
/// `argument.invalid` for a slot never filled; `value.kind` for entries
/// sent for a type that is not `dictionary`, or the reverse;
/// `value.shape` for a key given twice, or dictionaries nested deeper
/// than 32; the errors of [`decode`] for an entry, naming its key.
pub(crate) fn decode_slot(
    slots: &[ValueInput],
    slot: u32,
    tokens: &TokenInterner,
) -> Result<Value, Error> {
    decode_nested(slots, slot, tokens, 0)
}

fn decode_nested(
    slots: &[ValueInput],
    slot: u32,
    tokens: &TokenInterner,
    depth: usize,
) -> Result<Value, Error> {
    let input = slots
        .get(slot as usize)
        .ok_or_else(|| Error::new("argument.invalid", format!("no value in slot {slot}")))?;
    let name = input.type_name.as_str();
    let InputData::Dictionary(entries) = &input.data else {
        if name == "dictionary" {
            return Err(Error::new(
                "value.kind",
                "a `dictionary` takes entries: keys and the values they map to",
            ));
        }
        return decode(input, tokens);
    };
    if name != "dictionary" {
        return Err(kind_error(&input.data, name));
    }
    if depth == DICTIONARY_DEPTH {
        return Err(Error::new(
            "value.shape",
            format!("dictionaries nest deeper than {DICTIONARY_DEPTH}"),
        ));
    }
    let mut out: Vec<(Arc<str>, FieldValue)> = Vec::with_capacity(entries.len());
    for entry in entries {
        let value = decode_nested(slots, entry.slot, tokens, depth + 1).map_err(|error| Error {
            message: format!("dictionary key `{}`: {}", entry.key, error.message),
            ..error
        })?;
        out.push((Arc::from(entry.key.as_str()), value.into()));
    }
    sort::sort_by(&mut out, |a, b| a.0.cmp(&b.0));
    if let Some(pair) = out.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        return Err(Error::new(
            "value.shape",
            format!("dictionary key `{}` is given twice", pair[0].0),
        ));
    }
    Ok(Value::Dictionary(out))
}

/// A shared array as a value of `input`'s type: the array itself when the
/// type's storage is the array's (a `point3f[]` handle sent as a
/// `color3f[]`), else its scalars converted as numbers sent for the type
/// would be (a `float3[]` handle sent as a `double3[]`).
fn decode_shared(
    input: &ValueInput,
    is_array: bool,
    array: &TypedArray,
    tokens: &TokenInterner,
) -> Result<Value, Error> {
    let name = input.type_name.as_str();
    if !is_array {
        return Err(Error::new(
            "value.shape",
            format!("`{name}` is not an array type, and an array handle holds an array"),
        ));
    }
    let probe = ValueInput {
        type_name: input.type_name.clone(),
        data: InputData::Numbers(Vec::new()),
    };
    if let Value::TypedArray(empty) = decode(&probe, tokens)?
        && core::mem::discriminant(&empty) == core::mem::discriminant(array)
    {
        return Ok(Value::TypedArray(array.clone()));
    }
    let data = crate::array::input_data(array).ok_or_else(|| kind_error(&input.data, name))?;
    decode(
        &ValueInput {
            type_name: input.type_name.clone(),
            data,
        },
        tokens,
    )
}

/// The scalars per element of a role-less value type; 0 for one that
/// holds no value.
fn components(storage: ValueType) -> usize {
    use ValueType as T;
    match storage {
        T::Int2 | T::Half2 | T::Float2 | T::Double2 => 2,
        T::Int3 | T::Half3 | T::Float3 | T::Double3 => 3,
        T::Int4 | T::Half4 | T::Float4 | T::Double4 => 4,
        T::Quath | T::Quatf | T::Quatd | T::Matrix2d => 4,
        T::Matrix3d => 9,
        T::Matrix4d => 16,
        T::Opaque => 0,
        _ => 1,
    }
}

fn kind_error(data: &InputData, name: &str) -> Error {
    Error::new(
        "value.kind",
        format!("`{name}` does not take {}", data.describe()),
    )
}

fn range_error(name: &str, what: impl core::fmt::Display) -> Error {
    Error::new("value.range", format!("{what} is not a `{name}` scalar"))
}

/// The scalars as integers of `I`, each exactly representable.
fn ints<I: TryFrom<i128>>(data: &InputData, name: &str) -> Result<Vec<I>, Error> {
    let mut out = Vec::new();
    each_integer(data, name, &mut |integer| match I::try_from(integer) {
        Ok(integer) => {
            out.push(integer);
            true
        }
        Err(_) => false,
    })?;
    Ok(out)
}

/// Passes each scalar of `data` as an integer to `push`, in order, failing
/// at the first that is not an integer or that `push` refuses (returns
/// `false` for). One walk for every integer type [`ints`] makes.
fn each_integer(
    data: &InputData,
    name: &str,
    push: &mut dyn FnMut(i128) -> bool,
) -> Result<(), Error> {
    match data {
        InputData::Numbers(items) => {
            for &number in items {
                match exact_integer(number) {
                    Some(integer) if push(i128::from(integer)) => {}
                    _ => return Err(range_error(name, number)),
                }
            }
        }
        InputData::Int64(items) => {
            for &integer in items {
                if !push(i128::from(integer)) {
                    return Err(range_error(name, integer));
                }
            }
        }
        InputData::UInt64(items) => {
            for &integer in items {
                if !push(i128::from(integer)) {
                    return Err(range_error(name, integer));
                }
            }
        }
        _ => return Err(kind_error(data, name)),
    }
    Ok(())
}

/// `number` as an integer, when it is one a number holds exactly.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the number is integral and within 2^53, so the cast is exact"
)]
fn exact_integer(number: f64) -> Option<i64> {
    let integer = number as i64;
    // `f64::fract` needs `std`; a round trip through `i64` checks the same.
    let exact = integer as f64 == number;
    ((-SAFE_INTEGER..=SAFE_INTEGER).contains(&number) && exact).then_some(integer)
}

fn bools(data: &InputData, name: &str) -> Result<Vec<bool>, Error> {
    let numbers: Vec<u8> = ints(data, name)?;
    numbers
        .into_iter()
        .map(|number| match number {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(range_error(name, other)),
        })
        .collect()
}

fn doubles(data: &InputData, name: &str) -> Result<Vec<f64>, Error> {
    match data {
        InputData::Numbers(items) => Ok(items.clone()),
        InputData::Floats(items) => Ok(items.iter().map(|&v| f64::from(v)).collect()),
        _ => Err(kind_error(data, name)),
    }
}

/// The scalars as `float`s: a `Float32Array` as it is, numbers rounded to
/// the nearest `float`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "rounding a number to the nearest float is the conversion asked for"
)]
fn floats(data: &InputData, name: &str) -> Result<Vec<f32>, Error> {
    match data {
        InputData::Floats(items) => Ok(items.clone()),
        InputData::Numbers(items) => items
            .iter()
            .map(|&number| {
                let float = number as f32;
                if float.is_infinite() && number.is_finite() {
                    Err(range_error(name, number))
                } else {
                    Ok(float)
                }
            })
            .collect(),
        _ => Err(kind_error(data, name)),
    }
}

/// The scalars as half float bits: raw bits as they are, numbers rounded
/// to the nearest half.
fn halves(data: &InputData, name: &str) -> Result<Vec<u16>, Error> {
    if let InputData::HalfBits(items) = data {
        return Ok(items.clone());
    }
    let floats = floats(data, name)?;
    let mut out = Vec::with_capacity(floats.len());
    for float in floats {
        let bits = half::from_f32(float);
        if half::to_f32(bits).is_infinite() && float.is_finite() {
            return Err(range_error(name, float));
        }
        out.push(bits);
    }
    Ok(out)
}

fn texts<'a>(data: &'a InputData, name: &str) -> Result<&'a [String], Error> {
    match data {
        InputData::Text(items) => Ok(items),
        _ => Err(kind_error(data, name)),
    }
}

/// The first `N` scalars as one tuple; the caller checked the length.
fn tuple<T: Copy + Default, const N: usize>(items: &[T]) -> [T; N] {
    let mut out = [T::default(); N];
    out.copy_from_slice(&items[..N]);
    out
}

/// The scalars as tuples of `N`; the caller checked the length.
fn tuples<T: Copy + Default, const N: usize>(items: &[T]) -> Vec<[T; N]> {
    items.as_chunks::<N>().0.to_vec()
}

/// Every value type name an attribute may declare, as the core's value
/// type registry has them ([`ValueType::ALL`]): each scalar type followed
/// by its array form, role-less types first, then those with a role, the
/// legacy types last. Each is the record
/// `[name, isArray, scalarType, arrayType, role, storage, dimensions, legacy]`:
/// `arrayType` is `null` for `opaque` and `group`, which have no array
/// form; `role` is `null` for a type without one; `storage` names the
/// role-less type whose values it holds (`float3[]` for `color3f[]`);
/// `dimensions` is one value's shape (`[3]`, `[4, 4]`, `[]` for a single
/// component).
///
/// OpenUSD: `Sdf_ValueTypeRegistry` (Python's `Sdf.ValueTypeNames`),
/// `SdfValueTypeName::GetScalarType`, `GetArrayType`, `IsArray`,
/// `GetRole`, `GetType`, `GetDimensions`.
///
/// Spec: AOUSD Core §6.2 (value types), §6.3 (dimensioned types), §6.5
/// (semantic roles), §7.6.4.1.1 (`typeName`).
pub(crate) fn value_types() -> Wire {
    let mut rows = Vec::with_capacity(ValueType::ALL.len() * 2);
    for &ty in ValueType::ALL {
        let array = ty.array_name();
        let storage = ty.storage();
        let dimensions = Wire::List(
            ty.dimensions()
                .iter()
                .map(|&n| Wire::Number(n as f64))
                .collect(),
        );
        let row = |name: &str, is_array: bool, storage: &str| {
            Wire::List(vec![
                Wire::text(name),
                Wire::Bool(is_array),
                Wire::text(ty.name()),
                Wire::text_or_null(array),
                Wire::text_or_null(ty.role().map(ValueRole::name)),
                Wire::text(storage),
                dimensions.clone(),
                Wire::Bool(ty.is_legacy()),
            ])
        };
        rows.push(row(ty.name(), false, storage.name()));
        if let (Some(array), Some(storage)) = (array, storage.array_name()) {
            rows.push(row(array, true, storage));
        }
    }
    Wire::List(rows)
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;

    use layerstack::PropertyType;

    use super::*;

    #[test]
    fn value_types_list_each_scalar_then_its_array() {
        let Wire::List(rows) = value_types() else {
            panic!("a list");
        };
        // 61 scalar types, all but `opaque` and `group` with an array form.
        assert_eq!(rows.len(), 61 + 59);
        let color = |name: &str| {
            rows.iter()
                .find(|row| row.as_list().and_then(|row| row[0].as_text()) == Some(name))
                .cloned()
        };
        assert_eq!(
            color("color3f[]"),
            Some(Wire::List(vec![
                Wire::text("color3f[]"),
                Wire::Bool(true),
                Wire::text("color3f"),
                Wire::text("color3f[]"),
                Wire::text("Color"),
                Wire::text("float3[]"),
                Wire::List(vec![Wire::Number(3.0)]),
                Wire::Bool(false),
            ]))
        );
        assert_eq!(
            color("group"),
            Some(Wire::List(vec![
                Wire::text("group"),
                Wire::Bool(false),
                Wire::text("group"),
                Wire::Null,
                Wire::text("Group"),
                Wire::text("opaque"),
                Wire::List(Vec::new()),
                Wire::Bool(false),
            ]))
        );
        let Some(Wire::List(transform)) = color("Transform") else {
            panic!("the legacy Transform");
        };
        assert_eq!(transform[7], Wire::Bool(true));
        for row in &rows {
            let name = row.as_list().unwrap()[0].as_text().unwrap();
            assert!(
                PropertyType::parse(name).is_ok(),
                "{name} parses as a declared type"
            );
        }
    }

    #[test]
    fn arrays_are_one_buffer_with_their_layout() {
        let tokens = TokenInterner::default();
        let points = Value::TypedArray(TypedArray::Vec3f(Arc::new(vec![
            [1.0, 2.0, 3.0],
            [4.0, 5.0, 6.0],
        ])));
        let wire = encode(&points, Some("point3f[]"), &tokens)
            .unwrap()
            .unwrap();
        let record = wire.as_list().unwrap();
        assert_eq!(
            record[..5],
            [
                Wire::text("point3f[]"),
                Wire::text("a"),
                Wire::text("f32"),
                Wire::Number(3.0),
                Wire::Number(2.0),
            ]
        );
        let Wire::Array(handle) = &record[5] else {
            panic!("{:?}", record[5]);
        };
        let Value::TypedArray(array) = &points else {
            unreachable!()
        };
        assert!(handle.array().shares_storage(array), "the buffer is shared");
        assert_eq!(handle.byte_length(), 24);
    }

    /// A dictionary entry holding a list op, which a crate file stores,
    /// reads as an opaque value named for its kind.
    #[test]
    fn dictionary_list_op_entries_read_as_opaque() {
        let tokens = TokenInterner::default();
        let op = layerstack::ListOp::default().with_prepended(vec![1]);
        let dictionary = Value::dictionary([("a", FieldValue::from(op))]);
        assert_eq!(
            encode(&dictionary, None, &tokens).unwrap().unwrap(),
            Wire::List(vec![
                Wire::text("dictionary"),
                Wire::text("d"),
                Wire::List(vec![Wire::List(vec![
                    Wire::text("a"),
                    Wire::List(vec![Wire::text("intListOp"), Wire::text("x")]),
                ])]),
            ])
        );
    }

    /// A dictionary's `asset[]` entry, a list no buffer holds and with no
    /// declared type beside it, reads under the name its elements give,
    /// and what was read decodes to the list it was: a reference's custom
    /// data holding one names that reference (OpenUSD's
    /// `SdfReference::operator==` compares the custom data). An empty
    /// list, or a mixed one, names no type. AOUSD Core §6.2–§6.3,
    /// §16.2.17.5.
    #[test]
    fn a_text_list_without_a_declared_type_is_named_by_its_elements() {
        let tokens = TokenInterner::default();
        let record = |type_name: &str, items: &[&str]| {
            Wire::List(vec![
                Wire::text(type_name),
                Wire::text("a"),
                Wire::text("string"),
                Wire::Number(1.0),
                Wire::Number(items.len() as f64),
                Wire::List(items.iter().map(|item| Wire::text(*item)).collect()),
            ])
        };
        let assets = Value::Array(vec![
            Value::Asset(Arc::from("./a.usda")),
            Value::Asset(Arc::from("./b.usda")),
        ]);
        assert_eq!(
            encode(&assets, None, &tokens).unwrap().unwrap(),
            record("asset[]", &["./a.usda", "./b.usda"])
        );
        assert_eq!(
            decode(
                &input(
                    "asset[]",
                    InputData::Text(vec!["./a.usda".into(), "./b.usda".into()])
                ),
                &tokens
            )
            .unwrap(),
            assets,
            "sent back as read, it is the list it was"
        );
        let expressions = Value::Array(vec![Value::PathExpression(Arc::from("//Rock"))]);
        assert_eq!(
            encode(&expressions, None, &tokens).unwrap().unwrap(),
            record("pathExpression[]", &["//Rock"])
        );
        // A declared type names it, whatever the elements.
        assert_eq!(
            encode(&assets, Some("asset[]"), &tokens).unwrap().unwrap(),
            record("asset[]", &["./a.usda", "./b.usda"])
        );
        let mixed = Value::Array(vec![
            Value::Asset(Arc::from("./a.usda")),
            Value::String(Arc::from("a")),
        ]);
        assert_eq!(
            encode(&mixed, None, &tokens).unwrap().unwrap(),
            record("list", &["./a.usda", "a"])
        );
        assert_eq!(
            encode(&Value::Array(vec![]), None, &tokens)
                .unwrap()
                .unwrap(),
            record("list", &[])
        );
    }

    #[test]
    fn scalars_keep_64_bit_integers_exact() {
        let tokens = TokenInterner::default();
        let big = Value::Int64(i64::MAX);
        assert_eq!(
            encode(&big, None, &tokens).unwrap().unwrap(),
            Wire::List(vec![
                Wire::text("int64"),
                Wire::text("s"),
                Wire::Int64(i64::MAX)
            ])
        );
        assert_eq!(encode(&Value::Blocked, None, &tokens).unwrap(), None);
        let quat = encode(&Value::Quatf([0.0, 0.0, 0.0, 1.0]), None, &tokens)
            .unwrap()
            .unwrap();
        assert_eq!(quat.as_list().unwrap()[1].as_text(), Some("t"));
    }

    fn input(type_name: &str, data: InputData) -> ValueInput {
        ValueInput {
            type_name: type_name.into(),
            data,
        }
    }

    fn code(type_name: &str, data: InputData) -> &'static str {
        let tokens = TokenInterner::default();
        decode(&input(type_name, data), &tokens).unwrap_err().code
    }

    #[test]
    fn values_read_decode_back_to_themselves() {
        let tokens = TokenInterner::default();
        let round = |type_name: &str, value: Value| {
            let wire = encode(&value, Some(type_name), &tokens).unwrap().unwrap();
            let items = wire.as_list().unwrap();
            let data = match (&items[1], items.get(2), items.get(5)) {
                (Wire::Text(tag), Some(Wire::List(numbers)), _) if tag == "t" => {
                    InputData::Numbers(
                        numbers
                            .iter()
                            .map(|n| match n {
                                Wire::Number(n) => *n,
                                other => panic!("{other:?}"),
                            })
                            .collect(),
                    )
                }
                (_, _, Some(Wire::Array(handle))) => {
                    crate::array::input_data(handle.array()).unwrap()
                }
                (_, _, Some(Wire::List(items))) => {
                    InputData::Text(items.iter().map(|t| t.as_text().unwrap().into()).collect())
                }
                (_, Some(Wire::Number(n)), _) => InputData::Numbers(vec![*n]),
                (_, Some(Wire::Int64(n)), _) => InputData::Int64(vec![*n]),
                (_, Some(Wire::UInt64(n)), _) => InputData::UInt64(vec![*n]),
                (_, Some(Wire::Bool(b)), _) => InputData::Numbers(vec![f64::from(u8::from(*b))]),
                (_, Some(Wire::Text(t)), _) => InputData::Text(vec![t.clone()]),
                other => panic!("{other:?}"),
            };
            assert_eq!(
                decode(&input(type_name, data), &tokens).unwrap(),
                value,
                "{type_name}"
            );
        };
        round("bool", Value::Bool(true));
        round("int", Value::Int(-7));
        round("uint64", Value::UInt64(u64::MAX));
        round("int64", Value::Int64(i64::MIN));
        round("half", Value::Half(half::from_f32(0.5)));
        round("float", Value::Float(0.1));
        round("token", Value::Token(tokens.intern("render")));
        round("asset", Value::Asset(Arc::from("./a.usda")));
        round("color3f", Value::Vec3f([0.25, 0.5, 1.0]));
        round(
            "half2",
            Value::Vec2h([half::from_f32(1.0), half::from_f32(2.0)]),
        );
        round("matrix2d", Value::Matrix2d(Box::new([1.0, 2.0, 3.0, 4.0])));
        round("quatf", Value::Quatf([0.0, 0.0, 0.0, 1.0]));
        round(
            "point3f[]",
            Value::TypedArray(TypedArray::Vec3f(Arc::new(vec![
                [0.1, 0.2, 0.3],
                [1.0, 2.0, 3.0],
            ]))),
        );
        round(
            "half[]",
            Value::TypedArray(TypedArray::Half(Arc::new(vec![half::from_f32(0.1)]))),
        );
        round(
            "int64[]",
            Value::TypedArray(TypedArray::Int64(Arc::new(vec![i64::MAX, -1]))),
        );
        round(
            "token[]",
            Value::TypedArray(TypedArray::Token(Arc::from(vec![
                tokens.intern("a"),
                tokens.intern("b"),
            ]))),
        );
        round(
            "string[]",
            Value::TypedArray(TypedArray::String(Arc::new(
                ["x", "y"].into_iter().collect::<StringArray>(),
            ))),
        );
    }

    #[test]
    fn numbers_convert_to_any_numeric_type_exactly() {
        let tokens = TokenInterner::default();
        let decoded =
            |type_name: &str, data: InputData| decode(&input(type_name, data), &tokens).unwrap();
        assert_eq!(
            decoded("int64", InputData::Numbers(vec![9_007_199_254_740_991.0])),
            Value::Int64(9_007_199_254_740_991)
        );
        assert_eq!(
            decoded("uchar", InputData::Int64(vec![255])),
            Value::UChar(255)
        );
        assert_eq!(
            decoded("double[]", InputData::Floats(vec![0.5, 1.5])),
            Value::TypedArray(TypedArray::Double(Arc::new(vec![0.5, 1.5])))
        );
        assert_eq!(
            decoded("asset[]", InputData::Text(vec!["./a.usda".into()])),
            Value::Array(vec![Value::Asset(Arc::from("./a.usda"))])
        );
        assert_eq!(
            decoded("timecode", InputData::Numbers(vec![24.0])),
            Value::TimeCode(24.0)
        );
    }

    #[test]
    fn bad_values_fail_with_precise_codes() {
        assert_eq!(
            code("float9", InputData::Numbers(vec![1.0])),
            "value.unknown_type"
        );
        assert_eq!(
            code("opaque", InputData::Numbers(vec![])),
            "value.unsupported"
        );
        assert_eq!(
            code("double3", InputData::Numbers(vec![1.0, 2.0])),
            "value.shape"
        );
        assert_eq!(
            code("double3[]", InputData::Numbers(vec![1.0; 4])),
            "value.shape"
        );
        assert_eq!(code("int", InputData::Numbers(vec![1.5])), "value.range");
        assert_eq!(code("uint", InputData::Numbers(vec![-1.0])), "value.range");
        assert_eq!(code("int", InputData::Int64(vec![i64::MAX])), "value.range");
        assert_eq!(
            code("int64", InputData::Numbers(vec![9_007_199_254_740_993.0])),
            "value.range",
            "past 2^53 a number is not exact: send a bigint"
        );
        assert_eq!(code("bool", InputData::Numbers(vec![2.0])), "value.range");
        assert_eq!(
            code("float", InputData::Numbers(vec![1e300])),
            "value.range"
        );
        assert_eq!(code("half", InputData::Numbers(vec![1e6])), "value.range");
        assert_eq!(
            code("float", InputData::Text(vec!["1".into()])),
            "value.kind"
        );
        assert_eq!(code("token", InputData::Numbers(vec![1.0])), "value.kind");
        assert_eq!(code("double", InputData::Int64(vec![1])), "value.kind");
        assert_eq!(code("float", InputData::HalfBits(vec![1])), "value.kind");
    }

    #[test]
    fn a_shared_array_is_kept_or_converted_by_its_type() {
        let tokens = TokenInterner::default();
        let points = TypedArray::Vec3f(Arc::new(vec![[0.5, 1.0, 2.0]]));
        let decoded = |type_name: &str| {
            decode(
                &input(type_name, InputData::Shared(points.clone())),
                &tokens,
            )
        };
        let Value::TypedArray(shared) = decoded("color3f[]").unwrap() else {
            panic!("an array");
        };
        assert!(shared.shares_storage(&points), "same storage: no copy");
        assert_eq!(
            decoded("double3[]").unwrap(),
            Value::TypedArray(TypedArray::Vec3d(Arc::new(vec![[0.5, 1.0, 2.0]])))
        );
        assert_eq!(decoded("float3").unwrap_err().code, "value.shape");
        assert_eq!(decoded("float2[]").unwrap_err().code, "value.shape");
        assert_eq!(decoded("token[]").unwrap_err().code, "value.kind");
    }

    #[test]
    fn dictionaries_read_their_entries_from_earlier_slots() {
        let tokens = TokenInterner::default();
        let entry = |key: &str, slot: u32| DictionaryEntry {
            key: key.into(),
            slot,
        };
        let slots = vec![
            input("string", InputData::Text(vec!["moss".into()])),
            input("double3", InputData::Numbers(vec![1.0, 2.0, 3.0])),
            input("dictionary", InputData::Dictionary(vec![entry("size", 1)])),
            input(
                "dictionary",
                InputData::Dictionary(vec![entry("name", 0), entry("inner", 2)]),
            ),
        ];
        assert_eq!(
            decode_slot(&slots, 3, &tokens).unwrap(),
            Value::Dictionary(vec![
                (
                    Arc::from("inner"),
                    Value::Dictionary(vec![(
                        Arc::from("size"),
                        Value::Vec3d([1.0, 2.0, 3.0]).into()
                    )])
                    .into()
                ),
                (Arc::from("name"), Value::String(Arc::from("moss")).into()),
            ]),
            "ordered by key"
        );
        assert_eq!(
            decode_slot(&slots, 0, &tokens).unwrap(),
            Value::String(Arc::from("moss"))
        );
        let code = |slots: &[ValueInput]| {
            decode_slot(slots, u32::try_from(slots.len() - 1).unwrap(), &tokens).unwrap_err()
        };
        let twice = [
            slots[0].clone(),
            input(
                "dictionary",
                InputData::Dictionary(vec![entry("a", 0), entry("a", 0)]),
            ),
        ];
        assert_eq!(code(&twice).code, "value.shape");
        let cycle = [input(
            "dictionary",
            InputData::Dictionary(vec![entry("self", 0)]),
        )];
        assert_eq!(
            code(&cycle).code,
            "value.shape",
            "a slot naming itself nests forever"
        );
        let bad = [
            input("int", InputData::Numbers(vec![1.5])),
            input("dictionary", InputData::Dictionary(vec![entry("count", 0)])),
        ];
        let error = code(&bad);
        assert_eq!(error.code, "value.range");
        assert!(error.message.contains("`count`"), "{}", error.message);
        let numbers = [input("dictionary", InputData::Numbers(vec![1.0]))];
        assert_eq!(code(&numbers).code, "value.kind");
        let entries = [
            slots[0].clone(),
            input("double", InputData::Dictionary(vec![entry("a", 0)])),
        ];
        assert_eq!(code(&entries).code, "value.kind");
        assert_eq!(
            decode_slot(&slots, 9, &tokens).unwrap_err().code,
            "argument.invalid"
        );
    }
}

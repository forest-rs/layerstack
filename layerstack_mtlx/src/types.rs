// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `MaterialX` data types, USD type mappings, literal parsing, and USD
//! identifier sanitization.
//!
//! Reference: `MaterialX` Specification v1.39 (Data Types) and OpenUSD
//! `usdMtlx` (`pxr/usd/usdMtlx/utils.cpp`, `UsdMtlxGetUsdType`).

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::str::FromStr;

use layerstack::{PropertyType, TokenInterner, Value};

use crate::error::{MtlxError, MtlxErrorKind};

/// A `MaterialX` data type name, mapped to its USD [`PropertyType`] and
/// [`Value`] representation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MtlxType {
    /// `boolean` (`bool`).
    Boolean,
    /// `integer` (`int`).
    Integer,
    /// `float` (`float`).
    Float,
    /// `color3` (`color3f`).
    Color3,
    /// `color4` (`color4f`).
    Color4,
    /// `vector2` (`float2`).
    Vector2,
    /// `vector3` (`float3`).
    Vector3,
    /// `vector4` (`float4`).
    Vector4,
    /// `matrix33` (`matrix3d`).
    Matrix33,
    /// `matrix44` (`matrix4d`).
    Matrix44,
    /// `string` (`string`).
    String,
    /// `filename` (`asset`).
    Filename,
    /// `booleanarray` (`bool[]`).
    BooleanArray,
    /// `integerarray` (`int[]`).
    IntegerArray,
    /// `floatarray` (`float[]`).
    FloatArray,
    /// `color3array` (`color3f[]`).
    Color3Array,
    /// `color4array` (`color4f[]`).
    Color4Array,
    /// `vector2array` (`float2[]`).
    Vector2Array,
    /// `vector3array` (`float3[]`).
    Vector3Array,
    /// `vector4array` (`float4[]`).
    Vector4Array,
    /// `stringarray` (`string[]`).
    StringArray,
    /// `surfaceshader` (`token`).
    SurfaceShader,
    /// `displacementshader` (`token`).
    DisplacementShader,
    /// `volumeshader` (`token`).
    VolumeShader,
    /// `lightshader` (`token`).
    LightShader,
    /// `material` (`token`).
    Material,
    /// `BSDF` (`token`).
    Bsdf,
    /// `EDF` (`token`).
    Edf,
    /// `VDF` (`token`).
    Vdf,
    /// `multioutput` (no single USD scalar type; outputs are typed individually).
    MultiOutput,
    /// A custom or library-defined type not in the standard table.
    Custom(String),
}

impl MtlxType {
    /// Parses a `MaterialX` `type` attribute string.
    #[must_use]
    pub fn parse(name: &str) -> Self {
        match name.trim() {
            "boolean" => Self::Boolean,
            "integer" => Self::Integer,
            "float" => Self::Float,
            "color3" => Self::Color3,
            "color4" => Self::Color4,
            "vector2" => Self::Vector2,
            "vector3" => Self::Vector3,
            "vector4" => Self::Vector4,
            "matrix33" => Self::Matrix33,
            "matrix44" => Self::Matrix44,
            "string" => Self::String,
            "filename" => Self::Filename,
            "booleanarray" => Self::BooleanArray,
            "integerarray" => Self::IntegerArray,
            "floatarray" => Self::FloatArray,
            "color3array" => Self::Color3Array,
            "color4array" => Self::Color4Array,
            "vector2array" => Self::Vector2Array,
            "vector3array" => Self::Vector3Array,
            "vector4array" => Self::Vector4Array,
            "stringarray" => Self::StringArray,
            "surfaceshader" => Self::SurfaceShader,
            "displacementshader" => Self::DisplacementShader,
            "volumeshader" => Self::VolumeShader,
            "lightshader" => Self::LightShader,
            "material" => Self::Material,
            "BSDF" => Self::Bsdf,
            "EDF" => Self::Edf,
            "VDF" => Self::Vdf,
            "multioutput" => Self::MultiOutput,
            other => Self::Custom(other.to_string()),
        }
    }

    /// Returns the canonical `MaterialX` type name.
    #[must_use]
    pub fn mtlx_name(&self) -> &str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Float => "float",
            Self::Color3 => "color3",
            Self::Color4 => "color4",
            Self::Vector2 => "vector2",
            Self::Vector3 => "vector3",
            Self::Vector4 => "vector4",
            Self::Matrix33 => "matrix33",
            Self::Matrix44 => "matrix44",
            Self::String => "string",
            Self::Filename => "filename",
            Self::BooleanArray => "booleanarray",
            Self::IntegerArray => "integerarray",
            Self::FloatArray => "floatarray",
            Self::Color3Array => "color3array",
            Self::Color4Array => "color4array",
            Self::Vector2Array => "vector2array",
            Self::Vector3Array => "vector3array",
            Self::Vector4Array => "vector4array",
            Self::StringArray => "stringarray",
            Self::SurfaceShader => "surfaceshader",
            Self::DisplacementShader => "displacementshader",
            Self::VolumeShader => "volumeshader",
            Self::LightShader => "lightshader",
            Self::Material => "material",
            Self::Bsdf => "BSDF",
            Self::Edf => "EDF",
            Self::Vdf => "VDF",
            Self::MultiOutput => "multioutput",
            Self::Custom(name) => name.as_str(),
        }
    }

    /// Returns whether this type represents a shader/closure/material port
    /// rather than a literal numeric or string value.
    #[must_use]
    pub const fn is_shader_or_closure(&self) -> bool {
        matches!(
            self,
            Self::SurfaceShader
                | Self::DisplacementShader
                | Self::VolumeShader
                | Self::LightShader
                | Self::Material
                | Self::Bsdf
                | Self::Edf
                | Self::Vdf
        )
    }

    /// Returns whether this type is a color or asset type that can carry
    /// `colorSpace` metadata in USD.
    #[must_use]
    pub const fn supports_color_space(&self) -> bool {
        matches!(
            self,
            Self::Color3 | Self::Color4 | Self::Color3Array | Self::Color4Array | Self::Filename
        )
    }

    /// Maps this `MaterialX` type to its OpenUSD `usdMtlx` type spelling
    /// (`pxr/usd/usdMtlx/utils.cpp`, `UsdMtlxGetUsdType`).
    #[must_use]
    pub fn usd_type_name(&self) -> Option<&'static str> {
        Some(match self {
            Self::Boolean => "bool",
            Self::Integer => "int",
            Self::Float => "float",
            Self::Color3 => "color3f",
            Self::Color4 => "color4f",
            Self::Vector2 => "float2",
            Self::Vector3 => "float3",
            Self::Vector4 => "float4",
            Self::Matrix33 => "matrix3d",
            Self::Matrix44 => "matrix4d",
            Self::String => "string",
            Self::Filename => "asset",
            Self::BooleanArray => "bool[]",
            Self::IntegerArray => "int[]",
            Self::FloatArray => "float[]",
            Self::Color3Array => "color3f[]",
            Self::Color4Array => "color4f[]",
            Self::Vector2Array => "float2[]",
            Self::Vector3Array => "float3[]",
            Self::Vector4Array => "float4[]",
            Self::StringArray => "string[]",
            Self::SurfaceShader
            | Self::DisplacementShader
            | Self::VolumeShader
            | Self::LightShader
            | Self::Material
            | Self::Bsdf
            | Self::Edf
            | Self::Vdf => "token",
            Self::MultiOutput | Self::Custom(_) => return None,
        })
    }

    /// Returns the corresponding USD [`PropertyType`], or `None` for
    /// `multioutput` and unknown custom types.
    #[must_use]
    pub fn usd_property_type(&self) -> Option<PropertyType> {
        let name = self.usd_type_name()?;
        PropertyType::parse(name).ok()
    }
}

/// Joins an optional `MaterialX` `fileprefix` with a `filename` literal.
///
/// Follows `MaterialX` 1.39 §File Prefixes: if `value` is empty, returns empty;
/// if `file_prefix` is non-empty and `value` is not already absolute, prepends
/// `file_prefix` (inserting `/` only when needed is avoided if `file_prefix`
/// already ends with `/` or `\` — `MaterialX` performs direct concatenation,
/// and we insert `/` only when neither side has a separator and `file_prefix`
/// does not end with a separator? Wait: `MaterialX` spec says `fileprefix` is
/// directly prepended, e.g. `textures/` + `wood.png` -> `textures/wood.png`,
/// while directory-like prefixes without a trailing slash like `textures` +
/// `wood.png` in OpenUSD `usdMtlx` use `FilePath::operator/` when non-empty).
#[must_use]
pub fn apply_file_prefix(prefix: Option<&str>, filename: &str) -> String {
    if filename.is_empty() {
        return String::new();
    }
    let Some(prefix) = prefix.filter(|p| !p.is_empty()) else {
        return filename.to_string();
    };
    if filename.starts_with('/') || filename.starts_with('\\') {
        return filename.to_string();
    }
    // Check Windows drive-letter prefix like `C:/...` or `C:\...`.
    let bytes = filename.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        return filename.to_string();
    }
    if prefix.ends_with('/') || prefix.ends_with('\\') {
        format!("{prefix}{filename}")
    } else {
        format!("{prefix}/{filename}")
    }
}

/// Parses a `MaterialX` literal attribute string into a [`layerstack::Value`].
///
/// Array lengths are bounded by `max_array_len` before allocation to prevent
/// adversarial inputs from causing excessive memory use.
///
/// # Errors
///
/// Returns [`MtlxErrorKind::InvalidValue`] if the literal cannot be parsed as
/// `ty`, [`MtlxErrorKind::LimitExceeded`] if an array exceeds `max_array_len`,
/// or [`MtlxErrorKind::UnknownType`] if `ty` cannot hold a literal value.
pub fn parse_mtlx_value(
    ty: &MtlxType,
    literal: &str,
    file_prefix: Option<&str>,
    max_array_len: usize,
    tokens: &TokenInterner,
) -> Result<Value, MtlxError> {
    match ty {
        MtlxType::Boolean => Ok(Value::Bool(parse_bool(literal)?)),
        MtlxType::Integer => Ok(Value::Int(parse_scalar::<i32>(literal, "integer")?)),
        MtlxType::Float => Ok(Value::Float(parse_finite_f32(literal)?)),
        MtlxType::Color3 | MtlxType::Vector3 => {
            let v = parse_fixed_f32::<3>(literal, ty.mtlx_name())?;
            Ok(Value::Vec3f(v))
        }
        MtlxType::Color4 | MtlxType::Vector4 => {
            let v = parse_fixed_f32::<4>(literal, ty.mtlx_name())?;
            Ok(Value::Vec4f(v))
        }
        MtlxType::Vector2 => {
            let v = parse_fixed_f32::<2>(literal, ty.mtlx_name())?;
            Ok(Value::Vec2f(v))
        }
        MtlxType::Matrix33 => {
            let m = parse_fixed_f64::<9>(literal, "matrix33")?;
            Ok(Value::Matrix3d(Box::new(m)))
        }
        MtlxType::Matrix44 => {
            let m = parse_fixed_f64::<16>(literal, "matrix44")?;
            Ok(Value::Matrix4d(Box::new(m)))
        }
        MtlxType::String => Ok(Value::String(Arc::from(literal))),
        MtlxType::Filename => {
            let resolved = apply_file_prefix(file_prefix, literal);
            Ok(Value::Asset(Arc::from(resolved)))
        }
        MtlxType::BooleanArray => {
            let items = parse_comma_list(literal, max_array_len, parse_bool)?;
            let values = items.into_iter().map(Value::Bool).collect();
            Ok(Value::array_with_element(values, Some(&Value::Bool(false))))
        }
        MtlxType::IntegerArray => {
            let items =
                parse_comma_list(literal, max_array_len, |s| parse_scalar::<i32>(s, "int"))?;
            let values = items.into_iter().map(Value::Int).collect();
            Ok(Value::array_with_element(values, Some(&Value::Int(0))))
        }
        MtlxType::FloatArray => {
            let items = parse_comma_list(literal, max_array_len, parse_finite_f32)?;
            let values = items.into_iter().map(Value::Float).collect();
            Ok(Value::array_with_element(values, Some(&Value::Float(0.0))))
        }
        MtlxType::Vector2Array => {
            let flat =
                parse_comma_list(literal, max_array_len.saturating_mul(2), parse_finite_f32)?;
            let values = pack_vec2_array(&flat)?;
            Ok(Value::array_with_element(
                values,
                Some(&Value::Vec2f([0.0; 2])),
            ))
        }
        MtlxType::Color3Array | MtlxType::Vector3Array => {
            let flat =
                parse_comma_list(literal, max_array_len.saturating_mul(3), parse_finite_f32)?;
            let values = pack_vec3_array(&flat, ty.mtlx_name())?;
            Ok(Value::array_with_element(
                values,
                Some(&Value::Vec3f([0.0; 3])),
            ))
        }
        MtlxType::Color4Array | MtlxType::Vector4Array => {
            let flat =
                parse_comma_list(literal, max_array_len.saturating_mul(4), parse_finite_f32)?;
            let values = pack_vec4_array(&flat, ty.mtlx_name())?;
            Ok(Value::array_with_element(
                values,
                Some(&Value::Vec4f([0.0; 4])),
            ))
        }
        MtlxType::StringArray => {
            let items = parse_string_array(literal, max_array_len)?;
            let values = items
                .into_iter()
                .map(|s| Value::String(Arc::from(s)))
                .collect();
            Ok(Value::array_with_element(
                values,
                Some(&Value::String(Arc::from(""))),
            ))
        }
        MtlxType::SurfaceShader
        | MtlxType::DisplacementShader
        | MtlxType::VolumeShader
        | MtlxType::LightShader
        | MtlxType::Material
        | MtlxType::Bsdf
        | MtlxType::Edf
        | MtlxType::Vdf => {
            let trimmed = literal.trim();
            if trimmed.is_empty() {
                Ok(Value::Token(tokens.intern("")))
            } else {
                Ok(Value::Token(tokens.intern(trimmed)))
            }
        }
        MtlxType::MultiOutput | MtlxType::Custom(_) => Err(MtlxError::new(
            MtlxErrorKind::UnknownType,
            format!(
                "cannot parse literal for MaterialX type `{}`",
                ty.mtlx_name()
            ),
        )),
    }
}

fn parse_bool(text: &str) -> Result<bool, MtlxError> {
    match text.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("invalid MaterialX boolean literal `{other}`"),
        )),
    }
}

fn parse_scalar<T: FromStr>(text: &str, type_label: &str) -> Result<T, MtlxError> {
    let trimmed = text.trim();
    trimmed.parse::<T>().map_err(|_| {
        MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("invalid MaterialX {type_label} literal `{trimmed}`"),
        )
    })
}

fn parse_finite_f32(text: &str) -> Result<f32, MtlxError> {
    let value: f32 = parse_scalar(text, "float")?;
    if !value.is_finite() {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("non-finite MaterialX float literal `{}`", text.trim()),
        ));
    }
    Ok(value)
}

fn parse_finite_f64(text: &str) -> Result<f64, MtlxError> {
    let value: f64 = parse_scalar(text, "double")?;
    if !value.is_finite() {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("non-finite MaterialX matrix component `{}`", text.trim()),
        ));
    }
    Ok(value)
}

fn parse_fixed_f32<const N: usize>(text: &str, label: &str) -> Result<[f32; N], MtlxError> {
    let mut out = [0.0_f32; N];
    let mut count = 0_usize;
    for part in text.split(',') {
        if count >= N {
            return Err(MtlxError::new(
                MtlxErrorKind::InvalidValue,
                format!("expected {N} components for {label}, got more"),
            ));
        }
        out[count] = parse_finite_f32(part)?;
        count += 1;
    }
    if count != N {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("expected {N} components for {label}, got {count}"),
        ));
    }
    Ok(out)
}

fn parse_fixed_f64<const N: usize>(text: &str, label: &str) -> Result<[f64; N], MtlxError> {
    let mut out = [0.0_f64; N];
    let mut count = 0_usize;
    for part in text.split(',') {
        if count >= N {
            return Err(MtlxError::new(
                MtlxErrorKind::InvalidValue,
                format!("expected {N} components for {label}, got more"),
            ));
        }
        out[count] = parse_finite_f64(part)?;
        count += 1;
    }
    if count != N {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("expected {N} components for {label}, got {count}"),
        ));
    }
    Ok(out)
}

fn parse_comma_list<T>(
    text: &str,
    max_len: usize,
    parse_item: impl Fn(&str) -> Result<T, MtlxError>,
) -> Result<Vec<T>, MtlxError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for part in trimmed.split(',') {
        if out.len() >= max_len {
            return Err(MtlxError::new(
                MtlxErrorKind::LimitExceeded,
                format!("array literal exceeds limit of {max_len} elements"),
            ));
        }
        out.push(parse_item(part)?);
    }
    Ok(out)
}

fn pack_vec2_array(flat: &[f32]) -> Result<Vec<Value>, MtlxError> {
    let (chunks, remainder) = flat.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("vector2array length {} is not a multiple of 2", flat.len()),
        ));
    }
    Ok(chunks.iter().map(|&c| Value::Vec2f(c)).collect())
}

fn pack_vec3_array(flat: &[f32], label: &str) -> Result<Vec<Value>, MtlxError> {
    let (chunks, remainder) = flat.as_chunks::<3>();
    if !remainder.is_empty() {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("{label} length {} is not a multiple of 3", flat.len()),
        ));
    }
    Ok(chunks.iter().map(|&c| Value::Vec3f(c)).collect())
}

fn pack_vec4_array(flat: &[f32], label: &str) -> Result<Vec<Value>, MtlxError> {
    let (chunks, remainder) = flat.as_chunks::<4>();
    if !remainder.is_empty() {
        return Err(MtlxError::new(
            MtlxErrorKind::InvalidValue,
            format!("{label} length {} is not a multiple of 4", flat.len()),
        ));
    }
    Ok(chunks.iter().map(|&c| Value::Vec4f(c)).collect())
}

/// Parses a `MaterialX` `stringarray` (comma-separated strings, honoring
/// `, ` trimming and `\,` escaped commas per `MaterialX` 1.39 §Arrays).
fn parse_string_array(text: &str, max_len: usize) -> Result<Vec<String>, MtlxError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&',') {
            chars.next();
            current.push(',');
        } else if ch == ',' {
            if out.len() >= max_len {
                return Err(MtlxError::new(
                    MtlxErrorKind::LimitExceeded,
                    format!("stringarray literal exceeds limit of {max_len} elements"),
                ));
            }
            out.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    if out.len() >= max_len {
        return Err(MtlxError::new(
            MtlxErrorKind::LimitExceeded,
            format!("stringarray literal exceeds limit of {max_len} elements"),
        ));
    }
    out.push(current.trim().to_string());
    Ok(out)
}

/// Converts a `MaterialX` element name into a valid USD prim identifier
/// (AOUSD Core §7.3.3, OpenUSD `TfMakeValidIdentifier`).
///
/// Valid USD identifiers are returned unchanged. Leading digits are prefixed
/// with `_`, non-alphanumeric characters are replaced with `_`, and an empty
/// string becomes `_`.
#[must_use]
pub fn sanitize_usd_identifier(name: &str) -> String {
    if layerstack::ident::is_identifier(name) {
        return name.to_string();
    }
    if name.is_empty() {
        return String::from("_");
    }
    let mut out = String::with_capacity(name.len() + 1);
    for (i, ch) in name.chars().enumerate() {
        if i == 0 && ch.is_ascii_digit() {
            out.push('_');
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || !layerstack::ident::is_identifier(&out) {
        out.insert(0, '_');
    }
    out
}

/// Validates or sanitizes a `MaterialX` property (port) name, preserving
/// namespaced segments (`a:b`) when every segment is a valid USD identifier.
#[must_use]
pub fn sanitize_usd_property_name(name: &str) -> String {
    if !name.is_empty() && name.split(':').all(layerstack::ident::is_identifier) {
        return name.to_string();
    }
    let mut out = String::with_capacity(name.len());
    for (idx, seg) in name.split(':').enumerate() {
        if idx > 0 {
            out.push(':');
        }
        out.push_str(&sanitize_usd_identifier(seg));
    }
    out
}

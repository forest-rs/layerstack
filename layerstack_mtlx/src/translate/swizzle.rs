// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Channel swizzle lowering (`channels="..."`) and `defaultgeomprop` shader
//! node synthesis (`UV0`, `Nworld`, `Pworld`, `Tworld`, `Bworld`, and custom
//! geometry properties).
//!
//! Reference: `MaterialX` Specification v1.39 (§Channels, §Geometry Properties)
//! and OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp`.

use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec,
};

use layerstack::{
    Layer, ListOp, PathId, PathInterner, PrimSpec, PropertyPath, PropertySpec, PropertyType,
    TargetPath, TokenInterner, Value,
};

use crate::types::{MtlxType, sanitize_usd_identifier};

/// Synthesizes an intermediate `Shader` prim under `container` that applies
/// the `MaterialX` `channels` swizzle from `src_target` (`src_type`) to
/// `dst_type`, returning the synthesized shader's `outputs:out` [`TargetPath`].
///
/// Matches OpenUSD 26.11 `usdMtlx` conventions:
/// - Single-component extraction (`"r"`/`"x"`/`"0"` → index `0`, `"g"`/`"y"`/`"1"` → `1`,
///   `"b"`/`"z"`/`"2"` → `2`, `"a"`/`"w"`/`"3"` → `3`) from a vector/color into
///   `float` lowers to `ND_extract_<src_type>` with `int inputs:index`.
/// - Uniform scalar broadcast (`"xx"`, `"xxx"`, `"rrr"`, `"xxxx"`, `"rrrr"`)
///   from `float` lowers to `ND_convert_float_<dst_type>`.
/// - Any other valid swizzle lowers to `ND_swizzle_<src_type>_<dst_type>` with
///   `string inputs:channels = "<channels>"`.
#[must_use]
pub(super) fn synthesize_channel_swizzle(
    layer: &mut Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
    container: PathId,
    node_name: &str,
    src_target: TargetPath,
    src_type: &MtlxType,
    dst_type: &MtlxType,
    channels: &str,
) -> TargetPath {
    let ident = sanitize_usd_identifier(node_name);
    let synth_path = paths.intern_child(container, tokens.intern(&ident));

    let src_usd_ty = src_type
        .usd_property_type()
        .unwrap_or_else(|| PropertyType::parse("color3f").expect("color3f type"));
    let dst_usd_ty = dst_type
        .usd_property_type()
        .unwrap_or_else(|| PropertyType::parse("float").expect("float type"));

    let mut spec = PrimSpec::def().with_type_name(tokens.intern("Shader"));
    let in_prop =
        PropertySpec::typed_attribute(src_usd_ty).with_targets(ListOp::prepended(vec![src_target]));
    spec.set_property(tokens.intern("inputs:in"), in_prop);

    let info_id = if let Some(index) = single_channel_index(channels)
        && matches!(dst_type, MtlxType::Float)
        && is_vector_or_color(src_type)
    {
        let idx_prop = PropertySpec::typed_attribute(PropertyType::parse("int").expect("int type"))
            .with_default(Value::Int(index));
        spec.set_property(tokens.intern("inputs:index"), idx_prop);
        format!("ND_extract_{}", src_type.mtlx_name())
    } else if matches!(src_type, MtlxType::Float)
        && is_uniform_broadcast(channels)
        && is_vector_or_color(dst_type)
    {
        format!("ND_convert_float_{}", dst_type.mtlx_name())
    } else {
        let ch_prop =
            PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                .with_default(Value::String(Arc::from(channels)));
        spec.set_property(tokens.intern("inputs:channels"), ch_prop);
        format!(
            "ND_swizzle_{}_{}",
            src_type.mtlx_name(),
            dst_type.mtlx_name()
        )
    };

    let id_prop = PropertySpec::typed_attribute(PropertyType::parse("token").expect("token type"))
        .uniform()
        .with_default(Value::Token(tokens.intern(&info_id)));
    spec.set_property(tokens.intern("info:id"), id_prop);

    let out_tok = tokens.intern("outputs:out");
    spec.set_property(out_tok, PropertySpec::typed_attribute(dst_usd_ty));

    layer.define_prim(synth_path, spec, paths);
    TargetPath::Property(PropertyPath::new(synth_path, out_tok))
}

fn single_channel_index(channels: &str) -> Option<i32> {
    match channels {
        "r" | "x" | "0" => Some(0),
        "g" | "y" | "1" => Some(1),
        "b" | "z" | "2" => Some(2),
        "a" | "w" | "3" => Some(3),
        _ => None,
    }
}

fn is_uniform_broadcast(channels: &str) -> bool {
    matches!(channels, "xx" | "rr" | "xxx" | "rrr" | "xxxx" | "rrrr")
}

fn is_vector_or_color(ty: &MtlxType) -> bool {
    matches!(
        ty,
        MtlxType::Vector2
            | MtlxType::Vector3
            | MtlxType::Vector4
            | MtlxType::Color3
            | MtlxType::Color4
    )
}

/// Synthesizes (or reuses by deterministic child name) a geometry-property
/// provider shader node under `container` for a `<nodedef>` input's
/// `defaultgeomprop` attribute (such as `UV0`, `Nworld`, `Pworld`, `Tworld`,
/// `Bworld`, or a custom primvar name).
///
/// Returns the provider shader's `outputs:out` [`TargetPath`].
#[must_use]
pub(super) fn synthesize_default_geomprop(
    layer: &mut Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
    container: PathId,
    geomprop: &str,
    port_type: &MtlxType,
) -> TargetPath {
    let prim_name = sanitize_usd_identifier(&format!("geomprop_{geomprop}"));
    let synth_path = paths.intern_child(container, tokens.intern(&prim_name));
    let out_tok = tokens.intern("outputs:out");

    // Reuse if already synthesized in this container.
    if layer.prim(synth_path).is_some() {
        return TargetPath::Property(PropertyPath::new(synth_path, out_tok));
    }

    let mut spec = PrimSpec::def().with_type_name(tokens.intern("Shader"));
    let (info_id, out_ty) = match geomprop {
        "UV0" | "UV1" | "UV2" | "UV3" => {
            let idx = i32::from(geomprop.as_bytes()[2] - b'0');
            let idx_prop =
                PropertySpec::typed_attribute(PropertyType::parse("int").expect("int type"))
                    .with_default(Value::Int(idx));
            spec.set_property(tokens.intern("inputs:index"), idx_prop);
            (
                String::from("ND_texcoord_vector2"),
                PropertyType::parse("float2").expect("float2 type"),
            )
        }
        "Nworld" | "Nobject" => {
            let space = if geomprop == "Nworld" {
                "world"
            } else {
                "object"
            };
            let sp =
                PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                    .with_default(Value::String(Arc::from(space)));
            spec.set_property(tokens.intern("inputs:space"), sp);
            (
                String::from("ND_normal_vector3"),
                PropertyType::parse("float3").expect("float3 type"),
            )
        }
        "Pworld" | "Pobject" => {
            let space = if geomprop == "Pworld" {
                "world"
            } else {
                "object"
            };
            let sp =
                PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                    .with_default(Value::String(Arc::from(space)));
            spec.set_property(tokens.intern("inputs:space"), sp);
            (
                String::from("ND_position_vector3"),
                PropertyType::parse("float3").expect("float3 type"),
            )
        }
        "Tworld" | "Tobject" => {
            let space = if geomprop == "Tworld" {
                "world"
            } else {
                "object"
            };
            let sp =
                PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                    .with_default(Value::String(Arc::from(space)));
            spec.set_property(tokens.intern("inputs:space"), sp);
            (
                String::from("ND_tangent_vector3"),
                PropertyType::parse("float3").expect("float3 type"),
            )
        }
        "Bworld" | "Bobject" => {
            let space = if geomprop == "Bworld" {
                "world"
            } else {
                "object"
            };
            let sp =
                PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                    .with_default(Value::String(Arc::from(space)));
            spec.set_property(tokens.intern("inputs:space"), sp);
            (
                String::from("ND_bitangent_vector3"),
                PropertyType::parse("float3").expect("float3 type"),
            )
        }
        other => {
            let gp =
                PropertySpec::typed_attribute(PropertyType::parse("string").expect("string type"))
                    .with_default(Value::String(Arc::from(other)));
            spec.set_property(tokens.intern("inputs:geomprop"), gp);
            let mtlx_name = port_type.mtlx_name().to_string();
            let usd_ty = port_type
                .usd_property_type()
                .unwrap_or_else(|| PropertyType::parse("float3").expect("float3 type"));
            (format!("ND_geompropvalue_{mtlx_name}"), usd_ty)
        }
    };

    let id_prop = PropertySpec::typed_attribute(PropertyType::parse("token").expect("token type"))
        .uniform()
        .with_default(Value::Token(tokens.intern(&info_id)));
    spec.set_property(tokens.intern("info:id"), id_prop);
    spec.set_property(out_tok, PropertySpec::typed_attribute(out_ty));

    layer.define_prim(synth_path, spec, paths);
    TargetPath::Property(PropertyPath::new(synth_path, out_tok))
}

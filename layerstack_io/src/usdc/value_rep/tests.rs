// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use crate::usdc::section::{PathTable, TokenTable};

#[test]
fn compact_float_arrays_preserve_bits_errors_and_budgets() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    for (ty, width, bits) in [
        (
            ValueType::Half,
            2,
            [0_u64, 0x8000, 0x7c01, 0x7e02, 0x7c00, 1],
        ),
        (
            ValueType::Float,
            4,
            [0, 0x8000_0000, 0x7f80_0001, 0x7fc0_0002, 0x7f80_0000, 1],
        ),
        (
            ValueType::Double,
            8,
            [
                0,
                0x8000_0000_0000_0000,
                0x7ff0_0000_0000_0001,
                0x7ff8_0000_0000_0002,
                0x7ff0_0000_0000_0000,
                1,
            ],
        ),
        (
            ValueType::TimeCode,
            8,
            [
                0,
                0x8000_0000_0000_0000,
                0x7ff0_0000_0000_0001,
                0x7ff8_0000_0000_0002,
                0x7ff0_0000_0000_0000,
                1,
            ],
        ),
    ] {
        for count in [0_usize, 1, 15, 16, 33] {
            // Plain, short compressed, integral compression, LUT, bad LUT.
            for mode in 0..5 {
                let mut data = vec![0; 8];
                data.extend_from_slice(&(count as u64).to_le_bytes());
                if mode < 2 || count < 16 {
                    for i in 0..count {
                        data.extend_from_slice(&bits[i % bits.len()].to_le_bytes()[..width]);
                    }
                } else if mode == 2 {
                    data.push(b'i');
                    compressed_ints(&mut data, -1, count);
                } else {
                    data.push(b't');
                    data.extend_from_slice(&6_u32.to_le_bytes());
                    for bits in bits {
                        data.extend_from_slice(&bits.to_le_bytes()[..width]);
                    }
                    // One-byte delta code for each index, cycling all LUT
                    // entries (or deliberately selecting the missing seventh).
                    let mut encoded = vec![0; 4];
                    encoded.resize(4 + count.div_ceil(4), 0x55);
                    let mut previous = 0_i8;
                    for i in 0..count {
                        let index = if mode == 4 { 6 } else { (i % 6) as i8 };
                        encoded.push((index - previous).cast_unsigned());
                        previous = index;
                    }
                    let mut block = vec![0];
                    block.extend_from_slice(&lz4_flex::compress(&encoded));
                    data.extend_from_slice(&(block.len() as u64).to_le_bytes());
                    data.extend(block);
                }
                let mut raw = [0; 8];
                raw[0] = if count == 0 { 0 } else { 8 };
                raw[6] = ty as u8;
                raw[7] = if mode == 0 { 0x80 } else { 0xa0 };
                let rep = RawValueRep::new(raw);
                for end in [0, 8, data.len().saturating_sub(1), data.len()] {
                    for limit in [0, count as u64, 1 + count as u64, 7 + count as u64] {
                        let mut a = DecodeBudget::with_limit(limit);
                        let mut b = DecodeBudget::with_limit(limit);
                        let ordinary =
                            decode_value_within(&rep, &data[..end], &sections, &mut a);
                        let compact =
                            decode_field_within(&rep, &data[..end], &sections, &mut b, None);
                        assert_eq!(ordinary.as_ref().err(), compact.as_ref().err());
                        assert_eq!(a.used(), b.used());
                        if let Ok(CrateValue::Array(values)) = ordinary {
                            let expected: Vec<_> = values
                                .iter()
                                .map(|value| match value {
                                    CrateValue::Half(v) => u64::from(*v),
                                    CrateValue::Float(v) => u64::from(v.to_bits()),
                                    CrateValue::Double(v)
                                    | CrateValue::TimeCode(v)
                                    | CrateValue::Duration(v) => v.to_bits(),
                                    _ => panic!("floating element"),
                                })
                                .collect();
                            let Ok(DecodedField::FloatArray(array)) = compact else {
                                panic!("compact float array");
                            };
                            let actual: Vec<_> = match array {
                                FloatArray::Half(values) => {
                                    values.into_iter().map(u64::from).collect()
                                }
                                FloatArray::Float(values) => {
                                    values.into_iter().map(|v| u64::from(v.to_bits())).collect()
                                }
                                FloatArray::Double(values)
                                | FloatArray::TimeCode(values)
                                | FloatArray::Duration(values) => {
                                    values.into_iter().map(f64::to_bits).collect()
                                }
                            };
                            assert_eq!(actual, expected, "{ty:?} mode {mode}");
                            if (mode < 2 || count < 16 || mode == 3) && count != 0 {
                                assert_eq!(
                                    actual,
                                    (0..count)
                                        .map(|i| bits[i % bits.len()])
                                        .collect::<Vec<_>>()
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn compact_integer_arrays_match_public_decode_and_budgets() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    for tag in 1..=6 {
        let width = match tag {
            1 | 2 => 1,
            3 | 4 => 4,
            _ => 8,
        };
        for count in [0_usize, 1, 15, 16, 33] {
            for compressed in [false, true] {
                let mut data = vec![0; 8];
                data.extend_from_slice(&(count as u64).to_le_bytes());
                if compressed && count >= 16 {
                    let mut encoded = vec![0xff; width]; // delta -1
                    encoded.resize(width + count.div_ceil(4), 0);
                    let mut block = vec![0];
                    block.extend_from_slice(&lz4_flex::compress(&encoded));
                    data.extend_from_slice(&(block.len() as u64).to_le_bytes());
                    data.extend(block);
                } else {
                    let pattern = [0_i64, -1, i64::MIN, i64::MAX, -128, 128];
                    for i in 0..count {
                        data.extend_from_slice(
                            &pattern[i % pattern.len()].to_le_bytes()[..width],
                        );
                    }
                }
                let mut raw = [0; 8];
                raw[0] = if count == 0 { 0 } else { 8 };
                raw[6] = tag;
                raw[7] = if compressed { 0xa0 } else { 0x80 };
                let rep = RawValueRep::new(raw);
                for end in [0, 8, data.len().saturating_sub(1), data.len()] {
                    for limit in [0, count as u64, 1 + count as u64] {
                        let mut a = DecodeBudget::with_limit(limit);
                        let mut b = DecodeBudget::with_limit(limit);
                        let ordinary =
                            decode_value_within(&rep, &data[..end], &sections, &mut a);
                        let compact =
                            decode_field_within(&rep, &data[..end], &sections, &mut b, None);
                        assert_eq!(ordinary.as_ref().err(), compact.as_ref().err());
                        assert_eq!(a.used(), b.used());
                        if let Ok(CrateValue::Array(values)) = ordinary {
                            let Ok(DecodedField::Value(CrateValue::TypedArray(array))) =
                                compact
                            else {
                                panic!("compact integer array");
                            };
                            assert_eq!(values.len(), array.len());
                            let actual = layerstack::Value::TypedArray(array);
                            for (decoded, compact) in
                                values.iter().zip(actual.array_ref().unwrap().iter())
                            {
                                let expected = match decoded {
                                    CrateValue::Bool(v) => layerstack::Value::Bool(*v),
                                    CrateValue::UChar(v) => layerstack::Value::UChar(*v),
                                    CrateValue::Int(v) => layerstack::Value::Int(*v),
                                    CrateValue::UInt(v) => layerstack::Value::UInt(*v),
                                    CrateValue::Int64(v) => layerstack::Value::Int64(*v),
                                    CrateValue::UInt64(v) => layerstack::Value::UInt64(*v),
                                    _ => panic!("integer element"),
                                };
                                assert_eq!(expected, *compact);
                            }
                            assert!(
                                decode_field_within(
                                    &rep,
                                    &data[..end],
                                    &sections,
                                    &mut b,
                                    None
                                )
                                .is_err(),
                                "each reference is charged"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn borrowed_math_arrays_match_public_decode_and_budget() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    for tag in 13..=30 {
        let ty = ValueType::try_from(tag).unwrap();
        let (n, size) = math_type_info(ty);
        for count in [0, 1, 3] {
            let mut data = vec![0; 8];
            data.extend_from_slice(&(count as u64).to_le_bytes());
            // Arbitrary bits include non-finite floats and signed zeros.
            let pattern = [0x00, 0x00, 0x00, 0x80, 0x01, 0x00, 0xc0, 0x7f];
            data.extend((0..count * n * size).map(|i| pattern[i % pattern.len()]));
            for flags in [0x80, 0xa0, 0xc0] {
                let mut raw = [0; 8];
                raw[0] = if count == 0 { 0 } else { 8 };
                raw[6] = tag;
                raw[7] = flags;
                let rep = RawValueRep::new(raw);
                let mut ordinary_budget = DecodeBudget::with_limit(1 + count as u64);
                let CrateValue::Array(ordinary) =
                    decode_value_within(&rep, &data, &sections, &mut ordinary_budget).unwrap()
                else {
                    panic!("array");
                };
                let mut borrowed_budget = DecodeBudget::with_limit(1 + count as u64);
                let DecodedField::MathArray(borrowed) =
                    decode_field_within(&rep, &data, &sections, &mut borrowed_budget, None)
                        .unwrap()
                else {
                    panic!("borrowed array");
                };
                assert_eq!(ordinary_budget.used(), borrowed_budget.used());
                assert_eq!(borrowed.elements().len(), ordinary.len());
                for (bytes, value) in borrowed.elements().zip(ordinary) {
                    let CrateValue::Opaque { value_type, data } = value else {
                        panic!("math");
                    };
                    assert_eq!(value_type, borrowed.value_type);
                    assert_eq!(bytes, data);
                }
                assert!(
                    matches!(
                        decode_field_within(&rep, &data, &sections, &mut borrowed_budget, None),
                        Err(UsdcError::DecodeBudgetExceeded { .. })
                    ),
                    "every reference is charged"
                );
            }
        }
    }
}

#[test]
fn borrowed_math_arrays_preserve_failures_and_array_edit_dispatch() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let mut data = vec![0; 8];
    data.extend_from_slice(&2_u64.to_le_bytes());
    data.extend_from_slice(&[0; 24]);
    for flags in [0x80, 0x90] {
        for offset in [0, 8, 9, 40, 255] {
            let mut raw = [0; 8];
            raw[0] = offset;
            raw[6] = ValueType::Vec3f as u8;
            raw[7] = flags;
            let rep = RawValueRep::new(raw);
            for end in [0, 8, 15, 16, 39, 40] {
                for limit in [0, 1, 2, 3, 100] {
                    let mut a = DecodeBudget::with_limit(limit);
                    let mut b = DecodeBudget::with_limit(limit);
                    let ordinary = decode_value_within(&rep, &data[..end], &sections, &mut a);
                    let borrowed =
                        decode_field_within(&rep, &data[..end], &sections, &mut b, None);
                    assert_eq!(ordinary.as_ref().err(), borrowed.as_ref().err());
                    assert_eq!(a.used(), b.used());
                    if flags & 0x10 != 0
                        && let Ok(value) = borrowed
                    {
                        assert!(matches!(value, DecodedField::Value(_)));
                    }
                }
            }
        }
    }
}

#[test]
fn nested_math_arrays_keep_generic_reads_and_use_native_import() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let mut data = vec![0; 8];
    data.extend_from_slice(&1_u64.to_le_bytes());
    data.extend_from_slice(&[0x81; 12]);
    let mut array = [0; 8];
    array[0] = 8;
    array[6] = ValueType::Vec3f as u8;
    array[7] = 0x80;
    let offset = data.len() as u8;
    data.extend_from_slice(&1_u64.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&8_i64.to_le_bytes());
    data.extend_from_slice(&array);
    let rep = list_op_rep(ValueType::Dictionary, offset);
    let mut a = DecodeBudget::with_limit(100);
    let mut b = DecodeBudget::with_limit(100);
    let ordinary = decode_value_within(&rep, &data, &sections, &mut a).unwrap();
    let DecodedField::Value(field) =
        decode_field_within(&rep, &data, &sections, &mut b, None).unwrap()
    else {
        panic!("nested fallback");
    };
    let CrateValue::Dictionary(ordinary) = ordinary else {
        panic!("generic dictionary");
    };
    let CrateValue::Dictionary(field) = field else {
        panic!("native dictionary");
    };
    assert!(
        matches!(&ordinary[0].1, CrateValue::Array(items) if matches!(&items[0], CrateValue::Opaque { value_type: ValueType::Vec3f, .. }))
    );
    assert!(
        matches!(&field[0].1, CrateValue::TypedArray(layerstack::TypedArray::Vec3f(items)) if items.len() == 1)
    );
    assert_eq!(a.used(), b.used());
    a.depth = MAX_VALUE_DEPTH;
    b.depth = MAX_VALUE_DEPTH;
    assert_eq!(
        decode_value_within(&rep, &data, &sections, &mut a).err(),
        decode_field_within(&rep, &data, &sections, &mut b, None).err()
    );
}

/// A `token[]` in time samples or a dictionary decodes compact to
/// token ids when assembly passes them, and to its tokens' text without
/// them; nested text arrays are charged as the generic decoder charges
/// them.
#[test]
fn nested_token_arrays_decode_to_token_ids() {
    use crate::usdc::value_type::SpecForm;
    use crate::usdc::writer::{Spec, Specifier, Value as W, write_crate};
    use crate::usdc::{header::parse_header, section::parse_sections, toc::parse_toc};

    let long = "a_token_long_enough_to_charge_text_units";
    let specs = vec![
        Spec::new("/", SpecForm::PseudoRoot)
            .with_field("primChildren", W::TokenVector(vec!["Root".into()])),
        Spec::new("/Root", SpecForm::Prim)
            .with_field("specifier", W::Specifier(Specifier::Def))
            .with_field(
                "customData",
                W::Dictionary(vec![
                    (
                        "tags".into(),
                        W::TokenArray(vec!["red".into(), long.into()]),
                    ),
                    (
                        "names".into(),
                        W::StringArray(vec![long.into(), "blue".into()]),
                    ),
                ]),
            ),
        Spec::new("/Root.tags", SpecForm::Attribute)
            .with_field("typeName", W::Token("token[]".into()))
            .with_field(
                "timeSamples",
                W::TimeSamples(vec![
                    (
                        1.0,
                        W::TokenArray(vec![long.into(), "red".into(), long.into()]),
                    ),
                    (2.0, W::TokenArray(vec![])),
                ]),
            ),
    ];
    let bytes = write_crate(&specs).unwrap();
    let header = parse_header(&bytes).unwrap();
    let toc = parse_toc(&bytes, header.toc_offset).unwrap();
    let sections = parse_sections(
        &bytes,
        &toc,
        header.crate_version(),
        &mut DecodeBudget::with_limit(u64::MAX),
    )
    .unwrap();
    let rep = |name: &str| {
        RawValueRep::new(
            sections
                .fields
                .iter()
                .find(|field| sections.tokens.get(field.token_index as usize) == Some(name))
                .unwrap()
                .value_rep,
        )
    };
    let interner = TokenInterner::default();
    let ids: Vec<OnceSlot<TokenId>> = (0..sections.tokens.len())
        .map(|_| OnceSlot::new())
        .collect();
    let tokens = TokenIds {
        table: &sections.tokens,
        ids: &ids,
        interner: &interner,
    };
    let token_ids = |names: &[&str]| -> Vec<TokenId> {
        names.iter().map(|name| interner.intern(name)).collect()
    };
    let decode = |name: &str, tokens: Option<TokenIds<'_>>| {
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        let DecodedField::Value(value) =
            decode_field_within(&rep(name), &bytes, &sections, &mut budget, tokens).unwrap()
        else {
            panic!("{name} decodes to a value");
        };
        (value, budget.used())
    };
    let generic_used = |name: &str| {
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        decode_value_within(&rep(name), &bytes, &sections, &mut budget).unwrap();
        budget.used()
    };

    let (samples, used) = decode("timeSamples", Some(tokens));
    assert_eq!(used, generic_used("timeSamples"));
    let CrateValue::TimeSamples(samples) = samples else {
        panic!("samples");
    };
    let as_ids = |value: &CrateValue| match value {
        CrateValue::TypedArray(layerstack::TypedArray::Token(ids)) => ids.to_vec(),
        other => panic!("native token array, not {other:?}"),
    };
    assert_eq!(as_ids(&samples[0].1), token_ids(&[long, "red", long]));
    assert_eq!(as_ids(&samples[1].1), token_ids(&[]));

    let (dictionary, used) = decode("customData", Some(tokens));
    assert_eq!(used, generic_used("customData"));
    let CrateValue::Dictionary(dictionary) = dictionary else {
        panic!("dictionary");
    };
    let tags = dictionary.iter().find(|(key, _)| key == "tags").unwrap();
    assert_eq!(as_ids(&tags.1), token_ids(&["red", long]));
    let names = dictionary.iter().find(|(key, _)| key == "names").unwrap();
    assert!(
        matches!(&names.1, CrateValue::TypedArray(layerstack::TypedArray::String(names)) if names.iter().eq([long, "blue"]))
    );

    // Without token ids, the elements stay text.
    let (CrateValue::TimeSamples(samples), _) = decode("timeSamples", None) else {
        panic!("samples");
    };
    assert!(
        matches!(&samples[0].1, CrateValue::Array(items) if matches!(&items[1], CrateValue::Token(text) if text == "red"))
    );

    // A budget too small for the text fails as the generic decoder does.
    let mut generic = DecodeBudget::with_limit(generic_used("timeSamples") - 1);
    let mut compact = generic.clone();
    assert_eq!(
        decode_value_within(&rep("timeSamples"), &bytes, &sections, &mut generic).err(),
        decode_field_within(
            &rep("timeSamples"),
            &bytes,
            &sections,
            &mut compact,
            Some(tokens)
        )
        .err()
    );
}

/// Arrays are framed by crate version: a `uint32` rank before 0.5 and
/// a `uint32` size before 0.7 (`_ArrayValueHandlerBase::UnpackArray`,
/// `_ReadUncompressedArray`). A compressed bit on integer elements
/// before 0.5, or on floating-point elements before 0.6, is ignored,
/// as `_ReadPossiblyCompressedArray` ignores it, so the elements are
/// read plainly.
#[test]
fn arrays_are_framed_by_crate_version() {
    let ints: Vec<i32> = (0..16).map(|i| i * 3 - 7).collect();
    #[allow(clippy::cast_precision_loss, reason = "small integers")]
    let floats: Vec<f32> = (0..16).map(|i| i as f32 * 0.5 - 1.0).collect();
    let framed = |version: CrateVersion, elements: &[u8]| {
        let mut data = vec![0_u8; 8];
        if !version.has(CrateVersion::COMPRESSED_INTEGER_ARRAYS) {
            data.extend_from_slice(&1_u32.to_le_bytes());
        }
        if version.has(CrateVersion::ARRAY_SIZES_64_BIT) {
            data.extend_from_slice(&16_u64.to_le_bytes());
        } else {
            data.extend_from_slice(&16_u32.to_le_bytes());
        }
        data.extend_from_slice(elements);
        data
    };
    let array_rep = |vtype: ValueType, compressed: bool| {
        let mut bytes = [0_u8; 8];
        bytes[0] = 8;
        bytes[6] = vtype as u8;
        bytes[7] = 0x80 | if compressed { 0x20 } else { 0 };
        RawValueRep::new(bytes)
    };
    for version in [
        CrateVersion::OLDEST_READABLE,
        CrateVersion::COMPRESSED_INTEGER_ARRAYS,
        CrateVersion::COMPRESSED_FLOAT_ARRAYS,
        CrateVersion::ARRAY_SIZES_64_BIT,
        CrateVersion::NEWEST_READABLE,
    ] {
        let sections = sections_with(version);
        let decode = |rep: &RawValueRep, data: &[u8]| {
            let value =
                decode_value(rep, data, &sections).unwrap_or_else(|e| panic!("{version}: {e}"));
            let CrateValue::Array(items) = value else {
                panic!("{version}: {value:?} is not an array");
            };
            items
        };

        let int_bytes: Vec<u8> = ints.iter().flat_map(|v| v.to_le_bytes()).collect();
        let data = framed(version, &int_bytes);
        let rep = array_rep(
            ValueType::Int,
            !version.has(CrateVersion::COMPRESSED_INTEGER_ARRAYS),
        );
        assert_eq!(array_len(&rep, &data, version), Some(16), "{version}");
        let read: Vec<i32> = decode(&rep, &data)
            .into_iter()
            .map(|item| match item {
                CrateValue::Int(v) => v,
                other => panic!("{version}: {other:?}"),
            })
            .collect();
        assert_eq!(read, ints, "{version}");

        let float_bytes: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
        let data = framed(version, &float_bytes);
        let rep = array_rep(
            ValueType::Float,
            !version.has(CrateVersion::COMPRESSED_FLOAT_ARRAYS),
        );
        let read: Vec<f32> = decode(&rep, &data)
            .into_iter()
            .map(|item| match item {
                CrateValue::Float(v) => v,
                other => panic!("{version}: {other:?}"),
            })
            .collect();
        assert_eq!(read, floats, "{version}");

        // Math types share the framing: 16 `float2`s.
        let data = framed(version, &[float_bytes.as_slice(), &float_bytes].concat());
        let pairs = decode(&array_rep(ValueType::Vec2f, false), &data);
        assert_eq!(pairs.len(), 16, "{version}");
    }
}

#[test]
fn raw_value_rep_flags() {
    // All flags set: is_array=1, is_inlined=1, is_compressed=1
    let mut bytes = [0_u8; 8];
    bytes[6] = 1; // ValueType::Bool
    bytes[7] = 0x80 | 0x40 | 0x20; // all flags
    let rep = RawValueRep::new(bytes);
    assert!(rep.is_array());
    assert!(rep.is_inlined());
    assert!(rep.is_compressed());
    assert_eq!(rep.value_type().unwrap(), ValueType::Bool);
}

#[test]
fn inlined_bool() {
    let mut bytes = [0_u8; 8];
    bytes[0] = 1; // payload[0] = 1 (true)
    bytes[6] = 1; // ValueType::Bool
    bytes[7] = 0x40; // is_inlined
    let rep = RawValueRep::new(bytes);

    let sections = CrateSections {
        tokens: TokenTable::default(),
        strings: vec![],
        fields: vec![],
        fieldsets: vec![],
        paths: PathTable::default(),
        specs: vec![],
        version: CrateVersion::NEWEST_READABLE,
    };

    let val = decode_value(&rep, &[], &sections).unwrap();
    match val {
        CrateValue::Bool(true) => {}
        other => panic!("expected Bool(true), got {other:?}"),
    }
}

#[test]
fn inlined_int() {
    let mut bytes = [0_u8; 8];
    bytes[..4].copy_from_slice(&42_i32.to_le_bytes());
    bytes[6] = 3; // ValueType::Int
    bytes[7] = 0x40; // is_inlined
    let rep = RawValueRep::new(bytes);

    let sections = CrateSections {
        tokens: TokenTable::default(),
        strings: vec![],
        fields: vec![],
        fieldsets: vec![],
        paths: PathTable::default(),
        specs: vec![],
        version: CrateVersion::NEWEST_READABLE,
    };

    let val = decode_value(&rep, &[], &sections).unwrap();
    match val {
        CrateValue::Int(42) => {}
        other => panic!("expected Int(42), got {other:?}"),
    }
}

#[test]
fn every_half_decodes_to_its_bits() {
    // Subnormals, infinities and NaN payloads included.
    for bits in 0..=u16::MAX {
        let [lo, hi] = bits.to_le_bytes();
        let rep = inlined(ValueType::Half, [lo, hi, 0, 0]);
        match decode_float(
            &rep,
            &[],
            CrateVersion::NEWEST_READABLE,
            ValueType::Half,
            &mut DecodeBudget::with_limit(1),
        ) {
            Ok(CrateValue::Half(read)) => assert_eq!(read, bits, "{bits:#06x}"),
            other => panic!("expected Half, got {other:?}"),
        }
        // Numeric conversion is exact for every value but a NaN.
        let widened = half_to_f64(bits);
        if !widened.is_nan() {
            assert_eq!(f64_to_half_bits(widened), bits, "{bits:#06x}");
        }
    }
}

#[test]
fn half_to_f32_roundtrip() {
    // 1.0 in half = 0x3C00
    let f = half_to_f32(0x3C00);
    assert!((f - 1.0).abs() < 1e-6);

    // 0.0
    let f = half_to_f32(0x0000);
    assert!(f == 0.0);

    // -1.0 in half = 0xBC00
    let f = half_to_f32(0xBC00);
    assert!((f - (-1.0)).abs() < 1e-6);
}

/// Every half, including subnormals, infinities and NaN payloads,
/// survives decoding through `f64`, except that converting a signaling
/// NaN to another float type quiets it.
#[test]
fn half_bits_round_trip() {
    for bits in 0..=u16::MAX {
        let round_trip = f64_to_half_bits(half_to_f64(bits));
        let is_nan = bits & 0x7C00 == 0x7C00 && bits & 0x03FF != 0;
        let quieted = if is_nan { bits | 0x0200 } else { bits };
        assert_eq!(round_trip, quieted, "{bits:#06x}");
    }
    // The smallest subnormal is 2⁻²⁴.
    assert_eq!(half_to_f64(0x0001), 2.0_f64.powi(-24));
}

fn inlined(vtype: ValueType, payload: [u8; 4]) -> RawValueRep {
    let mut bytes = [0_u8; 8];
    bytes[..4].copy_from_slice(&payload);
    bytes[6] = vtype as u8;
    bytes[7] = 0x40; // is_inlined
    RawValueRep::new(bytes)
}

#[test]
fn inlined_vectors_hold_int8_components() {
    let rep = inlined(ValueType::Vec3f, [1, 2, 0xFD, 0]);
    let (count, size) = math_type_info(ValueType::Vec3f);
    let bytes = decode_inlined_math(&rep, ValueType::Vec3f, count, size).unwrap();
    let expected: Vec<u8> = [1.0_f32, 2.0, -3.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(bytes, expected);

    let rep = inlined(ValueType::Vec2i, [0xFF, 7, 0, 0]);
    let (count, size) = math_type_info(ValueType::Vec2i);
    let bytes = decode_inlined_math(&rep, ValueType::Vec2i, count, size).unwrap();
    let expected: Vec<u8> = [-1_i32, 7].iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(bytes, expected);
}

#[test]
fn inlined_half2_holds_its_bits() {
    // (0, 1) as two halves.
    let rep = inlined(ValueType::Vec2h, [0x00, 0x00, 0x00, 0x3C]);
    let (count, size) = math_type_info(ValueType::Vec2h);
    let bytes = decode_inlined_math(&rep, ValueType::Vec2h, count, size).unwrap();
    assert_eq!(bytes, [0x00, 0x00, 0x00, 0x3C]);
}

/// An inlined `uint64` is the `uint32` in the low payload bytes; OpenUSD
/// truncates the payload to it (`_DecodeInline`,
/// `pxr/usd/sdf/crateValueInliners.h`), so higher bytes do not count.
#[test]
fn inlined_uint64_holds_32_bits() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let mut bytes = [0_u8; 8];
    bytes[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    bytes[4] = 0x01;
    bytes[6] = ValueType::UInt64 as u8;
    bytes[7] = 0x40; // inlined
    match decode_value(&RawValueRep::new(bytes), &[], &sections) {
        Ok(CrateValue::UInt64(v)) => assert_eq!(v, u64::from(u32::MAX)),
        other => panic!("expected UInt64, got {other:?}"),
    }
}

#[test]
fn inlined_matrices_hold_the_diagonal() {
    let rep = inlined(ValueType::Matrix2d, [2, 0xFF, 0, 0]);
    let (count, size) = math_type_info(ValueType::Matrix2d);
    let bytes = decode_inlined_math(&rep, ValueType::Matrix2d, count, size).unwrap();
    let expected: Vec<u8> = [2.0_f64, 0.0, 0.0, -1.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(bytes, expected);
}

#[test]
fn inlined_quaternions_are_rejected() {
    let rep = inlined(ValueType::Quatf, [1, 0, 0, 0]);
    let (count, size) = math_type_info(ValueType::Quatf);
    assert!(decode_inlined_math(&rep, ValueType::Quatf, count, size).is_err());
}

/// Ts binary data for a Bézier double spline with held extrapolation and
/// one held knot, in `format` with the given header byte 3 (format 3)
/// and tangent-algorithm byte (formats 2 and 3).
fn ts_blob(format: u8, hdr3: u8, algorithms: u8) -> Vec<u8> {
    let mut blob = vec![format | (1 << 4), 0x01 | (0x01 << 3)];
    if format > 2 {
        blob.push(hdr3);
    }
    blob.extend_from_slice(&1_u32.to_le_bytes());
    blob.push(1 << 1); // held
    for v in [2.0_f64, 5.0, 1.0, 1.0, 0.0, 0.0] {
        blob.extend_from_slice(&v.to_le_bytes());
    }
    if format > 1 {
        blob.push(algorithms);
    }
    blob
}

fn parse(blob: &[u8], version: CrateVersion) -> Result<SplineData, UsdcError> {
    parse_ts_spline(blob, 0, version, &mut DecodeBudget::with_limit(u64::MAX))
}

#[test]
fn ts_formats_parse() {
    let newest = CrateVersion::SPLINE_LOOP_BOUNDARY_AND_TIMECODE;
    for format in 1..=3 {
        let spline = parse(&ts_blob(format, 0, 0x21), newest).unwrap();
        assert_eq!(spline.data_type, SplineDataType::Double);
        assert_eq!(spline.pre_extrapolation, Extrapolation::Held);
        assert_eq!(spline.post_extrapolation, Extrapolation::Held);
        assert_eq!(spline.knots.len(), 1);
        assert_eq!(spline.knots[0].time, 2.0);
        assert_eq!(spline.knots[0].value, 5.0);
        assert_eq!(spline.knots[0].next_interp, KnotInterp::Held);
        if format > 1 {
            assert_eq!(
                spline.knots[0].pre_tan_algorithm,
                layerstack::spline::TangentAlgorithm::Custom
            );
            assert_eq!(
                spline.knots[0].post_tan_algorithm,
                layerstack::spline::TangentAlgorithm::AutoEase
            );
        }
    }
    assert!(parse(&[], CrateVersion::SPLINES).unwrap().knots.is_empty());
}

#[test]
fn ts_format_must_fit_the_crate_version() {
    assert_eq!(
        parse(&ts_blob(3, 0, 0), CrateVersion::ARRAY_EDITS).err(),
        Some(UsdcError::FeatureRequiresVersion {
            feature: "spline binary format",
            required: CrateVersion::SPLINE_LOOP_BOUNDARY_AND_TIMECODE,
            found: CrateVersion::ARRAY_EDITS,
        })
    );
}

#[test]
fn ts_new_features_are_preserved_and_future_formats_fail() {
    let newest = CrateVersion::SPLINE_LOOP_BOUNDARY_AND_TIMECODE;
    let unsupported = |feature| Some(UsdcError::UnsupportedFeature { feature });
    let mut boundary = ts_blob(3, 0x02, 0);
    boundary.splice(3..3, 2.0_f64.to_le_bytes());
    assert_eq!(
        parse(&boundary, newest).unwrap().post_loop_boundary,
        Some(2.)
    );
    let mut time_valued = ts_blob(3, 0, 0);
    time_valued[0] = 3 | (4 << 4);
    assert_eq!(
        parse(&time_valued, newest).unwrap().data_type,
        SplineDataType::TimeCode
    );
    let mut legacy_time_valued = ts_blob(1, 0, 0);
    legacy_time_valued[0] |= 0x40;
    assert_eq!(
        parse(&legacy_time_valued, newest).unwrap().data_type,
        SplineDataType::TimeCode
    );
    let mut durations = ts_blob(3, 0, 0);
    durations[0] = 4 | (5 << 4);
    assert_eq!(
        parse(&durations, CrateVersion::DURATIONS)
            .unwrap()
            .data_type,
        SplineDataType::Duration
    );
    assert_eq!(
        parse(&durations, newest).err(),
        Some(UsdcError::FeatureRequiresVersion {
            feature: "spline binary format",
            required: CrateVersion::DURATIONS,
            found: newest,
        })
    );
    let mut future = ts_blob(3, 0, 0);
    future[0] = (future[0] & 0xF0) | 5;
    assert_eq!(
        parse(&future, CrateVersion::DURATIONS).err(),
        unsupported("spline binary format newer than 4")
    );
}

#[test]
fn ts_malformed_data_is_rejected() {
    let newest = CrateVersion::SPLINE_LOOP_BOUNDARY_AND_TIMECODE;
    let mut trailing = ts_blob(1, 0, 0);
    trailing.push(0);
    let mut bad_extrapolation = ts_blob(1, 0, 0);
    bad_extrapolation[1] = 0x07;
    let mut truncated = ts_blob(2, 0, 0);
    truncated.pop();
    for blob in [
        trailing,
        bad_extrapolation,
        truncated,
        ts_blob(2, 0, 0x03),
        ts_blob(3, 0x04, 0),
    ] {
        assert!(parse(&blob, newest).is_err(), "{blob:?}");
    }
}

/// An `OpAndCount` header: count in the low 56 bits, op in the high 8.
fn op_header(op: u8, count: i64) -> i64 {
    (i64::from(op) << 56) | (count & 0x00FF_FFFF_FFFF_FFFF)
}

#[test]
fn array_edit_instructions_decode() {
    let end = CrateArrayEdit::END;
    let instructions = [
        op_header(7, 1),
        1024,
        op_header(0, 2),
        0,
        2,
        1,
        4,
        op_header(1, 1),
        5,
        6,
        op_header(4, 2),
        9,
        -1,
        op_header(2, 1),
        0,
        end,
        op_header(6, 1),
        3,
        1,
    ];
    let ops = parse_array_edit_instructions(&instructions, 2).unwrap();
    assert_eq!(
        ops,
        [
            CrateArrayEditOp::SetSize { len: 1024 },
            CrateArrayEditOp::WriteLiteral {
                literal: 0,
                index: 2
            },
            CrateArrayEditOp::WriteLiteral {
                literal: 1,
                index: 4
            },
            CrateArrayEditOp::WriteRef { src: 5, index: 6 },
            CrateArrayEditOp::Erase { index: 9 },
            CrateArrayEditOp::Erase { index: -1 },
            CrateArrayEditOp::InsertLiteral {
                literal: 0,
                index: end
            },
            CrateArrayEditOp::MinSizeFill { len: 3, literal: 1 },
        ]
    );
    assert!(parse_array_edit_instructions(&[], 0).unwrap().is_empty());
}

#[test]
fn malformed_array_edit_instructions_are_rejected() {
    for (instructions, literals) in [
        // Unknown op.
        (vec![op_header(10, 1), 0], 0),
        // Non-positive counts.
        (vec![op_header(4, 0)], 0),
        (vec![op_header(4, -1), 0], 0),
        // Missing arguments.
        (vec![op_header(0, 2), 0, 1, 0], 1),
        (vec![op_header(4, 1)], 0),
        // Literal index out of range.
        (vec![op_header(2, 1), 1, 0], 1),
        (vec![op_header(8, 1), 4, -1], 1),
        // Negative size.
        (vec![op_header(9, 1), -3], 0),
    ] {
        assert!(
            parse_array_edit_instructions(&instructions, literals).is_err(),
            "{instructions:?}"
        );
    }
}

#[test]
fn array_edit_needs_crate_0_14() {
    let mut bytes = [0_u8; 8];
    bytes[6] = ValueType::Int as u8;
    bytes[7] = 0x10; // is_array_edit, identity
    let rep = RawValueRep::new(bytes);
    let mut sections = CrateSections {
        tokens: TokenTable::default(),
        strings: vec![],
        fields: vec![],
        fieldsets: vec![],
        paths: PathTable::default(),
        specs: vec![],
        version: CrateVersion::SPLINE_TANGENT_ALGORITHMS,
    };
    assert_eq!(
        decode_value(&rep, &[], &sections).err(),
        Some(UsdcError::FeatureRequiresVersion {
            feature: "array edit",
            required: CrateVersion::ARRAY_EDITS,
            found: CrateVersion::SPLINE_TANGENT_ALGORITHMS,
        })
    );
    sections.version = CrateVersion::ARRAY_EDITS;
    match decode_value(&rep, &[], &sections) {
        Ok(CrateValue::ArrayEdit(edit)) => assert!(edit.ops.is_empty()),
        other => panic!("expected the identity edit, got {other:?}"),
    }
    // An array edit cannot also be an array.
    bytes[7] |= 0x80;
    assert!(decode_value(&RawValueRep::new(bytes), &[], &sections).is_err());
}

#[test]
fn array_edit_rejects_literals_of_another_actual_kind() {
    let mut data = vec![0; 25];
    // The edit representation says float, independently of any attribute
    // declaration. Its payload must also contain float literals.
    data[8 + 6] = ValueType::Double as u8;
    data[8 + 7] = 0x80; // empty double[]
    data[16 + 6] = ValueType::Int64 as u8;
    data[16 + 7] = 0x80; // empty instruction array
    let mut bytes = [0; 8];
    bytes[0] = 8;
    bytes[6] = ValueType::Float as u8;
    bytes[7] = 0x10;
    assert_eq!(
        decode_value(
            &RawValueRep::new(bytes),
            &data,
            &sections_with(CrateVersion::ARRAY_EDITS),
        )
        .err(),
        Some(UsdcError::Inconsistent {
            message: "array edit literals are not an array of the element type",
        })
    );
}

fn sections_with(version: CrateVersion) -> CrateSections {
    CrateSections {
        tokens: ["./ref.usd", "note"].into_iter().collect::<TokenTable>(),
        strings: vec![0, 1],
        fields: vec![],
        fieldsets: vec![],
        paths: PathTable::from_texts(["/", "/Ref"]),
        specs: vec![],
        version,
    }
}

fn list_op_rep(vtype: ValueType, offset: u8) -> RawValueRep {
    let mut bytes = [0_u8; 8];
    bytes[0] = offset;
    bytes[6] = vtype as u8;
    RawValueRep::new(bytes)
}

fn reference_fields(value: &CrateValue) -> (String, String, f64, f64) {
    let CrateValue::Dictionary(entries) = value else {
        panic!("expected a reference dictionary, got {value:?}");
    };
    match entries.as_slice() {
        [
            (_, CrateValue::AssetPath(asset)),
            (_, CrateValue::String(prim)),
            (_, CrateValue::Double(offset)),
            (_, CrateValue::Double(scale)),
            ..,
        ] => (asset.clone(), prim.clone(), *offset, *scale),
        other => panic!("unexpected reference entries {other:?}"),
    }
}

/// References are variable-length: each carries its `customData`
/// dictionary after the layer offset (`Write(SdfReference)`,
/// `pxr/usd/sdf/crateFile.cpp:1549`).
#[test]
fn reference_list_op_items_carry_custom_data() {
    let mut data = vec![0_u8; 8];
    data.push(1 << 5); // prepended items
    data.extend_from_slice(&2_u64.to_le_bytes());
    // Reference 1: custom data { note: 7 }.
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&1_u32.to_le_bytes());
    data.extend_from_slice(&10.0_f64.to_le_bytes());
    data.extend_from_slice(&2.0_f64.to_le_bytes());
    data.extend_from_slice(&1_u64.to_le_bytes());
    data.extend_from_slice(&1_u32.to_le_bytes());
    data.extend_from_slice(&8_i64.to_le_bytes());
    data.extend_from_slice(&[7, 0, 0, 0, 0, 0, ValueType::Int as u8, 0x40]);
    // Reference 2: no custom data.
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&1_u32.to_le_bytes());
    data.extend_from_slice(&45.0_f64.to_le_bytes());
    data.extend_from_slice(&0.5_f64.to_le_bytes());
    data.extend_from_slice(&0_u64.to_le_bytes());

    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let rep = list_op_rep(ValueType::ReferenceListOp, 8);
    let Ok(CrateValue::ListOp(op)) = decode_value(&rep, &data, &sections) else {
        panic!("expected a list op");
    };
    let refs: Vec<_> = op.prepended_items.iter().map(reference_fields).collect();
    let r = |offset, scale| {
        (
            String::from("./ref.usd"),
            String::from("/Ref"),
            offset,
            scale,
        )
    };
    assert_eq!(refs, [r(10.0, 2.0), r(45.0, 0.5)]);
    let CrateValue::Dictionary(reference) = &op.prepended_items[0] else {
        panic!("reference")
    };
    let CrateValue::Dictionary(custom) = &reference[4].1 else {
        panic!("custom data")
    };
    assert!(matches!(custom.as_slice(), [(key, CrateValue::Int(7))] if key == "note"));

    // Truncated anywhere, the list op fails without panicking.
    for len in 0..data.len() {
        assert!(
            decode_value(&rep, &data[..len], &sections).is_err(),
            "{len}"
        );
    }
}

/// Payloads have layer offsets from crate 0.8 (`Write(SdfPayload)`,
/// `pxr/usd/sdf/crateFile.cpp:1555`).
#[test]
fn payload_list_op_items_have_offsets() {
    let mut data = vec![0_u8; 8];
    data.push(1 << 6); // appended items
    data.extend_from_slice(&1_u64.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&1_u32.to_le_bytes());
    data.extend_from_slice(&3.0_f64.to_le_bytes());
    data.extend_from_slice(&4.0_f64.to_le_bytes());

    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let rep = list_op_rep(ValueType::PayloadListOp, 8);
    let Ok(CrateValue::ListOp(op)) = decode_value(&rep, &data, &sections) else {
        panic!("expected a list op");
    };
    let payloads: Vec<_> = op.appended_items.iter().map(reference_fields).collect();
    assert_eq!(
        payloads,
        [(String::from("./ref.usd"), String::from("/Ref"), 3.0, 4.0)]
    );

    // A crate 0.7 payload is only the asset and prim path.
    let payload = &data[17..25];
    let mut old = vec![0_u8; 8];
    old.extend_from_slice(payload);
    let rep = list_op_rep(ValueType::Payload, 8);
    let sections = sections_with(CrateVersion::OLDEST_READABLE);
    let value = decode_value(&rep, &old, &sections).unwrap();
    assert_eq!(
        reference_fields(&value),
        (String::from("./ref.usd"), String::from("/Ref"), 0.0, 1.0)
    );
}

/// A `VtValue` value is reached through an offset relative to its
/// payload offset, like the values of a dictionary.
#[test]
fn vt_values_are_read_through_their_relative_offset() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let mut data = vec![0_u8; 8];
    data.extend_from_slice(&16_i64.to_le_bytes());
    data.extend_from_slice(&[0xEE; 8]); // Not the value.
    data.extend_from_slice(&[5, 0, 0, 0, 0, 0, ValueType::Int as u8, 0x40]);
    for vtype in [ValueType::Value, ValueType::UnregisteredValue] {
        let rep = list_op_rep(vtype, 8);
        match decode_value(&rep, &data, &sections) {
            Ok(CrateValue::Int(5)) => {}
            other => panic!("expected Int(5), got {other:?}"),
        }
    }
}

/// Appends a compressed-ints block encoding `count` values with a
/// constant delta: the size, the chunk byte, and the LZ4 block.
fn compressed_ints(data: &mut Vec<u8>, delta: i32, count: usize) {
    let mut encoded = delta.to_le_bytes().to_vec();
    encoded.resize(4 + (count * 2).div_ceil(8), 0);
    let mut block = vec![0_u8];
    block.extend_from_slice(&lz4_flex::compress(&encoded));
    data.extend_from_slice(&(block.len() as u64).to_le_bytes());
    data.extend_from_slice(&block);
}

/// Integral float arrays are compressed as `int32_t` values, converted
/// by value (`_WritePossiblyCompressedArray`,
/// `pxr/usd/sdf/crateFile.cpp:2018`).
#[test]
fn integer_coded_float_arrays_convert_by_value() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    for (vtype, expect) in [
        (ValueType::Double, CrateValue::Double(-32.0)),
        (ValueType::Float, CrateValue::Float(-32.0)),
        (ValueType::Half, CrateValue::Half(f64_to_half_bits(-32.0))),
    ] {
        let mut data = vec![0_u8; 8];
        data.extend_from_slice(&32_u64.to_le_bytes());
        data.push(b'i');
        compressed_ints(&mut data, -1, 32);
        let mut bytes = [0_u8; 8];
        bytes[0] = 8;
        bytes[6] = vtype as u8;
        bytes[7] = 0x80 | 0x20; // array, compressed
        let Ok(CrateValue::Array(values)) =
            decode_value(&RawValueRep::new(bytes), &data, &sections)
        else {
            panic!("expected an array");
        };
        assert_eq!(values.len(), 32);
        assert_eq!(
            alloc::format!("{:?}", values[31]),
            alloc::format!("{expect:?}")
        );
    }
}

/// Arrays shorter than 16 elements are stored uncompressed even when
/// flagged compressed.
#[test]
fn short_compressed_arrays_are_stored_plainly() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let mut data = vec![0_u8; 8];
    data.extend_from_slice(&2_u64.to_le_bytes());
    data.extend_from_slice(&1.5_f64.to_le_bytes());
    data.extend_from_slice(&(-2.5_f64).to_le_bytes());
    let mut bytes = [0_u8; 8];
    bytes[0] = 8;
    bytes[6] = ValueType::Double as u8;
    bytes[7] = 0x80 | 0x20;
    let Ok(CrateValue::Array(values)) =
        decode_value(&RawValueRep::new(bytes), &data, &sections)
    else {
        panic!("expected an array");
    };
    assert_eq!(alloc::format!("{values:?}"), "[Double(1.5), Double(-2.5)]");
}

/// Offsets and counts come from the file; out-of-range ones fail
/// instead of panicking or allocating what the data cannot hold.
#[test]
fn malformed_offsets_and_counts_fail_cleanly() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    // At 8: a huge count, then a few bytes.
    let mut data = vec![0_u8; 8];
    data.extend_from_slice(&u64::MAX.to_le_bytes());
    data.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7]);
    let rep = |vtype: ValueType, flags: u8, offset: u64| {
        let mut bytes = [0_u8; 8];
        bytes[..6].copy_from_slice(&offset.to_le_bytes()[..6]);
        bytes[6] = vtype as u8;
        bytes[7] = flags;
        RawValueRep::new(bytes)
    };
    // Every type, with any flags and offsets, decodes or fails cleanly.
    for type_byte in 0..=u8::MAX {
        let Ok(vtype) = ValueType::try_from(type_byte) else {
            continue;
        };
        for flags in [0x00, 0x80, 0x80 | 0x20, 0x10] {
            for offset in [8, 15, 20, 0xFFFF_FFFF_FFFF] {
                let _ = decode_value(&rep(vtype, flags, offset), &data, &sections);
            }
        }
    }
    for (vtype, flags) in [
        (ValueType::Int, 0x80),
        (ValueType::Int, 0x80 | 0x20),
        (ValueType::Double, 0x80),
        (ValueType::Double, 0x80 | 0x20),
        (ValueType::Vec3f, 0x80),
        (ValueType::TokenVector, 0),
        (ValueType::LayerOffsetVector, 0),
        (ValueType::Dictionary, 0),
    ] {
        assert!(decode_value(&rep(vtype, flags, 8), &data, &sections).is_err());
    }
}

/// A `VtValue` whose offset leads back to itself nests without end;
/// decoding stops at the depth bound instead of overflowing the stack.
#[test]
fn self_containing_values_are_rejected() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    // At 8: an offset of 8 to the rep at 16, which is a `VtValue` at 8.
    let mut data = vec![0_u8; 8];
    data.extend_from_slice(&8_i64.to_le_bytes());
    data.extend_from_slice(&[8, 0, 0, 0, 0, 0, ValueType::Value as u8, 0]);
    let rep = list_op_rep(ValueType::Value, 8);
    assert_eq!(
        decode_value(&rep, &data, &sections).err(),
        Some(UsdcError::Inconsistent {
            message: "values nest too deeply"
        })
    );
}

/// Dictionaries whose entries share one nested dictionary would decode
/// into exponentially many values; decoding stops at the budget.
#[test]
fn shared_values_are_bounded() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    // Dictionary `d` at 8 + 48·d has two entries whose values are both
    // dictionary `d + 1`; dictionary 40 is empty.
    let mut data = vec![0_u8; 8];
    for d in 0..40_u64 {
        let next = 8 + 48 * (d + 1);
        data.extend_from_slice(&2_u64.to_le_bytes());
        for _ in 0..2 {
            data.extend_from_slice(&0_u32.to_le_bytes());
            data.extend_from_slice(&8_i64.to_le_bytes());
            let mut rep = next.to_le_bytes();
            rep[6] = ValueType::Dictionary as u8;
            rep[7] = 0;
            data.extend_from_slice(&rep);
        }
    }
    data.extend_from_slice(&0_u64.to_le_bytes());
    let rep = list_op_rep(ValueType::Dictionary, 8);
    assert!(matches!(
        decode_value(&rep, &data, &sections),
        Err(UsdcError::DecodeBudgetExceeded { .. })
    ));
}

/// A dictionary whose `n` entries all reference one `n`-element array
/// decodes `n²` elements from `O(n)` bytes. The elements are charged
/// on every reference, before they are allocated.
#[test]
fn shared_arrays_are_charged_on_every_reference() {
    let sections = sections_with(CrateVersion::NEWEST_READABLE);
    let n = 128_u64;
    // At 8: an `int[]` of `n` elements.
    let mut data = vec![0_u8; 8];
    data.extend_from_slice(&n.to_le_bytes());
    for i in 0..n {
        data.extend_from_slice(&u32::try_from(i).unwrap().to_le_bytes());
    }
    let mut array = 8_u64.to_le_bytes();
    array[6] = ValueType::Int as u8;
    array[7] = 0x80; // array
    // Then a dictionary of `n` entries, each an offset of 8 to a copy of
    // the array's rep.
    let dict = data.len() as u64;
    data.extend_from_slice(&n.to_le_bytes());
    for _ in 0..n {
        data.extend_from_slice(&0_u32.to_le_bytes());
        data.extend_from_slice(&8_i64.to_le_bytes());
        data.extend_from_slice(&array);
    }
    let mut bytes = [0_u8; 8];
    bytes[..6].copy_from_slice(&dict.to_le_bytes()[..6]);
    bytes[6] = ValueType::Dictionary as u8;
    let rep = RawValueRep::new(bytes);

    let mut unlimited = DecodeBudget::with_limit(u64::MAX);
    let value = decode_value_within(&rep, &data, &sections, &mut unlimited).unwrap();
    let CrateValue::Dictionary(entries) = value else {
        panic!("expected a dictionary");
    };
    assert_eq!(entries.len() as u64, n);
    assert!(unlimited.used() >= n * n, "{}", unlimited.used());

    let mut small = DecodeBudget::with_limit(n * n);
    assert_eq!(
        decode_value_within(&rep, &data, &sections, &mut small).err(),
        Some(UsdcError::DecodeBudgetExceeded { limit: n * n })
    );
}

/// Repeated long strings are charged by length.
#[test]
fn cloned_strings_are_charged_by_length() {
    let mut sections = sections_with(CrateVersion::NEWEST_READABLE);
    let rest: Vec<String> = sections.tokens.iter().skip(1).map(String::from).collect();
    sections.tokens = core::iter::once("x".repeat(1600)).chain(rest).collect();
    let rep = inlined(ValueType::Token, [0, 0, 0, 0]);
    let mut budget = DecodeBudget::with_limit(u64::MAX);
    decode_value_within(&rep, &[], &sections, &mut budget).unwrap();
    assert_eq!(budget.used(), 1 + 100);
}

#[test]
fn payload_offset_extraction() {
    let mut bytes = [0_u8; 8];
    // Set payload to offset 0x0000_0100 = 256
    bytes[0] = 0x00;
    bytes[1] = 0x01;
    let rep = RawValueRep::new(bytes);
    assert_eq!(rep.payload_offset(), 256);
}

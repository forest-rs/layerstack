// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact numeric storage shared across native binding values.

use layerstack::{PropertyType, Time, Value, ValueType};
pub(crate) use layerstack_bindings::{Components, Storage};
use layerstack_bindings::{make, parts, storage};

use crate::document::{Document, FAILED, Failure, INVALID_ARGUMENT};

pub(crate) fn storage_from_code(code: u32) -> Result<Storage, Failure> {
    Ok(match code {
        1 => Storage::Bool,
        2 => Storage::U8,
        3 => Storage::I32,
        4 => Storage::U32,
        5 => Storage::I64,
        6 => Storage::U64,
        7 => Storage::HalfBits,
        8 => Storage::F32,
        9 => Storage::F64,
        _ => return Err(Failure::argument("unknown numeric component storage")),
    })
}
#[derive(Clone, Debug)]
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

    pub(crate) fn snapshot(property_type: PropertyType, value: Value) -> Result<Self, Failure> {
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

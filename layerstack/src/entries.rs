// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Operations on the field and property lists specs store: the public
//! `fields` and `properties` of [`PrimSpec`](crate::PrimSpec) and
//! [`VariantSpec`](crate::VariantSpec), a layer's
//! [`metadata_fields_mut`](crate::Layer::metadata_fields_mut) and a
//! property's `metadata`.
//!
//! A list holds at most one entry of a name, in authored order: setting an
//! existing name replaces its value in place, and a new name goes at the
//! end. Readers and writers that build a list in pieces, as the format
//! readers do, use these; one spec at a time reads and writes through its
//! own methods ([`PrimSpec::field`](crate::PrimSpec::field),
//! [`PrimSpec::set_property`](crate::PrimSpec::set_property),
//! [`PropertySpec::metadata`]), which keep the same rules.
//!
//! Spec: AOUSD Core §7.4 (metadata fields), §7.6 (spec fields).

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::doc::{FieldEntry, FieldValue};
use crate::interner::TokenId;
use crate::property::{PropertyEntry, PropertyKind, PropertySpec};

/// Sets the field `name` to `value`: replaces its value in place, or
/// appends it when the list has no field of that name.
pub fn set_field(fields: &mut Vec<FieldEntry>, name: TokenId, value: FieldValue) {
    if let Some(entry) = fields.iter_mut().find(|e| e.name == name) {
        entry.value = value;
    } else {
        fields.push(FieldEntry { name, value });
    }
}

/// The value of the field `name`, if the list has one.
#[must_use]
pub fn field(fields: &[FieldEntry], name: TokenId) -> Option<&FieldValue> {
    fields.iter().find(|e| e.name == name).map(|e| &e.value)
}

/// The value of the field `name` mutably, if the list has one.
#[must_use]
pub fn field_mut(fields: &mut [FieldEntry], name: TokenId) -> Option<&mut FieldValue> {
    fields
        .iter_mut()
        .find(|e| e.name == name)
        .map(|e| &mut e.value)
}

/// Appends the field `name` with `value` unless the list has one already,
/// which keeps its value.
pub fn insert_field_if_absent(fields: &mut Vec<FieldEntry>, name: TokenId, value: FieldValue) {
    if !fields.iter().any(|e| e.name == name) {
        fields.push(FieldEntry { name, value });
    }
}

/// Removes the field `name`, returning its value; the other fields keep
/// their order.
pub fn remove_field(fields: &mut Vec<FieldEntry>, name: TokenId) -> Option<FieldValue> {
    let index = fields.iter().position(|e| e.name == name)?;
    Some(fields.remove(index).value)
}

/// The property `name`, if the list has one.
#[must_use]
pub fn property(properties: &[PropertyEntry], name: TokenId) -> Option<&PropertySpec> {
    properties.iter().find(|e| e.name == name).map(|e| &*e.spec)
}

/// The property `name` mutably, if the list has one. A spec shared with
/// another list is copied first, so the other list does not change.
#[must_use]
pub fn property_mut(properties: &mut [PropertyEntry], name: TokenId) -> Option<&mut PropertySpec> {
    properties
        .iter_mut()
        .find(|e| e.name == name)
        .map(|e| Arc::make_mut(&mut e.spec))
}

/// Sets the property `name` to `spec`: replaces a property of that name in
/// place, keeping its position, or appends it.
pub fn set_property(properties: &mut Vec<PropertyEntry>, name: TokenId, spec: PropertySpec) {
    if let Some(existing) = properties.iter_mut().find(|entry| entry.name == name) {
        existing.spec = Arc::new(spec);
    } else {
        properties.push(PropertyEntry {
            name,
            spec: Arc::new(spec),
        });
    }
}

/// The property `name` mutably, appending an empty spec of `kind`
/// ([`PropertySpec::of_kind`]) when the list has none. A property of that
/// name keeps its kind, which may differ from `kind`.
pub fn property_or_insert(
    properties: &mut Vec<PropertyEntry>,
    name: TokenId,
    kind: PropertyKind,
) -> &mut PropertySpec {
    let index = match properties.iter().position(|e| e.name == name) {
        Some(index) => index,
        None => {
            properties.push(PropertyEntry {
                name,
                spec: Arc::new(PropertySpec::of_kind(kind)),
            });
            properties.len() - 1
        }
    };
    Arc::make_mut(&mut properties[index].spec)
}

/// Removes the property `name`, returning its spec; the other properties
/// keep their order.
pub fn remove_property(properties: &mut Vec<PropertyEntry>, name: TokenId) -> Option<PropertySpec> {
    let index = properties.iter().position(|e| e.name == name)?;
    Some(Arc::unwrap_or_clone(properties.remove(index).spec))
}

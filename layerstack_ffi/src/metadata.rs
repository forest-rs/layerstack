// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Typed metadata independent of the stage's token table.

use layerstack::{FieldValue, LayerStore, PropertyPath, TokenInterner, Value};
use layerstack_schemas::{PrimEdit, PrimView, Scene, SchemaEdit};

use crate::{
    abi::LsValue,
    document::{Document, Failure, INVALID_ARGUMENT, Scalar},
};

// Same nesting bound as the Wasm value decoder. Bound construction as well
// as decoding so cloning and dropping a detached value are bounded too.
pub(crate) const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug)]
pub(crate) enum Payload {
    Scalar(Scalar),
    Dictionary(Vec<(String, LsValue)>),
}

impl LsValue {
    pub(crate) fn dictionary(mut entries: Vec<(String, Self)>) -> Result<Self, Failure> {
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(Failure::argument("duplicate dictionary key"));
        }
        let value = Self("dictionary".into(), Payload::Dictionary(entries));
        value.check_depth(0)?;
        Ok(value)
    }

    pub(crate) fn check_depth(&self, depth: usize) -> Result<(), Failure> {
        if let Payload::Dictionary(entries) = &self.1 {
            if depth >= MAX_DEPTH {
                return Err(Failure::argument("dictionary nesting exceeds 32 levels"));
            }
            for (_, value) in entries {
                value.check_depth(depth + 1)?;
            }
        }
        Ok(())
    }

    fn snapshot(store: &impl LayerStore, value: &Value, depth: usize) -> Result<Self, Failure> {
        match value {
            Value::Deferred(deferred) => {
                let materialized = deferred.try_materialize().map_err(|error| {
                    Failure::new(crate::document::FAILED, "value.decode", error.to_string())
                })?;
                Self::snapshot(store, materialized, depth)
            }
            Value::Dictionary(entries) => {
                if depth >= MAX_DEPTH {
                    return Err(Failure::unsupported("dictionary nesting exceeds 32 levels"));
                }
                let mut result = Vec::with_capacity(entries.len());
                for (key, entry) in entries {
                    result.push((
                        key.to_string(),
                        Self::snapshot(store, plain(entry)?, depth + 1)?,
                    ));
                }
                Ok(Self("dictionary".into(), Payload::Dictionary(result)))
            }
            _ => {
                let (kind, scalar) = Scalar::from_value(value, store)?;
                Ok(Self(kind.into(), Payload::Scalar(scalar)))
            }
        }
    }

    fn encode(&self, tokens: &TokenInterner) -> Result<Value, Failure> {
        match &self.1 {
            Payload::Scalar(scalar) => scalar.as_value(&self.0, tokens),
            Payload::Dictionary(entries) => {
                let mut out = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    out.push((key.as_str().into(), value.encode(tokens)?.into()));
                }
                Ok(Value::Dictionary(out))
            }
        }
    }
}

fn plain(field: &FieldValue) -> Result<&Value, Failure> {
    match field {
        FieldValue::Value(value) => Ok(value),
        _ => Err(Failure::unsupported(
            "list operations are not scalar metadata",
        )),
    }
}

fn split(path: &str) -> Result<(&str, Option<&str>), Failure> {
    if path.contains('.') {
        let (prim, property) =
            PropertyPath::split(path).map_err(|error| Failure::argument(error.to_string()))?;
        Ok((prim, Some(property)))
    } else {
        Ok((path, None))
    }
}

// AOUSD Core §12.2.5: compose dictionaries before reading an entry. Selecting
// a key first also avoids decoding unrelated, potentially unsupported values.
pub(crate) fn read(
    doc: &Document,
    path: &str,
    field: &str,
    key: &str,
) -> Result<Option<LsValue>, Failure> {
    let (path, property) = split(path)?;
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let prim = PrimView::new(scene, crate::navigation::prim(doc, path)?.path());
    let value = if let Some(name) = property {
        let metadata = prim
            .property_metadata(name)
            .ok_or_else(|| Failure::missing("property.not_found", name))?;
        if key.is_empty() {
            metadata.value(field).map(FieldValue::Value)
        } else {
            metadata.value_by_key(field, key)
        }
    } else if key.is_empty() {
        prim.metadata().value(field).map(FieldValue::Value)
    } else {
        prim.metadata().value_by_key(field, key)
    };
    value
        .as_ref()
        .map(|entry| LsValue::snapshot(doc.store(), plain(entry)?, 0))
        .transpose()
}

#[derive(Debug)]
pub(crate) struct Write {
    pub(crate) field: String,
    pub(crate) key: String,
    pub(crate) value: Option<LsValue>,
}

impl Write {
    // Use SchemaEdit's target-local dictionary editing. Copying a composed
    // dictionary into the target would pin all of its weaker opinions.
    pub(crate) fn author(&self, edit: &mut SchemaEdit<'_>, path: &str) -> Result<(), Failure> {
        let (path, property) = split(path)?;
        let prim = PrimEdit::new(edit, path)
            .map_err(|error| {
                Failure::new(INVALID_ARGUMENT, "schema.cannot_edit", error.to_string())
            })?
            .ok_or_else(|| Failure::missing("prim.not_found", path))?;
        let value = self
            .value
            .as_ref()
            .map(|v| v.encode(edit.tokens()))
            .transpose()?;
        let field = &self.field;
        match (property, self.key.as_str(), value) {
            (None, "", Some(v)) => prim.write_metadata(edit, field, v),
            (None, "", None) => prim.clear_metadata(edit, field),
            (None, k, Some(v)) => prim.write_metadata_by_key(edit, field, k, v),
            (None, k, None) => prim.clear_metadata_by_key(edit, field, k),
            (Some(p), "", Some(v)) => prim.write_property_metadata(edit, p, field, v),
            (Some(p), "", None) => prim.clear_property_metadata(edit, p, field),
            (Some(p), k, Some(v)) => prim.write_property_metadata_by_key(edit, p, field, k, v),
            (Some(p), k, None) => prim.clear_property_metadata_by_key(edit, p, field, k),
        }
        .map_err(|error| Failure::new(INVALID_ARGUMENT, "metadata.invalid", error.to_string()))?;
        Ok(())
    }
}

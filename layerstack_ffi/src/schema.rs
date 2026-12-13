// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared schema and property snapshots for the language adapters.

use layerstack::{
    PrimDefinition, PropertyKind, SchemaKind, Time, TokenInterner, ValueSource, Variability,
};

use crate::document::{Document, Failure};

pub(crate) const AUTHORED: u32 = 1;
pub(crate) const SCHEMA_DEFINED: u32 = 2;
pub(crate) const CUSTOM: u32 = 4;
pub(crate) const UNIFORM: u32 = 8;
pub(crate) const HAS_FALLBACK: u32 = 16;

#[derive(Debug)]
pub(crate) struct PropertyInfo {
    pub(crate) name: String,
    pub(crate) type_name: String,
    pub(crate) kind: u32,
    pub(crate) flags: u32,
}

#[derive(Debug, Default)]
pub(crate) struct SchemaInfo {
    pub(crate) type_name: String,
    pub(crate) schema_type: String,
    pub(crate) kind: u32,
    pub(crate) ancestry: Vec<String>,
    pub(crate) applied: Vec<(String, String)>,
    pub(crate) properties: Vec<PropertyInfo>,
}

#[derive(Debug)]
pub(crate) struct ResolvedSource {
    pub(crate) kind: u32,
    pub(crate) has_value: bool,
    pub(crate) seeded_by_fallback: bool,
}

fn schema_kind(kind: SchemaKind) -> (u32, &'static str) {
    match kind {
        SchemaKind::ConcreteTyped => (1, "concreteTyped"),
        SchemaKind::AbstractTyped => (2, "abstractTyped"),
        SchemaKind::SingleApplyApi => (3, "singleApplyApi"),
        SchemaKind::MultipleApplyApi => (4, "multipleApplyApi"),
    }
}

pub(crate) fn property_kind(kind: PropertyKind) -> u32 {
    match kind {
        PropertyKind::Attribute => 1,
        PropertyKind::Relationship => 2,
    }
}

impl SchemaInfo {
    fn add_definition(&mut self, definition: &PrimDefinition, tokens: &TokenInterner) {
        self.ancestry = definition
            .ancestors()
            .iter()
            .map(|&name| tokens.resolve(name).to_owned())
            .collect();
        self.applied = definition
            .applied_schemas()
            .iter()
            .map(|api| {
                (
                    tokens.resolve(api.schema).to_owned(),
                    api.instance.map_or("", |id| tokens.resolve(id)).to_owned(),
                )
            })
            .collect();
    }
}

// AOUSD Core §13.3: native wrappers inspect the same registry and composed
// prim definitions as Rust callers, including mapped types and API instances.
pub(crate) fn catalog(document: &Document) -> Vec<(String, String)> {
    let Some(registry) = document.view().stage().schemas() else {
        return Vec::new();
    };
    let tokens = document.view().store().tokens();
    let mut entries: Vec<_> = registry
        .schemas()
        .map(|schema| {
            let (_, kind) = schema_kind(schema.kind);
            (tokens.resolve(schema.name).to_owned(), kind.to_owned())
        })
        .collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    entries
}

pub(crate) fn definition(document: &Document, name: &str) -> Result<SchemaInfo, Failure> {
    let view = document.view();
    let tokens = view.store().tokens();
    let (registry, definition, kind) = view
        .stage()
        .schemas()
        .and_then(|registry| {
            let name = tokens.lookup(name)?;
            Some((
                registry,
                registry.schema_definition(name)?,
                registry.schema(name)?.kind,
            ))
        })
        .ok_or_else(|| Failure::missing("schema.not_found", name))?;
    let mut info = SchemaInfo {
        type_name: name.to_owned(),
        schema_type: definition
            .type_name()
            .map_or("", |id| tokens.resolve(id))
            .to_owned(),
        kind: schema_kind(kind).0,
        ..SchemaInfo::default()
    };
    info.add_definition(definition, tokens);
    // A catalog entry supplies the complete ancestry, even for an abstract
    // definition. Runtime prim entries use their composed definition.
    if let Some(id) = tokens.lookup(name) {
        info.ancestry = registry
            .ancestors(id)
            .iter()
            .map(|&base| tokens.resolve(base).to_owned())
            .collect();
    }
    info.properties = definition
        .iter_properties()
        .map(|property| {
            let mut flags = SCHEMA_DEFINED;
            if property.variability == Variability::Uniform {
                flags |= UNIFORM;
            }
            if property.fallback.is_some() {
                flags |= HAS_FALLBACK;
            }
            PropertyInfo {
                name: tokens.resolve(property.name).to_owned(),
                type_name: property
                    .type_name
                    .as_ref()
                    .map_or("", layerstack::PropertyType::type_name)
                    .to_owned(),
                kind: property_kind(property.kind),
                flags,
            }
        })
        .collect();
    Ok(info)
}

pub(crate) fn inspect(document: &Document, path: &str) -> Result<SchemaInfo, Failure> {
    let view = document.view();
    let tokens = view.store().tokens();
    let prim = view
        .prim(path)
        .ok_or_else(|| Failure::missing("prim.not_found", path))?;
    let mut info = SchemaInfo {
        type_name: prim.type_name().unwrap_or("").to_owned(),
        schema_type: prim.schema_type_name().unwrap_or("").to_owned(),
        kind: prim
            .schema_type_name_token()
            .and_then(|name| view.stage().schemas()?.schema(name))
            .map_or(0, |schema| schema_kind(schema.kind).0),
        ..SchemaInfo::default()
    };
    if let Some(definition) = prim.definition() {
        info.add_definition(definition, tokens);
    }
    info.properties = prim
        .property_names()
        .into_iter()
        .filter_map(|name| {
            let property = prim.property(name)?;
            let mut flags = 0;
            if property.is_authored() {
                flags |= AUTHORED;
            }
            if property.is_custom() {
                flags |= CUSTOM;
            }
            if let Some(definition) = property.definition() {
                flags |= SCHEMA_DEFINED;
                if definition.fallback.is_some() {
                    flags |= HAS_FALLBACK;
                }
            }
            let kind = property.kind();
            let type_name = if let Some(attr) = property.as_attribute() {
                if attr.variability() == Variability::Uniform {
                    flags |= UNIFORM;
                }
                attr.type_name().unwrap_or("")
            } else {
                flags |= UNIFORM;
                ""
            };
            Some(PropertyInfo {
                name: name.to_owned(),
                type_name: type_name.to_owned(),
                kind: property_kind(kind),
                flags,
            })
        })
        .collect();
    Ok(info)
}

// AOUSD Core §12.3: an authored property declaration can still resolve
// to a schema fallback. Take both observations from the same stage.
pub(crate) fn value_source(
    document: &Document,
    path: &str,
    time: Time,
) -> Result<ResolvedSource, Failure> {
    Ok(summary(explain(document, path, time)?.as_ref()))
}

pub(crate) fn explain<'a>(
    document: &'a Document,
    path: &str,
    time: Time,
) -> Result<Option<layerstack::ValueExplanation<'a, layerstack::Value>>, Failure> {
    let attr = document
        .view()
        .attribute(path)
        .ok_or_else(|| Failure::missing("attribute.not_found", path))?;
    Ok(attr.explain(time))
}

pub(crate) fn summary(
    why: Option<&layerstack::ValueExplanation<'_, layerstack::Value>>,
) -> ResolvedSource {
    let Some(explanation) = why else {
        return ResolvedSource {
            kind: 0,
            has_value: false,
            seeded_by_fallback: false,
        };
    };
    let kind = match explanation.source {
        ValueSource::None => 0,
        ValueSource::Fallback => 1,
        ValueSource::Default => 2,
        ValueSource::TimeSamples { .. } => 3,
        ValueSource::Spline => 4,
        ValueSource::ValueClips => 5,
    };
    ResolvedSource {
        kind,
        has_value: explanation.value.is_some(),
        seeded_by_fallback: explanation.seeded_by_fallback,
    }
}

pub(crate) fn targets(document: &Document, path: &str) -> Result<Vec<(String, String)>, Failure> {
    let view = document.view();
    let store = view.store();
    let relation = view
        .relationship(path)
        .ok_or_else(|| Failure::missing("relationship.not_found", path))?;
    Ok(relation
        .targets()
        .into_iter()
        .map(|target| (target.display(store.paths(), store.tokens()), String::new()))
        .collect())
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Schema definitions read from a generated schema layer.
//!
//! OpenUSD describes its schemas in `generatedSchema.usda` files: one
//! `class` prim per schema, named for it, holding the schema's properties
//! (a typed schema's inherited ones included), its built-ins as
//! `apiSchemas` and its override property names in
//! `customData.apiSchemaOverridePropertyNames`. A multiple-apply schema's
//! names hold [`INSTANCE_NAME_PLACEHOLDER`], and its built-ins name
//! `Other:__INSTANCE_NAME__` (by type) or `Other:__INSTANCE_NAME__:sub`
//! (by named instance). Each schema's kind, base, auto-applies and other
//! plugin metadata live in the plugin's `plugInfo.json` instead, which the caller reads and passes
//! here as [`SchemaDeclaration`]s and
//! [`SchemaRegistryBuilder::auto_apply`](super::SchemaRegistryBuilder::auto_apply)
//! calls.
//!
//! Spec: AOUSD Core §13.1 leaves how schemas are defined to the
//! implementation; this reads OpenUSD's form (`usdGenSchema`,
//! `UsdSchemaRegistry`).

use alloc::{format, string::String, vec::Vec};

use super::{
    INSTANCE_NAME_PLACEHOLDER, PropertyDefinition, PropertyDefinitionFields, SchemaDefinition,
    SchemaKind,
};
use crate::{
    doc::{FieldEntry, FieldValue, Layer, Value},
    interner::{TokenId, TokenInterner},
    path::{Path, PathInterner},
    property::PropertyKind,
};

/// What a schema's plugin declares about it, which a generated schema
/// layer does not hold: its kind, the typed schema it inherits from, and
/// where an applied schema may be applied.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaDeclaration {
    /// The schema's name, which is also its prim's name in the layer.
    pub name: TokenId,
    /// The schema's kind.
    pub kind: SchemaKind,
    /// The typed schema it inherits from, if any: the first of the
    /// `bases` `plugInfo.json` declares, by schema identifier.
    pub parent: Option<TokenId>,
    /// The rest of its `bases`, by schema identifier, in order
    /// ([`SchemaDefinition::additional_bases`]): only a hand-written
    /// `plugInfo.json` declares more than one.
    pub additional_bases: Vec<TokenId>,
    /// `apiSchemaCanOnlyApplyTo` ([`SchemaDefinition::can_only_apply_to`]).
    pub can_only_apply_to: Vec<TokenId>,
    /// `apiSchemaAllowedInstanceNames`
    /// ([`SchemaDefinition::allowed_instance_names`]).
    pub allowed_instance_names: Vec<TokenId>,
    /// The `apiSchemaCanOnlyApplyTo` of each `apiSchemaInstances` entry
    /// ([`SchemaDefinition::instance_can_only_apply_to`]).
    pub instance_can_only_apply_to: Vec<(TokenId, Vec<TokenId>)>,
    /// The type entry's other keys, such as
    /// `providesUsdShadeConnectableAPIBehavior`
    /// ([`SchemaDefinition::plug_info`]).
    pub plug_info: Vec<FieldEntry>,
}

impl SchemaDeclaration {
    /// A schema of `kind` with no parent and no application limits.
    #[must_use]
    pub fn new(name: TokenId, kind: SchemaKind) -> Self {
        Self {
            name,
            kind,
            parent: None,
            additional_bases: Vec::new(),
            can_only_apply_to: Vec::new(),
            allowed_instance_names: Vec::new(),
            instance_can_only_apply_to: Vec::new(),
            plug_info: Vec::new(),
        }
    }
}

/// Why [`read_generated_schema`] could not read a declared schema.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GeneratedSchemaError {
    /// The layer has no root prim named for the declared schema.
    MissingSchema {
        /// The declared schema's name.
        name: TokenId,
    },
}

impl GeneratedSchemaError {
    /// The error in words, the schema named with `tokens`, the interner
    /// [`read_generated_schema`] read with ("no root prim of the layer
    /// defines the declared schema `Tile`"). `Display` writes the same
    /// with ids.
    #[must_use]
    pub fn display<'a>(&'a self, tokens: &'a TokenInterner) -> impl core::fmt::Display + 'a {
        crate::diagnostic::Shown(move |f: &mut core::fmt::Formatter<'_>| {
            self.write(f, Some(tokens))
        })
    }

    fn write(
        &self,
        f: &mut core::fmt::Formatter<'_>,
        tokens: Option<&TokenInterner>,
    ) -> core::fmt::Result {
        match self {
            Self::MissingSchema { name } => write!(
                f,
                "no root prim of the layer defines the declared schema `{}`",
                crate::diagnostic::token(tokens, *name)
            ),
        }
    }
}

impl core::fmt::Display for GeneratedSchemaError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.write(f, None)
    }
}

impl core::error::Error for GeneratedSchemaError {}

/// Reads the definitions of the `declared` schemas from `layer`, a
/// generated schema layer, in declaration order.
///
/// The definitions are [flattened](SchemaDefinition::flattened): each
/// class holds its inherited properties, built-ins and overrides, so the
/// registry composes in no ancestor's, as OpenUSD reads a prim definition
/// from its class alone.
///
/// Built-ins are converted from OpenUSD's template form to the form
/// [`SchemaDefinition::built_ins`] documents (`Other:__INSTANCE_NAME__`
/// becomes `Other`, `Other:__INSTANCE_NAME__:sub` becomes `Other:sub`).
/// Properties named in `apiSchemaOverridePropertyNames` become
/// [`SchemaDefinition::overrides`]; every other property's authored default
/// is its fallback. Property metadata is retained except fields that OpenUSD
/// excludes from runtime schema fallbacks (`customData`, composition arcs,
/// `active`, `instanceable`, `specifier`, `kind`, children, clips, time
/// samples, splines, and connection/target paths).
///
/// # Errors
///
/// [`GeneratedSchemaError::MissingSchema`] when a declared schema has no
/// root prim in `layer`.
pub fn read_generated_schema(
    layer: &Layer,
    declared: &[SchemaDeclaration],
    tokens: &TokenInterner,
    paths: &PathInterner,
) -> Result<Vec<SchemaDefinition>, GeneratedSchemaError> {
    let api_schemas = tokens.intern("apiSchemas");
    let custom_data = tokens.intern("customData");
    declared
        .iter()
        .map(|declaration| {
            let spec = paths
                .lookup(&Path::root().join(&[declaration.name]))
                .and_then(|path| layer.prims.get(&path))
                .ok_or(GeneratedSchemaError::MissingSchema {
                    name: declaration.name,
                })?;
            let mut schema = SchemaDefinition::new(declaration.name, declaration.kind).flattened();
            schema.parent = declaration.parent;
            schema
                .additional_bases
                .clone_from(&declaration.additional_bases);
            schema
                .can_only_apply_to
                .clone_from(&declaration.can_only_apply_to);
            schema
                .allowed_instance_names
                .clone_from(&declaration.allowed_instance_names);
            schema
                .instance_can_only_apply_to
                .clone_from(&declaration.instance_can_only_apply_to);
            schema.plug_info.clone_from(&declaration.plug_info);
            if let Some(FieldValue::TokenListOp(list)) = spec.field(api_schemas) {
                schema.built_ins = list
                    .apply_to(&[])
                    .into_iter()
                    .map(|name| from_template(name, tokens))
                    .collect();
            }
            let overrides = override_names(spec.field(custom_data), tokens);
            for entry in &spec.properties {
                let property = PropertyDefinition::new(
                    entry.name,
                    PropertyDefinitionFields {
                        kind: entry.spec.kind,
                        type_name: entry.spec.type_name.clone(),
                        variability: entry.spec.variability,
                        metadata: entry
                            .spec
                            .metadata
                            .iter()
                            .filter(|field| allowed_metadata(tokens.resolve(field.name)))
                            .cloned()
                            .collect(),
                        fallback: match entry.spec.kind {
                            PropertyKind::Attribute => entry
                                .spec
                                .default
                                .as_ref()
                                .map(|value| value.materialized().clone()),
                            PropertyKind::Relationship => None,
                        },
                    },
                );
                if overrides.contains(&entry.name) {
                    schema.overrides.push(property);
                } else {
                    schema.properties.push(property);
                }
            }
            Ok(schema)
        })
        .collect()
}

/// `name` without the placeholder that follows the schema name in a
/// multiple-apply template's built-in.
fn from_template(name: TokenId, tokens: &TokenInterner) -> TokenId {
    let text = tokens.resolve(name);
    let Some((schema, rest)) = text.split_once(':') else {
        return name;
    };
    let converted: String = if rest == INSTANCE_NAME_PLACEHOLDER {
        String::from(schema)
    } else if let Some(sub) = rest
        .strip_prefix(INSTANCE_NAME_PLACEHOLDER)
        .and_then(|rest| rest.strip_prefix(':'))
    {
        format!("{schema}:{sub}")
    } else {
        return name;
    };
    tokens.intern(converted)
}

/// The names `customData.apiSchemaOverridePropertyNames` lists.
fn override_names(custom_data: Option<&FieldValue>, tokens: &TokenInterner) -> Vec<TokenId> {
    let Some(FieldValue::Value(Value::Dictionary(entries))) = custom_data else {
        return Vec::new();
    };
    let Some(names) = entries
        .iter()
        .find(|(key, _)| &**key == "apiSchemaOverridePropertyNames")
        .and_then(|(_, names)| names.as_value()?.array_ref())
    else {
        return Vec::new();
    };
    names
        .iter()
        .filter_map(|name| match &*name {
            Value::Token(token) => Some(*token),
            Value::String(text) => Some(tokens.intern(&**text)),
            _ => None,
        })
        .collect()
}

/// Runtime and generator-only fields have no schema metadata fallback.
/// OpenUSD `UsdSchemaRegistry::IsDisallowedField`; Core §13.3.2.4.
fn allowed_metadata(name: &str) -> bool {
    !matches!(
        name,
        "customData"
            | "inheritPaths"
            | "payload"
            | "references"
            | "specializes"
            | "variantSelection"
            | "variantSetNames"
            | "active"
            | "instanceable"
            | "timeSamples"
            | "spline"
            | "connectionPaths"
            | "targetPaths"
            | "specifier"
            | "kind"
            | "clips"
            | "clipSets"
            | "primChildren"
            | "propertyChildren"
            | "variantChildren"
            | "variantSetChildren"
            | "connectionChildren"
            | "relationshipTargetChildren"
    )
}

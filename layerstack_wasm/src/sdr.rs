// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader nodes (`layerstack_schemas::sdr`): the native registry behind
//! the wrapper's `ShaderNodeRegistry`, and the records of its nodes.
//!
//! The registry is a Rust [`Registry`] the wrapper holds through a
//! [`ShaderNodeRegistry`] handle and frees when it is disposed, so a Rust
//! check linked into the module reads the nodes the host registered,
//! overrides included. Nodes enter it natively and in bulk: the nodes of
//! a stock OpenUSD install, the `MaterialX` standard library (read with
//! the attribute table the package ships beside the module), a stage's
//! shader definitions, a `MaterialX` document's `<nodedef>`s, the node a
//! source asset defines for a shader's request, or nodes a caller
//! describes by their header, property definitions and metadata, from
//! which Rust derives the rest ([`ShaderNode::new`]). Lookups return the
//! records of the nodes they find, never the whole library.
//!
//! Structured arguments (node descriptions, source keys) cross as an
//! [`Input`]: a list of texts and a list of numbers, read in the order the
//! wrapper writes them. A described property's default is a value in a
//! slot of an [`EditBatch`].
//!
//! OpenUSD: `SdrRegistry`, `SdrShaderNode`, `SdrShaderProperty`,
//! `UsdShadeNodeDefAPI::GetShaderNodeForShadingSystem`.

use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};
use core::mem::discriminant;

use layerstack::{ArrayRef, PropertyType, TokenInterner, Value};
use layerstack_mtlx::{
    MtlxDocument, MtlxOptions,
    sdr::{DocumentNodeIssue, DocumentShaderNodes, ShaderNodeOptions},
};
use layerstack_schemas::{
    assets::AssetReference,
    materialx::MaterialXAttributes,
    sdr::{
        AssetIdentity, DefaultValue, ImplementationAsset, NodeKey, NodeOrigin, RegistryUpdate,
        SdrMetadata, SdrOption, ShaderDefinitionIssue, ShaderDefinitionOptions, ShaderDefinitions,
        ShaderImplementation, ShaderNode, ShaderNodeHeader, ShaderNodeLookup,
        ShaderNodeRegistry as Registry, ShaderProperty, ShaderPropertyDef, ShaderPropertyType,
        SourceAssetRequest, SourceKey, Version, VersionFilter, parse_shader_definition_for,
        parse_shader_definitions, shader_source_requests, usd_lux, usd_shaders,
    },
    usd_shade::Shader,
};
use wasm_bindgen::prelude::*;

use crate::{
    edit::EditBatch,
    error::Error,
    schemas::{path_text, property_text},
    stage::{Stage, check_prim_path},
    value,
    wire::Wire,
};

/// The texts and numbers of a structured argument, read in order.
///
/// Reads never fail: one past either list's end reads empty (and a count
/// is held to the texts left, as every counted item reads one) and marks
/// the argument short, which [`Input::finish`] reports. A short argument
/// is a wrapper bug; reading on keeps each reader free of early returns.
struct Input {
    texts: vec::IntoIter<String>,
    numbers: vec::IntoIter<f64>,
    short: bool,
}

/// `number` as a count, an index or a kind. The cast saturates: a
/// negative, fractional or huge one is a wrapper bug that reads short.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the wrapper writes whole numbers; others saturate"
)]
fn whole(number: f64) -> usize {
    number as usize
}

/// A structured argument that ends early: a wrapper bug.
fn malformed() -> Error {
    Error::new("argument.invalid", "a malformed shader node argument")
}

/// A node a caller describes, as [`Input::described`] reads it: each
/// property with the batch slot of its default (negative for none).
struct Described {
    header: ShaderNodeHeader,
    metadata: SdrMetadata,
    collections: Vec<Arc<str>>,
    pages_shown_if: SdrMetadata,
    properties: Vec<(ShaderPropertyDef, f64)>,
}

impl Input {
    fn new(texts: Vec<String>, numbers: Vec<f64>) -> Self {
        Self {
            texts: texts.into_iter(),
            numbers: numbers.into_iter(),
            short: false,
        }
    }

    /// `argument.invalid` when a read ran past the argument's end.
    fn finish(&self) -> Result<(), Error> {
        if self.short { Err(malformed()) } else { Ok(()) }
    }

    fn text(&mut self) -> String {
        match self.texts.next() {
            Some(text) => text,
            None => {
                self.short = true;
                String::new()
            }
        }
    }

    fn name(&mut self) -> Arc<str> {
        Arc::from(self.text())
    }

    fn number(&mut self) -> f64 {
        match self.numbers.next() {
            Some(number) => number,
            None => {
                self.short = true;
                0.0
            }
        }
    }

    fn count(&mut self) -> usize {
        let count = whole(self.number());
        if count > self.texts.len() {
            self.short = true;
            return self.texts.len();
        }
        count
    }

    fn flag(&mut self) -> bool {
        self.number() != 0.0
    }

    /// A flag, then the text when it is set.
    fn optional(&mut self) -> Option<Arc<str>> {
        if self.flag() { Some(self.name()) } else { None }
    }

    /// A count, then that many texts.
    fn names(&mut self) -> Vec<Arc<str>> {
        let count = self.count();
        (0..count).map(|_| self.name()).collect()
    }

    /// A count, then that many key and value texts.
    fn metadata(&mut self) -> SdrMetadata {
        let mut metadata = SdrMetadata::new();
        for _ in 0..self.count() {
            let key = self.name();
            metadata.insert(key, self.name());
        }
        metadata
    }

    /// `[kind, …]`: 0 for no recorded origin, 1 a file (`uri`), 2 a
    /// bundled library (`library`, `version`, `relativePath`).
    fn origin(&mut self) -> NodeOrigin {
        match whole(self.number()) {
            1 => NodeOrigin::File { uri: self.name() },
            2 => NodeOrigin::Bundled {
                library: self.name(),
                version: self.name(),
                relative_path: self.name(),
            },
            _ => NodeOrigin::Unrecorded,
        }
    }

    /// `assetPath, authoringLayer?, anchoredIdentifier?, subIdentifier?,
    /// shadingSystem, sdrMetadata`.
    fn asset_request(&mut self) -> SourceAssetRequest {
        let asset_path = self.text();
        let authoring_layer = self.optional();
        let anchored_identifier = self.optional();
        let sub_identifier = self.optional();
        let shading_system = self.name();
        SourceAssetRequest {
            asset: AssetReference {
                asset_path,
                source: None,
            },
            authoring_layer,
            anchored_identifier,
            sub_identifier,
            shading_system,
            sdr_metadata: self.metadata(),
        }
    }

    /// A flag (set for source code), then the asset request's fields, or
    /// `sourceCode, shadingSystem, sdrMetadata`.
    fn source_key(&mut self) -> SourceKey {
        if !self.flag() {
            return self.asset_request().key();
        }
        let source_code = self.name();
        let shading_system = self.name();
        SourceKey::Code {
            source_code,
            shading_system,
            sdr_metadata: self.metadata(),
        }
    }

    /// A node of `registry`: a flag (set for a source key), then the
    /// source key, or `identifier, shadingSystem`; `None` when the registry
    /// holds no such node.
    fn node<'r>(&mut self, registry: &'r Registry) -> Option<&'r Arc<ShaderNode>> {
        if self.flag() {
            registry.node_by_source(&self.source_key())
        } else {
            let identifier = self.text();
            registry.node(&identifier, &self.text())
        }
    }

    /// A described node: `identifier, shadingSystem, name?, function,
    /// version?, isDefaultVersion, definitionUri, implementationUri,
    /// sourceCode, origin, implementationAsset?, metadata, collections,
    /// pagesShownIf, properties`, its implementation asset a flag then
    /// `assetPath, authoringLayer?, anchoredIdentifier?`, each property
    /// `name, type, isOutput, arraySize, defaultSlot (-1 for none),
    /// metadata, hints, options`.
    fn described(&mut self) -> Described {
        let identifier = self.name();
        let mut header = ShaderNodeHeader::new(identifier, self.name());
        if let Some(name) = self.optional() {
            header.name = name;
        }
        header.function = self.name();
        if let Some(version) = self.optional() {
            header.version = Version::parse(&version);
        }
        if self.flag() {
            header.version = header.version.as_default();
        }
        header.definition_uri = self.name();
        header.implementation_uri = self.name();
        header.source_code = self.name();
        header.origin = self.origin();
        if self.flag() {
            header.implementation_asset = Some(ImplementationAsset {
                asset_path: self.name(),
                authoring_layer: self.optional(),
                anchored_identifier: self.optional(),
            });
        }
        let metadata = self.metadata();
        let collections = self.names();
        let pages_shown_if = self.metadata();
        let mut properties = Vec::new();
        for _ in 0..self.count() {
            let name = self.name();
            let ty = ShaderPropertyType::parse(&self.text());
            let property = if self.flag() {
                ShaderPropertyDef::output(name, ty)
            } else {
                ShaderPropertyDef::input(name, ty)
            };
            let property = property.with_array_size(whole(self.number()));
            let slot = self.number();
            let metadata = self.metadata();
            let hints = self.metadata();
            let mut options = Vec::new();
            for _ in 0..self.count() {
                let name = self.name();
                options.push(SdrOption {
                    name,
                    value: self.name(),
                });
            }
            let property = property
                .with_metadata(metadata)
                .with_hints(hints)
                .with_options(options);
            properties.push((property, slot));
        }
        Described {
            header,
            metadata,
            collections,
            pages_shown_if,
            properties,
        }
    }

    /// The node [`Self::described`] reads, its defaults from `batch`'s
    /// slots, tokens as a definition holds them ([`DefaultValue`]).
    ///
    /// # Errors
    ///
    /// `argument.invalid` for a malformed argument; a default's `value.*`
    /// error.
    fn shader_node(
        &mut self,
        batch: &EditBatch,
        tokens: &TokenInterner,
    ) -> Result<ShaderNode, Error> {
        let described = self.described();
        self.finish()?;
        let mut properties = Vec::with_capacity(described.properties.len());
        for (property, slot) in described.properties {
            properties.push(if slot < 0.0 {
                property
            } else {
                let input = batch.values.get(whole(slot)).ok_or_else(malformed)?;
                property.with_default(detached(value::decode(input, tokens)?, tokens))
            });
        }
        Ok(
            ShaderNode::new(described.header, properties, described.metadata)
                .with_collections(described.collections)
                .with_pages_shown_if(described.pages_shown_if),
        )
    }
}

/// `value` as a definition's default: a token, alone or in a `token[]`,
/// as the text it stands for ([`DefaultValue::Token`],
/// [`DefaultValue::Tokens`]).
fn detached(value: Value, tokens: &TokenInterner) -> DefaultValue {
    let text = |token| Arc::from(tokens.resolve(token));
    let value = match value {
        Value::Token(token) => return DefaultValue::Token(text(token)),
        value => value,
    };
    let holds_tokens = |array: &ArrayRef<'_>| match array {
        ArrayRef::Typed(typed) if typed.is_empty() => {
            matches!(typed.element_kind(), Value::Token(_))
        }
        array => array.iter().all(|item| matches!(*item, Value::Token(_))),
    };
    match value.array_ref().filter(holds_tokens) {
        Some(array) => DefaultValue::Tokens(
            array
                .iter()
                .filter_map(|item| match *item {
                    Value::Token(token) => Some(text(token)),
                    _ => None,
                })
                .collect(),
        ),
        None => DefaultValue::Value(value),
    }
}

/// `items` as a list of texts.
fn texts(items: &[Arc<str>]) -> Wire {
    Wire::List(items.iter().map(|item| Wire::text(&**item)).collect())
}

/// Metadata as `[key, value, key, value, …]`, in key order.
fn pairs(metadata: &SdrMetadata) -> Wire {
    let mut items = Vec::with_capacity(metadata.len() * 2);
    for (key, value) in metadata.iter() {
        items.push(Wire::text(key));
        items.push(Wire::text(value));
    }
    Wire::List(items)
}

/// A list beginning with the text `tag`.
fn tagged(tag: &str, mut fields: Vec<Wire>) -> Wire {
    fields.insert(0, Wire::text(tag));
    Wire::List(fields)
}

/// Whether `value` is a value of `ty`, so its record may name it so.
fn holds(value: &Value, ty: &PropertyType) -> bool {
    let scalar = ty.default_scalar();
    let same = |item: &Value| discriminant(item) == discriminant(scalar);
    match value.array_ref() {
        Some(ArrayRef::Typed(typed)) if typed.is_empty() => {
            ty.is_array() && same(&typed.element_kind())
        }
        Some(array) => ty.is_array() && array.iter().all(|item| same(&item)),
        None => !ty.is_array() && same(value),
    }
}

/// The value record of `value`, `null` for none.
fn default_record(
    value: Option<&Value>,
    ty: Option<&PropertyType>,
    tokens: &TokenInterner,
) -> Result<Wire, Error> {
    let Some(value) = value else {
        return Ok(Wire::Null);
    };
    // A default OpenUSD leaves unconformed (an `int2` for a `bool[]`) is
    // named by its own type.
    let named = ty
        .filter(|ty| holds(value, ty))
        .map(PropertyType::type_name);
    Ok(value::encode(value, named, tokens)?.unwrap_or(Wire::Null))
}

/// `[name, type, isOutput, arraySize, isDynamicArray, tupleSize,
/// sdfType, hasSdfType, sdfDefault, sdrDefault, label, help, page,
/// widget, isConnectable, validConnectionTypes, isAssetIdentifier,
/// isDefaultInput, implementationName, metadata, hints, options]`: the
/// defaults value records or `null`, the options `[name, value, …]`.
fn property_record(property: &ShaderProperty, tokens: &TokenInterner) -> Result<Wire, Error> {
    let sdf_type = property.sdf_type();
    let sdf_default = property.sdf_default_value(tokens);
    let count = |n: usize| Wire::Number(n as f64);
    let mut options = Vec::with_capacity(property.options().len() * 2);
    for option in property.options() {
        options.push(Wire::text(&*option.name));
        options.push(Wire::text(&*option.value));
    }
    Ok(Wire::List(vec![
        Wire::text(property.name()),
        Wire::text(property.ty().as_str()),
        Wire::Bool(property.is_output()),
        count(property.array_size()),
        Wire::Bool(property.is_dynamic_array()),
        Wire::Number(f64::from(property.tuple_size())),
        Wire::text(sdf_type.sdf_type().type_name()),
        Wire::Bool(sdf_type.has_sdf_type()),
        default_record(sdf_default.as_ref(), Some(sdf_type.sdf_type()), tokens)?,
        default_record(property.default_value(), None, tokens)?,
        Wire::text(property.label()),
        Wire::text(property.help()),
        Wire::text(property.page()),
        Wire::text(property.widget()),
        Wire::Bool(property.is_connectable()),
        texts(&property.valid_connection_types()),
        Wire::Bool(property.is_asset_identifier()),
        Wire::Bool(property.is_default_input()),
        Wire::text(property.implementation_name()),
        pairs(property.metadata()),
        pairs(property.hints()),
        Wire::List(options),
    ]))
}

/// `[identifier, version, isDefaultVersion, name, function, shadingSystem,
/// context, definitionUri, implementationUri, sourceCode, origin,
/// implementationAsset, metadata, collections, pagesShownIf, role,
/// departments, pages, openPages, primvars, additionalPrimvarProperties,
/// implementationName, properties, sourceKey]`: the version as text
/// (`null` when invalid); the origin `null`, `[uri]` or `[library,
/// version, relativePath]`; the implementation asset `null` or
/// `[assetPath, authoringLayer, anchoredIdentifier]`; the properties
/// inputs first; the source key the node is registered under, when it was
/// found by one.
#[inline(never)]
fn node_record(
    node: &ShaderNode,
    source: Option<&SourceKey>,
    tokens: &TokenInterner,
) -> Result<Wire, Error> {
    let version = node.version();
    let origin = match node.origin() {
        NodeOrigin::File { uri } => Wire::List(vec![Wire::text(&**uri)]),
        NodeOrigin::Bundled {
            library,
            version,
            relative_path,
        } => Wire::List(vec![
            Wire::text(&**library),
            Wire::text(&**version),
            Wire::text(&**relative_path),
        ]),
        _ => Wire::Null,
    };
    let asset = node.implementation_asset().map_or(Wire::Null, |asset| {
        Wire::List(vec![
            Wire::text(&*asset.asset_path),
            Wire::text_or_null(asset.authoring_layer.as_deref()),
            Wire::text_or_null(asset.anchored_identifier.as_deref()),
        ])
    });
    let properties = node
        .properties()
        .iter()
        .map(|property| property_record(property, tokens))
        .collect::<Result<_, _>>()?;
    Ok(Wire::List(vec![
        Wire::text(node.identifier()),
        if version.is_valid() {
            Wire::Text(version.text())
        } else {
            Wire::Null
        },
        Wire::Bool(version.is_default()),
        Wire::text(node.name()),
        Wire::text(node.function()),
        Wire::text(node.shading_system()),
        Wire::text(node.context()),
        Wire::text(node.definition_uri()),
        Wire::text(node.implementation_uri()),
        Wire::text(node.source_code()),
        origin,
        asset,
        pairs(node.metadata()),
        texts(node.collections()),
        pairs(node.pages_shown_if()),
        Wire::text(node.role()),
        texts(&node.departments()),
        texts(node.pages()),
        texts(&node.open_pages()),
        texts(node.primvars()),
        texts(node.additional_primvar_properties()),
        Wire::text(node.implementation_name()),
        Wire::List(properties),
        source.map_or(Wire::Null, source_record),
    ]))
}

/// The node records of `nodes`.
fn node_records<'n>(
    nodes: impl Iterator<Item = &'n ShaderNode>,
    tokens: &TokenInterner,
) -> Result<Wire, Error> {
    nodes
        .map(|node| node_record(node, None, tokens))
        .collect::<Result<_, _>>()
        .map(Wire::List)
}

/// `["sourceAsset", assetPath, authoringLayer, subIdentifier,
/// shadingSystem, sdrMetadata, anchoredIdentifier]` (each but the shading
/// system and metadata `null` when absent) or `["sourceCode", sourceCode,
/// shadingSystem, sdrMetadata]`: a source key, an anchored asset's without
/// its authored path and layer.
fn source_record(key: &SourceKey) -> Wire {
    match key {
        SourceKey::Asset {
            asset,
            sub_identifier,
            shading_system,
            sdr_metadata,
        } => {
            let (asset_path, authoring_layer, anchored) = match asset {
                AssetIdentity::Anchored(identifier) => (None, None, Some(&**identifier)),
                AssetIdentity::Authored {
                    asset_path,
                    authoring_layer,
                } => (Some(&**asset_path), authoring_layer.as_deref(), None),
            };
            asset_record(
                asset_path,
                authoring_layer,
                anchored,
                sub_identifier.as_deref(),
                shading_system,
                sdr_metadata,
            )
        }
        SourceKey::Code {
            source_code,
            shading_system,
            sdr_metadata,
        } => tagged(
            "sourceCode",
            vec![
                Wire::text(&**source_code),
                Wire::text(&**shading_system),
                pairs(sdr_metadata),
            ],
        ),
        _ => Wire::Null,
    }
}

/// The record of a source-asset request, laid out as [`source_record`]
/// lays out a key.
/// The record of a source-asset or source-code `implementation`
/// ([`request_record`], [`source_record`]); `null` for an identifier.
pub(crate) fn implementation_record(implementation: &ShaderImplementation) -> Wire {
    match implementation {
        ShaderImplementation::SourceAsset(request) => request_record(request),
        ShaderImplementation::SourceCode(request) => source_record(&request.key()),
        _ => Wire::Null,
    }
}

fn request_record(request: &SourceAssetRequest) -> Wire {
    asset_record(
        Some(&request.asset.asset_path),
        request.authoring_layer.as_deref(),
        request.anchored_identifier.as_deref(),
        request.sub_identifier.as_deref(),
        &request.shading_system,
        &request.sdr_metadata,
    )
}

fn asset_record(
    asset_path: Option<&str>,
    authoring_layer: Option<&str>,
    anchored: Option<&str>,
    sub_identifier: Option<&str>,
    shading_system: &str,
    sdr_metadata: &SdrMetadata,
) -> Wire {
    tagged(
        "sourceAsset",
        vec![
            Wire::text_or_null(asset_path),
            Wire::text_or_null(authoring_layer),
            Wire::text_or_null(sub_identifier),
            Wire::text(shading_system),
            pairs(sdr_metadata),
            Wire::text_or_null(anchored),
        ],
    )
}

/// `[added, replaced, removed, unchanged, overridden, conflicts]`: the
/// keys as `[identifier, shadingSystem, …]`, each conflict `[registered,
/// rejected, message]`.
fn update_record(update: &RegistryUpdate, tokens: &TokenInterner) -> Result<Wire, Error> {
    let keys = |keys: &[NodeKey]| {
        let mut items = Vec::with_capacity(keys.len() * 2);
        for key in keys {
            items.push(Wire::text(&*key.identifier));
            items.push(Wire::text(&*key.shading_system));
        }
        Wire::List(items)
    };
    let conflicts = update
        .conflicts
        .iter()
        .map(|duplicate| {
            Ok(Wire::List(vec![
                node_record(&duplicate.registered, None, tokens)?,
                node_record(&duplicate.rejected, None, tokens)?,
                Wire::Text(duplicate.to_string()),
            ]))
        })
        .collect::<Result<_, Error>>()?;
    Ok(Wire::List(vec![
        keys(&update.added),
        keys(&update.replaced),
        keys(&update.removed),
        keys(&update.unchanged),
        keys(&update.overridden),
        Wire::List(conflicts),
    ]))
}

/// `[kind, message, …]` for each issue: `noNodes` and `invalidIdentifier`
/// with the prim path; `unresolvedSourceAsset` with the attribute path,
/// asset path and anchoring error; `unsupportedType` and
/// `primvarPropertyNotString` with the attribute path;
/// `missingDefinition` with the name (`null` for none).
fn definition_issues(stage: &Stage, issues: &[ShaderDefinitionIssue]) -> Wire {
    let store = stage.document().store();
    Wire::List(
        issues
            .iter()
            .map(|issue| {
                let (kind, fields) = match issue {
                    ShaderDefinitionIssue::NoNodes { prim } => {
                        ("noNodes", vec![path_text(store, *prim)])
                    }
                    ShaderDefinitionIssue::InvalidIdentifier { prim } => {
                        ("invalidIdentifier", vec![path_text(store, *prim)])
                    }
                    ShaderDefinitionIssue::UnresolvedSourceAsset {
                        attribute,
                        asset_path,
                        error,
                    } => (
                        "unresolvedSourceAsset",
                        vec![
                            property_text(store, *attribute),
                            Wire::text(asset_path.as_str()),
                            Wire::Text(error.to_string()),
                        ],
                    ),
                    ShaderDefinitionIssue::UnsupportedType { attribute } => {
                        ("unsupportedType", vec![property_text(store, *attribute)])
                    }
                    ShaderDefinitionIssue::PrimvarPropertyNotString { attribute } => (
                        "primvarPropertyNotString",
                        vec![property_text(store, *attribute)],
                    ),
                    ShaderDefinitionIssue::MissingDefinition { name } => (
                        "missingDefinition",
                        vec![Wire::text_or_null(name.as_deref())],
                    ),
                    _ => ("other", Vec::new()),
                };
                let mut record = vec![
                    Wire::text(kind),
                    Wire::Text(issue.display(store).to_string()),
                ];
                record.extend(fields);
                Wire::List(record)
            })
            .collect(),
    )
}

/// `[kind, message, …]` for each issue: `unknownInherit` with the
/// `<nodedef>` and the inherit it names, `cyclicInherit` with the
/// `<nodedef>`, `missingDefinition` with the name (`null` for none),
/// `olderVersion` with the document's version.
fn document_issues(issues: &[DocumentNodeIssue]) -> Wire {
    Wire::List(
        issues
            .iter()
            .map(|issue| {
                let (kind, fields) = match issue {
                    DocumentNodeIssue::UnknownInherit { node_def, inherit } => (
                        "unknownInherit",
                        vec![Wire::text(node_def.as_str()), Wire::text(inherit.as_str())],
                    ),
                    DocumentNodeIssue::CyclicInherit { node_def } => {
                        ("cyclicInherit", vec![Wire::text(node_def.as_str())])
                    }
                    DocumentNodeIssue::MissingDefinition { name } => (
                        "missingDefinition",
                        vec![Wire::text_or_null(name.as_deref())],
                    ),
                    DocumentNodeIssue::OlderVersion { version } => {
                        ("olderVersion", vec![Wire::text(version.as_str())])
                    }
                    _ => ("other", Vec::new()),
                };
                let mut record = vec![Wire::text(kind), Wire::Text(issue.to_string())];
                record.extend(fields);
                Wire::List(record)
            })
            .collect(),
    )
}

/// The `MaterialX` document `text`, read from `uri`, with the included
/// documents `includes` (the text of the include `hrefs[i]` is
/// `includes[i]`, an `href` as the including document authors it) merged
/// into it (`resolve_includes_with`). What was not given, at any depth, is
/// the read's `unresolved_includes` ([`unresolved_record`]).
///
/// # Errors
///
/// `argument.invalid` for a document or include that is not `MaterialX`,
/// or includes that form a cycle.
fn read_document(
    text: &str,
    uri: &str,
    hrefs: &[String],
    includes: &[String],
) -> Result<MtlxDocument, Error> {
    let invalid =
        |error: layerstack_mtlx::MtlxError| Error::new("argument.invalid", error.to_string());
    let mut document = layerstack_mtlx::parse_mtlx(text).map_err(invalid)?;
    document.source_uri = Some(uri.to_string());
    layerstack_mtlx::resolve_includes_with(&mut document, &MtlxOptions::default(), |include| {
        Ok(hrefs
            .iter()
            .position(|given| given == include.href)
            .and_then(|at| includes.get(at))
            .map(|text| layerstack_mtlx::Included::new(include.href, text.as_str())))
    })
    .map_err(invalid)?;
    Ok(document)
}

/// `[document, href, …]`: each include not given, with the document that
/// includes it (`DocumentShaderNodes::unresolved_includes`).
fn unresolved_record(read: &DocumentShaderNodes) -> Wire {
    let mut items = Vec::with_capacity(read.unresolved_includes.len() * 2);
    for include in &read.unresolved_includes {
        items.push(Wire::text_or_null(include.document.as_deref()));
        items.push(Wire::text(&*include.href));
    }
    Wire::List(items)
}

/// The `MaterialX` options with `primary_uv_name` (`st` when `None`).
fn materialx_options(primary_uv_name: Option<String>) -> ShaderNodeOptions {
    let options = ShaderNodeOptions::default();
    match primary_uv_name {
        Some(name) => options.with_primary_uv_name(name),
        None => options,
    }
}

/// `[nodes, unresolvedIncludes, issues]` of a `MaterialX` document's
/// `<nodedef>`s (`layerstack_mtlx::shader_nodes`), read as
/// [`read_document`] reads it: the record
/// `layerstack.materialxDocumentShaderNodes` decodes.
pub(crate) fn materialx_document_shader_nodes(
    text: &str,
    uri: &str,
    hrefs: &[String],
    includes: &[String],
    primary_uv_name: Option<String>,
) -> Result<Wire, Error> {
    let document = read_document(text, uri, hrefs, includes)?;
    let read = layerstack_mtlx::shader_nodes(&document, &materialx_options(primary_uv_name));
    Ok(Wire::List(vec![
        node_records(read.nodes.iter(), &TokenInterner::default())?,
        unresolved_record(&read),
        document_issues(&read.issues),
    ]))
}

impl Stage {
    /// The stage's shader definitions (`parse_shader_definitions`), or the
    /// one `request` names (`parse_shader_definition_for`): named by
    /// `definition_uri` and `discovery_type` (the root layer and its
    /// extension when `None`), their source assets anchored to the layers
    /// that author them as the stage's document locates them
    /// (`StageDocument::layer_locations`) when `anchor` is set.
    fn read_shader_definitions(
        &self,
        definition_uri: Option<&str>,
        discovery_type: Option<&str>,
        anchor: bool,
        request: Option<&SourceAssetRequest>,
    ) -> ShaderDefinitions {
        let scene = self.scene();
        let locations = self.document().layer_locations();
        let mut options = ShaderDefinitionOptions::new();
        if let Some(uri) = definition_uri {
            options = options.with_definition_uri(uri);
        }
        if let Some(discovery_type) = discovery_type {
            options = options.with_discovery_type(discovery_type);
        }
        if anchor {
            options = options.anchored_by(&locations);
        }
        match request {
            Some(request) => parse_shader_definition_for(&scene, request, &options),
            None => parse_shader_definitions(&scene, &options),
        }
    }

    /// `[nodes, issues]` for the stage's shader definitions, as
    /// [`Self::read_shader_definitions`] reads them: the record
    /// `stage.shaderDefinitions` decodes.
    pub(crate) fn shader_definitions(
        &self,
        definition_uri: Option<&str>,
        discovery_type: Option<&str>,
        anchor: bool,
    ) -> Result<Wire, Error> {
        let parsed = self.read_shader_definitions(definition_uri, discovery_type, anchor, None);
        Ok(Wire::List(vec![
            node_records(parsed.nodes.iter(), self.document().store().tokens())?,
            definition_issues(self, &parsed.issues),
        ]))
    }

    /// What the `Shader` at `path` names for `shading_system`
    /// ([`Self::implementation`]): `["identifier", identifier]`, a
    /// source-asset request ([`request_record`]) or source-code request
    /// ([`source_record`]), or `null` for no implementation;
    /// `["missingPrim"]` when no prim is there and `["notShader"]` when it
    /// is not a `Shader`.
    ///
    /// # Errors
    ///
    /// `path.invalid`.
    pub(crate) fn shader_implementation(
        &self,
        path: &str,
        shading_system: &str,
    ) -> Result<Wire, Error> {
        Ok(match self.shader_at(path)? {
            Ok(shader) => match self.implementation(&shader, shading_system) {
                Some(ShaderImplementation::Identifier(identifier)) => {
                    tagged("identifier", vec![Wire::text(&*identifier)])
                }
                Some(ShaderImplementation::SourceAsset(request)) => request_record(&request),
                Some(ShaderImplementation::SourceCode(request)) => source_record(&request.key()),
                _ => Wire::Null,
            },
            Err(miss) => miss,
        })
    }

    /// `[[shader, sourceType, request], …]`: every source the stage's
    /// shaders name ([`shader_source_requests`]), each request a
    /// source-asset ([`request_record`]) or source-code
    /// ([`source_record`]) record, its asset anchored as
    /// [`Self::implementation`] anchors it: the key a host registers the
    /// node it parses under, and that a validation run looks up.
    pub(crate) fn shader_source_requests(&self) -> Wire {
        let scene = self.scene();
        let locations = self.document().layer_locations();
        let store = self.document().store();
        Wire::List(
            shader_source_requests(&scene)
                .into_iter()
                .filter_map(|request| {
                    let record = match request.implementation.anchored_by(&locations) {
                        ShaderImplementation::SourceAsset(asset) => request_record(&asset),
                        ShaderImplementation::SourceCode(code) => source_record(&code.key()),
                        _ => return None,
                    };
                    Some(Wire::List(vec![
                        path_text(store, request.shader),
                        Wire::text(&*request.source_type),
                        record,
                    ]))
                })
                .collect(),
        )
    }

    /// What `shader` names for `shading_system`
    /// (`Shader::implementation`), a source asset anchored to the layer
    /// that authors it as the stage's document locates the layer, which
    /// keys it as OpenUSD's resolved path does (`AssetIdentity`).
    fn implementation(
        &self,
        shader: &Shader<'_>,
        shading_system: &str,
    ) -> Option<ShaderImplementation> {
        let implementation = shader.implementation(shading_system)?;
        Some(implementation.anchored_by(&self.document().layer_locations()))
    }

    /// The `Shader` at `path`, or the `["missingPrim"]` or `["notShader"]`
    /// record of why there is none.
    fn shader_at(&self, path: &str) -> Result<Result<Shader<'_>, Wire>, Error> {
        check_prim_path(path)?;
        let scene = self.scene();
        let Some(at) = scene
            .prim_path(path)
            .filter(|&at| scene.view().prim(at).is_some())
        else {
            return Ok(Err(tagged("missingPrim", Vec::new())));
        };
        Ok(Shader::get(&scene, at).ok_or_else(|| tagged("notShader", Vec::new())))
    }
}

/// A caller-owned collection of shader nodes, looked up by identifier,
/// name, function and source: the native object behind the TypeScript
/// `ShaderNodeRegistry`, holding a Rust
/// [`layerstack_schemas::sdr::ShaderNodeRegistry`].
///
/// Each node a call returns is a node record (`node_record`), decoded by
/// the wrapper; a call returns only the nodes it found.
///
/// OpenUSD: `SdrRegistry`, owned by the caller rather than the process.
#[wasm_bindgen]
#[derive(Debug, Default)]
pub struct ShaderNodeRegistry {
    /// Shared with a validation run while it reads the nodes
    /// ([`Self::shared`]); edits copy it only if a run still holds it,
    /// which none does once its call returns.
    registry: Arc<Registry>,
    /// The interner the records' token defaults are written with.
    tokens: TokenInterner,
}

impl ShaderNodeRegistry {
    /// The Rust registry, for a Rust check linked into the module.
    #[must_use]
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The registry, shared with a validation run
    /// (`ValidationContext::with_shader_nodes`), not copied.
    pub(crate) fn shared(&self) -> Arc<Registry> {
        Arc::clone(&self.registry)
    }

    fn record(&self, node: Option<&Arc<ShaderNode>>) -> Result<Wire, Error> {
        node.map_or(Ok(Wire::Null), |node| node_record(node, None, &self.tokens))
    }

    fn update(&self, update: &RegistryUpdate) -> Result<JsValue, JsValue> {
        Ok(update_record(update, &self.tokens)?.into())
    }

    /// Makes `nodes` the registered nodes of `provider`, the document
    /// they were read from ([`Registry::reload`]).
    ///
    /// # Errors
    ///
    /// `argument.invalid` when `provider` is empty: a document read
    /// without a name is no provider to reload.
    fn reload_provider(
        &mut self,
        provider: &str,
        nodes: Vec<ShaderNode>,
    ) -> Result<RegistryUpdate, Error> {
        if provider.is_empty() {
            return Err(Error::new(
                "argument.invalid",
                "the nodes have no provider to reload: name the document they come from",
            ));
        }
        Ok(Arc::make_mut(&mut self.registry).reload(provider, nodes))
    }

    /// The record [`Self::define`] returns.
    fn define_wire(
        &mut self,
        operation: &str,
        batch: &EditBatch,
        texts: Vec<String>,
        numbers: Vec<f64>,
    ) -> Result<Wire, Error> {
        let mut input = Input::new(texts, numbers);
        let tokens = &self.tokens;
        let wire = match operation {
            "register" => {
                let node = input.shader_node(batch, tokens)?;
                Arc::make_mut(&mut self.registry)
                    .register(node)
                    .map_err(|duplicate| {
                        Error::new("shader_node.duplicate", duplicate.to_string())
                    })?;
                Wire::Null
            }
            "replace" => {
                let node = input.shader_node(batch, tokens)?;
                let replaced = Arc::make_mut(&mut self.registry).replace(node);
                self.record(replaced.as_ref())?
            }
            "registerAll" | "reload" => {
                let provider = (operation == "reload").then(|| input.text());
                let nodes = (0..input.count())
                    .map(|_| input.shader_node(batch, tokens))
                    .collect::<Result<Vec<_>, _>>()?;
                let update = match provider {
                    Some(provider) => self.reload_provider(&provider, nodes)?,
                    None => Arc::make_mut(&mut self.registry).register_all(nodes),
                };
                update_record(&update, &self.tokens)?
            }
            "registerSource" => {
                let key = input.source_key();
                let node = input.shader_node(batch, tokens)?;
                // The displaced node keeps its key, as `nodeBySource` gives it.
                match Arc::make_mut(&mut self.registry).register_source(key.clone(), node) {
                    Some(replaced) => node_record(&replaced, Some(&key), tokens)?,
                    None => Wire::Null,
                }
            }
            _ => return Err(Error::new("argument.invalid", "an unknown operation")),
        };
        Ok(wire)
    }

    /// Registers the node `read` holds for `key`: `[node, …fields]`, the
    /// node `null` when there is none.
    fn register_read(
        &mut self,
        key: SourceKey,
        node: Option<ShaderNode>,
        fields: Vec<Wire>,
    ) -> Result<JsValue, JsValue> {
        let record = match node {
            Some(node) => {
                let node = Arc::new(node);
                let record = node_record(&node, Some(&key), &self.tokens)?;
                Arc::make_mut(&mut self.registry).register_source(key, node);
                record
            }
            None => Wire::Null,
        };
        let mut items = vec![record];
        items.extend(fields);
        Ok(Wire::List(items).into())
    }
}

#[wasm_bindgen]
impl ShaderNodeRegistry {
    /// An empty registry.
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of nodes registered by key (not by source).
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn size(&self) -> u32 {
        u32::try_from(self.registry.len()).unwrap_or(u32::MAX)
    }

    /// Registers the nodes a stock OpenUSD install registers
    /// ([`Registry::openusd`]); returns the update record.
    ///
    /// # Errors
    ///
    /// None in practice: every built-in default encodes.
    #[wasm_bindgen(js_name = registerOpenUsd)]
    pub fn register_openusd(&mut self) -> Result<JsValue, JsValue> {
        // The nodes `Registry::openusd` holds, registered here.
        let mut nodes = usd_shaders();
        nodes.extend(usd_lux());
        let update = Arc::make_mut(&mut self.registry).register_all(nodes);
        self.update(&update)
    }

    /// Registers every `MaterialX` standard-library node
    /// (`layerstack_mtlx::standard_shader_nodes_with`), with the library's
    /// attributes from `attributes`, the table the package ships beside
    /// the module (`materialx_attributes.txt`), and the primary UV set
    /// `primary_uv_name` (`st` when `None`); returns the update record.
    ///
    /// # Errors
    ///
    /// `data.invalid` when `attributes` is not this build's table
    /// (`MaterialXAttributes::parse`).
    #[wasm_bindgen(js_name = registerMaterialXStandardLibrary)]
    pub fn register_materialx_standard_library(
        &mut self,
        attributes: &[u8],
        primary_uv_name: Option<String>,
    ) -> Result<JsValue, JsValue> {
        let table = MaterialXAttributes::parse(attributes)
            .map_err(|error| Error::new("data.invalid", error.to_string()))?;
        let nodes = layerstack_mtlx::standard_shader_nodes_with(
            &table,
            &materialx_options(primary_uv_name),
        );
        let update = Arc::make_mut(&mut self.registry).register_all(nodes);
        self.update(&update)
    }

    /// Registers nodes the caller describes (`Input::shader_node`), their
    /// defaults in `batch`'s slots, by `operation`:
    /// - `register`: one node; returns `null`;
    /// - `replace`: one node, an override; returns the override it
    ///   replaced, or `null`;
    /// - `registerAll`: a count, then the nodes; returns the update;
    /// - `reload`: a provider, a count, then the nodes; returns the update;
    /// - `registerSource`: a source key (`Input::source_key`), then the
    ///   node; returns the node it replaced, or `null`.
    ///
    /// # Errors
    ///
    /// `shader_node.duplicate` when `register` finds its key taken, with
    /// both nodes' origins in the message; `argument.invalid` for an
    /// unknown operation or an empty provider; a default's `value.*`
    /// error.
    pub fn define(
        &mut self,
        operation: &str,
        batch: &EditBatch,
        texts: Vec<String>,
        numbers: Vec<f64>,
    ) -> Result<JsValue, JsValue> {
        Ok(self.define_wire(operation, batch, texts, numbers)?.into())
    }

    /// Reads the shader definitions of `stage` as `stage.shaderDefinitions`
    /// does and makes them the registered nodes of their definition file,
    /// the provider ([`Registry::reload`]): `[update, issues]`.
    ///
    /// # Errors
    ///
    /// `argument.invalid` when the definitions have no definition URI.
    #[wasm_bindgen(js_name = reloadShaderDefinitions)]
    pub fn reload_shader_definitions(
        &mut self,
        stage: &Stage,
        definition_uri: Option<String>,
        discovery_type: Option<String>,
        anchor: bool,
    ) -> Result<JsValue, JsValue> {
        let parsed = stage.read_shader_definitions(
            definition_uri.as_deref(),
            discovery_type.as_deref(),
            anchor,
            None,
        );
        let provider = match &parsed.origin {
            NodeOrigin::File { uri } => uri.clone(),
            _ => Arc::from(""),
        };
        let update = self.reload_provider(&provider, parsed.nodes)?;
        Ok(Wire::List(vec![
            update_record(&update, &self.tokens)?,
            definition_issues(stage, &parsed.issues),
        ])
        .into())
    }

    /// Reads a `MaterialX` document's `<nodedef>`s as
    /// `materialx_document_shader_nodes` does and makes them the
    /// registered nodes of the document, `uri`, the provider of its
    /// includes' too ([`Registry::reload`]): `[update, unresolvedIncludes,
    /// issues]`.
    ///
    /// # Errors
    ///
    /// `argument.invalid` as `read_document`, or for an empty `uri`.
    #[wasm_bindgen(js_name = reloadMaterialXDocument)]
    pub fn reload_materialx_document(
        &mut self,
        text: &str,
        uri: &str,
        hrefs: Vec<String>,
        includes: Vec<String>,
        primary_uv_name: Option<String>,
    ) -> Result<JsValue, JsValue> {
        let document = read_document(text, uri, &hrefs, &includes)?;
        let read = layerstack_mtlx::shader_nodes(&document, &materialx_options(primary_uv_name));
        let unresolved = unresolved_record(&read);
        let update = self.reload_provider(uri, read.nodes)?;
        Ok(Wire::List(vec![
            update_record(&update, &self.tokens)?,
            unresolved,
            document_issues(&read.issues),
        ])
        .into())
    }

    /// Parses the node the source-asset request in `texts` and `numbers`
    /// (`Input::asset_request`) names in `stage`, the USD shader
    /// definitions its asset holds (`parse_shader_definition_for`), and
    /// registers it under the request's key: `[node, issues]`.
    #[wasm_bindgen(js_name = registerShaderDefinitionFor)]
    pub fn register_shader_definition_for(
        &mut self,
        texts: Vec<String>,
        numbers: Vec<f64>,
        stage: &Stage,
        definition_uri: Option<String>,
        discovery_type: Option<String>,
        anchor: bool,
    ) -> Result<JsValue, JsValue> {
        let mut input = Input::new(texts, numbers);
        let request = input.asset_request();
        input.finish()?;
        let parsed = stage.read_shader_definitions(
            definition_uri.as_deref(),
            discovery_type.as_deref(),
            anchor,
            Some(&request),
        );
        let issues = definition_issues(stage, &parsed.issues);
        self.register_read(request.key(), parsed.nodes.into_iter().next(), vec![issues])
    }

    /// Parses the node the source-asset request in `texts` and `numbers`
    /// names in a `MaterialX` document, read as `read_document` reads it
    /// (`layerstack_mtlx::shader_node_for`), and registers it under the
    /// request's key: `[node, unresolvedIncludes, issues]`.
    #[wasm_bindgen(js_name = registerMaterialXNodeFor)]
    #[allow(
        clippy::too_many_arguments,
        reason = "the flat arguments of one export"
    )]
    pub fn register_materialx_node_for(
        &mut self,
        texts: Vec<String>,
        numbers: Vec<f64>,
        text: &str,
        uri: &str,
        hrefs: Vec<String>,
        includes: Vec<String>,
        primary_uv_name: Option<String>,
    ) -> Result<JsValue, JsValue> {
        let mut input = Input::new(texts, numbers);
        let request = input.asset_request();
        input.finish()?;
        let document = read_document(text, uri, &hrefs, &includes)?;
        let read: DocumentShaderNodes = layerstack_mtlx::shader_node_for(
            &document,
            &request,
            &materialx_options(primary_uv_name),
        );
        let fields = vec![unresolved_record(&read), document_issues(&read.issues)];
        self.register_read(request.key(), read.nodes.into_iter().next(), fields)
    }

    /// Removes the node `identifier` of `shading_system`
    /// ([`Registry::remove`]), or only its override when `override_only`
    /// is set ([`Registry::remove_override`]); returns the node removed,
    /// or `null`.
    ///
    /// # Errors
    ///
    /// None in practice.
    pub fn remove(
        &mut self,
        identifier: &str,
        shading_system: &str,
        override_only: bool,
    ) -> Result<JsValue, JsValue> {
        let removed = if override_only {
            Arc::make_mut(&mut self.registry).remove_override(identifier, shading_system)
        } else {
            Arc::make_mut(&mut self.registry).remove(identifier, shading_system)
        };
        Ok(self.record(removed.as_ref())?.into())
    }

    /// The node registered for the source key in `texts` and `numbers`
    /// (`Input::source_key`), removing it when `remove` is set; returns
    /// it, or `null`.
    ///
    /// # Errors
    ///
    /// `argument.invalid` for a malformed key.
    pub fn source(
        &mut self,
        remove: bool,
        texts: Vec<String>,
        numbers: Vec<f64>,
    ) -> Result<JsValue, JsValue> {
        let mut input = Input::new(texts, numbers);
        let key = input.source_key();
        input.finish()?;
        let record = if remove {
            let removed = Arc::make_mut(&mut self.registry).remove_source(&key);
            removed
                .map(|node| node_record(&node, Some(&key), &self.tokens))
                .transpose()?
        } else {
            self.registry
                .node_by_source(&key)
                .map(|node| node_record(node, Some(&key), &self.tokens))
                .transpose()?
        };
        Ok(record.unwrap_or(Wire::Null).into())
    }

    /// Every node registered by source, as node records carrying their
    /// keys, in registration order.
    ///
    /// # Errors
    ///
    /// None in practice.
    pub fn sources(&self) -> Result<JsValue, JsValue> {
        let records = self
            .registry
            .sources()
            .map(|(key, node)| node_record(node, Some(key), &self.tokens))
            .collect::<Result<_, _>>()?;
        Ok(Wire::List(records).into())
    }

    /// The nodes `query` finds, as node records:
    /// - `identifier`: the node `text` of the first of `systems` that
    ///   defines it, of any system when `systems` is empty
    ///   ([`Registry::node_by_identifier`]);
    /// - `identifierAll`: every node `text` ([`Registry::nodes_by_identifier`]);
    /// - `name`: the node named `text` that the version filter admits, of
    ///   the first of `systems` that has one ([`Registry::node_by_name`]);
    /// - `nameAll`: every node named `text` it admits
    ///   ([`Registry::nodes_by_name`]);
    /// - `function`: every node of the function `text` (any when `None`)
    ///   it admits ([`Registry::nodes_by_function`]);
    /// - `all`: every node.
    ///
    /// The version filter admits every version when `all_versions` is
    /// set, else only default ones ([`VersionFilter`]).
    ///
    /// # Errors
    ///
    /// `argument.invalid` for an unknown query.
    pub fn find(
        &self,
        query: &str,
        text: Option<String>,
        systems: Vec<String>,
        all_versions: bool,
    ) -> Result<JsValue, JsValue> {
        let filter = if all_versions {
            VersionFilter::AllVersions
        } else {
            VersionFilter::DefaultOnly
        };
        let text = text.as_deref();
        let name = text.unwrap_or_default();
        let priority: Vec<&str> = systems.iter().map(String::as_str).collect();
        let registry = &self.registry;
        let found: Vec<&Arc<ShaderNode>> = match query {
            "identifier" => registry
                .node_by_identifier(name, &priority)
                .into_iter()
                .collect(),
            "identifierAll" => registry.nodes_by_identifier(name).collect(),
            "name" => registry
                .node_by_name(name, &priority, filter)
                .into_iter()
                .collect(),
            "nameAll" => registry.nodes_by_name(name, filter).collect(),
            "function" => registry.nodes_by_function(text, filter).collect(),
            "all" => registry.nodes().collect(),
            _ => return Err(Error::new("argument.invalid", "an unknown query").into()),
        };
        Ok(node_records(found.into_iter().map(|node| &**node), &self.tokens)?.into())
    }

    /// The sorted, distinct texts `query` lists: `identifiers` of the
    /// nodes of `function` (any when `None`) that the version filter
    /// admits ([`Registry::identifiers`]), their `names` (every version,
    /// [`Registry::names`]), or the `shadingSystems` of every node.
    #[must_use]
    pub fn list(&self, query: &str, function: Option<String>, all_versions: bool) -> Vec<String> {
        let filter = if all_versions {
            VersionFilter::AllVersions
        } else {
            VersionFilter::DefaultOnly
        };
        let function = function.as_deref();
        let items = match query {
            "identifiers" => self.registry.identifiers(function, filter),
            "names" => self.registry.names(function),
            _ => self.registry.shading_systems(),
        };
        items.into_iter().map(String::from).collect()
    }

    /// The node the `Shader` at `path` of `stage` names for
    /// `shading_system`, its source asset anchored as the stage's document
    /// locates its layers ([`Registry::node_for_implementation`]):
    /// `["found", node]`
    /// (the node carrying its source key when found by one),
    /// `["unknownIdentifier", identifier]`, `["unavailableInSystem",
    /// identifier, requested, availableSystems]`, an unregistered
    /// source-asset or source-code request as `["unregisteredAsset",
    /// request]` (as `request_record` lays it out) or `["unregisteredCode", request]`,
    /// `["noImplementation"]`, `["missingPrim"]` or `["notShader"]`.
    ///
    /// # Errors
    ///
    /// `path.invalid`.
    #[wasm_bindgen(js_name = nodeForShader)]
    pub fn node_for_shader(
        &self,
        stage: &Stage,
        path: &str,
        shading_system: &str,
    ) -> Result<JsValue, JsValue> {
        let shader = match stage.shader_at(path)? {
            Ok(shader) => shader,
            Err(miss) => return Ok(miss.into()),
        };
        let Some(implementation) = stage.implementation(&shader, shading_system) else {
            return Ok(tagged("noImplementation", Vec::new()).into());
        };
        let key = implementation.source_key();
        let lookup = self
            .registry
            .node_for_implementation(implementation, shading_system);
        let wire = match lookup {
            ShaderNodeLookup::Found(node) => tagged(
                "found",
                vec![node_record(node, key.as_ref(), &self.tokens)?],
            ),
            ShaderNodeLookup::UnknownIdentifier { identifier } => {
                tagged("unknownIdentifier", vec![Wire::text(&*identifier)])
            }
            ShaderNodeLookup::UnavailableInSystem {
                identifier,
                requested,
                available_systems,
            } => tagged(
                "unavailableInSystem",
                vec![
                    Wire::text(&*identifier),
                    Wire::text(&*requested),
                    texts(&available_systems),
                ],
            ),
            ShaderNodeLookup::UnregisteredAsset(request) => {
                tagged("unregisteredAsset", vec![request_record(&request)])
            }
            ShaderNodeLookup::UnregisteredCode(request) => {
                tagged("unregisteredCode", vec![source_record(&request.key())])
            }
            _ => tagged("noImplementation", Vec::new()),
        };
        Ok(wire.into())
    }

    /// Whether an output can connect to an input
    /// ([`ShaderProperty::can_connect_to`], with the input's USD
    /// encoding): `texts` and `numbers` name the output's node
    /// (`Input::node`) and its output, then the input's node and its
    /// input. The nodes are the registry's, as lookups find them now (an
    /// override over its key's registered node): a snapshot is not sent
    /// back.
    ///
    /// # Errors
    ///
    /// `argument.invalid` when the registry holds no such node, or the
    /// node no such property.
    #[wasm_bindgen(js_name = canConnect)]
    pub fn can_connect(&self, texts: Vec<String>, numbers: Vec<f64>) -> Result<bool, JsValue> {
        let mut input = Input::new(texts, numbers);
        let mut property = |output: bool| {
            let node = input.node(&self.registry);
            let name = input.text();
            let node = node?;
            if output {
                node.output(&name)
            } else {
                node.input(&name)
            }
        };
        let (output, target) = (property(true), property(false));
        input.finish()?;
        match (output, target) {
            (Some(output), Some(target)) => Ok(target.can_connect_to(output)),
            _ => Err(Error::new(
                "argument.invalid",
                "the registry holds no such node, or the node no such property",
            )
            .into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::{
        string::{String, ToString},
        vec,
        vec::Vec,
    };

    use layerstack::TokenInterner;
    use layerstack_schemas::sdr::ShaderNodeRegistry as Registry;

    use super::{ShaderNodeRegistry, materialx_document_shader_nodes};
    use crate::edit::EditBatch;
    use crate::schemas::tests::{open, show};
    use crate::wire::Wire;

    /// The table the package ships beside the module, which the module
    /// does not embed.
    const ATTRIBUTES: &[u8] =
        include_bytes!("../../layerstack_schemas/src/materialx/attributes.txt");

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| String::from(*item)).collect()
    }

    #[test]
    fn records_carry_the_derived_property_values() {
        let registry = Registry::openusd();
        let surface = registry.node("UsdPreviewSurface", "glslfx").unwrap();
        let record = show(&super::node_record(surface, None, &TokenInterner::default()).unwrap());
        // `[name, type, isOutput, arraySize, isDynamicArray, tupleSize, sdfType,
        // hasSdfType, sdfDefault, sdrDefault, …]`.
        assert!(
            record.contains(
                "[diffuseColor, color, false, 0, false, 0, color3f, true, [color3f, t, [0.18"
            ),
            "{record}"
        );
        // The origin is the bundled file, the implementation asset as authored.
        assert!(
            record.contains("[usdShaders, ")
                && record.contains("resources/shaders/shaderDefs.usda]"),
            "{record}"
        );
    }

    #[test]
    fn materialx_nodes_read_the_attribute_table_they_are_given() {
        let mut registry = ShaderNodeRegistry::new();
        let update = alloc::sync::Arc::make_mut(&mut registry.registry).register_all(
            layerstack_mtlx::standard_shader_nodes_with(
                &layerstack_schemas::materialx::MaterialXAttributes::parse(ATTRIBUTES).unwrap(),
                &super::materialx_options(None),
            ),
        );
        assert!(update.conflicts.is_empty());
        let disney = registry
            .registry
            .node("ND_disney_principled", "mtlx")
            .unwrap();
        let record = show(&super::node_record(disney, None, &registry.tokens).unwrap());
        // `ior`'s `value`, `uiname`, `uifolder` and soft range.
        assert!(
            record.contains("[ior, float, false, 0, false, 0, float, true, [float, s, 1.5], [float, s, 1.5], IOR, , Transmission, "),
            "{record}"
        );
        assert!(
            record.contains("[uisoftmax, 3.0, uisoftmin, 1.0]"),
            "{record}"
        );

        let mut edited = ATTRIBUTES.to_vec();
        edited.truncate(edited.len() - 2);
        let error = layerstack_schemas::materialx::MaterialXAttributes::parse(&edited).unwrap_err();
        assert!(error.to_string().contains("truncated or edited"), "{error}");
    }

    #[test]
    fn described_nodes_derive_their_values_and_refuse_a_taken_key() {
        let mut batch = EditBatch::new();
        let slot = batch.value_numbers(String::from("float"), vec![0.25]);
        // As `Input::shader_node` reads it: a `Glow` of `glslfx` from
        // `studio.usda`, with a role, a label and a collection, an input
        // `strength` defaulting to 0.25 and an output `out`.
        let node = |label: &str| {
            (
                texts(&[
                    "Glow",
                    "glslfx",
                    "",
                    "",
                    "",
                    "",
                    "studio.usda",
                    "role",
                    "texture",
                    "label",
                    label,
                    "studio",
                    "strength",
                    "float",
                    "out",
                    "color",
                ]),
                vec![
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    2.0,
                    1.0,
                    0.0,
                    2.0,
                    0.0,
                    0.0,
                    f64::from(slot),
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    -1.0,
                    0.0,
                    0.0,
                    0.0,
                ],
            )
        };
        let mut registry = ShaderNodeRegistry::new();
        let (texts, numbers) = node("Glow");
        assert_eq!(
            registry.define_wire("register", &batch, texts, numbers),
            Ok(Wire::Null)
        );
        let glow = registry
            .registry
            .node("Glow", "glslfx")
            .expect("registered");
        assert_eq!((glow.role(), glow.label()), ("texture", "Glow"));
        assert_eq!(glow.collections(), &[alloc::sync::Arc::from("studio")]);
        assert_eq!(
            glow.input("strength")
                .and_then(|input| input.default_value()),
            Some(&layerstack::Value::Float(0.25))
        );

        let (texts, numbers) = node("Again");
        let error = registry
            .define_wire("register", &batch, texts, numbers)
            .unwrap_err();
        assert_eq!(error.code, "shader_node.duplicate");
        assert_eq!(
            error.message.matches("`studio.usda`").count(),
            2,
            "{}",
            error.message
        );
        // An override hides the registered node; a second one returns
        // the first.
        for previous in ["null", "[Glow, null, false, Glow, "] {
            let (texts, numbers) = node("Again");
            let replaced = show(
                &registry
                    .define_wire("replace", &batch, texts, numbers)
                    .unwrap(),
            );
            assert!(replaced.starts_with(previous), "{replaced}");
        }
        assert_eq!(
            registry.registry.node("Glow", "glslfx").unwrap().label(),
            "Again"
        );
    }

    #[test]
    fn shaders_name_their_implementation() {
        let stage = open(
            r#"#usda 1.0
def Shader "Surface"
{
    uniform token info:id = "UsdPreviewSurface"
}
def Shader "Texture"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:sourceAsset = @ramp.osl@
}
def Xform "Group"
{
}
"#,
        );
        let at =
            |path: &str| -> String { show(&stage.shader_implementation(path, "osl").unwrap()) };
        assert_eq!(at("/Surface"), "[identifier, UsdPreviewSurface]");
        assert!(
            at("/Texture").starts_with("[sourceAsset, ramp.osl, "),
            "{}",
            at("/Texture")
        );
        assert_eq!(at("/Gone"), "[missingPrim]");
        assert_eq!(at("/Group"), "[notShader]");
    }

    #[test]
    fn document_nodes_merge_the_includes_given() {
        let record = |hrefs: &[&str], includes: &[&str]| {
            show(
                &materialx_document_shader_nodes(
                    r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="base.mtlx" />
  <nodedef name="ND_glow" node="glow" inherit="ND_base">
    <output name="out" type="color3" />
  </nodedef>
</materialx>"#,
                    "glow.mtlx",
                    &texts(hrefs),
                    &texts(includes),
                    None,
                )
                .unwrap(),
            )
        };
        let alone = record(&[], &[]);
        assert!(
            alone.contains("[glow.mtlx, base.mtlx], [[unknownInherit, "),
            "{alone}"
        );
        let merged = record(
            &["base.mtlx"],
            &[r#"<materialx version="1.39">
  <nodedef name="ND_base" node="base">
    <input name="strength" type="float" value="0.5" />
    <output name="out" type="color3" />
  </nodedef>
</materialx>"#],
        );
        assert!(merged.ends_with(", [], []]"), "{merged}");
        assert!(merged.contains("[strength, float, false"), "{merged}");
    }

    #[test]
    fn defaults_are_named_by_their_own_type() {
        let stage = open(
            r#"#usda 1.0
def Shader "Flags"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @flags.glslfx@
    bool[] inputs:flags = [1, 0]
    token inputs:mode = "linear"
}
"#,
        );
        let definitions = show(
            &stage
                .shader_definitions(Some("defs.usda"), None, false)
                .unwrap(),
        );
        // OpenUSD 26.11 conforms `[1, 0]` to the `int2` of Sdr's `int[2]`,
        // not back to `bool[]`.
        assert!(
            definitions
                .contains("[flags, int, false, 2, false, 0, bool[], true, [int2, t, [1, 0]]"),
            "{definitions}"
        );
        assert!(
            definitions
                .contains("[mode, string, false, 0, false, 0, token, true, [token, s, linear]"),
            "{definitions}"
        );
    }
}

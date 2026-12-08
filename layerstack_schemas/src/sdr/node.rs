// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shader nodes.
//!
//! OpenUSD: `SdrShaderNode` (`pxr/usd/sdr/shaderNode.cpp`).

use super::metadata::{Normalize, SdrMetadata, normalize, stoi};
use super::property::{
    ShaderProperty, ShaderPropertyDef, ShaderPropertyType, keys as property_keys,
};
use super::version::Version;
use alloc::{sync::Arc, vec::Vec};

/// The named node metadata keys.
///
/// OpenUSD: `SdrNodeMetadata` (`pxr/usd/sdr/shaderNodeMetadata.h`).
pub mod keys {
    /// `category`: a grouping of nodes, such as a `MaterialX` node's type
    /// (deprecated in OpenUSD).
    pub const CATEGORY: &str = "category";
    /// `domain`: `rendering` (the default) or `general`.
    pub const DOMAIN: &str = "domain";
    /// `subdomain`: such as `shading`, `lighting` or `filtering`.
    pub const SUBDOMAIN: &str = "subdomain";
    /// `context`: where the node is used, such as `pattern`, `surface` or
    /// `light`.
    pub const CONTEXT: &str = "context";
    /// `role`: what the node does, such as `texture` or `field`.
    pub const ROLE: &str = "role";
    /// `targetRenderer`: the renderer the node is for.
    pub const TARGET_RENDERER: &str = "targetRenderer";
    /// `collections`: the collections the node belongs to, a list with no
    /// text form ([`ShaderNode::collections`](super::ShaderNode::collections)).
    pub const COLLECTIONS: &str = "collections";
    /// `departments`: `|`-separated departments (deprecated in OpenUSD).
    pub const DEPARTMENTS: &str = "departments";
    /// `help`: a description.
    pub const HELP: &str = "help";
    /// `label`: the name to show users.
    pub const LABEL: &str = "label";
    /// `pages`: `|`-separated pages (deprecated in OpenUSD; derived from the
    /// properties instead).
    pub const PAGES: &str = "pages";
    /// `openPages`: `|`-separated pages to show expanded.
    pub const OPEN_PAGES: &str = "openPages";
    /// `pagesShownIf`: per page, an expression under which to show it, a
    /// map with no text form
    /// ([`ShaderNode::pages_shown_if`](super::ShaderNode::pages_shown_if)).
    pub const PAGES_SHOWN_IF: &str = "pagesShownIf";
    /// `primvars`: `|`-separated primvars the node reads; `$input` names an
    /// input whose value is one.
    pub const PRIMVARS: &str = "primvars";
    /// `__SDR__implementationName`: the node's name in its implementation.
    pub const IMPLEMENTATION_NAME: &str = "__SDR__implementationName";
    /// `__SDR__target`: the target the node is for (deprecated in OpenUSD).
    pub const TARGET: &str = "__SDR__target";
    /// `sdrUsdEncodingVersion`: the mapping from Sdr to USD types its
    /// properties use; `-1` (the default) for the current one.
    pub const SDR_USD_ENCODING_VERSION: &str = "sdrUsdEncodingVersion";
    /// `sdrDefinitionNameFallbackPrefix`.
    pub const SDR_DEFINITION_NAME_FALLBACK_PREFIX: &str = "sdrDefinitionNameFallbackPrefix";
}

/// Where a shader node's definition comes from: for diagnostics, and to
/// tell which nodes a definition file provides when it is read again.
///
/// It is provenance, not a location to load: a node's
/// [`ShaderNode::definition_uri`] is that, and is empty for a bundled node
/// ([`Self::Bundled`]), which no installation path names on every
/// platform.
///
/// OpenUSD has no such value: a node's definition URI is the resolved
/// path of the file its discovery plugin found, in the installation for a
/// plugin's own nodes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NodeOrigin {
    /// Not recorded, as for a node a caller describes in code.
    #[default]
    Unrecorded,
    /// Read from the definition file or document `uri`, as its reader
    /// named it.
    File {
        /// The file or document.
        uri: Arc<str>,
    },
    /// Bundled with this build: made from the file `relative_path` of
    /// `library` at `version`.
    Bundled {
        /// The library or plugin, such as `MaterialX` or `usdShaders`.
        library: Arc<str>,
        /// Its version, such as `1.39.5`.
        version: Arc<str>,
        /// The file within it, `/`-separated, such as
        /// `libraries/stdlib/stdlib_defs.mtlx`.
        relative_path: Arc<str>,
    },
}

impl core::fmt::Display for NodeOrigin {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unrecorded => f.write_str("an unrecorded origin"),
            Self::File { uri } => write!(f, "`{uri}`"),
            Self::Bundled {
                library,
                version,
                relative_path,
            } => write!(f, "`{relative_path}` of the bundled {library} {version}"),
        }
    }
}

/// The source asset that implements a node, as its definition names it.
///
/// OpenUSD defines a node from a USD shader definition only when its
/// source asset resolves, and keeps only the resolved path. Nothing is
/// read here, so the asset is kept as authored, with the layer that
/// authors it and, when a resolver anchored it, the identifier made; that
/// identifier says where to look for the asset, not that it exists.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ImplementationAsset {
    /// The composed asset path, before resolution.
    pub asset_path: Arc<str>,
    /// The identifier of the layer whose opinion authors it; `None` when
    /// the layer has none or the asset is not authored in a layer.
    pub authoring_layer: Option<Arc<str>>,
    /// The identifier a resolver anchored the asset path to; `None` when it
    /// was not anchored.
    pub anchored_identifier: Option<Arc<str>>,
}

/// The facts about a shader node other than its properties and metadata,
/// as its parser determines them; pass it to [`ShaderNode::new`].
///
/// OpenUSD: the leading arguments of the `SdrShaderNode` constructor.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShaderNodeHeader {
    /// The identifier the registry knows the node by, unique within its
    /// shading system: each version of a node has its own (`mix_2`).
    pub identifier: Arc<str>,
    /// The version.
    pub version: Version,
    /// The name, shared by every version of the node.
    pub name: Arc<str>,
    /// The function (formerly the family): what the node computes, shared
    /// by its variants.
    pub function: Arc<str>,
    /// The shading system (formerly the source type) the node is defined
    /// for, such as `glslfx`, `mtlx` or `USD`.
    pub shading_system: Arc<str>,
    /// Where the node is defined; empty when it was not read from a file.
    pub definition_uri: Arc<str>,
    /// Where the node's implementation is; empty when it has none.
    pub implementation_uri: Arc<str>,
    /// The node's source code, for a node defined by it.
    pub source_code: Arc<str>,
    /// Where the definition comes from.
    pub origin: NodeOrigin,
    /// The source asset that implements the node, as its definition names
    /// it, when the parser read one; [`Self::implementation_uri`] is
    /// what it resolves to.
    pub implementation_asset: Option<ImplementationAsset>,
}

impl ShaderNodeHeader {
    /// A node `identifier` of `shading_system`, named by its identifier,
    /// with no version, function, URIs or source code.
    #[must_use]
    pub fn new(identifier: impl Into<Arc<str>>, shading_system: impl Into<Arc<str>>) -> Self {
        let identifier = identifier.into();
        Self {
            name: identifier.clone(),
            identifier,
            version: Version::INVALID,
            function: Arc::from(""),
            shading_system: shading_system.into(),
            definition_uri: Arc::from(""),
            implementation_uri: Arc::from(""),
            source_code: Arc::from(""),
            origin: NodeOrigin::Unrecorded,
            implementation_asset: None,
        }
    }
}

/// A shader node's interface: its inputs and outputs, with their types,
/// defaults and UI metadata, and the node's own metadata.
///
/// A parser builds it with [`ShaderNode::new`], from the node's
/// [`ShaderNodeHeader`], its property definitions and its metadata in
/// legacy text form. [`ShaderNode::new`] makes the derivations OpenUSD's
/// `SdrShaderNode` constructor makes, so a node built from the same parse
/// reads the same:
///
/// - inputs and outputs keep the parser's order;
/// - [`Self::pages`] are the distinct pages of the properties, in order;
/// - [`Self::primvars`] come from the `primvars` metadata, whose `$input`
///   items name string inputs ([`Self::additional_primvar_properties`]);
///   other `$` items are dropped;
/// - a property tagged `vstruct`, or named by another's
///   `vstructMemberOf`, becomes a virtual struct;
/// - a node `sdrUsdEncodingVersion` other than `-1` sets how every
///   property maps to a USD type;
/// - `domain` defaults to `rendering` and `sdrUsdEncodingVersion` to `-1`
///   in [`Self::metadata`], as OpenUSD's legacy metadata reports them.
///
/// A node with no properties is not valid ([`Self::is_valid`]): OpenUSD's
/// parsers return such a node when parsing fails.
///
/// Two named metadata items have no text form: `collections`, a list, and
/// `pagesShownIf`, a map from page to expression. OpenUSD's legacy text
/// map cannot hold either (its typed metadata drops such text as a coding
/// error, and its legacy view leaves them out), so [`Self::new`] drops
/// them from the text metadata, and a parser that has them gives them
/// typed: [`Self::with_collections`], [`Self::with_pages_shown_if`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderNode {
    header: ShaderNodeHeader,
    properties: Vec<ShaderProperty>,
    metadata: SdrMetadata,
    primvars: Vec<Arc<str>>,
    primvar_properties: Vec<Arc<str>>,
    pages: Vec<Arc<str>>,
    collections: Vec<Arc<str>>,
    pages_shown_if: SdrMetadata,
}

impl ShaderNode {
    /// The node `header` describes, with `properties` and `metadata`.
    ///
    /// Two properties of the same kind should not share a name: lookups by
    /// name find the first.
    #[must_use]
    pub fn new(
        header: ShaderNodeHeader,
        properties: Vec<ShaderPropertyDef>,
        mut metadata: SdrMetadata,
    ) -> Self {
        normalize(&mut metadata, |key| match key {
            keys::SDR_USD_ENCODING_VERSION => Some(Normalize::Int { fallback: -1 }),
            // `SdrTokenVec` and `SdrTokenMap` items: text does not cast to them.
            keys::COLLECTIONS | keys::PAGES_SHOWN_IF => Some(Normalize::Dropped),
            _ => None,
        });
        if !metadata.contains(keys::DOMAIN) {
            metadata.insert(keys::DOMAIN, "rendering");
        }
        if !metadata.contains(keys::SDR_USD_ENCODING_VERSION) {
            metadata.insert(keys::SDR_USD_ENCODING_VERSION, "-1");
        }
        let mut node = Self {
            header,
            properties: properties
                .into_iter()
                .map(ShaderProperty::from_def)
                .collect(),
            metadata,
            primvars: Vec::new(),
            primvar_properties: Vec::new(),
            pages: Vec::new(),
            collections: Vec::new(),
            pages_shown_if: SdrMetadata::new(),
        };
        // `_InitializePrimvars`.
        for primvar in node.metadata.list(keys::PRIMVARS) {
            // `TfStringTrimLeft` drops every leading `$`.
            match primvar
                .starts_with('$')
                .then(|| primvar.trim_start_matches('$'))
            {
                Some(input) => {
                    if node
                        .input(input)
                        .is_some_and(|input| *input.ty() == ShaderPropertyType::String)
                    {
                        node.primvar_properties.push(Arc::from(input));
                    }
                }
                None => node.primvars.push(primvar),
            }
        }
        // `_ComputePages`.
        for property in &node.properties {
            if !node.pages.iter().any(|page| **page == *property.page()) {
                node.pages.push(Arc::from(property.page()));
            }
        }
        // `_PostProcessProperties`.
        let encoding = node
            .metadata
            .get(keys::SDR_USD_ENCODING_VERSION)
            .and_then(stoi)
            .unwrap_or(-1);
        let vstructs = node.all_vstruct_names();
        for property in &mut node.properties {
            if encoding != -1 {
                property.set_usd_encoding_version(encoding);
            }
            if vstructs.iter().any(|name| **name == *property.name()) {
                property.convert_to_vstruct();
            }
            property.finalize();
        }
        node
    }

    /// The node with the collections `collections`: groups of nodes across
    /// categories, such as the nodes a renderer supports (the
    /// `collections` metadata item, an `SdrTokenVec`).
    ///
    /// OpenUSD: `SdrShaderNodeMetadata::SetCollections`.
    #[must_use]
    pub fn with_collections(mut self, collections: Vec<Arc<str>>) -> Self {
        self.collections = collections;
        self
    }

    /// The node with `pages_shown_if`: for each page, the expression under
    /// which to show it (the `pagesShownIf` metadata item, an
    /// `SdrTokenMap`).
    ///
    /// OpenUSD: `SdrShaderNodeMetadata::SetPagesShownIf`.
    #[must_use]
    pub fn with_pages_shown_if(mut self, pages_shown_if: SdrMetadata) -> Self {
        self.pages_shown_if = pages_shown_if;
        self
    }

    /// The identifier.
    ///
    /// OpenUSD: `SdrShaderNode::GetIdentifier`.
    #[must_use]
    pub fn identifier(&self) -> &str {
        &self.header.identifier
    }

    /// The version.
    ///
    /// OpenUSD: `SdrShaderNode::GetShaderVersion`.
    #[must_use]
    pub fn version(&self) -> Version {
        self.header.version
    }

    /// The name, shared by every version of the node.
    ///
    /// OpenUSD: `SdrShaderNode::GetName`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.header.name
    }

    /// The function (formerly the family).
    ///
    /// OpenUSD: `SdrShaderNode::GetFunction`, `GetFamily`.
    #[doc(alias = "family")]
    #[must_use]
    pub fn function(&self) -> &str {
        &self.header.function
    }

    /// Where the node is used, such as `pattern`, `surface` or `light`: its
    /// `context` metadata; empty when not given.
    ///
    /// OpenUSD: `SdrShaderNode::GetContext`, which OpenUSD 26.11's
    /// constructor takes from the `context` metadata.
    #[must_use]
    pub fn context(&self) -> &str {
        self.text(keys::CONTEXT)
    }

    /// The shading system (formerly the source type).
    ///
    /// OpenUSD: `SdrShaderNode::GetShadingSystem`, `GetSourceType`.
    #[doc(alias = "source_type")]
    #[must_use]
    pub fn shading_system(&self) -> &str {
        &self.header.shading_system
    }

    /// Where the node is defined; empty when it was not read from a file.
    ///
    /// OpenUSD: `SdrShaderNode::GetResolvedDefinitionURI`.
    #[must_use]
    pub fn definition_uri(&self) -> &str {
        &self.header.definition_uri
    }

    /// Where the node's implementation is; empty when it has none.
    ///
    /// OpenUSD: `SdrShaderNode::GetResolvedImplementationURI`.
    #[must_use]
    pub fn implementation_uri(&self) -> &str {
        &self.header.implementation_uri
    }

    /// The source asset that implements the node, as its definition names
    /// it: the authored path, the layer that authors it and the identifier
    /// a resolver anchored it to. `None` when its parser read none.
    #[must_use]
    pub fn implementation_asset(&self) -> Option<&ImplementationAsset> {
        self.header.implementation_asset.as_ref()
    }

    /// Where the definition comes from.
    #[must_use]
    pub fn origin(&self) -> &NodeOrigin {
        &self.header.origin
    }

    /// The node's source code; empty unless it was defined by it.
    ///
    /// OpenUSD: `SdrShaderNode::GetSourceCode`.
    #[must_use]
    pub fn source_code(&self) -> &str {
        &self.header.source_code
    }

    /// Whether the node parsed: it has a property.
    ///
    /// OpenUSD: `SdrShaderNode::IsValid`.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.properties.is_empty()
    }

    /// Every property, inputs and outputs, in the parser's order.
    #[must_use]
    pub fn properties(&self) -> &[ShaderProperty] {
        &self.properties
    }

    /// The inputs, in order.
    ///
    /// OpenUSD: `SdrShaderNode::GetShaderInputNames`.
    pub fn inputs(&self) -> impl Iterator<Item = &ShaderProperty> + '_ {
        self.properties
            .iter()
            .filter(|property| !property.is_output())
    }

    /// The outputs, in order.
    ///
    /// OpenUSD: `SdrShaderNode::GetShaderOutputNames`.
    pub fn outputs(&self) -> impl Iterator<Item = &ShaderProperty> + '_ {
        self.properties
            .iter()
            .filter(|property| property.is_output())
    }

    /// The input named `name`.
    ///
    /// OpenUSD: `SdrShaderNode::GetShaderInput`.
    #[must_use]
    pub fn input(&self, name: &str) -> Option<&ShaderProperty> {
        self.inputs().find(|property| property.name() == name)
    }

    /// The output named `name`.
    ///
    /// OpenUSD: `SdrShaderNode::GetShaderOutput`.
    #[must_use]
    pub fn output(&self, name: &str) -> Option<&ShaderProperty> {
        self.outputs().find(|property| property.name() == name)
    }

    /// The metadata, in legacy text form, with the `domain` and
    /// `sdrUsdEncodingVersion` defaults.
    ///
    /// OpenUSD: `SdrShaderNode::GetMetadata`.
    #[must_use]
    pub fn metadata(&self) -> &SdrMetadata {
        &self.metadata
    }

    fn text(&self, key: &str) -> &str {
        self.metadata.get(key).unwrap_or_default()
    }

    /// The domain: `rendering` unless given.
    ///
    /// OpenUSD: `SdrShaderNode::GetDomain`.
    #[must_use]
    pub fn domain(&self) -> &str {
        self.text(keys::DOMAIN)
    }

    /// The subdomain, such as `shading` or `lighting`; empty when not given.
    ///
    /// OpenUSD: `SdrShaderNode::GetSubdomain`.
    #[must_use]
    pub fn subdomain(&self) -> &str {
        self.text(keys::SUBDOMAIN)
    }

    /// The name to show users; empty when not given.
    ///
    /// OpenUSD: `SdrShaderNode::GetLabel`.
    #[must_use]
    pub fn label(&self) -> &str {
        self.text(keys::LABEL)
    }

    /// The category; empty when not given.
    ///
    /// OpenUSD: `SdrShaderNode::GetCategory`.
    #[must_use]
    pub fn category(&self) -> &str {
        self.text(keys::CATEGORY)
    }

    /// The description; empty when not given.
    ///
    /// OpenUSD: `SdrShaderNode::GetHelp`.
    #[must_use]
    pub fn help(&self) -> &str {
        self.text(keys::HELP)
    }

    /// The role, such as `texture`; the node's name when not given, as
    /// OpenUSD 26.11 answers by default (`SDR_SHADER_NODE_LEGACY_GET_ROLE`).
    ///
    /// OpenUSD: `SdrShaderNode::GetRole`.
    #[must_use]
    pub fn role(&self) -> &str {
        self.metadata.get(keys::ROLE).unwrap_or(&self.header.name)
    }

    /// The departments.
    ///
    /// OpenUSD: `SdrShaderNode::GetDepartments`.
    #[must_use]
    pub fn departments(&self) -> Vec<Arc<str>> {
        self.metadata.list(keys::DEPARTMENTS)
    }

    /// The distinct pages of the properties, in property order; a property
    /// with no page contributes the empty page.
    ///
    /// OpenUSD: `SdrShaderNode::GetPages`.
    #[must_use]
    pub fn pages(&self) -> &[Arc<str>] {
        &self.pages
    }

    /// The pages to show expanded.
    ///
    /// OpenUSD: `SdrShaderNode::GetOpenPages`.
    #[must_use]
    pub fn open_pages(&self) -> Vec<Arc<str>> {
        self.metadata.list(keys::OPEN_PAGES)
    }

    /// For each page, the expression under which to show it; empty when
    /// not given ([`Self::with_pages_shown_if`]).
    ///
    /// OpenUSD: `SdrShaderNode::GetPagesShownIf`.
    #[must_use]
    pub fn pages_shown_if(&self) -> &SdrMetadata {
        &self.pages_shown_if
    }

    /// The collections the node belongs to; empty when not given
    /// ([`Self::with_collections`]).
    ///
    /// OpenUSD: `SdrShaderNodeMetadata::GetCollections`.
    #[must_use]
    pub fn collections(&self) -> &[Arc<str>] {
        &self.collections
    }

    /// The names of the properties on page `page`, in order.
    ///
    /// OpenUSD: `SdrShaderNode::GetPropertyNamesForPage`.
    #[must_use]
    pub fn property_names_for_page(&self, page: &str) -> Vec<&str> {
        self.properties
            .iter()
            .filter(|property| property.page() == page)
            .map(ShaderProperty::name)
            .collect()
    }

    /// The primvars the node reads.
    ///
    /// OpenUSD: `SdrShaderNode::GetPrimvars`.
    #[must_use]
    pub fn primvars(&self) -> &[Arc<str>] {
        &self.primvars
    }

    /// The string inputs whose values name more primvars the node reads.
    ///
    /// OpenUSD: `SdrShaderNode::GetAdditionalPrimvarProperties`.
    #[must_use]
    pub fn additional_primvar_properties(&self) -> &[Arc<str>] {
        &self.primvar_properties
    }

    /// The node's name in its implementation (`__SDR__implementationName`),
    /// else its name.
    ///
    /// OpenUSD: `SdrShaderNode::GetImplementationName`.
    #[must_use]
    pub fn implementation_name(&self) -> &str {
        self.metadata
            .get(keys::IMPLEMENTATION_NAME)
            .unwrap_or(&self.header.name)
    }

    /// The inputs whose values name assets, in order.
    ///
    /// OpenUSD: `SdrShaderNode::GetAssetIdentifierInputNames`.
    #[must_use]
    pub fn asset_identifier_input_names(&self) -> Vec<&str> {
        self.inputs()
            .filter(|input| input.is_asset_identifier())
            .map(ShaderProperty::name)
            .collect()
    }

    /// The first input marked as the default input: the one whose value
    /// stands in for the node's output when it is disabled.
    ///
    /// OpenUSD: `SdrShaderNode::GetDefaultInput`.
    #[must_use]
    pub fn default_input(&self) -> Option<&ShaderProperty> {
        self.inputs().find(|input| input.is_default_input())
    }

    /// The names of the virtual structs: properties tagged `vstruct`, and
    /// properties another of the same kind names as `vstructMemberOf`, in
    /// property order.
    ///
    /// OpenUSD: `SdrShaderNode::GetAllVstructNames` (whose order is
    /// unspecified).
    #[must_use]
    pub fn all_vstruct_names(&self) -> Vec<Arc<str>> {
        let mut names: Vec<Arc<str>> = Vec::new();
        for property in &self.properties {
            let kind = self
                .properties
                .iter()
                .filter(|other| other.is_output() == property.is_output());
            let mut named = false;
            if property.metadata().get(property_keys::TAG) == Some("vstruct") {
                named = true;
            }
            if !named {
                for other in kind {
                    if other.metadata().get(property_keys::TAG) != Some("vstruct")
                        && other.is_vstruct_member()
                        && other.vstruct_member_of() == property.name()
                    {
                        named = true;
                        break;
                    }
                }
            }
            if named && !names.iter().any(|name| **name == *property.name()) {
                names.push(Arc::from(property.name()));
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::{ShaderNode, ShaderNodeHeader, keys};
    use crate::sdr::{SdrMetadata, ShaderPropertyDef, ShaderPropertyType as T, property};
    use alloc::{sync::Arc, vec, vec::Vec};
    use layerstack::Value;

    #[test]
    fn construction_derives_pages_primvars_and_defaults() {
        let page = |name: &str, page: &str| {
            ShaderPropertyDef::input(name, T::String)
                .with_metadata([(property::keys::PAGE, page)].into_iter().collect())
        };
        let node = ShaderNode::new(
            ShaderNodeHeader::new("reader", "test"),
            vec![
                page("a", "Basic"),
                page("b", ""),
                page("c", "Basic"),
                ShaderPropertyDef::input("n", T::Float),
                ShaderPropertyDef::output("out", T::Float),
            ],
            [(keys::PRIMVARS, "st|$a|$n|$missing|N|$$a")]
                .into_iter()
                .collect(),
        );
        assert!(node.is_valid());
        let pages: Vec<&str> = node.pages().iter().map(|page| &**page).collect();
        assert_eq!(pages, ["Basic", ""]);
        assert_eq!(node.property_names_for_page("Basic"), ["a", "c"]);
        assert_eq!(node.primvars(), [Arc::from("st"), Arc::from("N")]);
        // Every leading `$` goes, as `TfStringTrimLeft` trims (OpenUSD 26.11
        // lists `name` twice for `$$name|$name`).
        assert_eq!(
            node.additional_primvar_properties(),
            [Arc::from("a"), Arc::from("a")]
        );
        assert_eq!(node.domain(), "rendering");
        assert_eq!(
            node.metadata().get(keys::SDR_USD_ENCODING_VERSION),
            Some("-1")
        );
        assert_eq!(node.role(), "reader");
        assert_eq!(node.implementation_name(), "reader");
        assert_eq!(node.inputs().count(), 4);
        assert_eq!(node.output("out").map(|out| out.name()), Some("out"));
        assert!(
            !ShaderNode::new(
                ShaderNodeHeader::new("x", "t"),
                Vec::new(),
                SdrMetadata::new()
            )
            .is_valid()
        );
    }

    /// `collections` and `pagesShownIf` have no text form: OpenUSD drops
    /// them from legacy text, and a parser gives them typed.
    #[test]
    fn collections_and_pages_shown_if_are_typed() {
        let node = ShaderNode::new(
            ShaderNodeHeader::new("n", "test"),
            vec![ShaderPropertyDef::output("out", T::Float)],
            [
                (keys::COLLECTIONS, "lama"),
                (keys::PAGES_SHOWN_IF, "Basic"),
                (keys::OPEN_PAGES, "Basic|Advanced"),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(node.metadata().get(keys::COLLECTIONS), None);
        assert_eq!(node.metadata().get(keys::PAGES_SHOWN_IF), None);
        assert!(node.collections().is_empty());
        assert!(node.pages_shown_if().is_empty());
        assert_eq!(
            node.open_pages(),
            [Arc::from("Basic"), Arc::from("Advanced")]
        );
        let node = node
            .with_collections(vec![Arc::from("lama"), Arc::from("preview")])
            .with_pages_shown_if([("Advanced", "mode == 1")].into_iter().collect());
        assert_eq!(
            node.collections(),
            [Arc::from("lama"), Arc::from("preview")]
        );
        assert_eq!(node.pages_shown_if().get("Advanced"), Some("mode == 1"));
        // Neither has a legacy text form.
        assert_eq!(node.metadata().get(keys::COLLECTIONS), None);
    }

    #[test]
    fn vstructs_and_encoding_apply_to_properties() {
        let member = ShaderPropertyDef::input("head_member", T::Float).with_metadata(
            [
                (property::keys::VSTRUCT_MEMBER_OF, "head"),
                (property::keys::VSTRUCT_MEMBER_NAME, "member"),
            ]
            .into_iter()
            .collect(),
        );
        let node = ShaderNode::new(
            ShaderNodeHeader::new("n", "test"),
            vec![
                ShaderPropertyDef::input("head", T::Float).with_default(Value::Float(1.0)),
                member,
                ShaderPropertyDef::input("asset", T::String).with_metadata(
                    [(property::keys::IS_ASSET_IDENTIFIER, "1")]
                        .into_iter()
                        .collect(),
                ),
            ],
            [(keys::SDR_USD_ENCODING_VERSION, "0")]
                .into_iter()
                .collect(),
        );
        assert_eq!(node.all_vstruct_names(), [Arc::from("head")]);
        let head = node.input("head").unwrap();
        assert!(head.is_vstruct());
        // Encoding 0 maps a virtual struct to `float` and an asset to `string`.
        assert_eq!(head.sdf_type().sdf_type().type_name(), "float");
        assert_eq!(head.default_value(), Some(&Value::Float(0.0)));
        assert_eq!(
            node.input("asset")
                .unwrap()
                .sdf_type()
                .sdf_type()
                .type_name(),
            "string"
        );
        assert_eq!(node.asset_identifier_input_names(), ["asset"]);
    }
}

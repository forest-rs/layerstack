// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A caller-owned collection of shader nodes.
//!
//! OpenUSD: `SdrRegistry` (`pxr/usd/sdr/registry.cpp`).

use super::metadata::SdrMetadata;
use super::node::ShaderNode;
use super::version::VersionFilter;
use alloc::{sync::Arc, vec::Vec};
use hashbrown::{HashMap, HashSet};

/// The key a registry holds a node under: its identifier and shading
/// system. One node per key; several shading systems may define the same
/// identifier.
///
/// OpenUSD: `SdrRegistry`'s `_ShaderNodeMapKey`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey {
    /// The node's identifier.
    pub identifier: Arc<str>,
    /// The node's shading system.
    pub shading_system: Arc<str>,
}

impl NodeKey {
    /// The key of the node `identifier` of `shading_system`.
    #[must_use]
    pub fn new(identifier: impl Into<Arc<str>>, shading_system: impl Into<Arc<str>>) -> Self {
        Self {
            identifier: identifier.into(),
            shading_system: shading_system.into(),
        }
    }

    /// The key `node` is registered under.
    #[must_use]
    pub fn of(node: &ShaderNode) -> Self {
        Self::new(node.identifier(), node.shading_system())
    }
}

impl core::fmt::Display for NodeKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "`{}` of shading system `{}`",
            self.identifier, self.shading_system
        )
    }
}

/// A node a registry refused: a node is registered under its key, and
/// the call may not replace it. Both are here, so a caller can tell where
/// each comes from ([`ShaderNode::origin`]) and override the registered
/// one deliberately ([`ShaderNodeRegistry::replace`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateNode {
    /// The node registered under the key.
    pub registered: Arc<ShaderNode>,
    /// The node refused.
    pub rejected: Arc<ShaderNode>,
}

impl DuplicateNode {
    /// The key both nodes have.
    #[must_use]
    pub fn key(&self) -> NodeKey {
        NodeKey::of(&self.registered)
    }
}

impl core::fmt::Display for DuplicateNode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "shader node {} from {} is not registered: the registry holds the one from {}",
            self.key(),
            self.rejected.origin(),
            self.registered.origin()
        )
    }
}

impl core::error::Error for DuplicateNode {}

/// What a bulk change to a registry did, key by key
/// ([`ShaderNodeRegistry::register_all`], [`ShaderNodeRegistry::reload`]):
/// an editor refreshes the shaders that name a changed key.
#[derive(Clone, Debug, Default, PartialEq)]
#[must_use]
pub struct RegistryUpdate {
    /// Keys that had no registered node and now have one, in the order
    /// given.
    pub added: Vec<NodeKey>,
    /// Keys whose registered node was replaced by a different one, in the
    /// order given.
    pub replaced: Vec<NodeKey>,
    /// Keys whose registered node was removed, in registration order.
    pub removed: Vec<NodeKey>,
    /// Keys given a node equal to the one registered, which is kept.
    pub unchanged: Vec<NodeKey>,
    /// The keys of `added`, `replaced` and `removed` that an override
    /// holds ([`ShaderNodeRegistry::replace`]): lookups still find the
    /// override, and find the change once it is removed
    /// ([`ShaderNodeRegistry::remove_override`]).
    pub overridden: Vec<NodeKey>,
    /// Nodes not registered, because their key is held by a node the
    /// change may not replace: another provider's, one registered without
    /// a provider, or one given earlier in the same call.
    pub conflicts: Vec<DuplicateNode>,
}

impl RegistryUpdate {
    /// Whether a registered node was added, replaced or removed, overridden
    /// or not.
    #[must_use]
    pub fn changed(&self) -> bool {
        !(self.added.is_empty() && self.replaced.is_empty() && self.removed.is_empty())
    }
}

/// How a [`SourceKey`] names a source asset.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AssetIdentity {
    /// The identifier the host's resolver anchored the asset to
    /// (`SourceAssetRequest::anchored_by`), whichever layer authors it: the part OpenUSD's resolved path plays
    /// in the request's hash. Two layers in one directory authoring the
    /// same relative path name one asset.
    Anchored(Arc<str>),
    /// The asset as authored, when it was not anchored: its path, which
    /// names an asset relative to the layer that authors it.
    Authored {
        /// The composed asset path, before resolution.
        asset_path: Arc<str>,
        /// The identifier of the layer that authors it, when it has one.
        authoring_layer: Option<Arc<str>>,
    },
}

/// What identifies a node parsed from a source asset or source code a
/// `Shader` prim names: what OpenUSD's `SdrRegistry` derives that node's
/// identifier from (`GetShaderNodeFromAsset`,
/// `GetShaderNodeFromSourceCode`). A host parses the source, registers the
/// node under its key ([`ShaderNodeRegistry::register_source`]), and the
/// next lookup finds it.
///
/// OpenUSD hashes these into an identifier; the key keeps them readable.
/// OpenUSD hashes the asset by its authored, evaluated and resolved paths;
/// the key names it by the identifier it was anchored to, which plays the
/// resolved path's part, or, not anchored, by its authored path and the
/// layer that authors it ([`AssetIdentity`]). Either names one asset for
/// one resolver context, so a registry serves one context. A lookup that
/// finds no node for a source returns the request, which makes the key
/// (`SourceAssetRequest::key`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SourceKey {
    /// A source asset (`info:<system>:sourceAsset`).
    Asset {
        /// The asset.
        asset: AssetIdentity,
        /// The node of the asset (`info:<system>:sourceAsset:subIdentifier`).
        sub_identifier: Option<Arc<str>>,
        /// The shading system asked for.
        shading_system: Arc<str>,
        /// The shader's `sdrMetadata`.
        sdr_metadata: SdrMetadata,
    },
    /// Inline source code (`info:<system>:sourceCode`).
    Code {
        /// The source code.
        source_code: Arc<str>,
        /// The shading system asked for.
        shading_system: Arc<str>,
        /// The shader's `sdrMetadata`.
        sdr_metadata: SdrMetadata,
    },
}

/// The nodes a registry holds under one key: the one registered, and an
/// override above it. A slot holds at least one.
#[derive(Clone, Debug)]
struct Slot {
    /// The registered node, with the provider that registered it
    /// ([`ShaderNodeRegistry::reload`]), if any.
    base: Option<(Arc<ShaderNode>, Option<Arc<str>>)>,
    /// The override ([`ShaderNodeRegistry::replace`]).
    overlay: Option<Arc<ShaderNode>>,
}

impl Slot {
    /// The node lookups find: the override, else the registered node.
    fn node(&self) -> &Arc<ShaderNode> {
        match (&self.overlay, &self.base) {
            (Some(node), _) | (None, Some((node, _))) => node,
            (None, None) => unreachable!("a slot holds a node"),
        }
    }

    /// The registered node, else the override.
    fn registered(&self) -> &Arc<ShaderNode> {
        self.base
            .as_ref()
            .map_or_else(|| self.node(), |(node, _)| node)
    }

    fn is_empty(&self) -> bool {
        self.base.is_none() && self.overlay.is_none()
    }
}

/// Shader nodes, looked up by identifier, name and function.
///
/// Unlike OpenUSD's `SdrRegistry`, a process-wide singleton that discovers
/// and parses nodes through plugins on first use, this registry holds what
/// its owner puts in it, parsed up front: nodes from a scene's shader
/// definitions, the nodes OpenUSD registers in a stock install, or a
/// custom schema's own. Lookups never parse, read files or change the
/// registry. Clone it cheaply to share nodes between registries; nodes are
/// reference counted.
///
/// A node is keyed by its identifier and shading system ([`NodeKey`]).
/// Several shading systems may define the same identifier (a node in both
/// `glslfx` and `mtlx`); lookups that take a shading-system priority pick
/// between them. Listings are sorted, so they do not depend on
/// registration order; lookups that can match several nodes return them in
/// registration order.
///
/// Registration is explicit about who owns a key, in two layers:
///
/// - The registered layer. OpenUSD keeps the first node parsed for a key
///   and drops the rest; here [`Self::register`] refuses a second node for
///   a key and says which nodes collide ([`DuplicateNode`]). A provider,
///   a definition file or document named by its URI, registers what it
///   defines with [`Self::reload`] and owns it, whichever file (an
///   include) each node came from: reloading it makes the registered
///   nodes exactly what it now defines, reporting each key that changed.
/// - The override layer, which lookups consult first: [`Self::replace`]
///   overrides a key deliberately (a studio's `UsdPreviewSurface`).
///   Reloads go on updating the registered node underneath, and say when
///   a key they changed is overridden; [`Self::remove_override`] reveals
///   the registered node again.
///
/// Nodes parsed from a source asset or source code a `Shader` names are
/// held apart, by [`SourceKey`] ([`Self::register_source`]): OpenUSD
/// identifies them by a hash of the request, not by an identifier a
/// lookup by identifier would use.
#[derive(Clone, Debug, Default)]
pub struct ShaderNodeRegistry {
    slots: Vec<Slot>,
    by_identifier: HashMap<Arc<str>, Vec<usize>>,
    by_name: HashMap<Arc<str>, Vec<usize>>,
    sources: Vec<(SourceKey, Arc<ShaderNode>)>,
    by_source: HashMap<SourceKey, usize>,
}

impl ShaderNodeRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The nodes a stock OpenUSD 26.11 install (the usd-core wheel)
    /// registers, which `usdchecker` checks shaders against:
    /// [`usd_shaders`](super::usd_shaders) (the preview surface family),
    /// the deprecated [`usd_hydra`](super::usd_hydra) nodes
    /// (`HwUvTexture_1`, …) and, with the `usd-lux` feature,
    /// [`usd_lux`](super::usd_lux) (a node per light type).
    ///
    /// Left out: nodes whose parsers are not part of this crate (OSL, Args
    /// and other renderers' formats), which the wheel does not register
    /// either.
    #[must_use]
    pub fn openusd() -> Self {
        let mut registry = Self::new();
        let update = registry.register_all(super::usd_shaders());
        debug_assert!(update.conflicts.is_empty(), "{:?}", update.conflicts);
        let update = registry.register_all(super::usd_hydra());
        debug_assert!(update.conflicts.is_empty(), "{:?}", update.conflicts);
        #[cfg(feature = "usd-lux")]
        {
            let update = registry.register_all(super::usd_lux());
            debug_assert!(update.conflicts.is_empty(), "{:?}", update.conflicts);
        }
        registry
    }

    /// Registers `node`, unless a node is registered under its identifier
    /// and shading system, which is kept: the error holds both. A key with
    /// only an override ([`Self::replace`]) takes `node` underneath it.
    /// `node` belongs to no provider: no [`Self::reload`] replaces or
    /// removes it.
    ///
    /// # Errors
    ///
    /// [`DuplicateNode`] when the key is taken.
    pub fn register(&mut self, node: impl Into<Arc<ShaderNode>>) -> Result<(), DuplicateNode> {
        let node = node.into();
        match self.index_of(node.identifier(), node.shading_system()) {
            Some(index) => match &self.slots[index].base {
                Some((registered, _)) => Err(DuplicateNode {
                    registered: registered.clone(),
                    rejected: node,
                }),
                None => {
                    self.slots[index].base = Some((node, None));
                    Ok(())
                }
            },
            None => {
                self.push(Slot {
                    base: Some((node, None)),
                    overlay: None,
                });
                Ok(())
            }
        }
    }

    /// Overrides the node with `node`'s identifier and shading system:
    /// lookups find `node` until [`Self::remove_override`], whatever is
    /// registered underneath or later. A deliberate override, such as a
    /// studio's own definition of a built-in node. Returns the override it
    /// replaces, if any; the registered node stays.
    pub fn replace(&mut self, node: impl Into<Arc<ShaderNode>>) -> Option<Arc<ShaderNode>> {
        let node = node.into();
        match self.index_of(node.identifier(), node.shading_system()) {
            Some(index) => self.change(index, |slot| slot.overlay.replace(node)),
            None => {
                self.push(Slot {
                    base: None,
                    overlay: Some(node),
                });
                None
            }
        }
    }

    /// Removes the override of the node `identifier` of `shading_system`,
    /// returning it: lookups find the registered node again, as the
    /// latest reload left it, or none.
    pub fn remove_override(
        &mut self,
        identifier: &str,
        shading_system: &str,
    ) -> Option<Arc<ShaderNode>> {
        let index = self.index_of(identifier, shading_system)?;
        self.change(index, |slot| slot.overlay.take())
    }

    /// Registers each of `nodes` as [`Self::register`] does: a node whose
    /// key is registered, or an earlier node of `nodes` holds, is not
    /// registered and is reported as a conflict.
    pub fn register_all<N: Into<Arc<ShaderNode>>>(
        &mut self,
        nodes: impl IntoIterator<Item = N>,
    ) -> RegistryUpdate {
        let mut update = RegistryUpdate::default();
        for node in nodes {
            let node = node.into();
            let key = NodeKey::of(&node);
            match self.register(node) {
                Ok(()) => {
                    if self.is_overridden(&key) {
                        update.overridden.push(key.clone());
                    }
                    update.added.push(key);
                }
                Err(duplicate) => update.conflicts.push(duplicate),
            }
        }
        update
    }

    /// Makes `nodes` the registered nodes of `provider`, the root document
    /// or definition file they were read from, named by its URI, as when it
    /// is read again: each of `nodes` replaces the provider's node with its
    /// key, or is added when the key is free; each node of the provider
    /// that `nodes` no longer has is removed. Whichever file each node
    /// comes from (an include's, [`ShaderNode::origin`]), the provider owns
    /// it: a definition that moved between its files stays, and one in a
    /// file it no longer includes goes.
    ///
    /// A node whose key is registered by another provider, or without one
    /// ([`Self::register`]), or held by an earlier node of `nodes`, is not
    /// registered and is reported as a conflict. Overrides stay
    /// ([`RegistryUpdate::overridden`]). The update is whole: no lookup
    /// sees part of it.
    pub fn reload<N: Into<Arc<ShaderNode>>>(
        &mut self,
        provider: &str,
        nodes: impl IntoIterator<Item = N>,
    ) -> RegistryUpdate {
        let owned = |base: &Option<(Arc<ShaderNode>, Option<Arc<str>>)>| {
            base.as_ref()
                .is_some_and(|(_, owner)| owner.as_deref() == Some(provider))
        };
        let provider: Arc<str> = Arc::from(provider);
        let mut update = RegistryUpdate::default();
        let mut given: HashSet<NodeKey> = HashSet::new();
        for node in nodes {
            let node: Arc<ShaderNode> = node.into();
            let key = NodeKey::of(&node);
            let index = self.index_of(&key.identifier, &key.shading_system);
            if !given.insert(key.clone()) {
                let registered =
                    index.map_or_else(|| node.clone(), |at| self.slots[at].registered().clone());
                update.conflicts.push(DuplicateNode {
                    registered,
                    rejected: node,
                });
                continue;
            }
            let Some(index) = index else {
                self.push(Slot {
                    base: Some((node, Some(provider.clone()))),
                    overlay: None,
                });
                update.added.push(key);
                continue;
            };
            let slot = &self.slots[index];
            let changed = match &slot.base {
                Some((registered, _)) if !owned(&slot.base) => {
                    update.conflicts.push(DuplicateNode {
                        registered: registered.clone(),
                        rejected: node,
                    });
                    continue;
                }
                Some((registered, _)) if **registered == *node => {
                    update.unchanged.push(key);
                    continue;
                }
                Some(_) => &mut update.replaced,
                None => &mut update.added,
            };
            changed.push(key.clone());
            if slot.overlay.is_some() {
                update.overridden.push(key);
            }
            let provider = provider.clone();
            self.change(index, |slot| slot.base = Some((node, Some(provider))));
        }
        let mut emptied = false;
        for slot in &mut self.slots {
            if owned(&slot.base) && !given.contains(&NodeKey::of(slot.registered())) {
                let key = NodeKey::of(slot.registered());
                if slot.overlay.is_some() {
                    update.overridden.push(key.clone());
                }
                update.removed.push(key);
                slot.base = None;
                emptied |= slot.is_empty();
            }
        }
        if emptied {
            self.slots.retain(|slot| !slot.is_empty());
            self.reindex();
        }
        update
    }

    /// Removes the node `identifier` of `shading_system`, its override and
    /// the registered node, returning the one lookups found. The other
    /// nodes keep their order.
    pub fn remove(&mut self, identifier: &str, shading_system: &str) -> Option<Arc<ShaderNode>> {
        let index = self.index_of(identifier, shading_system)?;
        let slot = self.slots.remove(index);
        self.reindex();
        Some(slot.node().clone())
    }

    /// Registers `node` as the node parsed for `key`, replacing and
    /// returning any registered for it: a host parses again when the
    /// source changes. OpenUSD parses each source once and keeps the node.
    pub fn register_source(
        &mut self,
        key: SourceKey,
        node: impl Into<Arc<ShaderNode>>,
    ) -> Option<Arc<ShaderNode>> {
        let node = node.into();
        match self.by_source.get(&key) {
            Some(&index) => Some(core::mem::replace(&mut self.sources[index].1, node)),
            None => {
                self.by_source.insert(key.clone(), self.sources.len());
                self.sources.push((key, node));
                None
            }
        }
    }

    /// The node registered for `key`.
    #[must_use]
    pub fn node_by_source(&self, key: &SourceKey) -> Option<&Arc<ShaderNode>> {
        self.by_source.get(key).map(|&index| &self.sources[index].1)
    }

    /// Removes the node registered for `key`, returning it.
    pub fn remove_source(&mut self, key: &SourceKey) -> Option<Arc<ShaderNode>> {
        let index = self.by_source.remove(key)?;
        let (_, node) = self.sources.remove(index);
        for other in self.by_source.values_mut() {
            if *other > index {
                *other -= 1;
            }
        }
        Some(node)
    }

    /// Every node registered by source, with its key, in registration
    /// order. [`Self::nodes`] and the lookups by identifier, name and
    /// function do not see them.
    pub fn sources(&self) -> impl ExactSizeIterator<Item = (&SourceKey, &Arc<ShaderNode>)> + '_ {
        self.sources.iter().map(|(key, node)| (key, node))
    }

    fn index_of(&self, identifier: &str, shading_system: &str) -> Option<usize> {
        self.by_identifier.get(identifier).and_then(|indices| {
            indices
                .iter()
                .copied()
                .find(|&index| self.slots[index].node().shading_system() == shading_system)
        })
    }

    fn is_overridden(&self, key: &NodeKey) -> bool {
        self.index_of(&key.identifier, &key.shading_system)
            .is_some_and(|index| self.slots[index].overlay.is_some())
    }

    fn push(&mut self, slot: Slot) {
        let index = self.slots.len();
        let node = slot.node();
        self.by_identifier
            .entry(Arc::from(node.identifier()))
            .or_default()
            .push(index);
        self.by_name
            .entry(Arc::from(node.name()))
            .or_default()
            .push(index);
        self.slots.push(slot);
    }

    /// Applies `change` to the slot at `index`, keeping the indexes: the
    /// slot keeps its place, or goes when it is left empty.
    fn change<T>(&mut self, index: usize, change: impl FnOnce(&mut Slot) -> T) -> T {
        let before = self.slots[index].node().clone();
        let result = change(&mut self.slots[index]);
        if self.slots[index].is_empty() {
            self.slots.remove(index);
            self.reindex();
            return result;
        }
        let name = self.slots[index].node().name();
        if before.name() != name {
            remove_index(&mut self.by_name, before.name(), index);
            // Kept in registration order: the slot keeps its place.
            let indices = self.by_name.entry(Arc::from(name)).or_default();
            let at = indices.partition_point(|&other| other < index);
            indices.insert(at, index);
        }
        result
    }

    /// Rebuilds the indexes after slots were removed.
    fn reindex(&mut self) {
        self.by_identifier.clear();
        self.by_name.clear();
        for slot in core::mem::take(&mut self.slots) {
            self.push(slot);
        }
    }

    /// The number of keys with a node.
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether there are no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Every node lookups find, an override over the node it overrides, in
    /// registration order.
    ///
    /// OpenUSD: `SdrRegistry::GetAllShaderNodes`.
    pub fn nodes(&self) -> impl ExactSizeIterator<Item = &Arc<ShaderNode>> + '_ {
        self.slots.iter().map(Slot::node)
    }

    fn with_identifier(&self, identifier: &str) -> impl Iterator<Item = &Arc<ShaderNode>> + '_ {
        self.by_identifier
            .get(identifier)
            .into_iter()
            .flatten()
            .map(|&index| self.slots[index].node())
    }

    fn with_name(&self, name: &str) -> impl Iterator<Item = &Arc<ShaderNode>> + '_ {
        self.by_name
            .get(name)
            .into_iter()
            .flatten()
            .map(|&index| self.slots[index].node())
    }

    /// The node `identifier` of `shading_system`.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodeByIdentifierAndSystem`.
    #[doc(alias = "GetShaderNodeByIdentifierAndType")]
    #[must_use]
    pub fn node(&self, identifier: &str, shading_system: &str) -> Option<&Arc<ShaderNode>> {
        self.with_identifier(identifier)
            .find(|node| node.shading_system() == shading_system)
    }

    /// The node `identifier` of the first shading system in
    /// `system_priority` that defines it; of any shading system, the first
    /// registered, when `system_priority` is empty. Every version is
    /// considered.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodeByIdentifier`.
    #[must_use]
    pub fn node_by_identifier(
        &self,
        identifier: &str,
        system_priority: &[&str],
    ) -> Option<&Arc<ShaderNode>> {
        if system_priority.is_empty() {
            return self.with_identifier(identifier).next();
        }
        system_priority
            .iter()
            .find_map(|system| self.node(identifier, system))
    }

    /// Every node `identifier`, of any shading system.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodesByIdentifier`.
    pub fn nodes_by_identifier(
        &self,
        identifier: &str,
    ) -> impl Iterator<Item = &Arc<ShaderNode>> + '_ {
        self.with_identifier(identifier)
    }

    /// The node named `name` that `filter` admits, of the first shading
    /// system in `system_priority` that has one; of any shading system when
    /// `system_priority` is empty.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodeByName`.
    #[must_use]
    pub fn node_by_name(
        &self,
        name: &str,
        system_priority: &[&str],
        filter: VersionFilter,
    ) -> Option<&Arc<ShaderNode>> {
        if system_priority.is_empty() {
            return self.nodes_by_name(name, filter).next();
        }
        system_priority
            .iter()
            .find_map(|system| self.node_by_name_and_system(name, system, filter))
    }

    /// The node named `name` of `shading_system` that `filter` admits.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodeByNameAndSystem`.
    #[doc(alias = "GetShaderNodeByNameAndType")]
    #[must_use]
    pub fn node_by_name_and_system(
        &self,
        name: &str,
        shading_system: &str,
        filter: VersionFilter,
    ) -> Option<&Arc<ShaderNode>> {
        self.nodes_by_name(name, filter)
            .find(|node| node.shading_system() == shading_system)
    }

    /// Every node named `name` that `filter` admits.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodesByName`.
    pub fn nodes_by_name(
        &self,
        name: &str,
        filter: VersionFilter,
    ) -> impl Iterator<Item = &Arc<ShaderNode>> + '_ {
        self.with_name(name)
            .filter(move |node| filter.admits(node.version()))
    }

    /// Every node of `function` that `filter` admits, in registration order;
    /// of any function when `function` is `None` or empty (OpenUSD's empty
    /// token).
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodesByFunction`.
    #[doc(alias = "GetShaderNodesByFamily")]
    pub fn nodes_by_function<'a>(
        &'a self,
        function: Option<&'a str>,
        filter: VersionFilter,
    ) -> impl Iterator<Item = &'a Arc<ShaderNode>> + 'a {
        self.nodes()
            .filter(move |node| matches_function(node, function, filter))
    }

    /// The distinct identifiers of the nodes of `function` (any function
    /// when `None` or empty) that `filter` admits, sorted.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodeIdentifiers`.
    #[must_use]
    pub fn identifiers(&self, function: Option<&str>, filter: VersionFilter) -> Vec<&str> {
        sorted_distinct(
            self.nodes()
                .filter(|node| matches_function(node, function, filter))
                .map(|node| node.identifier()),
        )
    }

    /// The distinct names of the nodes of `function` (any function when
    /// `None` or empty), sorted. Every version is considered.
    ///
    /// OpenUSD: `SdrRegistry::GetShaderNodeNames`.
    #[must_use]
    pub fn names(&self, function: Option<&str>) -> Vec<&str> {
        sorted_distinct(
            self.nodes()
                .filter(|node| matches_function(node, function, VersionFilter::AllVersions))
                .map(|node| node.name()),
        )
    }

    /// The distinct shading systems of the nodes, sorted.
    ///
    /// OpenUSD: `SdrRegistry::GetAllShaderNodeShadingSystems`.
    #[doc(alias = "GetAllShaderNodeSourceTypes")]
    #[must_use]
    pub fn shading_systems(&self) -> Vec<&str> {
        sorted_distinct(self.nodes().map(|node| node.shading_system()))
    }
}

/// `_MatchesFunctionAndFilter`: an empty function matches any.
fn matches_function(node: &ShaderNode, function: Option<&str>, filter: VersionFilter) -> bool {
    function.is_none_or(|function| function.is_empty() || node.function() == function)
        && filter.admits(node.version())
}

fn remove_index(map: &mut HashMap<Arc<str>, Vec<usize>>, key: &str, index: usize) {
    if let Some(indices) = map.get_mut(key) {
        indices.retain(|&other| other != index);
        if indices.is_empty() {
            map.remove(key);
        }
    }
}

fn sorted_distinct<'a>(items: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut items: Vec<&str> = items.collect();
    layerstack::sort::sort_unstable(&mut items);
    items.dedup();
    items
}

#[cfg(test)]
mod tests {
    use super::{AssetIdentity, NodeKey, ShaderNodeRegistry, SourceKey};
    use crate::sdr::{
        NodeOrigin, SdrMetadata, ShaderNode, ShaderNodeHeader, ShaderPropertyDef,
        ShaderPropertyType, Version, VersionFilter,
    };
    use alloc::{string::String, string::ToString, sync::Arc, vec, vec::Vec};

    fn node(identifier: &str, system: &str, name: &str, version: Version) -> ShaderNode {
        let mut header = ShaderNodeHeader::new(identifier, system);
        header.name = name.into();
        header.function = "fn".into();
        header.version = version;
        ShaderNode::new(
            header,
            vec![ShaderPropertyDef::output("out", ShaderPropertyType::Float)],
            SdrMetadata::new(),
        )
    }

    fn from(origin: &str, identifier: &str, label: &str) -> ShaderNode {
        let mut header = ShaderNodeHeader::new(identifier, "mtlx");
        header.origin = NodeOrigin::File {
            uri: Arc::from(origin),
        };
        ShaderNode::new(
            header,
            vec![ShaderPropertyDef::output("out", ShaderPropertyType::Float)],
            [("label", label)].into_iter().collect(),
        )
    }

    fn key(identifier: &str) -> NodeKey {
        NodeKey::new(identifier, "mtlx")
    }

    #[test]
    fn lookups_follow_shading_system_priority_and_versions() {
        let mut registry = ShaderNodeRegistry::new();
        let update = registry.register_all([
            node("mix_2", "glslfx", "mix", Version::new(2, 0)),
            node("mix_2", "mtlx", "mix", Version::new(2, 0)),
            node("mix_3", "mtlx", "mix", Version::new(3, 0).as_default()),
        ]);
        assert_eq!(update.added.len(), 3);
        assert!(update.conflicts.is_empty());
        let system = |node: Option<&Arc<ShaderNode>>| {
            node.map(|node| {
                (
                    String::from(node.identifier()),
                    String::from(node.shading_system()),
                )
            })
        };
        assert_eq!(
            system(registry.node_by_identifier("mix_2", &[])),
            Some(("mix_2".into(), "glslfx".into()))
        );
        assert_eq!(
            system(registry.node_by_identifier("mix_2", &["osl", "mtlx"])),
            Some(("mix_2".into(), "mtlx".into()))
        );
        assert!(registry.node_by_identifier("mix_2", &["osl"]).is_none());
        assert_eq!(
            system(registry.node_by_name("mix", &[], VersionFilter::DefaultOnly)),
            Some(("mix_3".into(), "mtlx".into()))
        );
        assert!(
            registry
                .node_by_name_and_system("mix", "glslfx", VersionFilter::DefaultOnly)
                .is_none()
        );
        assert_eq!(
            registry.identifiers(None, VersionFilter::AllVersions),
            ["mix_2", "mix_3"]
        );
        assert_eq!(
            registry.identifiers(Some("fn"), VersionFilter::DefaultOnly),
            ["mix_3"]
        );
        assert_eq!(registry.names(None), ["mix"]);
        // An empty function is OpenUSD's empty token: any function.
        assert_eq!(
            registry.identifiers(Some(""), VersionFilter::AllVersions),
            ["mix_2", "mix_3"]
        );
        assert_eq!(registry.names(Some("")), ["mix"]);
        assert_eq!(
            registry
                .nodes_by_function(Some(""), VersionFilter::AllVersions)
                .count(),
            3
        );
        assert_eq!(registry.shading_systems(), ["glslfx", "mtlx"]);
        // An override renames the node lookups find.
        let replaced = registry.replace(node("mix_2", "glslfx", "blend", Version::INVALID));
        assert!(replaced.is_none());
        assert_eq!(registry.len(), 3);
        assert_eq!(registry.names(None), ["blend", "mix"]);
        let order: Vec<&str> = registry.nodes().map(|node| node.name()).collect();
        assert_eq!(order, ["blend", "mix", "mix"]);
        // Overridden again in place, a node is still found before those
        // registered after it.
        let replaced = registry.replace(node(
            "mix_2",
            "glslfx",
            "mix",
            Version::INVALID.as_default(),
        ));
        assert!(replaced.is_some_and(|previous| previous.name() == "blend"));
        assert_eq!(
            system(registry.node_by_name("mix", &[], VersionFilter::DefaultOnly)),
            Some(("mix_2".into(), "glslfx".into()))
        );
        // Removed, it is gone from every lookup; the others keep their order.
        assert!(registry.remove("mix_2", "glslfx").is_some());
        assert!(registry.remove("mix_2", "glslfx").is_none());
        assert_eq!(
            system(registry.node_by_identifier("mix_2", &[])),
            Some(("mix_2".into(), "mtlx".into()))
        );
        let order: Vec<&str> = registry.nodes().map(|node| node.identifier()).collect();
        assert_eq!(order, ["mix_2", "mix_3"]);
        assert_eq!(registry.shading_systems(), ["mtlx"]);
    }

    /// A second node for a key is refused, naming both origins, unless it
    /// overrides the first deliberately.
    #[test]
    fn registration_refuses_a_taken_key() {
        let mut registry = ShaderNodeRegistry::new();
        registry.register(from("a.mtlx", "glow", "A")).unwrap();
        let duplicate = registry.register(from("b.mtlx", "glow", "B")).unwrap_err();
        assert_eq!(duplicate.key(), key("glow"));
        assert_eq!(duplicate.registered.label(), "A");
        assert_eq!(duplicate.rejected.label(), "B");
        assert_eq!(
            duplicate.to_string(),
            "shader node `glow` of shading system `mtlx` from `b.mtlx` is not registered: \
             the registry holds the one from `a.mtlx`"
        );
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "A");
        let update =
            registry.register_all([from("b.mtlx", "glow", "B"), from("b.mtlx", "dim", "B")]);
        assert_eq!(update.added, [key("dim")]);
        assert_eq!(update.conflicts.len(), 1);
        assert_eq!(update.conflicts[0].rejected.label(), "B");
        assert!(registry.replace(from("b.mtlx", "glow", "B")).is_none());
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "B");
        let previous = registry.replace(from("c.mtlx", "glow", "C"));
        assert_eq!(previous.unwrap().label(), "B");
        // The registered node is still there underneath.
        assert_eq!(
            registry.remove_override("glow", "mtlx").unwrap().label(),
            "C"
        );
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "A");
        assert!(registry.remove_override("glow", "mtlx").is_none());
        // Removing a key removes both layers.
        registry.replace(from("c.mtlx", "glow", "C"));
        assert_eq!(registry.remove("glow", "mtlx").unwrap().label(), "C");
        assert!(registry.node("glow", "mtlx").is_none());
    }

    /// Reading a provider again adds, replaces and removes its nodes,
    /// whichever of its files each comes from, and leaves other providers'
    /// nodes alone.
    #[test]
    fn reloading_a_provider_reports_each_key() {
        let mut registry = ShaderNodeRegistry::new();
        let first = registry.reload(
            "a.mtlx",
            [
                from("a.mtlx", "glow", "A"),
                from("a.mtlx", "dim", "A"),
                from("lib.mtlx", "fade", "A"),
            ],
        );
        assert_eq!(first.added, [key("glow"), key("dim"), key("fade")]);
        registry.register(from("b.mtlx", "other", "B")).unwrap();
        let second = registry.reload(
            "a.mtlx",
            [
                from("a.mtlx", "glow", "A2"),
                // Moved from the include to the document itself.
                from("a.mtlx", "fade", "A"),
                from("a.mtlx", "new", "A"),
                from("a.mtlx", "other", "A"),
                from("a.mtlx", "new", "A3"),
            ],
        );
        assert_eq!(second.added, [key("new")]);
        assert_eq!(second.replaced, [key("glow"), key("fade")]);
        assert_eq!(second.removed, [key("dim")]);
        assert!(second.unchanged.is_empty());
        let conflicts: Vec<(NodeKey, &str)> = second
            .conflicts
            .iter()
            .map(|conflict| (conflict.key(), conflict.registered.label()))
            .collect();
        assert_eq!(conflicts, [(key("other"), "B"), (key("new"), "A")]);
        assert!(second.changed());
        let order: Vec<&str> = registry.nodes().map(|node| node.identifier()).collect();
        assert_eq!(order, ["glow", "fade", "other", "new"]);
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "A2");
        assert!(registry.node("dim", "mtlx").is_none());
        // Another provider may not take its keys.
        let other = registry.reload("c.mtlx", [from("a.mtlx", "glow", "C")]);
        assert_eq!(other.conflicts.len(), 1);
        let unchanged = registry.reload("a.mtlx", [from("a.mtlx", "glow", "A2")]);
        assert_eq!(unchanged.removed, [key("fade"), key("new")]);
        assert_eq!(unchanged.unchanged, [key("glow")]);
        assert!(
            !registry
                .reload("a.mtlx", [from("a.mtlx", "glow", "A2")])
                .changed()
        );
    }

    /// A reload updates the registered node under an override, and says
    /// the key is overridden; removing the override reveals the update.
    #[test]
    fn reloads_go_on_under_an_override() {
        let mut registry = ShaderNodeRegistry::new();
        let _ = registry.reload("a.mtlx", [from("a.mtlx", "glow", "A")]);
        assert!(registry.replace(from("studio.mtlx", "glow", "S")).is_none());
        let update = registry.reload(
            "a.mtlx",
            [from("a.mtlx", "glow", "A2"), from("a.mtlx", "dim", "A")],
        );
        assert_eq!(update.replaced, [key("glow")]);
        assert_eq!(update.overridden, [key("glow")]);
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "S");
        // Removed underneath, the override stays.
        let update = registry.reload("a.mtlx", [from("a.mtlx", "dim", "A")]);
        assert_eq!(update.removed, [key("glow")]);
        assert_eq!(update.overridden, [key("glow")]);
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "S");
        // Added again underneath, then revealed.
        let update = registry.reload(
            "a.mtlx",
            [from("a.mtlx", "dim", "A"), from("a.mtlx", "glow", "A3")],
        );
        assert_eq!(
            (update.added.as_slice(), update.overridden.as_slice()),
            ([key("glow")].as_slice(), [key("glow")].as_slice())
        );
        assert_eq!(
            registry.remove_override("glow", "mtlx").unwrap().label(),
            "S"
        );
        assert_eq!(registry.node("glow", "mtlx").unwrap().label(), "A3");
        // An override of a key with nothing registered goes with it.
        registry.replace(from("studio.mtlx", "solo", "S"));
        assert_eq!(registry.len(), 3);
        registry.remove_override("solo", "mtlx");
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn nodes_parsed_from_sources_are_found_by_their_key() {
        let mut registry = ShaderNodeRegistry::new();
        let asset = |sub: &str| SourceKey::Asset {
            asset: AssetIdentity::Anchored(Arc::from("/scene/library.mtlx")),
            sub_identifier: Some(Arc::from(sub)),
            shading_system: Arc::from("mtlx"),
            sdr_metadata: SdrMetadata::new(),
        };
        assert!(registry.node_by_source(&asset("ND_glow")).is_none());
        assert!(
            registry
                .register_source(asset("ND_glow"), from("library.mtlx", "ND_glow", "A"))
                .is_none()
        );
        registry.register_source(asset("ND_dim"), from("library.mtlx", "ND_dim", "A"));
        assert_eq!(
            registry.node_by_source(&asset("ND_glow")).unwrap().label(),
            "A"
        );
        assert!(registry.node_by_source(&asset("ND_fade")).is_none());
        // Kept apart from the nodes found by identifier.
        assert!(registry.is_empty());
        assert!(registry.node("ND_glow", "mtlx").is_none());
        let replaced =
            registry.register_source(asset("ND_glow"), from("library.mtlx", "ND_glow", "B"));
        assert_eq!(replaced.unwrap().label(), "A");
        assert_eq!(
            registry.remove_source(&asset("ND_glow")).unwrap().label(),
            "B"
        );
        let left: Vec<&str> = registry
            .sources()
            .map(|(_, node)| node.identifier())
            .collect();
        assert_eq!(left, ["ND_dim"]);
        assert_eq!(
            registry
                .node_by_source(&asset("ND_dim"))
                .unwrap()
                .identifier(),
            "ND_dim"
        );
    }
}

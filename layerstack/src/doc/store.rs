// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use crate::sorted::SortedSet;

/// The host's explicit knowledge of an asset anchored to a layer.
///
/// Value-clip templates omit confirmed missing candidates, but must not treat
/// an asset the host has not examined as a missing file. No variant performs I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetAvailability {
    /// The host resolved the asset to this layer identifier.
    /// The layer may still need to be inserted into the store.
    Loaded(LayerId),
    /// The host resolved the asset and confirmed that it does not exist.
    Missing,
    /// The host has not answered yet: the asset is unavailable, and may
    /// still arrive. Composition asks for it
    /// ([`crate::Stage::asset_requests`]) rather than treating it as
    /// missing.
    Unavailable,
}

/// Why a layer cannot be saved where it was read
/// ([`LayerStore::layer_read_only`]).
///
/// The store holds the layer as any other: composition reads it and an
/// explicit edit ([`crate::Transaction`] through
/// [`crate::EditTarget::for_layer`]) changes it in memory, as OpenUSD
/// edits such a layer, and saving it fails (`layerstack_io` reports
/// `io.read_only`) where exporting a copy does not. A namespace edit
/// ([`crate::NamespaceEdit`]), which finds the layers it changes itself,
/// refuses to change one ([`crate::NamespaceError::ReadOnlyLayer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReadOnlyReason {
    /// A layer of a package (`props.usdz[geo.usdc]`, or the package
    /// itself): a package's layers are written by packaging them again,
    /// not one at a time. OpenUSD: `SdfLayer::_CheckFormatWritability`
    /// (`pxr/usd/sdf/layer.cpp`) refuses to save one.
    PackageMember,
    /// A layer a file format builds from the arguments its identifier
    /// carries ([`crate::asset::FORMAT_ARGS_DELIMITER`]), such as a
    /// dynamic payload's: it has no source of its own to write back to.
    FormatArguments,
    /// A layer opened empty in place of the source its file format cannot
    /// read yet, for assets it reads that the host has not supplied
    /// (`layerstack_io`'s `StageDocument::unavailable_assets`): writing it
    /// would replace its source with nothing. It is read once they are
    /// supplied.
    AwaitingAssets,
}

/// The reason in words: "a package member", "built from file format
/// arguments", "waiting on the assets its format reads".
impl fmt::Display for ReadOnlyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PackageMember => "a package member",
            Self::FormatArguments => "built from file format arguments",
            Self::AwaitingAssets => "waiting on the assets its format reads",
        })
    }
}

/// [`Sync`] with the `std` feature, so that a stage can compose from
/// several threads reading one store ([`crate::StageOptions::threads`]);
/// every type without it. A [`LayerStore`] must be one.
#[cfg(feature = "std")]
pub trait MaybeSync: Sync {}
#[cfg(feature = "std")]
impl<T: Sync + ?Sized> MaybeSync for T {}

/// [`Sync`] with the `std` feature, so that a stage can compose from
/// several threads reading one store ([`crate::StageOptions::threads`]);
/// every type without it. A [`LayerStore`] must be one.
#[cfg(not(feature = "std"))]
pub trait MaybeSync {}
#[cfg(not(feature = "std"))]
impl<T: ?Sized> MaybeSync for T {}

/// An owned reference to a layer ID in one store's token and path domains.
///
/// Obtain one from [`crate::StageView::layer`] or
/// [`crate::StageView::root_layer`]. A handle can be held across edits and
/// reloads. It records the layer ID and its identifier at lookup time.
/// The host's store controls layer residency and owns the current contents.
/// Use [`Self::resolve`] to read them.
///
/// Like OpenUSD's `SdfLayerHandle`, pass the handle from inspection to
/// authoring with [`crate::StageView::edit_target_for_layer`].
#[derive(Clone, Debug)]
#[doc(alias = "SdfLayerHandle")]
pub struct LayerHandle {
    id: LayerId,
    store: crate::StoreIdentity,
    identifier: Option<Arc<str>>,
}

impl LayerHandle {
    pub(crate) fn new(store: &dyn LayerStore, id: LayerId) -> Option<Self> {
        store.layer(id)?;
        Some(Self {
            id,
            store: store.identity(),
            identifier: store.layer_identifier(id).map(Arc::from),
        })
    }

    /// The numeric layer ID, for APIs that take a layer ID within this store.
    #[must_use]
    pub const fn id(&self) -> LayerId {
        self.id
    }

    /// The host identifier at lookup time, if the host gave the layer one.
    /// A package member's identifier includes its package and member path.
    #[must_use]
    pub fn identifier(&self) -> Option<&str> {
        self.identifier.as_deref()
    }

    /// Whether the handle was selected in these token and path domains.
    #[must_use]
    pub fn belongs_to(&self, store: &dyn LayerStore) -> bool {
        self.store.is_of(store)
    }

    /// Borrows the layer currently held under this ID, with no I/O.
    /// Returns `None` if the store has different interners or no resident
    /// layer at the ID.
    pub fn resolve<'a>(&self, store: &'a dyn LayerStore) -> Option<&'a Layer> {
        if self.belongs_to(store) {
            store.layer(self.id)
        } else {
            None
        }
    }
}

impl PartialEq for LayerHandle {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.store == other.store
    }
}

impl Eq for LayerHandle {}

/// A store for accessing layers and shared interners.
///
/// With the `std` feature a store is [`Sync`] ([`MaybeSync`]): composing
/// with [`crate::StageOptions::threads`] above one reads it from several
/// threads at once, and interns into its [`TokenInterner`] and
/// [`PathInterner`] through shared references.
///
/// Implement it for a `Sync` type. Cargo enables `std` for the whole build
/// when any crate in it does (`layerstack_io` does by default), so a store
/// that is not `Sync` compiles only until another dependency turns the
/// feature on. Without `std` the interners are not `Sync`, which is why
/// the bound depends on the feature.
pub trait LayerStore: MaybeSync {
    /// Retains affinity of the shared token/path domains. Moving this store or
    /// adding names preserves it; replacing either interner invalidates it.
    /// Adapters exposing these same interners share affinity. No layer content
    /// or generation is represented by this identity.
    ///
    /// Keep this provided method: a stage's reads compare the interners
    /// [`Self::tokens`] and [`Self::paths`] return with the ones it was
    /// composed with directly, so an identity reported otherwise would
    /// make edits ([`crate::LiveStage::apply`]) and reads disagree.
    fn identity(&self) -> crate::StoreIdentity {
        crate::StoreIdentity {
            tokens: self.tokens().affinity.clone(),
            paths: self.paths().affinity.clone(),
        }
    }

    /// An optional revision for the layer presence and generation evidence
    /// exposed by this store. Within one [`Self::identity`], equal revisions
    /// must guarantee that every layer has the same presence and generation
    /// ([`Layer::generation`], [`Layer::structural_generation`]).
    ///
    /// A store may advance the revision conservatively, for example when
    /// lending a mutable layer. Adapters can forward the revision only if
    /// they expose the same layer evidence as the underlying store.
    ///
    /// Existing implementations can keep the default `None` and continue
    /// to participate in per-layer generation checks.
    fn layer_change_revision(&self) -> Option<u64> {
        None
    }

    /// Returns a layer, if present.
    fn layer(&self, id: LayerId) -> Option<&Layer>;

    /// Whether the layer `id` is still loading: the store will hold it,
    /// but [`Self::layer`] does not return it yet.
    ///
    /// Composition asks only about a layer [`Self::layer`] did not return.
    /// A layer that is neither held nor pending is missing: it composes as a
    /// layer with no opinions, and composition reports it
    /// ([`crate::CompositionError::MissingLayer`]) unless the stage mutes
    /// it. A prim whose index reads a pending layer,
    /// as a layer of the stage's layer stack, a sublayer or the target of
    /// a reference or payload, is not composed: the stage lists it, with
    /// the layers it waits for, in [`crate::Stage::pending_prims`], and
    /// composes none of its descendants. Compose again once they load.
    ///
    /// A store that loads layers while a composition reads it makes a
    /// layer readable through [`Self::layer`] before it stops reporting it
    /// pending.
    ///
    /// Pending is for a store that knows a layer's id before its content,
    /// such as one that streams layers it has already named. An asset
    /// whose id the host has not answered for yet is unavailable instead
    /// ([`AssetAvailability::Unavailable`]): composition composes the prims
    /// that need it without it and asks for it
    /// ([`crate::Stage::asset_requests`], naming each prim), as
    /// `layerstack_io`'s document does for a source its storage cannot
    /// supply yet.
    ///
    /// The default reports no layer pending.
    fn is_layer_pending(&self, id: LayerId) -> bool {
        let _ = id;
        false
    }

    /// Returns a layer mutably, if present, for authoring.
    fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer>;

    /// Returns the shared token interner.
    fn tokens(&self) -> &TokenInterner;

    /// Returns the shared path interner.
    fn paths(&self) -> &PathInterner;

    /// The host's identifier of the layer `id` (`./set.usda`,
    /// `props.usdz[geo.usdc]`), if it has one: what diagnostics print for
    /// the layer ([`crate::CompositionError::display`],
    /// [`crate::EditError::display`]) instead of its id, written
    /// `@identifier@` as OpenUSD writes layers in its errors. An id derived
    /// from an identifier ([`LayerId::FIRST_DERIVED`]) is a hash that says
    /// nothing to a reader.
    ///
    /// Composition does not read it. The default names no layer, and
    /// diagnostics print `layer <id>`.
    fn layer_identifier(&self, id: LayerId) -> Option<&str> {
        let _ = id;
        None
    }

    /// Why the layer `id` cannot be saved where it was read, if the host
    /// knows it cannot: a package member, or a layer built from file
    /// format arguments ([`ReadOnlyReason`]). `None` for a layer the host
    /// can save, and for one it does not hold.
    ///
    /// Composition does not read it; a namespace edit refuses to change a
    /// layer it returns a reason for
    /// ([`crate::NamespaceError::ReadOnlyLayer`]). The default knows no
    /// read-only layer.
    fn layer_read_only(&self, id: LayerId) -> Option<ReadOnlyReason> {
        let _ = id;
        None
    }

    /// Returns the loaded layer that `asset_path`, anchored to the layer
    /// `anchor`, resolves to; `None` when it is not known.
    ///
    /// Importers resolve the asset paths they read before composition, but
    /// the asset path of a variable expression
    /// ([`crate::variable_expression`]) is only known once composition
    /// evaluates it, with the expression variables of the layer stack that
    /// authors it. Composition asks the store for an evaluated reference or
    /// payload path here, and reports one that does not resolve as
    /// [`CompositionError::UnresolvedAsset`]; it asks for a sublayer path
    /// through [`Self::asset_availability`], whose default asks here, and
    /// reports one that is [`AssetAvailability::Missing`] as
    /// [`CompositionError::UnresolvedSublayer`]. A host loads the paths
    /// [`crate::asset::expression_asset_paths`] lists before composing.
    ///
    /// The default knows no asset path.
    ///
    /// Spec: AOUSD Core §9.4 (relative asset paths are anchored to the
    /// layer that authors them). OpenUSD resolves the evaluated path with
    /// `SdfComputeAssetPathRelativeToLayer` (`pxr/usd/pcp/composeSite.cpp`).
    ///
    /// [`CompositionError::UnresolvedAsset`]: crate::CompositionError::UnresolvedAsset
    /// [`CompositionError::UnresolvedSublayer`]: crate::CompositionError::UnresolvedSublayer
    fn asset_layer(&self, anchor: LayerId, asset_path: &str) -> Option<LayerId> {
        let _ = (anchor, asset_path);
        None
    }
    /// Returns the host's asset availability without resolving or loading it.
    ///
    /// The default derives known layers from [`Self::asset_layer`]. Hosts
    /// supporting clip templates should also report confirmed missing candidates.
    fn asset_availability(&self, anchor: LayerId, asset_path: &str) -> AssetAvailability {
        self.asset_layer(anchor, asset_path)
            .map_or(AssetAvailability::Unavailable, AssetAvailability::Loaded)
    }
}

/// The store's read-only layer map and the revision advanced at every
/// mutable entry point. A mutable borrow can edit a layer until it ends
/// and the stage can observe the store again.
#[derive(Clone, Debug, Default)]
pub(crate) struct StoreLayers {
    layers: HashMap<LayerId, Layer>,
    revision: u64,
}

impl core::ops::Deref for StoreLayers {
    type Target = HashMap<LayerId, Layer>;

    fn deref(&self) -> &Self::Target {
        &self.layers
    }
}

impl StoreLayers {
    fn advance(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("layer store revision exhausted");
    }

    pub(crate) fn get_mut(&mut self, id: &LayerId) -> Option<&mut Layer> {
        self.advance();
        self.layers.get_mut(id)
    }

    fn insert(&mut self, id: LayerId, layer: Layer) {
        self.advance();
        self.layers.insert(id, layer);
    }

    pub(crate) fn remove(&mut self, id: &LayerId) -> Option<Layer> {
        let layer = self.layers.remove(id)?;
        self.advance();
        Some(layer)
    }

    fn reserve(&mut self, additional: usize) {
        self.layers.reserve(additional);
    }
}

/// A simple in-memory [`LayerStore`] implementation.
#[derive(Debug, Default)]
pub struct InMemoryStore {
    /// Shared token interner for all layers in the store ([`Self::tokens`]).
    pub(crate) tokens: TokenInterner,
    /// Shared path interner for all layers in the store ([`Self::paths`]).
    pub(crate) paths: PathInterner,
    /// Layers by id ([`Self::layer`], [`Self::layers`]): looked up on
    /// every composition and query path, so kept hashed, and listed in id
    /// order on demand.
    pub(crate) layers: StoreLayers,
    layer_insertions: u64,
    /// The layers asset paths resolve to, by the layer each path is
    /// anchored to, then by path, for [`LayerStore::asset_layer`].
    /// [`LayerId::UNRESOLVED`] records a confirmed missing asset.
    pub(crate) asset_layers: HashMap<LayerId, HashMap<Arc<str>, LayerId>>,
    /// The identifiers hosts named layers by
    /// ([`Self::set_layer_identifier`], [`LayerStore::layer_identifier`]).
    pub(crate) identifiers: HashMap<LayerId, Arc<str>>,
    /// The layers hosts marked as unsavable
    /// ([`Self::set_layer_read_only`], [`LayerStore::layer_read_only`]).
    pub(crate) read_only: HashMap<LayerId, ReadOnlyReason>,
    /// The generation and structural generation of each layer the host
    /// released ([`Self::release_layers`]) and has not inserted since, so
    /// that a later [`Self::insert_layer`] of its id continues them.
    pub(crate) released: HashMap<LayerId, (u64, u64)>,
}

impl InMemoryStore {
    /// The token interner every layer of the store shares. Interning
    /// takes `&self`; the interner itself cannot be replaced, which would
    /// invalidate the store's [`LayerStore::identity`] and every id its
    /// layers and stages hold.
    #[inline]
    #[must_use]
    pub fn tokens(&self) -> &TokenInterner {
        &self.tokens
    }

    /// The path interner every layer of the store shares; see
    /// [`Self::tokens`].
    #[inline]
    #[must_use]
    pub fn paths(&self) -> &PathInterner {
        &self.paths
    }

    /// Copies authored layers, bindings and interners into an independent domain.
    ///
    /// Existing token/path IDs retain their meanings in the snapshot. Future
    /// interning is independent: newly created IDs must not be mixed between the
    /// two stores. Their [`LayerStore::identity`] values differ so retained queries
    /// cannot reuse evidence from a divergent domain. Immutable numeric buffers
    /// and strings share ownership; layer maps, bindings and interner indexes copy.
    /// Mutating the snapshot does not publish edits to this store.
    #[must_use]
    pub fn snapshot(&self) -> Self {
        Self {
            tokens: self.tokens.snapshot(),
            paths: self.paths.snapshot(),
            layers: self.layers.clone(),
            layer_insertions: self.layer_insertions,
            asset_layers: self.asset_layers.clone(),
            identifiers: self.identifiers.clone(),
            read_only: self.read_only.clone(),
            released: self.released.clone(),
        }
    }

    /// Names the layer `layer` by `identifier`, the host's name for it
    /// (`./set.usda`, `props.usdz[geo.usdc]`), which diagnostics print in
    /// place of its id ([`LayerStore::layer_identifier`]). Composition does
    /// not read it, and the layer need not be held yet; a second call
    /// renames it.
    pub fn set_layer_identifier(&mut self, layer: LayerId, identifier: impl Into<Arc<str>>) {
        self.identifiers.insert(layer, identifier.into());
    }
    /// Marks the layer `layer` as one that cannot be saved where it was
    /// read, for `reason`, or with `None` as one that can
    /// ([`LayerStore::layer_read_only`]). The host that reads layers says
    /// so as it names them (`layerstack_io` marks the layers of a package
    /// and those built from format arguments); the layer need not be held
    /// yet, and its content and generations do not change.
    pub fn set_layer_read_only(&mut self, layer: LayerId, reason: Option<ReadOnlyReason>) {
        match reason {
            Some(reason) => {
                self.read_only.insert(layer, reason);
            }
            None => {
                self.read_only.remove(&layer);
            }
        }
    }
    /// Inserts (or replaces) a layer.
    /// Replacing a layer advances its generations so live stages detect reloads,
    /// even when the new layer happened to have the same generation counters.
    /// A layer inserted again after [`Self::release_layers`] released its id
    /// continues the generations the released one reached, as a replaced
    /// layer does: an id's generations never repeat in one store, so what a
    /// stage cached of the released content is never taken for the new.
    pub fn insert_layer(&mut self, mut layer: Layer) {
        debug_assert_ne!(layer.id, LayerId::UNRESOLVED, "reserved layer ID");
        let previous = match self.layers.get(&layer.id) {
            Some(previous) => Some((previous.generation, previous.structure)),
            None => {
                self.layer_insertions = self
                    .layer_insertions
                    .checked_add(1)
                    .expect("layer insertion count exhausted");
                self.released.remove(&layer.id)
            }
        };
        if let Some((generation, structure)) = previous {
            layer.generation = layer
                .generation
                .max(generation)
                .checked_add(1)
                .expect("layer generation exhausted");
            layer.change_history.clear();
            layer.structure = layer
                .structure
                .max(structure)
                .checked_add(1)
                .expect("layer structural generation exhausted");
        }
        self.layers.insert(layer.id, layer);
    }

    /// The layer `id`, if the store holds it.
    #[must_use]
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(&id)
    }

    /// The layer `id` for editing, if the store holds it. Edits through
    /// it are the host's: tell a live stage about them
    /// ([`crate::LiveStage::notify_layer_edit`] and its siblings).
    #[must_use]
    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.get_mut(&id)
    }

    /// Whether the store holds the layer `id`.
    #[must_use]
    pub fn contains_layer(&self, id: LayerId) -> bool {
        self.layers.contains_key(&id)
    }

    /// The number of layers the store holds.
    #[must_use]
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Number of insertions of previously nonresident layer IDs. Re-inserting
    /// a released layer advances this count. Replacing a resident layer,
    /// editing its contents, and removing a layer do not. Compare only within
    /// the same store to detect when there may be new identities to reserve.
    #[must_use]
    pub fn layer_insertions(&self) -> u64 {
        self.layer_insertions
    }

    /// The ids of the layers the store holds, in id order.
    #[must_use]
    pub fn layer_ids(&self) -> Vec<LayerId> {
        let mut ids: Vec<LayerId> = self.layers.keys().copied().collect();
        sort::sort_unstable(&mut ids);
        ids
    }

    /// The layers the store holds, in id order.
    pub fn layers(&self) -> impl Iterator<Item = &Layer> + '_ {
        self.layer_ids()
            .into_iter()
            .filter_map(move |id| self.layers.get(&id))
    }

    /// Removes the layer `id`, returning it. Bindings that name it stay.
    pub fn remove_layer(&mut self, id: LayerId) -> Option<Layer> {
        self.layers.remove(&id)
    }

    /// Releases the layers `layers`, which no stage composes, returning
    /// those the store held, in the order given. The store drops each with
    /// the bindings of the assets it names (those anchored to it) and
    /// records no change, as nothing composed reads them. The arcs and
    /// sublayers of the layers bound to one by asset path stop naming it by
    /// id and resolve through their bindings instead
    /// ([`Reference::deferred`], [`SublayerEntry::unresolved`]): the same
    /// asset paths, composing the same, so they record no change either.
    /// Bindings that name a released layer stay;
    /// [`Self::forget_unused_assets_bound_to`] forgets them, so composition
    /// asks for the asset again. Each id keeps its generations, so a layer
    /// inserted again under it ([`Self::insert_layer`]) continues them.
    ///
    /// A host releases what nothing holds to free its memory, as OpenUSD
    /// frees a layer once no layer stack or handle holds it
    /// (`SdfLayer`'s registry holds layers weakly, `pxr/usd/sdf/layerRegistry.h`);
    /// a stage that still composes a layer would lose its opinions without
    /// a notice, so the stages that do are the host's to keep it for
    /// ([`crate::Stage::used_layers`]). Tell each live stage on the store
    /// ([`crate::LiveStage::forget_released_layers`]), so it hears a later
    /// read of a layer as a new layer.
    pub fn release_layers(&mut self, layers: &[LayerId]) -> Vec<Layer> {
        let released: SortedSet<LayerId> = layers
            .iter()
            .copied()
            .filter(|id| self.layers.contains_key(id))
            .collect();
        let mut anchors: Vec<LayerId> = self
            .asset_layers
            .iter()
            .filter(|(anchor, assets)| {
                !released.contains(anchor) && assets.values().any(|id| released.contains(id))
            })
            .map(|(anchor, _)| *anchor)
            .collect();
        sort::sort_unstable(&mut anchors);
        for anchor in anchors {
            if let Some(layer) = self.layers.get_mut(&anchor) {
                layer.defer_arcs_to(&released);
            }
        }
        let mut removed = Vec::with_capacity(released.len());
        for &id in layers {
            let Some(layer) = self.layers.remove(&id) else {
                continue;
            };
            self.asset_layers.remove(&id);
            self.released
                .insert(id, (layer.generation, layer.structure));
            removed.push(layer);
        }
        removed
    }

    /// Forgets every asset path bound to the layer `layer` and records no
    /// change: for a layer released because no stage composes it
    /// ([`Self::release_layers`]), whose bindings no composed arc reads.
    /// Composition asks for each asset again
    /// ([`crate::Stage::asset_requests`]) when an arc naming it next
    /// composes, such as a payload loaded again or a sublayer authored
    /// again. [`Self::forget_assets_bound_to`] forgets them recording a
    /// change, so stages recompose the arcs that read them.
    pub fn forget_unused_assets_bound_to(&mut self, layer: LayerId) {
        for assets in self.asset_layers.values_mut() {
            assets.retain(|_, bound| *bound != layer);
        }
    }

    /// Every recorded asset binding, `(anchor, asset path, layer)`, sorted
    /// by anchor and path; [`LayerId::UNRESOLVED`] marks a confirmed missing
    /// asset.
    #[must_use]
    pub fn asset_bindings(&self) -> Vec<(LayerId, Arc<str>, LayerId)> {
        let mut bindings: Vec<_> = self
            .asset_layers
            .iter()
            .flat_map(|(anchor, assets)| {
                assets
                    .iter()
                    .map(|(path, layer)| (*anchor, path.clone(), *layer))
            })
            .collect();
        sort::sort_unstable(&mut bindings);
        bindings
    }

    /// Forgets every asset recorded missing, so composition asks for each
    /// again (as `PcpCache::Reload` retries invalid assets). Bindings to
    /// loaded layers stay.
    pub fn forget_missing_assets(&mut self) {
        for assets in self.asset_layers.values_mut() {
            assets.retain(|_, layer| *layer != LayerId::UNRESOLVED);
        }
    }

    /// Forgets every asset path bound to the layer `layer`, so composition
    /// asks for each again ([`crate::Stage::asset_requests`]). Each anchor
    /// that bound one records a structural change, as a changed binding
    /// does ([`Self::insert_asset_layer`]), so a live stage recomposes what
    /// those arcs reach.
    ///
    /// A host binds the assets of a layer the stage mutes before it is read
    /// to that layer's id, so their arcs compose muted without reading it,
    /// as OpenUSD composes them without opening it; once the layer is
    /// unmuted, forgetting them asks for the layer to be read.
    pub fn forget_assets_bound_to(&mut self, layer: LayerId) {
        for (anchor, assets) in &mut self.asset_layers {
            let forgotten: Vec<Arc<str>> = assets
                .iter()
                .filter(|(_, bound)| **bound == layer)
                .map(|(asset, _)| Arc::clone(asset))
                .collect();
            if forgotten.is_empty() {
                continue;
            }
            for asset in &forgotten {
                assets.remove(asset);
            }
            if let Some(source) = self.layers.get_mut(anchor) {
                let forgotten: Vec<&str> = forgotten.iter().map(|asset| &**asset).collect();
                if source.names_only_as_sublayers(&forgotten) {
                    source.record_layer_stack_change();
                } else {
                    let paths = source.deferred_arc_paths(&forgotten);
                    source.record_change(true, paths);
                }
            }
        }
    }

    /// Records that `asset_path`, anchored to the layer `anchor`, resolves
    /// to the layer `layer` (see [`LayerStore::asset_layer`]).
    ///
    /// A changed binding is a structural change of `anchor`. When deferred
    /// arcs ([`Reference::deferred`]) name the asset, it is recorded at the
    /// prims that author them, so a live stage recomposes only what those
    /// arcs reach; when only sublayers bound to no layer name it, as a
    /// change of the layer stacks holding `anchor` alone, which a live
    /// stage reports as the specs the layer brings or takes; otherwise at
    /// no known prim, which composes the stage anew.
    pub fn insert_asset_layer(&mut self, anchor: LayerId, asset_path: &str, layer: LayerId) {
        self.insert_asset_layers(anchor, [(asset_path, layer)]);
    }

    /// Records the layers several asset paths, anchored to the layer
    /// `anchor`, resolve to, as [`Self::insert_asset_layer`] does for each,
    /// recording one change of `anchor` for all of them.
    /// [`LayerId::UNRESOLVED`] records a confirmed missing asset.
    ///
    /// A path is taken as an [`Arc<str>`] or anything that converts into
    /// one, such as a `&str`, so a host that holds its paths shared stores
    /// them without copying.
    ///
    /// Binding the paths of an anchor the store does not hold yet records
    /// no change: no stage has seen the layer, so it changes nothing a
    /// stage composed. A host loading a layer and the bindings of its arcs
    /// together binds them before [`Self::insert_layer`], as an importer
    /// does.
    pub fn insert_asset_layers<A: Into<Arc<str>>>(
        &mut self,
        anchor: LayerId,
        bindings: impl IntoIterator<Item = (A, LayerId)>,
    ) {
        let assets = self.asset_layers.entry(anchor).or_default();
        let source = self.layers.get_mut(&anchor);
        let mut changed: Vec<Arc<str>> = Vec::new();
        for (asset_path, layer) in bindings {
            let asset_path: Arc<str> = asset_path.into();
            if source.is_none() {
                assets.insert(asset_path, layer);
            } else if assets.insert(Arc::clone(&asset_path), layer) != Some(layer) {
                changed.push(asset_path);
            }
        }
        if !changed.is_empty()
            && let Some(source) = source
        {
            let changed: Vec<&str> = changed.iter().map(|asset| &**asset).collect();
            if source.names_only_as_sublayers(&changed) {
                source.record_layer_stack_change();
            } else {
                let paths = source.deferred_arc_paths(&changed);
                source.record_change(true, paths);
            }
        }
    }

    /// Records the layers several asset paths of the arcs `anchor`
    /// authors resolve to, as [`Self::insert_asset_layers`] does, for a host
    /// that has just published those arcs' specs in an edit the stages
    /// recompose (a reload publishing a layer's new content with
    /// [`crate::Transaction::transfer_content`]): a path a deferred arc
    /// ([`Reference::deferred`]) names records its change as
    /// [`Self::insert_asset_layers`] does; the others record none, as the
    /// resolved arcs naming them carry their layers and were recomposed with
    /// their specs.
    pub fn insert_published_asset_layers<A: Into<Arc<str>>>(
        &mut self,
        anchor: LayerId,
        bindings: impl IntoIterator<Item = (A, LayerId)>,
    ) {
        let mut deferred: Vec<(Arc<str>, LayerId)> = Vec::new();
        let source = self.layers.get(&anchor);
        let assets = self.asset_layers.entry(anchor).or_default();
        for (asset_path, layer) in bindings {
            let asset_path: Arc<str> = asset_path.into();
            let named = source.is_some_and(|source| source.names_deferred_asset(&asset_path));
            if named {
                deferred.push((asset_path, layer));
            } else {
                assets.insert(asset_path, layer);
            }
        }
        if !deferred.is_empty() {
            self.insert_asset_layers(anchor, deferred);
        }
    }

    /// Reserves room for at least `additional` more layers, so inserting
    /// the layers of a large load does not grow the store's table again
    /// and again.
    pub fn reserve_layers(&mut self, additional: usize) {
        self.layers.reserve(additional);
    }

    /// Records a host-confirmed missing asset, invalidating its anchor layer.
    ///
    /// This lets value-clip templates distinguish a filename hole from a
    /// candidate that has not yet been resolved. A later [`Self::insert_asset_layer`]
    /// replaces this result and invalidates the same anchor.
    pub fn mark_asset_missing(&mut self, anchor: LayerId, asset_path: &str) {
        self.insert_asset_layer(anchor, asset_path, LayerId::UNRESOLVED);
    }

    /// Parses and interns an absolute prim path such as `/World/Rock`,
    /// returning its [`PathId`]. Interns nothing when `s` is rejected.
    ///
    /// Interning takes `&self`, so this works while the store is borrowed
    /// elsewhere, for example by a [`crate::StageView`].
    ///
    /// ```
    /// use layerstack::{InMemoryStore, PathError};
    ///
    /// let store = InMemoryStore::default();
    /// let rock = store.try_path("/World/Rock").unwrap();
    /// assert_eq!(store.paths().display(rock, store.tokens()), "/World/Rock");
    /// assert_eq!(store.try_path("World/Rock"), Err(PathError::NotAbsolute));
    /// assert_eq!(store.try_path("/.radius"), Err(PathError::InvalidPrimName));
    /// ```
    ///
    /// # Errors
    ///
    /// [`PathError`] when `s` is not absolute, has an empty segment, or has
    /// a segment that is not a prim name (an identifier).
    ///
    /// Spec: AOUSD Core §7.3.3 (`PrimName`), §8.5 (path grammar).
    pub fn try_path(&self, s: &str) -> Result<PathId, PathError> {
        crate::path::check_prim_names(s)?;
        Ok(self.paths.intern(Path::parse_absolute(s, &self.tokens)?))
    }

    /// Parses and interns an absolute prim path, as [`Self::try_path`]
    /// does: a shorthand for tests and examples.
    ///
    /// # Panics
    ///
    /// Panics if `s` is not a prim path such as `/World/Rock`.
    #[track_caller]
    pub fn path(&self, s: &str) -> PathId {
        self.try_path(s)
            .unwrap_or_else(|error| panic!("`{s}` is not a prim path: {error}"))
    }

    /// Parses a concrete property path such as `/World/Rock.radius`,
    /// interning its prim path and property name. Interns nothing when `s`
    /// is rejected.
    ///
    /// # Errors
    ///
    /// [`PropertyPathError`] when `s` is not a prim path followed by `.`
    /// and a property name: identifiers joined by `:`.
    ///
    /// Spec: AOUSD Core §7.3.3 (`PropertyName`), §8.5 (path grammar).
    pub fn try_property_path(&self, s: &str) -> Result<PropertyPath, PropertyPathError> {
        let (prim, property) = PropertyPath::split(s)?;
        crate::path::check_prim_names(prim)?;
        if !crate::path::is_property_name(property) {
            return Err(PropertyPathError::InvalidPropertyName);
        }
        PropertyPath::parse(s, &self.tokens, &self.paths)
    }

    /// Parses a concrete property path, as [`Self::try_property_path`]
    /// does: a shorthand for tests and examples.
    ///
    /// # Panics
    ///
    /// Panics if `s` is not a property path such as `/World/Rock.radius`.
    #[track_caller]
    pub fn property_path(&self, s: &str) -> PropertyPath {
        self.try_property_path(s)
            .unwrap_or_else(|error| panic!("`{s}` is not a property path: {error}"))
    }

    /// Parses a concrete relationship or connection target path: a prim
    /// path ([`Self::try_path`]) or, with a `.`, a property path
    /// ([`Self::try_property_path`]). Interns nothing when `s` is rejected.
    ///
    /// # Errors
    ///
    /// [`TargetPathError`] with the prim or property path's error.
    pub fn try_target_path(&self, s: &str) -> Result<TargetPath, TargetPathError> {
        if s.contains('.') {
            self.try_property_path(s)
                .map(TargetPath::Property)
                .map_err(TargetPathError::Property)
        } else {
            self.try_path(s)
                .map(TargetPath::Prim)
                .map_err(TargetPathError::Prim)
        }
    }

    /// Parses a concrete target path, as [`Self::try_target_path`] does: a
    /// shorthand for tests and examples.
    ///
    /// # Panics
    ///
    /// Panics if `s` is not a target path such as `/Prim` or
    /// `/Prim.attrName`.
    #[track_caller]
    pub fn target_path(&self, s: &str) -> TargetPath {
        self.try_target_path(s)
            .unwrap_or_else(|error| panic!("`{s}` is not a target path: {error}"))
    }

    /// Parses a spec path, which may select variants, such as
    /// `/World/Fern{season=autumn}.color`: the store's shorthand for
    /// [`SpecPath::parse`]. Interns nothing when `s` is rejected.
    ///
    /// # Errors
    ///
    /// [`SpecPathError`] when `s` is malformed, a prim or variant set name
    /// is not an identifier, the property is on the pseudo-root, or the
    /// property name is not identifiers joined by `:`.
    ///
    /// Spec: AOUSD Core §7.3.3 (names), §8.5 (path grammar).
    pub fn try_spec_path(&self, s: &str) -> Result<SpecPath, SpecPathError> {
        crate::spec_path::check_names(s)?;
        SpecPath::parse(s, &self.tokens, &self.paths)
    }

    /// Parses a spec path, as [`Self::try_spec_path`] does: a shorthand for
    /// tests and examples.
    ///
    /// # Panics
    ///
    /// Panics if `s` is not a spec path such as `/World/Fern{season=autumn}`.
    #[track_caller]
    pub fn spec_path(&self, s: &str) -> SpecPath {
        self.try_spec_path(s)
            .unwrap_or_else(|error| panic!("`{s}` is not a spec path: {error}"))
    }
}

impl LayerStore for InMemoryStore {
    fn layer_change_revision(&self) -> Option<u64> {
        Some(self.layers.revision)
    }

    fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(&id)
    }

    fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.get_mut(&id)
    }

    fn tokens(&self) -> &TokenInterner {
        &self.tokens
    }

    fn paths(&self) -> &PathInterner {
        &self.paths
    }

    fn layer_identifier(&self, id: LayerId) -> Option<&str> {
        self.identifiers.get(&id).map(|identifier| &**identifier)
    }

    fn layer_read_only(&self, id: LayerId) -> Option<ReadOnlyReason> {
        self.read_only.get(&id).copied()
    }

    fn asset_layer(&self, anchor: LayerId, asset_path: &str) -> Option<LayerId> {
        self.asset_layers
            .get(&anchor)?
            .get(asset_path)
            .copied()
            .filter(|id| *id != LayerId::UNRESOLVED)
    }
    fn asset_availability(&self, anchor: LayerId, asset_path: &str) -> AssetAvailability {
        match self
            .asset_layers
            .get(&anchor)
            .and_then(|assets| assets.get(asset_path))
        {
            Some(&LayerId::UNRESOLVED) => AssetAvailability::Missing,
            Some(&id) => AssetAvailability::Loaded(id),
            None => AssetAvailability::Unavailable,
        }
    }
}

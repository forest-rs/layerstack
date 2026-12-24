// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Asset resolution: mapping asset path URIs to layers.
//!
//! Asset paths appear in references, payloads, and sublayer includes. Before
//! composition can use them, they must be resolved to concrete [`LayerId`]s
//! with their layer data loaded into a [`LayerStore`].
//!
//! The [`AssetResolver`] trait defines this mapping. Implementations handle
//! the full resolution pipeline described in AOUSD Core §9:
//!
//! - Protocol handling (§9.3): interpreting URI schemes
//! - Relative path resolution (§9.4): resolving paths relative to an anchor
//! - Search path resolution (§9.5): searching configured directories
//! - Extension resolution (§9.6): probing `.usda` / `.usdc` / `.usd`
//! - Package resolution (§9.7): locating assets within USDZ archives
//!
//! [`UdimPattern`] spells UDIM texture tile sets (`color.<UDIM>.png`), whose
//! tiles resolve one by one as ordinary asset paths.
//!
//! # Absent assets
//!
//! The crates name an asset that is not there one way:
//!
//! - **unavailable**: the host has not answered for it yet, and it may
//!   still arrive ([`crate::AssetAvailability::Unavailable`],
//!   [`AssetResolveError::Unavailable`]). Composition asks for it
//!   ([`AssetRequest`]) and composes without it meanwhile.
//! - **missing** (or **not found**): confirmed absent
//!   ([`crate::AssetAvailability::Missing`],
//!   [`crate::InMemoryStore::mark_asset_missing`]).
//! - **unresolved**: the arc or sublayer contributes nothing, for any
//!   reason, missing or failed to read
//!   ([`crate::CompositionError::UnresolvedAsset`],
//!   [`crate::Reference::unresolved`]).
//! - **pending**: the layer's id is known and its content is loading
//!   ([`crate::LayerStore::is_layer_pending`], [`PendingPrim`]).
//!
//! [`AssetUse`] says what uses an asset: a sublayer, a reference or a
//! payload.
//!
//! # Usage pattern
//!
//! ```ignore
//! // 1. Build a resolver (implementation-specific).
//! let mut resolver = MyResolver::new(&["assets/", "shared/"]);
//!
//! // 2. Resolve asset paths — the resolver returns the layer.
//! let resolved = resolver.resolve(
//!     "props/robot.usda",
//!     Some(root_layer),
//!     store.tokens(),
//!     store.paths(),
//! )?;
//!
//! // 3. Insert the layer into your store (if it's new).
//! if let Some(layer) = resolved.layer {
//!     store.insert_layer(layer);
//! }
//!
//! // 4. Build the reference with the resolved LayerId.
//! let reference = Reference::with_asset(resolved.layer_id, target_path, "props/robot.usda");
//! ```

use alloc::{string::String, sync::Arc, vec::Vec};
use core::fmt;

mod format_args;
mod package_path;
mod udim;
pub(crate) mod values;
pub use format_args::{FORMAT_ARGS_DELIMITER, FormatArgs, FormatArgsError};
pub use package_path::PackagePath;
pub use udim::{UdimPattern, UdimTile};

use hashbrown::HashSet;

use crate::doc::VariantSelections;
use crate::{
    doc::{Layer, LayerId, LayerStore, Reference, VariantSets},
    interner::TokenInterner,
    listop::ListOp,
    path::{PathId, PathInterner},
    prim_index::ArcKind,
    spec_path::VariantSelectionSite,
};

/// An asset path a variable expression evaluates to, and the layer that
/// authors the expression, which a relative path is anchored to (see
/// [`expression_asset_paths`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExpressionAssetPath {
    /// The layer that authors the expression.
    pub anchor: LayerId,
    /// The evaluated asset path.
    pub asset_path: String,
}

/// An asset a deferred reference or payload ([`Reference::deferred`]) that
/// composition followed names, or a sublayer by asset path of a layer stack
/// it read ([`crate::SublayerEntry::unresolved`]), which the store does not
/// resolve yet ([`crate::AssetAvailability::Unavailable`]); see
/// [`Stage::asset_requests`](crate::Stage::asset_requests).
///
/// The arc or sublayer contributes nothing until the host loads `asset_path`, anchored
/// to `anchor`, records the result for [`LayerStore::asset_layer`] (for
/// example [`InMemoryStore::insert_asset_layer`], or
/// [`InMemoryStore::mark_asset_missing`] when it does not exist) and
/// composes again. A newly loaded layer may author deferred arcs of its own.
///
/// [`InMemoryStore::insert_asset_layer`]: crate::InMemoryStore::insert_asset_layer
/// [`InMemoryStore::mark_asset_missing`]: crate::InMemoryStore::mark_asset_missing
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AssetRequest {
    /// The layer that authors the arc or sublayer, which a relative path is
    /// anchored to.
    pub anchor: LayerId,
    /// The authored asset path (for a sublayer authored as a variable
    /// expression, the path it evaluates to).
    pub asset_path: String,
    /// The composed prim whose arc reached the asset; for a sublayer, the
    /// first prim to read its layer stack, the pseudo-root for the stage's
    /// own.
    pub prim: PathId,
    /// What uses the asset: a sublayer, a reference or a payload.
    pub used_by: AssetUse,
}

/// What uses an asset that composition asks for or could not resolve: a
/// sublayer of a layer stack, or a reference or payload arc.
///
/// Spec: AOUSD Core §10.3.1 (sublayers), §10.3.2.1 (references),
/// §10.3.2.2 (payloads).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum AssetUse {
    /// A sublayer a layer's `subLayers` names.
    Sublayer,
    /// A reference arc.
    Reference,
    /// A payload arc.
    Payload,
    /// An asset the registered format reading a layer asks for to build
    /// it, such as a file its source includes: part of that layer, not a
    /// layer of its own.
    Dependency,
}

impl AssetUse {
    /// The use in `snake_case`: `sublayer`, `reference`, `payload` or
    /// `dependency`, as bindings spell it. A new variant brings a new name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sublayer => "sublayer",
            Self::Reference => "reference",
            Self::Payload => "payload",
            Self::Dependency => "dependency",
        }
    }
    /// The use of the asset an arc of `kind` names: [`Self::Reference`] for
    /// [`ArcKind::References`], [`Self::Payload`] for
    /// [`ArcKind::Payloads`]; `None` for an arc that names no asset.
    #[must_use]
    pub const fn of_arc(kind: ArcKind) -> Option<Self> {
        match kind {
            ArcKind::References => Some(Self::Reference),
            ArcKind::Payloads => Some(Self::Payload),
            _ => None,
        }
    }
}

/// A prim composition did not compose because its index reads layers the
/// store has not loaded yet ([`LayerStore::is_layer_pending`]); see
/// [`Stage::pending_prims`](crate::Stage::pending_prims).
///
/// Neither the prim nor its descendants are on the stage, and its parent
/// does not list it, until the host loads `layers` and composes again.
/// A layer a stack reads only through a pending layer, such as a sublayer
/// of one, is not known yet, and may be pending in turn.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PendingPrim {
    /// The prim, or the pseudo-root when the stage's own layer stack reads
    /// a pending layer and no prim is composed.
    pub prim: PathId,
    /// The pending layers its index reads, each once, in the order
    /// composition met them.
    pub layers: Vec<LayerId>,
}

/// Returns the asset paths that composing the layer stack rooted at `root`
/// evaluates variable expressions to and that `store` does not resolve
/// ([`LayerStore::asset_layer`]), sorted.
///
/// The asset path of a sublayer, reference or payload may be a variable
/// expression (see [`crate::variable_expression`]), evaluated with the
/// expression variables of the layer stack that authors it, so an importer
/// cannot resolve it on its own. A host loads each path this lists,
/// anchored to its layer, records it for [`LayerStore::asset_layer`] (for
/// example [`InMemoryStore::insert_asset_layer`]) and asks again, until
/// nothing new resolves: a newly loaded layer may author expressions of its
/// own.
///
/// Every reference and payload the reachable layers author is visited, in
/// every variant branch, with the variables of each layer stack that
/// reaches it, so this may list paths composition does not follow.
///
/// OpenUSD resolves these paths during composition
/// (`_PcpComposeSiteReferencesOrPayloads` in `pxr/usd/pcp/composeSite.cpp`).
///
/// [`InMemoryStore::insert_asset_layer`]: crate::InMemoryStore::insert_asset_layer
#[must_use]
pub fn expression_asset_paths(store: &dyn LayerStore, root: LayerId) -> Vec<ExpressionAssetPath> {
    crate::expression_variables::walk(store, root).unresolved
}

/// Discovers unresolved expression assets with the root/session variables of
/// the explicit stack. Like `expression_asset_paths`, this visits potential
/// arcs in all variant branches and performs no I/O. AOUSD Core §9, §10.3.2.
#[must_use]
pub fn expression_asset_paths_for_stack(
    store: &dyn LayerStore,
    stack: crate::LayerStackIdentifier,
) -> Vec<ExpressionAssetPath> {
    crate::expression_variables::walk_identifier(store, stack).unresolved
}

/// Resolves the deferred references and payloads ([`Reference::deferred`])
/// of `layer` that `layer` selects itself, with `resolver`, and returns the
/// layers resolved anew, which the caller inserts into its store.
///
/// An arc inside a variant branch is resolved when, for that branch and
/// every branch enclosing it, `layer` authors the selection of that branch:
/// on a spec of the prim hosting its variant set, or in one of that prim's
/// variant branches. Composition may still select differently, through a
/// stronger layer or an arc; it asks for the arcs left deferred
/// ([`crate::Stage::asset_requests`]). An arc whose asset does not resolve
/// becomes [`Reference::unresolved`], as an importer records any other;
/// one the resolver cannot supply yet ([`AssetResolveError::Unavailable`])
/// stays deferred.
///
/// Importers call this once they have read the whole layer, when
/// [`AssetResolver::defers_variant_arcs`] is `true`. A payload the resolver
/// defers ([`AssetResolver::defers_payload`]) stays deferred.
///
/// Spec: AOUSD Core §10.3.2.5 (only the selected variant contributes).
pub fn resolve_selected_deferred_arcs(
    layer: &mut Layer,
    resolver: &mut dyn AssetResolver,
    tokens: &TokenInterner,
    paths: &PathInterner,
) -> Vec<Layer> {
    if resolver.defers_references_and_payloads() {
        return Vec::new();
    }
    let mut selected = HashSet::new();
    for (&host, spec) in layer.prims.iter().chain(
        layer
            .variant_prims
            .iter()
            .flat_map(|(host, specs)| specs.iter().map(move |spec| (host, spec))),
    ) {
        let mut add = |selections: &VariantSelections| {
            selected.extend(
                selections
                    .iter()
                    .map(|(set, variant)| VariantSelectionSite {
                        host_path: host,
                        set,
                        variant,
                    }),
            );
        };
        if let Some(selections) = spec.variant_selections() {
            add(selections);
        }
        for branch in spec.variant_branches() {
            add(&branch.spec.variant_selections);
        }
    }
    let anchor = layer.id;
    let mut resolved_layers = Vec::new();
    let mut resolve = |op: &mut ListOp<Reference>, payloads: bool| {
        let lists = op.explicit.iter_mut().chain([
            &mut op.prepend,
            &mut op.append,
            &mut op.delete,
            &mut op.add,
            &mut op.reorder,
        ]);
        for arc in lists.flatten().filter(|arc| arc.deferred) {
            let asset = arc.asset.clone().unwrap_or_default();
            if payloads && resolver.defers_payload(&asset) {
                continue;
            }
            *arc = match resolver.resolve(&asset, Some(anchor), tokens, paths) {
                Err(AssetResolveError::Unavailable) => continue,
                Ok(resolved) => {
                    resolved_layers.extend(resolved.layer);
                    Reference {
                        layer: resolved.layer_id,
                        deferred: false,
                        ..arc.clone()
                    }
                }
                Err(_) => Reference {
                    layer: LayerId::UNRESOLVED,
                    deferred: false,
                    ..arc.clone()
                },
            };
        }
    };
    let specs = layer
        .prims
        .iter_mut()
        .map(|(path, spec)| (*path, spec))
        .chain(
            layer
                .variant_prims
                .iter_mut()
                .flat_map(|(path, specs)| specs.iter_mut().map(move |spec| (*path, spec))),
        );
    for (path, spec) in specs {
        if !spec
            .outer_variant_sites()
            .iter()
            .all(|site| selected.contains(site))
        {
            continue;
        }
        if let Some(op) = spec.references.get_mut() {
            resolve(op, false);
        }
        if let Some(op) = spec.payloads.get_mut() {
            resolve(op, true);
        }
        if let Some(rare) = spec.authored_rare_mut() {
            resolve_branch_arcs(&mut rare.variant_sets, path, &selected, &mut resolve);
        }
    }
    resolved_layers
}

/// Resolves the deferred arcs of the branches of `sets`, variant sets of
/// the prim `host`, that `selected` selects (see
/// [`resolve_selected_deferred_arcs`]), and of the sets nested in them.
fn resolve_branch_arcs(
    sets: &mut VariantSets,
    host: PathId,
    selected: &HashSet<VariantSelectionSite>,
    resolve: &mut impl FnMut(&mut ListOp<Reference>, bool),
) {
    for (&set, set_spec) in sets {
        for (&variant, branch) in &mut set_spec.variants {
            if !selected.contains(&VariantSelectionSite {
                host_path: host,
                set,
                variant,
            }) {
                continue;
            }
            if let Some(op) = branch.references.get_mut() {
                resolve(op, false);
            }
            if let Some(op) = branch.payloads.get_mut() {
                resolve(op, true);
            }
            resolve_branch_arcs(&mut branch.variant_sets, host, selected, resolve);
        }
    }
}

/// The result of successfully resolving an asset path.
///
/// On the first resolution of a given path, `layer` is `Some` and the caller
/// should insert it into their [`LayerStore`]. On
/// subsequent resolutions of the same path (deduplication), `layer` is `None`.
#[derive(Clone, Debug)]
pub struct ResolvedAsset {
    /// The layer ID assigned to the resolved asset.
    pub layer_id: LayerId,
    /// The canonical resolved path, after search path and extension probing.
    ///
    /// This may differ from the input path (e.g., `"robot.usd"` might resolve
    /// to `"/assets/props/robot.usdc"`).
    pub resolved_path: Arc<str>,
    /// The resolved layer data, or `None` if this was a cache hit.
    ///
    /// When `Some`, the caller must insert this layer into their store before
    /// composition. When `None`, the layer was already returned by a previous
    /// call to [`AssetResolver::resolve`] for the same asset path.
    pub layer: Option<Layer>,
}

/// Reasons an asset path could not be resolved.
///
/// Spec: AOUSD Core §9.2 (asset identifiers), §9.5 (search path failure).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssetResolveError {
    /// The asset path could not be found after exhausting all search paths
    /// and extension probing.
    NotFound,
    /// The asset was located but does not read as a layer: malformed
    /// bytes, or a reader that refuses it. The text says why.
    Rejected(Arc<str>),
    /// The asset is in a format, or a version of one, the resolver does
    /// not read. The text says which.
    Unsupported(Arc<str>),
    /// Reading the asset would exceed a limit the host set. The text says
    /// which.
    LimitExceeded(Arc<str>),
    /// The asset was located but could not be loaded for another reason:
    /// storage failed, or the host's resolver did. The text says why.
    Failed(Arc<str>),
    /// The resolver cannot supply the asset yet, but may later: a host
    /// fetching sources asynchronously has not received it. It is neither
    /// found nor missing. Importers keep such an arc deferred
    /// ([`Reference::deferred`]) and such a sublayer by asset path
    /// ([`crate::SublayerEntry::unresolved`]), recording nothing in the
    /// store, so composition asks for it again
    /// ([`crate::Stage::asset_requests`]) until the host loads it.
    Unavailable,
}

impl fmt::Display for AssetResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::Rejected(message) => write!(f, "is rejected: {message}"),
            Self::Unsupported(message) => write!(f, "is not supported: {message}"),
            Self::LimitExceeded(message) => write!(f, "exceeds a limit: {message}"),
            Self::Failed(message) => write!(f, "could not be loaded: {message}"),
            Self::Unavailable => f.write_str("not available yet"),
        }
    }
}

impl core::error::Error for AssetResolveError {}

/// Resolves asset path strings to layers.
///
/// This trait is the standard interface for integrating external asset sources
/// (filesystems, databases, network services, USDZ packages) with
/// layerstack's composition pipeline. The resolver is responsible for:
///
/// 1. Locating the asset (applying search paths, extension probing, etc.)
/// 2. Loading and parsing the layer data
/// 3. Assigning a [`LayerId`] and returning the [`Layer`]; the resolver
///    owns the IDs of the layers it returns, and also allocates IDs for
///    layers loaded on its behalf ([`AssetResolver::allocate_layer_id`]),
///    keeping them below [`LayerId::FIRST_DERIVED`] unless it derives them
///    from identifiers as a loader does
/// 4. Deduplicating: repeated resolution of the same path returns the same
///    [`LayerId`] with `layer: None`
///
/// The caller is responsible for inserting returned layers into their
/// [`LayerStore`].
///
/// A resolver for a layer read on its own, such as text parsed alone, is
/// [`NoAssets`].
///
/// Spec: AOUSD Core §9 (asset resolution).
pub trait AssetResolver {
    /// Resolves an asset path, returning the layer data.
    ///
    /// The resolver uses the provided interners to build paths and tokens
    /// within the resolved layer, ensuring they share the same interning
    /// namespace as the rest of the scene.
    ///
    /// # Parameters
    ///
    /// - `asset_path`: the raw URI string from a reference, payload, or
    ///   sublayer include (e.g., `"props/robot.usda"`, `"./local.usda"`).
    /// - `anchor`: the [`LayerId`] of the layer containing the arc that
    ///   references this asset. Used for relative path resolution (§9.4).
    ///   `None` for top-level / root resolution.
    /// - `tokens`: shared token interner for the scene.
    /// - `paths`: shared path interner for the scene.
    ///
    /// # Returns
    ///
    /// A [`ResolvedAsset`] on success. If `resolved.layer` is `Some`, the
    /// caller must insert it into their store. If `None`, the layer was
    /// already returned by a previous call (deduplication hit).
    fn resolve(
        &mut self,
        asset_path: &str,
        anchor: Option<LayerId>,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError>;

    /// Returns the canonical resolved path for a previously resolved layer.
    ///
    /// Returns `None` if `id` was not produced by this resolver.
    fn resolved_path(&self, id: LayerId) -> Option<&str>;

    /// Allocates a [`LayerId`] for a layer loaded on this resolver's behalf
    /// by someone else: a layer inside a package that
    /// [`AssetResolver::resolve`] never sees, such as a member of a USDZ
    /// package read by `layerstack_io::usdz::read_usdz`.
    ///
    /// The layers this resolver returns and the layers it allocates IDs for
    /// end up in one store, so the resolver owns the one ID space for both:
    /// an allocated ID is never one it has returned or will return from
    /// [`AssetResolver::resolve`], and never allocated twice.
    ///
    /// `None`, the default, when the resolver does not allocate IDs for
    /// others; a package reader then fails rather than guess at free IDs.
    fn allocate_layer_id(&mut self) -> Option<LayerId> {
        None
    }

    /// Returns an already resident explicit package-member identity, when
    /// distinct from the package's outer root identity. Package readers use
    /// this to preserve self-reference semantics when a member becomes the
    /// first entry on reload. The default retains ordinary first-member aliases.
    /// AOUSD Core §9.7; OpenUSD `SdfLayer` package/member identifiers.
    fn existing_package_layer_id(&self, _package: LayerId, _member: &str) -> Option<LayerId> {
        None
    }

    /// Allocates or reuses an identity for a normalized member of `package`.
    /// A resolver retaining package sources can override this to keep member
    /// identities stable across reloads. The default allocates a fresh identity,
    /// preserving existing resolver behavior. Distinct package/member pairs
    /// must never share an identity. AOUSD Core §9.7 (package asset identity).
    fn allocate_package_layer_id(&mut self, _package: LayerId, _member: &str) -> Option<LayerId> {
        self.allocate_layer_id()
    }

    /// Whether to leave literal external references and payloads to
    /// composition, even those outside variants. Sublayers still resolve
    /// during import. A host enabling this must service
    /// [`crate::Stage::asset_requests`] until composition has what it needs.
    /// Takes precedence over [`Self::defers_variant_arcs`] and
    /// [`Self::defers_payload`]. Existing resolvers default to eager reads
    /// subject to those two policies.
    ///
    /// AOUSD Core §10.3.2.1–2 (references and payloads).
    fn defers_references_and_payloads(&self) -> bool {
        false
    }

    /// Whether importers using this resolver defer the references and
    /// payloads authored inside variant branches that the authoring layer
    /// does not select itself ([`Reference::deferred`]), instead of
    /// resolving every arc as they read the layer.
    ///
    /// A layer often authors a variant set whose branches each reference
    /// their own assets, and selects one of them, so resolving every branch
    /// reads assets composition never uses. An importer that defers resolves
    /// an arc inside a branch only when the layer's own selections select
    /// that branch and every branch enclosing it
    /// ([`resolve_selected_deferred_arcs`]); composition asks for the rest as
    /// it reaches them ([`Stage::asset_requests`]).
    ///
    /// The default, `false`, resolves every arc.
    ///
    /// Spec: AOUSD Core §10.3.2.5 (only the selected variant contributes).
    ///
    /// [`Stage::asset_requests`]: crate::Stage::asset_requests
    fn defers_variant_arcs(&self) -> bool {
        false
    }

    /// Whether importers using this resolver leave the payload to
    /// `asset_path` for composition to resolve ([`Reference::deferred`]),
    /// instead of resolving it as they read the layer.
    ///
    /// A payload to a dynamic file format targets the layer that the
    /// arguments composition gives it name, which no importer can know
    /// (see [`crate::dynamic_format`]); reading its asset without them
    /// reads a layer composition never uses. Composition asks for the
    /// layer it names ([`Stage::asset_requests`]).
    ///
    /// The default, `false`, resolves every payload.
    ///
    /// Spec: AOUSD Core §10.3.2.2 (payloads). OpenUSD opens a dynamic
    /// payload's layer with its arguments in `_EvalRefOrPayloadArcs`
    /// (`pxr/usd/pcp/primIndex.cpp`).
    ///
    /// [`Stage::asset_requests`]: crate::Stage::asset_requests
    fn defers_payload(&self, asset_path: &str) -> bool {
        let _ = asset_path;
        false
    }

    /// Whether the asset `asset_path`, authored in the layer `anchor`, is
    /// there to find: `Some(true)` when the resolver finds it,
    /// `Some(false)` when it can tell that nothing is there, and `None`
    /// when it cannot tell without loading it or cannot look (a host that
    /// supplies assets later), as the default answers. For assets that are
    /// not layers, such as a texture's image, whose bytes a validator
    /// never reads; it reads none.
    ///
    /// OpenUSD: `ArResolver::Resolve` returning an empty path for an
    /// asset it cannot find.
    ///
    /// Spec: AOUSD Core §9.4 (relative asset paths), §9.5 (search paths).
    fn asset_exists(&self, _asset_path: &str, _anchor: LayerId) -> Option<bool> {
        None
    }

    /// Returns `asset_path`, authored in the layer `anchor`, anchored to that
    /// layer: an identifier that names the same asset from any layer.
    /// `None` when it cannot be anchored, because the layer's location is
    /// not known or the path is an expression (`` `...` ``).
    ///
    /// The default anchors a path relative to its layer (`./bark.png`,
    /// `../shared/leaf.png`) against [`AssetResolver::resolved_path`] with
    /// [`anchor_asset_path`]; a search path (`textures/bark.png`) and an
    /// absolute path are normalized and kept, and a URI is kept as
    /// authored. OpenUSD's default resolver anchors a search path too when
    /// the anchored asset exists (`ArDefaultResolver::_CreateIdentifier`); a
    /// resolver that can look overrides this to do the same with
    /// [`create_identifier`], as `layerstack_io`'s document resolver does.
    ///
    /// Spec: AOUSD Core §9.4 (relative asset paths).
    fn anchor_asset_path(&self, asset_path: &str, anchor: LayerId) -> Option<String> {
        if asset_path.starts_with('`') {
            return None;
        }
        if !is_file_relative(&asset_path.replace('\\', "/")) {
            return anchor_asset_path(asset_path, "");
        }
        anchor_asset_path(asset_path, self.resolved_path(anchor)?)
    }
}

/// An [`AssetResolver`] that finds no asset: every asset path is
/// [`AssetResolveError::NotFound`], so the arcs and sublayers a layer
/// authors resolve to nothing and the layer reads on its own. For parsing
/// one layer alone (`layerstack_io::usda::read_usda`), tests and tools.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoAssets;

impl AssetResolver for NoAssets {
    fn resolve(
        &mut self,
        _: &str,
        _: Option<LayerId>,
        _: &TokenInterner,
        _: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError> {
        Err(AssetResolveError::NotFound)
    }

    fn resolved_path(&self, _: LayerId) -> Option<&str> {
        None
    }
}

/// Whether `asset_path` is relative to the layer that authors it or to a
/// search path: not empty, not from the root (`/`), and not a URI or a
/// drive (`https:`, `C:`).
fn is_relative(asset_path: &str) -> bool {
    if asset_path.is_empty() || asset_path.starts_with('/') {
        return false;
    }
    !asset_path.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Whether `asset_path` is relative to the layer that authors it: `./` or
/// `../` (OpenUSD's `_IsFileRelative` in `pxr/usd/ar/defaultResolver.cpp`).
/// Any other relative path is a search path.
fn is_file_relative(asset_path: &str) -> bool {
    asset_path.starts_with("./") || asset_path.starts_with("../")
}

/// Normalizes the asset path `path` as OpenUSD identifies an asset it has
/// not anchored (`TfNormPath`): empty and `.` segments are dropped and each
/// `..` removes the segment before it. A path relative to its layer (`./`
/// or `../`) stays marked as such, since it anchors to the layer; a search
/// path (`granite.usda`, `sub/../granite.usda`) does not; an absolute path
/// stays absolute, from `/` or from a drive root (`C:/`). A URI and an
/// expression are kept as authored.
///
/// Composition compares unresolved reference and payload arcs by this
/// identity, and flattening writes search and absolute paths with it
/// ([`AssetResolver::anchor_asset_path`]), so both agree.
///
/// OpenUSD: `_IsFileRelative`, `_IsSearchPath` and `_CreateIdentifier` in
/// `pxr/usd/ar/defaultResolver.cpp`.
#[must_use]
pub fn normalize_asset_path(path: &str) -> String {
    // AOUSD Core §9.7: normalize each package level independently; `..` in a
    // member must never consume an enclosing package segment.
    if path.contains('[') && !path.starts_with('`') {
        return PackagePath::parse(path, 32).map_or_else(
            |_| String::from(path),
            |parsed| parsed.with_outer(&normalize_asset_path(parsed.outer())),
        );
    }
    if let Some((drive, rest)) = drive_root(path) {
        return alloc::format!("{drive}{}", normalize_asset_path(rest));
    }
    let absolute = path.starts_with('/');
    if !absolute && (!is_relative(path) || path.starts_with('`')) {
        return String::from(path);
    }
    let file_relative = is_file_relative(path);
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." if segments.last().is_some_and(|last| *last != "..") => {
                segments.pop();
            }
            ".." if absolute => {}
            other => segments.push(other),
        }
    }
    let joined = segments.join("/");
    if absolute {
        alloc::format!("/{joined}")
    } else if file_relative && segments.first() != Some(&"..") {
        alloc::format!("./{joined}")
    } else {
        joined
    }
}

/// The identifier `asset_path`, authored in the layer at `layer_location`
/// (its resolved path), names, as OpenUSD's default resolver creates it
/// (`ArDefaultResolver::_CreateIdentifier` in
/// `pxr/usd/ar/defaultResolver.cpp`): [`anchor_asset_path`]'s, except that
/// a search path (`textures/bark.png`) is anchored to the layer's
/// directory when `exists` reports the asset there
/// (`/assets/textures/bark.png`), and otherwise kept, normalized, for a
/// search to find. `exists` is asked only about a search path, with the
/// anchored identifier, and never when the location is unknown (empty).
///
/// `None` as [`anchor_asset_path`] returns it: for an expression
/// (`` `...` ``), and for a path relative to its layer (`./bark.png`)
/// when the location is unknown.
///
/// Format arguments (`grid.usda:SDF_FORMAT_ARGS:rows=4`) are split off
/// first: `exists` is asked about the path without them, and they follow
/// the identifier as authored, as [`anchor_asset_path`] keeps them.
///
/// Spec: AOUSD Core §9.4 (relative asset paths), §9.5 (search paths).
#[doc(alias = "CreateIdentifier")]
#[must_use]
pub fn create_identifier(
    asset_path: &str,
    layer_location: &str,
    exists: impl FnOnce(&str) -> bool,
) -> Option<String> {
    let (stripped, arguments) = split_format_arguments(asset_path);
    if !arguments.is_empty() {
        return create_identifier(stripped, layer_location, exists)
            .map(|identifier| identifier + arguments);
    }
    let path = asset_path.replace('\\', "/");
    let search = !path.starts_with('`') && is_relative(&path) && !is_file_relative(&path);
    if search && !layer_location.is_empty() {
        // `_AnchorRelativePath` joins any relative path to the layer's
        // directory; only `./` and `../` are anchored without looking.
        let beside = anchor_asset_path(&alloc::format!("./{path}"), layer_location)?;
        if exists(&beside) {
            return Some(beside);
        }
    }
    anchor_asset_path(asset_path, layer_location)
}

/// The member `asset_path`, relative to its layer, names when it climbs
/// out of the innermost package around `authoring` (that layer's member
/// path, `inner.usdz[dir/b.usda]`): the climbing path joined to the
/// layer's directory and normalized, its leading `..` kept
/// (`inner.usdz[../a.png]` for `../../a.png`). OpenUSD writes this as the
/// anchored path and never resolves it: anchoring stays inside the
/// innermost package, so such a path names neither the package around it
/// nor anything outside it. `None` unless `asset_path` climbs out.
///
/// OpenUSD: `SdfComputeAssetPathRelativeToLayer`
/// (`pxr/usd/sdf/layerUtils.cpp`), which splits the innermost packaged
/// path (`ArSplitPackageRelativePathInner`), joins the normalized asset
/// path to its directory (`_AnchorRelativePath`, `TfStringCatPaths`) and
/// joins the result back (`ArJoinPackageRelativePath`), with no check
/// that it stays in the package. Spec: AOUSD Core §9.4, §9.7.
fn member_outside(asset_path: &str, authoring: &str) -> Option<String> {
    PackagePath::parse(asset_path, 32).ok()?;
    let authoring = PackagePath::parse(authoring, 32).ok()?;
    let directory = authoring.leaf().rsplit_once('/').map_or("", |(d, _)| d);
    let joined = if directory.is_empty() {
        String::from(asset_path)
    } else {
        alloc::format!("{directory}/{asset_path}")
    };
    let member = normalize_asset_path(&joined);
    if !member.starts_with("../") {
        return None;
    }
    Some(match authoring.members().split_last() {
        Some((_, enclosing)) => {
            let mut members = enclosing.to_vec();
            members.push(member);
            PackagePath::join(authoring.outer(), &members)
        }
        None => member,
    })
}

/// Splits a Windows drive root off `path`: `C:/a` is `("C:", "/a")`.
fn drive_root(path: &str) -> Option<(&str, &str)> {
    let bytes = path.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/')
        .then(|| path.split_at(2))
}

/// Anchors `asset_path` to the layer at `layer_location` (its resolved
/// path), as `ArDefaultResolver::_CreateIdentifier` anchors a path it
/// finds: a path relative to the layer (`./bark.png`, `../leaf.png`) is
/// joined to the layer's directory and normalized
/// ([`normalize_asset_path`]); any other path is normalized and kept, a
/// search path staying a search path. `None` for an expression
/// (`` `...` ``), or for a path relative to the layer when the location is
/// unknown (empty).
///
/// Inside a package (`pkg.usdz[set/rock.usda]`), a path relative to the
/// layer is anchored to the innermost packaged layer, as OpenUSD's
/// `SdfComputeAssetPathRelativeToLayer` anchors it, each package level
/// normalized on its own. A path that climbs out of that package
/// (`../../albedo.png`) is anchored, as OpenUSD writes it, to a member
/// that climbs out (`pkg.usdz[../albedo.png]`), which no package holds,
/// so it resolves to nothing, as in OpenUSD; it never names the package
/// around it or a file beside the package.
///
/// The location and the path may use `\` separators and a drive root
/// (`C:\assets\oak.usda`); the anchored path uses `/`, as OpenUSD's
/// `TfNormPath` writes it on Windows.
///
/// Format arguments (`grid.usda:SDF_FORMAT_ARGS:rows=4`) are split off
/// before anchoring and follow the anchored path as authored, outside
/// any package brackets (`pkg.usdz[sub/grid.usda]:SDF_FORMAT_ARGS:rows=4`),
/// as OpenUSD's `SdfComputeAssetPathRelativeToLayer` splits and rejoins
/// them (`Sdf_SplitIdentifier`, `Sdf_CreateIdentifier`;
/// `pxr/usd/sdf/layerUtils.cpp:83-89`). `None` when nothing precedes them.
///
/// Spec: AOUSD Core §9.4 (relative asset paths).
#[must_use]
pub fn anchor_asset_path(asset_path: &str, layer_location: &str) -> Option<String> {
    if asset_path.starts_with('`') {
        return None;
    }
    let (stripped, arguments) = split_format_arguments(asset_path);
    if !arguments.is_empty() {
        if stripped.is_empty() {
            return None;
        }
        return anchor_asset_path(stripped, layer_location).map(|anchored| anchored + arguments);
    }
    let asset_path = asset_path.replace('\\', "/");
    if !is_file_relative(&asset_path) {
        return Some(normalize_asset_path(&asset_path));
    }
    if layer_location.contains('[') {
        let location = PackagePath::parse(layer_location, 32).ok()?;
        let (first, rest) = location.members().split_first()?;
        let authoring = PackagePath::join(first, rest);
        let member = PackagePath::anchor_member(&asset_path, &authoring)
            .or_else(|| member_outside(&asset_path, &authoring))?;
        return Some(alloc::format!(
            "{}[{member}]",
            host_relative(&location.outer().replace('\\', "/"))
        ));
    }
    if layer_location.is_empty() {
        return None;
    }
    let location = layer_location.replace('\\', "/");
    // A location relative to wherever its host resolves from anchors to a
    // path relative to the same place, marked so (`./set/bark.png` from
    // `set/oak.usda`, `./bark.png` from `oak.usda`): never the absolute
    // `/bark.png`, nor the search path `set/bark.png`, which names another
    // asset once written in a layer.
    let joined = match location.rfind('/') {
        Some(end) => alloc::format!("{}/{asset_path}", host_relative(&location[..end])),
        None if !is_relative(&location) => alloc::format!("/{asset_path}"),
        None => asset_path,
    };
    Some(normalize_asset_path(&joined))
}

/// `asset`'s path and its format arguments, the delimiter included, as
/// authored (`Sdf_SplitIdentifier`, `pxr/usd/sdf/assetPathResolver.cpp`);
/// the arguments are empty when there are none.
fn split_format_arguments(asset: &str) -> (&str, &str) {
    asset
        .find(FORMAT_ARGS_DELIMITER)
        .map_or((asset, ""), |at| asset.split_at(at))
}

/// `location`, a location relative to wherever its host resolves from
/// (`set/oak.usda`), as a path relative to the layer that writes it
/// (`./set/oak.usda`), so that what is joined to it is not read as a
/// search path (AOUSD Core §9.5); any other location, absolute, a URI or
/// already relative to its layer, as it is.
fn host_relative(location: &str) -> alloc::borrow::Cow<'_, str> {
    if is_relative(location) && !is_file_relative(location) {
        alloc::borrow::Cow::Owned(alloc::format!("./{location}"))
    } else {
        alloc::borrow::Cow::Borrowed(location)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_paths_normalize_as_openusd_identifies_them() {
        for (path, normalized) in [
            ("./granite.usda", "./granite.usda"),
            ("./deep/../granite.usda", "./granite.usda"),
            ("../rock/./granite.usda", "../rock/granite.usda"),
            ("./../granite.usda", "../granite.usda"),
            ("granite.usda", "granite.usda"),
            ("deep/../granite.usda", "granite.usda"),
            ("/assets/./deep/../granite.usda", "/assets/granite.usda"),
            (
                "https://example.com/a/../b.usda",
                "https://example.com/a/../b.usda",
            ),
            ("", ""),
            ("C:/assets/./deep/../granite.usda", "C:/assets/granite.usda"),
        ] {
            assert_eq!(normalize_asset_path(path), normalized, "{path}");
        }
    }

    #[test]
    fn layer_relative_paths_are_anchored_to_their_layer() {
        let layer = "/assets/trees/oak.usda";
        for (path, anchored) in [
            ("./bark.png", "/assets/trees/bark.png"),
            ("../shared//leaf.png", "/assets/shared/leaf.png"),
            ("textures/./bark.png", "textures/bark.png"),
            ("/abs/./bark.png", "/abs/bark.png"),
            (
                "https://example.com/bark.png",
                "https://example.com/bark.png",
            ),
            ("C:/bark.png", "C:/bark.png"),
            ("", ""),
        ] {
            assert_eq!(
                anchor_asset_path(path, layer).as_deref(),
                Some(anchored),
                "{path}"
            );
        }
        // A Windows location: `\` separators and a drive root.
        let windows = "C:\\assets\\trees\\oak.usda";
        for (path, anchored) in [
            ("./bark.png", "C:/assets/trees/bark.png"),
            ("../../../shared/leaf.png", "C:/shared/leaf.png"),
            (".\\textures\\bark.png", "C:/assets/trees/textures/bark.png"),
        ] {
            assert_eq!(
                anchor_asset_path(path, windows).as_deref(),
                Some(anchored),
                "{path}"
            );
        }
        assert_eq!(
            anchor_asset_path("./bark.png", "C:\\assets/mixed\\oak.usda").as_deref(),
            Some("C:/assets/mixed/bark.png")
        );
        assert_eq!(anchor_asset_path("`${X}.png`", layer), None);
        // A location relative to its host's root stays relative.
        for (path, location, anchored) in [
            ("./bark.png", "oak.usda", "./bark.png"),
            ("../bark.png", "oak.usda", "../bark.png"),
            ("./bark.png", "trees/oak.usda", "./trees/bark.png"),
            ("../bark.png", "trees/oak.usda", "./bark.png"),
            ("../../bark.png", "trees/oak.usda", "../bark.png"),
            ("./bark.png", "./trees/oak.usda", "./trees/bark.png"),
            ("./bark.png", "../trees/oak.usda", "../trees/bark.png"),
            (
                "./bark.png",
                "set/oak.usdz[a/b.usda]",
                "./set/oak.usdz[a/bark.png]",
            ),
            ("./bark.png", "oak.usdz[b.usda]", "./oak.usdz[bark.png]"),
        ] {
            assert_eq!(
                anchor_asset_path(path, location).as_deref(),
                Some(anchored),
                "{path} in {location}"
            );
        }
        assert_eq!(
            anchor_asset_path("./a.png", "/p/a.usdz[b.usda]").as_deref(),
            Some("/p/a.usdz[a.png]")
        );
        assert_eq!(
            anchor_asset_path("../a.png", "/p/a.usdz[inner.usdz[dir/b.usda]]").as_deref(),
            Some("/p/a.usdz[inner.usdz[a.png]]")
        );
        // A path climbing out of its package names a member that climbs
        // out, as OpenUSD anchors it, which nothing resolves; never the
        // package around it, nor a file beside it.
        for (path, location, anchored) in [
            ("../a.png", "/p/a.usdz[b.usda]", "/p/a.usdz[../a.png]"),
            ("./../a.png", "/p/a.usdz[b.usda]", "/p/a.usdz[../a.png]"),
            (
                "../../a.png",
                "/p/a.usdz[dir/b.usda]",
                "/p/a.usdz[../a.png]",
            ),
            (
                "../../a.png",
                "/p/a.usdz[inner.usdz[dir/b.usda]]",
                "/p/a.usdz[inner.usdz[../a.png]]",
            ),
            (
                "../a.png",
                "/p/a.usdz[inner.usdz[b.usda]]",
                "/p/a.usdz[inner.usdz[../a.png]]",
            ),
            (
                "../set/../../a.usdz[t.png]",
                "set/a.usdz[b.usda]",
                "./set/a.usdz[../../a.usdz[t.png]]",
            ),
        ] {
            assert_eq!(
                anchor_asset_path(path, location).as_deref(),
                Some(anchored),
                "{path} in {location}"
            );
        }
        assert_eq!(anchor_asset_path("../a[b", "/p/a.usdz[b.usda]"), None);
        // Format arguments follow the anchored path as authored, outside
        // the package brackets, as `SdfComputeAssetPathRelativeToLayer`
        // appends them.
        for (path, location, anchored) in [
            (
                "./t/grid.usda:SDF_FORMAT_ARGS:b=2&a=1",
                "/p/a.usdz[dir/b.usda]",
                "/p/a.usdz[dir/t/grid.usda]:SDF_FORMAT_ARGS:b=2&a=1",
            ),
            (
                "./t/grid.usda:SDF_FORMAT_ARGS:a=x/y",
                "/p/set/b.usda",
                "/p/set/t/grid.usda:SDF_FORMAT_ARGS:a=x/y",
            ),
        ] {
            assert_eq!(
                anchor_asset_path(path, location).as_deref(),
                Some(anchored),
                "{path} in {location}"
            );
        }
        assert_eq!(anchor_asset_path(":SDF_FORMAT_ARGS:a=b", "/p/b.usda"), None);
    }

    #[test]
    fn identifiers_anchor_search_paths_found_beside_their_layer() {
        let layer = "/assets/oak.usda";
        let found = |identifier: &str| identifier == "/assets/textures/bark.png";
        for (path, identifier) in [
            ("textures/bark.png", "/assets/textures/bark.png"),
            ("textures/./bark.png", "/assets/textures/bark.png"),
            ("textures/moss.png", "textures/moss.png"),
            ("./textures/moss.png", "/assets/textures/moss.png"),
            ("/abs/bark.png", "/abs/bark.png"),
            (
                "https://example.com/bark.png",
                "https://example.com/bark.png",
            ),
            ("", ""),
        ] {
            assert_eq!(
                create_identifier(path, layer, found).as_deref(),
                Some(identifier),
                "{path}"
            );
        }
        assert_eq!(create_identifier("`\"a.png\"`", layer, found), None);
        // An unknown location keeps a search path and asks nothing.
        let unasked = |_: &str| -> bool { panic!("asked") };
        assert_eq!(
            create_identifier("textures/bark.png", "", unasked).as_deref(),
            Some("textures/bark.png")
        );
        assert_eq!(create_identifier("./bark.png", "", unasked), None);
        // A package member's search path is looked for inside the package.
        let packaged = |identifier: &str| identifier == "/p/a.usdz[textures/bark.png]";
        assert_eq!(
            create_identifier("textures/bark.png", "/p/a.usdz[b.usda]", packaged).as_deref(),
            Some("/p/a.usdz[textures/bark.png]")
        );
    }

    #[test]
    fn the_default_keeps_search_paths() {
        struct Located;
        impl AssetResolver for Located {
            fn resolve(
                &mut self,
                _: &str,
                _: Option<LayerId>,
                _: &TokenInterner,
                _: &PathInterner,
            ) -> Result<ResolvedAsset, AssetResolveError> {
                Err(AssetResolveError::NotFound)
            }
            fn resolved_path(&self, id: LayerId) -> Option<&str> {
                (id == LayerId(1)).then_some("/assets/oak.usda")
            }
        }
        let anchor = |path| Located.anchor_asset_path(path, LayerId(1));
        assert_eq!(anchor("./bark.png").as_deref(), Some("/assets/bark.png"));
        assert_eq!(
            anchor("textures/../textures/bark.png").as_deref(),
            Some("textures/bark.png")
        );
        assert_eq!(anchor("/abs.png").as_deref(), Some("/abs.png"));
        assert_eq!(Located.anchor_asset_path("./bark.png", LayerId(2)), None);
    }
}

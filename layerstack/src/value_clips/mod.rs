// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Prepared runtime value clips with explicit resident-asset lookup.
//!
//! Core preparation owns metadata composition, schedules and immutable raw
//! property snapshots. Hosts own loading and availability; numeric queries do
//! no I/O. Clip layers are raw sources: their arcs, variants and metadata are
//! not composed. Default-time queries do not read clips. AOUSD Core §12.3;
//! OpenUSD 26.11 `usd/clipSetDefinition.cpp`, `clipCache.cpp`, `clipSet.cpp`.

mod demand;
mod eval;
mod instance_key;
mod template;
use crate::prim_index::{OpinionSource, PrimIndex, SourcedOpinion};
use crate::sort;
use crate::sorted::SortedMap;
use crate::spec_path::{SpecComponent, VariantSelectionSite};
use crate::spline::KnotInterp;
use crate::{
    AssetAvailability, FieldValue, HashMap, HashSet, InterpolationType, LayerId, LayerOffset,
    LayerStore, ListOp, NodeId, OpinionKey, OpinionValue, Path, PathId, PropertyPath, PropertySpec,
    PropertyType, SpecPath, TokenId, Value, Variability,
};
use alloc::{boxed::Box, sync::Arc, vec::Vec};
pub(crate) use demand::AuthoringClipSet;
pub use demand::{ClipDemand, ClipDemandReason, ClipQueryPlan};
pub use eval::ClipEvalError;
use eval::PreparedClipProperty;

/// Sorts `(time, item)` pairs by time, stably: pairs at one time keep
/// their authored order, as a jump discontinuity in `times` needs. Each
/// item type shares one instance of the standard library's sort across
/// the clip code.
fn sort_by_time<T>(pairs: &mut [(f64, T)]) {
    sort::sort_by(pairs, |a, b| a.0.total_cmp(&b.0));
}
pub(crate) use instance_key::{ClipInstanceKey, instance_keys};

/// Why the host should resolve this clip-related asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ClipAssetRole {
    /// An explicitly listed value-clip layer.
    Value,
    /// An explicitly authored manifest layer.
    Manifest,
    /// One filename derived from a template's authored time range.
    TemplateCandidate,
}
/// Why an asset is unavailable to preparation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ClipAssetUnavailable {
    /// The host confirmed that it does not exist.
    Missing,
    /// The host has not answered yet; the asset may still arrive.
    Unanswered,
    /// A binding exists, but its layer is not resident in the store.
    NotResident(LayerId),
}
/// Resident availability, without filesystem probing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClipAssetStatus {
    /// This layer was available to preparation.
    Loaded(LayerId),
    /// Host action is needed, or the asset was confirmed missing.
    Unavailable(ClipAssetUnavailable),
}
/// An inspectable clip asset use, anchored to the metadata's authoring layer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub struct ClipAssetRequest {
    /// Composed prim that owns this independent clip definition.
    pub owner: PathId,
    /// Clip-set name within that prim.
    pub set_name: Arc<str>,
    /// Metadata asset anchor layer.
    pub anchor: LayerId,
    /// Variant-qualified metadata source, retained for navigation.
    pub source: SpecPath,
    /// Authored or template-derived identifier, before host anchoring.
    pub identifier: Arc<str>,
    /// Value layer, manifest, or template candidate.
    pub role: ClipAssetRole,
    /// Availability observed when the stage was prepared.
    pub status: ClipAssetStatus,
}
/// A recoverable preparation limitation or malformed definition.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ClipIssueKind {
    /// Missing or incompatible clip metadata.
    InvalidMetadata(&'static str),
    /// Invalid, excessive or nonfinite template range/pattern.
    InvalidTemplate,
    /// At least one candidate has not been resolved; no partial schedule is used.
    UnresolvedTemplate,
    /// A clip spline uses unsupported looping or regressive tangents.
    UnsupportedSpline,
    /// The evaluator rejected a malformed sample schedule.
    InvalidSchedule,
    /// An asset path value a clip layer (or the manifest) authors as a
    /// variable expression failed to evaluate with the variables of the
    /// node that introduces the clips; it reads as authored, naming no
    /// asset. The clip set stays whole: its values read and flatten as
    /// OpenUSD's. OpenUSD warns when the value is read (`_AssetPathToStage`
    /// in `pxr/usd/usd/stage.cpp`).
    AssetExpression {
        /// The clip or manifest layer that authors the expression.
        layer: LayerId,
        /// The expression as authored, backticks included.
        expression: alloc::string::String,
        /// Why it failed to parse or evaluate, in order.
        errors: Vec<crate::variable_expression::ExpressionError>,
    },
}
/// Structured preparation diagnostic; other independent sets remain usable.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub struct ClipIssue {
    /// Composed owner of the clip set.
    pub owner: PathId,
    /// Clip-set name.
    pub set_name: Arc<str>,
    /// Asset anchor layer.
    pub anchor: LayerId,
    /// Metadata source spec.
    pub source: SpecPath,
    /// Machine-readable limitation or violated invariant.
    pub kind: ClipIssueKind,
}
/// One fully projected discrete clip source and its per-sample asset anchors.
pub(crate) struct FlattenClip {
    pub(crate) opinion: SourcedOpinion,
    pub(crate) anchors: Vec<Option<LayerId>>,
}
/// Actual source of one bracketing clip sample.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ClipSampleSource {
    /// Raw clip layer, or manifest layer for its fallback; absent for a gap or
    /// an automatically generated manifest.
    pub layer: Option<LayerId>,
    /// Property path in the raw layer's namespace.
    pub spec_path: SpecPath,
    /// Sample position on the composed stage timeline.
    pub stage_time: f64,
    /// Mapped time on the clip's internal timeline.
    pub clip_time: f64,
    /// Index in the prepared value-clip array.
    pub clip_index: usize,
}
/// Manifest-selected runtime value representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipValueMode {
    /// Values come from discrete clip time samples.
    TimeSamples,
    /// Values come from native clip splines; no discrete sample inventory exists.
    Spline,
}
/// Clip resolution evidence, owned independently of query scratch storage.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ClipValueSource {
    /// Representation selected by the manifest declaration.
    pub mode: ClipValueMode,
    /// Clip-set identity within its owner.
    pub set_name: Arc<str>,
    /// Composed metadata owner.
    pub owner: PathId,
    /// Metadata's asset anchor; distinct from the actual value layer.
    pub anchor: LayerId,
    /// The node of the queried prim's composition graph
    /// ([`Prim::composition_graph`](crate::Prim::composition_graph)) whose
    /// site authors the clip set; its strength places the clips among the
    /// prim's opinions. OpenUSD: `UsdResolveInfo::GetNode` for a clips
    /// source.
    pub node: NodeId,
    /// Lower bracketing source.
    pub lower: ClipSampleSource,
    /// Upper bracketing source.
    pub upper: ClipSampleSource,
}
/// A validated explicit schedule: clip paths, activations and `times`
/// ([`Catalog::explicit_schedule`]).
type ExplicitSchedule = (Vec<Arc<str>>, Vec<(f64, usize)>, Vec<(f64, f64)>);
/// A prim's attribute specs in a clip, sorted by name.
///
/// A prim has a few attributes, so a sorted vector rather than a map
/// compiled for this one table.
#[derive(Clone, Debug, Default)]
struct Properties(Vec<(TokenId, Arc<PropertySpec>)>);
impl Properties {
    /// The specs `specs` names, the last of each name kept.
    fn new(mut specs: Vec<(TokenId, Arc<PropertySpec>)>) -> Self {
        sort::sort_by_key(&mut specs, |(name, _)| *name);
        // Of equal names, the stable sort keeps the last in place last.
        let mut properties: Vec<(TokenId, Arc<PropertySpec>)> = Vec::with_capacity(specs.len());
        for (name, spec) in specs {
            match properties.last_mut() {
                Some(last) if last.0 == name => last.1 = spec,
                _ => properties.push((name, spec)),
            }
        }
        Self(properties)
    }
    /// The spec named `name`.
    fn get(&self, name: &TokenId) -> Option<&Arc<PropertySpec>> {
        let at = self.position(*name).ok()?;
        Some(&self.0[at].1)
    }
    /// The spec named `name`, mutably.
    fn get_mut(&mut self, name: &TokenId) -> Option<&mut Arc<PropertySpec>> {
        let at = self.position(*name).ok()?;
        Some(&mut self.0[at].1)
    }
    /// Sets the spec named `name`.
    fn insert(&mut self, name: TokenId, spec: Arc<PropertySpec>) {
        match self.position(name) {
            Ok(at) => self.0[at].1 = spec,
            Err(at) => self.0.insert(at, (name, spec)),
        }
    }
    /// Where the spec named `name` is, or would go.
    fn position(&self, name: TokenId) -> Result<usize, usize> {
        self.0.binary_search_by_key(&name, |(at, _)| *at)
    }
}
#[derive(Clone, Debug, Default)]
struct RawLayer {
    properties: HashMap<PathId, Properties>,
    /// The attribute specs inside variant branches, by prim path and the
    /// selections that enclose them, outermost first: those of the prims
    /// a branch holds (`/C{v=one}Child`), and those of a prim's variant
    /// specs (`/C{v=one}`).
    branches: HashMap<(PathId, Vec<VariantSelectionSite>), Properties>,
}
impl RawLayer {
    fn capture(store: &dyn LayerStore, id: LayerId) -> Option<Self> {
        let layer = store.layer(id)?;
        let attributes = |properties: &[crate::PropertyEntry]| {
            Properties::new(
                properties
                    .iter()
                    .filter(|p| p.spec.kind == crate::PropertyKind::Attribute)
                    .map(|p| (p.name, p.spec.clone()))
                    .collect(),
            )
        };
        let mut raw = Self::default();
        let branch_specs = layer
            .variant_prims()
            .iter()
            .flat_map(|(&path, specs)| specs.iter().map(move |spec| (path, spec)));
        for (path, spec) in layer
            .prims
            .iter()
            .map(|(&path, spec)| (path, spec))
            .chain(branch_specs)
        {
            let sites = spec.outer_variant_sites().to_vec();
            raw.capture_variants(path, &sites, spec.variant_sets(), &attributes);
            if sites.is_empty() {
                raw.properties.insert(path, attributes(&spec.properties));
            } else {
                raw.branches
                    .insert((path, sites), attributes(&spec.properties));
            }
        }
        Some(raw)
    }
    /// Captures the attributes of the variant specs `sets` holds, of the
    /// prim at `path` inside the branches `sites`, and of those nested in
    /// them.
    fn capture_variants(
        &mut self,
        path: PathId,
        sites: &[VariantSelectionSite],
        sets: &crate::VariantSets,
        attributes: &impl Fn(&[crate::PropertyEntry]) -> Properties,
    ) {
        for (&set, set_spec) in sets {
            for (&variant, spec) in &set_spec.variants {
                let mut inner = sites.to_vec();
                inner.push(VariantSelectionSite {
                    host_path: path,
                    set,
                    variant,
                });
                self.capture_variants(path, &inner, &spec.variant_sets, attributes);
                self.branches
                    .insert((path, inner), attributes(&spec.properties));
            }
        }
    }
    /// The attributes of the spec at `path`, a prim or variant spec path.
    fn at(&self, path: &SpecPath) -> Option<&Properties> {
        if !path.has_variant_selections() {
            return self.properties.get(&path.prim_path());
        }
        self.branches
            .get(&(path.prim_path(), path.variant_selection_sites().collect()))
    }
}
/// The clips' spec path for a node whose site continues past the anchor's
/// with `rest`: `rest` after `clip_root` (`primPath`, which may select
/// variants itself), its variant selections hosted where they fall.
fn clip_spec_path(
    paths: &crate::PathInterner,
    clip_root: &SpecPath,
    rest: &[SpecComponent],
) -> SpecPath {
    let mut prim = paths.resolve(clip_root.prim_path()).clone();
    let mut sites: Vec<_> = clip_root.variant_selection_sites().collect();
    for component in rest {
        match *component {
            SpecComponent::Prim(name) => prim = prim.join(&[name]),
            SpecComponent::VariantSelection { set, variant } => {
                sites.push(VariantSelectionSite {
                    host_path: paths.intern(prim.clone()),
                    set,
                    variant,
                });
            }
        }
    }
    SpecPath::from_variant_selection_sites(paths.intern(prim), &sites, paths)
}
#[derive(Clone, Debug)]
struct Definition {
    owner: PathId,
    name: Arc<str>,
    /// The strongest site authoring asset paths or a template.
    anchor: OpinionKey,
    /// The clip set's offset to the stage: that of the strongest layer of
    /// the anchor's node authoring `active`, or of the asset paths or
    /// template when no stronger layer authors `active`.
    offset: LayerOffset,
    /// The offset of the layer `times` was read in, when it is not the
    /// layer [`Self::offset`] belongs to (OpenUSD 26.11 `timesOffset`).
    times_offset: Option<LayerOffset>,
    /// The composed clip metadata, `active` and `times` in stage time.
    dictionary: Vec<(Arc<str>, FieldValue)>,
    order: usize,
    sources: Vec<(LayerId, PathId)>,
}
/// Where a node's clip set takes its offsets from, as OpenUSD 26.11's
/// `_RecordAnchorInfo` (`clipSetDefinition.cpp:365`) records them: the
/// layer of the offset and the layer `times` was read in, each with its
/// offset to the stage.
#[derive(Clone, Debug)]
struct OffsetLayers {
    offset: (OpinionKey, LayerOffset),
    times: (OpinionKey, LayerOffset),
}
#[derive(Clone, Debug)]
struct ReadySet {
    definition: Definition,
    /// The prim the clips' values are read beneath (`primPath`).
    clip_root: SpecPath,
    clips: Vec<Option<(LayerId, Arc<RawLayer>)>>,
    manifest: Option<(LayerId, Arc<RawLayer>)>,
    active: Vec<(f64, usize)>,
    times: Vec<(f64, f64)>,
    interpolate_missing: bool,
    manifest_unavailable: bool,
    template_unresolved: bool,
    /// What planning needs of the set, shared by every node it covers.
    demand: Arc<demand::SetDemand>,
}
#[derive(Clone, Debug)]
struct ClipProperty {
    owner: PathId,
    set_name: Arc<str>,
    key: OpinionKey,
    spec: SpecPath,
    clip_layers: Vec<Option<LayerId>>,
    manifest_layer: Option<LayerId>,
    has_sparse_samples: bool,
    /// Whether a clip of the set was unresolved or not resident when the
    /// stage was prepared, so its sample kinds are unknown.
    unseen_clips: bool,
    property_type: Option<PropertyType>,
    evaluator: Arc<PreparedClipProperty>,
}
impl ClipProperty {
    /// The source of the clip's opinions: the set's metadata anchor, at
    /// the node of the prim the set applies to. Clip times are mapped by
    /// the clip set itself, so the source maps none (AOUSD Core §12.5).
    fn source(&self) -> OpinionSource {
        OpinionSource {
            key: self.key.clone(),
            layer_offset: LayerOffset::IDENTITY,
        }
    }
}
/// Immutable prepared state, kept private to stage integration.
#[derive(Clone, Debug, Default)]
pub(crate) struct Catalog {
    owners: HashMap<PathId, HashSet<PathId>>,
    demands: HashMap<PathId, Vec<demand::DemandSet>>,
    properties: HashMap<(PathId, TokenId), Vec<ClipProperty>>,
    sites: HashMap<PathId, HashSet<(LayerId, PathId)>>,
    loaded: HashSet<LayerId>,
    requests: Vec<ClipAssetRequest>,
    issues: Vec<ClipIssue>,
    /// The expression variables the asset path expressions of clip values
    /// read, for a live stage to recompose when one changes.
    expression_reads: crate::expression_variables::VariableReads,
}
/// Strong references prevent allocator-address reuse in retained query stamps.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClipQueryIdentity(Vec<Arc<PreparedClipProperty>>);
impl Catalog {
    // Include a prim's unresolved clip demands conservatively. Unlike a
    // query at one time, a retained numeric source must cover every time.
    pub(crate) fn may_supply_samples(&self, path: PropertyPath) -> bool {
        self.properties
            .contains_key(&(path.prim_path(), path.property()))
            || self.demands.contains_key(&path.prim_path())
    }

    pub(crate) fn query_identity(&self, prim: PathId, property: TokenId) -> ClipQueryIdentity {
        ClipQueryIdentity(
            self.properties
                .get(&(prim, property))
                .into_iter()
                .flatten()
                .map(|entry| entry.evaluator.clone())
                .collect(),
        )
    }
    pub(crate) fn query_identity_matches(
        &self,
        identity: &ClipQueryIdentity,
        prim: PathId,
        property: TokenId,
    ) -> bool {
        let current = self
            .properties
            .get(&(prim, property))
            .map(Vec::as_slice)
            .unwrap_or_default();
        current.len() == identity.0.len()
            && current
                .iter()
                .zip(&identity.0)
                .all(|(entry, previous)| Arc::ptr_eq(&entry.evaluator, previous))
    }

    pub(crate) fn prepare(
        store: &mut dyn LayerStore,
        prims: &HashMap<PathId, PrimIndex>,
        instances: &HashSet<PathId>,
    ) -> Self {
        let mut out = Self::default();
        let Some(clips_token) = store.tokens().lookup("clips") else {
            return out;
        };
        let mut owners: Vec<_> = prims.keys().copied().collect();
        store
            .paths()
            .sort_in_namespace_order(&mut owners, store.tokens());
        let mut raw = HashMap::new();
        let mut prepared = HashMap::new();
        let mut metadata_owners = HashSet::new();
        for &owner in &owners {
            let index = &prims[&owner];
            if index.metadata_opinions(clips_token).is_none() {
                continue;
            }
            metadata_owners.insert(owner);
            for source in index
                .metadata_opinions(clips_token)
                .into_iter()
                .flatten()
                .chain(
                    store
                        .tokens()
                        .lookup("clipSets")
                        .and_then(|t| index.metadata_opinions(t))
                        .into_iter()
                        .flatten(),
                )
            {
                out.sites
                    .entry(owner)
                    .or_default()
                    .insert((source.layer(), source.source().key.lookup_path));
            }
            let definitions = definitions(owner, index, store, &mut out.issues);
            for definition in definitions {
                out.sites
                    .entry(owner)
                    .or_default()
                    .extend(definition.sources.iter().copied());
                if let Some(set) = out.prepare_set(store, definition, &mut raw) {
                    prepared.entry(owner).or_insert_with(Vec::new).push(set);
                }
            }
        }
        for &prim in &owners {
            let index = &prims[&prim];
            // The nearest instance above `prim`, if any: `prim` is then an
            // instance proxy, which resolves through its prototype.
            let mut boundary = None;
            let mut parent = store.paths().resolve(prim).parent();
            while let Some(path) = parent {
                if store
                    .paths()
                    .lookup(&path)
                    .is_some_and(|p| instances.contains(&p))
                {
                    boundary = Some(u16::try_from(path.depth()).unwrap_or(u16::MAX));
                    break;
                }
                parent = path.parent();
            }
            // Clip sets the instance, or a prim above it, authors do not
            // reach an instance proxy: it resolves through its prototype,
            // whose root OpenUSD composes with an empty prim index
            // (`Usd_PrimData::GetPrimIndex`, `primData.cpp`), so
            // `Usd_ClipCache::PopulateClipsForPrim` finds no clips there or
            // above for the prototype's prims to inherit. Only sets authored
            // on the proxy or its ancestors below the instance apply.
            // AOUSD Core §11.3.3 (instancing), §12.3.4 (value clips).
            let mut ancestor = Some(prim);
            while let Some(owner) = ancestor {
                if boundary
                    .is_some_and(|depth| store.paths().resolve(owner).depth() <= usize::from(depth))
                {
                    break;
                }
                if let Some(sets) = prepared.get(&owner) {
                    for set in sets {
                        out.prepare_properties(store, prim, index, &prims[&owner], set);
                    }
                }
                // Metadata dependencies also retain definitions that currently
                // fail preparation, so loading/fixing them can invalidate users.
                if metadata_owners.contains(&owner) {
                    out.owners.entry(prim).or_default().insert(owner);
                    if let Some(sites) = out.sites.get(&owner).cloned() {
                        out.sites.entry(prim).or_default().extend(sites);
                    }
                }
                ancestor = store
                    .paths()
                    .resolve(owner)
                    .parent()
                    .and_then(|p| store.paths().lookup(&p));
            }
        }
        sort::sort(&mut out.requests);
        out.requests.dedup();
        sort::sort(&mut out.issues);
        out.issues.dedup();
        out
    }
    fn asset(
        &mut self,
        store: &dyn LayerStore,
        def: &Definition,
        identifier: &str,
        role: ClipAssetRole,
        raw: &mut HashMap<LayerId, Arc<RawLayer>>,
    ) -> Option<(LayerId, Arc<RawLayer>)> {
        let availability = store.asset_availability(def.anchor.layer, identifier);
        let status = match availability {
            AssetAvailability::Loaded(id) => {
                self.loaded.insert(id);
                if store.layer(id).is_some() {
                    ClipAssetStatus::Loaded(id)
                } else {
                    ClipAssetStatus::Unavailable(ClipAssetUnavailable::NotResident(id))
                }
            }
            AssetAvailability::Missing => {
                ClipAssetStatus::Unavailable(ClipAssetUnavailable::Missing)
            }
            AssetAvailability::Unavailable => {
                ClipAssetStatus::Unavailable(ClipAssetUnavailable::Unanswered)
            }
        };
        self.requests.push(ClipAssetRequest {
            owner: def.owner,
            set_name: def.name.clone(),
            anchor: def.anchor.layer,
            source: def.anchor.spec_path.clone(),
            identifier: Arc::from(identifier),
            role,
            status,
        });
        if let ClipAssetStatus::Loaded(id) = status {
            if let Some(layer) = raw.get(&id) {
                return Some((id, layer.clone()));
            }
            let layer = Arc::new(RawLayer::capture(store, id)?);
            raw.insert(id, layer.clone());
            Some((id, layer))
        } else {
            None
        }
    }
    fn issue(&mut self, def: &Definition, kind: ClipIssueKind) {
        self.issues.push(ClipIssue {
            owner: def.owner,
            set_name: def.name.clone(),
            anchor: def.anchor.layer,
            source: def.anchor.spec_path.clone(),
            kind,
        });
    }
    /// The schedule of a set that lists its clips (`assetPaths`): its clip
    /// paths, its activations `(stage time, clip index)` and its `times`,
    /// once OpenUSD's `_ValidateClipFields` (`pxr/usd/usd/clipSet.cpp:246-346`)
    /// accepts them; otherwise the issue is reported and `None` returned.
    ///
    /// - every clip path must be non-empty, scheduled or not;
    /// - a clip index must lie in `[0, clip count)`; a fractional one is
    ///   accepted and truncated to the whole index below it, as OpenUSD's
    ///   `(int)` cast does (`clipSet.cpp:418`), so `0.5` activates clip 0;
    /// - no two activations may start at one time, and no more than two
    ///   `times` entries (a jump discontinuity) may share a stage time
    ///   ([`ClipIssueKind::InvalidSchedule`]).
    fn explicit_schedule(
        &mut self,
        def: &Definition,
        paths: Vec<Arc<str>>,
    ) -> Option<ExplicitSchedule> {
        let Some(active_pairs) = pairs(get(&def.dictionary, "active")) else {
            self.issue(def, ClipIssueKind::InvalidMetadata("active"));
            return None;
        };
        let times = match get(&def.dictionary, "times") {
            None => Vec::new(),
            Some(value) => {
                if let Some(times) = pairs(Some(value)) {
                    times
                } else {
                    self.issue(def, ClipIssueKind::InvalidMetadata("times"));
                    return None;
                }
            }
        };
        if paths.iter().any(|path| path.is_empty()) {
            self.issue(def, ClipIssueKind::InvalidMetadata("assetPaths"));
            return None;
        }
        let count = paths.len() as f64;
        let mut active = Vec::with_capacity(active_pairs.len());
        for (time, index) in active_pairs {
            // `pairs` admits finite numbers only.
            if !(0. ..count).contains(&index) {
                self.issue(def, ClipIssueKind::InvalidMetadata("active"));
                return None;
            }
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a finite index in [0, clip count) truncates as OpenUSD's `(int)` does"
            )]
            active.push((time, index as usize));
        }
        let mut starts: Vec<f64> = active.iter().map(|&(time, _)| time).collect();
        sort::sort_by(&mut starts, f64::total_cmp);
        let mut stage_times: Vec<f64> = times.iter().map(|&(time, _)| time).collect();
        sort::sort_by(&mut stage_times, f64::total_cmp);
        if starts.windows(2).any(|pair| pair[0] == pair[1])
            || stage_times.windows(3).any(|run| run[0] == run[2])
        {
            self.issue(def, ClipIssueKind::InvalidSchedule);
            return None;
        }
        Some((paths, active, times))
    }
    fn prepare_set(
        &mut self,
        store: &mut dyn LayerStore,
        def: Definition,
        raw: &mut HashMap<LayerId, Arc<RawLayer>>,
    ) -> Option<ReadySet> {
        // An absolute path to a prim, which may lie inside variant branches
        // (`/C{v=one}Child`), as `Usd_ClipSet` accepts it
        // (`SdfPath::IsPrimPath`, `pxr/usd/usd/clipSet.cpp`).
        let clip_root = match get(&def.dictionary, "primPath") {
            Some(Value::String(s)) => SpecPath::parse(s, store.tokens(), store.paths()).ok(),
            _ => None,
        };
        let Some(clip_root) = clip_root.filter(|path| {
            path.property().is_none()
                && path.trailing_selection().is_none()
                && store.paths().resolve(path.prim_path()) != &Path::root()
        }) else {
            self.issue(&def, ClipIssueKind::InvalidMetadata("primPath"));
            return None;
        };
        let interpolate_missing = match get(&def.dictionary, "interpolateMissingClipValues") {
            None => false,
            Some(Value::Bool(v)) => *v,
            _ => {
                self.issue(
                    &def,
                    ClipIssueKind::InvalidMetadata("interpolateMissingClipValues"),
                );
                return None;
            }
        };
        // An explicit schedule is validated before any of its assets is
        // requested: OpenUSD opens no clip and no manifest of a set it
        // rejects (`Usd_ClipSet::New`, `pxr/usd/usd/clipSet.cpp:352-376`).
        let explicit = match assets(get(&def.dictionary, "assetPaths")) {
            Some(paths) => Some(self.explicit_schedule(&def, paths)?),
            None => None,
        };
        let mut manifest_unavailable = false;
        let manifest = match get(&def.dictionary, "manifestAssetPath") {
            None => None,
            Some(Value::Asset(s)) if s.is_empty() => None,
            Some(Value::Asset(s)) => {
                let layer = self.asset(store, &def, s, ClipAssetRole::Manifest, raw);
                manifest_unavailable = layer.is_none();
                layer
            }
            _ => {
                self.issue(&def, ClipIssueKind::InvalidMetadata("manifestAssetPath"));
                return None;
            }
        };
        let mut template_unresolved = false;
        let (clips, active, times, identifiers) = if let Some((paths, active, times)) = explicit {
            // Only the clips `active` schedules are clips: OpenUSD builds
            // `valueClips`, and the manifest it generates without an
            // authored one, from those alone, and never opens an
            // unscheduled entry of `assetPaths` (`clipSet.cpp:416-430`, `:518`,
            // `:537`, `Usd_GenerateClipManifest` at `:64-88`). An
            // unscheduled slot keeps its index, unrequested and empty.
            let mut scheduled = alloc::vec![false; paths.len()];
            for &(_, index) in &active {
                scheduled[index] = true;
            }
            let mut clips = Vec::with_capacity(paths.len());
            for (path, scheduled) in paths.iter().zip(scheduled) {
                clips.push(if scheduled {
                    self.asset(store, &def, path, ClipAssetRole::Value, raw)
                } else {
                    None
                });
            }
            (clips, active, times, paths)
        } else if let Some(Value::String(pattern)) = get(&def.dictionary, "templateAssetPath") {
            let result = template::expand(&def.dictionary, pattern);
            let Ok(template) = result else {
                self.issue(&def, ClipIssueKind::InvalidTemplate);
                return None;
            };
            let mut clips = Vec::new();
            let mut active = Vec::new();
            let mut times = Vec::new();
            let mut identifiers = Vec::new();
            let mut unresolved = false;
            // Derived times are in the template's layer time, re-expressed
            // like authored `times` when a stronger layer authors those
            // (OpenUSD 26.11 `clipSetDefinition.cpp:670`).
            let stage_time = |time: f64| {
                let time = def
                    .times_offset
                    .map_or(time, |times| reanchor(def.offset, times, time));
                external(def.offset, time)
            };
            if let Some(time) = template.front {
                times.push((stage_time(time), time));
            }
            for (time, identifier) in template.candidates {
                let availability = store.asset_availability(def.anchor.layer, &identifier);
                let layer = self.asset(
                    store,
                    &def,
                    &identifier,
                    ClipAssetRole::TemplateCandidate,
                    raw,
                );
                if matches!(availability, AssetAvailability::Missing) {
                    continue;
                }
                if layer.is_none() {
                    unresolved = true;
                    continue;
                }
                active.push((
                    external(def.offset, time + template.active_offset),
                    clips.len(),
                ));
                times.push((stage_time(time), time));
                clips.push(layer);
                identifiers.push(Arc::from(identifier));
            }
            if let Some(time) = template.back {
                times.push((stage_time(time), time));
            }
            if unresolved {
                self.issue(&def, ClipIssueKind::UnresolvedTemplate);
                template_unresolved = true;
            }
            (clips, active, times, identifiers)
        } else {
            self.issue(&def, ClipIssueKind::InvalidMetadata("assetPaths"));
            return None;
        };
        if !template_unresolved && (clips.is_empty() || active.is_empty()) {
            return None;
        }
        let demand = Arc::new(demand::SetDemand::new(
            &def,
            &active,
            identifiers,
            template_unresolved,
            interpolate_missing,
            &self.requests,
        ));
        Some(ReadySet {
            definition: def,
            clip_root,
            clips,
            manifest,
            active,
            times,
            interpolate_missing,
            manifest_unavailable,
            template_unresolved,
            demand,
        })
    }
    /// `property`, authored in the clip or manifest layer `layer`, with its
    /// asset path expressions evaluated with the variables of `node`, the
    /// node of `graph` that introduces the clips, as OpenUSD evaluates a
    /// clip value it reads (`_FieldValueToStageXf` with the clip set's node
    /// and the clip's layer, `pxr/usd/usd/stage.cpp`); see
    /// [`crate::asset::values`]. One that fails is reported as a
    /// [`ClipIssueKind::AssetExpression`].
    fn evaluate_assets(
        &mut self,
        store: &dyn LayerStore,
        graph: &crate::prim_index_graph::PrimIndexGraph,
        node: NodeId,
        set: &ReadySet,
        layer: LayerId,
        mut property: Arc<PropertySpec>,
    ) -> Arc<PropertySpec> {
        if !crate::asset::values::property_holds_asset_expression(&property) {
            return property;
        }
        let stacks = crate::expression_variables::node_chain(graph, node);
        let mut failures = Vec::new();
        let reads = &mut self.expression_reads;
        crate::asset::values::evaluate_property_asset_expressions(
            &mut property,
            &mut |expression| match crate::expression_variables::evaluate(
                store,
                &stacks,
                expression,
                Some(reads),
            ) {
                Ok(evaluated) => evaluated.map(Arc::from),
                Err(errors) => {
                    failures.push((alloc::string::String::from(expression), errors));
                    None
                }
            },
        );
        for (expression, errors) in failures {
            self.issue(
                &set.definition,
                ClipIssueKind::AssetExpression {
                    layer,
                    expression,
                    errors,
                },
            );
        }
        property
    }
    fn prepare_properties(
        &mut self,
        store: &mut dyn LayerStore,
        prim: PathId,
        index: &PrimIndex,
        owner_index: &PrimIndex,
        set: &ReadySet,
    ) {
        let Some(anchor_node) = owner_index.graph.node(set.definition.anchor.node) else {
            return;
        };
        let source_prefix = store
            .paths()
            .resolve(set.definition.anchor.lookup_path)
            .clone();
        let source_spec = set.definition.anchor.spec_path.prim_spec();
        // The clips apply at the nodes of `prim`'s index that contribute and
        // whose sites they cover, and rank at each, as `Usd_Resolver` visits
        // nodes for `_GetResolvedValueAtTimeWithClipsImpl`
        // (`pxr/usd/usd/stage.cpp`) and `_ClipsApplyToNode` matches them. It
        // passes over inert nodes: those instancing prunes from an instance's
        // index, so an instance proxy sees no opinion, nor clip, from outside
        // its prototype however its arcs were introduced, and a specializes
        // arc's placeholder, whose class contributes at the root instead.
        // AOUSD Core §11.3.3, §12.3.4.
        let covering: Vec<NodeId> = index
            .graph
            .strength_order()
            .into_iter()
            .filter(|&node| {
                let Some(target) = index.graph.node(node) else {
                    return false;
                };
                target.contributes()
                && target.layer_stack_identifier() == anchor_node.layer_stack_identifier()
                // C++ _ClipsApplyToNode compares variant-qualified paths. A
                // variant clip belongs at that arc, below local layer opinions.
                && target
                    .site()
                    .components(store.paths())
                    .starts_with(&source_spec.components(store.paths()))
                && source_prefix.is_prefix_of(store.paths().resolve(target.site().prim_path()))
                && crate::expression_variables::node_variables(store, &index.graph, node)
                    == crate::expression_variables::node_variables(
                        store,
                        &owner_index.graph,
                        set.definition.anchor.node,
                    )
            })
            .collect();
        // An attribute takes the set at each of them whose clip path the
        // set holds it at (`_GetClipsThatApplyToNode` asks
        // `ContainsValueForAttribute` of each node's spec path), each an
        // opinion at its node: a stronger node's clip path without it does
        // not hide a weaker one's, and value resolution reads the weaker
        // one's value where stronger opinions are sparse or masked.
        for node in covering {
            self.prepare_properties_at(store, prim, index, set, &source_spec, node);
        }
    }

    /// Prepares the attributes of `prim` that `set` applies to at `node`,
    /// one of the nodes it covers.
    #[allow(
        clippy::too_many_arguments,
        reason = "one node of the clip set's preparation"
    )]
    fn prepare_properties_at(
        &mut self,
        store: &mut dyn LayerStore,
        prim: PathId,
        index: &PrimIndex,
        set: &ReadySet,
        source_spec: &SpecPath,
        node: NodeId,
    ) {
        // The node's site, variant selections and all, with the anchor's
        // prefix replaced by the clips' prim path, as
        // `Usd_Clip::TranslatePathToClip` maps it (`pxr/usd/usd/clip.cpp`):
        // `/Asset{v=one}Child` is `/C{v=one}Child` for a set on `/Asset`
        // whose `primPath` is `/C`.
        let paths = store.paths();
        let site = index.graph.node(node).unwrap().site().components(paths);
        let Some(rest) = site.get(source_spec.components(paths).len()..) else {
            return;
        };
        let clip_spec = clip_spec_path(paths, &set.clip_root, rest);
        let clip_path = clip_spec.prim_path();
        let mut key = set.definition.anchor.clone();
        key.node = node;
        self.demands
            .entry(prim)
            .or_default()
            .push(demand::DemandSet::new(key, &set.demand));
        if set.manifest_unavailable || set.template_unresolved {
            return;
        }
        // Clips whose sample kinds preparation could not see, for authoring
        // inspection's composability.
        let unseen_clips = set.demand.has_unresolved_clips();
        let mut manifest_props = Properties::default();
        if let Some((_, manifest)) = &set.manifest {
            if let Some(props) = manifest.at(&clip_spec) {
                manifest_props = props.clone();
            }
        } else {
            // Auto-manifest declaration union: samples select sample mode and
            // erase a prior spline marker. Raw defaults never create eligibility.
            for (_, clip) in set.clips.iter().flatten() {
                if let Some(props) = clip.at(&clip_spec) {
                    for (name, spec) in &props.0 {
                        let name = *name;
                        let samples = spec.time_samples.get().is_some_and(|s| !s.is_empty());
                        if !samples && spec.spline.is_none() {
                            continue;
                        }
                        if let Some(existing) = manifest_props.get_mut(&name) {
                            if samples {
                                Arc::make_mut(existing).spline = None;
                            }
                        } else {
                            manifest_props
                                .insert(name, Arc::new(auto_manifest_declaration(spec, samples)));
                        }
                    }
                }
            }
        }
        self.sites
            .entry(prim)
            .or_default()
            .extend(set.definition.sources.iter().copied());
        for (id, _) in set.clips.iter().flatten().chain(set.manifest.iter()) {
            self.sites.entry(prim).or_default().insert((*id, clip_path));
        }
        for (field, manifest) in manifest_props.0 {
            if manifest.kind != crate::PropertyKind::Attribute
                || manifest.variability != Variability::Varying
            {
                continue;
            }
            let spline_mode = manifest.spline.is_some() && !manifest.time_samples.is_authored();
            let clips: Vec<Option<Arc<PropertySpec>>> = set
                .clips
                .iter()
                .map(|c| {
                    let (id, layer) = c.as_ref()?;
                    let property = layer.at(&clip_spec)?.get(&field).cloned()?;
                    Some(self.evaluate_assets(&*store, &index.graph, node, set, *id, property))
                })
                .collect();
            let manifest = match &set.manifest {
                Some((id, _)) => {
                    self.evaluate_assets(&*store, &index.graph, node, set, *id, manifest)
                }
                None => manifest,
            };
            // Inspect only sample kinds; payload arrays remain shared. Any
            // sparse endpoint requires temporal folding, even if the current
            // interpolated value holds a dense lower endpoint.
            let has_sparse_samples = clips
                .iter()
                .flatten()
                .flat_map(|property| property.time_samples.get().into_iter().flatten())
                .any(|(_, value)| value.array_edit_ref().is_some())
                || manifest
                    .default
                    .as_ref()
                    .is_some_and(|value| value.array_edit_ref().is_some());
            let sources: Vec<_> = set
                .clips
                .iter()
                .zip(&clips)
                .map(|(layer, property)| {
                    if property.as_ref().is_some_and(|p| {
                        if spline_mode {
                            p.spline.is_some()
                        } else {
                            p.time_samples.get().is_some_and(|s| !s.is_empty())
                        }
                    }) {
                        layer.as_ref().map(|(id, _)| *id)
                    } else if manifest.default.is_some() {
                        set.manifest.as_ref().map(|(id, _)| *id)
                    } else {
                        None
                    }
                })
                .collect();
            let constructor = if spline_mode {
                PreparedClipProperty::new_spline
            } else {
                PreparedClipProperty::new
            };
            let prepared = constructor(
                set.active.clone(),
                set.times.clone(),
                clips,
                manifest
                    .default
                    .as_ref()
                    .map(|value| value.materialized().clone()),
                set.interpolate_missing,
            )
            .and_then(|prepared| prepared.with_anchor_offset(set.definition.offset))
            .and_then(|prepared| {
                // A manifest blocks an activation with a blocked sample, or
                // a knot whose next segment is a value block, at the
                // activation's authored time: the anchor's layer time, here
                // mapped to the stage like the activations (OpenUSD 26.11
                // `clipSet.cpp:623` `_ClipContainsAuthoredValueForAttribute`;
                // AOUSD Core §12.3.4).
                let anchor = set.definition.offset;
                let blocked: Vec<f64> = if let Some(samples) = manifest.time_samples.get() {
                    samples
                        .iter()
                        .filter_map(|(time, value)| {
                            matches!(value, Value::Blocked).then_some(*time)
                        })
                        .collect()
                } else {
                    manifest.spline.as_ref().map_or_else(Vec::new, |spline| {
                        spline
                            .knots
                            .iter()
                            .filter(|knot| knot.next_interp == KnotInterp::Block)
                            .map(|knot| knot.time)
                            .collect()
                    })
                };
                let blocked = blocked
                    .into_iter()
                    .map(|time| external(anchor, time))
                    .collect();
                prepared.with_manifest_blocks(blocked)
            });
            let evaluator = match prepared {
                Ok(evaluator) => evaluator,
                Err(error) => {
                    self.issue(
                        &set.definition,
                        if error == ClipEvalError::UnsupportedSpline {
                            ClipIssueKind::UnsupportedSpline
                        } else {
                            ClipIssueKind::InvalidSchedule
                        },
                    );
                    continue;
                }
            };
            let mut key = set.definition.anchor.clone();
            key.node = node;
            let spec = clip_spec.with_property(field);
            self.properties
                .entry((prim, field))
                .or_default()
                .push(ClipProperty {
                    owner: set.definition.owner,
                    set_name: set.definition.name.clone(),
                    key,
                    spec,
                    clip_layers: sources,
                    manifest_layer: set.manifest.as_ref().map(|(id, _)| *id),
                    has_sparse_samples,
                    unseen_clips,
                    property_type: manifest.type_name.clone(),
                    evaluator: Arc::new(evaluator),
                });
        }
    }
    pub(crate) fn has_prepared_property(&self, prim: PathId, field: TokenId) -> bool {
        self.properties.contains_key(&(prim, field))
    }
    /// Whether some clip set applies to `prim`, which
    /// [`Self::has_prepared_property`] needs of any property of it.
    pub(crate) fn applies_to(&self, prim: PathId) -> bool {
        self.demands.contains_key(&prim)
    }

    pub(crate) fn opinions(
        &self,
        prim: PathId,
        field: TokenId,
        time: f64,
        interp: InterpolationType,
        sample_queries: &[f64],
    ) -> Vec<SourcedOpinion> {
        self.properties
            .get(&(prim, field))
            .into_iter()
            .flatten()
            .map(|entry| project_opinion(entry, field, time, interp, sample_queries))
            .collect()
    }
    pub(crate) fn opinion_for(
        &self,
        prim: PathId,
        field: TokenId,
        entry_index: usize,
        time: f64,
        interp: InterpolationType,
        sample_queries: &[f64],
    ) -> Option<SourcedOpinion> {
        let entry = self.properties.get(&(prim, field))?.get(entry_index)?;
        Some(project_opinion(entry, field, time, interp, sample_queries))
    }
    pub(crate) fn evaluation_for(
        &self,
        prim: PathId,
        field: TokenId,
        entry_index: usize,
        time: f64,
        interp: InterpolationType,
    ) -> Option<ClipValueSource> {
        let entry = self.properties.get(&(prim, field))?.get(entry_index)?;
        entry_evaluation(entry, time, interp)
    }
    pub(crate) fn evaluation_error_for(
        &self,
        prim: PathId,
        field: TokenId,
        entry_index: usize,
        time: f64,
        interp: InterpolationType,
    ) -> Option<ClipEvalError> {
        self.properties
            .get(&(prim, field))?
            .get(entry_index)?
            .evaluator
            .evaluate(time, interp)
            .err()
    }
    pub(crate) fn sample_composes_for(
        &self,
        prim: PathId,
        field: TokenId,
        entry_index: usize,
        time: f64,
    ) -> Option<bool> {
        let entry = self.properties.get(&(prim, field))?.get(entry_index)?;
        Some(entry.evaluator.sample_is_sparse(time))
    }
    // Native QueryTimeSampleTypeid metadata at exact mapped sample positions;
    // synthetic activation/mapping positions fall back to manifest default
    // kind. This does not hold/interpolate values or project array payloads.
    pub(crate) fn sample_kinds_for(
        &self,
        prim: PathId,
        field: TokenId,
        entry_index: usize,
    ) -> Vec<(f64, bool)> {
        self.properties
            .get(&(prim, field))
            .and_then(|entries| entries.get(entry_index))
            .map_or_else(Vec::new, |entry| {
                entry
                    .evaluator
                    .sample_times()
                    .iter()
                    .map(|&time| (time, entry.evaluator.sample_is_sparse(time)))
                    .collect()
            })
    }
    /// Full discrete clip maps for explicit flattening, with each raw asset
    /// anchor. Runtime queries continue to project only requested endpoints.
    pub(crate) fn flatten_samples(
        &self,
        prim: PathId,
        field: TokenId,
        selected: &[usize],
    ) -> Result<Vec<FlattenClip>, ClipEvalError> {
        let mut out = Vec::new();
        for (index, entry) in self
            .properties
            .get(&(prim, field))
            .into_iter()
            .flatten()
            .enumerate()
        {
            if !selected.contains(&index) {
                continue;
            }
            if entry.evaluator.is_spline() {
                return Err(ClipEvalError::UnsupportedSpline);
            }
            let mut samples = Vec::new();
            let mut anchors = Vec::new();
            for &time in entry.evaluator.sample_times() {
                let value = entry.evaluator.evaluate(time, InterpolationType::Linear)?;
                let anchor = if value.lower_from_manifest {
                    entry.manifest_layer
                } else {
                    entry.clip_layers.get(value.lower_clip).copied().flatten()
                };
                anchors.push(anchor);
                samples.push((time, value.value.unwrap_or(Value::Blocked)));
            }
            let mut spec = PropertySpec::attribute();
            spec.type_name = entry.property_type.clone();
            spec.time_samples = samples.into();
            out.push(FlattenClip {
                opinion: SourcedOpinion::new(
                    entry.source(),
                    field,
                    OpinionValue::Property(Arc::new(spec)),
                ),
                anchors,
            });
        }
        Ok(out)
    }
    /// The `(layer, prim path)` sites the clips of `prim` read, in no order.
    pub(crate) fn prim_sites(&self, prim: PathId) -> impl Iterator<Item = (LayerId, PathId)> + '_ {
        self.sites.get(&prim).into_iter().flatten().copied()
    }
    pub(crate) fn source_sites(&self, prim: PathId) -> Vec<(LayerId, PathId)> {
        let mut sites: Vec<_> = self
            .sites
            .get(&prim)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        sort::sort_unstable(&mut sites);
        sites
    }
    pub(crate) fn layers(&self) -> Vec<LayerId> {
        let mut layers: Vec<_> = self.loaded.iter().copied().collect();
        sort::sort_unstable(&mut layers);
        layers
    }
    pub(crate) fn asset_requests(&self) -> &[ClipAssetRequest] {
        &self.requests
    }
    /// Takes the expression variables clip value expressions read.
    pub(crate) fn take_expression_reads(&mut self) -> crate::expression_variables::VariableReads {
        core::mem::take(&mut self.expression_reads)
    }
    pub(crate) fn issues(&self) -> &[ClipIssue] {
        &self.issues
    }
    pub(crate) fn owns_clip_metadata(&self, prim: PathId) -> bool {
        self.owners
            .get(&prim)
            .is_some_and(|owners| owners.contains(&prim))
    }
    pub(crate) fn merge_from(&mut self, partial: Self, recomposed: &[PathId]) {
        let affected: HashSet<_> = recomposed.iter().copied().collect();
        self.properties
            .retain(|(prim, _), _| !affected.contains(prim));
        self.properties.extend(
            partial
                .properties
                .into_iter()
                .filter(|((prim, _), _)| affected.contains(prim)),
        );
        for prim in recomposed {
            self.demands.remove(prim);
            self.sites.remove(prim);
            self.owners.remove(prim);
        }
        self.demands.extend(
            partial
                .demands
                .into_iter()
                .filter(|(prim, _)| affected.contains(prim)),
        );
        self.sites.extend(
            partial
                .sites
                .into_iter()
                .filter(|(prim, _)| affected.contains(prim)),
        );
        self.owners.extend(
            partial
                .owners
                .into_iter()
                .filter(|(prim, _)| affected.contains(prim)),
        );
        // Recompute below from current authored requests, so removed clip sets
        // stop keeping stale clip layers in the generation watch list.
        self.requests.retain(|r| !affected.contains(&r.owner));
        self.requests.extend(
            partial
                .requests
                .into_iter()
                .filter(|r| affected.contains(&r.owner)),
        );
        sort::sort(&mut self.requests);
        self.requests.dedup();
        self.loaded.clear();
        for request in &self.requests {
            if let ClipAssetStatus::Loaded(id)
            | ClipAssetStatus::Unavailable(ClipAssetUnavailable::NotResident(id)) =
                request.status
            {
                self.loaded.insert(id);
            }
        }
        self.issues.retain(|r| !affected.contains(&r.owner));
        self.issues.extend(
            partial
                .issues
                .into_iter()
                .filter(|r| affected.contains(&r.owner)),
        );
        sort::sort(&mut self.issues);
        self.issues.dedup();
    }
}
fn project_opinion(
    entry: &ClipProperty,
    field: TokenId,
    time: f64,
    interp: InterpolationType,
    sample_queries: &[f64],
) -> SourcedOpinion {
    // A selected clip remains a dense opinion when a numeric
    // evaluation fails. Diagnostics are queried separately, rather
    // than exposing a weaker ordinary or schema fallback.
    let evaluated = entry.evaluator.evaluate(time, interp);
    if evaluated.is_ok()
        && !entry.evaluator.is_spline()
        && (!sample_queries.is_empty() || entry.has_sparse_samples)
    {
        // AOUSD Core §12.5 and sparse-array temporal composition:
        // use the real clip endpoints at each planner query. A
        // synthetic query knot would hold the sparse lower value.
        // Only bounded requested endpoints are projected, never
        // all clip payload frames or two full policy caches.
        let mut endpoints = Vec::new();
        for query in core::iter::once(time)
            .chain(sample_queries.iter().copied())
            .filter(|query| query.is_finite())
        {
            if let Ok(evaluation) = entry.evaluator.evaluate(query, interp) {
                endpoints.extend([evaluation.lower, evaluation.upper]);
            }
        }
        sort::sort_by(&mut endpoints, f64::total_cmp);
        endpoints.dedup();
        let samples = endpoints
            .into_iter()
            .map(|endpoint| {
                let value = entry
                    .evaluator
                    .evaluate(endpoint, interp)
                    .ok()
                    .and_then(|evaluation| evaluation.value)
                    .unwrap_or(Value::Blocked);
                (endpoint, value)
            })
            .collect::<Vec<_>>();
        let mut spec = PropertySpec::attribute();
        spec.type_name = entry.property_type.clone();
        spec.time_samples = samples.into();
        return SourcedOpinion::new(
            entry.source(),
            field,
            OpinionValue::Property(Arc::new(spec)),
        );
    }
    let value = evaluated
        .ok()
        .and_then(|evaluation| evaluation.value)
        .unwrap_or(Value::Blocked);
    let mut spec = PropertySpec::attribute();
    spec.type_name = entry.property_type.clone();
    spec.time_samples = alloc::vec![(time, value)].into();
    SourcedOpinion::new(
        entry.source(),
        field,
        OpinionValue::Property(Arc::new(spec)),
    )
}
fn entry_evaluation(
    entry: &ClipProperty,
    time: f64,
    interp: InterpolationType,
) -> Option<ClipValueSource> {
    let value = entry.evaluator.evaluate(time, interp).ok()?;
    let source =
        |index: usize, stage_time: f64, clip_time: f64, from_manifest: bool| ClipSampleSource {
            layer: if from_manifest {
                entry.manifest_layer
            } else {
                entry.clip_layers.get(index).copied().flatten()
            },
            spec_path: entry.spec.clone(),
            stage_time,
            clip_time,
            clip_index: index,
        };
    Some(ClipValueSource {
        mode: if entry.evaluator.is_spline() {
            ClipValueMode::Spline
        } else {
            ClipValueMode::TimeSamples
        },
        set_name: entry.set_name.clone(),
        owner: entry.owner,
        anchor: entry.key.layer,
        node: entry.key.node,
        lower: source(
            value.lower_clip,
            value.lower,
            value.lower_internal,
            value.lower_from_manifest,
        ),
        upper: source(
            value.upper_clip,
            value.upper,
            value.upper_internal,
            value.upper_from_manifest,
        ),
    })
}

/// Generated manifests retain only a spline mode/type annotation. Copying
/// source knots would incorrectly turn them into manifest activation blocks.
/// OpenUSD 26.11 `usd/clipSet.cpp::Usd_GenerateClipManifest`.
fn auto_manifest_declaration(spec: &PropertySpec, samples: bool) -> PropertySpec {
    // Declarations carry no source payload: avoid even a transient clone of
    // raw defaults, sample buffers, spline knots or unrelated metadata.
    let mut declaration = PropertySpec::attribute();
    declaration.type_name = spec.type_name.clone();
    declaration.variability = spec.variability;
    declaration.spline = if samples {
        None
    } else {
        (spec
            .spline
            .as_ref()
            .map(|spline| crate::spline::SplineData {
                pre_loop_boundary: None,
                post_loop_boundary: None,

                data_type: spline.data_type,
                default_curve_type: crate::spline::CurveType::Bezier,
                pre_extrapolation: crate::spline::Extrapolation::Held,
                post_extrapolation: crate::spline::Extrapolation::Held,
                loop_params: None,
                knots: Vec::new(),
            }))
        .map(Box::new)
    };
    declaration
}
fn get<'a>(dictionary: &'a [(Arc<str>, FieldValue)], name: &str) -> Option<&'a Value> {
    dictionary
        .iter()
        .find(|(n, _)| &**n == name)
        .and_then(|(_, v)| v.as_value())
}
fn assets(value: Option<&Value>) -> Option<Vec<Arc<str>>> {
    value?
        .array_ref()?
        .iter()
        .map(|value| match value.as_ref() {
            Value::Asset(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}
fn pairs(value: Option<&Value>) -> Option<Vec<(f64, f64)>> {
    value?
        .array_ref()?
        .iter()
        .map(|value| match value.as_ref() {
            Value::Vec2d(v) if v.iter().all(|n| n.is_finite()) => Some((v[0], v[1])),
            _ => None,
        })
        .collect()
}
fn external(offset: LayerOffset, time: f64) -> f64 {
    time * offset.scale + offset.offset
}
/// A `times` entry read in the layer whose offset is `times`, re-expressed
/// for a clip set whose offset is `offset`: OpenUSD 26.11 bakes
/// `timesOffset * offset.GetInverse()` into it (`_ApplyOffsetToTimes`,
/// `clipSetDefinition.cpp:69`), so the stage reads it at
/// `offset * timesOffset * offset.GetInverse() * time`. The two orders agree
/// unless one offset scales and the other shifts.
fn reanchor(offset: LayerOffset, times: LayerOffset, time: f64) -> f64 {
    external(times, offset.map_time(time))
}
/// `values`' first components mapped by `map`; `None` when `value` holds no
/// time pairs.
fn map_pairs(value: &Value, map: impl Fn(f64) -> f64) -> Option<Value> {
    let values = pairs(Some(value))?;
    Some(Value::array_from_iter(
        values.into_iter().map(|(a, b)| Value::Vec2d([map(a), b])),
        None,
    ))
}
fn over(
    strong: &[(Arc<str>, FieldValue)],
    weak: &[(Arc<str>, FieldValue)],
) -> Vec<(Arc<str>, FieldValue)> {
    // Merged with one sort: inserting each stronger field would move the
    // weaker fields after it.
    let mut result: SortedMap<_, _> = weak.iter().cloned().collect();
    let stronger: Vec<_> = strong
        .iter()
        .map(|(name, value)| {
            let value = match (value, result.get(name)) {
                (
                    FieldValue::Value(Value::Dictionary(s)),
                    Some(FieldValue::Value(Value::Dictionary(w))),
                ) => FieldValue::Value(Value::Dictionary(over(s, w))),
                _ => value.clone(),
            };
            (name.clone(), value)
        })
        .collect();
    result.extend(stronger);
    result.into_iter().collect()
}
/// The value of the field `field` that the spec at `spec` in `layer`
/// authors, as the layer holds it.
fn authored_field<'s>(
    store: &'s dyn LayerStore,
    layer: LayerId,
    spec: &SpecPath,
    field: TokenId,
) -> Option<&'s Value> {
    let layer = store.layer(layer)?;
    crate::prim_indexing::site::spec_at(layer, spec, store.paths())?
        .fields()
        .iter()
        .find(|entry| entry.name == field)?
        .value
        .as_value()
}
fn definitions(
    owner: PathId,
    index: &PrimIndex,
    store: &dyn LayerStore,
    issues: &mut Vec<ClipIssue>,
) -> Vec<Definition> {
    let clips = store
        .tokens()
        .lookup("clips")
        .and_then(|t| index.metadata_opinions(t))
        .unwrap_or_default();
    let orders = store
        .tokens()
        .lookup("clipSets")
        .and_then(|t| index.metadata_opinions(t))
        .unwrap_or_default();
    // A prim has a few clip sets, so the sets are kept in vectors and found
    // by name rather than in maps compiled for these types alone; the result
    // is sorted at the end.
    let mut composed: Vec<Definition> = Vec::new();
    for node in index.graph.strength_order() {
        let mut layers: Vec<_> = clips
            .iter()
            .chain(orders)
            .filter(|o| o.node() == node)
            .collect();
        // Weakest layer first. The sort is stable and a layer's opinions
        // compare equal, so each layer's `clips` come before its
        // `clipSets`, which reorder the sets those `clips` add.
        sort::sort_by(&mut layers, |a, b| {
            index.graph.cmp_keys(&b.source().key, &a.source().key)
        });
        // Each set with the layers it takes its offsets from.
        let mut node_sets: Vec<(Definition, Option<OffsetLayers>)> = Vec::new();
        let mut names = Vec::new();
        for opinion in layers {
            if store.tokens().resolve(opinion.field()) == "clipSets" {
                if let OpinionValue::Field(FieldValue::StringListOp(op)) = opinion.value() {
                    names = op.apply_to(&names);
                }
                continue;
            }
            let OpinionValue::Field(FieldValue::Value(composed)) = opinion.value() else {
                continue;
            };
            // Clip sets open the asset paths their layer authors: OpenUSD
            // reads the `clips` field from the layer (`Usd_ResolveClipInfo`),
            // so an expression there is not evaluated and names no layer,
            // though the stage's metadata reads it evaluated
            // ([`crate::asset::values`]). The composed value differs from
            // the authored one only there.
            let authored = authored_field(
                store,
                opinion.layer(),
                &opinion.spec_path(),
                opinion.field(),
            );
            let Value::Dictionary(dictionary) = authored.unwrap_or(composed) else {
                continue;
            };
            let mut added = Vec::new();
            for (name, value) in dictionary {
                let FieldValue::Value(Value::Dictionary(value)) = value else {
                    issues.push(ClipIssue {
                        owner,
                        set_name: name.clone(),
                        anchor: opinion.layer(),
                        source: opinion.spec_path(),
                        kind: ClipIssueKind::InvalidMetadata("clips"),
                    });
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                let anchor = assets(get(value, "assetPaths")).is_some()
                    || matches!(get(value, "templateAssetPath"), Some(Value::String(_)));
                let at = match node_sets.iter().position(|(set, _)| set.name == *name) {
                    Some(at) => at,
                    None => {
                        let set = Definition {
                            owner,
                            name: name.clone(),
                            anchor: opinion.key(),
                            offset: opinion.layer_offset(),
                            times_offset: None,
                            dictionary: Vec::new(),
                            order: usize::MAX,
                            sources: Vec::new(),
                        };
                        node_sets.push((set, None));
                        node_sets.len() - 1
                    }
                };
                let (entry, offsets) = &mut node_sets[at];
                // OpenUSD 26.11 `_RecordAnchorInfo`: asset paths anchor the
                // set and reset both offset layers; a stronger `active`
                // moves the offset unless a weaker layer authors a template,
                // and a stronger `times` moves the layer it is read in.
                let here = (opinion.key(), opinion.layer_offset());
                if anchor {
                    *offsets = Some(OffsetLayers {
                        offset: here.clone(),
                        times: here.clone(),
                    });
                }
                if let Some(layers) = offsets {
                    if pairs(get(value, "active")).is_some()
                        && !matches!(
                            get(&entry.dictionary, "templateAssetPath"),
                            Some(Value::String(_))
                        )
                    {
                        layers.offset = here.clone();
                    }
                    if pairs(get(value, "times")).is_some() {
                        layers.times = here;
                    }
                }
                // An unanchored definition remains mergeable, but cannot create a
                // runtime set until a typed asset-path opinion supplies an anchor.
                if anchor {
                    entry.anchor = opinion.key();
                    entry.order = 0;
                }
                entry.dictionary = over(value, &entry.dictionary);
                entry
                    .sources
                    .push((opinion.layer(), opinion.source().key.lookup_path));
                added.push(name.clone());
            }
            sort::sort(&mut added);
            names = ListOp::default().with_added(added).apply_to(&names);
        }
        for (mut definition, offsets) in node_sets {
            let Some(order) = names.iter().position(|n| *n == definition.name) else {
                continue;
            };
            let anchored = definition.order != usize::MAX;
            definition.order = if anchored { order } else { usize::MAX };
            // The node's offset, and `times` re-expressed for it when read in
            // another layer (OpenUSD 26.11 `_ResolveClipSetsInNode`,
            // `clipSetDefinition.cpp:510`).
            if let Some(layers) = offsets.filter(|_| anchored) {
                definition.offset = layers.offset.1;
                if layers.offset.0 != layers.times.0 {
                    let (offset, times) = (layers.offset.1, layers.times.1);
                    definition.times_offset = Some(times);
                    for (field, value) in &mut definition.dictionary {
                        if &**field == "times"
                            && let FieldValue::Value(value) = value
                            && let Some(mapped) =
                                map_pairs(value, |time| reanchor(offset, times, time))
                        {
                            *value = mapped;
                        }
                    }
                }
            }
            if let Some(strong) = composed.iter_mut().find(|d| d.name == definition.name) {
                strong.dictionary = over(&strong.dictionary, &definition.dictionary);
                strong.sources.extend(definition.sources);
                if strong.order == usize::MAX && anchored {
                    strong.anchor = definition.anchor;
                    strong.offset = definition.offset;
                    strong.times_offset = definition.times_offset;
                    strong.order = order;
                }
            } else {
                composed.push(definition);
            }
        }
    }
    // `active` and `times` are in the clip set's layer time; the stage reads
    // them through its offset (OpenUSD 26.11 `toStageOffset`, `clipSetDefinition.cpp:613`).
    let mut result: Vec<_> = composed
        .into_iter()
        .filter(|d| d.order != usize::MAX)
        .map(|mut definition| {
            let offset = definition.offset;
            for (field, value) in &mut definition.dictionary {
                if (&**field == "active" || &**field == "times")
                    && let FieldValue::Value(value) = value
                    && let Some(mapped) = map_pairs(value, |time| external(offset, time))
                {
                    *value = mapped;
                }
            }
            definition
        })
        .collect();
    // In OpenUSD's order (`Usd_ComputeClipSetDefinitionsForPrimIndex`,
    // `clipSetDefinition.cpp`): by the layer stack each set is anchored
    // in, the path of its anchor's site there, then the `clipSets` order.
    // Sets applying at one node, which share its layer stack, rank in this
    // order where they tie; across layer stacks the order is OpenUSD's
    // pointer order, which matters nowhere, so a layer stack's
    // identifier stands for it. AOUSD Core §12.3.4.
    let (paths, tokens) = (store.paths(), store.tokens());
    let site = |definition: &Definition| {
        index
            .graph
            .node(definition.anchor.node)
            .map(|node| (node.layer_stack_identifier(), node.site().prim_path()))
    };
    sort::sort_by(&mut result, |a, b| {
        let ordered = match (site(a), site(b)) {
            (Some((a_stack, a_path)), Some((b_stack, b_path))) => a_stack
                .cmp(&b_stack)
                .then_with(|| paths.cmp_paths(a_path, b_path, tokens)),
            _ => core::cmp::Ordering::Equal,
        };
        ordered
            .then_with(|| index.graph.cmp_nodes(a.anchor.node, b.anchor.node))
            .then_with(|| a.order.cmp(&b.order))
            .then_with(|| a.name.cmp(&b.name))
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InMemoryStore, Layer, PrimSpec, Stage, StageOptions};
    use alloc::vec;

    #[test]
    fn automatic_spline_manifest_is_an_empty_annotation_without_mutating_source() {
        use crate::spline::{
            CurveType, Extrapolation, Knot, KnotInterp, SplineData, SplineDataType,
        };
        let source = Arc::new(PropertySpec::attribute().with_spline(SplineData {
            pre_loop_boundary: None,
            post_loop_boundary: None,

            data_type: SplineDataType::Float,
            default_curve_type: CurveType::Bezier,
            pre_extrapolation: Extrapolation::Held,
            post_extrapolation: Extrapolation::Held,
            loop_params: None,
            knots: vec![Knot {
                custom_data: Vec::new(),
                pre_tan_algorithm: crate::spline::TangentAlgorithm::None,
                post_tan_algorithm: crate::spline::TangentAlgorithm::None,

                time: 0.,
                value: 7.,
                pre_value: None,
                next_interp: KnotInterp::Held,
                curve_type: CurveType::Bezier,
                pre_tan_maya_form: false,
                post_tan_maya_form: false,
                pre_tan_width: 0.,
                post_tan_width: 0.,
                pre_tan_slope: 0.,
                post_tan_slope: 0.,
            }],
        }));
        let shared_source = source.clone();
        let manifest = auto_manifest_declaration(&source, false);
        let annotation = manifest.spline.as_ref().unwrap();
        assert_eq!(annotation.data_type, SplineDataType::Float);
        assert!(annotation.knots.is_empty());
        assert!(manifest.default.is_none() && !manifest.time_samples.is_authored());
        assert!(Arc::ptr_eq(&source, &shared_source));
        assert_eq!(source.spline.as_ref().unwrap().knots.len(), 1);
        assert!(auto_manifest_declaration(&source, true).spline.is_none());
    }

    fn template_stage(missing_middle: bool) -> (InMemoryStore, Stage, PathId, TokenId) {
        let mut store = InMemoryStore::default();
        let owner = Path::parse_absolute("/P", store.tokens()).unwrap();
        let owner = store.paths().intern(owner);
        let clip_path = Path::parse_absolute("/Clip", store.tokens()).unwrap();
        let clip_path = store.paths().intern(clip_path);
        let clips = store.tokens().intern("clips");
        let x = store.tokens().intern("x");
        let metadata = Value::Dictionary(vec![(
            "default".into(),
            Value::Dictionary(vec![
                ("primPath".into(), Value::String("/Clip".into()).into()),
                (
                    "templateAssetPath".into(),
                    Value::String("clip.#.usda".into()).into(),
                ),
                ("templateStartTime".into(), Value::Double(0.).into()),
                ("templateEndTime".into(), Value::Double(2.).into()),
                ("templateStride".into(), Value::Double(1.).into()),
            ])
            .into(),
        )]);
        let mut root = Layer::new(LayerId(1));
        root.prims.insert(
            owner,
            PrimSpec::def()
                .with_field(clips, metadata)
                .with_property(x, PropertySpec::attribute()),
        );
        store.insert_layer(root);
        for (id, time) in [(LayerId(2), 0.), (LayerId(3), 2.)] {
            let mut layer = Layer::new(id);
            let mut property = PropertySpec::attribute();
            property.time_samples = vec![(time, Value::Double(time * 10.))].into();
            layer
                .prims
                .insert(clip_path, PrimSpec::def().with_property(x, property));
            store.insert_layer(layer);
        }
        store.insert_asset_layer(LayerId(1), "clip.0.usda", LayerId(2));
        store.insert_asset_layer(LayerId(1), "clip.2.usda", LayerId(3));
        if missing_middle {
            store.mark_asset_missing(LayerId(1), "clip.1.usda");
        }
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        (store, stage, owner, x)
    }

    #[test]
    fn prepared_entry_ordinals_distinguish_sets_sharing_one_anchor() {
        let (store, _, prim, field) = template_stage(true);
        let property_path = store.property_path("/Clip.x");
        let spec = SpecPath::from_property_path(property_path);
        let key = OpinionKey {
            node: NodeId::ROOT,
            layer_strength: 0,
            layer: LayerId(1),
            lookup_path: prim,
            spec_path: SpecPath::from_prim_path(prim),
        };
        let prepared = |name: &str, layer, times: Vec<(f64, Value)>| {
            let mut raw = PropertySpec::attribute();
            raw.time_samples = times.into();
            ClipProperty {
                owner: prim,
                set_name: Arc::from(name),
                key: key.clone(),
                spec: spec.clone(),
                clip_layers: vec![Some(layer)],
                manifest_layer: None,
                has_sparse_samples: false,
                unseen_clips: false,
                property_type: None,
                evaluator: Arc::new(
                    PreparedClipProperty::new(
                        vec![(0., 0)],
                        vec![],
                        vec![Some(Arc::new(raw))],
                        None,
                        false,
                    )
                    .unwrap(),
                ),
            }
        };
        let mut catalog = Catalog::default();
        catalog.properties.insert(
            (prim, field),
            vec![
                prepared("first", LayerId(2), vec![(0., Value::Double(10.))]),
                prepared(
                    "second",
                    LayerId(3),
                    vec![(0., Value::Double(20.)), (10., Value::Double(30.))],
                ),
            ],
        );
        let initial = catalog.opinions(prim, field, 5., InterpolationType::Linear, &[]);
        assert_eq!(initial[0].source, initial[1].source);
        let second = catalog
            .opinion_for(prim, field, 1, 5., InterpolationType::Linear, &[])
            .unwrap();
        assert_eq!(
            second.opinion.value.time_samples().unwrap()[0].1,
            Value::Double(25.)
        );
        let source = catalog
            .evaluation_for(prim, field, 1, 5., InterpolationType::Linear)
            .unwrap();
        assert_eq!(source.set_name.as_ref(), "second");
        assert_eq!(source.lower.layer, Some(LayerId(3)));
        assert_eq!(
            catalog.sample_kinds_for(prim, field, 1),
            vec![(0., false), (10., false)]
        );
        assert_eq!(catalog.sample_kinds_for(prim, field, 0), vec![(0., false)]);
    }

    #[test]
    fn variant_clip_anchor_keeps_local_strength_and_descendant_reference_mapping() {
        use crate::{Reference, SublayerEntry, Time, VariantSetSpec, VariantSpec};
        let (mut store, _, prim, field) = template_stage(true);
        let mode = store.tokens().intern("mode");
        let a = store.tokens().intern("a");
        let child = store.property_path("/P/Q.x");
        let clip_child = store.property_path("/Clip/Q.x");
        let mut root = store.layer(LayerId(1)).unwrap().clone();
        root.sublayers.push(SublayerEntry::new(LayerId(4)));
        let owner = root.prims.get_mut(&prim).unwrap();
        let variant = VariantSpec {
            fields: core::mem::take(&mut owner.fields),
            ..VariantSpec::default()
        };
        owner.rare_mut().variant_selections.insert(mode, a);
        owner
            .rare_mut()
            .variant_set_names
            .make_mut()
            .prepend
            .push(mode);
        owner.rare_mut().variant_sets.insert(
            mode,
            VariantSetSpec {
                variants: [(a, variant)].into_iter().collect(),
            },
        );
        root.prims.insert(
            child.prim_path(),
            PrimSpec::def().with_property(field, PropertySpec::attribute()),
        );
        store.insert_layer(root);
        let mut weaker = Layer::new(LayerId(4));
        let mut local = PropertySpec::attribute();
        local.default = Some(Value::Double(23.));
        weaker
            .prims
            .insert(prim, PrimSpec::over().with_property(field, local));
        store.insert_layer(weaker);
        let mut clip = store.layer(LayerId(2)).unwrap().clone();
        let mut samples = PropertySpec::attribute();
        samples.time_samples = vec![(0., Value::Double(41.))].into();
        clip.prims.insert(
            clip_child.prim_path(),
            PrimSpec::def().with_property(field, samples),
        );
        store.insert_layer(clip);
        let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
        let parent = PropertyPath::new(prim, field);
        assert_eq!(
            stage
                .read_property(parent, Time::at(0.), |v| Some(v.clone()))
                .unwrap()
                .value,
            Value::Double(23.)
        );
        assert_eq!(
            stage
                .read_property(child, Time::at(0.), |v| Some(v.clone()))
                .unwrap()
                .value,
            Value::Double(41.)
        );
        let world = store.property_path("/World.x");
        let world_child = store.property_path("/World/Q.x");
        let mut reference = Layer::new(LayerId(10));
        let mut world_spec = PrimSpec::def();
        world_spec.references = ListOp::explicit(vec![Reference::new(LayerId(1), prim)]).into();
        reference.prims.insert(world.prim_path(), world_spec);
        store.insert_layer(reference);
        let stage = Stage::compose(&mut store, LayerId(10), StageOptions::default());
        assert_eq!(
            stage
                .read_property(world, Time::at(0.), |v| Some(v.clone()))
                .unwrap()
                .value,
            Value::Double(23.)
        );
        assert_eq!(
            stage
                .read_property(world_child, Time::at(0.), |v| Some(v.clone()))
                .unwrap()
                .value,
            Value::Double(41.)
        );
        // The source names the node whose site authors the clip set: the
        // referenced prim's variant, as OpenUSD's resolve info does.
        let source = stage
            .property_clip_source(world_child.prim_path(), field, Time::at(0.))
            .expect("clip source");
        let graph = stage.explain_prim_graph(world_child.prim_path()).unwrap();
        let node = graph.node(source.node).expect("node of the prim's graph");
        assert_eq!(node.arc_kind(), crate::ArcKind::Variants);
        assert_eq!(
            node.site().display(&store.paths, &store.tokens),
            "/P{mode=a}Q"
        );
    }

    #[test]
    fn confirmed_missing_template_candidates_compact_without_losing_inventory() {
        let (_, stage, prim, field) = template_stage(true);
        let requests = stage.clip_asset_requests();
        assert_eq!(requests.len(), 3);
        assert!(
            requests
                .iter()
                .all(|r| r.role == ClipAssetRole::TemplateCandidate)
        );
        assert_eq!(requests[1].identifier.as_ref(), "clip.1.usda");
        assert_eq!(
            requests[1].status,
            ClipAssetStatus::Unavailable(ClipAssetUnavailable::Missing)
        );
        assert!(stage.clip_issues().is_empty());
        assert_eq!(stage.property_sample_times(prim, field), vec![0., 2.]);
    }

    #[test]
    fn unresolved_template_candidates_report_inventory_without_partial_schedule() {
        let (_, stage, prim, field) = template_stage(false);
        let requests = stage.clip_asset_requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            requests[1].status,
            ClipAssetStatus::Unavailable(ClipAssetUnavailable::Unanswered)
        );
        assert_eq!(stage.clip_issues().len(), 1);
        assert_eq!(
            stage.clip_issues()[0].kind,
            ClipIssueKind::UnresolvedTemplate
        );
        assert!(stage.property_sample_times(prim, field).is_empty());
    }
}

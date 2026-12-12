// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bounds from authored or intrinsic extents, with component-space accumulation.
//!
//! Built-in geometry can compute its extent from points or shape parameters.
//! Hosts can supply explicit extent providers; missing geometry is an error.
//! It preserves an oriented range and matrix, rather than repeatedly aligning
//! boxes in every ancestor's coordinates. OpenUSD: `UsdGeomBBoxCache`.

mod reduction;
use reduction::{MIN_CHILDREN, Reduction};

use crate::diagnostic::{Describe, Names, with_store};
use crate::{
    gf,
    imageable::{PurposeInfo, PurposeInputs, Visibility, local_visibility},
    usd_geom::ImageablePurpose,
    view::{PrimView, Scene},
    xform::XformCache,
};
use alloc::{boxed::Box, vec, vec::Vec};
use hashbrown::{HashMap, HashSet};
use layerstack::Time;
use layerstack::{LayerStore, PathId};

/// An axis-aligned double-precision range. A reversed axis denotes emptiness.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(alias = "GfRange3d")]
pub struct Range3d {
    /// Minimum coordinates.
    pub min: [f64; 3],
    /// Maximum coordinates.
    pub max: [f64; 3],
}
impl Default for Range3d {
    fn default() -> Self {
        Self {
            min: [f64::MAX; 3],
            max: [-f64::MAX; 3],
        }
    }
}
/// An `extent`: the minimum and maximum corners of an axis-aligned box, in
/// single precision, as a boundable's `extent` attribute and each purpose of
/// a model's `extentsHint` hold it.
pub type Extent = [[f32; 3]; 2];

impl Range3d {
    /// The range as a `float3` extent, as `GfVec3f(GfRange3d::GetMin())` and
    /// `GetMax()` convert it: each coordinate rounded to single precision,
    /// and an empty range as `GfRange3d()`'s, `f32::MAX` minimum and
    /// `-f32::MAX` maximum.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "an extent is float3[], as OpenUSD publishes it"
    )]
    pub fn to_extent(&self) -> Extent {
        if self.is_empty() {
            return [[f32::MAX; 3], [-f32::MAX; 3]];
        }
        [self.min.map(|v| v as f32), self.max.map(|v| v as f32)]
    }
    /// Whether any axis has no extent.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        (0..3).any(|i| self.min[i] > self.max[i])
    }
    /// Component-wise union, as `GfRange3d::UnionWith`.
    /// The canonical empty range is its identity; finite reversed ranges
    /// retain their endpoints, matching OpenUSD even when empty.
    pub fn union_with(&mut self, other: Self) {
        for i in 0..3 {
            self.min[i] = self.min[i].min(other.min[i]);
            self.max[i] = self.max[i].max(other.max[i]);
        }
    }
}

/// An oriented bound: `range` transformed by the row-vector `matrix`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(alias = "GfBBox3d")]
pub struct BoundingBox {
    /// Range before transformation.
    pub range: Range3d,
    /// Row-vector transform (translation in its last row).
    pub matrix: [[f64; 4]; 4],
}
impl Default for BoundingBox {
    fn default() -> Self {
        Self {
            range: Range3d::default(),
            matrix: gf::IDENTITY,
        }
    }
}
impl BoundingBox {
    /// The aligned enclosing range after applying the matrix.
    #[must_use]
    #[doc(alias = "GfBBox3d::ComputeAlignedRange")]
    #[doc(alias = "ComputeAlignedRange")]
    pub fn aligned_range(&self) -> Range3d {
        if self.range.is_empty() {
            return self.range;
        }
        // GfBBox3d::ComputeAlignedRange, Graphics Gems' interval transform.
        let mut result = Range3d {
            min: self.matrix[3][..3].try_into().unwrap(),
            max: self.matrix[3][..3].try_into().unwrap(),
        };
        for j in 0..3 {
            for i in 0..3 {
                let a = self.range.min[i] * self.matrix[i][j];
                let b = self.range.max[i] * self.matrix[i][j];
                result.min[j] += a.min(b);
                result.max[j] += a.max(b);
            }
        }
        result
    }

    /// `GfBBox3d::Transform`. From the identity (the usual untransformed
    /// bound) the product is `matrix` itself, signed zeros aside.
    pub(crate) fn transformed(mut self, matrix: &gf::Matrix4) -> Self {
        self.matrix = if self.matrix == gf::IDENTITY {
            *matrix
        } else {
            gf::mul(&self.matrix, matrix)
        };
        self
    }
}

/// An unsupported or invalid input; no partial bound is returned.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BoundsError {
    /// No composed prim exists at this path.
    MissingPrim(PathId),
    /// Neither an authored extent nor a computed one is available.
    ExtentUnavailable(PathId),
    /// Host evaluation or retained numeric input failed.
    ExtentProvider {
        /// Boundable whose extent was requested.
        prim: PathId,
        /// Input failure with property or host diagnostic context.
        source: crate::extent::ExtentError,
    },
    /// Point-instancer arrays or prototype transforms are invalid.
    InvalidPointInstancer {
        /// The instancer path.
        prim: PathId,
        /// The underlying transform error.
        source: crate::point_instancer::PointInstancerError,
    },
    /// Prototype bounds revisit an active instancer or exceed 64 nested instancers.
    PointInstancerCycle(PathId),
    /// A point-instance query names a prim that is not a `PointInstancer`.
    NotPointInstancer(PathId),
    /// A point-instance query names an instance past the instancer's
    /// `protoIndices`.
    InstanceOutOfRange {
        /// The instancer path.
        instancer: PathId,
        /// The requested position in the instancer's arrays.
        instance: usize,
        /// The number of instances the instancer has.
        count: usize,
    },
    /// Component-space conversion requires an invertible world transform.
    SingularTransform(PathId),
}
impl BoundsError {
    /// Stable diagnostic code shared by native and Wasm bounds queries.
    /// Use [`Self::display`] for the message with resolved scene paths.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingPrim(_) => "prim.not_found",
            Self::ExtentUnavailable(_) => "bounds.extent",
            Self::ExtentProvider { .. } => "bounds.extent_provider",
            Self::InvalidPointInstancer { .. } => "bounds.instancer",
            Self::PointInstancerCycle(_) => "bounds.instancer_cycle",
            Self::SingularTransform(_) => "bounds.singular",
            Self::NotPointInstancer(_) => "instancer.not_instancer",
            Self::InstanceOutOfRange { .. } => "instancer.instance_range",
        }
    }

    /// The error in words, its prims and properties written as paths with
    /// `store`, the store the stage was composed from. `Display` writes
    /// the same with ids.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}
impl Describe for BoundsError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("cannot compute bounds: ")?;
        match self {
            Self::MissingPrim(prim) => write!(f, "no composed prim is at {}", names.path(*prim)),
            Self::ExtentUnavailable(prim) => write!(
                f,
                "no usable authored or computed `extent` for {}",
                names.path(*prim)
            ),
            Self::ExtentProvider { prim, source } => {
                write!(f, "the extent of {} is unavailable: ", names.path(*prim))?;
                source.describe(f, names)
            }
            Self::InvalidPointInstancer { prim, source } => {
                write!(f, "the point instancer {} is invalid: ", names.path(*prim))?;
                source.reason(f, names)
            }
            Self::PointInstancerCycle(prim) => write!(
                f,
                "the point instancer {} reaches an instancer it is inside, or nests more than 64 \
                 instancers",
                names.path(*prim)
            ),
            Self::NotPointInstancer(prim) => {
                write!(f, "{} is not a point instancer", names.path(*prim))
            }
            Self::InstanceOutOfRange {
                instancer,
                instance,
                count,
            } => write!(
                f,
                "the point instancer {} has {count} instances, none at {instance}",
                names.path(*instancer)
            ),
            Self::SingularTransform(prim) => write!(
                f,
                "the world transform of {} is singular, so it has no component space",
                names.path(*prim)
            ),
        }
    }
}
impl core::fmt::Display for BoundsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for BoundsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::ExtentProvider { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Policies held constant for a cache's lifetime.
///
/// Build it as a struct literal that names the fields it sets and takes
/// the rest from `..BoundsOptions::default()`: a field a later release adds then
/// keeps its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundsOptions {
    /// Purposes contributing to queried bounds, in any order; only the
    /// default purpose by default.
    pub included_purposes: Vec<ImageablePurpose>,
    /// Use `extentsHint` on models, in default/render/proxy/guide order;
    /// `false` by default.
    pub use_extents_hint: bool,
    /// Include invisible and non-imageable typed child subtrees, as OpenUSD
    /// does when bypassing its inclusion filter. A queried root is always
    /// included. `false` by default.
    pub ignore_visibility: bool,
}
impl Default for BoundsOptions {
    fn default() -> Self {
        Self {
            included_purposes: vec![ImageablePurpose::Default],
            use_extents_hint: false,
            ignore_visibility: false,
        }
    }
}

/// Observable work performed since construction or clearing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BoundsStats {
    /// Prim bounds evaluated. A native instance's prototype children count
    /// once for all the instances that share them.
    pub computed: usize,
    /// Prim bounds reused.
    pub hits: usize,
    /// Cached prim bounds evicted by explicit invalidation.
    pub invalidated: usize,
}

// A cached result is replaced as a whole; it never needs spare capacity.
type PurposeBounds = Box<[(ImageablePurpose, BoundingBox)]>;

// Ancestry inputs belong to the tracked parent, not to each child query.
// Reuse the dependency entry instead of retaining a second per-prim index.
#[derive(Clone, Debug, Default)]
struct Children {
    tracked: HashSet<PathId>,
    concrete: Option<bool>,
    purpose: Option<PurposeInfo>,
}

// A cache that resolves prototypes for native instances: the prototype
// roots it resolves children of, each the first instance of its prototype
// (or an instance of its own, when its prototype cannot be shared), and the
// inheritable purpose of the instances it resolves them for.
#[derive(Clone, Debug, Default)]
struct PrototypeContext {
    purpose: Option<ImageablePurpose>,
    roots: HashSet<PathId>,
    // Roots with an evicted descendant, whose instances the owner evicts.
    evicted: Vec<PathId>,
    // Whether each root's bounds may be shared by its prototype's instances.
    shared: HashMap<PathId, bool>,
    // The point-instancer prototypes each root's bounds consulted.
    dependencies: HashMap<PathId, Vec<PathId>>,
    // The instancers with prototype edges, by the root they are under.
    instancers: HashMap<Option<PathId>, HashSet<PathId>>,
}
impl PrototypeContext {
    // `root`, or a prim above it, changed: what was derived from it goes.
    fn evict(&mut self, root: PathId) {
        self.evicted.push(root);
        self.shared.remove(&root);
        self.dependencies.remove(&root);
    }
}

// The prototype children of instances whose inheritable purpose is `purpose`.
#[derive(Clone, Debug)]
struct PrototypeScope {
    purpose: Option<ImageablePurpose>,
    cache: Box<BoundsCache>,
}

#[derive(Clone, Debug)]
struct Entry<T> {
    value: T,
    varying: bool,
    epoch: u64,
}
impl<T> Entry<T> {
    fn valid(&self, epoch: u64) -> bool {
        !self.varying || self.epoch == epoch
    }
}

/// Caller-owned bounds at one time and for one scene.
///
/// Pass each successful live change report to [`Self::apply_changes`]. For
/// manual edits affecting geometry, transforms, purpose, visibility, kinds or
/// topology, [`Self::invalidate`] evicts cached descendants and marks ancestors
/// dirty by indexed dependencies. After an edit, wide static parents retain
/// range reductions so later leaf edits update only their contribution paths.
/// It does not observe edits automatically. Clear between unrelated scenes.
/// Intrinsic extents are computed for point-based geometry (including meshes
/// and tetrahedral meshes), points, curves, planes, cubes, spheres, cylinders,
/// cones and capsules, including `Cylinder_1` and `Capsule_1`, when a valid
/// authored extent is unavailable. Plane dimensions resolve at the requested
/// time. Other providers can be supplied with [`Self::with_extent_providers`];
/// missing geometry is an error, never a silently incomplete bound. Computed point-instancer extents
/// retain prototype dependencies, including prototypes outside their namespace.
/// Prototype extent evaluation always uses ordinary visibility and no model
/// hints, independently of the querying cache. Nested graphs are limited to 64
/// instancers and cycles return an explicit error.
///
/// Child inclusion follows OpenUSD's defined, non-abstract, imageable/unknown
/// type traversal and local visibility. A query includes its root even when
/// invisible. Authored boundable extents and model hints prune descendants.
///
/// Native instances share their prototype's bounds, as OpenUSD's cache does
/// (AOUSD Core §11.3.3): the prototype's children are resolved once, in the
/// prototype's own frame, for all instances whose inheritable purpose (the
/// purpose they pass to the prototype's children, authored on them or above
/// them) is the same; each instance then places them with its transform.
/// 200 instances of a 50-prim prototype under one prim compute 251 prim
/// bounds ([`BoundsStats::computed`]), not 10,201. The prototype's children
/// are those of its first instance ([`layerstack::stage::Prototype::instances`]),
/// and inside it models, purposes, transform resets and component spaces
/// are the prototype's: an instance proxy queried directly is resolved in
/// its own namespace instead, as OpenUSD resolves it. A prototype holding a
/// prim whose host extent provider does not declare its extent the same for
/// every instance
/// ([`ExtentProvider::same_for_every_instance`](crate::extent::ExtentProvider::same_for_every_instance))
/// is resolved from each instance, with the same prototype rules. Point
/// instancer cycles and the 64-instancer limit span prototypes: an
/// instancer placing an instance of its own prototype is
/// [`BoundsError::PointInstancerCycle`], where OpenUSD recurses until it
/// crashes.
#[derive(Clone, Debug)]
#[doc(alias = "UsdGeomBBoxCache")]
pub struct BoundsCache {
    time: Time,
    options: BoundsOptions,
    entries: HashMap<PathId, Entry<PurposeBounds>>,
    // Inclusion is an input of the parent reduction, including when false.
    // Keep it independently of bounds so excluded subtrees need no evaluation.
    inclusions: HashMap<PathId, Entry<bool>>,
    children: HashMap<PathId, Children>,
    ancestry: Vec<PathId>,
    transforms: XformCache,
    reductions: HashMap<PathId, Reduction>,
    promote: HashSet<PathId>,
    instancer_prototypes: HashMap<PathId, Vec<PathId>>,
    active_instancers: HashSet<PathId>,
    // The intrinsic provider has fixed policies, independent of its caller.
    prototype_cache: Option<Box<Self>>,
    // Native instances' prototype children, one cache per inheritable
    // instance purpose (OpenUSD `UsdGeomBBoxCache::_PrimContext`).
    scopes: Vec<PrototypeScope>,
    // In a scope's cache: what it resolves prototypes in.
    context: Option<PrototypeContext>,
    // The instances whose bounds place each prototype root's children,
    // and the root each such instance's bound places.
    instance_users: HashMap<PathId, HashSet<PathId>>,
    occurrences: HashMap<PathId, PathId>,
    stats: BoundsStats,
    epoch: u64,
    extent_providers: crate::extent::ExtentProviders,
    extent_revision: u64,
    extent_dependencies: HashMap<PathId, crate::extent::ExtentDependencies>,
}
impl BoundsCache {
    /// An empty cache at `time`, with explicit traversal policies.
    #[must_use]
    pub fn new(time: Time, options: BoundsOptions) -> Self {
        Self {
            time,
            options,
            entries: HashMap::new(),
            inclusions: HashMap::new(),
            children: HashMap::new(),
            ancestry: Vec::new(),
            transforms: XformCache::new(time),
            reductions: HashMap::new(),
            promote: HashSet::new(),
            instancer_prototypes: HashMap::new(),
            active_instancers: HashSet::new(),
            prototype_cache: None,
            scopes: Vec::new(),
            context: None,
            instance_users: HashMap::new(),
            occurrences: HashMap::new(),
            stats: BoundsStats::default(),
            epoch: 1,
            extent_providers: crate::extent::ExtentProviders::default(),
            extent_revision: 0,
            extent_dependencies: HashMap::new(),
        }
    }
    /// An empty cache with explicit host extent providers. Providers are selected
    /// by nearest typed-schema ancestor, and authored extents take precedence.
    #[must_use]
    pub fn with_extent_providers(
        time: Time,
        options: BoundsOptions,
        providers: crate::extent::ExtentProviders,
    ) -> Self {
        let mut cache = Self::new(time, options);
        cache.extent_providers = providers;
        cache
    }
    /// Replace host dispatch and drop all results, including prototype results.
    /// Use this when registering, replacing or removing host capabilities.
    pub fn set_extent_providers(&mut self, providers: crate::extent::ExtentProviders) {
        self.extent_providers = providers;
        self.clear();
    }
    /// Current caller-supplied revision of host geometry and external inputs.
    #[must_use]
    pub fn extent_revision(&self) -> u64 {
        self.extent_revision
    }
    /// Update host geometry revision and drop all derived results when it changes.
    /// Revision values are opaque equality tokens, so resetting or wrapping is
    /// supported. `clear` also forces reevaluation if a revision is reused.
    /// The host must call this after changing data outside the composed stage.
    pub fn set_extent_revision(&mut self, revision: u64) {
        if self.extent_revision != revision {
            self.extent_revision = revision;
            self.clear();
        }
    }
    /// Inputs consulted by the last host evaluation of this exact prim, including
    /// failed queries. Stage dependencies are conservative until reevaluation.
    #[must_use]
    pub fn extent_dependencies(&self, path: PathId) -> Option<&crate::extent::ExtentDependencies> {
        self.extent_dependencies
            .get(&path)
            .or_else(|| self.prototype_cache.as_ref()?.extent_dependencies(path))
            .or_else(|| {
                self.scopes
                    .iter()
                    .find_map(|scope| scope.cache.extent_dependencies(path))
            })
    }
    /// Work counters since construction or clearing.
    #[must_use]
    pub fn stats(&self) -> BoundsStats {
        let mut stats = self.stats;
        let inner = self
            .prototype_cache
            .iter()
            .chain(self.scopes.iter().map(|scope| &scope.cache));
        for cache in inner {
            let inner = cache.stats();
            stats.computed += inner.computed;
            stats.hits += inner.hits;
            stats.invalidated += inner.invalidated;
        }
        stats
    }
    pub(crate) fn transforms_mut(&mut self) -> &mut XformCache {
        &mut self.transforms
    }
    pub(crate) fn transform_stats(&self) -> crate::XformCacheStats {
        let mut stats = self.transforms.stats();
        let inner = self
            .prototype_cache
            .iter()
            .chain(self.scopes.iter().map(|scope| &scope.cache));
        for cache in inner {
            let inner = cache.transform_stats();
            stats.local_computed += inner.local_computed;
            stats.world_computed += inner.world_computed;
            stats.hits += inner.hits;
        }
        stats
    }
    /// Number of cached prim bounds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
            + self.prototype_cache.as_ref().map_or(0, |cache| cache.len())
            + self
                .scopes
                .iter()
                .map(|scope| scope.cache.len())
                .sum::<usize>()
    }
    /// Whether no prim bounds are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Drop every result and reset counters.
    #[doc(alias = "UsdGeomBBoxCache::Clear")]
    #[doc(alias = "Clear")]
    pub fn clear(&mut self) {
        self.extent_dependencies.clear();
        self.prototype_cache = None;
        self.scopes.clear();
        self.instance_users.clear();
        self.occurrences.clear();
        if let Some(context) = &mut self.context {
            *context = PrototypeContext {
                purpose: context.purpose.clone(),
                ..PrototypeContext::default()
            };
        }
        self.instancer_prototypes.clear();
        self.active_instancers.clear();
        self.entries.clear();
        self.inclusions.clear();
        self.children.clear();
        self.ancestry.clear();
        self.transforms.clear();
        self.reductions.clear();
        self.promote.clear();
        self.stats = BoundsStats::default();
        self.epoch = 1;
    }
    /// Change time in O(1), retaining static bounds and transform state.
    /// Sampled bounds and inclusion decisions are reevaluated on demand;
    /// counters and cache occupancy are retained. Single samples count as
    /// dependencies because numeric time can differ from default time.
    #[doc(alias = "UsdGeomBBoxCache::SetTime")]
    #[doc(alias = "SetTime")]
    pub fn set_time(&mut self, time: Time) {
        if self.time != time {
            if let Some(epoch) = self.epoch.checked_add(1) {
                self.epoch = epoch;
            } else {
                self.clear();
            }
            self.time = time;
            self.transforms.set_time(time);
            if let Some(cache) = &mut self.prototype_cache {
                cache.set_time(time);
            }
            for scope in &mut self.scopes {
                scope.cache.set_time(time);
            }
        }
    }
    /// Invalidate `path`, cached descendants, and ancestors whose bounds include it.
    ///
    /// Deleted paths may be passed: their interned namespace is sufficient.
    /// Visits indexed descendants and namespace ancestors, rather than scanning
    /// every cached prim. A wide static parent's first edit builds a retained
    /// reduction; later child changes update it in logarithmic work per purpose.
    /// Structural changes retire affected reductions. Animated and small
    /// parents continue to fold their children when recomputed.
    pub fn invalidate(&mut self, scene: &Scene<'_>, path: PathId) {
        if let Some(cache) = &mut self.prototype_cache {
            cache.invalidate(scene, path);
            cache.drop_evictions();
        }
        for scope in &mut self.scopes {
            scope.cache.invalidate(scene, path);
        }
        self.transforms.invalidate(scene, path);
        self.invalidate_extent_dependents(scene, path);
        self.invalidate_prototypes(scene, path);
        self.invalidate_bounds(scene, path);
        self.invalidate_instances(scene);
    }

    /// Applies a complete successful live change report against the resulting
    /// scene. Transform invalidation shares stage topology. Bounds retain their
    /// own reduction dependencies, including excluded children and ancestors.
    /// Pass every report before querying results affected by edits.
    pub fn apply_changes(&mut self, scene: &Scene<'_>, changes: &layerstack::Changes) {
        if let Some(cache) = &mut self.prototype_cache {
            cache.apply_changes(scene, changes);
            cache.drop_evictions();
        }
        for scope in &mut self.scopes {
            scope.cache.apply_changes(scene, changes);
        }
        self.transforms.apply_changes(scene, changes);
        // Resync roots cover removals too. Retained reduction dependencies
        // reach deleted and excluded descendants without revisiting ancestors
        // once for every entry in the exact removal inventory.
        for &path in &changes.resynced {
            self.invalidate_extent_dependents(scene, path);
            self.invalidate_prototypes(scene, path);
            self.invalidate_bounds(scene, path);
        }
        // A prim's own information changed: conservatively, its bounds.
        for &path in &changes.changed_info_only {
            self.invalidate_extent_dependents(scene, path);
            self.invalidate_prototypes(scene, path);
            self.invalidate_bounds(scene, path);
        }
        let mut last = None;
        for change in &changes.changed_properties {
            let path = change.property.prim_path();
            // The list runs by prim: each prim's dependents once.
            if last != Some(path) {
                self.invalidate_extent_dependents(scene, path);
                last = Some(path);
            }
            if bounds_property(scene.store().tokens().resolve(change.property.property())) {
                self.invalidate_prototypes(scene, path);
                self.invalidate_bounds(scene, path);
            }
        }
        for property in &changes.resynced_properties {
            let path = property.prim_path();
            self.invalidate_extent_dependents(scene, path);
            if bounds_property(scene.store().tokens().resolve(property.property())) {
                self.invalidate_prototypes(scene, path);
                self.invalidate_bounds(scene, path);
            }
        }
        self.invalidate_instances(scene);
    }

    // Evict the instances placing the children of each prototype root a
    // scope evicted a descendant of (the scope keeps its other children),
    // then the point instancers those instances are prototypes of, through
    // one worklist (`affected_instancers`).
    fn invalidate_instances(&mut self, scene: &Scene<'_>) {
        let mut roots = Vec::new();
        for scope in &mut self.scopes {
            if let Some(context) = &mut scope.cache.context {
                roots.append(&mut context.evicted);
            }
        }
        let mut instances = Vec::new();
        for root in roots {
            for instance in self.instance_users.remove(&root).unwrap_or_default() {
                self.occurrences.remove(&instance);
                instances.push(instance);
            }
        }
        if instances.is_empty() {
            return;
        }
        for &instance in &instances {
            self.invalidate_bounds(scene, instance);
        }
        for instancer in self.affected_instancers(scene, &instances) {
            self.invalidate_bounds(scene, instancer);
        }
    }

    // A cache's own evictions concern only an owner that reads them.
    fn drop_evictions(&mut self) {
        if let Some(context) = &mut self.context {
            context.evicted.clear();
        }
    }

    // The bound of `instance` no longer places its root's children: unlink
    // it, and once the instance is gone, the prototype edges it held.
    fn forget_occurrence(&mut self, scene: &Scene<'_>, instance: PathId) {
        let Some(root) = self.occurrences.remove(&instance) else {
            return;
        };
        if let Some(users) = self.instance_users.get_mut(&root) {
            users.remove(&instance);
            if users.is_empty() {
                self.instance_users.remove(&root);
            }
        }
        if scene.prim(instance).is_none() {
            self.instancer_prototypes.remove(&instance);
        }
    }

    fn invalidate_extent_dependents(&mut self, scene: &Scene<'_>, path: PathId) {
        // Provider inputs may be any property, including outside the boundable's
        // namespace. Retain failed-read edges so source creation can recover.
        let mut pending = vec![path];
        let mut visited = HashSet::new();
        while let Some(changed) = pending.pop() {
            if !visited.insert(changed) {
                continue;
            }
            let changed_path = scene.store().paths().resolve(changed);
            let affected: Vec<_> = self
                .extent_dependencies
                .iter()
                .chain(
                    self.prototype_cache
                        .iter()
                        .flat_map(|cache| cache.extent_dependencies.iter()),
                )
                .filter_map(|(&prim, inputs)| {
                    inputs
                        .prims
                        .iter()
                        .any(|&input| {
                            let input = scene.store().paths().resolve(input);
                            changed_path.is_prefix_of(input) || input.is_prefix_of(changed_path)
                        })
                        .then_some(prim)
                })
                .collect();
            for prim in affected {
                self.invalidate_bounds(scene, prim);
                self.invalidate_prototypes(scene, prim);
                pending.push(prim);
            }
        }
    }

    fn prototype_edges(&self) -> impl Iterator<Item = (&PathId, &Vec<PathId>)> {
        self.instancer_prototypes.iter().chain(
            self.prototype_cache
                .iter()
                .flat_map(|cache| cache.instancer_prototypes.iter()),
        )
    }

    // The instancers whose prototypes are at, above or under a changed
    // path, and transitively those whose prototypes hold such an
    // instancer. One pass over the edges per level of nesting, however
    // many paths changed.
    fn affected_instancers(&self, scene: &Scene<'_>, changed: &[PathId]) -> Vec<PathId> {
        let mut affected = Vec::new();
        let mut seen: HashSet<PathId> = changed.iter().copied().collect();
        let mut frontier = seen.clone();
        while !frontier.is_empty() {
            // The frontier and every prim above it: a prototype among them
            // holds a changed path.
            let mut above = HashSet::new();
            for &path in &frontier {
                let mut at = Some(path);
                while let Some(prim) = at {
                    if !above.insert(prim) {
                        break;
                    }
                    at = scene.parent(prim);
                }
            }
            let mut next = HashSet::new();
            for (&instancer, prototypes) in self.prototype_edges() {
                if seen.contains(&instancer) {
                    continue;
                }
                let overlaps = prototypes.iter().any(|&prototype| {
                    if above.contains(&prototype) {
                        return true;
                    }
                    // A changed path at or above the prototype.
                    let mut at = Some(prototype);
                    while let Some(prim) = at {
                        if frontier.contains(&prim) {
                            return true;
                        }
                        at = scene.parent(prim);
                    }
                    false
                });
                if overlaps {
                    next.insert(instancer);
                }
            }
            for &instancer in &next {
                seen.insert(instancer);
                affected.push(instancer);
            }
            frontier = next;
        }
        affected
    }
    fn invalidate_prototypes(&mut self, scene: &Scene<'_>, path: PathId) {
        for instancer in self.affected_instancers(scene, &[path]) {
            self.invalidate_bounds(scene, instancer);
        }
    }
    /// Prototype roots consulted by the last bounds computations under `path`,
    /// including nested, masked and missing prototypes. Results are unique,
    /// in namespace order.
    /// Dependencies remain conservative after edits until recomputation, so a
    /// failed retained query can recover when a missing prototype is created.
    #[must_use]
    pub fn prototype_dependencies(&self, scene: &Scene<'_>, path: PathId) -> Vec<PathId> {
        let mut pending = vec![path];
        let mut visited = HashSet::new();
        let mut result = HashSet::new();
        while let Some(root) = pending.pop() {
            if !visited.insert(root) {
                continue;
            }
            for (&instancer, prototypes) in self.prototype_edges() {
                if scene
                    .store()
                    .paths()
                    .resolve(root)
                    .is_prefix_of(scene.store().paths().resolve(instancer))
                {
                    for &prototype in prototypes {
                        if result.insert(prototype) {
                            pending.push(prototype);
                        }
                    }
                }
            }
        }
        let mut result: Vec<_> = result.into_iter().collect();
        let store = scene.store();
        store.paths().sort_paths(&mut result, store.tokens());
        result
    }

    pub(crate) fn prototype_overlap(
        &self,
        scene: &Scene<'_>,
        root: PathId,
        changed: PathId,
    ) -> bool {
        self.affected_instancers(scene, &[changed])
            .iter()
            .any(|&instancer| {
                scene
                    .store()
                    .paths()
                    .resolve(root)
                    .is_prefix_of(scene.store().paths().resolve(instancer))
            })
    }

    fn invalidate_bounds(&mut self, scene: &Scene<'_>, path: PathId) {
        let mut pending = vec![path];
        while let Some(at) = pending.pop() {
            if let Some(context) = &mut self.context
                && context.roots.remove(&at)
            {
                // The prototype's root, or an ancestor of it, changed: its
                // whole subtree goes, and it may no longer be a root.
                context.evict(at);
            }
            self.forget_occurrence(scene, at);
            self.stats.invalidated += usize::from(self.entries.remove(&at).is_some());
            self.inclusions.remove(&at);
            self.reductions.remove(&at);
            self.promote.remove(&at);
            if let Some(children) = self.children.remove(&at) {
                pending.extend(children.tracked);
            }
        }
        if let Some(parent) = scene.parent(path)
            && let Some(children) = self.children.get_mut(&parent)
        {
            children.tracked.remove(&path);
        }
        let mut child = path;
        while let Some(parent) = scene.parent(child) {
            if let Some(context) = &mut self.context
                && context.roots.contains(&parent)
            {
                context.evict(parent);
            }
            self.forget_occurrence(scene, parent);
            self.stats.invalidated += usize::from(self.entries.remove(&parent).is_some());
            let count = scene.prim(parent).map_or(0, |prim| prim.children().len());
            let retained = self
                .reductions
                .get_mut(&parent)
                .is_some_and(|reduction| reduction.mark(child, count));
            if !retained {
                self.reductions.remove(&parent);
                if count >= MIN_CHILDREN {
                    self.promote.insert(parent);
                } else {
                    self.promote.remove(&parent);
                }
            }
            child = parent;
        }
    }
    /// Bound in the queried prim's own coordinates, retaining its orientation.
    #[doc(alias = "UsdGeomBBoxCache::ComputeUntransformedBound")]
    #[doc(alias = "ComputeUntransformedBound")]
    pub fn untransformed_bound(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<BoundingBox, BoundsError> {
        let included = self.options.included_purposes.clone();
        self.purpose_bound(scene, path, &included)
    }
    /// The untransformed bound of `purposes`, whatever the cache includes:
    /// every purpose's bound is kept, so this evicts nothing
    /// (`UsdGeomBBoxCache::SetIncludedPurposes`).
    fn purpose_bound(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        purposes: &[ImageablePurpose],
    ) -> Result<BoundingBox, BoundsError> {
        self.resolve(scene, path)?;
        let bounds = &self.entries[&path].value;
        let mut result = BoundingBox::default();
        for (purpose, bbox) in bounds {
            if purposes.contains(purpose) && !bbox.range.is_empty() {
                // All purpose buckets at one prim share the same frame.
                if result.range.is_empty() {
                    result = *bbox;
                } else if !bbox.range.is_empty() {
                    result.range.union_with(bbox.range);
                }
            }
        }
        Ok(result)
    }
    /// The `extentsHint` OpenUSD's `UsdGeomModelAPI::ComputeExtentsHint`
    /// computes for the prim with this cache: one extent per purpose, in
    /// default, render, proxy, guide order, each the prim's untransformed
    /// bound of that purpose alone (the cache's own options otherwise
    /// apply, model hints included), with trailing empty extents dropped but
    /// one kept. A boundable prim instead repeats its computed extent for
    /// all four purposes, computed as `UsdGeomBoundable::ComputeExtentFromPlugins`
    /// does, ignoring any authored `extent` (a point instancer's at this
    /// time against itself); when none can be computed, the hint is one
    /// empty extent. Author it with `GeomModelApiEdit::set_extents_hint`.
    ///
    /// # Errors
    /// The bounds errors of the prim's subtree, and of a point instancer's
    /// prototypes; invalid instance data computes no extent, as in OpenUSD.
    #[doc(alias = "UsdGeomModelAPI::ComputeExtentsHint")]
    #[doc(alias = "ComputeExtentsHint")]
    pub fn compute_extents_hint(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<Vec<Extent>, BoundsError> {
        // `UsdGeomImageable::GetOrderedPurposeTokens`.
        const PURPOSES: [ImageablePurpose; 4] = [
            ImageablePurpose::Default,
            ImageablePurpose::Render,
            ImageablePurpose::Proxy,
            ImageablePurpose::Guide,
        ];
        if scene.prim(path).is_none() {
            return Err(BoundsError::MissingPrim(path));
        }
        if scene.is_a(path, "Boundable") {
            // An instancer whose instances are invalid computes no extent.
            let computed =
                if let Some(instancer) = crate::usd_geom::PointInstancer::get(scene, path) {
                    match instancer.compute_extent(self.time, self.time, None) {
                        Ok(extent) => Some(extent),
                        Err(BoundsError::InvalidPointInstancer { .. }) => None,
                        Err(error) => return Err(error),
                    }
                } else {
                    self.compute_extent_from(scene, path, false)?
                        .map(|(range, _)| range.to_extent())
                };
            return Ok(match computed {
                Some(extent) => alloc::vec![extent; PURPOSES.len()],
                None => alloc::vec![Range3d::default().to_extent()],
            });
        }
        let mut hint = Vec::with_capacity(PURPOSES.len());
        let mut last_nonempty = 0;
        for (i, purpose) in PURPOSES.into_iter().enumerate() {
            let range = self.purpose_bound(scene, path, &[purpose])?.aligned_range();
            if !range.is_empty() {
                last_nonempty = i;
            }
            hint.push(range.to_extent());
        }
        hint.truncate(last_nonempty + 1);
        Ok(hint)
    }
    /// Bound with the queried prim's local transform applied (even with reset).
    #[doc(alias = "UsdGeomBBoxCache::ComputeLocalBound")]
    #[doc(alias = "ComputeLocalBound")]
    pub fn local_bound(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<BoundingBox, BoundsError> {
        let bbox = self.untransformed_bound(scene, path)?;
        let local = self
            .transforms
            .local_transform(scene, path)
            .ok_or(BoundsError::MissingPrim(path))?;
        Ok(bbox.transformed(&local.matrix))
    }
    /// Bound in world coordinates, retaining component-space orientation.
    #[doc(alias = "UsdGeomBBoxCache::ComputeWorldBound")]
    #[doc(alias = "ComputeWorldBound")]
    pub fn world_bound(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<BoundingBox, BoundsError> {
        let bbox = self.untransformed_bound(scene, path)?;
        Ok(bbox.transformed(&self.world(scene, path)?))
    }
    /// Bound expressed in `relative_to`'s coordinate frame.
    ///
    /// OpenUSD: `UsdGeomBBoxCache::ComputeRelativeBound`. Applies the
    /// queried prim's world transform and the inverse target world transform,
    /// including across reset boundaries. The target need not be an ancestor.
    /// Unlike `XformCache::relative_transform`, this always converts frames.
    /// Missing prims and singular target transforms return explicit errors.
    #[doc(alias = "UsdGeomBBoxCache::ComputeRelativeBound")]
    #[doc(alias = "ComputeRelativeBound")]
    pub fn relative_bound(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        relative_to: PathId,
    ) -> Result<BoundingBox, BoundsError> {
        let bbox = self.untransformed_bound(scene, path)?;
        let inverse = self.inverse_world(scene, relative_to)?;
        Ok(bbox.transformed(&gf::mul(&self.world(scene, path)?, &inverse)))
    }

    /// The bound of each instance of the point instancer at `instancer`
    /// that `instances` names, in the instancer's own space: its prototype's
    /// untransformed bound ([`Self::untransformed_bound`], with this cache's
    /// purposes and policies) placed by the instance's transform at the
    /// cache's time, the prototype's own transform included.
    ///
    /// `instances` are positions in the instancer's arrays
    /// ([`InstanceTransform::index`](crate::point_instancer::InstanceTransform::index)),
    /// not authored `ids`, in any order, repeats allowed; the result has one
    /// bound for each. Instances that `inactiveIds` or `invisibleIds` mask
    /// have bounds like any other: as in OpenUSD, the mask
    /// ([`PointInstancer::compute_mask`](crate::usd_geom::PointInstancer::compute_mask))
    /// is the caller's to apply, and `ids`, which only the mask reads, are
    /// not read. Each prototype's bound is computed once however many
    /// instances use it, and cached as every prim bound is.
    ///
    /// # Errors
    /// [`BoundsError::MissingPrim`] or [`BoundsError::NotPointInstancer`]
    /// for `instancer`; [`BoundsError::InvalidPointInstancer`] for invalid
    /// instance data (a missing or invalid prototype index, mismatched
    /// arrays, a property target as the prototype of a requested instance);
    /// [`BoundsError::InstanceOutOfRange`] for a position past the
    /// instancer's instances, where OpenUSD reads out of bounds; and the
    /// bounds errors of the prototypes used ([`BoundsError::MissingPrim`]
    /// for one that names no prim).
    ///
    /// OpenUSD: `UsdGeomBBoxCache::ComputePointInstanceUntransformedBounds`
    /// and its single-instance form.
    #[doc(alias = "UsdGeomBBoxCache::ComputePointInstanceUntransformedBounds")]
    #[doc(alias = "ComputePointInstanceUntransformedBounds")]
    #[doc(alias = "ComputePointInstanceUntransformedBound")]
    pub fn point_instance_untransformed_bounds(
        &mut self,
        scene: &Scene<'_>,
        instancer: PathId,
        instances: &[usize],
    ) -> Result<Vec<BoundingBox>, BoundsError> {
        self.point_instance_bounds(scene, instancer, instances, &gf::IDENTITY)
    }
    /// [`Self::point_instance_untransformed_bounds`] in the space of the
    /// instancer's parent: with the instancer's local transform applied
    /// (even when it resets the transform stack).
    ///
    /// # Errors
    /// As [`Self::point_instance_untransformed_bounds`].
    ///
    /// OpenUSD: `UsdGeomBBoxCache::ComputePointInstanceLocalBounds`.
    #[doc(alias = "UsdGeomBBoxCache::ComputePointInstanceLocalBounds")]
    #[doc(alias = "ComputePointInstanceLocalBounds")]
    #[doc(alias = "ComputePointInstanceLocalBound")]
    pub fn point_instance_local_bounds(
        &mut self,
        scene: &Scene<'_>,
        instancer: PathId,
        instances: &[usize],
    ) -> Result<Vec<BoundingBox>, BoundsError> {
        let local = self
            .transforms
            .local_transform(scene, instancer)
            .ok_or(BoundsError::MissingPrim(instancer))?
            .matrix;
        self.point_instance_bounds(scene, instancer, instances, &local)
    }
    /// [`Self::point_instance_untransformed_bounds`] in world space.
    ///
    /// # Errors
    /// As [`Self::point_instance_untransformed_bounds`].
    ///
    /// OpenUSD: `UsdGeomBBoxCache::ComputePointInstanceWorldBounds`.
    #[doc(alias = "UsdGeomBBoxCache::ComputePointInstanceWorldBounds")]
    #[doc(alias = "ComputePointInstanceWorldBounds")]
    #[doc(alias = "ComputePointInstanceWorldBound")]
    pub fn point_instance_world_bounds(
        &mut self,
        scene: &Scene<'_>,
        instancer: PathId,
        instances: &[usize],
    ) -> Result<Vec<BoundingBox>, BoundsError> {
        let world = self.world(scene, instancer)?;
        self.point_instance_bounds(scene, instancer, instances, &world)
    }
    /// [`Self::point_instance_untransformed_bounds`] in `relative_to`'s
    /// space, as [`Self::relative_bound`] expresses a prim's: the
    /// instancer's world transform, then the inverse of `relative_to`'s.
    ///
    /// OpenUSD 26.11 multiplies that inverse on the wrong side
    /// (`ancestorCtm.GetInverse() * primCtm` in bboxCache.cpp), which is
    /// right only when the two transforms commute; this places the
    /// instance's world bound in `relative_to`'s frame, as
    /// `ComputeRelativeBound` places a prim's.
    ///
    /// # Errors
    /// As [`Self::point_instance_untransformed_bounds`], and
    /// [`BoundsError::MissingPrim`] or [`BoundsError::SingularTransform`]
    /// for `relative_to`.
    ///
    /// OpenUSD: `UsdGeomBBoxCache::ComputePointInstanceRelativeBounds`.
    #[doc(alias = "UsdGeomBBoxCache::ComputePointInstanceRelativeBounds")]
    #[doc(alias = "ComputePointInstanceRelativeBounds")]
    #[doc(alias = "ComputePointInstanceRelativeBound")]
    pub fn point_instance_relative_bounds(
        &mut self,
        scene: &Scene<'_>,
        instancer: PathId,
        instances: &[usize],
        relative_to: PathId,
    ) -> Result<Vec<BoundingBox>, BoundsError> {
        let world = self.world(scene, instancer)?;
        let inverse = self.inverse_world(scene, relative_to)?;
        self.point_instance_bounds(scene, instancer, instances, &gf::mul(&world, &inverse))
    }
    // bboxCache.cpp `_ComputePointInstanceBoundsHelper`: every instance's
    // transform, unmasked, then each requested one's prototype bound.
    fn point_instance_bounds(
        &mut self,
        scene: &Scene<'_>,
        instancer: PathId,
        instances: &[usize],
        frame: &gf::Matrix4,
    ) -> Result<Vec<BoundingBox>, BoundsError> {
        if scene.prim(instancer).is_none() {
            return Err(BoundsError::MissingPrim(instancer));
        }
        let view = crate::usd_geom::PointInstancer::get(scene, instancer)
            .ok_or(BoundsError::NotPointInstancer(instancer))?;
        let invalid = |source| BoundsError::InvalidPointInstancer {
            prim: instancer,
            source,
        };
        let transforms = view
            .prepare_unmasked_transforms(self.time)
            .map_err(invalid)?;
        // Preparing has checked there are some, and every instance's index.
        let prototypes = view.prototypes();
        let mut prototype_bounds: Vec<Option<BoundingBox>> = vec![None; prototypes.len()];
        let mut result = Vec::with_capacity(instances.len());
        for &instance in instances {
            let placed = transforms
                .get(instance)
                .ok_or(BoundsError::InstanceOutOfRange {
                    instancer,
                    instance,
                    count: transforms.source_len(),
                })?;
            let index = placed.prototype_index;
            let bound = match prototype_bounds[index] {
                Some(bound) => bound,
                None => {
                    // Only a prototype an instance uses must be a prim: a
                    // property target names none, so it has no bound.
                    let layerstack::TargetPath::Prim(prototype) = prototypes[index] else {
                        return Err(invalid(
                            crate::point_instancer::PointInstancerError::InvalidPrototypes,
                        ));
                    };
                    *prototype_bounds[index].insert(self.untransformed_bound(scene, prototype)?)
                }
            };
            result.push(bound.transformed(&gf::mul(&placed.matrix, frame)));
        }
        Ok(result)
    }

    // The transform to the world; in a prototype, to the prototype's root,
    // which is the world of its children (OpenUSD resolves a prototype with
    // an identity component transform: bboxCache.cpp
    // `_PrototypeBBoxResolver::_ExecuteTaskForPrototype`).
    fn world(&mut self, scene: &Scene<'_>, path: PathId) -> Result<gf::Matrix4, BoundsError> {
        if let Some(root) = self.prototype_root_above(scene, path) {
            return self
                .transforms
                .relative_transform(scene, path, root)
                .map(|relative| relative.matrix)
                .ok_or(BoundsError::MissingPrim(path));
        }
        self.transforms
            .local_to_world(scene, path)
            .ok_or(BoundsError::MissingPrim(path))
    }
    // Whether `world` might differ at another time; call it after `world`.
    fn world_might_vary(&mut self, scene: &Scene<'_>, path: PathId) -> bool {
        match self.prototype_root_above(scene, path) {
            Some(root) => self
                .transforms
                .relative_transform_varying(scene, path, root)
                .is_some_and(|(_, varying)| varying),
            None => self.transforms.world_might_vary(path),
        }
    }
    // In a prototype scope's cache, the prototype root at or above `path`.
    fn prototype_root_above(&self, scene: &Scene<'_>, path: PathId) -> Option<PathId> {
        let context = self.context.as_ref()?;
        if context.roots.is_empty() {
            return None;
        }
        let mut at = Some(path);
        while let Some(prim) = at {
            if context.roots.contains(&prim) {
                return Some(prim);
            }
            at = scene.parent(prim);
        }
        None
    }
    fn inverse_world(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<gf::Matrix4, BoundsError> {
        let (inverse, determinant) = gf::inverse(&self.world(scene, path)?);
        if determinant == 0.0 {
            return Err(BoundsError::SingularTransform(path));
        }
        Ok(inverse)
    }
    fn track(&mut self, scene: &Scene<'_>, path: PathId) {
        let mut child = path;
        while let Some(parent) = scene.parent(child) {
            if !self
                .children
                .entry(parent)
                .or_default()
                .tracked
                .insert(child)
            {
                break;
            }
            child = parent;
        }
    }

    fn concrete_ancestry(&mut self, scene: &Scene<'_>, path: PathId) -> bool {
        self.ancestry.clear();
        let mut at = path;
        let concrete = loop {
            // A prototype root is defined and not abstract, wherever its
            // first instance is (`Usd_PrimData::_ComposeAndCacheFlags`).
            if self
                .context
                .as_ref()
                .is_some_and(|context| context.roots.contains(&at))
            {
                break true;
            }
            if let Some(concrete) = self.children.get(&at).and_then(|entry| entry.concrete) {
                break concrete;
            }
            // UsdPrim's defined/abstract traversal flags inherit through the
            // namespace. The pseudo-root supplies the initial true flag.
            let Some(parent) = scene.parent(at) else {
                break true;
            };
            self.ancestry.push(at);
            if scene.prim(at).map(layerstack::Prim::specifier) != Some(layerstack::Specifier::Def) {
                break false;
            }
            at = parent;
        };
        for &at in &self.ancestry {
            if let Some(entry) = self.children.get_mut(&at) {
                entry.concrete = Some(concrete);
            }
        }
        concrete
    }

    fn purpose(&mut self, scene: &Scene<'_>, path: PathId) -> ImageablePurpose {
        self.purpose_info(scene, path).purpose
    }
    fn purpose_info(&mut self, scene: &Scene<'_>, path: PathId) -> PurposeInfo {
        self.ancestry.clear();
        let mut at = path;
        let mut info = loop {
            // A prototype root has its instances' inheritable purpose
            // (bboxCache.cpp `_ComputePurposeInfo`).
            if let Some(context) = &self.context
                && context.roots.contains(&at)
            {
                break Some(PurposeInfo {
                    purpose: context.purpose.clone().unwrap_or(ImageablePurpose::Default),
                    inheritable: context.purpose.is_some(),
                    authored_on: None,
                });
            }
            if let Some(info) = self
                .children
                .get(&at)
                .and_then(|entry| entry.purpose.as_ref())
            {
                break Some(info.clone());
            }
            let Some(parent) = scene.parent(at) else {
                break None;
            };
            self.ancestry.push(at);
            at = parent;
        };
        // OpenUSD bboxCache.cpp _ComputePurposeInfo uses the parent's retained
        // purpose to avoid rediscovering the entire lineage for every leaf.
        // Purpose is a default-time input; source changes retire this metadata
        // with its existing namespace dependency entry, while time changes do not.
        while let Some(at) = self.ancestry.pop() {
            let own = PurposeInputs::read(scene, at);
            let current = PurposeInfo::inherit(info.as_ref(), &own, at);
            if let Some(entry) = self.children.get_mut(&at) {
                entry.purpose = Some(current.clone());
            }
            info = Some(current);
        }
        info.unwrap_or(PurposeInfo {
            purpose: ImageablePurpose::Default,
            inheritable: false,
            authored_on: None,
        })
    }
    fn resolve(&mut self, scene: &Scene<'_>, path: PathId) -> Result<(), BoundsError> {
        if scene.prim(path).is_none() {
            return Err(BoundsError::MissingPrim(path));
        }
        if self.valid(path) {
            self.stats.hits += 1;
            return Ok(());
        }
        // Explicit postorder traversal: authored namespace depth never consumes
        // the Rust call stack. Children are filtered once per recomputed parent.
        let mut work: Vec<(PathId, Option<Vec<PathId>>)> = vec![(path, None)];
        while let Some((current, children)) = work.pop() {
            if self.valid(current) {
                continue;
            }
            let prim = PrimView::new(*scene, current);
            let hint_varying = self.options.use_extents_hint
                && scene.is_model(current)
                && prim.property_might_vary("extentsHint");
            let (bounds, varying) = if let Some(children) = children {
                // A retained reduction was entirely static when built. Only
                // dirty children's inclusion inputs can introduce variability.
                let inclusion_varies = |child: &PathId| {
                    self.inclusions
                        .get(child)
                        .is_some_and(|entry| entry.varying)
                };
                let inclusion_varying = if let Some(reduction) = self.reductions.get(&current) {
                    reduction.dirty.iter().any(inclusion_varies)
                } else {
                    scene
                        .prim(current)
                        .is_some_and(|prim| prim.child_paths().iter().any(inclusion_varies))
                };
                let (bounds, varying) = self.compute(scene, current, &children)?;
                (bounds, varying || hint_varying || inclusion_varying)
            } else {
                self.track(scene, current);
                if let Some((bounds, varying)) = self.direct_bounds(scene, current)? {
                    (bounds, hint_varying || varying)
                } else if let Some(root) = prototype_root(scene, current) {
                    let (bounds, varying) = self.instance_bounds(scene, current, root)?;
                    (bounds, hint_varying || varying)
                } else {
                    let candidates: Vec<_> = if let Some(reduction) = self.reductions.get(&current)
                    {
                        reduction.dirty.iter().copied().collect()
                    } else {
                        child_paths(scene, current)
                    };
                    let children: Vec<_> = candidates
                        .into_iter()
                        .filter(|&child| self.include_child(scene, child))
                        .collect();
                    let pending: Vec<_> = children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|child| !self.valid(*child))
                        .collect();
                    work.push((current, Some(children)));
                    work.extend(pending.into_iter().map(|child| (child, None)));
                    continue;
                }
            };
            if varying {
                // Time changes remain O(1). Animated reductions use the normal
                // traversal, rather than maintaining a second temporal index.
                self.reductions.remove(&current);
            }
            self.promote.remove(&current);
            self.stats.computed += 1;
            self.entries.insert(
                current,
                Entry {
                    value: bounds,
                    varying,
                    epoch: self.epoch,
                },
            );
        }
        Ok(())
    }
    fn valid(&self, path: PathId) -> bool {
        self.entries
            .get(&path)
            .is_some_and(|entry| entry.valid(self.epoch))
    }
    fn include_child(&mut self, scene: &Scene<'_>, child: PathId) -> bool {
        if let Some(entry) = self.inclusions.get(&child)
            && entry.valid(self.epoch)
        {
            return entry.value;
        }
        // Even a skipped child depends on its own type/visibility/definition.
        // Index it before returning false, so ancestor invalidation reaches it.
        self.track(scene, child);
        let included = self.concrete_ancestry(scene, child)
            && (self.options.ignore_visibility || {
                // OpenUSD bboxCache.cpp _ShouldIncludePrim reads only ordinary
                // visibility. Most geometry is Imageable; test it first and
                // avoid rediscovering that type when reading the attribute.
                let imageable = scene.is_a(child, "Imageable");
                (imageable || !scene.is_a(child, "Typed"))
                    && (!imageable
                        || local_visibility(&PrimView::new(*scene, child), self.time)
                            != Some(Visibility::Invisible))
            });
        let varying = !self.options.ignore_visibility
            && PrimView::new(*scene, child).property_might_vary("visibility");
        self.inclusions.insert(
            child,
            Entry {
                value: included,
                varying,
                epoch: self.epoch,
            },
        );
        included
    }
    fn compute_extent(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<Option<(Range3d, bool)>, BoundsError> {
        self.compute_extent_from(scene, path, true)
    }
    // `UsdGeomBoundable::ComputeExtent` when `authored`, else
    // `ComputeExtentFromPlugins`, which skips the authored extent.
    fn compute_extent_from(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        authored: bool,
    ) -> Result<Option<(Range3d, bool)>, BoundsError> {
        let failure = |source| BoundsError::ExtentProvider { prim: path, source };
        if authored
            && let Some(extent) =
                crate::extent::authored(scene, path, self.time).map_err(failure)?
        {
            self.extent_dependencies.remove(&path);
            return Ok(Some(extent));
        }
        if let Some((schema, provider)) = self.extent_providers.select(scene, path) {
            let mut context = crate::extent::ExtentContext::new(
                *scene,
                path,
                self.time,
                schema,
                self.extent_revision,
            );
            let result = provider.compute_extent(&mut context);
            let varying = context.dependencies.time_varying
                || PrimView::new(*scene, path).property_might_vary("extent");
            context.dependencies.time_varying = varying;
            self.extent_dependencies.insert(path, context.dependencies);
            if let Some(error) = context.input_error {
                return Err(failure(error));
            }
            let range = result.map_err(failure)?;
            if !range.min.iter().chain(&range.max).all(|v| v.is_finite()) {
                return Err(failure(crate::extent::ExtentError::NonFinite {
                    prim: path,
                }));
            }
            return Ok(Some((range, varying)));
        }
        #[cfg(feature = "usd-skel")]
        {
            // UsdSkel's extent plugins: posed joint pivots, which depend on
            // animation and bindings outside the prim's own properties.
            type Compute = fn(
                &mut crate::extent::ExtentContext<'_>,
            ) -> Result<Range3d, crate::extent::ExtentError>;
            let compute: Option<(&str, Compute)> = if scene.is_a(path, "Skeleton") {
                Some(("Skeleton", crate::skel::extent::skeleton))
            } else if scene.is_a(path, "SkelRoot") {
                Some(("SkelRoot", crate::skel::extent::skel_root))
            } else {
                None
            };
            if let Some((schema, compute)) = compute {
                let schema = scene
                    .store()
                    .tokens()
                    .lookup(schema)
                    .expect("a registered schema name");
                let mut context = crate::extent::ExtentContext::new(
                    *scene,
                    path,
                    self.time,
                    schema,
                    self.extent_revision,
                );
                let result = compute(&mut context);
                context.dependencies.time_varying |=
                    PrimView::new(*scene, path).property_might_vary("extent");
                let varying = context.dependencies.time_varying;
                self.extent_dependencies.insert(path, context.dependencies);
                return result.map(|range| Some((range, varying))).map_err(failure);
            }
        }
        self.extent_dependencies.remove(&path);
        if authored {
            crate::extent::checked_compute(scene, path, self.time).map_err(failure)
        } else {
            crate::extent::checked_intrinsic(scene, path, self.time).map_err(failure)
        }
    }

    fn direct_bounds(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<Option<(PurposeBounds, bool)>, BoundsError> {
        let prim = PrimView::new(*scene, path);
        if self.options.use_extents_hint
            && scene.is_model(path)
            && let Some(hint) = vectors(&prim, "extentsHint", self.time)?.filter(|v| v.len() >= 2)
        {
            use ImageablePurpose::{Default, Guide, Proxy, Render};
            return Ok(Some((
                [Default, Render, Proxy, Guide]
                    .into_iter()
                    .zip(hint.as_chunks::<2>().0)
                    .map(|(purpose, extent)| (purpose, box_from_extent(extent)))
                    .collect(),
                prim.property_might_vary("extentsHint"),
            )));
        }
        let extent = if scene.is_a(path, "Boundable") {
            self.compute_extent(scene, path)?
        } else {
            None
        };
        if scene.is_a(path, "PointInstancer") && extent.is_none() {
            // UsdGeomPointInstancer::_ComputeExtent uses a separate
            // BBoxCache with fixed policies; caller hints and visibility
            // must not alter intrinsic prototype geometry (AOUSD Core §12.3).
            // Nor does an instance's purpose: in a prototype the extent is
            // computed as if no instance gave one. The extent is then filed
            // under the instancer's own purpose, the instance's included.
            let fixed = !self.options.ignore_visibility
                && !self.options.use_extents_hint
                && self
                    .context
                    .as_ref()
                    .is_none_or(|context| context.purpose.is_none());
            let (range, varying) = if fixed {
                self.instancer_extent(scene, path)?
            } else {
                let mut active = core::mem::take(&mut self.active_instancers);
                let result = lend_active(&mut active, self.fixed_cache(), |cache| {
                    cache.instancer_extent(scene, path)
                });
                self.active_instancers = active;
                result?
            };
            return Ok(Some((
                Box::new([(
                    self.purpose(scene, path),
                    BoundingBox {
                        range,
                        matrix: gf::IDENTITY,
                    },
                )]),
                varying,
            )));
        }
        if scene.is_a(path, "Boundable") {
            let (range, varying) = extent.ok_or(BoundsError::ExtentUnavailable(path))?;
            let purpose = self.purpose(scene, path);
            return Ok(Some((
                Box::new([(
                    purpose,
                    BoundingBox {
                        range,
                        matrix: gf::IDENTITY,
                    },
                )]),
                varying,
            )));
        }
        Ok(None)
    }
    // The cache with fixed policies that computes point-instancer extents:
    // OpenUSD's purposes, ordinary visibility, no hints, and in a prototype
    // the same roots with no instance's purpose.
    fn fixed_cache(&mut self) -> &mut Self {
        let time = self.time;
        let providers = self.extent_providers.clone();
        let revision = self.extent_revision;
        let roots = self.context.as_ref().map(|context| context.roots.clone());
        self.prototype_cache.get_or_insert_with(|| {
            let mut cache = Self::with_extent_providers(
                time,
                BoundsOptions {
                    included_purposes: vec![
                        ImageablePurpose::Default,
                        ImageablePurpose::Proxy,
                        ImageablePurpose::Render,
                    ],
                    ..BoundsOptions::default()
                },
                providers,
            );
            cache.extent_revision = revision;
            cache.context = roots.map(|roots| PrototypeContext {
                roots,
                ..PrototypeContext::default()
            });
            Box::new(cache)
        })
    }

    // Resolve prototype children from `root`, here and in the cache that
    // computes point-instancer extents.
    fn add_root(&mut self, root: PathId) {
        if let Some(context) = &mut self.context {
            context.roots.insert(root);
        }
        if let Some(cache) = &mut self.prototype_cache {
            cache.add_root(root);
        }
    }

    // A point instancer's intrinsic extent, refusing a cycle or more than
    // 64 nested instancers; the active instancers are shared with every
    // cache this one lends them to (`lend_active`).
    fn instancer_extent(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<(Range3d, bool), BoundsError> {
        if self.active_instancers.len() >= 64 || !self.active_instancers.insert(path) {
            return Err(BoundsError::PointInstancerCycle(path));
        }
        let result = self.instancer_bounds(scene, path);
        self.active_instancers.remove(&path);
        result
    }

    // Retain an instancer's prototype edges, indexed in a prototype scope
    // by the root the instancer is under.
    fn record_edges(&mut self, scene: &Scene<'_>, instancer: PathId, prototypes: Vec<PathId>) {
        if self.context.is_some() {
            let root = self.prototype_root_above(scene, instancer);
            if let Some(context) = &mut self.context {
                context
                    .instancers
                    .entry(root)
                    .or_default()
                    .insert(instancer);
            }
        }
        self.instancer_prototypes.insert(instancer, prototypes);
    }

    // UsdGeomPointInstancer extent provider unions default/proxy/render
    // prototype bounds into one float3 extent.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "USD extent providers publish float3[]"
    )]
    fn instancer_bounds(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<(Range3d, bool), BoundsError> {
        let instancer = crate::usd_geom::PointInstancer::get(scene, path)
            .ok_or(BoundsError::MissingPrim(path))?;
        // UsdGeomBBoxCache refuses the invalid prim a property target names.
        let prototypes = instancer
            .prototypes()
            .into_iter()
            .map(|target| match target {
                layerstack::TargetPath::Prim(path) => Ok(path),
                layerstack::TargetPath::Property(_) => Err(BoundsError::InvalidPointInstancer {
                    prim: path,
                    source: crate::point_instancer::PointInstancerError::InvalidPrototypes,
                }),
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.record_edges(scene, path, prototypes.clone());
        let transforms = instancer
            .compute_instance_transforms(
                self.time,
                self.time,
                crate::point_instancer::InstanceTransformOptions::default(),
            )
            .map_err(|source| BoundsError::InvalidPointInstancer { prim: path, source })?;
        let mut varying = [
            "positions",
            "protoIndices",
            "ids",
            "invisibleIds",
            "scales",
            "orientations",
            "orientationsf",
            "velocities",
            "accelerations",
            "angularVelocities",
        ]
        .iter()
        .any(|name| instancer.property_might_vary(name));
        // Retain every prototype dependency, including currently masked ones.
        for &prototype in &prototypes {
            self.resolve(scene, prototype)?;
            varying |= self.entries[&prototype].varying;
            let prim = PrimView::new(*scene, prototype);
            varying |= prim.prim().is_some_and(|handle| {
                handle.property_names().into_iter().any(|name| {
                    crate::xform::is_transform_property(name) && prim.property_might_vary(name)
                })
            });
        }
        let mut range = Range3d::default();
        for instance in transforms {
            for (purpose, bounds) in &self.entries[&prototypes[instance.prototype_index]].value {
                if matches!(
                    purpose,
                    ImageablePurpose::Default | ImageablePurpose::Proxy | ImageablePurpose::Render
                ) {
                    range.union_with(bounds.transformed(&instance.matrix).aligned_range());
                }
            }
        }
        if !range.is_empty() {
            range.min = range.min.map(|value| f64::from(value as f32));
            range.max = range.max.map(|value| f64::from(value as f32));
        }
        Ok((range, varying))
    }

    // OpenUSD bboxCache.cpp _ResolvePrim: accumulate in nearest component
    // or subcomponent space, then retain the component-to-local matrix. In a
    // prototype the root's frame is the outermost: the prototype has no
    // kind and the world of its children.
    fn component_frame(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Result<ComponentFrame, BoundsError> {
        let mut component = path;
        loop {
            if scene.kind(component).is_some_and(|kind| {
                scene.kinds().is_a(kind, crate::kind::COMPONENT)
                    || scene.kinds().is_a(kind, crate::kind::SUBCOMPONENT)
            }) || self
                .context
                .as_ref()
                .is_some_and(|context| context.roots.contains(&component))
            {
                break;
            }
            match scene.parent(component) {
                Some(parent) => component = parent,
                None => break,
            }
        }
        let inverse_component = self.inverse_world(scene, component)?;
        let local_to_component = gf::mul(&self.world(scene, path)?, &inverse_component);
        let (component_to_local, determinant) = gf::inverse(&local_to_component);
        if determinant == 0.0 {
            return Err(BoundsError::SingularTransform(path));
        }
        let varying = self.world_might_vary(scene, component) || self.world_might_vary(scene, path);
        Ok(ComponentFrame {
            inverse_component,
            local_to_component,
            component_to_local,
            varying,
        })
    }

    /// A native instance's bound: its prototype's children, resolved once
    /// for every instance with the same inheritable purpose, each placed
    /// with its local transform and the instance's frame.
    ///
    /// OpenUSD: bboxCache.cpp `_ResolvePrim` for an instance prim, whose
    /// children are the prototype's in the `_PrimContext` of the instance's
    /// inheritable purpose; `_Resolve` resolves those prototypes first.
    /// Spec: AOUSD Core §11.3.3 (instances share their prototype).
    fn instance_bounds(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        root: PathId,
    ) -> Result<(PurposeBounds, bool), BoundsError> {
        let ComponentFrame {
            local_to_component,
            component_to_local,
            mut varying,
            ..
        } = self.component_frame(scene, path)?;
        // The prototype's children inherit the instance's purpose when it
        // is inheritable. A `default` one gives what no purpose gives, so
        // those instances share with the instances of no purpose.
        let info = self.purpose_info(scene, path);
        let purpose =
            (info.inheritable && info.purpose != ImageablePurpose::Default).then_some(info.purpose);
        let scope = match self
            .scopes
            .iter()
            .position(|scope| scope.purpose == purpose)
        {
            Some(scope) => scope,
            None => {
                let mut cache = Self::with_extent_providers(
                    self.time,
                    self.options.clone(),
                    self.extent_providers.clone(),
                );
                cache.extent_revision = self.extent_revision;
                cache.context = Some(PrototypeContext {
                    purpose: purpose.clone(),
                    ..PrototypeContext::default()
                });
                self.scopes.push(PrototypeScope {
                    purpose,
                    cache: Box::new(cache),
                });
                self.scopes.len() - 1
            }
        };
        let cache = &mut self.scopes[scope].cache;
        // A prototype holding a prim whose host extent may differ between
        // instances is resolved from each instance instead.
        let root = if cache.shares_prototype(scene, root) {
            root
        } else {
            path
        };
        cache.add_root(root);
        let mut result: Vec<(ImageablePurpose, BoundingBox)> = Vec::new();
        for child in child_paths(scene, root) {
            let included = cache.include_child(scene, child);
            varying |= cache.inclusions[&child].varying;
            if !included {
                continue;
            }
            lend_active(&mut self.active_instancers, cache, |cache| {
                cache.resolve(scene, child)
            })?;
            // OpenUSD places a prototype child by its local transform,
            // whether or not that resets the transform stack.
            let (local, local_varying) = cache
                .transforms
                .relative_transform_varying(scene, child, root)
                .ok_or(BoundsError::MissingPrim(child))?;
            let entry = &cache.entries[&child];
            varying |= local_varying || entry.varying;
            let child_to_component = gf::mul(&local.matrix, &local_to_component);
            for (purpose, bbox) in &entry.value {
                let range = bbox.transformed(&child_to_component).aligned_range();
                if let Some((_, held)) = result.iter_mut().find(|(p, _)| p == purpose) {
                    held.range.union_with(range);
                } else {
                    result.push((
                        purpose.clone(),
                        BoundingBox {
                            range,
                            matrix: component_to_local,
                        },
                    ));
                }
            }
        }
        // Point-instancer prototypes inside the prototype are this
        // instance's, so that edits of them reach it.
        let prototypes = cache.root_dependencies(scene, root);
        if prototypes.is_empty() {
            self.instancer_prototypes.remove(&path);
        } else {
            self.record_edges(scene, path, prototypes);
        }
        self.instance_users.entry(root).or_default().insert(path);
        self.occurrences.insert(path, root);
        Ok((result.into_boxed_slice(), varying))
    }

    // In a prototype scope: whether the bounds resolved from `root` hold
    // for every instance of its prototype, which they do unless a host
    // extent provider that does not say so covers a prim under it
    // (`ExtentProvider::same_for_every_instance`). Remembered until the
    // root is evicted.
    fn shares_prototype(&mut self, scene: &Scene<'_>, root: PathId) -> bool {
        if self.extent_providers.is_empty() {
            return true;
        }
        if let Some(&shared) = self
            .context
            .as_ref()
            .and_then(|context| context.shared.get(&root))
        {
            return shared;
        }
        let mut pending = child_paths(scene, root);
        let mut shared = true;
        while let Some(prim) = pending.pop() {
            if self
                .extent_providers
                .select(scene, prim)
                .is_some_and(|(_, provider)| !provider.same_for_every_instance())
            {
                shared = false;
                break;
            }
            pending.extend(child_paths(scene, prim));
        }
        if let Some(context) = &mut self.context {
            context.shared.insert(root, shared);
        }
        shared
    }

    // In a prototype scope: the point-instancer prototypes the bounds
    // resolved from `root` consulted, transitively, found through the
    // instancers indexed under each root rather than every edge, and
    // remembered until the root is evicted.
    fn root_dependencies(&mut self, scene: &Scene<'_>, root: PathId) -> Vec<PathId> {
        if let Some(dependencies) = self
            .context
            .as_ref()
            .and_then(|context| context.dependencies.get(&root))
        {
            return dependencies.clone();
        }
        let caches: Vec<&Self> = core::iter::once(&*self)
            .chain(self.prototype_cache.as_deref())
            .collect();
        let under = |key: Option<PathId>, prefix: Option<PathId>| -> Vec<PathId> {
            let mut found = Vec::new();
            for cache in &caches {
                let Some(instancers) = cache
                    .context
                    .as_ref()
                    .and_then(|context| context.instancers.get(&key))
                else {
                    continue;
                };
                found.extend(instancers.iter().copied().filter(|&instancer| {
                    prefix.is_none_or(|prefix| {
                        scene
                            .store()
                            .paths()
                            .resolve(prefix)
                            .is_prefix_of(scene.store().paths().resolve(instancer))
                    })
                }));
            }
            found
        };
        let mut pending = under(Some(root), None);
        let mut visited = HashSet::new();
        let mut result = HashSet::new();
        while let Some(instancer) = pending.pop() {
            if !visited.insert(instancer) {
                continue;
            }
            let prototypes = caches
                .iter()
                .filter_map(|cache| cache.instancer_prototypes.get(&instancer))
                .flatten();
            for &prototype in prototypes {
                if !result.insert(prototype) {
                    continue;
                }
                // Instancers under the root are pending already.
                let above = self.prototype_root_above(scene, prototype);
                if above != Some(root) {
                    pending.extend(under(above, Some(prototype)));
                }
            }
        }
        let result: Vec<_> = result.into_iter().collect();
        if let Some(context) = &mut self.context {
            context.dependencies.insert(root, result.clone());
        }
        result
    }

    fn compute(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        children: &[PathId],
    ) -> Result<(PurposeBounds, bool), BoundsError> {
        let ComponentFrame {
            inverse_component,
            component_to_local,
            mut varying,
            ..
        } = self.component_frame(scene, path)?;
        let retained = self.reductions.remove(&path);
        let incremental = retained.is_some();
        let mut reduction = retained.or_else(|| {
            self.promote
                .contains(&path)
                .then(|| Reduction::new(child_paths(scene, path)))
        });
        if let Some(reduction) = &mut reduction {
            // Leave a rebuild request behind if any later child query fails.
            self.promote.insert(path);
            reduction.clear_dirty_leaves();
        }
        let mut result: Vec<(ImageablePurpose, BoundingBox)> = Vec::new();
        for &child in children {
            self.stats.hits += 1;
            let child_to_component = gf::mul(&self.world(scene, child)?, &inverse_component);
            varying |= self.world_might_vary(scene, child) || self.entries[&child].varying;
            for (purpose, bbox) in &self.entries[&child].value {
                let range = bbox.transformed(&child_to_component).aligned_range();
                if let Some(reduction) = &mut reduction {
                    if !reduction.set(child, purpose, range) {
                        // A scene may author arbitrarily many purpose tokens.
                        // Bound retained storage to four arrays; fall back to
                        // the ordinary fold for this query. This retry cannot
                        // recurse again: both promotion and the tree are gone.
                        self.promote.remove(&path);
                        let all: Vec<_> = child_paths(scene, path)
                            .into_iter()
                            .filter(|&child| self.include_child(scene, child))
                            .collect();
                        return self.compute(scene, path, &all);
                    }
                    continue;
                }
                if let Some((_, held)) = result.iter_mut().find(|(p, _)| p == purpose) {
                    held.range.union_with(range);
                } else {
                    // Most parents observe just one purpose. Allocate only
                    // when a contribution exists, without Vec's four-element
                    // minimum for the first push or a later shrinking realloc.
                    if result.is_empty() {
                        result.reserve_exact(1);
                    }
                    result.push((
                        purpose.clone(),
                        BoundingBox {
                            range,
                            matrix: component_to_local,
                        },
                    ));
                }
            }
        }
        if let Some(mut reduction) = reduction {
            if incremental {
                reduction.update_dirty();
            } else {
                reduction.build();
            }
            reduction.dirty.clear();
            let result = reduction.bounds(component_to_local);
            self.reductions.insert(path, reduction);
            return Ok((result, varying));
        }
        Ok((result.into_boxed_slice(), varying))
    }
}
// The frame a prim accumulates its children's bounds in.
struct ComponentFrame {
    inverse_component: gf::Matrix4,
    local_to_component: gf::Matrix4,
    component_to_local: gf::Matrix4,
    // Whether the prim's or the component's transform might vary.
    varying: bool,
}

fn vectors(
    prim: &PrimView<'_>,
    name: &str,
    time: Time,
) -> Result<Option<Vec<[f32; 3]>>, BoundsError> {
    let read = |value: &layerstack::Value, tokens: &layerstack::TokenInterner| {
        crate::value::read_array(value, tokens, crate::value::read_float3)
    };
    prim.try_read_value(name, time, read)
        .map_err(|error| BoundsError::ExtentProvider {
            prim: prim.path(),
            source: crate::extent::ExtentError::Decode {
                property: layerstack::PropertyPath::new(
                    prim.path(),
                    prim.scene()
                        .store()
                        .tokens()
                        .lookup(name)
                        .expect("decoded property token"),
                ),
                error,
            },
        })
}
fn box_from_extent(extent: &[[f32; 3]]) -> BoundingBox {
    BoundingBox {
        range: Range3d {
            min: extent[0].map(f64::from),
            max: extent[1].map(f64::from),
        },
        matrix: gf::IDENTITY,
    }
}

// Keep this inventory with the built-in extent providers in extent.rs. Unknown
// prim edits (including kind/schema changes) always invalidate conservatively.
pub(crate) fn bounds_property(name: &str) -> bool {
    crate::xform::is_transform_property(name)
        || matches!(
            name,
            "extent"
                | "extentsHint"
                | "points"
                | "widths"
                | "size"
                | "radius"
                | "radiusTop"
                | "radiusBottom"
                | "width"
                | "length"
                | "inputs:radius"
                | "inputs:length"
                | "inputs:width"
                | "inputs:height"
                | "height"
                | "axis"
                | "purpose"
                | "visibility"
                | "positions"
                | "protoIndices"
                | "prototypes"
                | "ids"
                | "invisibleIds"
                | "inactiveIds"
                | "scales"
                | "orientations"
                | "orientationsf"
                | "velocities"
                | "accelerations"
                | "angularVelocities"
                | "timeCodesPerSecond"
                | "framesPerSecond"
        )
}

/// The root of the prototype the prim at `path` is an instance of: the
/// prototype's first instance, whose children the cache resolves for all of
/// them. `None` when the prim is not a native instance.
fn prototype_root(scene: &Scene<'_>, path: PathId) -> Option<PathId> {
    let prototype = scene.prim(path)?.prototype()?;
    scene
        .stage()
        .prototype(prototype)?
        .instances()
        .first()
        .copied()
}

/// Runs `f` on `child` with `active`, the instancers being resolved, so that
/// cycle detection and the nesting limit span every cache a query reaches
/// (a prototype scope, a cache with fixed policies), and gives them back.
fn lend_active<R>(
    active: &mut HashSet<PathId>,
    child: &mut BoundsCache,
    f: impl FnOnce(&mut BoundsCache) -> R,
) -> R {
    core::mem::swap(active, &mut child.active_instancers);
    let result = f(child);
    core::mem::swap(active, &mut child.active_instancers);
    result
}

/// The paths of the active children of the prim at `path`, in composed
/// order; empty when the stage does not compose it.
fn child_paths(scene: &Scene<'_>, path: PathId) -> Vec<PathId> {
    scene
        .prim(path)
        .map(|prim| prim.child_paths().to_vec())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;
    use layerstack::{
        InMemoryStore, Layer, LayerId, PrimSpec, PropertySpec, Stage, StageOptions, Value,
    };

    /// Instances that come and go leave nothing behind: the cache holds no
    /// record of an occurrence whose bound it evicted, while the instance
    /// its prototype is resolved from stays.
    #[test]
    fn removed_instances_leave_no_users_behind() {
        use layerstack::{EditTarget, LiveStage, Reference, Transaction};
        let mut store = InMemoryStore::default();
        let asset = store.path("/Asset");
        let first = store.path("/A");
        let cube = store.tokens().intern("Cube");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(asset, PrimSpec::def());
        layer.insert_prim(
            store.path("/Asset/Cube"),
            PrimSpec::def().with_type_name(cube),
        );
        let siblings: Vec<_> = (0..20)
            .map(|i| store.path(&alloc::format!("/S{i}")))
            .collect();
        for &path in core::iter::once(&first).chain(&siblings) {
            layer.insert_prim(
                path,
                PrimSpec::def()
                    .with_instanceable(true)
                    .with_reference(Reference::new(LayerId(1), asset)),
            );
        }
        store.insert_layer(layer);
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let mut live = LiveStage::compose(&mut store, LayerId(1), options);
        let target = EditTarget::for_layer(LayerId(1));
        let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
        let held = |cache: &BoundsCache| {
            cache
                .instance_users
                .values()
                .map(HashSet::len)
                .sum::<usize>()
        };
        cache
            .world_bound(&Scene::new(live.stage(), &store), first)
            .unwrap();
        for sibling in siblings {
            let scene = Scene::new(live.stage(), &store);
            assert_eq!(
                scene.prim(sibling).and_then(layerstack::Prim::prototype),
                scene.prim(first).and_then(layerstack::Prim::prototype)
            );
            cache.world_bound(&scene, sibling).unwrap();
            assert_eq!(held(&cache), 2);
            let mut edit = Transaction::new();
            edit.remove_spec(target.prim(sibling));
            let report = live.apply(&mut store, &edit).unwrap();
            cache.apply_changes(&Scene::new(live.stage(), &store), &report.changes);
            assert_eq!(held(&cache), 1);
        }
    }

    #[test]
    fn parent_inputs_retire_with_changed_subtrees() {
        let mut store = InMemoryStore::default();
        let root = store.path("/World");
        let group = store.path("/World/Group");
        let leaves = [store.path("/World/Group/A"), store.path("/World/Group/B")];
        let xform = store.tokens().intern("Xform");
        let cube = store.tokens().intern("Cube");
        let purpose = store.tokens().intern("purpose");
        let render = store.tokens().intern("render");
        let proxy = store.tokens().intern("proxy");
        let schemas = Arc::new(crate::openusd(store.tokens()));
        let mut cache = BoundsCache::new(
            Time::Default,
            BoundsOptions {
                included_purposes: vec![ImageablePurpose::Render],
                ..BoundsOptions::default()
            },
        );
        for (specifier, inherited, override_leaf, expected_empty) in [
            (layerstack::Specifier::Def, render, false, false),
            (layerstack::Specifier::Def, proxy, false, true),
            (layerstack::Specifier::Def, proxy, true, false),
            (layerstack::Specifier::Class, render, false, true),
            (layerstack::Specifier::Over, render, false, true),
            (layerstack::Specifier::Def, render, false, false),
        ] {
            let mut layer = Layer::new(LayerId(1));
            layer.insert_prim(root, PrimSpec::def().with_type_name(xform));
            let mut group_spec = PrimSpec::def().with_type_name(xform).with_property(
                purpose,
                PropertySpec::attribute().with_default(Value::Token(inherited)),
            );
            group_spec.specifier = Some(specifier);
            layer.insert_prim(group, group_spec);
            for leaf in leaves {
                let mut spec = PrimSpec::def().with_type_name(cube);
                if override_leaf {
                    spec = spec.with_property(
                        purpose,
                        PropertySpec::attribute().with_default(Value::Token(render)),
                    );
                }
                layer.insert_prim(leaf, spec);
            }
            store.insert_layer(layer);
            let stage = Stage::compose(
                &mut store,
                LayerId(1),
                StageOptions {
                    schemas: Some(Arc::clone(&schemas)),
                    ..StageOptions::default()
                },
            );
            let scene = Scene::new(&stage, &store);
            cache.invalidate(&scene, group);
            let bound = cache.world_bound(&scene, root).unwrap();
            assert_eq!(bound.range.is_empty(), expected_empty);
            let mut fresh = BoundsCache::new(Time::Default, cache.options.clone());
            assert_eq!(bound, fresh.world_bound(&scene, root).unwrap());
            // Direct boundable queries do not inherit traversal exclusion.
            let direct = cache.world_bound(&scene, leaves[0]).unwrap();
            assert_eq!(
                direct.range.is_empty(),
                inherited == proxy && !override_leaf
            );
            // Only tracked parents retain the ancestry state.
            assert!(!cache.children.contains_key(&leaves[0]));
        }
    }

    #[test]
    fn wide_reductions_follow_edits_and_retire_on_structure_time_and_errors() {
        use layerstack::{
            LiveStage, PropertyPath,
            edit::{EditTarget, Transaction},
        };
        let mut store = InMemoryStore::default();
        let root = store.path("/World");
        let xform = store.tokens().intern("Xform");
        let cube = store.tokens().intern("Cube");
        let size = store.tokens().intern("size");
        let purpose = store.tokens().intern("purpose");
        let visibility = store.tokens().intern("visibility");
        let render = store.tokens().intern("render");
        let default = store.tokens().intern("default");
        let invisible = store.tokens().intern("invisible");
        let inherited = store.tokens().intern("inherited");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(root, PrimSpec::def().with_type_name(xform));
        let mut leaves = Vec::new();
        for i in 0..70 {
            let path = store.path(&alloc::format!("/World/P{i}"));
            layer.insert_prim(path, PrimSpec::def().with_type_name(cube));
            leaves.push(path);
        }
        store.insert_layer(layer);
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let mut live = LiveStage::compose(&mut store, LayerId(1), options);
        let target = EditTarget::for_layer(LayerId(1));
        let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
        cache
            .world_bound(&Scene::new(live.stage(), &store), root)
            .unwrap();
        assert!(
            cache.reductions.is_empty(),
            "cold queries do not allocate reductions"
        );
        let check = |cache: &mut BoundsCache, live: &LiveStage, store: &InMemoryStore| {
            let scene = Scene::new(live.stage(), store);
            let mut fresh = BoundsCache::new(cache.time, cache.options.clone());
            assert_eq!(
                cache.world_bound(&scene, root),
                fresh.world_bound(&scene, root)
            );
        };
        for (field, value) in [
            (size, Value::Double(20.0)),
            (size, Value::Double(3.0)),
            (purpose, Value::Token(render)),
            (purpose, Value::Token(default)),
            (visibility, Value::Token(invisible)),
            (visibility, Value::Token(inherited)),
            (size, Value::Double(1.0)),
        ] {
            let promoted = cache.reductions.contains_key(&root);
            let hits = cache.stats.hits;
            let mut edit = Transaction::new();
            edit.set_default(target.property(PropertyPath::new(leaves[0], field)), value);
            let applied = live.apply(&mut store, &edit).unwrap();
            cache.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
            check(&mut cache, &live, &store);
            assert!(cache.reductions.contains_key(&root));
            if promoted {
                assert!(
                    cache.stats.hits - hits < 10,
                    "unchanged siblings are not queried"
                );
            }
        }
        // Both pending edits must contribute, including shrinking a prior max.
        let mut edit = Transaction::new();
        edit.set_default(
            target.property(PropertyPath::new(leaves[0], size)),
            Value::Double(2.0),
        );
        edit.set_default(
            target.property(PropertyPath::new(leaves[1], size)),
            Value::Double(30.0),
        );
        let applied = live.apply(&mut store, &edit).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
        check(&mut cache, &live, &store);
        let mut edit = Transaction::new();
        edit.remove_spec(target.prim(leaves[1]));
        let removed = live.apply(&mut store, &edit).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &removed.changes);
        check(&mut cache, &live, &store);
        let restored = live.apply(&mut store, &removed.inverse).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &restored.changes);
        check(&mut cache, &live, &store);
        // Unknown purposes must remain correct without one full-size tree
        // per arbitrary token. Exceeding four buckets falls back to a fold.
        let mut edit = Transaction::new();
        for (i, &leaf) in leaves.iter().take(5).enumerate() {
            let custom = store.tokens().intern(alloc::format!("custom{i}"));
            edit.set_default(
                target.property(PropertyPath::new(leaf, purpose)),
                Value::Token(custom),
            );
        }
        let many_purposes = live.apply(&mut store, &edit).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &many_purposes.changes);
        check(&mut cache, &live, &store);
        assert!(cache.reductions.is_empty());
        let restored = live.apply(&mut store, &many_purposes.inverse).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &restored.changes);
        check(&mut cache, &live, &store);
        // Failed geometry must not leave a half-updated reduction reusable.
        let mut edit = Transaction::new();
        edit.remove_spec(target.prim(leaves[0]));
        edit.create_prim(
            target.prim(leaves[0]),
            layerstack::Specifier::Def,
            Some(store.tokens().intern("Mesh")),
        );
        let bad = live.apply(&mut store, &edit).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &bad.changes);
        for _ in 0..2 {
            check(&mut cache, &live, &store);
        }
        let fixed = live.apply(&mut store, &bad.inverse).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &fixed.changes);
        check(&mut cache, &live, &store);
        // A newly temporal input retires the static reduction.
        let mut edit = Transaction::new();
        for (time, size_value) in [(0.0, 4.0), (2.0, 40.0)] {
            edit.set_time_sample(
                target.property(PropertyPath::new(leaves[0], size)),
                time,
                Value::Double(size_value),
            );
        }
        let animated = live.apply(&mut store, &edit).unwrap();
        cache.apply_changes(&Scene::new(live.stage(), &store), &animated.changes);
        for time in [Time::at(0.0), Time::at(2.0), Time::Default] {
            cache.set_time(time);
            check(&mut cache, &live, &store);
            assert!(cache.reductions.is_empty());
        }
    }

    #[test]
    fn relative_queries_report_missing_and_singular_frames() {
        let mut store = InMemoryStore::default();
        let path = store.path("/Mesh");
        let missing = store.path("/Missing");
        let mesh = store.tokens().intern("Mesh");
        let extent = store.tokens().intern("extent");
        let scale = store.tokens().intern("xformOp:scale");
        let order = store.tokens().intern("xformOpOrder");
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(
            path,
            PrimSpec::def()
                .with_type_name(mesh)
                .with_property(
                    extent,
                    PropertySpec::attribute().with_default(Value::Array(vec![
                        Value::Vec3f([-1.0; 3]),
                        Value::Vec3f([1.0; 3]),
                    ])),
                )
                .with_property(
                    scale,
                    PropertySpec::attribute().with_default(Value::Vec3d([0.0; 3])),
                )
                .with_property(
                    order,
                    PropertySpec::attribute().with_default(Value::Array(vec![Value::Token(scale)])),
                ),
        );
        store.insert_layer(layer);
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::new(&stage, &store);
        let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
        assert_eq!(
            cache.relative_bound(&scene, path, missing),
            Err(BoundsError::MissingPrim(missing))
        );
        assert_eq!(
            cache.relative_bound(&scene, missing, path),
            Err(BoundsError::MissingPrim(missing))
        );
        assert_eq!(
            cache.relative_bound(&scene, path, path),
            Err(BoundsError::SingularTransform(path))
        );
        assert!(
            cache
                .transforms
                .relative_transform(&scene, path, missing)
                .is_none()
        );
        let relative = cache
            .transforms
            .relative_transform(&scene, path, path)
            .unwrap();
        assert_eq!(relative.matrix, gf::IDENTITY, "local walk needs no inverse");
        assert!(!relative.resets_xform_stack);
    }

    #[test]
    fn temporal_reuse_preserves_single_samples_errors_and_epoch_wrap() {
        let mut store = InMemoryStore::default();
        let root = store.path("/World");
        let static_leaf = store.path("/World/Static");
        let animated = store.path("/World/Animated");
        let xform = store.tokens().intern("Xform");
        let mesh = store.tokens().intern("Mesh");
        let extent = store.tokens().intern("extent");
        let value =
            |size: f32| Value::Array(vec![Value::Vec3f([-size; 3]), Value::Vec3f([size; 3])]);
        let mut layer = Layer::new(LayerId(1));
        layer.insert_prim(root, PrimSpec::def().with_type_name(xform));
        layer.insert_prim(
            static_leaf,
            PrimSpec::def()
                .with_type_name(mesh)
                .with_property(extent, PropertySpec::attribute().with_default(value(1.0))),
        );
        layer.insert_prim(
            animated,
            PrimSpec::def().with_type_name(mesh).with_property(
                extent,
                PropertySpec::attribute()
                    .with_default(Value::Blocked)
                    .with_time_samples(vec![(0.0, value(2.0))]),
            ),
        );
        store.insert_layer(layer);
        let options = StageOptions {
            schemas: Some(Arc::new(crate::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::new(&stage, &store);
        let mut cache = BoundsCache::new(Time::at(0.0), BoundsOptions::default());
        assert_eq!(cache.world_bound(&scene, root).unwrap().range.max, [2.0; 3]);
        assert_eq!(cache.stats.computed, 3);
        cache.set_time(Time::at(1.0));
        cache.world_bound(&scene, root).unwrap();
        assert_eq!(cache.stats.computed, 5, "static sibling is retained");
        cache.set_time(Time::Default);
        assert_eq!(
            cache.world_bound(&scene, root),
            Err(BoundsError::ExtentUnavailable(animated))
        );
        // A failed evaluation must not make a stale parent current.
        assert_eq!(
            cache.world_bound(&scene, root),
            Err(BoundsError::ExtentUnavailable(animated))
        );
        cache.set_time(Time::at(0.0));
        assert_eq!(cache.world_bound(&scene, root).unwrap().range.max, [2.0; 3]);
        cache.epoch = u64::MAX;
        cache.set_time(Time::at(1.0));
        assert!(cache.is_empty());
        assert_eq!(cache.world_bound(&scene, root).unwrap().range.max, [2.0; 3]);
    }
}

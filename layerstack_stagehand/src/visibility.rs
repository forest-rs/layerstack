// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Visibility and purpose for selected paths, independent of drawing.
//! A pass shares ancestors for one synchronized scene and time. Only
//! requested samples and their dependency edges survive between updates.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use hashbrown::HashMap;
use layerstack::{Changes, PathId, Time};
use layerstack_schemas::usd_geom::{Imageable, ImageablePurpose, VisibilityApi};
use layerstack_schemas::{PurposeInfo, PurposeInputs, Scene, Visibility, VisibilityInputs};

use crate::Purposes;
use crate::dependencies::Dependencies;

/// Composed visibility and purpose, before any viewport exclusions.
/// A hidden prim still has a purpose and can be inspected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibilitySample {
    /// First prim from the root whose ordinary visibility hides this path.
    pub invisible_at: Option<PathId>,
    /// Computed purpose and the source of an inherited opinion.
    pub purpose: PurposeInfo,
    // Closest authored opinions for ComputeEffectiveVisibility.
    guide: Option<Visibility>,
    proxy: Option<Visibility>,
    render: Option<Visibility>,
    ordinary_varies: bool,
    purpose_varies: bool,
}

impl VisibilitySample {
    /// Ordinary visibility as returned by `UsdGeomImageable::ComputeVisibility`.
    #[must_use]
    pub fn visibility(&self) -> Visibility {
        if self.invisible_at.is_some() {
            Visibility::Invisible
        } else {
            Visibility::Inherited
        }
    }

    /// Effective visibility for a particular purpose, including opinions
    /// authored through `VisibilityAPI`. Independent of purpose selection.
    #[must_use]
    pub fn effective(&self, purpose: &ImageablePurpose) -> Visibility {
        let opinion = match purpose {
            ImageablePurpose::Guide => self.guide,
            ImageablePurpose::Proxy => self.proxy,
            ImageablePurpose::Render => self.render,
            _ => None,
        };
        Visibility::effective(self.visibility(), purpose, opinion)
    }

    /// Whether ordinary visibility can change at another time. Purpose is
    /// uniform, so this is also the time dependency of [`Self::shown`].
    #[must_use]
    pub fn visibility_might_vary(&self) -> bool {
        self.ordinary_varies
    }

    /// Whether ordinary or purpose visibility may vary over time.
    #[must_use]
    pub fn might_vary(&self) -> bool {
        self.ordinary_varies || self.purpose_varies
    }

    /// The draw list's selection rule uses ordinary visibility followed by
    /// the computed purpose. Call [`Self::effective`] for `VisibilityAPI` policy.
    #[must_use]
    pub fn shown(&self, purposes: &Purposes) -> bool {
        self.invisible_at.is_none() && purposes.draws(&self.purpose.purpose)
    }
}

/// Memoize intermediate paths for one pass. Leaf results belong to the
/// consumer. Iterative traversal also handles deep namespaces.
#[derive(Default)]
pub(crate) struct VisibilityPass {
    parents: HashMap<PathId, VisibilitySample>,
    chain: Vec<PathId>,
    pub(crate) reads: usize,
}

impl VisibilityPass {
    pub(crate) fn sample(
        &mut self,
        scene: &Scene<'_>,
        path: PathId,
        time: Time,
    ) -> Option<VisibilitySample> {
        let paths = scene.store().paths();
        let mut at = paths.parent(path)?;
        while paths.parent(at).is_some() && !self.parents.contains_key(&at) {
            self.chain.push(at);
            at = paths.parent(at)?;
        }
        while let Some(next) = self.chain.pop() {
            let (sample, _) = inherit(scene, next, time, self.parents.get(&at));
            self.reads += 1;
            self.parents.insert(next, sample);
            at = next;
        }
        self.reads += 1;
        let (sample, imageable) = inherit(scene, path, time, self.parents.get(&at));
        imageable.then_some(sample)
    }
}

// OpenUSD UsdGeomImageable::ComputeVisibility, ComputeEffectiveVisibility
// and ComputePurposeInfo. The schema readers own fallback and API rules.
fn inherit(
    scene: &Scene<'_>,
    path: PathId,
    time: Time,
    parent: Option<&VisibilitySample>,
) -> (VisibilitySample, bool) {
    let local = VisibilityInputs::read(scene, path, time);
    let purpose = PurposeInfo::inherit(
        parent.map(|p| &p.purpose),
        &PurposeInputs::read(scene, path),
        path,
    );
    let invisible_at = parent.and_then(|p| p.invisible_at).or_else(|| {
        (Visibility::inherit(Visibility::Inherited, &local) == Visibility::Invisible)
            .then_some(path)
    });
    let prim = scene.stage().prim(path, scene.store());
    let varies = |name: &str| {
        prim.as_ref()
            .and_then(|p| p.attribute(name))
            .is_some_and(layerstack::Attribute::value_source_might_be_time_varying)
    };
    let ordinary_varies = parent.is_some_and(|p| p.ordinary_varies)
        || (local.imageable && varies(Imageable::VISIBILITY));
    let purpose_varies = parent.is_some_and(|p| p.purpose_varies)
        // A blocked sample can resolve to None at this time and still
        // supply an opinion at another time.
        || (local.imageable && scene.has_api(path, VisibilityApi::SCHEMA, None)
            && VisibilityInputs::PROPERTIES
                .iter()
                .any(|&name| name != Imageable::VISIBILITY && varies(name)));
    let sample = VisibilitySample {
        invisible_at,
        purpose,
        guide: local.purpose_visibility(&ImageablePurpose::Guide, parent.and_then(|p| p.guide)),
        proxy: local.purpose_visibility(&ImageablePurpose::Proxy, parent.and_then(|p| p.proxy)),
        render: local.purpose_visibility(&ImageablePurpose::Render, parent.and_then(|p| p.render)),
        ordinary_varies,
        purpose_varies,
    };
    (sample, local.imageable)
}

/// One update to a [`VisibilityIndex`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisibilityUpdate {
    /// Paths whose sample changed, appeared or disappeared, in path ID order.
    pub changed: Vec<PathId>,
    /// Namespace links and subscription edges visited while routing edits.
    pub dependency_visits: usize,
    /// Local visibility and purpose evaluations, including shared ancestors.
    pub reads: usize,
}

/// Retained visibility and purpose for an inspector, outliner or renderer.
/// Paths follow removal and recreation. Use scenes from the same store
/// and pass each change in order, or [`Self::refresh`] after a gap.
#[derive(Clone, Debug)]
pub struct VisibilityIndex {
    time: Time,
    samples: BTreeMap<PathId, Option<VisibilitySample>>,
    dependencies: Dependencies<PathId>,
    varying: BTreeSet<PathId>,
}

impl VisibilityIndex {
    /// Start with no subscriptions.
    #[must_use]
    pub fn new(time: Time) -> Self {
        Self {
            time,
            samples: BTreeMap::new(),
            dependencies: Dependencies::default(),
            varying: BTreeSet::new(),
        }
    }

    /// Subscribe once per path. Batch siblings together to share ancestor
    /// reads. Missing paths remain subscribed until [`Self::unwatch`].
    pub fn watch(
        &mut self,
        scene: &Scene<'_>,
        paths: impl IntoIterator<Item = PathId>,
    ) -> VisibilityUpdate {
        let mut added = BTreeSet::new();
        for path in paths {
            if !self.samples.contains_key(&path) && added.insert(path) {
                self.dependencies.insert(scene.store().paths(), path, path);
            }
        }
        self.update(scene, added, 0)
    }

    /// Remove a subscription and prune unused links.
    pub fn unwatch(&mut self, scene: &Scene<'_>, path: PathId) -> bool {
        if self.samples.remove(&path).is_none() {
            return false;
        }
        self.dependencies.remove(scene.store().paths(), path, path);
        self.varying.remove(&path);
        true
    }

    /// Latest result, absent for unwatched, missing and non-imageable paths.
    #[must_use]
    pub fn sample(&self, path: PathId) -> Option<&VisibilitySample> {
        self.samples.get(&path)?.as_ref()
    }

    /// Number of retained namespace and subscription links.
    #[must_use]
    pub fn dependency_edges(&self) -> usize {
        self.dependencies.len()
    }

    /// Read all subscriptions after a gap in the change stream.
    pub fn refresh(&mut self, scene: &Scene<'_>) -> VisibilityUpdate {
        self.update(scene, self.samples.keys().copied().collect(), 0)
    }

    /// Follow structural changes and authored visibility or purpose inputs.
    pub fn apply_changes(&mut self, scene: &Scene<'_>, changes: &Changes) -> VisibilityUpdate {
        let mut roots: BTreeSet<_> = changes.resynced.iter().copied().collect();
        for change in &changes.prim_fields {
            if matches!(
                change.field.name(scene.store().tokens()),
                "apiSchemas" | "typeName"
            ) {
                roots.insert(change.prim);
            }
        }
        for property in changes
            .changed_properties
            .iter()
            .map(|p| p.property)
            .chain(changes.resynced_properties.iter().copied())
        {
            let name = scene.store().tokens().resolve(property.property());
            if name == Imageable::PURPOSE || VisibilityInputs::PROPERTIES.contains(&name) {
                roots.insert(property.prim_path());
            }
        }
        let mut pending = BTreeSet::new();
        let mut visits = 0;
        for root in roots {
            visits += self.dependencies.visit(root, |path| {
                pending.insert(path);
            });
        }
        self.update(scene, pending, visits)
    }

    /// Read time-dependent subscriptions. Crossing between numeric and
    /// default time also revisits prims with a single authored sample.
    pub fn set_time(&mut self, scene: &Scene<'_>, time: Time) -> VisibilityUpdate {
        if self.time == time {
            return VisibilityUpdate::default();
        }
        // value_source_might_be_time_varying includes single samples and
        // changes between numeric and default time (AOUSD Core §12.3).
        self.time = time;
        self.update(scene, self.varying.clone(), 0)
    }

    fn update(
        &mut self,
        scene: &Scene<'_>,
        paths: BTreeSet<PathId>,
        dependency_visits: usize,
    ) -> VisibilityUpdate {
        let mut pass = VisibilityPass::default();
        let mut changed = Vec::new();
        for path in paths {
            let next = pass.sample(scene, path, self.time);
            if next.as_ref().is_some_and(VisibilitySample::might_vary) {
                self.varying.insert(path);
            } else {
                self.varying.remove(&path);
            }
            let previous = self.samples.entry(path).or_default();
            if *previous != next {
                changed.push(path);
                *previous = next;
            }
        }
        VisibilityUpdate {
            changed,
            dependency_visits,
            reads: pass.reads,
        }
    }
}

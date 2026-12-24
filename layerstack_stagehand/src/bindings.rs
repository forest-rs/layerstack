// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Path subscriptions to resolved bindings. Layerstack's schema cache
//! owns resolution, precedence, forwarding and collection membership.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use hashbrown::HashMap;
use layerstack::{Changes, PathId, PropertyField, TargetPath};
use layerstack_schemas::{BindingCache, BindingOptions, BoundMaterial, MaterialPurpose, Scene};

use crate::dependencies::Dependencies;

/// A batch of binding reads. A change of winning relationship or strength
/// is observable even if the material itself stayed the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BindingUpdate {
    /// Paths whose answer changed, appeared or disappeared, in path ID order.
    pub changed: Vec<PathId>,
    /// Paths evaluated, including unchanged results.
    pub evaluated: usize,
    /// Namespace and subscription links visited while routing edits.
    pub dependency_visits: usize,
    /// Readers conservatively revisited for indirect dependencies.
    pub indirect_reads: usize,
    /// Local binding inputs read across all evaluations.
    pub inputs_read: usize,
    /// Collection queries computed across all evaluations.
    pub queries_computed: usize,
}

/// A caller-owned view of material bindings for one material purpose.
/// Paths follow deletion and recreation. Feed every change in order,
/// or call [`Self::refresh`] after a gap. All scenes must use the same store.
///
/// Direct bindings track their ancestry and their winning target, even
/// while unresolved. A collection can depend on nested collections,
/// expressions and prim metadata. For these and forwarded relationships
/// the index conservatively revisits the indirect readers on structural,
/// relationship or collection edits. Shader values are separate inputs.
#[derive(Clone, Debug)]
pub struct BindingIndex {
    purpose: MaterialPurpose,
    options: BindingOptions,
    samples: BTreeMap<PathId, Option<BoundMaterial>>,
    readers: Dependencies<PathId>,
    targets: Dependencies<PathId>,
    indirect: BTreeSet<PathId>,
}

impl BindingIndex {
    /// Start with no subscriptions. Use [`MaterialPurpose::Preview`] and
    /// default options to match [`crate::DrawList`].
    #[must_use]
    pub fn new(purpose: MaterialPurpose, options: BindingOptions) -> Self {
        Self {
            purpose,
            options,
            samples: BTreeMap::new(),
            readers: Dependencies::default(),
            targets: Dependencies::default(),
            indirect: BTreeSet::new(),
        }
    }

    /// Subscribe to paths, sharing ancestor reads and collection queries.
    /// Repeated requests are idempotent.
    pub fn watch(
        &mut self,
        scene: &Scene<'_>,
        paths: impl IntoIterator<Item = PathId>,
    ) -> BindingUpdate {
        let paths = paths
            .into_iter()
            .filter(|p| !self.samples.contains_key(p))
            .collect();
        self.update(scene, paths, BindingUpdate::default())
    }

    /// The resolved material and winning binding. An unbound prim has an
    /// answer with no binding. An unresolved target still has a binding.
    /// Returns `None` for missing or unwatched prims.
    #[must_use]
    pub fn sample(&self, path: PathId) -> Option<&BoundMaterial> {
        self.samples.get(&path)?.as_ref()
    }

    /// Stop following a path and prune its unused dependency links.
    pub fn unwatch(&mut self, scene: &Scene<'_>, path: PathId) -> bool {
        let Some(old) = self.samples.remove(&path) else {
            return false;
        };
        let paths = scene.store().paths();
        self.readers.remove(paths, path, path);
        if let Some(target) = target(old.as_ref()) {
            self.targets.remove(paths, target, path);
        }
        self.indirect.remove(&path);
        true
    }

    /// Number of retained namespace and subscription links.
    #[must_use]
    pub fn dependency_edges(&self) -> usize {
        self.readers.len() + self.targets.len()
    }

    /// Reread all subscriptions after missing change records.
    pub fn refresh(&mut self, scene: &Scene<'_>) -> BindingUpdate {
        self.update(
            scene,
            self.samples.keys().copied().collect(),
            BindingUpdate::default(),
        )
    }

    /// Follow direct edits, binding target resyncs and indirect dependencies.
    pub fn apply_changes(&mut self, scene: &Scene<'_>, changes: &Changes) -> BindingUpdate {
        let mut work = BindingUpdate::default();
        let tokens = scene.store().tokens();
        let mut pending = BTreeSet::new();
        let mut roots: BTreeSet<_> = changes.resynced.iter().copied().collect();
        let mut indirect = !roots.is_empty()
            || !changes.changed_info_only.is_empty()
            || !changes.resynced_properties.is_empty();
        let mut target_changed = |root| {
            work.dependency_visits += self.targets.visit(root, |path| {
                pending.insert(path);
            });
        };
        for &root in &roots {
            target_changed(root);
        }
        for change in &changes.prim_fields {
            let name = change.field.name(tokens);
            if matches!(name, "apiSchemas" | "propertyOrder" | "typeName") {
                roots.insert(change.prim);
            }
            if name == "typeName" {
                target_changed(change.prim);
            }
        }
        for (property, targets) in changes
            .changed_properties
            .iter()
            .map(|p| (p.property, p.field == PropertyField::Targets))
            .chain(changes.resynced_properties.iter().map(|p| (*p, true)))
        {
            let name = tokens.resolve(property.property());
            if name == "material:binding" || name.starts_with("material:binding:") {
                roots.insert(property.prim_path());
            }
            indirect |= targets || name.starts_with("collection:");
        }
        for root in roots {
            work.dependency_visits += self.readers.visit(root, |path| {
                pending.insert(path);
            });
        }
        if indirect {
            work.indirect_reads = self.indirect.len();
            pending.extend(&self.indirect);
        }
        self.update(scene, pending, work)
    }

    fn update(
        &mut self,
        scene: &Scene<'_>,
        paths: BTreeSet<PathId>,
        mut work: BindingUpdate,
    ) -> BindingUpdate {
        if paths.is_empty() {
            return work;
        }
        let mut pass = BindingPass::default();
        work.evaluated = paths.len();
        for path in paths {
            let reading = pass.read(self, scene, path);
            if self.store(scene, path, reading) {
                work.changed.push(path);
            }
        }
        if let Some(cache) = pass.cache {
            work.inputs_read = cache.stats().inputs_read;
            work.queries_computed = cache.stats().queries_computed;
        }
        work
    }

    fn store(&mut self, scene: &Scene<'_>, path: PathId, reading: Reading) -> bool {
        let paths = scene.store().paths();
        if reading.indirect {
            self.indirect.insert(path);
        } else {
            self.indirect.remove(&path);
        }
        let old = self.samples.entry(path).or_insert_with(|| {
            self.readers.insert(paths, path, path);
            None
        });
        if *old == reading.result {
            return false;
        }
        let before = target(old.as_ref());
        let after = target(reading.result.as_ref());
        if before != after {
            if let Some(at) = before {
                self.targets.remove(paths, at, path);
            }
            if let Some(at) = after {
                self.targets.insert(paths, at, path);
            }
        }
        *old = reading.result;
        true
    }
}

fn target(result: Option<&BoundMaterial>) -> Option<PathId> {
    result?.binding.as_ref().map(|binding| binding.target)
}

struct Reading {
    result: Option<BoundMaterial>,
    indirect: bool,
}

#[derive(Default)]
pub(crate) struct BindingPass {
    pending: HashMap<PathId, Reading>,
    pub(crate) evaluated: usize,
    cache: Option<BindingCache>,
    indirect: HashMap<PathId, bool>,
}

impl BindingPass {
    // Discovery can reject an item. Share speculative reads for this
    // pass, but only subscribe once the item has a retained dependency.
    pub(crate) fn material(
        &mut self,
        index: &BindingIndex,
        scene: &Scene<'_>,
        path: PathId,
    ) -> Option<PathId> {
        if let Some(held) = index.samples.get(&path) {
            return held.as_ref()?.material;
        }
        if let Some(reading) = self.pending.get(&path) {
            return reading.result.as_ref()?.material;
        }
        let reading = self.read(index, scene, path);
        let material = reading.result.as_ref().and_then(|r| r.material);
        self.pending.insert(path, reading);
        self.evaluated += 1;
        material
    }

    pub(crate) fn retain(&mut self, index: &mut BindingIndex, scene: &Scene<'_>, path: PathId) {
        if let Some(reading) = self.pending.remove(&path) {
            index.store(scene, path, reading);
        }
    }

    fn read(&mut self, index: &BindingIndex, scene: &Scene<'_>, path: PathId) -> Reading {
        if scene.stage().prim(path, scene.store()).is_none() {
            return Reading {
                result: None,
                indirect: false,
            };
        }
        let cache = self
            .cache
            .get_or_insert_with(|| BindingCache::new(index.purpose.clone(), index.options));
        // UsdShadeMaterialBindingAPI::ComputeBoundMaterial. A losing
        // collection or an unresolved forwarding chain can win later.
        let result = cache.compute_bound_material(scene, path);
        let indirect = core::iter::successors(Some(path), |&at| scene.store().paths().parent(at))
            .any(|at| {
                *self
                    .indirect
                    .entry(at)
                    .or_insert_with(|| has_indirection(scene, at))
            });
        Reading {
            result: Some(result),
            indirect,
        }
    }
}

fn has_indirection(scene: &Scene<'_>, path: PathId) -> bool {
    let Some(prim) = scene.stage().prim(path, scene.store()) else {
        return false;
    };
    prim.relationship("material:binding")
        .into_iter()
        .chain(
            prim.authored_properties_in_namespace("material:binding")
                .into_iter()
                .filter_map(layerstack::Property::as_relationship),
        )
        .any(|rel| {
            rel.targets()
                .iter()
                .any(|target| matches!(target, TargetPath::Property(_)))
        })
}

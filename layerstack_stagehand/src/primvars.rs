// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Consumer-selected primvars over a borrowed scene. The index owns
//! subscriptions and sampled values. Composition and inheritance stay
//! with Layerstack and its schema views.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use layerstack::{Changes, PathId, PropertyPath, Time, TokenId, TypedArray};
use layerstack_schemas::primvar::{PrimvarError, PrimvarValues};
use layerstack_schemas::{PrimView, Scene};

use crate::dependencies::Dependencies;
use crate::{Interpolation, Primvar};

/// A composed primvar at a requested prim. An inherited value can have a
/// different source from the subscription path. Indices stay unexpanded.
#[derive(Clone, Debug)]
pub struct PrimvarSample {
    /// Where the resolved primvar lives.
    pub source: PropertyPath,
    /// Which mesh domain selects its elements.
    pub interpolation: Interpolation,
    /// The original values, validated indices and element size.
    pub values: PrimvarValues,
}

impl PrimvarSample {
    /// Borrow a typed array for [`crate::MeshSurface::sampler`]. For
    /// example, pass `TypedArray::as_float` for a scalar field. Returns
    /// `None` for scalars, non-native storage or a different element type.
    /// Other consumers can use [`Self::values`] directly.
    pub fn channel<'a, T>(
        &'a self,
        read: impl FnOnce(&'a TypedArray) -> Option<&'a [T]>,
    ) -> Option<Primvar<'a, T>> {
        let array = self.values.values().array_ref()?.typed()?;
        Some(Primvar {
            values: read(array)?,
            indices: self.values.indices().map(|v| v.as_slice()),
            element_size: u32::try_from(self.values.element_size()).ok()?,
            interpolation: self.interpolation,
        })
    }
}

/// A conservative invalidation list, sorted by requested property id.
/// A changed source can supply the same value. A newly missing or invalid
/// value is also an update, so callers can discard stale resources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrimvarUpdate {
    /// Individual reads to revisit, once per request including inherited ones.
    pub dirtied: Vec<PropertyPath>,
    /// Namespace and reader edges visited while routing changes.
    pub dependency_visits: usize,
}

type Reading = Result<Option<PrimvarSample>, PrimvarError>;

/// A retained view of selected fields, independent of the preview material.
///
/// Give each consumer its own index, or share one among readers of the
/// same fields at the same time. Paths follow the namespace, including
/// deletion and recreation. Use one store throughout. Pass every change
/// in order to [`Self::apply_changes`] or call [`Self::refresh`] after a gap.
/// No stage, callbacks or worker threads are retained.
#[derive(Clone, Debug)]
pub struct PrimvarIndex {
    time: Time,
    readings: BTreeMap<PropertyPath, Reading>,
    // Each name is its own subscription tree. A gain edit on the root
    // must not walk every mesh watching a different field.
    dependencies: BTreeMap<TokenId, Dependencies<PropertyPath>>,
    varying: BTreeSet<PropertyPath>,
}

impl PrimvarIndex {
    /// An empty view sampled at `time`.
    #[must_use]
    pub fn new(time: Time) -> Self {
        Self {
            time,
            readings: BTreeMap::new(),
            dependencies: BTreeMap::new(),
            varying: BTreeSet::new(),
        }
    }

    /// Subscribe to a base name such as `heat` or a full name such as
    /// `primvars:sim:heat`. The key is the requested property even when
    /// absent or inherited. Repeated subscriptions are idempotent.
    ///
    /// # Errors
    ///
    /// Returns [`PrimvarError::InvalidName`] for malformed names or the
    /// reserved indices suffix. Read errors are available via [`Self::sample`].
    pub fn watch(
        &mut self,
        scene: &Scene<'_>,
        prim: PathId,
        name: &str,
    ) -> Result<PropertyPath, PrimvarError> {
        let base = name.strip_prefix("primvars:").unwrap_or(name);
        if !base.split(':').all(layerstack::ident::is_identifier)
            || base.rsplit(':').next() == Some("indices")
        {
            return Err(PrimvarError::InvalidName(name.into()));
        }
        let token = scene
            .store()
            .tokens()
            .intern(alloc::format!("primvars:{base}"));
        let key = PropertyPath::new(prim, token);
        if !self.readings.contains_key(&key) {
            self.dependencies
                .entry(token)
                .or_default()
                .insert(scene.store().paths(), prim, key);
            self.read(scene, key);
        }
        Ok(key)
    }

    /// Stop following a requested property. Returns whether it was present.
    pub fn unwatch(&mut self, scene: &Scene<'_>, key: PropertyPath) -> bool {
        if self.readings.remove(&key).is_none() {
            return false;
        }
        if let Some(tree) = self.dependencies.get_mut(&key.property()) {
            tree.remove(scene.store().paths(), key.prim_path(), key);
            if tree.len() == 0 {
                self.dependencies.remove(&key.property());
            }
        }
        self.varying.remove(&key);
        true
    }

    /// Latest sample. Missing, blocked or unwatched fields return `None`.
    ///
    /// # Errors
    ///
    /// Reports invalid interpolation, indices or decoding at this sample.
    pub fn sample(&self, key: PropertyPath) -> Result<Option<&PrimvarSample>, PrimvarError> {
        match self.readings.get(&key) {
            None => Ok(None),
            Some(Ok(value)) => Ok(value.as_ref()),
            Some(Err(error)) => Err(error.clone()),
        }
    }

    /// Number of retained namespace links and subscriptions.
    #[must_use]
    pub fn dependency_edges(&self) -> usize {
        self.dependencies.values().map(Dependencies::len).sum()
    }

    /// Invalidate subscriptions below resynced prims or matching authored
    /// properties, including previously missing or shadowed ancestors.
    /// A value and its indices edited together produce one read.
    pub fn apply_changes(&mut self, scene: &Scene<'_>, changes: &Changes) -> PrimvarUpdate {
        let tokens = scene.store().tokens();
        let mut pending = BTreeSet::new();
        let mut visits = 0;
        for &root in &changes.resynced {
            for tree in self.dependencies.values() {
                visits += tree.visit(root, |key| {
                    pending.insert(key);
                });
            }
        }
        for property in changes
            .changed_properties
            .iter()
            .map(|p| p.property)
            .chain(changes.resynced_properties.iter().copied())
        {
            let name = tokens.resolve(property.property());
            if !name.starts_with("primvars:") {
                continue;
            }
            let Some(token) = tokens.lookup(name.strip_suffix(":indices").unwrap_or(name)) else {
                continue;
            };
            let Some(tree) = self.dependencies.get(&token) else {
                continue;
            };
            visits += tree.visit(property.prim_path(), |key| {
                // A nearer source still shadows this edit. Changes to that
                // source itself, including its removal, route separately.
                if let Ok(Some(sample)) = self.sample(key) {
                    let source = sample.source.prim_path();
                    if source != property.prim_path()
                        && crate::dependencies::under(scene, source, property.prim_path())
                    {
                        return;
                    }
                }
                pending.insert(key);
            });
        }
        self.update(scene, pending.into_iter().collect(), visits)
    }

    /// Reread every subscription from a synchronized scene.
    pub fn refresh(&mut self, scene: &Scene<'_>) -> PrimvarUpdate {
        self.update(scene, self.readings.keys().copied().collect(), 0)
    }

    /// Advance numeric time using the varying sources. Crossing between
    /// default and numeric time also changes single-sample fields.
    pub fn set_time(&mut self, scene: &Scene<'_>, time: Time) -> PrimvarUpdate {
        if self.time == time {
            return PrimvarUpdate::default();
        }
        let default_change = self.time == Time::Default || time == Time::Default;
        self.time = time;
        if default_change {
            return self.refresh(scene);
        }
        self.update(scene, self.varying.iter().copied().collect(), 0)
    }

    fn update(
        &mut self,
        scene: &Scene<'_>,
        dirtied: Vec<PropertyPath>,
        dependency_visits: usize,
    ) -> PrimvarUpdate {
        for &key in &dirtied {
            self.read(scene, key);
        }
        PrimvarUpdate {
            dirtied,
            dependency_visits,
        }
    }

    fn read(&mut self, scene: &Scene<'_>, key: PropertyPath) {
        // OpenUSD UsdGeomPrimvarsAPI::FindPrimvarWithInheritance and
        // UsdGeomPrimvar::ComputeFlattened. Keep the validated indirection
        // instead of materializing expanded arrays. AOUSD Core §12.
        let name = scene.store().tokens().resolve(key.property());
        let view = PrimView::new(*scene, key.prim_path());
        let field = view.find_primvar_with_inheritance(name);
        if field.is_some_and(|p| {
            let Some(prim) = scene.stage().prim(p.property().prim_path(), scene.store()) else {
                return false;
            };
            let varies = |name: &str| {
                prim.attribute(name)
                    .is_some_and(layerstack::Attribute::value_source_might_be_time_varying)
            };
            varies(name) || (p.is_indexed() && varies(&alloc::format!("{name}:indices")))
        }) {
            self.varying.insert(key);
        } else {
            self.varying.remove(&key);
        }
        let result = (|| {
            let Some(p) = field else {
                return Ok(None);
            };
            let Some(values) = p.validated_values(self.time)? else {
                return Ok(None);
            };
            let interpolation = Interpolation::from_token(p.interpolation())
                .ok_or_else(|| PrimvarError::InvalidInterpolation(p.interpolation().into()))?;
            Ok(Some(PrimvarSample {
                source: p.property(),
                interpolation,
                values,
            }))
        })();
        self.readings.insert(key, result);
    }
}

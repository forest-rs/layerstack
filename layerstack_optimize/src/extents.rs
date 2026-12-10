// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use core::fmt;
use layerstack::{LayerId, LayerStore, LiveStage, PathId, Time, Transaction};
use layerstack_schemas::{
    Scene, SchemaEdit,
    bounds::Extent,
    usd_geom::{BoundableEdit, Mesh, PointBased},
};

use crate::edit::{GuardedEdit, writable_target};

/// An authored local-space bounding box for one mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshExtent {
    /// The selected composed prim.
    pub prim: PathId,
    /// Minimum and maximum corners, in mesh coordinates.
    pub extent: Extent,
}

impl MeshExtent {
    /// Checks the composed extent. Pass the destination scene's prim ID
    /// when checking after a stage has been reopened.
    #[must_use]
    pub fn matches(&self, scene: &Scene<'_>, path: PathId) -> bool {
        Mesh::get(scene, path)
            .and_then(|mesh| mesh.extent())
            .is_some_and(|extent| extent.as_slice() == self.extent)
    }
}

/// Reason extent preparation or application was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ExtentIssue {
    /// No mesh was selected, or the prim is missing, inactive, unloaded or the wrong type.
    InvalidSelection,
    /// The target is absent, read-only or outside the local layer stack.
    InvalidTarget,
    /// An input or the existing extent may vary with time.
    Animated,
    /// The mesh has children whose bounds would be hidden by an authored extent.
    HasChildren,
    /// Points are missing, empty, nonfinite or could not be decoded.
    InvalidPoints,
    /// The composed prim cannot be edited at the selected destination.
    Authoring,
    /// The stage or store differs from the one used for preparation.
    Stale,
}

/// An extent operation failure with the affected prim when available.
#[derive(Clone, Debug)]
pub struct ExtentError {
    /// Machine-readable reason.
    pub issue: ExtentIssue,
    /// Prim associated with the failure, if any.
    pub prim: Option<PathId>,
    /// Human-readable detail.
    pub detail: String,
}

impl ExtentError {
    fn new(issue: ExtentIssue, prim: impl Into<Option<PathId>>, detail: impl Into<String>) -> Self {
        Self {
            issue,
            prim: prim.into(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for ExtentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl core::error::Error for ExtentError {}

/// A batch of extent edits and the values that will be authored.
#[derive(Debug)]
pub struct PreparedExtents {
    meshes: Vec<MeshExtent>,
    edit: GuardedEdit,
}

impl PreparedExtents {
    /// One result per distinct selected mesh, in selection order.
    #[must_use]
    pub fn meshes(&self) -> &[MeshExtent] {
        &self.meshes
    }

    /// Get the transaction for immediate application to this synchronized
    /// stage and store. Application also checks the source layer generations.
    ///
    /// # Errors
    ///
    /// Returns [`ExtentIssue::Stale`] if the stage, store or composition revision changed.
    pub fn transaction_for(
        &self,
        live: &LiveStage,
        store: &dyn LayerStore,
    ) -> Result<&Transaction, ExtentError> {
        self.edit.transaction_for(live, store).ok_or_else(|| {
            ExtentError::new(
                ExtentIssue::Stale,
                None,
                "the composed stage changed; prepare the extents again",
            )
        })
    }
}

/// Prepare default `extent` opinions for selected static leaf meshes.
///
/// Computes local-space bounds from composed `points`, replacing any old
/// extent. Works with polygonal and subdivision meshes. Refuses time-varying
/// points or extents, including numeric-only values. The edit targets a
/// writable local layer and can be applied through the usual stage edit path.
///
/// OpenUSD `UsdGeomPointBased::ComputeExtent` and
/// `UsdGeomBoundable::GetExtentAttr`. AOUSD Core §12.3 and §13.3.1.
///
/// # Errors
///
/// Returns the first invalid selection, geometry, edit target or authoring
/// failure. No transaction is returned for a partially prepared batch.
pub fn prepare_extents(
    live: &mut LiveStage,
    store: &mut dyn LayerStore,
    target: LayerId,
    paths: &[PathId],
) -> Result<PreparedExtents, ExtentError> {
    if paths.is_empty() {
        return Err(ExtentError::new(
            ExtentIssue::InvalidSelection,
            None,
            "select at least one mesh",
        ));
    }
    if live.stage().store_identity() != Some(&store.identity()) {
        return Err(ExtentError::new(
            ExtentIssue::Stale,
            None,
            "the stage was composed from a different store",
        ));
    }
    live.synchronize(store);
    let edit_target = writable_target(live, store, target).ok_or_else(|| {
        ExtentError::new(
            ExtentIssue::InvalidTarget,
            None,
            "the target must be a writable local stage layer",
        )
    })?;
    let stage = live.stage();
    let mut seen = BTreeSet::new();
    let scene = Scene::new(stage, store);
    let meshes: Vec<_> = paths
        .iter()
        .copied()
        .filter(|&path| seen.insert(path))
        .map(|path| compute(&scene, path))
        .collect::<Result<_, _>>()?;
    let mut edit = SchemaEdit::new(stage, store, edit_target)
        .map_err(|error| ExtentError::new(ExtentIssue::InvalidTarget, None, format!("{error}")))?;
    for result in &meshes {
        let authoring = |detail| ExtentError::new(ExtentIssue::Authoring, result.prim, detail);
        let mesh = BoundableEdit::new(&edit, result.prim)
            .map_err(|e| authoring(format!("{e}")))?
            .ok_or_else(|| authoring("the mesh has no editable boundable prim".into()))?;
        mesh.set_extent(&mut edit, &result.extent);
    }
    let transaction = edit.finish();
    Ok(PreparedExtents {
        meshes,
        edit: GuardedEdit::new(live, store, target, transaction),
    })
}

fn compute(scene: &Scene<'_>, path: PathId) -> Result<MeshExtent, ExtentError> {
    let selection = || {
        ExtentError::new(
            ExtentIssue::InvalidSelection,
            path,
            "select an active, loaded mesh",
        )
    };
    let prim = scene
        .stage()
        .prim(path, scene.store())
        .filter(|prim| {
            prim.is_active() && prim.is_loaded() && prim.is_defined() && !prim.is_abstract()
        })
        .ok_or_else(selection)?;
    let mesh = Mesh::get(scene, path).ok_or_else(selection)?;
    // UsdGeomBoundable expects an authored extent to include child bounds
    // because a bounds cache can prune the children.
    if !prim.child_paths().is_empty() {
        return Err(ExtentError::new(
            ExtentIssue::HasChildren,
            path,
            "an authored extent on this mesh would also need to cover its children",
        ));
    }
    for name in ["points", "extent"] {
        if prim
            .attribute(name)
            .is_some_and(|attr| attr.value_source_might_be_time_varying())
        {
            return Err(ExtentError::new(
                ExtentIssue::Animated,
                path,
                format!("{name} has a time-varying value source"),
            ));
        }
    }
    let points = mesh
        .try_points(Time::Default)
        .map_err(|e| ExtentError::new(ExtentIssue::InvalidPoints, path, format!("points: {e}")))?
        .unwrap_or_default();
    if points.is_empty() || points.iter().flatten().any(|v| !v.is_finite()) {
        return Err(ExtentError::new(
            ExtentIssue::InvalidPoints,
            path,
            "expected a nonempty points array with finite coordinates",
        ));
    }
    Ok(MeshExtent {
        prim: path,
        extent: PointBased::compute_extent(&points),
    })
}

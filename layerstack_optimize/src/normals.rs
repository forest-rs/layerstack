// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::{collections::BTreeSet, string::String, sync::Arc, vec::Vec};
use core::fmt;
use layerstack::{
    ChangeCursor, EditTarget, LayerId, LayerStore, LiveStage, PathId, PropertyType, StoreIdentity,
    Time, Transaction, TypedArray, Value,
};
use layerstack_schemas::primvar::Primvar;
use layerstack_schemas::{PrimEdit, Scene, SchemaEdit, usd_geom::Mesh};

mod geometry;

/// How incident faces contribute to a smoothed corner normal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NormalWeighting {
    /// Weight by the angle of each incident face at the corner.
    Angle,
    /// Weight by each incident face's area.
    Area,
    /// Weight by the product of angle and area.
    #[default]
    AngleArea,
}

/// Controls normal generation for every selected mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalOptions {
    /// Dihedral angle in degrees, from 0 through 180. Edges above this
    /// threshold are hard, as are boundaries, positive creases, and edges
    /// touching points with positive corner sharpness.
    pub sharp_angle_degrees: f32,
    /// The weight each incident face contributes to a smooth corner.
    pub weighting: NormalWeighting,
}

impl Default for NormalOptions {
    fn default() -> Self {
        Self {
            sharp_angle_degrees: 60.0,
            weighting: NormalWeighting::default(),
        }
    }
}

/// Per-mesh elapsed times in nanoseconds, measured by the caller's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NormalTimings {
    /// Resolve, decode and validate the composed mesh inputs.
    pub read_ns: u64,
    /// Convert the polygon buffers to the geometry kernel's representation.
    pub build_ns: u64,
    /// Generate normals and restore USD corner order.
    pub generate_ns: u64,
}

/// Evidence for one mesh, in authored face-vertex order.
#[derive(Clone, Debug)]
pub struct MeshNormals {
    /// Stage-space prim path, in the store used to prepare the edit.
    pub prim: PathId,
    /// Number of points in the input.
    pub points: usize,
    /// Number of polygon faces in the input, including holes.
    pub faces: usize,
    /// One object-space normal per face vertex, including hole corners.
    pub normals: Arc<Vec<[f32; 3]>>,
    /// Phase timings when a clock was supplied.
    pub timings: Option<NormalTimings>,
}

impl MeshNormals {
    /// Check the composed, unindexed face-varying normal values against this
    /// result. Use the destination scene's path ID after reopening a stage.
    #[must_use]
    pub fn matches(&self, scene: &Scene<'_>, path: PathId) -> bool {
        let Some(primvar) = Primvar::new(scene, path, "normals") else {
            return false;
        };
        primvar.interpolation() == "faceVarying"
            && primvar.element_size() == 1
            && !primvar.is_indexed()
            && scene
                .stage()
                .view(scene.store())
                .attribute(primvar.property())
                .is_some_and(|attribute| {
                    let values = attribute.try_read(Time::Default, |value| {
                        layerstack_schemas::value::read_float3_array_shared(
                            value,
                            scene.store().tokens(),
                        )
                    });
                    matches!(values, Ok(Some(result)) if result.value == self.normals)
                })
    }
}

/// Reason an operation could not be prepared or its transaction is stale.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum NormalIssue {
    /// The threshold is invalid or no mesh was selected.
    InvalidOptions,
    /// The target is absent, read-only or outside the local layer stack.
    InvalidTarget,
    /// The selection is absent, inactive, unloaded or not a mesh.
    InvalidSelection,
    /// The inputs have time samples, a spline or a possible clip source.
    Animated,
    /// The mesh is a subdivision surface or an instance proxy.
    UnsupportedMesh,
    /// Topology or sharpness arrays are invalid, or points are nonfinite.
    InvalidGeometry,
    /// The kernel could not build the mesh or generate all corner normals.
    Kernel,
    /// The normal opinions cannot be authored at the selected destination.
    Authoring,
    /// The stage or store differs from the one used for preparation.
    Stale,
}

/// A normal-operation failure with a stable reason and contextual detail.
#[derive(Clone, Debug)]
pub struct NormalError {
    /// Machine-readable reason.
    pub issue: NormalIssue,
    /// Mesh that failed, if the failure concerns a specific selection.
    pub prim: Option<PathId>,
    /// Human-readable detail, including the input property when available.
    pub detail: String,
}

impl NormalError {
    fn new(issue: NormalIssue, prim: impl Into<Option<PathId>>, detail: impl Into<String>) -> Self {
        Self {
            issue,
            prim: prim.into(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for NormalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl core::error::Error for NormalError {}

/// A batch of normal edits with the generated arrays and source guards.
#[derive(Debug)]
pub struct PreparedNormals {
    target: LayerId,
    options: NormalOptions,
    meshes: Vec<MeshNormals>,
    transaction: Transaction,
    cursor: ChangeCursor,
    store: StoreIdentity,
}

impl PreparedNormals {
    /// Layer where the transaction authors normal opinions.
    #[must_use]
    pub fn target(&self) -> LayerId {
        self.target
    }

    /// Parameters used to generate the normals.
    #[must_use]
    pub fn options(&self) -> NormalOptions {
        self.options
    }

    /// One result per distinct selected mesh, in selection order.
    #[must_use]
    pub fn meshes(&self) -> &[MeshNormals] {
        &self.meshes
    }

    /// Get the guarded transaction for immediate application to the same
    /// synchronized stage and store. Apply through the host's usual stage or
    /// document edit path. Reprepare if the stage has changed.
    ///
    /// # Errors
    ///
    /// Returns [`NormalIssue::Stale`] if the stage or store differs, or if the
    /// stage published a newer composition revision. The transaction also
    /// checks source layer generations when applied.
    pub fn transaction_for(
        &self,
        live: &LiveStage,
        store: &dyn LayerStore,
    ) -> Result<&Transaction, NormalError> {
        if store.identity() != self.store
            || live.revision() != self.cursor.revision()
            || live.changes_since(&mut self.cursor.clone()).is_err()
        {
            return Err(NormalError::new(
                NormalIssue::Stale,
                None,
                "the composed stage changed; prepare the normals again",
            ));
        }
        Ok(&self.transaction)
    }
}

/// Generate normals for selected static polygonal meshes on a composed stage.
///
/// Writes an unindexed `primvars:normals` of interpolation `faceVarying`
/// and element size one. `primvars:normals` takes precedence over the
/// built-in `normals` attribute on a polygonal `UsdGeomMesh`. Each returned
/// value is in the order of `faceVertexIndices`. Spec: AOUSD Core §7.6.4
/// (attribute metadata), §12.3 (value resolution). OpenUSD: `UsdGeomMesh`,
/// `UsdGeomPrimvar`.
///
/// Synchronizes the stage first. The optional monotonic nanosecond clock
/// measures the reported phases. Preparing interns edit names and enables
/// the stage's bounded change history but does not author layer opinions.
///
/// # Errors
///
/// If any selected mesh cannot be prepared, returns its failure without a
/// transaction. Only local layer edit targets, including the session, are
/// accepted. Unsupported or time-varying inputs are refused.
pub fn prepare_normals(
    live: &mut LiveStage,
    store: &mut dyn LayerStore,
    target: LayerId,
    paths: &[PathId],
    options: NormalOptions,
    clock: Option<&dyn Fn() -> u64>,
) -> Result<PreparedNormals, NormalError> {
    if paths.is_empty() || !(0.0..=180.0).contains(&options.sharp_angle_degrees) {
        return Err(NormalError::new(
            NormalIssue::InvalidOptions,
            None,
            "select at least one mesh and use a sharp angle between 0 and 180 degrees",
        ));
    }
    if live.stage().store_identity() != Some(&store.identity()) {
        return Err(NormalError::new(
            NormalIssue::Stale,
            None,
            "the stage was composed from a different store",
        ));
    }
    live.synchronize(store);
    let stage = live.stage();
    let edit_target = EditTarget::for_local_layer(stage, store, target)
        .filter(|_| store.layer(target).is_some() && store.layer_read_only(target).is_none())
        .ok_or_else(|| {
            NormalError::new(
                NormalIssue::InvalidTarget,
                None,
                "the target must be a writable local stage layer",
            )
        })?;

    let mut seen = BTreeSet::new();
    let scene = Scene::new(stage, store);
    let meshes: Vec<_> = paths
        .iter()
        .copied()
        .filter(|&path| seen.insert(path))
        .map(|path| geometry::generate(&scene, path, options, clock))
        .collect::<Result<_, _>>()?;

    let types: Vec<_> = meshes
        .iter()
        .map(|result| {
            stage
                .prim(result.prim, store)
                .and_then(|prim| prim.property("primvars:normals"))
                .and_then(|property| property.declaration())
                .and_then(|declaration| declaration.type_name)
                .unwrap_or_else(|| PropertyType::parse("normal3f[]").expect("registered USD type"))
        })
        .collect();
    let mut edit = SchemaEdit::new(stage, store, edit_target);
    for (result, ty) in meshes.iter().zip(types) {
        let authoring = |detail| NormalError::new(NormalIssue::Authoring, result.prim, detail);
        let prim = PrimEdit::new(&edit, result.prim)
            .map_err(|e| authoring(alloc::format!("{e}")))?
            .ok_or_else(|| authoring("the mesh has no editable prim".into()))?;
        if !matches!(ty.type_name(), "normal3f[]" | "vector3f[]" | "float3[]") {
            return Err(authoring(
                "primvars:normals must be a three-component float array".into(),
            ));
        }
        prim.create_nonindexed_primvar(
            &mut edit,
            "normals",
            ty,
            Value::TypedArray(TypedArray::Vec3f(result.normals.clone())),
            "faceVarying",
            1,
        )
        .map_err(|e| authoring(alloc::format!("{e}")))?;
    }
    let mut transaction = edit.finish();
    // Guard both referenced inputs and the local opinions that compose above
    // them. Synchronization catches composition changes such as load rules.
    let mut sources = stage.used_layers(true);
    sources.insert(target);
    for layer in sources {
        if let Some(source) = store.layer(layer) {
            transaction.expect_generation(layer, source.generation());
        }
    }
    Ok(PreparedNormals {
        target,
        options,
        meshes,
        transaction,
        cursor: live.change_cursor(),
        store: store.identity(),
    })
}

#[cfg(test)]
mod tests;

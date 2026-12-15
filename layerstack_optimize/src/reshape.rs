// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::{format, string::String, vec, vec::Vec};
use core::fmt;
use exedra_mesh::weld_positions;
use layerstack::{
    EditTarget, LayerId, LayerStore, LiveStage, PathId, PrimSpec, PropertyPath, SpecPath,
    Transaction, Value,
};
use layerstack_schemas::{Scene, usd_geom::PointBased};

use crate::{
    edit::{GuardedEdit, writable_target},
    polygon::{Polygon, ReadError},
};

mod attributes;
mod split;
use attributes::Attribute;
pub use split::prepare_split_components;

/// Why a mesh topology edit could not be prepared or applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum MeshEditIssue {
    /// Tolerance must be finite and nonnegative.
    InvalidTolerance,
    /// The selected prim is absent, inactive, unloaded or not a mesh.
    InvalidSelection,
    /// The destination layer is unavailable or read-only.
    InvalidTarget,
    /// A requested sibling name is invalid, repeated or already occupied.
    InvalidDestination {
        /// Component index, starting with one for the first new sibling.
        component: usize,
    },
    /// The source cannot be rewritten without changing unsupported opinions.
    UnsupportedMesh,
    /// A required input may vary over time.
    Animated,
    /// Invalid points, face loops or attribute data.
    InvalidGeometry,
    /// Two corners of the same face would refer to the same point.
    CollapsedFace {
        /// Zero-based face index in the source.
        face: usize,
    },
    /// The remapped attribute or its metadata could not be authored.
    Authoring,
    /// The stage or store changed since preparation.
    Stale,
}

/// An edit failure identifies the selected source and the failing input.
#[derive(Clone, Debug)]
pub struct MeshEditError {
    /// Source mesh in the supplied store.
    pub prim: PathId,
    /// Machine-readable reason for rejecting the edit.
    pub issue: MeshEditIssue,
    /// Context such as the offending attribute and expected cardinality.
    pub detail: String,
}

impl MeshEditError {
    fn new(prim: PathId, issue: MeshEditIssue, detail: impl Into<String>) -> Self {
        Self {
            prim,
            issue,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for MeshEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

impl core::error::Error for MeshEditError {}

/// Counts after applying a prepared edit, including unchanged geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshOutput {
    /// Stage path of the resulting mesh.
    pub prim: PathId,
    /// Number of control points.
    pub points: usize,
    /// Number of polygons.
    pub faces: usize,
}

/// Inspect the results before applying the transaction to the synchronized stage.
#[derive(Debug)]
pub struct PreparedMeshEdit {
    target: LayerId,
    source: MeshOutput,
    outputs: Vec<MeshOutput>,
    partition: Option<exedra_mesh::FacePartition>,
    edit: GuardedEdit,
}

impl PreparedMeshEdit {
    /// Writable layer containing the source and all outputs.
    #[must_use]
    pub fn target(&self) -> LayerId {
        self.target
    }

    /// Path and counts before editing.
    #[must_use]
    pub fn source(&self) -> MeshOutput {
        self.source
    }

    /// Resulting mesh counts in component order. The first retains the source path.
    #[must_use]
    pub fn outputs(&self) -> &[MeshOutput] {
        &self.outputs
    }

    /// Original face offsets for each output of a split, in [`Self::outputs`]
    /// order. Returns `None` for a weld, which retains the original order.
    pub fn source_faces(&self) -> Option<impl ExactSizeIterator<Item = &[usize]>> {
        self.partition
            .as_ref()
            .map(exedra_mesh::FacePartition::components)
    }

    /// Get the transaction for immediate application. An empty transaction means
    /// that the mesh already satisfied the request.
    ///
    /// # Errors
    ///
    /// Returns [`MeshEditIssue::Stale`] for a different store or stage revision.
    /// The transaction checks source layer generations when applied.
    pub fn transaction_for(
        &self,
        live: &LiveStage,
        store: &dyn LayerStore,
    ) -> Result<&Transaction, MeshEditError> {
        self.edit.transaction_for(live, store).ok_or_else(|| {
            MeshEditError::new(
                self.source.prim,
                MeshEditIssue::Stale,
                "prepare the edit again on the current stage",
            )
        })
    }
}

struct Input<'a> {
    source: MeshOutput,
    polygon: Polygon,
    target: EditTarget,
    store: &'a mut dyn LayerStore,
    extent: bool,
    attributes: Vec<Attribute>,
}

impl<'a> Input<'a> {
    fn read(
        live: &mut LiveStage,
        store: &'a mut dyn LayerStore,
        layer: LayerId,
        path: PathId,
    ) -> Result<Self, MeshEditError> {
        use MeshEditIssue as Issue;
        if live.stage().store_identity() != Some(&store.identity()) {
            return Err(MeshEditError::new(
                path,
                Issue::Stale,
                "the stage belongs to another store",
            ));
        }
        live.synchronize(store);
        let target = writable_target(live, store, layer).ok_or_else(|| {
            MeshEditError::new(path, Issue::InvalidTarget, "select a writable local layer")
        })?;
        let scene = Scene::new(live.stage(), store);
        let (_, polygon) = Polygon::read(&scene, path, &[]).map_err(|err| match err {
            ReadError::Selection(s) => MeshEditError::new(path, Issue::InvalidSelection, s),
            ReadError::Unsupported(s) => MeshEditError::new(path, Issue::UnsupportedMesh, s),
            ReadError::Animated(s) => MeshEditError::new(path, Issue::Animated, s),
            ReadError::Invalid(s) => MeshEditError::new(path, Issue::InvalidGeometry, s),
        })?;
        let prim = scene.stage().prim(path, store).expect("validated mesh");
        let unsupported = |s| MeshEditError::new(path, Issue::UnsupportedMesh, s);
        // Copying a single Sdf spec must carry all authored mesh opinions.
        // AOUSD Core §7.6.2 (prim specs), §10.4 (composition strength).
        let local = matches!(prim.sources(), [source]
            if source.key.layer == layer && source.key.spec_path == SpecPath::from_prim_path(path));
        let spec = store
            .layer(layer)
            .and_then(|layer| layer.prim(path))
            .filter(|spec| {
                local
                    && prim.is_defined()
                    && !prim.is_abstract()
                    && !prim.is_instance()
                    && prim.child_paths().is_empty()
                    && simple_leaf(spec)
            })
            .ok_or_else(|| {
                unsupported("select a leaf mesh defined by one plain spec in the target layer")
            })?;
        if !polygon.topology.hole_indices.is_empty() {
            return Err(unsupported(
                "holeIndices requires hole-aware topology editing",
            ));
        }
        if let Some(face) = polygon
            .topology
            .face_vertex_counts
            .iter()
            .position(|&n| n < 3)
        {
            return Err(MeshEditError::new(
                path,
                Issue::InvalidGeometry,
                format!("faceVertexCounts[{face}] is below three"),
            ));
        }
        let source = MeshOutput {
            prim: path,
            points: polygon.points.len(),
            faces: polygon.topology.face_vertex_counts.len(),
        };
        let attributes = attributes::read(
            &scene,
            spec,
            source,
            polygon.topology.face_vertex_indices.len(),
        )?;
        let extent = prim
            .attribute("extent")
            .is_some_and(|a| a.authored_value(layerstack::Time::Default).is_some());
        Ok(Self {
            source,
            polygon,
            target,
            store,
            extent,
            attributes,
        })
    }

    fn write_geometry(
        &self,
        tx: &mut Transaction,
        path: PathId,
        points: Vec<[f32; 3]>,
        indices: Vec<i32>,
        counts: Option<Vec<i32>>,
    ) -> MeshOutput {
        let property = |name| {
            self.target
                .property(PropertyPath::new(path, self.store.tokens().intern(name)))
        };
        let output = MeshOutput {
            prim: path,
            points: points.len(),
            faces: counts.as_ref().map_or(self.source.faces, Vec::len),
        };
        if self.extent {
            tx.set_default(
                property("extent"),
                Value::from(PointBased::compute_extent(&points).to_vec()),
            );
        }
        tx.set_default(property("points"), Value::from(points));
        tx.set_default(property("faceVertexIndices"), Value::from(indices));
        if let Some(counts) = counts {
            tx.set_default(property("faceVertexCounts"), Value::from(counts));
        }
        output
    }
}

impl Polygon {
    fn weld(
        &self,
        path: PathId,
        tolerance: f32,
    ) -> Result<exedra_mesh::WeldedPositions<'_>, MeshEditError> {
        weld_positions(&self.points, tolerance).map_err(|e| {
            let issue = if matches!(e, exedra_mesh::WeldError::InvalidTolerance) {
                MeshEditIssue::InvalidTolerance
            } else {
                MeshEditIssue::InvalidGeometry
            };
            MeshEditError::new(path, issue, format!("{e}"))
        })
    }
}

fn simple_leaf(spec: &PrimSpec) -> bool {
    spec.authored_children.is_empty()
        && !spec.references.is_authored()
        && !spec.payloads.is_authored()
        && spec.rare().is_none_or(|r| {
            !r.inherits.is_authored()
                && !r.specializes.is_authored()
                && r.variant_sets.is_empty()
                && !r.variant_set_names.is_authored()
        })
}

/// Weld control points of one static polygonal mesh in its writable layer.
///
/// The inclusive Euclidean tolerance is in object-space units. Zero compares
/// coordinates exactly. Each point joins the first representative in range,
/// including unused points. Face order and winding stay unchanged. Point
/// attributes stay compact when merged rows agree. Conflicting rows become
/// face-varying so UV seams and hard normals survive.
/// Built-in normals keep the `normals` attribute. Indexed primvars retain their
/// original value table. Existing extents are recomputed. An unchanged mesh
/// yields an empty edit.
///
/// ```
/// # use layerstack::{LiveStage, LayerStore, LayerId, PathId};
/// # use layerstack_optimize::prepare_weld;
/// # fn weld(live: &mut LiveStage, store: &mut dyn LayerStore, layer: LayerId,
/// #         mesh: PathId) -> Result<(), Box<dyn std::error::Error>> {
/// let weld = prepare_weld(live, store, layer, mesh, 0.0)?;
/// let removed = weld.source().points - weld.outputs()[0].points;
/// if removed > 0 {
///     let transaction = weld.transaction_for(live, store)?;
///     live.apply(store, transaction)?;
/// }
/// # Ok(())
/// # }
/// ```
///
/// Preparation synchronizes the stage and interns names without editing specs.
/// Apply the returned transaction only to that same stage and store.
///
/// # Errors
///
/// Requires one local leaf spec, subdivision scheme `none`, finite geometry
/// and valid static attributes. Rejects holes, creases, subsets, motion data,
/// unsupported attributes and repeated points within a resulting face.
pub fn prepare_weld(
    live: &mut LiveStage,
    store: &mut dyn LayerStore,
    target: LayerId,
    path: PathId,
    tolerance: f32,
) -> Result<PreparedMeshEdit, MeshEditError> {
    let input = Input::read(live, store, target, path)?;
    let source = input.source;
    let mut tx = Transaction::new();
    let welded = input.polygon.weld(path, tolerance)?;
    let output = if welded.representatives().len() == source.points {
        source
    } else {
        let corners = &input.polygon.topology.face_vertex_indices;
        let mut indices = Vec::with_capacity(corners.len());
        let mut seen = vec![usize::MAX; welded.representatives().len()];
        for (face, vertices) in input.polygon.faces().enumerate() {
            for &vertex in vertices {
                let index = welded.remap()[vertex as usize] as usize;
                if seen[index] == face {
                    return Err(MeshEditError::new(
                        path,
                        MeshEditIssue::CollapsedFace { face },
                        format!("welding repeats a point in face {face}"),
                    ));
                }
                seen[index] = face;
                // Representatives are assigned in source order, hence index <= vertex.
                indices.push(i32::try_from(index).expect("representative fits source index"));
            }
        }
        let output =
            input.write_geometry(&mut tx, path, welded.positions().collect(), indices, None);
        let mut edit = layerstack_schemas::SchemaEdit::new(live.stage(), input.store, input.target)
            .map_err(|e| MeshEditError::new(path, MeshEditIssue::Authoring, format!("{e}")))?;
        for attr in &input.attributes {
            attr.weld(&mut edit, &mut tx, path, corners, &welded)?;
        }
        tx.append(edit.finish());
        output
    };
    Ok(PreparedMeshEdit {
        target,
        source,
        outputs: vec![output],
        partition: None,
        edit: GuardedEdit::new(live, store, target, tx),
    })
}

#[cfg(test)]
mod tests;

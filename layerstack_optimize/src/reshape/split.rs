// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use alloc::collections::BTreeSet;
use exedra_mesh::{PartitionIndices, partition_faces};

/// Separate edge-connected components of a static polygon mesh into siblings.
///
/// `None` matches shared point indices. `Some(radius)` uses [`prepare_weld`]'s
/// distance rule **only for connectivity**. Source positions and seams stay
/// distinct. All faces incident to an undirected edge connect, including
/// non-manifold edges. Sharing just a point does not connect faces. A face
/// with fewer than three distinct labels is isolated.
///
/// Components are ordered by first source face. The first keeps the original
/// path. `sibling_name` supplies a fresh prim name for each remaining component
/// starting at index 1. A single component yields an empty transaction.
/// On a split, each output contains only its referenced points, in first-use
/// order. See [`PreparedMeshEdit::source_faces`] for face provenance.
///
/// Siblings are appended in component order. The host is responsible for
/// any application-specific sibling ordering, names and incoming references.
/// Each sibling copies the source spec, including its local transform,
/// material bindings and metadata. External references and relationships
/// targeting the original mesh still target just the first component.
/// Preparation interns paths but leaves layer opinions unchanged.
///
/// ```
/// # use layerstack::{LiveStage, LayerStore, LayerId, PathId};
/// # use layerstack_optimize::{prepare_split_components};
/// # fn split(live: &mut LiveStage, store: &mut dyn LayerStore, layer: LayerId,
/// #          mesh: PathId) -> Result<(), Box<dyn std::error::Error>> {
/// let split = prepare_split_components(live, store, layer, mesh, Some(0.0),
///     |i| format!("Panel_{i}"))?;
/// for (output, faces) in split.outputs().iter().zip(split.source_faces().unwrap()) {
///     assert_eq!(output.faces, faces.len());
/// }
/// let transaction = split.transaction_for(live, store)?;
/// if !transaction.is_empty() {
///     live.apply(store, transaction)?;
/// }
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// Uses the same input restrictions as [`prepare_weld`]. Invalid or occupied
/// sibling names reject the entire operation.
pub fn prepare_split_components(
    live: &mut LiveStage,
    store: &mut dyn LayerStore,
    target: LayerId,
    path: PathId,
    tolerance: Option<f32>,
    mut sibling_name: impl FnMut(usize) -> String,
) -> Result<PreparedMeshEdit, MeshEditError> {
    let input = Input::read(live, store, target, path)?;
    let source = input.source;
    let welded = tolerance
        .map(|radius| input.polygon.weld(path, radius))
        .transpose()?;
    let indices = match &welded {
        None => PartitionIndices::Original(source.points),
        Some(weld) => PartitionIndices::Remapped(weld.remap()),
    };
    let partition = partition_faces(input.polygon.faces(), indices)
        .map_err(|e| MeshEditError::new(path, MeshEditIssue::InvalidGeometry, format!("{e}")))?;
    drop(welded);
    let count = partition.components().len();
    let mut tx = Transaction::new();
    let mut outputs = Vec::with_capacity(count);
    outputs.push(source);
    if count > 1 {
        // Copy every sibling from the intact original before changing its geometry.
        // AOUSD Core §7 (specs), §8 (paths). OpenUSD SdfCopySpec.
        let paths = input.store.paths();
        let parent = paths.parent(path).expect("a mesh has a parent");
        let mut seen = BTreeSet::new();
        for component in 1..count {
            let name = sibling_name(component);
            let invalid = || {
                MeshEditError::new(
                    path,
                    MeshEditIssue::InvalidDestination { component },
                    format!(
                        "expected an unused sibling name for component {component}, got {name:?}"
                    ),
                )
            };
            if !layerstack::ident::is_identifier(&name) {
                return Err(invalid());
            }
            let sibling = paths.intern_child(parent, input.store.tokens().intern(&name));
            let stage = live.stage();
            if !seen.insert(sibling)
                || stage.prim(sibling, input.store).is_some()
                || stage.layer_stack().iter().any(|&layer| {
                    input
                        .store
                        .layer(layer)
                        .is_some_and(|l| l.prim_specs(sibling).next().is_some())
                })
            {
                return Err(invalid());
            }
            tx.copy_spec(input.target.prim(path), input.target.prim(sibling));
            outputs.push(MeshOutput {
                prim: sibling,
                ..source
            });
        }
        write_components(
            &input,
            &mut tx,
            outputs.iter_mut().zip(partition.components()),
        );
    }
    Ok(PreparedMeshEdit {
        target,
        source,
        outputs,
        partition: Some(partition),
        edit: GuardedEdit::new(live, store, target, tx),
    })
}

fn write_components<'a>(
    input: &Input<'_>,
    tx: &mut Transaction,
    components: impl Iterator<Item = (&'a mut MeshOutput, &'a [usize])>,
) {
    let topology = &input.polygon.topology;
    let mut offsets = Vec::with_capacity(input.source.faces + 1);
    offsets.push(0);
    for &count in topology.face_vertex_counts.iter() {
        offsets.push(offsets.last().unwrap() + count as usize);
    }

    // Clear only touched entries between components. A point shared by
    // disconnected fans appears once in each output that uses it.
    let mut local = vec![-1; input.source.points];
    let mut rows = Vec::new();
    for (output, faces) in components {
        let path = output.prim;
        let counts: Vec<_> = faces
            .iter()
            .map(|&face| topology.face_vertex_counts[face])
            .collect();
        let mut indices = Vec::with_capacity(counts.iter().map(|&n| n as usize).sum());
        for &face in faces {
            for &vertex in &topology.face_vertex_indices[offsets[face]..offsets[face + 1]] {
                let row = vertex as usize;
                if local[row] < 0 {
                    // Distinct nonnegative i32 source indices bound the local index.
                    local[row] = i32::try_from(rows.len()).expect("local point fits source range");
                    rows.push(row);
                }
                indices.push(local[row]);
            }
        }
        for attr in &input.attributes {
            attr.split(input, tx, path, &rows, faces, &offsets);
        }
        let points = rows
            .drain(..)
            .map(|row| {
                local[row] = -1;
                input.polygon.points[row]
            })
            .collect();
        *output = input.write_geometry(tx, path, points, indices, Some(counts));
    }
}

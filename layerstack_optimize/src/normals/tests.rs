// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use layerstack::{EditTarget, InMemoryStore, Layer, StageOptions};
use layerstack_schemas::usd_geom::MeshSubdivisionScheme;

fn setup() -> (InMemoryStore, LiveStage, LayerId, PathId) {
    let mut store = InMemoryStore::default();
    let root = LayerId(1);
    store.insert_layer(Layer::new(root));
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, root, options);
    let prim = store.path("/Fold");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
    let mesh = Mesh::define(&mut edit, prim).unwrap();
    mesh.set_subdivision_scheme(&mut edit, MeshSubdivisionScheme::None);
    mesh.set_points(
        &mut edit,
        &[
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
    );
    mesh.set_face_vertex_counts(&mut edit, &[3, 3]);
    mesh.set_face_vertex_indices(&mut edit, &[0, 1, 2, 1, 0, 3]);
    let edit = edit.finish();
    live.apply(&mut store, &edit).unwrap();
    (store, live, root, prim)
}

#[test]
fn maps_smooth_normals_to_usd_corner_order_without_authoring() {
    let (mut store, mut live, root, prim) = setup();
    let normal_options = NormalOptions {
        sharp_angle_degrees: 120.0,
        ..NormalOptions::default()
    };
    let start = store.layer(root).unwrap().generation();
    let result = prepare_normals(
        &mut live,
        &mut store,
        root,
        &[prim, prim],
        normal_options,
        None,
    )
    .unwrap();
    assert_eq!(result.meshes().len(), 1);
    assert_eq!(store.layer(root).unwrap().generation(), start);
    let mesh = &result.meshes()[0];
    let diag = core::f32::consts::FRAC_1_SQRT_2;
    for (got, expected) in mesh.normals.iter().zip([
        [0., diag, diag],
        [0., diag, diag],
        [0., 0., 1.],
        [0., diag, diag],
        [0., diag, diag],
        [0., 1., 0.],
    ]) {
        for (got, expected) in got.iter().zip(expected) {
            assert!((got - expected).abs() < 1e-6, "{got} != {expected}");
        }
    }
    let txn = result.transaction_for(&live, &store).unwrap();
    live.apply(&mut store, txn).unwrap();
    assert!(mesh.matches(&Scene::new(live.stage(), &store), prim));
    assert_eq!(
        result.transaction_for(&live, &store).unwrap_err().issue,
        NormalIssue::Stale
    );
}

#[test]
fn source_generation_rejects_uncomposed_changes_and_foreign_live_stage() {
    let (mut store, mut live, root, prim) = setup();
    let prepared = prepare_normals(
        &mut live,
        &mut store,
        root,
        &[prim],
        NormalOptions::default(),
        None,
    )
    .unwrap();
    let foreign = LiveStage::compose(&mut store, root, StageOptions::default());
    assert_eq!(
        prepared
            .transaction_for(&foreign, &store)
            .unwrap_err()
            .issue,
        NormalIssue::Stale
    );
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
    let mesh = Mesh::define(&mut edit, prim).unwrap();
    mesh.set_points(
        &mut edit,
        &[
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
    );
    edit.finish().apply(&mut store).unwrap();
    let txn = prepared.transaction_for(&live, &store).unwrap();
    assert!(live.apply(&mut store, txn).is_err());
}

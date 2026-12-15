// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use alloc::sync::Arc;
use layerstack::{InMemoryStore, Layer, PropertyType, StageOptions, Time};
use layerstack_schemas::{
    PrimView, SchemaEdit,
    primvar::Primvar,
    usd_geom::{Mesh, MeshSubdivisionScheme},
};

fn setup() -> (InMemoryStore, LiveStage, LayerId, PathId) {
    let mut store = InMemoryStore::default();
    let root = LayerId(1);
    store.insert_layer(Layer::new(root));
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, root, options);
    let path = store.path("/Sheet");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
    let mesh = Mesh::define(&mut edit, path).unwrap();
    mesh.set_subdivision_scheme(&mut edit, MeshSubdivisionScheme::None);
    mesh.set_points(
        &mut edit,
        &[
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [0., 0.01, 0.],
            [0., -1., 0.],
        ],
    );
    mesh.set_face_vertex_counts(&mut edit, &[3, 3]);
    mesh.set_face_vertex_indices(&mut edit, &[0, 1, 2, 4, 5, 3]);
    mesh.set_extent(&mut edit, &[[0., -1., 0.], [1., 1., 0.]]);
    mesh.set_normals(
        &mut edit,
        &[
            [0., 0., 1.],
            [0., 0., 1.],
            [0., 0., 1.],
            [0., 1., 0.],
            [0., 1., 0.],
            [0., 1., 0.],
        ],
    );
    mesh.create_indexed_primvar(
        &mut edit,
        "st",
        PropertyType::parse("texCoord2f[]").unwrap(),
        Value::from(vec![[0.0_f32, 0.], [1., 1.]]),
        &[0, 0, 1, 1, 0, 1],
        "vertex",
        1,
    )
    .unwrap();
    mesh.create_nonindexed_primvar(
        &mut edit,
        "id",
        PropertyType::parse("int[]").unwrap(),
        Value::from(vec![7, 9]),
        "uniform",
        1,
    )
    .unwrap();
    mesh.create_nonindexed_primvar(
        &mut edit,
        "corner",
        PropertyType::parse("int[]").unwrap(),
        Value::from(vec![0, 1, 2, 3, 4, 5]),
        "faceVarying",
        1,
    )
    .unwrap();
    let tx = edit.finish();
    live.apply(&mut store, &tx).unwrap();
    (store, live, root, path)
}

#[test]
fn weld_preserves_seams_and_is_idempotent() {
    let (mut store, mut live, root, path) = setup();
    let generation = store.layer(root).unwrap().generation();
    let prepared = prepare_weld(&mut live, &mut store, root, path, 0.01).unwrap();
    assert_eq!(prepared.source().points, 6);
    assert_eq!(prepared.outputs()[0].points, 4);
    assert_eq!(store.layer(root).unwrap().generation(), generation);
    let tx = prepared.transaction_for(&live, &store).unwrap();
    live.apply(&mut store, tx).unwrap();
    assert_eq!(
        prepared.transaction_for(&live, &store).unwrap_err().issue,
        MeshEditIssue::Stale
    );
    let scene = Scene::new(live.stage(), &store);
    let mesh = Mesh::get(&scene, path).unwrap();
    let topo = mesh.topology(Time::Default);
    assert_eq!(&**topo.face_vertex_indices, &[0, 1, 2, 0, 3, 1]);
    assert!(topo.validation.is_ok());
    let st = Primvar::new(&scene, path, "st").unwrap();
    assert_eq!(st.interpolation(), "faceVarying");
    assert_eq!(&**st.indices(Time::Default).unwrap(), &[0, 0, 1, 0, 1, 1]);
    assert_eq!(
        PrimView::new(scene, path)
            .property_metadata("normals")
            .unwrap()
            .interpolation(),
        Some("faceVarying")
    );
    assert_eq!(mesh.normals().unwrap()[3], [0., 1., 0.]);
    let again = prepare_weld(&mut live, &mut store, root, path, 0.01).unwrap();
    assert!(again.transaction_for(&live, &store).unwrap().is_empty());
}

#[test]
fn refuses_bad_tolerance_collapsed_faces_and_invalid_cardinality() {
    let (mut store, mut live, root, path) = setup();
    for (tolerance, issue) in [
        (f32::NAN, MeshEditIssue::InvalidTolerance),
        (1., MeshEditIssue::CollapsedFace { face: 0 }),
    ] {
        let error = prepare_weld(&mut live, &mut store, root, path, tolerance).unwrap_err();
        assert_eq!(error.issue, issue);
    }
    let mut tx = Transaction::new();
    tx.set_default(
        EditTarget::for_layer(root).property(PropertyPath::new(
            path,
            store.tokens().intern("primvars:id"),
        )),
        Value::from(vec![1]),
    );
    live.apply(&mut store, &tx).unwrap();
    let error = prepare_weld(&mut live, &mut store, root, path, 0.).unwrap_err();
    assert_eq!(error.issue, MeshEditIssue::InvalidGeometry);
    assert!(error.detail.contains("primvars:id"));
}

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

#[test]
fn splits_in_face_order_and_remaps_domains_without_overwriting_the_source() {
    let (mut store, mut live, root, path) = setup();
    let sibling = store.path("/Part1");
    let split = prepare_split_components(&mut live, &mut store, root, path, None, |i| {
        format!("Part{i}")
    })
    .unwrap();
    assert_eq!(split.outputs().len(), 2);
    assert_eq!(split.outputs()[1].prim, sibling);
    assert!(split.source_faces().unwrap().eq([&[0][..], &[1][..]]));
    assert!(store.layer(root).unwrap().prim(sibling).is_none());
    let tx = split.transaction_for(&live, &store).unwrap();
    live.apply(&mut store, tx).unwrap();
    let scene = Scene::new(live.stage(), &store);
    for (part, id, corners, st) in [
        (path, 7, vec![0, 1, 2], vec![0, 0, 1]),
        (sibling, 9, vec![3, 4, 5], vec![0, 1, 1]),
    ] {
        let mesh = Mesh::get(&scene, part).unwrap();
        let topo = mesh.topology(Time::Default);
        assert!(topo.validation.is_ok());
        assert_eq!(topo.point_count, 3);
        assert_eq!(&**topo.face_vertex_indices, &[0, 1, 2]);
        assert_eq!(
            &**mesh.extent().unwrap(),
            &PointBased::compute_extent(&mesh.points().unwrap())
        );
        let pv = |name| Primvar::new(&scene, part, name).unwrap();
        assert_eq!(
            pv("id").value(Time::Default).unwrap(),
            Some(Value::from(vec![id]))
        );
        assert_eq!(
            pv("corner").value(Time::Default).unwrap(),
            Some(Value::from(corners))
        );
        assert_eq!(&**pv("st").indices(Time::Default).unwrap(), &st);
        assert_eq!(mesh.normals().unwrap().len(), 3);
    }
}

#[test]
fn connectivity_weld_leaves_seams_intact_and_names_are_checked() {
    let (mut store, mut live, root, path) = setup();
    let split = prepare_split_components(&mut live, &mut store, root, path, Some(0.01), |_| {
        panic!("one component")
    })
    .unwrap();
    assert_eq!(split.outputs(), &[split.source()]);
    assert!(split.transaction_for(&live, &store).unwrap().is_empty());
    for name in ["Sheet", "A/B", ""] {
        let err =
            prepare_split_components(&mut live, &mut store, root, path, Some(0.), |_| name.into())
                .unwrap_err();
        assert_eq!(
            err.issue,
            MeshEditIssue::InvalidDestination { component: 1 }
        );
    }
}

#[test]
fn interleaved_faces_and_point_only_contacts_keep_their_source_rows() {
    let (mut store, mut live, root, path) = setup();
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
    let mesh = Mesh::define(&mut edit, path).unwrap();
    mesh.set_face_vertex_counts(&mut edit, &[3, 3, 3]);
    mesh.set_face_vertex_indices(&mut edit, &[0, 1, 2, 0, 3, 4, 1, 0, 5]);
    let ty = PropertyType::parse("int[]").unwrap();
    mesh.create_nonindexed_primvar(
        &mut edit,
        "id",
        ty.clone(),
        Value::from(vec![1, 2, 3, 4, 5, 6]),
        "uniform",
        2,
    )
    .unwrap();
    mesh.create_nonindexed_primvar(
        &mut edit,
        "corner",
        ty,
        Value::from((0..9).collect::<Vec<i32>>()),
        "faceVarying",
        1,
    )
    .unwrap();
    let tx = edit.finish();
    live.apply(&mut store, &tx).unwrap();
    let split =
        prepare_split_components(&mut live, &mut store, root, path, None, |_| "Second".into())
            .unwrap();
    assert!(split.source_faces().unwrap().eq([&[0, 2][..], &[1][..]]));
    let tx = split.transaction_for(&live, &store).unwrap();
    live.apply(&mut store, tx).unwrap();
    let scene = Scene::new(live.stage(), &store);
    let values = |name| {
        Primvar::new(&scene, path, name)
            .unwrap()
            .value(Time::Default)
            .unwrap()
            .unwrap()
    };
    assert_eq!(values("id"), Value::from(vec![1, 2, 5, 6]));
    assert_eq!(values("corner"), Value::from(vec![0, 1, 2, 6, 7, 8]));
    let second = Mesh::get(&scene, store.path("/Second")).unwrap();
    assert_eq!(&**second.face_vertex_indices().unwrap(), &[0, 1, 2]);
}

#[test]
fn promotes_only_conflicting_attributes_and_preserves_their_types() {
    let (mut store, mut live, root, path) = setup();
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
    let mesh = Mesh::define(&mut edit, path).unwrap();
    mesh.set_normals(&mut edit, &[[0., 0., 1.]; 6]);
    let uv = mesh
        .create_primvar(
            &mut edit,
            "uv",
            PropertyType::parse("texCoord2f[]").unwrap(),
        )
        .unwrap();
    uv.set_interpolation(&mut edit, "vertex").unwrap();
    let values = [
        [0.0_f32, 0.],
        [1., 0.],
        [1., 1.],
        [0., 1.],
        [0., 0.],
        [1., 0.],
    ];
    uv.set(&mut edit, Value::from(values.to_vec())).unwrap();
    let tx = edit.finish();
    live.apply(&mut store, &tx).unwrap();
    let result = prepare_weld(&mut live, &mut store, root, path, 0.01).unwrap();
    let tx = result.transaction_for(&live, &store).unwrap();
    live.apply(&mut store, tx).unwrap();
    let scene = Scene::new(live.stage(), &store);
    let mesh = Mesh::get(&scene, path).unwrap();
    assert_eq!(&**mesh.normals().unwrap(), &[[0., 0., 1.]; 4]);
    let uv = Primvar::new(&scene, path, "uv").unwrap();
    assert_eq!(uv.interpolation(), "faceVarying");
    assert!(!uv.is_indexed());
    assert_eq!(
        uv.value(Time::Default).unwrap(),
        Some(Value::from(vec![
            values[0], values[1], values[2], values[4], values[5], values[3]
        ]))
    );
    let sidecar = store.property_path("/Sheet.primvars:uv:indices");
    assert_eq!(
        store
            .layer(root)
            .unwrap()
            .property(sidecar)
            .unwrap()
            .default,
        Some(Value::Blocked)
    );
}

#[test]
fn rejects_animation_and_holes_before_requesting_names() {
    for (name, issue) in [
        ("points", MeshEditIssue::Animated),
        ("holeIndices", MeshEditIssue::UnsupportedMesh),
    ] {
        let (mut store, mut live, root, path) = setup();
        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(root)).unwrap();
        let mesh = Mesh::define(&mut edit, path).unwrap();
        if name == "points" {
            mesh.set_points_at(&mut edit, 1., &[[0., 0., 0.]; 6]);
        } else {
            mesh.set_hole_indices(&mut edit, &[1]);
        }
        let tx = edit.finish();
        live.apply(&mut store, &tx).unwrap();
        let err = prepare_split_components(&mut live, &mut store, root, path, None, |_| {
            panic!("invalid input")
        })
        .unwrap_err();
        assert_eq!(err.issue, issue);
        assert!(err.detail.contains(name));
    }
}

#[test]
fn split_copies_the_whole_mesh_binding() {
    use layerstack::{ListOp, PropertySpec, TargetPath};
    let (mut store, mut live, root, path) = setup();
    let target = EditTarget::for_layer(root);
    let material = TargetPath::Prim(store.path("/Paint"));
    let mut tx = Transaction::new();
    tx.create_property(
        target.property(store.property_path("/Sheet.material:binding")),
        PropertySpec::relationship().with_targets(ListOp::explicit(vec![material])),
    );
    live.apply(&mut store, &tx).unwrap();
    let prepared =
        prepare_split_components(&mut live, &mut store, root, path, None, |_| "Other".into())
            .unwrap();
    let tx = prepared.transaction_for(&live, &store).unwrap();
    live.apply(&mut store, tx).unwrap();
    for output in prepared.outputs() {
        let prim = live.stage().prim(output.prim, &store).unwrap();
        assert_eq!(
            prim.relationship("material:binding").unwrap().targets(),
            [material]
        );
    }
}

#[test]
fn refuses_skeletal_influences() {
    let (mut store, mut live, root, path) = setup();
    let target = EditTarget::for_layer(root);
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
    let mesh = Mesh::define(&mut edit, path).unwrap();
    mesh.create_nonindexed_primvar(
        &mut edit,
        "skel:jointIndices",
        PropertyType::parse("int[]").unwrap(),
        Value::from(vec![0, 1, 2, 3, 4, 5]),
        "vertex",
        1,
    )
    .unwrap();
    let tx = edit.finish();
    live.apply(&mut store, &tx).unwrap();
    let err = prepare_weld(&mut live, &mut store, root, path, 0.).unwrap_err();
    assert_eq!(err.issue, MeshEditIssue::UnsupportedMesh);
    assert!(err.detail.contains("primvars:skel:jointIndices"));
}

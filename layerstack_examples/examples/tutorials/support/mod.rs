// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared setup keeps each runnable tutorial focused on its workflow.
use layerstack::{InMemoryStore, StageOptions};
use layerstack_io::{Filesystem, OpenOptions, StageDocument};
use layerstack_schemas::{
    SchemaEdit, XformOpPrecision,
    usd_geom::{Sphere, Xform},
};
use std::{path::PathBuf, sync::Arc};

pub(crate) type Document = StageDocument<Filesystem>;
pub(crate) fn directory() -> PathBuf {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("layerstack-tutorial-{}", std::process::id()))
        });
    std::fs::create_dir_all(&directory).expect("tutorial output directory");
    directory
}
pub(crate) fn create(directory: &std::path::Path, name: &str) -> Document {
    let store = InMemoryStore::default();
    let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
    StageDocument::create(
        Filesystem::new(directory, []).unwrap(),
        name,
        OpenOptions {
            stage: StageOptions {
                schemas: Some(schemas),
                with_provenance: true,
                ..Default::default()
            },
            store: Some(store),
            ..OpenOptions::default()
        },
    )
    .unwrap()
}
pub(crate) fn hello(directory: &std::path::Path) -> Document {
    let mut document = create(directory, "HelloWorld.usda");
    let view = document.view();
    let root = view.root_layer().unwrap();
    let target = view.edit_target_for_layer(&root).unwrap();
    let (store, live) = document.parts_mut();
    let mut edit = SchemaEdit::new(live.stage(), store, target).unwrap();
    let xform = Xform::define(&mut edit, "/hello").expect("outside any instance");
    xform
        .add_translate_op(&mut edit, XformOpPrecision::Double)
        .unwrap()
        .set(&mut edit, [4.0, 5.0, 6.0])
        .unwrap();
    let sphere = Sphere::define(&mut edit, "/hello/world").expect("outside any instance");
    sphere.set_radius(&mut edit, 2.0);
    sphere.set_extent(&mut edit, &[[-2.0, -2.0, -2.0], [2.0, 2.0, 2.0]]);
    sphere.set_display_color(&mut edit, &[[0.0, 0.0, 1.0]]);
    let transaction = edit.finish();
    let applied = document.apply(&transaction).unwrap();
    let (store, live) = document.parts_mut();
    let name = store.tokens().intern("hello");
    live.set_default_prim(store, Some(name)).unwrap();
    let report = document.save_layers(&applied.applied.layers).unwrap();
    assert_eq!(
        report.saved,
        vec![root.id()],
        "save the newly authored root"
    );
    document
}

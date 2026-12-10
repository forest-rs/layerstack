// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Local opinions beat variants; an explicit variant edit target authors within
//! the branch without changing the stage's current selection.
//! <https://openusd.org/release/tut_authoring_variants.html>
mod support;
use layerstack::Transaction;
use layerstack_schemas::{SchemaEdit, usd_geom::SphereEdit};
fn main() {
    let directory = support::directory();
    let mut document = support::hello(&directory);
    let (store, live) = document.parts_mut();
    let root = live.view(store).root_layer().unwrap();
    let target = live.view(store).edit_target_for_layer(&root).unwrap();
    let hello = store.path("/hello");
    let world = store.path("/hello/world");
    let color = store.property_path("/hello/world.primvars:displayColor");
    let mut clear = Transaction::new();
    clear.clear_default(target.property(color));
    live.apply(store, &clear).unwrap();
    for (name, rgb) in [("red", [1.0, 0.0, 0.0]), ("green", [0.0, 1.0, 0.0])] {
        let branch = store
            .try_spec_path(&format!("/hello{{shadingVariant={name}}}"))
            .unwrap();
        let target = live
            .view(store)
            .edit_target_for_variant(&root, &branch)
            .unwrap();
        let mut edit = SchemaEdit::new(live.stage(), store, target).unwrap();
        SphereEdit::new(&edit, world)
            .expect("outside any instance")
            .unwrap()
            .set_display_color(&mut edit, &[rgb]);
        let transaction = edit.finish();
        live.apply(store, &transaction).unwrap();
    }
    let set = store.tokens().intern("shadingVariant");
    let selected = store.tokens().intern("green");
    let mut edit = Transaction::new();
    edit.set_variant_selection(target.prim(hello), set, Some(selected));
    live.apply(store, &edit).unwrap();
    assert!(
        live.stage().composition_errors().is_empty(),
        "authored composition must be valid"
    );
    document.save().unwrap();
    println!(
        "{} (green variant selected)",
        directory.join("HelloWorld.usda").display()
    );
}

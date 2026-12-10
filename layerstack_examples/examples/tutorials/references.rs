// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! References remap one authored asset into independent stage occurrences.
//! <https://openusd.org/release/tut_referencing_layers.html>
mod support;
use layerstack::{
    LayerOffset, ListPosition, Reference, ReferenceTarget, Specifier, Time, Transaction,
};
use layerstack_schemas::{SchemaEdit, usd_geom::SphereEdit};
fn main() {
    let directory = support::directory();
    support::hello(&directory);
    let mut document = support::create(&directory, "RefExample.usda");
    let view = document.view();
    let root = view.root_layer().expect("resident root layer");
    let at = view.edit_target_for_layer(&root).expect("local layer");
    let store = document.store_mut();
    let first = store.path("/refSphere");
    let second = store.path("/refSphere2");
    // Two `over` prims, each referencing the asset's default prim, as
    // `UsdStage::OverridePrim` and `UsdReferences::AddReference` author
    // them. The reference names the asset as authored, anchored to the root
    // layer; the document loads it when the edit asks for it.
    let mut arcs = Transaction::new();
    for path in [first, second] {
        arcs.create_prim(at.prim(path), Specifier::Over, None);
        let hello = Reference::deferred(
            root.id(),
            "./HelloWorld.usda",
            ReferenceTarget::DefaultPrim,
            LayerOffset::IDENTITY,
        );
        arcs.add_reference(at.prim(path), hello, ListPosition::BackOfPrepend);
    }
    let report = document.apply(&arcs).unwrap();
    assert_eq!(
        report.applied.asset_requests.len(),
        2,
        "each reference asks"
    );
    assert_eq!(
        report.loaded.layers.len(),
        1,
        "for the one asset, now loaded"
    );
    // Follow an authored opinion to the shared sphere asset, where the
    // composed /refSphere/world maps to the authored /hello/world.
    let (asset, target) = {
        let view = document.view();
        let radius = view.attribute("/refSphere/world.radius").unwrap();
        let why = radius.explain(Time::Default).unwrap();
        let source = why.contributors().next().unwrap().opinion.source();
        let target = radius.prim().edit_target_for_source(source).unwrap();
        (target.layer_handle().unwrap().clone(), target)
    };
    assert_ne!(asset, root, "the radius is authored in the reference asset");
    let (store, live) = document.parts_mut();
    let mut edit = SchemaEdit::new(live.stage(), store, target).unwrap();
    let sphere = SphereEdit::new(&edit, "/refSphere/world")
        .unwrap()
        .expect("the referenced sphere");
    sphere.set_radius(&mut edit, 3.0);
    sphere.set_extent(&mut edit, &[[-3.0; 3], [3.0; 3]]);
    let transaction = edit.finish();
    document.apply(&transaction).unwrap();
    for path in ["/refSphere/world.radius", "/refSphere2/world.radius"] {
        assert_eq!(
            document
                .view()
                .attribute(path)
                .unwrap()
                .value::<f64>(Time::Default),
            Some(3.0),
            "the shared asset edit reaches {path}"
        );
    }
    assert_eq!(
        document
            .save_layers(core::slice::from_ref(&asset))
            .unwrap()
            .saved,
        [asset.id()],
        "save just the referenced layer"
    );

    // Override the color of one occurrence: the referenced sphere is a
    // `Sphere` on the stage, so its typed edit handle is had by path.
    let (store, live) = document.parts_mut();
    let red = store.path("/refSphere2/world");
    let mut edit = SchemaEdit::new(live.stage(), store, at).unwrap();
    SphereEdit::new(&edit, red)
        .expect("outside any instance")
        .expect("a Sphere, through the reference")
        .set_display_color(&mut edit, &[[1.0, 0.0, 0.0]]);
    let transaction = edit.finish();
    document.apply(&transaction).unwrap();
    assert!(
        document.stage().stage().composition_errors().is_empty(),
        "authored composition must be valid"
    );
    document.save().unwrap();
    println!("{}", directory.join("RefExample.usda").display());
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Draw a preview and a heat map from the same triangulation. The field
//! changes independently of the material. Run with
//! `cargo run -p layerstack_examples --example stagehand_overlay`.

use layerstack::{EditTarget, Time, Transaction, TypedArray, Value};
use layerstack_io::{HostStorage, OpenOptions, StageDocument};
use layerstack_schemas::Scene;
use layerstack_stagehand::{DrawList, DrawOptions, PrimvarIndex, VertexLayout};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut storage = HostStorage::new();
    storage.supply(
        "scene.usda",
        include_bytes!("../../layerstack_stagehand/tests/data/fields.usda").to_vec(),
    );
    let options = OpenOptions::default().with_schemas(layerstack_schemas::openusd);
    let mut doc = StageDocument::open(storage, "scene.usda", options)?;
    let target = EditTarget::for_layer(doc.root_layer_id());
    let (store, live) = doc.parts_mut();
    let scene = Scene::new(live.stage(), store);
    let prim = store.path("/World/Plate");

    let mut fields = PrimvarIndex::new(Time::Default);
    let heat = fields.watch(&scene, prim, "heat")?;
    let mut preview = DrawList::new(DrawOptions::default());
    preview.refresh(&scene);
    let key = preview.items().next().ok_or("missing plate")?.buffer;

    let mut overlay = VertexLayout::default();
    let mut draw =
        |preview: &DrawList, fields: &PrimvarIndex| -> Result<(), Box<dyn std::error::Error>> {
            let mesh = preview.buffers(key).ok_or("missing mesh")?;
            let surface = mesh.surface().ok_or("missing triangles")?;
            let field = fields.sample(heat)?.ok_or("missing heat")?;
            let channel = field
                .channel(TypedArray::as_float)
                .ok_or("expected float[]")?;
            let sample = surface
                .sampler(channel)
                .map_err(|reason| format!("invalid heat array {reason:?}"))?;
            surface.pack_by(&mut overlay, |corner| sample(corner).to_bits());
            let values: Vec<_> = overlay.vertices.iter().map(|&c| *sample(c)).collect();
            println!(
                "preview {} vertices, overlay {} vertices, heat {values:?}",
                mesh.buffers.positions.len(),
                overlay.vertices.len()
            );
            Ok(())
        };
    draw(&preview, &fields)?;

    // The second triangle now needs a different value at point 2.
    let indices = store.property_path("/World/Plate.primvars:heat:indices");
    let mut tx = Transaction::new();
    tx.set_default(
        target.property(indices),
        Value::from(vec![0_i32, 1, 2, 0, 4, 3]),
    );
    let applied = live.apply(store, &tx)?;
    let scene = Scene::new(live.stage(), store);
    let diff = preview.apply_changes(&scene, &applied.changes);
    let update = fields.apply_changes(&scene, &applied.changes);
    assert!(diff.is_empty(), "the preview ignores heat");
    if update.dirtied.contains(&heat) {
        draw(&preview, &fields)?;
    }
    Ok(())
}

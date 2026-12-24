// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Measure warm `DrawList` updates after a transaction on independent triangles.
//! Compare ignored primvars with actual buffer refills. Exclude stage edits,
//! parsing and list construction. Discard three settling runs per case.

use layerstack::{Address, SpecPath, Transaction};
use layerstack::{InMemoryStore, LayerId, LiveStage, NoAssets, StageOptions};
use layerstack_schemas::{Scene, value};
use layerstack_stagehand::{DrawList, DrawOptions};
use std::fmt::Write;
use std::sync::Arc;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("items edits field median_us p10_us p90_us edges visits corner_bytes refill_bytes");
    for n in [1000, 10000] {
        let mut text = String::from("#usda 1.0\n");
        for i in 0..n {
            writeln!(
                text,
                r#"def Mesh "M{i}" {{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0,1,2]
    point3f[] points = [(0,0,0),(1,0,0),(0,1,0)]
    uniform token subdivisionScheme = "none"
    float[] primvars:heat = [0,1,2] (
        interpolation = "vertex"
    )
}}"#
            )?;
        }
        let (mut store, mut live) = compose(&text);
        let store = &mut store;
        let root = LayerId(1);
        let mut list = DrawList::new(DrawOptions::default());
        let first = list.refresh(&Scene::new(live.stage(), store));
        let corner_bytes = list
            .all_buffers()
            .map(|b| b.surface().unwrap().corners().len() * size_of::<u32>())
            .sum::<usize>();
        assert_eq!(list.len(), n, "all triangles represented");
        for count in [1_usize, 8, 32, 128, n] {
            for field in ["primvars:heat", "points"] {
                let paths: Vec<_> = (0..count)
                    .map(|j| {
                        SpecPath::parse(&format!("/M{j}.{field}"), store.tokens(), store.paths())
                            .unwrap()
                    })
                    .collect();
                let mut ns = Vec::new();
                let mut visits = 0;
                let mut refill_bytes = 0;
                for i in 0..34 {
                    let x = if i % 2 == 0 { 2.0 } else { 3.0 };
                    let mut tx = Transaction::new();
                    let v = if field == "points" {
                        value::write_float3_array(
                            &[[0., 0., 0.], [x, 0., 0.], [0., 1., 0.]],
                            store.tokens(),
                        )
                    } else {
                        value::write_float_array(&[x, 1., 2.], store.tokens())
                    };
                    for path in &paths {
                        tx.set_default(Address::spec(root, path.clone()), v.clone());
                    }
                    let applied = live.apply(store, &tx)?;
                    let scene = Scene::new(live.stage(), store);
                    let start = Instant::now();
                    let d = list.apply_changes(&scene, &applied.changes);
                    let nanos = u64::try_from(start.elapsed().as_nanos())?;
                    let changed = count * usize::from(field == "points");
                    assert_eq!(
                        applied.changes.changed_properties.len(),
                        count,
                        "edit batch applied"
                    );
                    assert_eq!(d.work.prims_traversed, 0, "no structural change");
                    assert_eq!(
                        d.work.items_read,
                        u32::try_from(changed)?,
                        "only requested inputs"
                    );
                    assert_eq!(d.refilled.len(), changed, "one refill per point edit");
                    assert_eq!(
                        d.work.dependency_edges, first.work.dependency_edges,
                        "editing values preserves the dependency graph"
                    );
                    assert_eq!(
                        d.work.dependency_visits,
                        u32::try_from(changed)?,
                        "visit exactly the meshes consuming this property"
                    );
                    if i == 0 {
                        visits = d.work.dependency_visits;
                        for &key in &d.refilled {
                            let buffers = &list.buffers(key).unwrap().buffers;
                            refill_bytes += size_of_val(buffers.positions.as_slice())
                                + size_of_val(buffers.normals.as_slice());
                        }
                    }
                    if i >= 3 {
                        ns.push(nanos);
                    }
                }
                ns.sort_unstable();
                let micros = |i: usize| std::time::Duration::from_nanos(ns[i]).as_secs_f64() * 1e6;
                println!(
                    "{n} {count} {field} {:.2} {:.2} {:.2} {} {visits} {corner_bytes} {refill_bytes}",
                    micros(15),
                    micros(3),
                    micros(27),
                    first.work.dependency_edges,
                );
            }
        }
    }
    Ok(())
}

fn compose(text: &str) -> (InMemoryStore, LiveStage) {
    let mut store = InMemoryStore::default();
    let read = layerstack_io::usda::read_usda(
        text,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    );
    assert!(
        !read.has_errors(),
        "{:?}",
        read.diagnostics().collect::<Vec<_>>()
    );
    store.insert_layer(read.emitted.layer);
    let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
    let live = LiveStage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            schemas: Some(schemas),
            ..StageOptions::default()
        },
    );
    (store, live)
}

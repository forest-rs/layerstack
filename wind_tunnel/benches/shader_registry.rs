// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Build and register either a material's standard nodes or the full library.

use criterion::{Criterion, criterion_group, criterion_main};
use layerstack_mtlx::{sdr::ShaderNodeOptions, standard_shader_nodes, standard_shader_nodes_for};
use layerstack_schemas::sdr::ShaderNodeRegistry;

fn shader_registry(c: &mut Criterion) {
    let ids = [
        "ND_image_color3",
        "ND_UsdUVTexture_23",
        "ND_texcoord_vector2",
        "ND_standard_surface_surfaceshader",
        "ND_add_float",
    ];
    let options = ShaderNodeOptions::default();
    let all = standard_shader_nodes(&options);
    let selected = standard_shader_nodes_for(&ids, &options).unwrap();
    assert_eq!(selected.len(), ids.len(), "each requested node is present");
    assert!(
        selected
            .iter()
            .eq(all.iter().filter(|node| ids.contains(&node.identifier()))),
        "selected nodes match the full library"
    );
    for (label, count) in [("selected", ids.len()), ("all", all.len())] {
        c.bench_function(&format!("shader_registry/{label}/{count}"), |b| {
            b.iter_with_large_drop(|| {
                let mut registry = ShaderNodeRegistry::openusd();
                let nodes = if label == "selected" {
                    standard_shader_nodes_for(&ids, &options).unwrap()
                } else {
                    standard_shader_nodes(&options)
                };
                let update = registry.register_all(nodes);
                assert!(update.conflicts.is_empty(), "no name conflicts");
                assert_eq!(update.added.len(), count, "all nodes registered");
                registry
            });
        });
    }
}

criterion_group!(benches, shader_registry);
criterion_main!(benches);

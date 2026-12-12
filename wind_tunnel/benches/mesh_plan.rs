// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Build a retained mesh plan over a quad grid. Vary whether the additional
//! UV channels split vertices, keeping triangle order and input size fixed.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use layerstack_stagehand::{
    Interpolation, MeshInput, MeshOptions, MeshPlan, MeshTopology, Primvar, UvSetInput,
};

fn grid(side: u16, mut run: impl FnMut(&str, &MeshInput<'_>)) {
    let width = i32::from(side) + 1;
    let points: Vec<_> = (0..=side)
        .flat_map(|y| (0..=side).map(move |x| [f32::from(x), f32::from(y), 0.0]))
        .collect();
    let counts = vec![4; usize::from(side).pow(2)];
    let mut corners = Vec::with_capacity(4 * counts.len());
    let mut texels = Vec::with_capacity(4 * counts.len());
    for y in 0..width - 1 {
        for x in 0..width - 1 {
            let p = y * width + x;
            corners.extend([p, p + 1, p + width + 1, p + width]);
            texels.extend([[0., 0.], [1., 0.], [1., 1.], [0., 1.]]);
        }
    }
    let mut input = MeshInput {
        topology: MeshTopology {
            face_vertex_counts: &counts,
            face_vertex_indices: &corners,
            ..MeshTopology::default()
        },
        points: &points,
        ..MeshInput::default()
    };
    let uv: Vec<_> = points.iter().map(|&[x, y, _]| [x, y]).collect();
    let per_point = [UvSetInput {
        name: "st1",
        primvar: Primvar::new(&uv, Interpolation::Vertex),
    }];
    let per_corner = [
        UvSetInput {
            name: "st1",
            primvar: Primvar::new(&texels, Interpolation::FaceVarying),
        },
        UvSetInput {
            name: "st2",
            primvar: Primvar::new(&uv, Interpolation::FaceVarying).with_indices(&corners),
        },
    ];
    run("plain", &input);
    input.uv_sets = &per_point;
    run("vertex", &input);
    input.uv_sets = &per_corner[..1];
    run("face_varying", &input);
    input.uv_sets = &per_corner;
    run("two_sets", &input);
}

fn mesh_plan(c: &mut Criterion) {
    let mut group = c.benchmark_group("mesh_plan");
    let options = MeshOptions::default();
    grid(128, |name, input| {
        let faces = input.topology.face_vertex_counts.len();
        let plan = MeshPlan::new(input, &options);
        assert_eq!(
            plan.report().triangles as usize,
            2 * faces,
            "all quads should draw"
        );
        group.throughput(Throughput::Elements(faces as u64));
        group.bench_function(name, |b| {
            b.iter(|| MeshPlan::new(black_box(input), &options));
        });
    });
    group.finish();
}

criterion_group!(benches, mesh_plan);
criterion_main!(benches);

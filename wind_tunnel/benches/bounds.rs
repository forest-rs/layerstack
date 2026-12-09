// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Cached authored-extent queries, a changed leaf propagated to the root,
//! native instances sharing their prototype's bounds (one prototype placed
//! many times, and many prototypes holding point instancers), and the
//! bounds of a point instancer's instances.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use layerstack::Time;
use layerstack::{
    InMemoryStore, Layer, LayerId, NoAssets, PrimSpec, PropertySpec, Stage, StageOptions, Value,
};
use layerstack_schemas::{
    Scene,
    bounds::{BoundsCache, BoundsOptions},
};
use std::{hint::black_box, sync::Arc};

fn bench(c: &mut Criterion) {
    let mut group = c.benchmark_group("bounds_cache");
    group.sample_size(10);
    for n in [1_000, 10_000, 100_000] {
        for (shape, fanout) in [("balanced", 10), ("wide", n)] {
            let mut store = InMemoryStore::default();
            let xform = store.tokens().intern("Xform");
            let mesh = store.tokens().intern("Mesh");
            let extent = store.tokens().intern("extent");
            let mut layer = Layer::new(LayerId(1));
            let root = store.path("/World");
            let mut names = vec![String::from("/World")];
            for i in 1..n {
                names.push(format!("{}/P{i}", names[(i - 1) / fanout]));
            }
            let mut leaf = root;
            for (i, name) in names.iter().enumerate() {
                let path = store.path(name);
                leaf = path;
                let prim = if i * fanout + 1 < n {
                    PrimSpec::def().with_type_name(xform)
                } else {
                    PrimSpec::def().with_type_name(mesh).with_property(
                        extent,
                        PropertySpec::attribute().with_default(Value::Array(vec![
                            Value::Vec3f([-1.0; 3]),
                            Value::Vec3f([1.0; 3]),
                        ])),
                    )
                };
                layer.insert_prim(path, prim);
            }
            store.insert_layer(layer);
            let options = StageOptions {
                schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
                ..StageOptions::default()
            };
            let stage = Stage::compose(&mut store, LayerId(1), options);
            let scene = Scene::new(&stage, &store);
            let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
            black_box(cache.world_bound(&scene, root).unwrap());
            group.bench_with_input(
                BenchmarkId::new(format!("{shape}_leaf_invalidate_root_query"), n),
                &n,
                |b, _| {
                    b.iter(|| {
                        cache.invalidate(&scene, leaf);
                        black_box(cache.world_bound(&scene, root).unwrap());
                    });
                },
            );
            group.bench_with_input(
                BenchmarkId::new(format!("{shape}_first_leaf_edit"), n),
                &n,
                |b, _| {
                    b.iter_batched_ref(
                        || {
                            let mut cache =
                                BoundsCache::new(Time::Default, BoundsOptions::default());
                            black_box(cache.world_bound(&scene, root).unwrap());
                            cache
                        },
                        |cache| {
                            cache.invalidate(&scene, leaf);
                            black_box(cache.world_bound(&scene, root).unwrap());
                        },
                        criterion::BatchSize::PerIteration,
                    );
                },
            );
            group.bench_with_input(
                BenchmarkId::new(format!("{shape}_warm_root"), n),
                &n,
                |b, _| b.iter(|| black_box(cache.world_bound(&scene, root).unwrap())),
            );
            group.bench_with_input(
                BenchmarkId::new(format!("{shape}_cold_root"), n),
                &n,
                |b, _| {
                    b.iter(|| {
                        let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
                        black_box(cache.world_bound(&scene, root).unwrap());
                    });
                },
            );
        }
    }
    group.finish();
}
fn animation(c: &mut Criterion) {
    let mut group = c.benchmark_group("bounds_animation");
    group.sample_size(10);
    for (name, every) in [("static", 0), ("mixed", 10), ("animated", 1)] {
        let mut store = InMemoryStore::default();
        let xform = store.tokens().intern("Xform");
        let mesh = store.tokens().intern("Mesh");
        let extent = store.tokens().intern("extent");
        let mut layer = Layer::new(LayerId(1));
        let root = store.path("/World");
        layer.insert_prim(root, PrimSpec::def().with_type_name(xform));
        for i in 0..10_000 {
            let parent = store.path(&format!("/World/G{}", i / 16));
            if i % 16 == 0 {
                layer.insert_prim(parent, PrimSpec::def().with_type_name(xform));
            }
            let path = store.path(&format!("/World/G{}/P{i}", i / 16));
            let value =
                |size: f32| Value::Array(vec![Value::Vec3f([-size; 3]), Value::Vec3f([size; 3])]);
            let mut spec = PropertySpec::attribute().with_default(value(1.0));
            if every != 0 && i % every == 0 {
                spec = spec.with_time_samples(vec![(0.0, value(1.0)), (10.0, value(2.0))]);
            }
            layer.insert_prim(
                path,
                PrimSpec::def()
                    .with_type_name(mesh)
                    .with_property(extent, spec),
            );
        }
        store.insert_layer(layer);
        let options = StageOptions {
            schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::new(&stage, &store);
        let mut cache = BoundsCache::new(Time::at(0.0), BoundsOptions::default());
        black_box(cache.world_bound(&scene, root).unwrap());
        let mut frame = 0;
        group.bench_function(name, |b| {
            b.iter(|| {
                frame = (frame + 1) % 20;
                cache.set_time(Time::at(f64::from(frame) * 0.5));
                black_box(cache.world_bound(&scene, root).unwrap());
            });
        });
    }
    group.finish();
}
/// A cold world bound of `count` native instances of one prototype of 50
/// rotated cubes: the prototype's children are resolved once, and each
/// instance only places them.
fn instances(c: &mut Criterion) {
    let mut group = c.benchmark_group("bounds_instances");
    group.sample_size(10);
    for count in [200, 2_000] {
        let mut text = String::from("#usda 1.0\n\ndef Xform \"Asset\"\n{\n");
        for i in 0..50 {
            text.push_str(&format!(
                "    def Cube \"Cube{i}\"\n    {{\n        double3 xformOp:translate = ({i}, 0, 0)\n        \
                 float xformOp:rotateZ = {i}\n        \
                 uniform token[] xformOpOrder = [\"xformOp:translate\", \"xformOp:rotateZ\"]\n    }}\n"
            ));
        }
        text.push_str("}\n\ndef Xform \"World\"\n{\n");
        for i in 0..count {
            text.push_str(&format!(
                "    def Xform \"I{i}\" (\n        instanceable = true\n        references = </Asset>\n    \
                 )\n    {{\n        double3 xformOp:translate = (0, {i}, 0)\n        \
                 uniform token[] xformOpOrder = [\"xformOp:translate\"]\n    }}\n"
            ));
        }
        text.push_str("}\n");
        let mut store = InMemoryStore::default();
        let read = layerstack_io::usda::read_usda(
            &text,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        store.insert_layer(read.emitted.layer);
        let options = StageOptions {
            schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::new(&stage, &store);
        let root = store.path("/World");
        group.bench_with_input(BenchmarkId::new("cold_root", count), &count, |b, _| {
            b.iter(|| {
                let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
                black_box(cache.world_bound(&scene, root).unwrap());
            });
        });
    }
    group.finish();
}
/// Many distinct prototypes, each holding a point instancer and placed by
/// one instance: the instancers' dependencies are collected once per
/// prototype, so the cost grows linearly with their number.
fn distinct_instancers(c: &mut Criterion) {
    let mut group = c.benchmark_group("bounds_distinct_instancers");
    group.sample_size(10);
    for count in [250, 1_000, 4_000] {
        let mut text = String::from("#usda 1.0\n");
        for i in 0..count {
            text.push_str(&format!(
                "def Xform \"Asset{i}\"\n{{\n    def PointInstancer \"PI\"\n    {{\n        \
                 rel prototypes = </Asset{i}/PI/Cube>\n        int[] protoIndices = [0, 0]\n        \
                 point3f[] positions = [(0, 0, 0), ({i}, 0, 0)]\n        def Cube \"Cube\"\n        \
                 {{\n        }}\n    }}\n}}\n"
            ));
        }
        text.push_str("def Xform \"World\"\n{\n");
        for i in 0..count {
            text.push_str(&format!(
                "    def Xform \"I{i}\" (\n        instanceable = true\n        \
                 references = </Asset{i}>\n    )\n    {{\n    }}\n"
            ));
        }
        text.push_str("}\n");
        let mut store = InMemoryStore::default();
        let read = layerstack_io::usda::read_usda(
            &text,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        store.insert_layer(read.emitted.layer);
        let options = StageOptions {
            schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::new(&stage, &store);
        let root = store.path("/World");
        group.bench_with_input(BenchmarkId::new("cold_root", count), &count, |b, _| {
            b.iter(|| {
                let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
                black_box(cache.world_bound(&scene, root).unwrap());
            });
        });
    }
    group.finish();
}

/// Every instance of a point instancer bounded in one query: three
/// prototypes of 50 cubes each, resolved once, then one transform per
/// instance.
fn point_instances(c: &mut Criterion) {
    let mut group = c.benchmark_group("bounds_point_instances");
    group.sample_size(10);
    for count in [1_000, 10_000] {
        let mut text = String::from(
            "#usda 1.0\n\ndef PointInstancer \"Field\"\n{\n    \
             rel prototypes = [</Field/P0>, </Field/P1>, </Field/P2>]\n",
        );
        let indices: Vec<String> = (0..count).map(|i| (i % 3).to_string()).collect();
        let positions: Vec<String> = (0..count).map(|i| format!("({i}, 0, 0)")).collect();
        text.push_str(&format!(
            "    int[] protoIndices = [{}]\n    point3f[] positions = [{}]\n",
            indices.join(", "),
            positions.join(", ")
        ));
        for p in 0..3 {
            text.push_str(&format!("    def Xform \"P{p}\"\n    {{\n"));
            for i in 0..50 {
                text.push_str(&format!(
                    "        def Cube \"Cube{i}\"\n        {{\n            \
                     double3 xformOp:translate = ({i}, {p}, 0)\n            \
                     uniform token[] xformOpOrder = [\"xformOp:translate\"]\n        }}\n"
                ));
            }
            text.push_str("    }\n");
        }
        text.push_str("}\n");
        let mut store = InMemoryStore::default();
        let read = layerstack_io::usda::read_usda(
            &text,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        store.insert_layer(read.emitted.layer);
        let options = StageOptions {
            schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
            ..StageOptions::default()
        };
        let stage = Stage::compose(&mut store, LayerId(1), options);
        let scene = Scene::new(&stage, &store);
        let instancer = store.path("/Field");
        let all: Vec<usize> = (0..count).collect();
        group.bench_with_input(BenchmarkId::new("cold_world", count), &count, |b, _| {
            b.iter(|| {
                let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
                black_box(
                    cache
                        .point_instance_world_bounds(&scene, instancer, &all)
                        .unwrap(),
                );
            });
        });
        let mut warm = BoundsCache::new(Time::Default, BoundsOptions::default());
        group.bench_with_input(BenchmarkId::new("warm_world", count), &count, |b, _| {
            b.iter(|| {
                black_box(
                    warm.point_instance_world_bounds(&scene, instancer, &all)
                        .unwrap(),
                );
            });
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench,
    animation,
    instances,
    distinct_instancers,
    point_instances
);
criterion_main!(benches);

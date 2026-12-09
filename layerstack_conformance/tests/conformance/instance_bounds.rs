// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bounds of native instances, which share their prototype's bounds, compared
//! with OpenUSD (`scripts/instance_bounds_oracle.py`).
use layerstack::{
    EditTarget, InMemoryStore, LayerId, LiveStage, NoAssets, PropertyPath, Stage, StageOptions,
    Time, Transaction, Value,
};
use layerstack_conformance::{usda_real::load_entry_usda, workspace_root};
use layerstack_schemas::{
    Scene,
    bounds::{BoundingBox, BoundsCache, BoundsError, BoundsOptions},
    point_instancer::PointInstancerError,
    usd_geom::ImageablePurpose,
};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    models: Vec<ModelRecord>,
    records: Vec<Record>,
    instancers: Vec<InstancerRecord>,
    instance_cases: Vec<InstanceCase>,
    cases: BTreeMap<String, Case>,
}
/// Per-instance world bounds in `instance_validation.usda`; `None` where
/// OpenUSD raises.
#[derive(Deserialize)]
struct InstanceCase {
    instancer: String,
    indices: Vec<usize>,
    world: Option<Vec<BoxRecord>>,
}
/// A small stage of its own, `<name>.usda` beside the scene.
#[derive(Deserialize)]
struct Case {
    /// Whether OpenUSD crashed computing it.
    crashed: bool,
    records: Vec<Record>,
}
#[derive(Deserialize)]
struct InstancerRecord {
    instancer: String,
    indices: Vec<usize>,
    purposes: Vec<String>,
    time: Option<f64>,
    /// By space (`world`, `local`, `untransformed`, `relative:<path>` and
    /// OpenUSD's own `relative_cpp:<path>`); `None` where OpenUSD fails.
    bounds: Option<BTreeMap<String, Vec<BoxRecord>>>,
}
#[derive(Deserialize)]
struct ModelRecord {
    path: String,
    model: bool,
    group: bool,
}
#[derive(Deserialize)]
struct Record {
    time: Option<f64>,
    path: String,
    hints: bool,
    ignore: bool,
    purposes: Vec<String>,
    bounds: BTreeMap<String, BoxRecord>,
}
#[derive(Deserialize)]
struct BoxRecord {
    min: [f64; 3],
    max: [f64; 3],
    matrix: [[f64; 4]; 4],
}

fn compare(actual: BoundingBox, expected: &BoxRecord, context: &str) {
    assert_eq!(
        actual.range.is_empty(),
        (0..3).any(|i| expected.min[i] > expected.max[i]),
        "{context}: {actual:?}"
    );
    if actual.range.is_empty() {
        return;
    }
    for (a, b) in actual
        .range
        .min
        .into_iter()
        .chain(actual.range.max)
        .chain(actual.matrix.into_iter().flatten())
        .zip(
            expected
                .min
                .into_iter()
                .chain(expected.max)
                .chain(expected.matrix.into_iter().flatten()),
        )
    {
        assert!(
            (a - b).abs() <= 1e-9 * b.abs().max(1.0),
            "{context}: {a} != {b}; actual {actual:?}"
        );
    }
}

fn options(record: &Record) -> BoundsOptions {
    BoundsOptions {
        included_purposes: record
            .purposes
            .iter()
            .map(|p| ImageablePurpose::from_token(p))
            .collect(),
        use_extents_hint: record.hints,
        ignore_visibility: record.ignore,
    }
}

#[test]
fn native_instance_bounds_match_cpp() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("../../fixtures/instance_bounds/oracle.json")).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    let mut loaded = load_entry_usda(
        &workspace_root().join("layerstack_conformance/fixtures/instance_bounds/scene.usda"),
    );
    assert!(loaded.invalid.is_empty(), "{:?}", loaded.invalid);
    let stage_options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(loaded.store.tokens()))),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, stage_options);
    let models: Vec<_> = oracle
        .models
        .iter()
        .map(|r| loaded.store.path(&r.path))
        .collect();
    let paths: Vec<_> = oracle
        .records
        .iter()
        .map(|r| loaded.store.path(&r.path))
        .collect();
    let scene = Scene::new(&stage, &loaded.store);
    // Instance proxies have their prototype prims' model flags, which
    // decide whether a hinted cache reads a model's `extentsHint`.
    for (record, path) in oracle.models.iter().zip(models) {
        assert_eq!(
            (scene.is_model(path), scene.is_group(path)),
            (record.model, record.group),
            "{}",
            record.path
        );
    }
    let mut previous = None;
    let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
    for (record, path) in oracle.records.iter().zip(paths) {
        let options = options(record);
        if previous.as_ref() != Some(&options) {
            cache = BoundsCache::new(Time::Default, options.clone());
            previous = Some(options.clone());
        }
        let time = record.time.map_or(Time::Default, Time::at);
        cache.set_time(time);
        for (name, expected) in &record.bounds {
            let query = |cache: &mut BoundsCache| match name.as_str() {
                "world" => cache.world_bound(&scene, path),
                "local" => cache.local_bound(&scene, path),
                _ => cache.untransformed_bound(&scene, path),
            };
            let context = format!("{} {name} time={:?} {options:?}", record.path, record.time);
            compare(query(&mut cache).unwrap(), expected, &context);
            // A cold cache, which resolves this prim's prototypes first,
            // agrees with the warm one.
            let mut fresh = BoundsCache::new(time, options.clone());
            compare(query(&mut fresh).unwrap(), expected, &context);
        }
    }
}

fn oracle() -> Oracle {
    serde_json::from_str(include_str!("../../fixtures/instance_bounds/oracle.json")).unwrap()
}

fn load_case(name: &str) -> (layerstack_conformance::usda_real::LoadedStage, Stage) {
    let mut loaded = load_entry_usda(&workspace_root().join(format!(
        "layerstack_conformance/fixtures/instance_bounds/{name}.usda"
    )));
    assert!(loaded.invalid.is_empty(), "{:?}", loaded.invalid);
    let stage_options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(loaded.store.tokens()))),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, stage_options);
    (loaded, stage)
}

/// A point instancer inside a prototype computes its extent in the
/// prototype, with no instance's purpose, and files it under the purpose
/// its instance gives it: the guide instance's bound is the guide bound.
#[test]
fn prototype_instancers_take_their_instance_purpose() {
    let oracle = oracle();
    let case = &oracle.cases["prototype_instancer"];
    assert!(!case.crashed);
    let (loaded, stage) = load_case("prototype_instancer");
    let scene = Scene::new(&stage, &loaded.store);
    for order in [false, true] {
        let mut warm: Option<(BoundsOptions, BoundsCache)> = None;
        let records: Vec<_> = if order {
            case.records.iter().rev().collect()
        } else {
            case.records.iter().collect()
        };
        for record in records {
            let options = options(record);
            if warm.as_ref().is_none_or(|(held, _)| *held != options) {
                warm = Some((
                    options.clone(),
                    BoundsCache::new(Time::Default, options.clone()),
                ));
            }
            let cache = &mut warm.as_mut().unwrap().1;
            let path = loaded.store.path(&record.path);
            let context = format!("{} {options:?}", record.path);
            let expected = &record.bounds["untransformed"];
            compare(
                cache.untransformed_bound(&scene, path).unwrap(),
                expected,
                &context,
            );
            let mut fresh = BoundsCache::new(Time::Default, options.clone());
            compare(
                fresh.untransformed_bound(&scene, path).unwrap(),
                expected,
                &context,
            );
        }
    }
}

/// A point instancer in a prototype that places its own instance is a
/// cycle, refused however the cache reaches it; OpenUSD 26.11 recurses
/// until it crashes.
#[test]
fn instancer_cycles_through_instances_are_refused() {
    assert!(oracle().cases["cycle"].crashed);
    let (loaded, stage) = load_case("cycle");
    let scene = Scene::new(&stage, &loaded.store);
    let instance = loaded.store.path("/A");
    for (hints, ignore) in [(false, false), (true, false), (false, true)] {
        let mut cache = BoundsCache::new(
            Time::Default,
            BoundsOptions {
                use_extents_hint: hints,
                ignore_visibility: ignore,
                ..BoundsOptions::default()
            },
        );
        assert!(
            matches!(
                cache.world_bound(&scene, instance),
                Err(BoundsError::PointInstancerCycle(_))
            ),
            "hints {hints}, ignore visibility {ignore}"
        );
    }
}

/// `count` instances of one prototype of `cubes` cubes under `/World`.
fn instanced_scene(count: usize, cubes: usize) -> (InMemoryStore, LiveStage) {
    let mut text = String::from("#usda 1.0\n\ndef Xform \"Asset\"\n{\n");
    for i in 0..cubes {
        text.push_str(&format!(
            "    def Cube \"Cube{i}\"\n    {{\n        double3 xformOp:translate = ({i}, 0, 0)\n        \
             uniform token[] xformOpOrder = [\"xformOp:translate\"]\n    }}\n"
        ));
    }
    text.push_str("}\n\ndef Xform \"World\"\n{\n");
    for i in 0..count {
        text.push_str(&format!(
            "    def Xform \"I{i}\" (\n        instanceable = true\n        references = </Asset>\n    )\n    \
             {{\n        double3 xformOp:translate = (0, {i}, 0)\n        \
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
    let diagnostics: Vec<_> = read.diagnostics().collect();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    store.insert_layer(read.emitted.layer);
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let live = LiveStage::compose(&mut store, LayerId(1), options);
    (store, live)
}

#[test]
fn instances_resolve_their_prototype_once() {
    let (store, live) = instanced_scene(200, 50);
    let scene = Scene::new(live.stage(), &store);
    let world = store.path("/World");
    let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
    let bound = cache.world_bound(&scene, world).unwrap().aligned_range();
    assert_eq!(bound.min, [-1.0, -1.0, -1.0]);
    assert_eq!(bound.max, [50.0, 200.0, 1.0]);
    // `/World`, its 200 instances and the prototype's 50 cubes: OpenUSD's
    // `UsdGeomBBoxCache` resolves the same prims, and the prototype root.
    assert_eq!(cache.stats().computed, 1 + 200 + 50);
}

#[test]
fn prototype_edits_reach_every_instance() {
    let (mut store, mut live) = instanced_scene(3, 4);
    let world = store.path("/World");
    let size = store.tokens().intern("size");
    let target = EditTarget::for_layer(LayerId(1));
    let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
    let check = |cache: &mut BoundsCache, live: &LiveStage, store: &InMemoryStore| {
        let scene = Scene::new(live.stage(), store);
        let mut fresh = BoundsCache::new(Time::Default, BoundsOptions::default());
        for text in [
            "/World",
            "/World/I0",
            "/World/I1",
            "/World/I2",
            "/World/I2/Cube3",
        ] {
            let Some(prim) = live.stage().view(store).prim(text) else {
                continue;
            };
            let path = prim.path();
            assert_eq!(
                cache.world_bound(&scene, path),
                fresh.world_bound(&scene, path),
                "{text}"
            );
        }
    };
    cache
        .world_bound(&Scene::new(live.stage(), &store), world)
        .unwrap();
    // The prototype's source changes: every instance's bound follows.
    let cube = store.path("/Asset/Cube3");
    let mut edit = Transaction::new();
    edit.set_default(
        target.property(PropertyPath::new(cube, size)),
        Value::Double(10.0),
    );
    let applied = live.apply(&mut store, &edit).unwrap();
    cache.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    check(&mut cache, &live, &store);
    // Invalidating one occurrence evicts every instance placed from it.
    let mut edit = Transaction::new();
    edit.set_default(
        target.property(PropertyPath::new(cube, size)),
        Value::Double(6.0),
    );
    live.apply(&mut store, &edit).unwrap();
    cache.invalidate(
        &Scene::new(live.stage(), &store),
        store.path("/World/I0/Cube3"),
    );
    check(&mut cache, &live, &store);
    // The first instance, whose subtree the prototype is resolved from, is
    // removed: the others resolve from the next.
    let first = store.path("/World/I0");
    let mut edit = Transaction::new();
    edit.remove_spec(target.prim(first));
    let removed = live.apply(&mut store, &edit).unwrap();
    cache.apply_changes(&Scene::new(live.stage(), &store), &removed.changes);
    check(&mut cache, &live, &store);
    let mut edit = Transaction::new();
    edit.set_default(
        target.property(PropertyPath::new(cube, size)),
        Value::Double(4.0),
    );
    let applied = live.apply(&mut store, &edit).unwrap();
    cache.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    check(&mut cache, &live, &store);
    // One instance stops being instanceable; it now resolves its own
    // subtree, and the rest still share.
    let second = store.path("/World/I1");
    let mut edit = Transaction::new();
    edit.set_instanceable(target.prim(second), false);
    let applied = live.apply(&mut store, &edit).unwrap();
    cache.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    check(&mut cache, &live, &store);
    let restored = live.apply(&mut store, &removed.inverse).unwrap();
    cache.apply_changes(&Scene::new(live.stage(), &store), &restored.changes);
    check(&mut cache, &live, &store);
}

/// An instance a point instancer places is evicted with its prototype, and
/// so is the instancer: the fan-out from the prototype reaches both.
#[test]
fn prototype_edits_reach_instancers_placing_instances() {
    let text = r#"#usda 1.0
def Xform "Asset" {
    def Cube "Cube" {
        double size = 2
    }
}
def Xform "A" (
    instanceable = true
    references = </Asset>
) {
}
def Xform "B" (
    instanceable = true
    references = </Asset>
) {
}
def PointInstancer "Scatter" {
    rel prototypes = </B>
    int[] protoIndices = [0]
    point3f[] positions = [(0, 0, 0)]
}
"#;
    let mut store = InMemoryStore::default();
    let read = layerstack_io::usda::read_usda(
        text,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    );
    assert!(read.diagnostics().next().is_none());
    store.insert_layer(read.emitted.layer);
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let scatter = store.path("/Scatter");
    let cube = store.path("/Asset/Cube");
    let size = store.tokens().intern("size");
    let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
    let bound = |cache: &mut BoundsCache, live: &LiveStage, store: &InMemoryStore| {
        cache
            .world_bound(&Scene::new(live.stage(), store), scatter)
            .unwrap()
            .aligned_range()
    };
    assert_eq!(bound(&mut cache, &live, &store).max, [1.0; 3]);
    let mut edit = Transaction::new();
    edit.set_default(
        EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(cube, size)),
        Value::Double(10.0),
    );
    live.apply(&mut store, &edit).unwrap();
    // Invalidate the occurrence the prototype is resolved from, as a host
    // that edited the asset would.
    cache.invalidate(&Scene::new(live.stage(), &store), store.path("/A/Cube"));
    assert_eq!(bound(&mut cache, &live, &store).max, [5.0; 3]);
}

#[test]
fn point_instance_bounds_match_cpp() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("../../fixtures/instance_bounds/oracle.json")).unwrap();
    let mut loaded = load_entry_usda(
        &workspace_root().join("layerstack_conformance/fixtures/instance_bounds/scene.usda"),
    );
    let stage_options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(loaded.store.tokens()))),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, stage_options);
    let instancers: Vec<_> = oracle
        .instancers
        .iter()
        .map(|r| loaded.store.path(&r.instancer))
        .collect();
    let ancestors = [
        ("/World", loaded.store.path("/World")),
        ("/", loaded.store.path("/")),
    ];
    let scene = Scene::new(&stage, &loaded.store);
    let mut wrong_side = 0;
    for (record, instancer) in oracle.instancers.iter().zip(instancers) {
        let options = BoundsOptions {
            included_purposes: record
                .purposes
                .iter()
                .map(|p| ImageablePurpose::from_token(p))
                .collect(),
            ..BoundsOptions::default()
        };
        let mut cache = BoundsCache::new(record.time.map_or(Time::Default, Time::at), options);
        let indices = &record.indices;
        let Some(bounds) = &record.bounds else {
            // OpenUSD refuses an instancer whose prototype indices are out
            // of range: so does every space here.
            for result in [
                cache.point_instance_world_bounds(&scene, instancer, indices),
                cache.point_instance_local_bounds(&scene, instancer, indices),
                cache.point_instance_untransformed_bounds(&scene, instancer, indices),
                cache.point_instance_relative_bounds(&scene, instancer, indices, ancestors[0].1),
            ] {
                assert!(
                    matches!(
                        result,
                        Err(BoundsError::InvalidPointInstancer {
                            source: PointInstancerError::InvalidPrototypeIndex { .. },
                            ..
                        })
                    ),
                    "{result:?}"
                );
            }
            continue;
        };
        for (space, expected) in bounds {
            let actual = match space.as_str() {
                "world" => cache.point_instance_world_bounds(&scene, instancer, indices),
                "local" => cache.point_instance_local_bounds(&scene, instancer, indices),
                "untransformed" => {
                    cache.point_instance_untransformed_bounds(&scene, instancer, indices)
                }
                _ => {
                    let (kind, ancestor) = space.split_once(':').unwrap();
                    let target = ancestors.iter().find(|(p, _)| *p == ancestor).unwrap().1;
                    let actual =
                        cache.point_instance_relative_bounds(&scene, instancer, indices, target);
                    if kind == "relative_cpp" {
                        // OpenUSD multiplies the ancestor's inverse on the
                        // wrong side; that differs where the transforms do
                        // not commute, as under `/World`'s rotation.
                        let actual = actual.unwrap();
                        wrong_side += usize::from(
                            actual
                                .iter()
                                .zip(expected)
                                .any(|(a, e)| (a.matrix[3][0] - e.matrix[3][0]).abs() > 1e-6),
                        );
                        continue;
                    }
                    actual
                }
            }
            .unwrap();
            assert_eq!(actual.len(), expected.len());
            for (i, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
                let context = format!(
                    "{} {space} #{i} of {indices:?} time={:?} {:?}",
                    record.instancer, record.time, record.purposes
                );
                compare(actual, expected, &context);
            }
        }
    }
    assert!(wrong_side > 0, "the oracle shows OpenUSD's relative bounds");
}

#[test]
fn point_instance_queries_refuse_what_they_cannot_place() {
    let mut loaded = load_entry_usda(
        &workspace_root().join("layerstack_conformance/fixtures/instance_bounds/scene.usda"),
    );
    let stage_options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(loaded.store.tokens()))),
        ..StageOptions::default()
    };
    let instancer = loaded.store.path("/World/PI");
    let world = loaded.store.path("/World");
    let missing = loaded.store.path("/World/Missing");
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, stage_options);
    let scene = Scene::new(&stage, &loaded.store);
    let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
    // OpenUSD reads past the end of `protoIndices` here.
    assert_eq!(
        cache.point_instance_world_bounds(&scene, instancer, &[0, 6]),
        Err(BoundsError::InstanceOutOfRange {
            instancer,
            instance: 6,
            count: 6
        })
    );
    assert_eq!(
        cache.point_instance_world_bounds(&scene, world, &[0]),
        Err(BoundsError::NotPointInstancer(world))
    );
    assert_eq!(
        cache.point_instance_world_bounds(&scene, missing, &[0]),
        Err(BoundsError::MissingPrim(missing))
    );
    assert_eq!(
        cache.point_instance_relative_bounds(&scene, instancer, &[0], missing),
        Err(BoundsError::MissingPrim(missing))
    );
    // Each prototype's bound is computed once, whatever the instance count;
    // asking again computes nothing.
    let all: Vec<usize> = (0..6).chain(0..6).collect();
    cache
        .point_instance_world_bounds(&scene, instancer, &all)
        .unwrap();
    let computed = cache.stats().computed;
    cache
        .point_instance_untransformed_bounds(&scene, instancer, &all)
        .unwrap();
    assert_eq!(cache.stats().computed, computed);
}

/// Per-instance bounds read only what places the requested instances, as
/// OpenUSD's do: `ids` of another length, or a prototype target that is a
/// property or names no prim, refuse only the instances that use it.
#[test]
fn point_instance_queries_read_only_what_they_place() {
    let oracle = oracle();
    let (loaded, stage) = load_case("instance_validation");
    let scene = Scene::new(&stage, &loaded.store);
    let mut cache = BoundsCache::new(Time::Default, BoundsOptions::default());
    for case in &oracle.instance_cases {
        let instancer = loaded.store.path(&case.instancer);
        let context = format!("{} {:?}", case.instancer, case.indices);
        let actual = cache.point_instance_world_bounds(&scene, instancer, &case.indices);
        match &case.world {
            Some(expected) => {
                let actual = actual.unwrap_or_else(|error| panic!("{context}: {error:?}"));
                assert_eq!(actual.len(), expected.len(), "{context}");
                for (actual, expected) in actual.into_iter().zip(expected) {
                    compare(actual, expected, &context);
                }
            }
            None => assert!(actual.is_err(), "{context}: {actual:?}"),
        }
    }
}

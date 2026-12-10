// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Coordinate-system bindings with inheritance against OpenUSD.
//!
//! `scripts/coord_sys_oracle.py` records, for every prim of
//! `fixtures/coord_sys/scene.usda`, C++ `GetLocalBindingsForPrim`,
//! `FindBindingsWithInheritanceForPrim` and `FindBindingWithInheritance`
//! for each name. The scene overrides an inherited name, blocks one (which
//! is then inherited from further up), authors a relationship without its
//! applied instance, applies an instance without a relationship and binds
//! through a forwarding relationship. One `CoordSysCache` answers every
//! prim in traversal order and a fresh one answers each prim alone.
//!
//! `scripts/coord_sys_non_applied_oracle.py` records C++'s deprecated
//! `FindBindingsWithInheritance`, `GetLocalBindings` and `HasLocalBindings`,
//! which also read plain `coordSys:<name>` relationships, for every prim of
//! `fixtures/coord_sys/non_applied.usda` under each value of
//! `USD_SHADE_COORD_SYS_IS_MULTI_APPLY`, with the deprecation warnings
//! each prim's reads raise; the tests read them with each `CoordSysMode`
//! and check that a warning is raised exactly where a binding is
//! non-applied.

use crate::support::schema_scene as support;

use std::collections::BTreeMap;

use layerstack::{EditTarget, LayerId, ListOp, TargetPath, Transaction};
use layerstack_schemas::usd_shade::CoordSysApi;
use layerstack_schemas::{
    CoordSysBinding, CoordSysBindingForm, CoordSysCache, CoordSysMode, Scene, SchemaEdit,
    coord_sys_api_instance_name, has_local_coord_sys_bindings, local_coord_sys_bindings,
};
use serde::Deserialize;

const ORACLE: &str = include_str!("../../fixtures/coord_sys/oracle.json");
const SCENE: &str = include_str!("../../fixtures/coord_sys/scene.usda");
const NON_APPLIED_ORACLE: &str = include_str!("../../fixtures/coord_sys/non_applied_oracle.json");
const NON_APPLIED_SCENE: &str = include_str!("../../fixtures/coord_sys/non_applied.usda");

#[derive(Debug, Deserialize, PartialEq)]
struct Binding {
    name: String,
    relationship: String,
    target: String,
}

#[derive(Deserialize)]
struct Prim {
    local: Vec<Binding>,
    inherited: Vec<Binding>,
    find: BTreeMap<String, Option<Binding>>,
}

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    prims: BTreeMap<String, Prim>,
}

/// One prim's reads under one value of `USD_SHADE_COORD_SYS_IS_MULTI_APPLY`.
#[derive(Deserialize)]
struct ModeReads {
    inherited: Vec<Binding>,
    local: Vec<Binding>,
    has_local: bool,
    /// Deprecation warnings each read raised.
    warnings: Warnings,
}

/// Deprecation warnings by the read that raised them.
#[derive(Debug, Deserialize, PartialEq)]
struct Warnings {
    inherited: usize,
    local: usize,
    has_local: usize,
}

#[derive(Deserialize)]
struct NonAppliedOracle {
    openusd_version: String,
    /// Prim reads by setting value (`True`, `Warn`, `False`) and path.
    modes: BTreeMap<String, BTreeMap<String, ModeReads>>,
    /// `IsCoordSysAPIPath` by property name.
    api_paths: BTreeMap<String, bool>,
    /// `GetCoordSysRelationshipName("paint")`.
    relationship_name: String,
}

fn record(store: &layerstack::InMemoryStore, binding: &CoordSysBinding) -> Binding {
    Binding {
        // C++ names a binding by its relationship's base name.
        name: binding.base_name(),
        relationship: binding
            .relationship
            .display(store.paths(), store.tokens())
            .to_string(),
        target: binding
            .target
            .display(store.paths(), store.tokens())
            .to_string(),
    }
}

#[test]
fn coord_sys_bindings_match_openusd() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    let (store, live) = support::scene(SCENE);
    let scene = Scene::new(live.stage(), &store);
    let mut shared = CoordSysCache::with_mode(CoordSysMode::MultiApply);
    for (path, expected) in &oracle.prims {
        let prim = store.path(path);
        let local: Vec<_> = local_coord_sys_bindings(&scene, prim, CoordSysMode::MultiApply)
            .iter()
            .map(|b| record(&store, b))
            .collect();
        assert_eq!(local, expected.local, "{path} local");
        for cache in [
            &mut shared,
            &mut CoordSysCache::with_mode(CoordSysMode::MultiApply),
        ] {
            let inherited: Vec<_> = cache
                .bindings(&scene, prim)
                .iter()
                .map(|b| record(&store, b))
                .collect();
            assert_eq!(inherited, expected.inherited, "{path} inherited");
            for (name, found) in &expected.find {
                let binding = cache
                    .binding(&scene, prim, name)
                    .map(|b| record(&store, &b));
                assert_eq!(binding.as_ref(), found.as_ref(), "{path} {name}");
            }
        }
    }
    assert!(shared.stats().hits > 0, "ancestors are shared");
}

/// Blocking an ancestor's binding and invalidating that ancestor lets its
/// descendants inherit the name from further up.
#[test]
fn coord_sys_cache_follows_invalidation() {
    let (mut store, mut live) = support::scene(SCENE);
    let model = store.path("/World/Model");
    let paint = store.path("/World/Model/Paint");
    let leaf = store.path("/World/Model/Geom/Box");
    let mut cache = CoordSysCache::new();
    let found = cache
        .binding(&Scene::new(live.stage(), &store), leaf, "paintSpace")
        .map(|binding| binding.target.prim_path());
    assert_eq!(found, Some(paint));
    let mut transaction = Transaction::new();
    transaction.set_targets(
        EditTarget::for_layer(LayerId(1))
            .property(store.property_path("/World/Model.coordSys:paintSpace:binding")),
        ListOp::explicit(Vec::new()),
    );
    live.apply(&mut store, &transaction).unwrap();
    let scene = Scene::new(live.stage(), &store);
    assert!(
        cache.binding(&scene, leaf, "paintSpace").is_some(),
        "held until invalidated"
    );
    cache.invalidate(&scene, model);
    assert_eq!(cache.binding(&scene, leaf, "paintSpace"), None);
}

/// The mode that reads as `USD_SHADE_COORD_SYS_IS_MULTI_APPLY=value` does.
fn mode(value: &str) -> CoordSysMode {
    match value {
        "True" => CoordSysMode::MultiApply,
        "Warn" => CoordSysMode::Fallback,
        "False" => CoordSysMode::NonApplied,
        other => panic!("unknown setting {other}"),
    }
}

/// Whether every binding is non-applied and there is one: where C++ warns.
fn non_applied(bindings: &[CoordSysBinding]) -> bool {
    !bindings.is_empty()
        && bindings
            .iter()
            .all(|binding| binding.form == CoordSysBindingForm::NonApplied)
}

#[test]
fn non_applied_coord_sys_bindings_match_openusd() {
    let oracle: NonAppliedOracle = serde_json::from_str(NON_APPLIED_ORACLE).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    let (store, live) = support::scene(NON_APPLIED_SCENE);
    let scene = Scene::new(live.stage(), &store);
    assert_eq!(oracle.modes.len(), 3);
    for (value, prims) in &oracle.modes {
        let mode = mode(value);
        let mut shared = CoordSysCache::with_mode(mode);
        assert_eq!(shared.mode(), mode);
        for (path, expected) in prims {
            let prim = store.path(path);
            let local = local_coord_sys_bindings(&scene, prim, mode);
            let records: Vec<_> = local.iter().map(|b| record(&store, b)).collect();
            assert_eq!(records, expected.local, "{value} {path} local");
            let has_local = has_local_coord_sys_bindings(&scene, prim, mode);
            assert_eq!(has_local, expected.has_local, "{value} {path} has local");
            let mut inherited = Vec::new();
            for cache in [&mut shared, &mut CoordSysCache::with_mode(mode)] {
                inherited = cache.bindings(&scene, prim).to_vec();
                let records: Vec<_> = inherited.iter().map(|b| record(&store, b)).collect();
                assert_eq!(records, expected.inherited, "{value} {path} inherited");
                for binding in &inherited {
                    assert_eq!(
                        cache.binding(&scene, prim, &binding.name).as_ref(),
                        Some(binding),
                        "{value} {path} {}",
                        binding.name
                    );
                }
            }
            // C++ warns only under `Warn`, once for each read that falls
            // back to the non-applied form and finds something: a binding
            // list of non-applied bindings, or a non-applied relationship,
            // with targets or not.
            let fallback = mode == CoordSysMode::Fallback;
            let warned = Warnings {
                inherited: usize::from(fallback && non_applied(&inherited)),
                local: usize::from(fallback && non_applied(&local)),
                has_local: usize::from(
                    fallback
                        && has_local
                        && !has_local_coord_sys_bindings(&scene, prim, CoordSysMode::MultiApply),
                ),
            };
            assert_eq!(warned, expected.warnings, "{value} {path} warnings");
        }
        assert!(shared.stats().hits > 0, "ancestors are shared");
    }
}

#[test]
fn coord_sys_api_paths_match_openusd() {
    let oracle: NonAppliedOracle = serde_json::from_str(NON_APPLIED_ORACLE).unwrap();
    for (name, expected) in &oracle.api_paths {
        let instance = coord_sys_api_instance_name(name);
        assert_eq!(instance.is_some(), *expected, "{name:?}");
        if let Some(instance) = instance {
            assert_eq!(format!("coordSys:{instance}"), *name, "{name:?}");
        }
    }
    assert_eq!(
        CoordSysBindingForm::NonApplied.relationship_name("paint"),
        oracle.relationship_name
    );
    assert_eq!(
        CoordSysBindingForm::MultiApply.relationship_name("paint"),
        "coordSys:paint:binding"
    );
}

/// Retargeting a non-applied binding and invalidating its prim changes what
/// descendants inherit; binding any name through `CoordSysAPI` there then
/// hides every non-applied binding below it, as C++'s fallback does.
/// Reordering properties reorders the non-applied bindings, so the first of
/// a repeated name changes. A path that names no prim binds nothing.
#[test]
fn coord_sys_cache_follows_non_applied_invalidation() {
    let (mut store, mut live) = support::scene(NON_APPLIED_SCENE);
    let plain = store.path("/Plain");
    let child = store.path("/Plain/Child");
    let missing = store.path("/Plain/Missing");
    let space = |store: &layerstack::InMemoryStore, path: &str| TargetPath::Prim(store.path(path));
    let mut cache = CoordSysCache::new();
    let scene = Scene::new(live.stage(), &store);
    assert!(cache.bindings(&scene, missing).is_empty(), "no prim");
    assert!(cache.binding(&scene, missing, "paint").is_none());

    // `/Repeated` binds `paint` three times; property order picks the
    // first, `coordSys:a:paint`, until `reorder properties` puts
    // `coordSys:zz:paint` before it (C++ reads `/Spaces/C` then).
    let repeated = store.path("/Repeated");
    let paint = |cache: &mut CoordSysCache,
                 live: &layerstack::LiveStage,
                 store: &layerstack::InMemoryStore| {
        let scene = Scene::new(live.stage(), store);
        cache.binding(&scene, repeated, "paint").map(|b| b.target)
    };
    assert_eq!(
        paint(&mut cache, &live, &store),
        Some(space(&store, "/Spaces/A"))
    );
    let mut transaction = Transaction::new();
    let first = store.tokens().intern("coordSys:zz:paint");
    transaction.set_property_order(
        EditTarget::for_layer(LayerId(1)).prim(repeated),
        vec![first],
    );
    live.apply(&mut store, &transaction).unwrap();
    cache.invalidate(&Scene::new(live.stage(), &store), repeated);
    assert_eq!(
        paint(&mut cache, &live, &store),
        Some(space(&store, "/Spaces/C"))
    );

    let found = cache.binding(&Scene::new(live.stage(), &store), child, "paint");
    let found = found.expect("the non-applied binding");
    assert_eq!(found.form, CoordSysBindingForm::NonApplied);
    assert_eq!(found.target, space(&store, "/Spaces/A"));

    let mut transaction = Transaction::new();
    transaction.set_targets(
        EditTarget::for_layer(LayerId(1)).property(store.property_path("/Plain.coordSys:paint")),
        ListOp::explicit(vec![space(&store, "/Spaces/B")]),
    );
    live.apply(&mut store, &transaction).unwrap();
    let scene = Scene::new(live.stage(), &store);
    let held = cache.binding(&scene, child, "paint").map(|b| b.target);
    assert_eq!(
        held,
        Some(space(&store, "/Spaces/A")),
        "held until invalidated"
    );
    cache.invalidate(&scene, plain);
    let found = cache.binding(&scene, child, "paint").map(|b| b.target);
    assert_eq!(found, Some(space(&store, "/Spaces/B")));

    let target = space(&store, "/Spaces/C");
    let mut edit =
        SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
    CoordSysApi::apply(&mut edit, plain, "other")
        .unwrap()
        .bind(&mut edit, target);
    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
    let scene = Scene::new(live.stage(), &store);
    cache.invalidate(&scene, plain);
    let bindings = cache.bindings(&scene, child);
    assert_eq!(bindings, CoordSysCache::new().bindings(&scene, child));
    let names: Vec<_> = bindings
        .iter()
        .map(|binding| (&*binding.name, binding.form))
        .collect();
    assert_eq!(names, [("other", CoordSysBindingForm::MultiApply)]);
}

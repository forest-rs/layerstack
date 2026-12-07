// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::sync::Arc;
use alloc::vec;

use super::*;
use crate::{
    FieldValue, HashMap, Layer, LayerOffset, PrimSpec, PropertySpec, Reference, SublayerEntry,
    Value,
    doc::InMemoryStore,
    interner::TokenId,
    path::{Path, PropertyPath},
};

#[test]
fn identity_and_remapped_source_sites_can_share_a_destination_or_a_source() {
    let store = InMemoryStore::default();
    let (a, b) = (store.path("/A"), store.path("/B"));
    let mut sources = LayerSources::default();
    let prims = |sources: &LayerSources, site| {
        let mut prims: Vec<_> = sources.prims(site).copied().collect();
        prims.sort_unstable();
        prims
    };
    sources.replace(a, SmallVec::from_slice(&[a]));
    sources.replace(b, SmallVec::from_slice(&[a]));
    assert_eq!(prims(&sources, a), [a, b]);
    sources.replace(a, SmallVec::from_slice(&[a, b]));
    assert_eq!(prims(&sources, a), [a, b]);
    assert_eq!(prims(&sources, b), [a]);
    sources.replace(a, SmallVec::from_slice(&[a]));
    assert!(prims(&sources, b).is_empty());
    assert!(!sources.replace(a, SmallVec::new()));
    assert_eq!(prims(&sources, a), [b]);
}

fn p(store: &mut InMemoryStore, s: &str) -> PathId {
    let path = Path::parse_absolute(s, &store.tokens).expect("valid path");
    store.paths.intern(path)
}

/// An attribute spec authoring only the default `value`.
fn attr(value: i64) -> PropertySpec {
    PropertySpec::attribute().with_default(value)
}

/// Layer 1 references `/R` of layer 2 from `/A` and relocates `/A/B`
/// to `/A/C`; layer 2's `/R/B` authors `x = 1`.
fn relocated_scene(store: &mut InMemoryStore) -> (PathId, PathId, TokenId) {
    let field_x = store.tokens.intern("x");
    let (a, b, c) = (p(store, "/A"), p(store, "/A/B"), p(store, "/A/C"));
    let (r, r_b) = (p(store, "/R"), p(store, "/R/B"));
    let mut root = Layer::new(LayerId(1));
    *root.relocates_mut() = vec![crate::Relocate {
        source: b,
        target: Some(c),
    }];
    let mut referencing = PrimSpec::def();
    referencing.references.make_mut().explicit = Some(vec![Reference::new(LayerId(2), r)]);
    root.insert_prim(a, referencing);
    store.insert_layer(root);
    let mut referenced = Layer::new(LayerId(2));
    referenced.insert_prim(r, PrimSpec::def());
    let mut child = PrimSpec::def();
    child.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    referenced.insert_prim(r_b, child);
    store.insert_layer(referenced);
    (b, c, field_x)
}

#[test]
fn layer_contributor_sharing_survives_incremental_namespace_growth() {
    use crate::{EditTarget, Specifier};
    let mut store = InMemoryStore::default();
    let world = store.path("/World");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(world, PrimSpec::def());
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    for i in 0..32 {
        let child = store.path(&alloc::format!("/World/C{i}"));
        let mut transaction = Transaction::new();
        transaction.create_prim(
            EditTarget::for_layer(LayerId(1)).prim(child),
            Specifier::Def,
            None,
        );
        live.apply(&mut store, &transaction).unwrap();
        assert!(live.stage().has_prim(child));
        let storage = live.layer_dependency_storage();
        assert_eq!(storage.unique_layer_sets, 1);
        assert_eq!(storage.physical_layer_references, 1);
        assert_eq!(storage.logical_layer_references, storage.prims);
    }
    let fresh = Stage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            with_dependencies: true,
            ..Default::default()
        },
    );
    assert_eq!(
        live.layer_dependency_storage(),
        fresh.layer_dependency_storage().unwrap()
    );
}

/// Asserts that `live` composes what a fresh composition of `store`
/// does: every prim, its prim stack, its children and `value`.
fn assert_fresh(live: &LiveStage, store: &mut InMemoryStore, value: TokenId) {
    let fresh = Stage::compose(store, LayerId(1), StageOptions::default());
    let mut prims: Vec<_> = fresh.prim_paths().collect();
    let mut live_prims: Vec<_> = live.stage().prim_paths().collect();
    prims.sort_unstable();
    live_prims.sort_unstable();
    assert_eq!(live_prims, prims);
    for prim in prims {
        assert_eq!(
            live.stage().prim_stack(prim),
            fresh.prim_stack(prim),
            "{prim:?}"
        );
        assert_eq!(
            live.stage().children_of(prim),
            fresh.children_of(prim),
            "{prim:?}"
        );
        let property = PropertyPath::new(prim, value);
        assert_eq!(
            live.stage().resolve_field_path(property).map(|r| r.value),
            fresh.resolve_field_path(property).map(|r| r.value),
            "{prim:?}"
        );
    }
}

/// Authoring at a deep prim creates an inert `over` for each ancestor
/// the layer has no spec for; those change the ancestors' spec stacks,
/// not their namespace, so only the edited prim's subtree recomposes.
///
/// Spec: AOUSD Core §10 (namespace composition), §10.3.2.5 (variant
/// selections). OpenUSD treats an added inert prim spec as a spec stack
/// change of that prim (`PcpChanges::DidChange`).
#[test]
fn authoring_beneath_referenced_ancestors_recomposes_only_the_edited_subtree() {
    use crate::{EditTarget, VariantSetSpec, VariantSpec};
    let mut store = InMemoryStore::default();
    let value = store.tokens.intern("value");
    let look = store.tokens.intern("look");
    let (a, b) = (store.tokens.intern("a"), store.tokens.intern("b"));
    let set = p(&mut store, "/Set");
    let mut asset = Layer::new(LayerId(2));
    let names = ["Other", "Model", "Last"];
    let children: Vec<_> = names.iter().map(|n| store.tokens.intern(n)).collect();
    asset.insert_prim(
        set,
        PrimSpec::def().with_children(vec![
            store.tokens.intern("Tier"),
            store.tokens.intern("Side"),
        ]),
    );
    let tier = p(&mut store, "/Set/Tier");
    asset.insert_prim(tier, PrimSpec::def().with_children(children));
    for name in ["Other", "Last"] {
        let path = p(&mut store, &alloc::format!("/Set/Tier/{name}"));
        asset.insert_prim(path, PrimSpec::def().with_property(value, attr(0)));
    }
    let side = p(&mut store, "/Set/Side");
    asset.insert_prim(side, PrimSpec::def().with_property(value, attr(0)));
    let model = p(&mut store, "/Set/Tier/Model");
    let branch = |v: i64| VariantSpec {
        properties: vec![crate::property::PropertyEntry {
            name: value,
            spec: Arc::new(attr(v)),
        }],
        ..VariantSpec::default()
    };
    let mut spec = PrimSpec::def();
    spec.rare_mut().variant_sets.insert(
        look,
        VariantSetSpec {
            variants: [(a, branch(1)), (b, branch(2))].into_iter().collect(),
        },
    );
    spec.rare_mut()
        .variant_set_names
        .make_mut()
        .prepend
        .push(look);
    spec.rare_mut().variant_selections.insert(look, a);
    asset.insert_prim(model, spec);
    store.insert_layer(asset);
    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        set,
        PrimSpec::def().with_reference(Reference::with_asset(LayerId(2), set, "asset.usda")),
    );
    store.insert_layer(root);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    let mut edit = Transaction::new();
    edit.set_variant_selection(EditTarget::for_layer(LayerId(1)).prim(model), look, Some(b));
    let applied = live.apply(&mut store, &edit).unwrap();
    assert!(
        store.layers[&LayerId(1)].prims.contains_key(&tier),
        "an over supports /Set/Tier/Model"
    );
    let work = live.recomposition_work();
    assert!(!work.full_rebuild, "{work:?}");
    for sibling in ["/Set/Side", "/Set/Tier/Other", "/Set/Tier/Last"] {
        let sibling = p(&mut store, sibling);
        assert!(
            !applied.recomposed.contains(&sibling),
            "{sibling:?} in {:?}",
            applied.recomposed
        );
    }
    assert_eq!(applied.changes.resynced, [model]);
    assert_eq!(applied.changes.changed_info_only, [tier]);
    assert_fresh(&live, &mut store, value);
    // The stronger `over` lists only `Model`; the composed order stays
    // the weaker layer's, as in OpenUSD 26.11.
    let order: Vec<_> = names
        .iter()
        .map(|n| p(&mut store, &alloc::format!("/Set/Tier/{n}")))
        .collect();
    assert_eq!(live.stage().children_of(tier), Some(order.as_slice()));

    // Undoing removes the supporting `over` again.
    let undone = live.apply(&mut store, &applied.inverse).unwrap();
    assert!(!store.layers[&LayerId(1)].prims.contains_key(&tier));
    assert!(!live.recomposition_work().full_rebuild);
    for sibling in ["/Set/Side", "/Set/Tier/Other", "/Set/Tier/Last"] {
        let sibling = p(&mut store, sibling);
        assert!(
            !undone.recomposed.contains(&sibling),
            "{sibling:?} in {:?}",
            undone.recomposed
        );
    }
    assert_fresh(&live, &mut store, value);
}

#[test]
fn relocated_opinion_edits_recompose_the_relocated_prim() {
    // Spec: AOUSD Core §10.3.2.6. `/A/C` reads `/R/B` through the
    // relocation; an edit there recomposes it in scope.
    let mut store = InMemoryStore::default();
    let (_, c, field_x) = relocated_scene(&mut store);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let r_b = p(&mut store, "/R/B");
    assert_eq!(live.composed_prims_for_source(LayerId(2), r_b, &store), [c]);

    let spec = store
        .layers
        .get_mut(&LayerId(2))
        .and_then(|layer| layer.prims.get_mut(&r_b))
        .expect("spec");
    spec.set_field(field_x, FieldValue::Value(Value::Int64(2)));
    live.notify_layer_prim_edits(LayerId(2), &[r_b]);
    assert_eq!(live.recompose(&mut store), [c]);
    assert_eq!(
        live.stage().resolve_field(c, field_x).map(|r| r.value),
        Some(Value::Int64(2))
    );
}

#[test]
fn relocates_edits_rebuild_stages_holding_the_layer() {
    let mut store = InMemoryStore::default();
    let (b, c, _) = relocated_scene(&mut store);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert!(live.stage().has_prim(c) && !live.stage().has_prim(b));

    store
        .layers
        .get_mut(&LayerId(1))
        .expect("root layer")
        .clear_relocates();
    // No composed layer stack holds layer 3.
    live.notify_relocates_edit(LayerId(3));
    assert!(live.recompose(&mut store).is_empty());

    live.notify_relocates_edit(LayerId(1));
    live.recompose(&mut store);
    assert!(live.stage().has_prim(b) && !live.stage().has_prim(c));
}

/// Relocates cleared through the crate-internal fields and `touch` are
/// found by polling, which rebuilds the namespace they moved.
#[test]
fn polled_relocates_edit_rebuilds_namespace() {
    let mut store = InMemoryStore::default();
    let (b, c, field_x) = relocated_scene(&mut store);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let root = store.layers.get_mut(&LayerId(1)).expect("root layer");
    root.clear_relocates();
    root.touch();
    assert_eq!(live.notify_changed_layers(&store), [LayerId(1)]);
    live.recompose(&mut store);
    assert!(live.stage().has_prim(b) && !live.stage().has_prim(c));
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

/// Edits through `Layer` methods move generations, which
/// `notify_changed_layers` turns into layer notifications; writes into
/// the crate-internal fields are not seen.
#[test]
fn changed_layers_are_found_by_generation() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let (a, b) = (p(&mut store, "/A"), p(&mut store, "/B"));
    let mut root = Layer::new(LayerId(1));
    root.sublayers.push(SublayerEntry::new(LayerId(2)));
    root.insert_prim(a, PrimSpec::def().with_property(field_x, attr(1)));
    store.insert_layer(root);
    let mut sub = Layer::new(LayerId(2));
    sub.insert_prim(b, PrimSpec::def().with_property(field_x, attr(1)));
    store.insert_layer(sub);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(live.notify_changed_layers(&store), [], "nothing changed");

    let layer = store.layers.get_mut(&LayerId(2)).unwrap();
    layer.set_property(PropertyPath::new(b, field_x), attr(2));
    assert_eq!(live.notify_changed_layers(&store), [LayerId(2)]);
    assert_eq!(
        live.recompose(&mut store),
        [b],
        "the layer's prims recompose"
    );
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_eq!(live.notify_changed_layers(&store), [], "reported once");

    let layer = store.layers.get_mut(&LayerId(1)).unwrap();
    Arc::make_mut(&mut layer.prims.get_mut(&a).unwrap().properties[0].spec).default =
        Some(Value::Int64(3));
    assert_eq!(
        live.notify_changed_layers(&store),
        [],
        "a field write moves no generation"
    );
    layer_touch(&mut store, LayerId(1));
    assert_eq!(live.notify_changed_layers(&store), [LayerId(1)]);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

/// A scene whose root layer has an empty sublayer (3) and references
/// `/Rock` of an asset layer (2) at `/World/Rock`, and the live stage
/// composed from it.
fn rock_scene() -> (InMemoryStore, LiveStage, TokenId) {
    let mut store = InMemoryStore::default();
    let size = store.tokens.intern("size");
    let (world, world_rock, rock) = (
        p(&mut store, "/World"),
        p(&mut store, "/World/Rock"),
        p(&mut store, "/Rock"),
    );
    let (world_name, rock_name) = (store.tokens.intern("World"), store.tokens.intern("Rock"));
    let root_path = p(&mut store, "/");
    let mut root = Layer::new(LayerId(1));
    root.sublayers.push(SublayerEntry::new(LayerId(3)));
    root.insert_prim(
        root_path,
        PrimSpec::default().with_children(vec![world_name]),
    );
    root.insert_prim(world, PrimSpec::def().with_children(vec![rock_name]));
    root.insert_prim(
        world_rock,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), rock)),
    );
    store.insert_layer(root);
    let mut asset = Layer::new(LayerId(2));
    asset.insert_prim(rock, PrimSpec::def().with_property(size, attr(1)));
    store.insert_layer(asset);
    store.insert_layer(Layer::new(LayerId(3)));
    let live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    (store, live, size)
}

/// Polls, recomposes and checks the stage against a fresh composition.
fn poll(live: &mut LiveStage, store: &mut InMemoryStore, expected: &[LayerId], size: TokenId) {
    assert_eq!(live.notify_changed_layers(store), expected);
    live.recompose(store);
    assert_matches_fresh(live, store, &[size]);
    assert_eq!(live.notify_changed_layers(store), [], "reported once");
}

/// A prim spec added to a referenced layer adds a composed prim: the
/// poll rebuilds the namespace, not only the prims drawing on the
/// layer.
#[test]
fn polled_spec_insertion_rebuilds_namespace() {
    let (mut store, mut live, size) = rock_scene();
    let pebble = p(&mut store, "/Rock/Pebble");
    let pebble_name = store.tokens.intern("Pebble");
    let rock = p(&mut store, "/Rock");
    let asset = store.layers.get_mut(&LayerId(2)).unwrap();
    asset.insert_prim(pebble, PrimSpec::def().with_property(size, attr(2)));
    asset
        .prims
        .get_mut(&rock)
        .unwrap()
        .authored_children
        .push(pebble_name);
    poll(&mut live, &mut store, &[LayerId(2)], size);
    let world_pebble = p(&mut store, "/World/Rock/Pebble");
    assert!(live.stage().has_prim(world_pebble));
}

/// A prim spec removed, through the crate-internal fields and `touch`,
/// removes its composed prim.
#[test]
fn polled_spec_removal_rebuilds_namespace() {
    let (mut store, mut live, size) = rock_scene();
    let world_rock = p(&mut store, "/World/Rock");
    let rock_name = store.tokens.intern("Rock");
    let world = p(&mut store, "/World");
    let root = store.layers.get_mut(&LayerId(1)).unwrap();
    root.prims.remove(&world_rock);
    root.prims
        .get_mut(&world)
        .unwrap()
        .authored_children
        .retain(|c| *c != rock_name);
    root.touch();
    poll(&mut live, &mut store, &[LayerId(1)], size);
    assert!(!live.stage().has_prim(world_rock));
}

/// A reference retargeted by replacing the prim spec that authors it
/// changes the arc, and the prim's opinions follow it.
#[test]
fn polled_arc_change_recomposes_through_the_new_target() {
    let (mut store, mut live, size) = rock_scene();
    let (world_rock, boulder) = (p(&mut store, "/World/Rock"), p(&mut store, "/Boulder"));
    let asset = store.layers.get_mut(&LayerId(2)).unwrap();
    asset.insert_prim(boulder, PrimSpec::def().with_property(size, attr(5)));
    store.layers.get_mut(&LayerId(1)).unwrap().insert_prim(
        world_rock,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), boulder)),
    );
    poll(&mut live, &mut store, &[LayerId(1), LayerId(2)], size);
    let value = live
        .stage()
        .resolve_property_path(PropertyPath::new(world_rock, size))
        .unwrap()
        .value;
    assert_eq!(value, crate::ResolvedValue::Scalar(Value::Int64(5)));
}

/// A sublayer that is empty when the stage composes is still read by
/// it: a prim spec added there later is found.
#[test]
fn polled_initially_empty_sublayer_is_tracked() {
    let (mut store, mut live, size) = rock_scene();
    let (added, added_name) = (p(&mut store, "/Added"), store.tokens.intern("Added"));
    let root_path = p(&mut store, "/");
    let sub = store.layers.get_mut(&LayerId(3)).unwrap();
    sub.insert_prim(
        root_path,
        PrimSpec::default().with_children(vec![added_name]),
    );
    sub.insert_prim(added, PrimSpec::def().with_property(size, attr(3)));
    poll(&mut live, &mut store, &[LayerId(3)], size);
    assert!(live.stage().has_prim(added));
}

/// A layer a reference targets that the store does not hold yet is
/// tracked too, and its arrival rebuilds.
#[test]
fn polled_layer_arrival_rebuilds() {
    let (mut store, mut live, size) = rock_scene();
    let (world_rock, rock) = (p(&mut store, "/World/Rock"), p(&mut store, "/Rock"));
    let root = store.layers.get_mut(&LayerId(1)).unwrap();
    root.insert_prim(
        world_rock,
        PrimSpec::def()
            .with_reference(Reference::new(LayerId(2), rock))
            .with_reference(Reference::new(LayerId(4), rock)),
    );
    poll(&mut live, &mut store, &[LayerId(1)], size);
    let mut late = Layer::new(LayerId(4));
    late.insert_prim(rock, PrimSpec::def().with_property(size, attr(9)));
    store.insert_layer(late);
    poll(&mut live, &mut store, &[LayerId(4)], size);
}

/// A sublayer authored by asset path on a layer that is itself a
/// sublayer bound by asset path: the stage reads the layer stack as
/// the store binds it. Binding the nested path regathers the stage's
/// layer stack with it; an edit made then to the nested layer through
/// its methods is found by polling; muting the layer naming it drops
/// both. OpenUSD opens each sublayer as it computes the layer stack
/// (`PcpLayerStack::_BuildLayerStack`), AOUSD Core §10.3.1.
#[test]
fn a_nested_sublayer_by_asset_path_joins_the_layer_stack_once_bound() {
    let mut store = InMemoryStore::default();
    let size = store.tokens.intern("size");
    let ball = p(&mut store, "/Ball");
    let mut root = Layer::new(LayerId(1));
    root.sublayers.push(SublayerEntry::unresolved(
        "./sub.usda",
        LayerOffset::IDENTITY,
    ));
    root.insert_prim(ball, PrimSpec::def().with_property(size, attr(1)));
    store.insert_layer(root);
    let mut sub = Layer::new(LayerId(2));
    sub.sublayers.push(SublayerEntry::unresolved(
        "./deep/detail.usda",
        LayerOffset::IDENTITY,
    ));
    sub.insert_prim(ball, PrimSpec::over());
    store.insert_asset_layer(LayerId(1), "./sub.usda", LayerId(2));
    store.insert_layer(sub);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(live.stage().layer_stack(), [LayerId(1), LayerId(2)]);
    let anchors: Vec<(LayerId, &str)> = live
        .stage()
        .asset_requests()
        .iter()
        .map(|request| (request.anchor, request.asset_path.as_str()))
        .collect();
    assert_eq!(anchors, [(LayerId(2), "./deep/detail.usda")]);

    let tag = store.tokens.intern("tag");
    let mut detail = Layer::new(LayerId(3));
    detail.insert_prim(ball, PrimSpec::over().with_property(tag, attr(3)));
    store.insert_layer(detail);
    store.insert_asset_layer(LayerId(2), "./deep/detail.usda", LayerId(3));
    assert_eq!(live.notify_changed_layers(&store), [LayerId(2)]);
    live.recompose(&mut store);
    assert_eq!(
        live.stage().layer_stack(),
        [LayerId(1), LayerId(2), LayerId(3)]
    );
    assert!(live.stage().asset_requests().is_empty());
    assert_matches_fresh(&live, &mut store, &[size, tag]);
    let tag_value = |live: &LiveStage| {
        live.stage()
            .resolve_property_path(PropertyPath::new(ball, tag))
            .map(|resolved| resolved.value)
    };
    assert_eq!(
        tag_value(&live),
        Some(crate::ResolvedValue::Scalar(Value::Int64(3)))
    );

    let layer = store.layers.get_mut(&LayerId(3)).unwrap();
    layer.set_property(PropertyPath::new(ball, tag), attr(4));
    assert_eq!(live.notify_changed_layers(&store), [LayerId(3)]);
    assert_eq!(live.recompose(&mut store), [ball]);
    assert_eq!(
        tag_value(&live),
        Some(crate::ResolvedValue::Scalar(Value::Int64(4)))
    );
    assert_matches_fresh(&live, &mut store, &[size, tag]);

    assert_eq!(live.mute_layer(LayerId(2)), Ok(true));
    live.recompose(&mut store);
    assert_eq!(live.stage().layer_stack(), [LayerId(1)]);
    assert_eq!(tag_value(&live), None);
    assert_matches_fresh(&live, &mut store, &[size, tag]);
    assert!(live.unmute_layer(LayerId(2)));
    live.recompose(&mut store);
    assert_eq!(
        live.stage().layer_stack(),
        [LayerId(1), LayerId(2), LayerId(3)]
    );
    assert_matches_fresh(&live, &mut store, &[size, tag]);
}

fn layer_touch(store: &mut InMemoryStore, id: LayerId) {
    store.layers.get_mut(&id).unwrap().touch();
}

#[test]
fn live_stage_matches_full_compose() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim = p(&mut store, "/P");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut spec = PrimSpec::default();
    spec.set_field(field_x, FieldValue::Value(Value::Int64(42)));
    layer.insert_prim(prim, spec);
    store.insert_layer(layer);

    let live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let full = Stage::compose(&mut store, LayerId(1), StageOptions::default());

    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        full.resolve_field(prim, field_x).unwrap().value,
    );
}

#[test]
fn noop_recompose_returns_empty() {
    let mut store = InMemoryStore::default();
    let prim = p(&mut store, "/P");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    layer.insert_prim(prim, PrimSpec::default());
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let updated = live.recompose(&mut store);
    assert!(updated.is_empty(), "no changes should mean no updates");
}

#[test]
fn opinion_edit_recomposes_affected_prim() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim = p(&mut store, "/P");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut spec = PrimSpec::default();
    spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    layer.insert_prim(prim, spec);
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        Value::Int64(1)
    );

    // Mutate the layer in the store.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&prim).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(99)));
    }

    // Notify and recompose.
    live.notify_layer_edit(LayerId(1));
    let updated = live.recompose(&mut store);

    assert!(updated.contains(&prim), "affected prim should be returned");
    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        Value::Int64(99)
    );
}

#[test]
fn scoped_recompose_keeps_arc_cycle_errors() {
    // `/P/C` inherits its parent: an arc cycle reported on `/P/C`.
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let parent = p(&mut store, "/P");
    let child = p(&mut store, "/P/C");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(parent, PrimSpec::def());
    layer.insert_prim(child, PrimSpec::def().with_inherit(parent));
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let errors = live.stage().composition_errors().to_vec();
    assert_eq!(errors.len(), 1, "one cycle: {errors:?}");

    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&child).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    }
    live.notify_prim_edit(child);
    let updated = live.recompose(&mut store);

    assert!(updated.contains(&child), "the edited prim is recomposed");
    assert_eq!(live.stage().composition_errors(), errors.as_slice());
}

#[test]
fn structural_change_triggers_full_rebuild() {
    let mut store = InMemoryStore::default();
    let prim = p(&mut store, "/P");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    layer.insert_prim(prim, PrimSpec::default());
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Add a new prim to the store.
    let prim_q = p(&mut store, "/Q");
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        layer.insert_prim(prim_q, PrimSpec::default());
    }

    live.notify_structural_change();
    let updated = live.recompose(&mut store);

    assert!(!updated.is_empty(), "full rebuild should return prims");
    assert!(
        live.stage().has_prim(prim_q),
        "new prim should be in the stage"
    );
}

/// A structural rebuild reports removed prims as well as the new stage's
/// prims, computed as a before/after difference.
#[test]
fn structural_rebuild_reports_removed_prims() {
    let mut store = InMemoryStore::default();
    let a = p(&mut store, "/A");
    let b = p(&mut store, "/B");
    let b_child = p(&mut store, "/B/Child");
    let c = p(&mut store, "/C");
    let root = p(&mut store, "/");

    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(a, PrimSpec::def());
    layer.insert_prim(b, PrimSpec::def());
    layer.insert_prim(b_child, PrimSpec::def());
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        layer.prims.remove(&b);
        layer.prims.remove(&b_child);
        layer.insert_prim(c, PrimSpec::def());
    }
    live.notify_structural_change();
    let updated = live.recompose(&mut store);

    let mut expected = vec![root, a, b, b_child, c];
    store.paths.sort_paths(&mut expected, &store.tokens);
    assert_eq!(updated, expected, "new-stage paths plus removed paths");
    let removed: Vec<PathId> = updated
        .iter()
        .copied()
        .filter(|path| !live.stage().has_prim(*path))
        .collect();
    let expected_removed = vec![b, b_child];
    assert_eq!(removed, expected_removed, "removed paths are identifiable");
}

#[test]
fn arc_dependency_propagates_through_reference() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_p = p(&mut store, "/P");
    let prim_q = p(&mut store, "/Q");

    // P references Q via LayerId(2).
    let mut root = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut p_spec = PrimSpec::default();
    p_spec.add_reference(Reference::new(LayerId(2), prim_q));
    root.insert_prim(prim_p, p_spec);
    store.insert_layer(root);

    let mut ref_layer = Layer {
        id: LayerId(2),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut q_spec = PrimSpec::default();
    q_spec.set_field(field_x, FieldValue::Value(Value::Int64(10)));
    ref_layer.insert_prim(prim_q, q_spec);
    store.insert_layer(ref_layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(
        live.stage().resolve_field(prim_p, field_x).unwrap().value,
        Value::Int64(10)
    );

    // Edit the referenced layer.
    {
        let layer = store.layers.get_mut(&LayerId(2)).unwrap();
        let spec = layer.prims.get_mut(&prim_q).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(77)));
    }

    live.notify_layer_edit(LayerId(2));
    let updated = live.recompose(&mut store);

    // P should be updated because it depends on Q through the reference arc.
    assert!(
        updated.contains(&prim_p) || updated.contains(&prim_q),
        "arc dependents should be updated"
    );
    assert_eq!(
        live.stage().resolve_field(prim_p, field_x).unwrap().value,
        Value::Int64(77)
    );
}

#[test]
fn multi_layer_opinion_edit_strongest_wins() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim = p(&mut store, "/P");

    // Layer 2 is a sublayer of layer 1. Layer 1 is stronger.
    let mut layer2 = Layer {
        id: LayerId(2),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut spec2 = PrimSpec::default();
    spec2.set_field(field_x, FieldValue::Value(Value::Int64(10)));
    layer2.insert_prim(prim, spec2);
    store.insert_layer(layer2);

    let mut layer1 = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![SublayerEntry::new(LayerId(2))],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut spec1 = PrimSpec::default();
    spec1.set_field(field_x, FieldValue::Value(Value::Int64(20)));
    layer1.insert_prim(prim, spec1);
    store.insert_layer(layer1);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    // Layer 1 is stronger, so x = 20.
    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        Value::Int64(20)
    );

    // Edit the weaker layer — value should stay 20.
    {
        let layer = store.layers.get_mut(&LayerId(2)).unwrap();
        let spec = layer.prims.get_mut(&prim).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(99)));
    }
    live.notify_layer_edit(LayerId(2));
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&prim));
    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        Value::Int64(20),
        "stronger layer opinion should still win"
    );

    // Now edit the stronger layer.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&prim).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(55)));
    }
    live.notify_layer_edit(LayerId(1));
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&prim));
    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        Value::Int64(55),
        "updated stronger opinion should resolve"
    );
}

#[test]
fn inherits_arc_propagation() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let class_c = p(&mut store, "/Class_C");
    let prim_p = p(&mut store, "/P");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    // /Class_C defines x = 42.
    let mut class_spec = PrimSpec::default();
    class_spec.set_field(field_x, FieldValue::Value(Value::Int64(42)));
    layer.insert_prim(class_c, class_spec);
    // /P inherits from /Class_C.
    let mut p_spec = PrimSpec::default();
    p_spec.add_inherit(class_c);
    layer.insert_prim(prim_p, p_spec);
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(
        live.stage().resolve_field(prim_p, field_x).unwrap().value,
        Value::Int64(42),
        "P should inherit x from Class_C"
    );

    // Edit the class prim's opinion.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&class_c).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(100)));
    }
    live.notify_layer_edit(LayerId(1));
    let updated = live.recompose(&mut store);

    assert_eq!(
        live.stage().resolve_field(prim_p, field_x).unwrap().value,
        Value::Int64(100),
        "P should see updated inherited value"
    );
    // Both class_c and prim_p should be in the affected set.
    assert!(
        updated.contains(&class_c),
        "class prim should be in affected set"
    );
}

#[test]
fn batch_notifications_single_recompose() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let field_y = store.tokens.intern("y");
    let prim_a = p(&mut store, "/A");
    let prim_b = p(&mut store, "/B");

    // Two independent prims across two layers.
    let mut layer1 = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![SublayerEntry::new(LayerId(2))],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut a_spec = PrimSpec::default();
    a_spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    layer1.insert_prim(prim_a, a_spec);
    store.insert_layer(layer1);

    let mut layer2 = Layer {
        id: LayerId(2),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut b_spec = PrimSpec::default();
    b_spec.set_field(field_y, FieldValue::Value(Value::Int64(2)));
    layer2.insert_prim(prim_b, b_spec);
    store.insert_layer(layer2);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Edit both layers before recomposing.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&prim_a).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(11)));
    }
    {
        let layer = store.layers.get_mut(&LayerId(2)).unwrap();
        let spec = layer.prims.get_mut(&prim_b).unwrap();
        spec.set_field(field_y, FieldValue::Value(Value::Int64(22)));
    }

    // Batch notify both layers, then recompose once.
    live.notify_layer_edit(LayerId(1));
    live.notify_layer_edit(LayerId(2));
    let updated = live.recompose(&mut store);

    assert!(updated.contains(&prim_a), "A should be updated");
    assert!(updated.contains(&prim_b), "B should be updated");
    assert_eq!(
        live.stage().resolve_field(prim_a, field_x).unwrap().value,
        Value::Int64(11)
    );
    assert_eq!(
        live.stage().resolve_field(prim_b, field_y).unwrap().value,
        Value::Int64(22)
    );
}

#[test]
fn double_recompose_is_idempotent() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim = p(&mut store, "/P");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut spec = PrimSpec::default();
    spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    layer.insert_prim(prim, spec);
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Edit and recompose.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&prim).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(99)));
    }
    live.notify_layer_edit(LayerId(1));
    let first = live.recompose(&mut store);
    assert!(!first.is_empty());

    // Second recompose with no new notifications should be a no-op.
    let second = live.recompose(&mut store);
    assert!(second.is_empty(), "second recompose should be a no-op");
    assert_eq!(
        live.stage().resolve_field(prim, field_x).unwrap().value,
        Value::Int64(99),
        "value should be stable after idempotent recompose"
    );
}

#[test]
fn recompose_matches_full_compose_after_edit() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_p = p(&mut store, "/P");
    let prim_q = p(&mut store, "/Q");

    // P references Q.
    let mut root = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut p_spec = PrimSpec::default();
    p_spec.add_reference(Reference::new(LayerId(2), prim_q));
    p_spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    root.insert_prim(prim_p, p_spec);
    store.insert_layer(root);

    let mut ref_layer = Layer {
        id: LayerId(2),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut q_spec = PrimSpec::default();
    q_spec.set_field(field_x, FieldValue::Value(Value::Int64(100)));
    ref_layer.insert_prim(prim_q, q_spec);
    store.insert_layer(ref_layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Edit the referenced layer.
    {
        let layer = store.layers.get_mut(&LayerId(2)).unwrap();
        let spec = layer.prims.get_mut(&prim_q).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(200)));
    }

    live.notify_layer_edit(LayerId(2));
    live.recompose(&mut store);

    // Compare with a fresh full compose.
    let full = Stage::compose(&mut store, LayerId(1), StageOptions::default());

    assert_eq!(
        live.stage().resolve_field(prim_p, field_x).unwrap().value,
        full.resolve_field(prim_p, field_x).unwrap().value,
        "incremental and full compose should agree on P.x"
    );
}

#[test]
fn unaffected_prim_not_in_updated_set() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_a = p(&mut store, "/A");
    let prim_b = p(&mut store, "/B");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut a_spec = PrimSpec::default();
    a_spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    layer.insert_prim(prim_a, a_spec);

    let mut b_spec = PrimSpec::default();
    b_spec.set_field(field_x, FieldValue::Value(Value::Int64(2)));
    layer.insert_prim(prim_b, b_spec);
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Only edit prim A directly.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&prim_a).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(99)));
    }
    live.notify_prim_edit(prim_a);
    let updated = live.recompose(&mut store);

    assert!(updated.contains(&prim_a), "A should be updated");
    // B has no dependency on A — it should not appear in the updated set
    // unless the population mask causes it to be recomposed. Since
    // notify_prim_edit only marks A, B should be untouched.
    assert!(
        !updated.contains(&prim_b),
        "B should not be affected by an edit to A"
    );
    assert_eq!(
        live.stage().resolve_field(prim_b, field_x).unwrap().value,
        Value::Int64(2),
        "B's value should be unchanged"
    );
}

#[test]
fn notify_layer_prim_edits_only_marks_connected_prims() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_a = p(&mut store, "/A");
    let prim_b = p(&mut store, "/B");

    // Both prims in layer 1.
    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut a_spec = PrimSpec::default();
    a_spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    layer.insert_prim(prim_a, a_spec);

    let mut b_spec = PrimSpec::default();
    b_spec.set_field(field_x, FieldValue::Value(Value::Int64(2)));
    layer.insert_prim(prim_b, b_spec);
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Edit only prim A in layer 1.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer.prims.get_mut(&prim_a).unwrap();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(99)));
    }

    // Use the targeted notification: only mark prim_a within layer 1.
    live.notify_layer_prim_edits(LayerId(1), &[prim_a]);
    let updated = live.recompose(&mut store);

    assert!(updated.contains(&prim_a), "A should be updated");
    assert!(
        !updated.contains(&prim_b),
        "B should not be updated (not in notification list)"
    );
    assert_eq!(
        live.stage().resolve_field(prim_a, field_x).unwrap().value,
        Value::Int64(99)
    );
    assert_eq!(
        live.stage().resolve_field(prim_b, field_x).unwrap().value,
        Value::Int64(2),
        "B should be unchanged"
    );
}

#[test]
fn notify_layer_prim_edits_ignores_unconnected_prims() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_a = p(&mut store, "/A");
    let prim_b = p(&mut store, "/B");

    // Prim A in layer 1, prim B in layer 2.
    let mut layer1 = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![SublayerEntry::new(LayerId(2))],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut a_spec = PrimSpec::default();
    a_spec.set_field(field_x, FieldValue::Value(Value::Int64(1)));
    layer1.insert_prim(prim_a, a_spec);
    store.insert_layer(layer1);

    let mut layer2 = Layer {
        id: LayerId(2),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    let mut b_spec = PrimSpec::default();
    b_spec.set_field(field_x, FieldValue::Value(Value::Int64(2)));
    layer2.insert_prim(prim_b, b_spec);
    store.insert_layer(layer2);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Try to mark prim_b as dirty in layer 1 — it's not connected.
    live.notify_layer_prim_edits(LayerId(1), &[prim_b]);
    let updated = live.recompose(&mut store);

    assert!(
        updated.is_empty(),
        "prim_b is not connected to layer 1, so nothing should be invalidated"
    );
}

#[test]
fn notify_prim_edits_batch() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_a = p(&mut store, "/A");
    let prim_b = p(&mut store, "/B");
    let prim_c = p(&mut store, "/C");

    let mut layer = Layer {
        id: LayerId(1),
        unpaired_sublayer_offsets: None,
        sublayers: vec![],
        default_prim: None,
        metadata: Vec::new(),
        relocates: None,
        prims: crate::doc::LayerPrims::default(),
        variant_prims: HashMap::new(),
        generation: 0,
        structure: 0,
        change_history: crate::change_history::History::default(),
        no_reference_arcs: None,
    };
    for &(prim, val) in &[(prim_a, 1), (prim_b, 2), (prim_c, 3)] {
        let mut spec = PrimSpec::default();
        spec.set_field(field_x, FieldValue::Value(Value::Int64(val)));
        layer.insert_prim(prim, spec);
    }
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());

    // Edit A and B.
    {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        layer
            .prims
            .get_mut(&prim_a)
            .unwrap()
            .set_field(field_x, FieldValue::Value(Value::Int64(10)));
        layer
            .prims
            .get_mut(&prim_b)
            .unwrap()
            .set_field(field_x, FieldValue::Value(Value::Int64(20)));
    }

    live.notify_prim_edits(&[prim_a, prim_b]);
    let updated = live.recompose(&mut store);

    assert!(updated.contains(&prim_a), "A should be updated");
    assert!(updated.contains(&prim_b), "B should be updated");
    assert!(!updated.contains(&prim_c), "C should not be updated");
}

/// Asserts that `live` is indistinguishable from a fresh composition:
/// prim set, traversal order, children, resolved values with provenance,
/// opinion stacks, and the dependency data used for later invalidation.
/// The source index as one whole-stage walk finds it: every site of
/// every composed prim of `stage`.
fn whole_stage_sources(stage: &Stage) -> HashMap<(LayerId, PathId), HashSet<PathId>> {
    let mut index: HashMap<(LayerId, PathId), HashSet<PathId>> = HashMap::new();
    for prim in stage.prim_paths() {
        for site in stage.source_sites(prim) {
            index.entry(site).or_default().insert(prim);
        }
    }
    index
}

/// The source index of `live` as the shares of all its layers find
/// it, without finding them in `live` itself.
fn every_layer_sources(live: &LiveStage) -> HashMap<(LayerId, PathId), HashSet<PathId>> {
    let mut shares = SourceIndex::default();
    let mut index = HashMap::new();
    for &layer in live.layer_to_prims.keys() {
        let share = shares.layer(&live.stage, layer, &live.layer_to_prims);
        for &site in share.identity_only.iter().chain(share.site_to_prims.keys()) {
            index.insert((layer, site), share.prims(site).copied().collect());
        }
    }
    index
}

/// The layers whose shares `live` has found, sorted.
fn found_layers(live: &LiveStage) -> Vec<LayerId> {
    let mut layers: Vec<LayerId> = live
        .sources
        .read(|index| index.layers.keys().copied().collect());
    layers.sort_unstable();
    layers
}

fn assert_matches_fresh(live: &LiveStage, store: &mut InMemoryStore, fields: &[TokenId]) {
    let fresh_opts = StageOptions {
        with_dependencies: true,
        ..live.options.clone()
    };
    let mut fresh = Stage::compose(store, live.root, fresh_opts);
    let fresh_deps = fresh.take_deps().unwrap_or_default();
    let stage = live.stage();
    let root = p(store, "/");

    let mut live_prims: Vec<PathId> = stage.prim_paths().collect();
    let mut fresh_prims: Vec<PathId> = fresh.prim_paths().collect();
    live_prims.sort_unstable();
    fresh_prims.sort_unstable();
    assert_eq!(live_prims, fresh_prims, "prim sets differ");

    let live_order: Vec<PathId> = stage.traverse(root).collect();
    let fresh_order: Vec<PathId> = fresh.traverse(root).collect();
    assert_eq!(live_order, fresh_order, "traversal order differs");

    for &prim in &fresh_prims {
        let live_dependencies: HashSet<_> = live
            .tracker
            .graph()
            .dependencies(prim, OPINION_EDIT)
            .collect();
        let fresh_dependencies: HashSet<_> =
            fresh_deps.graph.dependencies(prim, OPINION_EDIT).collect();
        assert_eq!(
            live_dependencies, fresh_dependencies,
            "invalidation dependencies differ for {prim:?}"
        );
        assert_eq!(
            stage.children_of(prim),
            fresh.children_of(prim),
            "children differ for {prim:?}"
        );
        for &field in fields {
            assert_eq!(
                stage.resolve_value(prim, field),
                fresh.resolve_value(prim, field),
                "value/provenance differs for {prim:?}.{field:?}"
            );
            assert_eq!(
                stage.explain_field(prim, field),
                fresh.explain_field(prim, field),
                "opinion stack differs for {prim:?}.{field:?}"
            );
            let property = PropertyPath::new(prim, field);
            assert_eq!(
                stage.resolve_property_path(property),
                fresh.resolve_property_path(property),
                "property value differs for {prim:?}.{field:?}"
            );
            assert_eq!(
                stage.explain_property_path(property),
                fresh.explain_property_path(property),
                "property opinion stack differs for {prim:?}.{field:?}"
            );
        }
    }

    let edges = |graph: &invalidation::InvalidationGraph<PathId>| {
        let mut edges: Vec<(PathId, PathId)> = graph
            .keys()
            .flat_map(|key| {
                graph
                    .dependencies(key, OPINION_EDIT)
                    .map(move |source| (key, source))
            })
            .collect();
        edges.sort_unstable();
        edges.dedup();
        edges
    };
    assert_eq!(
        edges(live.tracker.graph()),
        edges(&fresh_deps.graph),
        "arc dependency edges differ"
    );
    let non_empty = |m: &HashMap<LayerId, HashSet<PathId>>| {
        m.iter()
            .filter(|(_, prims)| !prims.is_empty())
            .map(|(layer, prims)| (*layer, prims.clone()))
            .collect::<HashMap<_, _>>()
    };
    assert_eq!(
        non_empty(&live.layer_to_prims),
        non_empty(&fresh_deps.layer_to_prims),
        "layer → prim dependencies differ"
    );
    assert_eq!(
        live.prim_to_layers, fresh_deps.prim_to_layers,
        "prim → layer dependencies differ"
    );
    assert_eq!(
        non_empty(&live.default_prim_dependents),
        non_empty(&fresh_deps.default_prim_dependents),
        "`defaultPrim` dependencies differ"
    );

    let fresh_live = LiveStage::compose(store, live.root, live.options.clone());
    assert_eq!(
        every_layer_sources(live),
        whole_stage_sources(fresh_live.stage()),
        "source site → prim index differs"
    );
}

/// Layer 1 sublayers layer 4 and references `/Source` of layer 2 from
/// `/A` and `/Part` of layer 3 from `/B`; layer 4 adds an opinion to
/// `/C` and defines `/E`.
fn four_layer_scene(store: &mut InMemoryStore) -> FourLayers {
    let x = store.tokens.intern("x");
    let source = p(store, "/Source");
    let part = p(store, "/Part");
    let (a, b, c, e) = (
        p(store, "/A"),
        p(store, "/B"),
        p(store, "/C"),
        p(store, "/E"),
    );
    let mut root = Layer::new(LayerId(1));
    root.sublayers.push(SublayerEntry::new(LayerId(4)));
    root.insert_prim(
        a,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), source)),
    );
    root.insert_prim(
        b,
        PrimSpec::def().with_reference(Reference::new(LayerId(3), part)),
    );
    root.insert_prim(c, PrimSpec::def().with_property(x, attr(1)));
    store.insert_layer(root);
    let mut library = Layer::new(LayerId(2));
    library.insert_prim(source, PrimSpec::def().with_property(x, attr(2)));
    library.insert_prim(p(store, "/Source/Child"), PrimSpec::def());
    store.insert_layer(library);
    let mut parts = Layer::new(LayerId(3));
    parts.insert_prim(part, PrimSpec::def().with_property(x, attr(3)));
    store.insert_layer(parts);
    let mut sublayer = Layer::new(LayerId(4));
    sublayer.insert_prim(c, PrimSpec::over().with_property(x, attr(4)));
    sublayer.insert_prim(e, PrimSpec::def());
    store.insert_layer(sublayer);
    FourLayers {
        x,
        source,
        part,
        a,
        b,
        c,
        e,
    }
}

/// The paths [`four_layer_scene`] authors.
/// A live stage's full composition builds no arc metadata, which the
/// live stage would drop, and a partial composition it merges builds
/// no graph, which it would drop; a stage composed on its own with
/// dependencies keeps both for its diagnostic queries. All three build
/// the same maps otherwise.
#[test]
fn live_compositions_build_only_the_maps_they_read() {
    let mut store = InMemoryStore::default();
    let scene = four_layer_scene(&mut store);
    let options = StageOptions {
        with_dependencies: true,
        ..StageOptions::default()
    };
    let mut alone = Stage::compose(&mut store, LayerId(1), options.clone());
    assert!(
        alone
            .arc_dependencies()
            .iter()
            .any(|arc| arc.target == scene.a && arc.source == scene.source)
    );
    let child_index = crate::prim_indexing::ChildIndex::default();
    let mut live = Stage::compose_live(&mut store, LayerId(1), options.clone(), &child_index);
    let mut merged = Stage::compose_merged(
        &mut store,
        LayerId(1),
        options,
        false,
        &Boundaries::default(),
        &child_index,
    );
    let (alone, live, merged) = (
        alone.take_deps().unwrap(),
        live.take_deps().unwrap(),
        merged.take_deps().unwrap(),
    );
    assert!(live.arcs.is_empty());
    assert!(
        live.graph
            .dependencies(scene.a, OPINION_EDIT)
            .any(|source| source == scene.source)
    );
    assert_eq!(live.prim_to_layers, alone.prim_to_layers);
    assert!(merged.graph.is_empty());
    assert_eq!(merged.arcs, alone.arcs);
    assert_eq!(merged.prim_to_layers, alone.prim_to_layers);
    assert_eq!(merged.layer_to_prims, alone.layer_to_prims);
}

struct FourLayers {
    x: TokenId,
    source: PathId,
    part: PathId,
    a: PathId,
    b: PathId,
    c: PathId,
    e: PathId,
}

/// The source index finds the share of each layer an edit asks for,
/// and only those, each as a whole-stage walk would find it.
#[test]
fn source_shares_are_found_for_the_layers_asked() {
    let mut store = InMemoryStore::default();
    let scene = four_layer_scene(&mut store);
    let child = p(&mut store, "/Source/Child");
    let a_child = p(&mut store, "/A/Child");
    let live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert!(found_layers(&live).is_empty());

    assert_eq!(
        live.composed_prims_for_source(LayerId(2), scene.source, &store),
        [scene.a]
    );
    assert_eq!(
        live.composed_prims_for_source(LayerId(2), child, &store),
        [a_child]
    );
    assert_eq!(found_layers(&live), [LayerId(2)]);
    assert_eq!(
        live.composed_prims_for_source(LayerId(3), scene.part, &store),
        [scene.b]
    );
    assert_eq!(found_layers(&live), [LayerId(2), LayerId(3)]);
    assert!(
        live.composed_prims_for_source(LayerId(9), scene.part, &store)
            .is_empty(),
        "a layer the stage does not read has an empty share"
    );
    live.check_sources();
    assert_eq!(
        every_layer_sources(&live),
        whole_stage_sources(live.stage())
    );
}

/// Shares found before edits that move arcs between layers, remove a
/// prim and rename one stay as finding them afresh gives.
///
/// Spec: AOUSD Core §10.3.2 (references), §10.4 (namespace edits).
#[test]
fn source_shares_follow_edits_across_layers() {
    use crate::{EditTarget, NamespaceEdit, TargetPath, edit::Transaction};
    let mut store = InMemoryStore::default();
    let scene = four_layer_scene(&mut store);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let target = EditTarget::for_layer(LayerId(1));
    for (layer, site) in [
        (LayerId(1), scene.c),
        (LayerId(2), scene.source),
        (LayerId(3), scene.part),
        (LayerId(4), scene.c),
    ] {
        assert!(
            !live
                .composed_prims_for_source(layer, site, &store)
                .is_empty()
        );
    }
    assert_eq!(
        found_layers(&live),
        [LayerId(1), LayerId(2), LayerId(3), LayerId(4)]
    );

    // `/B` now references the library layer instead of the parts layer.
    let mut txn = Transaction::new();
    txn.remove_reference(target.prim(scene.b), Reference::new(LayerId(3), scene.part));
    txn.add_reference(
        target.prim(scene.b),
        Reference::new(LayerId(2), scene.source),
        crate::ListPosition::default(),
    );
    live.apply(&mut store, &txn).unwrap();
    assert_eq!(
        live.composed_prims_for_source(LayerId(2), scene.source, &store),
        [scene.a, scene.b]
    );
    assert!(
        live.composed_prims_for_source(LayerId(3), scene.part, &store)
            .is_empty()
    );
    assert_matches_fresh(&live, &mut store, &[scene.x]);

    let mut txn = Transaction::new();
    txn.remove_spec(target.prim(scene.a));
    live.apply(&mut store, &txn).unwrap();
    assert_eq!(
        live.composed_prims_for_source(LayerId(2), scene.source, &store),
        [scene.b]
    );
    assert_matches_fresh(&live, &mut store, &[scene.x]);

    let d = p(&mut store, "/D");
    let edit = NamespaceEdit::prepare(
        live.stage(),
        &mut store,
        &target,
        TargetPath::Prim(scene.b),
        TargetPath::Prim(d),
    )
    .unwrap();
    live.apply(&mut store, edit.transaction()).unwrap();
    assert_eq!(
        live.composed_prims_for_source(LayerId(2), scene.source, &store),
        [d]
    );
    assert_matches_fresh(&live, &mut store, &[scene.x]);
    assert_eq!(
        found_layers(&live),
        [LayerId(1), LayerId(2), LayerId(3), LayerId(4)],
        "edits keep the shares found"
    );
}

/// Muting, unmuting and removing a sublayer leave its share as finding
/// it afresh gives: empty while the layer is out of the stage.
///
/// Spec: AOUSD Core §10.3.1 (layer stacks). OpenUSD:
/// `UsdStage::MuteLayer`, `SdfLayer::SetSubLayerPaths`.
#[test]
fn source_shares_follow_layer_muting_and_removal() {
    use crate::edit::Transaction;
    let mut store = InMemoryStore::default();
    let scene = four_layer_scene(&mut store);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(
        live.composed_prims_for_source(LayerId(4), scene.c, &store),
        [scene.c]
    );
    assert_eq!(
        live.composed_prims_for_source(LayerId(4), scene.e, &store),
        [scene.e]
    );

    live.mute_layer(LayerId(4)).unwrap();
    live.recompose(&mut store);
    assert!(
        live.composed_prims_for_source(LayerId(4), scene.c, &store)
            .is_empty()
    );
    assert!(
        live.composed_prims_for_source(LayerId(4), scene.e, &store)
            .is_empty()
    );
    assert_matches_fresh(&live, &mut store, &[scene.x]);

    live.unmute_layer(LayerId(4));
    live.recompose(&mut store);
    assert_eq!(
        live.composed_prims_for_source(LayerId(4), scene.c, &store),
        [scene.c]
    );
    assert_matches_fresh(&live, &mut store, &[scene.x]);

    let mut txn = Transaction::new();
    txn.set_sublayers(LayerId(1), Vec::new());
    live.apply(&mut store, &txn).unwrap();
    assert!(
        live.composed_prims_for_source(LayerId(4), scene.c, &store)
            .is_empty()
    );
    assert_eq!(
        live.composed_prims_for_source(LayerId(1), scene.c, &store),
        [scene.c]
    );
    assert_matches_fresh(&live, &mut store, &[scene.x]);
}

#[test]
fn shared_scalar_metadata_refresh_retains_occurrence_notices_and_old_snapshots() {
    let mut store = InMemoryStore::default();
    let field = store.tokens.intern("shade");
    let name = store.tokens.intern("Leaf");
    let asset = store.path("/Asset");
    let leaf = store.path("/Asset/Leaf");
    let a = store.path("/A");
    let b = store.path("/B");
    let a_leaf = store.path("/A/Leaf");
    let b_leaf = store.path("/B/Leaf");
    let mut source = Layer::new(LayerId(2));
    source.insert_prim(asset, PrimSpec::def().with_children(vec![name]));
    source.insert_prim(leaf, PrimSpec::def().with_field(field, Value::Int(1)));
    store.insert_layer(source);
    let mut scene = Layer::new(LayerId(1));
    for path in [a, b] {
        scene.insert_prim(
            path,
            PrimSpec::def()
                .with_instanceable(true)
                .with_reference(Reference::new(LayerId(2), asset)),
        );
    }
    store.insert_layer(scene);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let before_storage = live.stage().composition_storage();
    let before_root = live.stage().prim_snapshot(a);
    let before_leaves = [a_leaf, b_leaf].map(|path| live.stage().prim_snapshot(path));
    let mut edit = Transaction::new();
    edit.set_metadata(
        crate::EditTarget::for_layer(LayerId(2)).prim(leaf),
        field,
        Value::Int(2).into(),
    );
    let applied = live.apply(&mut store, &edit).unwrap();
    assert_eq!(applied.recomposed, [a_leaf, b_leaf]);
    assert_eq!(applied.changes.changed_info_only, [a_leaf, b_leaf]);
    assert_eq!(
        applied.changes.prim_fields,
        [a_leaf, b_leaf].map(|prim| crate::PrimFieldChange {
            prim,
            field: crate::PrimInfoField::Metadata(field),
        }),
    );
    assert_eq!(live.work.composed_prim_indexes, 0);
    assert_eq!(
        live.stage().composition_storage().record_buffers,
        before_storage.record_buffers,
    );
    assert!(before_root.is_current(live.stage()));
    assert!(
        before_leaves
            .iter()
            .all(|leaf| !leaf.is_current(live.stage()))
    );
    for path in [a_leaf, b_leaf] {
        assert_eq!(
            live.stage().resolve_value(path, field).unwrap().value,
            crate::ResolvedValue::Scalar(Value::Int(2))
        );
    }
    assert_matches_fresh(&live, &mut store, &[field]);
    let undo = live.apply(&mut store, &applied.inverse).unwrap();
    assert_eq!(undo.recomposed, [a_leaf, b_leaf]);
    assert_eq!(live.work.composed_prim_indexes, 0);
    assert_matches_fresh(&live, &mut store, &[field]);
}

#[test]
fn scalar_metadata_edit_reports_indirect_invalidation_paths() {
    let mut store = InMemoryStore::default();
    let root = LayerId(1);
    let source_layer = LayerId(2);
    let other_layer = LayerId(3);
    let field = store.tokens.intern("shade");
    let source = store.path("/Source");
    let bridge = store.path("/Bridge");
    let indirect = store.path("/Indirect");
    let end = store.path("/End");
    let mut scene = Layer::new(root);
    scene.insert_prim(
        bridge,
        PrimSpec::def().with_reference(Reference::new(source_layer, source)),
    );
    scene.insert_prim(
        indirect,
        PrimSpec::def().with_reference(Reference::new(other_layer, bridge)),
    );
    scene.insert_prim(
        end,
        PrimSpec::def().with_reference(Reference::new(root, indirect)),
    );
    let mut source_spec = Layer::new(source_layer);
    source_spec.insert_prim(source, PrimSpec::def().with_field(field, Value::Int(1)));
    // The invalidation graph keys arcs by path. This later arc reads
    // /Bridge in the other layer, which does not have the field.
    let mut other = Layer::new(other_layer);
    other.insert_prim(bridge, PrimSpec::def());
    store.insert_layer(scene);
    store.insert_layer(source_spec);
    store.insert_layer(other);
    let mut live = LiveStage::compose(&mut store, root, StageOptions::default());
    let mut oracle = LiveStage::compose(&mut store, root, StageOptions::default());
    let mut edit = Transaction::new();
    edit.set_metadata(
        crate::EditTarget::for_layer(source_layer).prim(source),
        field,
        Value::Int(2).into(),
    );

    let applied = live.apply(&mut store, &edit).unwrap();
    oracle.notify_layer_prim_edits(source_layer, &[source]);
    assert_eq!(applied.recomposed, oracle.recompose(&mut store));
    assert_eq!(applied.recomposed, [bridge, end, indirect]);
    assert!(live.recomposition_work().composed_prim_indexes > 0);
    assert_matches_fresh(&live, &mut store, &[field]);
}

/// Regression: `notify_layer_prim_edits` documented paths "within the
/// edited layer" but filtered them against composed destination paths,
/// so editing a referenced library prim invalidated nothing.
#[test]
fn source_edit_in_referenced_layer_updates_referencing_prims() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let source = p(&mut store, "/Source");
    let other = p(&mut store, "/Other");
    let a = p(&mut store, "/A");
    let b = p(&mut store, "/B");
    let c = p(&mut store, "/C");
    let d = p(&mut store, "/D");

    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        a,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), source)),
    );
    root.insert_prim(
        b,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), source)),
    );
    root.insert_prim(c, PrimSpec::def().with_property(field_x, attr(3_i64)));
    root.insert_prim(
        d,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), other)),
    );
    store.insert_layer(root);

    let mut library = Layer::new(LayerId(2));
    library.insert_prim(source, PrimSpec::def().with_property(field_x, attr(1_i64)));
    library.insert_prim(other, PrimSpec::def().with_property(field_x, attr(7_i64)));
    store.insert_layer(library);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    assert!(
        live.sources.get_mut().layers.is_empty(),
        "the sites are found when first asked"
    );
    assert_eq!(
        live.composed_prims_for_source(LayerId(2), source, &store),
        [a, b]
    );
    assert_eq!(live.composed_prims_for_source(LayerId(1), c, &store), [c]);
    assert!(
        live.composed_prims_for_source(LayerId(2), a, &store)
            .is_empty(),
        "`/A` is not a path in the library layer"
    );

    store
        .layers
        .get_mut(&LayerId(2))
        .unwrap()
        .set_property(PropertyPath::new(source, field_x), attr(2_i64));
    live.notify_layer_prim_edits(LayerId(2), &[source]);
    let updated = live.recompose(&mut store);
    assert_eq!(updated, [a, b], "exactly the referencing prims recompose");
    assert_eq!(
        live.stage()
            .resolve_field_path(PropertyPath::new(a, field_x))
            .unwrap()
            .value,
        Value::Int64(2)
    );
    assert_matches_fresh(&live, &mut store, &[field_x]);

    // Repeat the shared-source batch, then edit the untouched source.
    // Dependency replacement must preserve both future propagation paths.
    for (site, expected) in [(source, vec![a, b]), (other, vec![d])] {
        store
            .layers
            .get_mut(&LayerId(2))
            .unwrap()
            .set_property(PropertyPath::new(site, field_x), attr(11));
        live.notify_layer_prim_edits(LayerId(2), &[site]);
        let updated = live.recompose(&mut store);
        assert_eq!(updated, expected);
        assert_matches_fresh(&live, &mut store, &[field_x]);
    }

    // Destination paths are not source paths of the library layer.
    live.notify_layer_prim_edits(LayerId(2), &[a]);
    assert!(live.recompose(&mut store).is_empty());
}

/// A prim authored in both branches of a variant set has one spec per
/// branch (`/Model{lod=high}Geom` and `/Model{lod=low}Geom`). Editing the
/// selected branch's spec, reported by its namespace path, recomposes
/// `/Model/Geom` alone and matches a fresh composition; editing the
/// unselected branch's spec changes nothing.
///
/// Spec: AOUSD Core §7.3.6 (variant specs contain prim specs),
/// §10.3.2.5 (only the selected variant contributes).
#[test]
fn source_edit_inside_variant_branch_recomposes_branch_child() {
    use crate::{VariantSetSpec, VariantSpec, spec_path::VariantSelectionSite};

    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let lod = store.tokens.intern("lod");
    let high = store.tokens.intern("high");
    let low = store.tokens.intern("low");
    let geom_tok = store.tokens.intern("Geom");
    let model = p(&mut store, "/Model");
    let geom = p(&mut store, "/Model/Geom");
    let other = p(&mut store, "/Other");
    let site = |variant| VariantSelectionSite {
        host_path: model,
        set: lod,
        variant,
    };

    let mut layer = Layer::new(LayerId(1));
    let mut model_spec = PrimSpec::def();
    let mut set = VariantSetSpec::default();
    for variant in [high, low] {
        set.variants.insert(
            variant,
            VariantSpec {
                authored_children: vec![geom_tok],
                ..VariantSpec::default()
            },
        );
    }
    model_spec.rare_mut().variant_sets.insert(lod, set);
    model_spec
        .rare_mut()
        .variant_set_names
        .make_mut()
        .prepend
        .push(lod);
    model_spec.rare_mut().variant_selections.insert(lod, high);
    layer.insert_prim(model, model_spec);
    for (variant, value) in [(high, 1_i64), (low, 2_i64)] {
        layer.insert_prim(
            geom,
            PrimSpec::def()
                .with_property(field_x, attr(value))
                .with_outer_variant_sites(vec![site(variant)]),
        );
    }
    layer.insert_prim(other, PrimSpec::def().with_property(field_x, attr(5)));
    store.insert_layer(layer);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_of = |live: &LiveStage| {
        live.stage()
            .resolve_field_path(PropertyPath::new(geom, field_x))
            .unwrap()
            .value
    };
    assert_eq!(x_of(&live), Value::Int64(1));
    assert_eq!(
        live.composed_prims_for_source(LayerId(1), geom, &store),
        [geom]
    );

    let edit = |store: &mut InMemoryStore, variant, value: i64| {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        let spec = layer
            .prims
            .get_mut(&geom)
            .into_iter()
            .chain(layer.variant_prims.get_mut(&geom).into_iter().flatten())
            .find(|spec| spec.outer_variant_sites() == [site(variant)])
            .unwrap();
        spec.set_property(field_x, attr(value));
    };

    edit(&mut store, high, 10);
    live.notify_layer_prim_edits(LayerId(1), &[geom]);
    assert_eq!(live.recompose(&mut store), [geom]);
    assert_eq!(x_of(&live), Value::Int64(10));
    assert_matches_fresh(&live, &mut store, &[field_x]);

    edit(&mut store, low, 20);
    live.notify_layer_prim_edits(LayerId(1), &[geom]);
    assert_eq!(live.recompose(&mut store), [geom]);
    assert_eq!(x_of(&live), Value::Int64(10), "`low` is not selected");
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

#[test]
fn selection_edit_recomposes_the_switched_prims_descendants() {
    // Spec: AOUSD Core §10.3.2.5. `/Model/Geom` draws nothing from the
    // `/Model` spec that authors the selection, but selecting `low`
    // swaps the branch spec it composes: it is recomposed with `/Model`.
    use crate::{VariantSetSpec, VariantSpec, spec_path::VariantSelectionSite};

    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let lod = store.tokens.intern("lod");
    let high = store.tokens.intern("high");
    let low = store.tokens.intern("low");
    let geom_tok = store.tokens.intern("Geom");
    let model = p(&mut store, "/Model");
    let geom = p(&mut store, "/Model/Geom");
    let other = p(&mut store, "/Other");
    let site = |variant| VariantSelectionSite {
        host_path: model,
        set: lod,
        variant,
    };

    let mut layer = Layer::new(LayerId(1));
    let mut model_spec = PrimSpec::def();
    let mut set = VariantSetSpec::default();
    for variant in [high, low] {
        set.variants.insert(
            variant,
            VariantSpec {
                authored_children: vec![geom_tok],
                ..VariantSpec::default()
            },
        );
    }
    model_spec.rare_mut().variant_sets.insert(lod, set);
    model_spec
        .rare_mut()
        .variant_set_names
        .make_mut()
        .prepend
        .push(lod);
    model_spec.rare_mut().variant_selections.insert(lod, high);
    model_spec.authored_children.push(geom_tok);
    layer.insert_prim(model, model_spec);
    layer.insert_prim(geom, PrimSpec::def());
    for (variant, value) in [(high, 1_i64), (low, 2_i64)] {
        layer.insert_prim(
            geom,
            PrimSpec::over()
                .with_property(field_x, attr(value))
                .with_outer_variant_sites(vec![site(variant)]),
        );
    }
    layer.insert_prim(other, PrimSpec::def().with_property(field_x, attr(5)));
    store.insert_layer(layer);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_of = |live: &LiveStage| {
        live.stage()
            .resolve_field_path(PropertyPath::new(geom, field_x))
            .unwrap()
            .value
    };
    assert_eq!(x_of(&live), Value::Int64(1));

    for (variant, value) in [(low, 2), (high, 1)] {
        store
            .layers
            .get_mut(&LayerId(1))
            .unwrap()
            .prims
            .get_mut(&model)
            .unwrap()
            .rare_mut()
            .variant_selections
            .insert(lod, variant);
        live.notify_layer_prim_edits(LayerId(1), &[model]);
        assert_eq!(live.recompose(&mut store), [model, geom]);
        assert_eq!(x_of(&live), Value::Int64(value));
        assert_matches_fresh(&live, &mut store, &[field_x]);
    }
}

/// `/A` references a library prim that specializes `/Class`, and has a
/// payload that also authors `x`. The specialized class is weaker than
/// the payload although the specializes arc is reached through the
/// stronger reference. Editing the class, then removing the payload's
/// opinion, recomposes `/A` to match a fresh composition each time.
///
/// Spec: AOUSD Core §10.4.1 (specializes are globally weaker).
#[test]
fn specialized_class_edit_recomposes_prims_reaching_it_through_a_reference() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let a = p(&mut store, "/A");
    let other = p(&mut store, "/Other");
    let reference = p(&mut store, "/Ref");
    let class = p(&mut store, "/Class");
    let payload = p(&mut store, "/Payload");

    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        a,
        PrimSpec::def()
            .with_reference(Reference::new(LayerId(2), reference))
            .with_payload(Reference::new(LayerId(2), payload)),
    );
    root.insert_prim(other, PrimSpec::def().with_property(field_x, attr(5)));
    store.insert_layer(root);

    let mut library = Layer::new(LayerId(2));
    library.insert_prim(reference, PrimSpec::over().with_specialize(class));
    library.insert_prim(class, PrimSpec::class().with_property(field_x, attr(1)));
    library.insert_prim(payload, PrimSpec::over().with_property(field_x, attr(2)));
    store.insert_layer(library);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_of = |live: &LiveStage| {
        live.stage()
            .resolve_field_path(PropertyPath::new(a, field_x))
            .unwrap()
            .value
    };
    assert_eq!(
        x_of(&live),
        Value::Int64(2),
        "the payload outranks `/Class`"
    );

    let edit = |store: &mut InMemoryStore, prim: PathId, value: Option<i64>| {
        let spec = store
            .layers
            .get_mut(&LayerId(2))
            .unwrap()
            .prims
            .get_mut(&prim)
            .unwrap();
        match value {
            Some(value) => {
                spec.set_property(field_x, attr(value));
            }
            None => {
                spec.remove_property(field_x);
            }
        }
    };

    edit(&mut store, class, Some(3));
    live.notify_layer_prim_edits(LayerId(2), &[class]);
    assert_eq!(live.recompose(&mut store), [a]);
    assert_eq!(x_of(&live), Value::Int64(2));
    assert_matches_fresh(&live, &mut store, &[field_x]);

    edit(&mut store, payload, None);
    live.notify_layer_prim_edits(LayerId(2), &[payload]);
    assert_eq!(live.recompose(&mut store), [a]);
    assert_eq!(x_of(&live), Value::Int64(3), "now from `/Class`");
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

/// `/A` references `/Parent/Child` of a library whose `/Parent`
/// references `/Source`, and `/B` references `/Parent/Child` of the
/// stage's own layer stack, where `/Parent` references `/Source` as
/// well. Each reaches `/Source/Child` through the ancestral reference of
/// its subroot target. Editing that site, then an opinion on the
/// target's parent, recomposes exactly the prims that read it and
/// matches a fresh composition each time.
///
/// Spec: AOUSD Core §10.2 (a subroot target's ancestral arcs); OpenUSD
/// `_BuildInitialPrimIndexFromAncestor` in `pxr/usd/pcp/primIndex.cpp`.
#[test]
fn ancestral_arc_source_edit_recomposes_subroot_referencing_prims() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let a = p(&mut store, "/A");
    let b = p(&mut store, "/B");
    let parent = p(&mut store, "/Parent");
    let child = p(&mut store, "/Parent/Child");
    let source_child = p(&mut store, "/Source/Child");
    let source = p(&mut store, "/Source");

    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        a,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), child)),
    );
    root.insert_prim(
        b,
        PrimSpec::def().with_reference(Reference::new(LayerId(1), child)),
    );
    root.insert_prim(
        parent,
        PrimSpec::def().with_reference(Reference::new(LayerId(1), source)),
    );
    root.insert_prim(child, PrimSpec::over());
    root.insert_prim(source, PrimSpec::def());
    root.insert_prim(
        source_child,
        PrimSpec::def().with_property(field_x, attr(1)),
    );
    store.insert_layer(root);

    let mut library = Layer::new(LayerId(2));
    library.insert_prim(
        parent,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), source)),
    );
    library.insert_prim(child, PrimSpec::def());
    library.insert_prim(source, PrimSpec::def());
    library.insert_prim(
        source_child,
        PrimSpec::def().with_property(field_x, attr(10)),
    );
    store.insert_layer(library);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_of = |live: &LiveStage, prim: PathId| {
        live.stage()
            .resolve_field_path(PropertyPath::new(prim, field_x))
            .unwrap()
            .value
    };
    assert_eq!(x_of(&live, a), Value::Int64(10));
    assert_eq!(x_of(&live, b), Value::Int64(1));
    assert_eq!(
        live.composed_prims_for_source(LayerId(2), source_child, &store),
        [a]
    );

    let edit = |store: &mut InMemoryStore, layer: LayerId, prim: PathId, value: i64| {
        store
            .layers
            .get_mut(&layer)
            .unwrap()
            .prims
            .get_mut(&prim)
            .unwrap()
            .set_property(field_x, attr(value));
    };

    edit(&mut store, LayerId(2), source_child, 20);
    live.notify_layer_prim_edits(LayerId(2), &[source_child]);
    assert_eq!(live.recompose(&mut store), [a]);
    assert_eq!(x_of(&live, a), Value::Int64(20));
    assert_matches_fresh(&live, &mut store, &[field_x]);

    edit(&mut store, LayerId(1), source_child, 2);
    live.notify_layer_prim_edits(LayerId(1), &[source_child]);
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&b), "`/B` reads `/Source/Child`");
    assert_eq!(x_of(&live, b), Value::Int64(2));
    assert_matches_fresh(&live, &mut store, &[field_x]);

    // An opinion on the target's parent is not an opinion of the
    // target: the parent's arcs reach it, its properties do not.
    edit(&mut store, LayerId(2), parent, 30);
    live.notify_layer_prim_edits(LayerId(2), &[parent]);
    assert!(live.recompose(&mut store).is_empty());
    assert_eq!(x_of(&live, a), Value::Int64(20));
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

/// `/R` references `/Parent/Child` and `/P` has a payload to it; the
/// library's `/Parent` references, and has a payload to, the
/// `defaultPrim` of a third layer, so each reaches `Child` of that
/// prim through an ancestral arc of its subroot target. Those arcs
/// depend on the `defaultPrim` as direct arcs do: a missing one is
/// reported for each destination, and setting and retargeting it
/// recompose both prims to match a fresh composition.
///
/// Spec: AOUSD Core §10.3.2.1 (an omitted prim path assumes the
/// `defaultPrim`), §10.2 (a subroot target's ancestral arcs).
#[test]
fn default_prim_edit_recomposes_prims_reaching_it_through_ancestral_arcs() {
    use crate::CompositionError;

    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let r = p(&mut store, "/R");
    let pl = p(&mut store, "/P");
    let parent = p(&mut store, "/Parent");
    let child = p(&mut store, "/Parent/Child");
    let first_tok = store.tokens.intern("First");
    let second_tok = store.tokens.intern("Second");

    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        r,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), child)),
    );
    root.insert_prim(
        pl,
        PrimSpec::def().with_payload(Reference::new(LayerId(2), child)),
    );
    store.insert_layer(root);

    let mut library = Layer::new(LayerId(2));
    library.insert_prim(
        parent,
        PrimSpec::def()
            .with_reference(Reference::to_default_prim(LayerId(3)))
            .with_payload(Reference::to_default_prim(LayerId(3))),
    );
    library.insert_prim(child, PrimSpec::def());
    store.insert_layer(library);

    let mut target = Layer::new(LayerId(3));
    for (name, value) in [("First", 1_i64), ("Second", 2_i64)] {
        let prim = p(&mut store, &alloc::format!("/{name}"));
        let prim_child = p(&mut store, &alloc::format!("/{name}/Child"));
        target.insert_prim(prim, PrimSpec::def());
        target.insert_prim(
            prim_child,
            PrimSpec::def().with_property(field_x, attr(value)),
        );
    }
    store.insert_layer(target);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_of = |live: &LiveStage, prim: PathId| {
        live.stage()
            .resolve_field_path(PropertyPath::new(prim, field_x))
            .map(|resolved| resolved.value)
    };
    assert_eq!(x_of(&live, r), None);
    assert_eq!(live.prims_using_default_prim(LayerId(3), &store), [pl, r]);
    let unresolved: Vec<PathId> = live
        .stage()
        .composition_errors()
        .iter()
        .filter_map(|error| match error {
            CompositionError::UnresolvedDefaultPrim(error) => {
                assert_eq!((error.layer, error.path), (LayerId(3), None));
                Some(error.prim)
            }
            _ => None,
        })
        .collect();
    assert!(unresolved.contains(&r) && unresolved.contains(&pl));
    assert_errors_match_fresh(&live, &mut store);

    for (default_prim, value) in [(first_tok, 1_i64), (second_tok, 2_i64)] {
        store.layers.get_mut(&LayerId(3)).unwrap().default_prim = Some(default_prim);
        live.notify_default_prim_edit(LayerId(3));
        let updated = live.recompose(&mut store);
        assert!(updated.contains(&r) && updated.contains(&pl));
        assert_eq!(x_of(&live, r), Some(Value::Int64(value)));
        assert_eq!(x_of(&live, pl), Some(Value::Int64(value)));
        assert!(live.stage().composition_errors().is_empty());
        assert_matches_fresh(&live, &mut store, &[field_x]);
        assert_errors_match_fresh(&live, &mut store);
    }

    // A `defaultPrim` naming no prim is reported with the path it names.
    let absent_tok = store.tokens.intern("Absent");
    let absent = p(&mut store, "/Absent");
    store.layers.get_mut(&LayerId(3)).unwrap().default_prim = Some(absent_tok);
    live.notify_default_prim_edit(LayerId(3));
    live.recompose(&mut store);
    assert_eq!(x_of(&live, r), None);
    let dangling = live
        .stage()
        .composition_errors()
        .iter()
        .filter(|error| {
            matches!(error, CompositionError::UnresolvedDefaultPrim(error)
                if error.layer == LayerId(3) && error.path == Some(absent))
        })
        .count();
    assert_eq!(
        dangling, 4,
        "the reference and the payload, for `/R` and `/P`"
    );
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_errors_match_fresh(&live, &mut store);
}

/// Regression: recomposing one sibling used to replace the root's child
/// list with the masked composition's partial list, dropping `/B` from
/// traversal while `has_prim(/B)` stayed true.
#[test]
fn prim_edit_preserves_sibling_hierarchy() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let prim_a = p(&mut store, "/A");
    let prim_b = p(&mut store, "/B");
    let prim_c = p(&mut store, "/C");
    let child = p(&mut store, "/A/Child");

    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(prim_a, PrimSpec::def().with_property(field_x, attr(1_i64)));
    layer.insert_prim(child, PrimSpec::def().with_property(field_x, attr(5_i64)));
    layer.insert_prim(prim_b, PrimSpec::def().with_property(field_x, attr(2_i64)));
    // `/C` references `/A`, so editing `/A` also recomposes `/C`.
    layer.insert_prim(
        prim_c,
        PrimSpec::def().with_reference(Reference::new(LayerId(1), prim_a)),
    );
    store.insert_layer(layer);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    assert_matches_fresh(&live, &mut store, &[field_x]);

    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .set_property(PropertyPath::new(prim_a, field_x), attr(10_i64));
    live.notify_prim_edit(prim_a);
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&prim_a), "A recomposed");
    assert!(updated.contains(&prim_c), "C depends on A");
    assert!(!updated.contains(&prim_b), "B untouched");
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_eq!(
        live.stage()
            .resolve_field_path(PropertyPath::new(prim_c, field_x))
            .unwrap()
            .value,
        Value::Int64(10),
        "reference sees the edit"
    );

    // Later notifications still reach every dependent.
    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .set_property(PropertyPath::new(prim_b, field_x), attr(20_i64));
    live.notify_layer_prim_edits(LayerId(1), &[prim_b]);
    let updated = live.recompose(&mut store);
    assert_eq!(updated, vec![prim_b], "only B recomposed");
    assert_matches_fresh(&live, &mut store, &[field_x]);

    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .set_property(PropertyPath::new(prim_a, field_x), attr(11_i64));
    live.notify_layer_prim_edits(LayerId(1), &[prim_a]);
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&prim_c), "C still depends on A");
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

/// An opinion edit that changes hierarchy (here, child order) cannot be
/// patched from a masked composition; it falls back to a rebuild.
#[test]
fn prim_edit_that_reorders_children_matches_fresh() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let parent = p(&mut store, "/P");
    let a = p(&mut store, "/P/A");
    let b = p(&mut store, "/P/B");
    let a_tok = store.tokens.intern("A");
    let b_tok = store.tokens.intern("B");

    let mut layer = Layer::new(LayerId(1));
    let mut parent_spec = PrimSpec::def();
    parent_spec.authored_children = vec![a_tok, b_tok];
    layer.insert_prim(parent, parent_spec);
    layer.insert_prim(a, PrimSpec::def().with_field(field_x, 1_i64));
    layer.insert_prim(b, PrimSpec::def().with_field(field_x, 2_i64));
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_matches_fresh(&live, &mut store, &[field_x]);

    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .prims
        .get_mut(&parent)
        .unwrap()
        .rare_mut()
        .prim_order = Some(vec![b_tok, a_tok]);
    live.notify_prim_edit(parent);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_eq!(live.stage().children_of(parent), Some(&[b, a][..]));
}

/// The same reorder edit on a hierarchy authored only through
/// `Layer::insert_prim`, which leaves `authored_children` empty.
#[test]
fn reorder_edit_without_authored_children_matches_fresh() {
    let mut store = InMemoryStore::default();
    let parent = p(&mut store, "/P");
    let a = p(&mut store, "/P/A");
    let b = p(&mut store, "/P/B");
    let a_tok = store.tokens.intern("A");
    let b_tok = store.tokens.intern("B");

    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(parent, PrimSpec::def());
    layer.insert_prim(a, PrimSpec::def());
    layer.insert_prim(b, PrimSpec::def());
    store.insert_layer(layer);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(live.stage().children_of(parent), Some(&[a, b][..]));

    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .prims
        .get_mut(&parent)
        .unwrap()
        .rare_mut()
        .prim_order = Some(vec![b_tok, a_tok]);
    live.notify_prim_edit(parent);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[]);
    assert_eq!(live.stage().children_of(parent), Some(&[b, a][..]));
}

/// Creating and removing children of a parent whose layer does not list
/// them composes what a fresh composition does. The stage keeps its
/// child index across edits: creations patch it, removals index the
/// layer anew, and value edits leave it alone.
///
/// Spec: AOUSD Core §11 (stage population). OpenUSD:
/// `PcpComposeSiteChildNames`.
#[test]
fn child_creations_and_removals_keep_the_child_index() {
    use crate::{EditTarget, Specifier, edit::Transaction};
    let mut store = InMemoryStore::default();
    let world = p(&mut store, "/World");
    let value = store.tokens.intern("x");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(world, PrimSpec::def());
    for i in 0..4 {
        let rock = p(&mut store, &alloc::format!("/World/Rock{i}"));
        layer.insert_prim(rock, PrimSpec::def());
    }
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let target = EditTarget::for_layer(LayerId(1));
    let index_work = |live: &LiveStage| {
        let work = live.recomposition_work();
        (work.child_index_rebuilds, work.child_index_patches)
    };

    let mut undo = Vec::new();
    for path in ["/World/Plant0", "/World/Plant1/Leaf", "/World/Rock1/Moss"] {
        let mut txn = Transaction::new();
        txn.create_prim(target.prim(p(&mut store, path)), Specifier::Def, None);
        undo.push(live.apply(&mut store, &txn).unwrap().inverse);
        assert_eq!(index_work(&live), (0, 1), "{path}");
        assert_fresh(&live, &mut store, value);
    }

    let mut txn = Transaction::new();
    txn.remove_spec(target.prim(p(&mut store, "/World/Rock2")));
    let restore = live.apply(&mut store, &txn).unwrap().inverse;
    assert_eq!(index_work(&live), (1, 0));
    assert_fresh(&live, &mut store, value);
    live.apply(&mut store, &restore).unwrap();
    assert_eq!(index_work(&live), (0, 1));
    assert_fresh(&live, &mut store, value);
    while let Some(inverse) = undo.pop() {
        live.apply(&mut store, &inverse).unwrap();
        assert_fresh(&live, &mut store, value);
    }

    let mut txn = Transaction::new();
    txn.create_property(
        target.property(PropertyPath::new(world, value)),
        PropertySpec::typed_attribute(crate::PropertyType::parse("double").unwrap())
            .with_default(Value::Double(1.0)),
    );
    live.apply(&mut store, &txn).unwrap();
    assert_eq!(index_work(&live), (0, 0), "a value edit re-indexes nothing");
    assert_fresh(&live, &mut store, value);

    // An edit made outside the stage patches the index too.
    let stone = p(&mut store, "/World/Stone");
    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .insert_prim(stone, PrimSpec::def());
    live.notify_changed_layers(&store);
    live.recompose(&mut store);
    assert_eq!(index_work(&live), (0, 1));
    assert_fresh(&live, &mut store, value);
}

/// Asserts that `live` composes what a fresh composition of `store`
/// does ([`assert_matches_fresh`]), inactive children included.
fn assert_lists_match_fresh(live: &LiveStage, store: &mut InMemoryStore) {
    assert_matches_fresh(live, store, &[]);
    let fresh = Stage::compose(store, live.root, live.options.clone());
    for prim in fresh.prim_paths() {
        assert_eq!(
            live.stage().all_children_of(prim),
            fresh.all_children_of(prim),
            "children with inactive ones differ for {prim:?}"
        );
    }
}

/// Creating, removing and undoing children of a parent that lists and
/// reorders them and holds an inactive child, and editing the parent's
/// specs in the same transaction, compose what a fresh composition
/// does. The partial composition composes the boundary parent's child
/// names once, with its index, and the merge takes its whole child
/// list: no boundary list is ordered by composing them again.
///
/// Spec: AOUSD Core §11.3.1 (child order from `primChildren` and
/// `primOrder`). OpenUSD: `PcpComposeSiteChildNames`,
/// `PcpPrimIndex::ComputePrimChildNames`.
#[test]
fn local_child_edits_compose_boundary_child_names_once() {
    use crate::{EditTarget, Specifier, edit::Transaction};
    let mut store = InMemoryStore::default();
    let world = p(&mut store, "/World");
    let [a, b, c, d, e] = ["A", "B", "C", "D", "E"].map(|name| store.tokens.intern(name));
    let path = |store: &mut InMemoryStore, name: &str| p(store, &alloc::format!("/World/{name}"));
    let mut layer = Layer::new(LayerId(1));
    let mut parent = PrimSpec::def();
    parent.authored_children = vec![a, b, c];
    parent.rare_mut().prim_order = Some(vec![c, a]);
    layer.insert_prim(world, parent);
    layer.insert_prim(path(&mut store, "A"), PrimSpec::def());
    layer.insert_prim(path(&mut store, "B"), PrimSpec::def().with_active(false));
    layer.insert_prim(path(&mut store, "C"), PrimSpec::def());
    layer.insert_prim(p(&mut store, "/Other"), PrimSpec::def());
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_lists_match_fresh(&live, &mut store);
    let target = EditTarget::for_layer(LayerId(1));
    let composed_once = |live: &LiveStage| {
        let work = live.recomposition_work();
        assert!(!work.full_rebuild, "{work:?}");
        assert_eq!(
            (work.boundary_lists_composed, work.boundary_lists_reordered),
            (1, 0),
            "{work:?}"
        );
    };

    let mut undo = Vec::new();
    let mut txn = Transaction::new();
    txn.create_prim(target.prim(path(&mut store, "D")), Specifier::Def, None);
    undo.push(live.apply(&mut store, &txn).unwrap().inverse);
    composed_once(&live);
    assert_lists_match_fresh(&live, &mut store);

    // The parent's reorder changes with the child it is created for.
    let mut txn = Transaction::new();
    txn.create_prim(target.prim(path(&mut store, "E")), Specifier::Def, None);
    txn.set_prim_order(target.prim(world), vec![e, b, d]);
    undo.push(live.apply(&mut store, &txn).unwrap().inverse);
    composed_once(&live);
    assert_lists_match_fresh(&live, &mut store);

    // The inactive child goes last: its parent then lists no children,
    // inactive ones included.
    for name in ["A", "C", "D", "E", "B"] {
        let mut txn = Transaction::new();
        txn.remove_spec(target.prim(path(&mut store, name)));
        undo.push(live.apply(&mut store, &txn).unwrap().inverse);
        composed_once(&live);
        assert_lists_match_fresh(&live, &mut store);
    }
    assert_eq!(live.stage().all_children_of(world), None);
    while let Some(inverse) = undo.pop() {
        live.apply(&mut store, &inverse).unwrap();
        assert_lists_match_fresh(&live, &mut store);
    }
    assert_eq!(
        live.stage().children_of(world),
        Some(&[path(&mut store, "C"), path(&mut store, "A")][..])
    );
}

/// Creating and removing children of a prim whose selected variant
/// branch authors children too recomposes the prim's namespace through
/// a masked composition, which composes the boundary parent's child
/// names once for its whole list, and matches a fresh composition.
///
/// Spec: AOUSD Core §11.3.1 (child order), §10.5 (variant branches
/// contribute children). OpenUSD: `PcpComposeSiteChildNames`.
#[test]
fn variant_branch_child_edits_compose_boundary_child_names_once() {
    use crate::{
        EditTarget, Specifier, VariantSetSpec, VariantSpec,
        edit::Transaction,
        spec_path::{SpecPath, VariantSelectionSite},
    };
    let mut store = InMemoryStore::default();
    let rock = p(&mut store, "/Rock");
    let [shape, smooth, moss, stone] =
        ["shape", "smooth", "Moss", "Stone"].map(|name| store.tokens.intern(name));
    let mut layer = Layer::new(LayerId(1));
    let mut spec = PrimSpec::def();
    let mut set = VariantSetSpec::default();
    set.variants.insert(
        smooth,
        VariantSpec {
            authored_children: vec![moss],
            ..VariantSpec::default()
        },
    );
    spec.rare_mut().variant_sets.insert(shape, set);
    spec.rare_mut()
        .variant_set_names
        .make_mut()
        .prepend
        .push(shape);
    spec.rare_mut().variant_selections.insert(shape, smooth);
    spec.authored_children = vec![stone];
    spec.rare_mut().prim_order = Some(vec![moss, stone]);
    layer.insert_prim(rock, spec);
    layer.insert_prim(
        p(&mut store, "/Rock/Moss"),
        PrimSpec::def().with_outer_variant_sites(vec![VariantSelectionSite {
            host_path: rock,
            set: shape,
            variant: smooth,
        }]),
    );
    layer.insert_prim(p(&mut store, "/Rock/Stone"), PrimSpec::def());
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_lists_match_fresh(&live, &mut store);
    let target = EditTarget::for_layer(LayerId(1));
    let branch = |store: &mut InMemoryStore, text: &str| {
        crate::edit::Address::spec(
            LayerId(1),
            SpecPath::parse(text, &store.tokens, &store.paths).expect("spec path"),
        )
    };

    let mut edits = [Transaction::new(), Transaction::new(), Transaction::new()];
    edits[0].create_prim(
        target.prim(p(&mut store, "/Rock/Pebble")),
        Specifier::Def,
        None,
    );
    edits[1].create_prim(
        branch(&mut store, "/Rock{shape=smooth}Lichen"),
        Specifier::Def,
        None,
    );
    edits[2].remove_spec(target.prim(p(&mut store, "/Rock/Stone")));
    let mut undo = Vec::new();
    for txn in edits {
        undo.push(live.apply(&mut store, &txn).unwrap().inverse);
        let work = live.recomposition_work();
        assert!(!work.full_rebuild, "{work:?}");
        assert_eq!(work.boundary_lists_reordered, 0, "{work:?}");
        assert!(work.boundary_lists_composed >= 1, "{work:?}");
        assert_lists_match_fresh(&live, &mut store);
    }
    while let Some(inverse) = undo.pop() {
        live.apply(&mut store, &inverse).unwrap();
        assert_lists_match_fresh(&live, &mut store);
    }
}

/// The work of a live edit: prim indexes composed and replaced, and
/// whether the stage was rebuilt.
type Work = (usize, usize, bool);

/// Applies `txn` to `live`, checks that the stage composes what a fresh
/// composition does, and that the edit was recomposed with the `work`
/// given, as `(composed, replaced, full rebuild)`, and reported with the
/// `resynced` and `info` prims given, by path.
fn apply_root_edit(
    live: &mut LiveStage,
    store: &mut InMemoryStore,
    txn: &Transaction,
    work: Work,
    resynced: &[&str],
    info: &[&str],
) -> Transaction {
    let applied = live.apply(store, txn).unwrap();
    let paths = |store: &mut InMemoryStore, names: &[&str]| -> Vec<PathId> {
        names.iter().map(|name| p(store, name)).collect()
    };
    let done = live.recomposition_work();
    assert_eq!(
        (
            done.composed_prim_indexes,
            done.replaced_prim_indexes,
            done.full_rebuild
        ),
        work,
        "{resynced:?}: {done:?}"
    );
    if !done.full_rebuild {
        // The pseudo-root, or each boundary parent, composes its child
        // names once.
        assert_eq!(done.boundary_lists_reordered, 0, "{done:?}");
        assert!(done.boundary_lists_composed > 0, "{done:?}");
    }
    assert_eq!(applied.changes.resynced, paths(store, resynced));
    assert_eq!(applied.changes.changed_info_only, paths(store, info));
    assert_lists_match_fresh(live, store);
    applied.inverse
}

/// Creating and removing root prims, reordering them, editing
/// `defaultPrim` and adding a sublayer, then undoing each, on a layer
/// built without a pseudo-root spec, compose what a fresh composition
/// does. A root prim created or removed resyncs that prim alone, with
/// the pseudo-root's child list composed once and the pseudo-root not
/// reported, even when the first one brings the pseudo-root's spec into
/// being and its undo takes it away. A reorder and a `defaultPrim` edit
/// resync the stage; a sublayer, whose root prim alone is composed, the
/// rest carried across, resyncs the root prim it defines and changes `/`
/// info-only.
///
/// Spec: AOUSD Core §11.3.1 (child order), §10.3.1 (layer stacks),
/// §7.6.1.2.3 (`defaultPrim`). OpenUSD resyncs the child a spec is added
/// or removed for, and the pseudo-root for a reorder of its children,
/// a significant layer stack change or a `defaultPrim` with none before
/// (`PcpChanges::DidChange`, `UsdStage::_ProcessChange` on
/// `didReorderChildren`).
#[test]
fn root_prim_edits_resync_only_the_root_prims_they_change() {
    use crate::{EditTarget, Specifier};
    let mut store = InMemoryStore::default();
    let field = store.tokens.intern("x");
    let mut layer = Layer::new(LayerId(1));
    for name in ["/World", "/World/A", "/World/A/X", "/Rock", "/Rock/Moss"] {
        let path = p(&mut store, name);
        layer.insert_prim(path, PrimSpec::def().with_property(field, attr(1)));
    }
    store.insert_layer(layer);
    let mut sublayer = Layer::new(LayerId(2));
    sublayer.insert_prim(p(&mut store, "/Pebble"), PrimSpec::def());
    store.insert_layer(sublayer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let root = p(&mut store, "/");
    let target = EditTarget::for_layer(LayerId(1));
    let create = |store: &mut InMemoryStore, path: &str| {
        let mut txn = Transaction::new();
        txn.create_prim(target.prim(p(store, path)), Specifier::Def, None);
        txn
    };
    let mut undo = Vec::new();

    // The first root prim authored creates the pseudo-root's spec.
    let txn = create(&mut store, "/Plant");
    undo.push(apply_root_edit(
        &mut live,
        &mut store,
        &txn,
        (2, 2, false),
        &["/Plant"],
        &[],
    ));
    assert!(store.layers[&LayerId(1)].prims.contains_key(&root));
    let txn = create(&mut store, "/Fern");
    undo.push(apply_root_edit(
        &mut live,
        &mut store,
        &txn,
        (2, 1, false),
        &["/Fern"],
        &[],
    ));
    let mut txn = Transaction::new();
    txn.remove_spec(target.prim(p(&mut store, "/Rock")));
    undo.push(apply_root_edit(
        &mut live,
        &mut store,
        &txn,
        (1, 2, false),
        &["/Rock"],
        &[],
    ));

    let names = ["Fern", "World"].map(|name| store.tokens.intern(name));
    let mut txn = Transaction::new();
    txn.set_prim_order(target.prim(root), names.to_vec());
    undo.push(apply_root_edit(
        &mut live,
        &mut store,
        &txn,
        (6, 6, true),
        &["/"],
        &[],
    ));
    let key = store.tokens.intern("defaultPrim");
    let mut txn = Transaction::new();
    txn.set_layer_metadata(LayerId(1), key, FieldValue::Value(Value::Token(names[0])));
    undo.push(apply_root_edit(
        &mut live,
        &mut store,
        &txn,
        (6, 6, true),
        &["/"],
        &[],
    ));
    let mut txn = Transaction::new();
    txn.insert_sublayer(LayerId(1), 0, SublayerEntry::new(LayerId(2)));
    undo.push(apply_root_edit(
        &mut live,
        &mut store,
        &txn,
        (2, 2, false),
        &["/Pebble"],
        &["/"],
    ));

    let expected: [(Work, &[&str], &[&str]); 6] = [
        // Removing the first root prim takes the pseudo-root's spec too.
        ((1, 2, false), &["/Plant"], &[]),
        ((1, 1, false), &["/Fern"], &[]),
        ((3, 2, false), &["/Rock"], &[]),
        ((6, 6, true), &["/"], &[]),
        ((6, 6, true), &["/"], &[]),
        ((1, 2, false), &["/Pebble"], &["/"]),
    ];
    for (inverse, (work, resynced, info)) in undo.iter().rev().zip(expected.iter().rev()) {
        apply_root_edit(&mut live, &mut store, inverse, *work, resynced, info);
    }
    assert!(!store.layers[&LayerId(1)].prims.contains_key(&root));
}

/// Renaming a root prim and reparenting prims to and from the root, on
/// a layer listing its children as one read from USDA does, rewrites
/// the parents' child lists: each edit, and its undo, resyncs the moved
/// subtrees alone and composes what a fresh composition does, whether
/// the stage takes the local path or, with a reference, the general one.
///
/// Spec: AOUSD Core §11.3.1 (child order from `primChildren`). OpenUSD:
/// `UsdNamespaceEditor`, whose edits `PcpChanges::DidChange` resyncs at
/// the old and new paths.
#[test]
fn root_namespace_edits_resync_only_the_moved_prims() {
    use crate::{EditTarget, NamespaceEdit, TargetPath};
    for general in [false, true] {
        let mut store = InMemoryStore::default();
        let field = store.tokens.intern("x");
        let mut layer = Layer::new(LayerId(1));
        let mut roots = vec![];
        for (name, children) in [
            ("/World", &["A"][..]),
            ("/World/A", &["X"]),
            ("/World/A/X", &[]),
            ("/Rock", &["Moss"]),
            ("/Rock/Moss", &[]),
        ] {
            let path = p(&mut store, name);
            let children = children.iter().map(|c| store.tokens.intern(c)).collect();
            let spec = PrimSpec::def()
                .with_children(children)
                .with_property(field, attr(1));
            layer.insert_prim(path, spec);
        }
        roots.extend(["World", "Rock"].map(|name| store.tokens.intern(name)));
        if general {
            let lib = p(&mut store, "/Lib");
            layer.insert_prim(lib, PrimSpec::def());
            let reference = Reference::new(LayerId(1), lib);
            layer.insert_prim(
                p(&mut store, "/Ref"),
                PrimSpec::def().with_reference(reference),
            );
            roots.extend(["Lib", "Ref"].map(|name| store.tokens.intern(name)));
        }
        let root = p(&mut store, "/");
        layer.insert_prim(root, PrimSpec::default().with_children(roots));
        store.insert_layer(layer);
        let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
        assert_eq!(live.local_index(&store).is_some(), !general);
        let target = EditTarget::for_layer(LayerId(1));
        let moves = [
            (
                "/World",
                "/Stone",
                (4, 7, false),
                ["/Stone", "/World"],
                &[][..],
            ),
            ("/Stone/A", "/A", (4, 6, false), ["/A", "/Stone/A"], &[]),
            (
                "/Rock",
                "/Stone/Rock",
                (4, 6, false),
                ["/Rock", "/Stone/Rock"],
                &[],
            ),
        ];
        let mut undo = Vec::new();
        for (from, to, work, resynced, info) in moves {
            let (from, to) = (p(&mut store, from), p(&mut store, to));
            let edit = NamespaceEdit::prepare(
                live.stage(),
                &mut store,
                &target,
                TargetPath::Prim(from),
                TargetPath::Prim(to),
            )
            .unwrap();
            let txn = edit.transaction().clone();
            undo.push((
                apply_root_edit(&mut live, &mut store, &txn, work, &resynced, info),
                (work, resynced, info),
            ));
        }
        while let Some((inverse, (work, resynced, info))) = undo.pop() {
            apply_root_edit(&mut live, &mut store, &inverse, work, &resynced, info);
        }
    }
}

/// Renaming and reparenting a child its parent's `primOrder` lists
/// leaves the order as it is, as `UsdNamespaceEditor` does: the moved
/// child's old name stays listed and its new one is not, so renaming it
/// back, or moving it home, restores the original child order. Each
/// edit resyncs the moved prim alone, reports neither parent (OpenUSD
/// resyncs the old and new paths alone), and composes what a fresh
/// composition does.
///
/// Spec: AOUSD Core §7.6.2.4.5 (`primOrder`), §11.3.1 (child order).
/// OpenUSD: `UsdNamespaceEditor`, which applies `SdfLayer::Apply`
/// (`Sdf_ChildrenUtils::MoveChildForBatchNamespaceEdit`).
#[test]
fn namespace_edits_keep_the_parent_prim_order() {
    use crate::{EditTarget, NamespaceEdit, TargetPath};
    let mut store = InMemoryStore::default();
    let [a, b, c, world_name, other_name] =
        ["A", "B", "C", "World", "Other"].map(|name| store.tokens.intern(name));
    let world = p(&mut store, "/World");
    let mut layer = Layer::new(LayerId(1));
    let root = p(&mut store, "/");
    layer.insert_prim(
        root,
        PrimSpec::default().with_children(vec![world_name, other_name]),
    );
    let parent = PrimSpec::def()
        .with_children(vec![a, b, c])
        .with_prim_order(vec![c, a]);
    layer.insert_prim(world, parent);
    for name in ["/World/A", "/World/B", "/World/C", "/Other"] {
        let path = p(&mut store, name);
        layer.insert_prim(path, PrimSpec::def());
    }
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let children =
        |live: &LiveStage, store: &InMemoryStore, prim: PathId| -> Vec<alloc::string::String> {
            live.stage()
                .children_of(prim)
                .unwrap_or_default()
                .iter()
                .map(|child| store.paths.display(*child, &store.tokens))
                .collect()
        };
    assert_eq!(
        children(&live, &store, world),
        ["/World/C", "/World/A", "/World/B"]
    );
    let target = EditTarget::for_layer(LayerId(1));
    let moves = [
        (
            "/World/A",
            "/World/Z",
            (3, 3, false),
            ["/World/A", "/World/Z"],
            &[][..],
        ),
        (
            "/World/Z",
            "/World/A",
            (3, 3, false),
            ["/World/A", "/World/Z"],
            &[],
        ),
        (
            "/World/C",
            "/Other/C",
            (4, 4, false),
            ["/Other/C", "/World/C"],
            &[],
        ),
        (
            "/Other/C",
            "/World/C",
            (4, 4, false),
            ["/Other/C", "/World/C"],
            &[],
        ),
    ];
    let mut orders = Vec::new();
    for (from, to, work, resynced, info) in moves {
        let (from, to) = (p(&mut store, from), p(&mut store, to));
        let edit = NamespaceEdit::prepare(
            live.stage(),
            &mut store,
            &target,
            TargetPath::Prim(from),
            TargetPath::Prim(to),
        )
        .unwrap();
        let txn = edit.transaction().clone();
        apply_root_edit(&mut live, &mut store, &txn, work, &resynced, info);
        assert_eq!(
            store.layers[&LayerId(1)].prims[&world].prim_order(),
            Some(&[c, a][..])
        );
        orders.push(children(&live, &store, world));
    }
    assert_eq!(
        orders,
        [
            vec!["/World/Z", "/World/B", "/World/C"],
            vec!["/World/C", "/World/A", "/World/B"],
            vec!["/World/A", "/World/B"],
            vec!["/World/C", "/World/A", "/World/B"],
        ]
    );
}

/// On a stage whose arcs keep it off the local path, creating and
/// removing prims, root prims among them, resyncs the prim alone, as
/// the local path does: the parent whose child list gained or lost it
/// is not reported, whether or not its spec changed. A parent beneath
/// the pseudo-root keeps its index: only the prim and the pseudo-root's
/// are replaced.
///
/// Spec: AOUSD Core §11.3.1 (child order). OpenUSD:
/// `UsdNotice::ObjectsChanged::GetChangedInfoOnlyPaths` does not list
/// the parent (`SdfLayer::_PrimPushChild` records no field change).
#[test]
fn general_structural_edits_resync_only_the_prims_they_change() {
    use crate::{EditTarget, Specifier};
    let mut store = InMemoryStore::default();
    let field = store.tokens.intern("x");
    let mut layer = Layer::new(LayerId(1));
    for name in ["/World", "/World/A", "/World/A/X", "/Rock", "/Lib"] {
        let path = p(&mut store, name);
        layer.insert_prim(path, PrimSpec::def().with_property(field, attr(1)));
    }
    let reference = Reference::new(LayerId(1), p(&mut store, "/Lib"));
    layer.insert_prim(
        p(&mut store, "/Ref"),
        PrimSpec::def().with_reference(reference),
    );
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert!(live.local_index(&store).is_none());
    let target = EditTarget::for_layer(LayerId(1));
    let mut undo = Vec::new();
    for (remove, path, work) in [
        (true, "/Rock", (1, 2, false)),
        (true, "/World/A/X", (3, 1, false)),
        (false, "/World/B", (3, 1, false)),
        (false, "/Plant", (2, 2, false)),
    ] {
        let mut txn = Transaction::new();
        let at = target.prim(p(&mut store, path));
        if remove {
            txn.remove_spec(at);
        } else {
            txn.create_prim(at, Specifier::Def, None);
        }
        let inverse = apply_root_edit(&mut live, &mut store, &txn, work, &[path], &[]);
        undo.push((inverse, path));
    }
    while let Some((inverse, path)) = undo.pop() {
        let applied = live.apply(&mut store, &inverse).unwrap();
        assert_eq!(applied.changes.resynced, [p(&mut store, path)]);
        assert!(applied.changes.changed_info_only.is_empty());
        assert_lists_match_fresh(&live, &mut store);
    }
}

/// Child order folds layer by layer: each layer appends its children,
/// then reorders the names gathered so far. Editing the weaker layer's
/// children or reorder recomposes to the same order as a fresh
/// composition.
///
/// Spec: AOUSD Core §11 (stage population). OpenUSD:
/// `PcpComposeSiteChildNames` in `pxr/usd/pcp/composeSite.cpp`.
#[test]
fn child_order_edits_in_a_sublayer_match_fresh() {
    let mut store = InMemoryStore::default();
    let parent = p(&mut store, "/P");
    let [a, b, c, d, e] = ["a", "b", "c", "d", "e"].map(|name| {
        let path = p(&mut store, &alloc::format!("/P/{name}"));
        (store.tokens.intern(name), path)
    });

    // The weaker layer lists `a b c` and reorders them `c b a`.
    let mut weak = Layer::new(LayerId(2));
    let mut weak_parent = PrimSpec::def();
    weak_parent.authored_children = vec![a.0, b.0, c.0];
    weak_parent.rare_mut().prim_order = Some(vec![c.0, b.0, a.0]);
    weak.insert_prim(parent, weak_parent);
    for (_, child) in [a, b, c] {
        weak.insert_prim(child, PrimSpec::def());
    }
    store.insert_layer(weak);

    // The stronger layer adds `d` and reorders `a d`: `c b` stay in front.
    let mut strong = Layer::new(LayerId(1));
    strong.sublayers = vec![SublayerEntry::new(LayerId(2))];
    let mut strong_parent = PrimSpec::over();
    strong_parent.authored_children = vec![d.0];
    strong_parent.rare_mut().prim_order = Some(vec![a.0, d.0]);
    strong.insert_prim(parent, strong_parent);
    strong.insert_prim(d.1, PrimSpec::def());
    store.insert_layer(strong);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(
        live.stage().children_of(parent),
        Some(&[c.1, b.1, a.1, d.1][..])
    );
    assert_matches_fresh(&live, &mut store, &[]);

    // The weaker layer adds `e` and reorders `e a b`, and `b` carries
    // `c` along; the stronger reorder leaves `e` in front, and `a`
    // carries `b c` along.
    let weak = store.layers.get_mut(&LayerId(2)).unwrap();
    weak.insert_prim(e.1, PrimSpec::def());
    let weak_parent = weak.prims.get_mut(&parent).unwrap();
    weak_parent.authored_children.push(e.0);
    weak_parent.rare_mut().prim_order = Some(vec![e.0, a.0, b.0]);
    live.notify_layer_prim_edits(LayerId(2), &[parent, e.1]);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[]);
    assert_eq!(
        live.stage().children_of(parent),
        Some(&[e.1, a.1, b.1, c.1, d.1][..])
    );
}

/// Path expressions authored across a reference are anchored and
/// mapped into the referencing prim, and `%_` splices in the weaker
/// one; editing the referenced expression recomposes to the same values
/// as a fresh composition.
///
/// Spec: AOUSD Core §10 (composition arcs map namespace), §12.3.
/// OpenUSD: `PcpMapFunction::MapSourceToTarget(SdfPathExpression)` and
/// `SdfPathExpression::ComposeOver`.
#[test]
fn path_expression_edits_across_a_reference_match_fresh() {
    let mut store = InMemoryStore::default();
    let field = store.tokens.intern("members");
    let part = p(&mut store, "/Part");
    let gear = p(&mut store, "/Gear");
    let expression =
        |text: &str| PropertySpec::attribute().with_default(Value::PathExpression(text.into()));

    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        part,
        PrimSpec::def()
            .with_reference(Reference::new(LayerId(2), gear))
            .with_property(field, expression("/Part/Axle %_")),
    );
    store.insert_layer(root);
    let mut asset = Layer::new(LayerId(2));
    asset.insert_prim(
        gear,
        PrimSpec::def().with_property(field, expression(".//")),
    );
    store.insert_layer(asset);

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let members = |live: &LiveStage| {
        live.stage()
            .resolve_field_path(PropertyPath::new(part, field))
            .map(|resolved| resolved.value)
    };
    assert_eq!(
        members(&live),
        Some(Value::PathExpression("/Part/Axle /Part//".into()))
    );

    store
        .layers
        .get_mut(&LayerId(2))
        .unwrap()
        .prims
        .get_mut(&gear)
        .unwrap()
        .set_property(field, expression("Tooth /Elsewhere"));
    live.notify_layer_prim_edits(LayerId(2), &[gear]);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[field]);
    assert_eq!(
        members(&live),
        Some(Value::PathExpression("/Part/Axle /Part/Tooth".into()))
    );
}

/// Opinions and arcs authored beneath an instance never contribute:
/// editing them, or toggling `instanceable`, recomposes to the same stage
/// as a fresh composition. A prim that becomes or stops being an
/// instance recomposes its descendants.
///
/// Spec: AOUSD Core §11.3.3 (scene graph instancing). OpenUSD:
/// `_ConvertNodeForChild` in `pxr/usd/pcp/primIndex.cpp`.
#[test]
fn instance_edits_match_fresh() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let leaf_tok = store.tokens.intern("Leaf");
    let seedling = p(&mut store, "/Seedling");
    let seedling_leaf = p(&mut store, "/Seedling/Leaf");
    let stray = p(&mut store, "/Stray");
    let stray_leaf = p(&mut store, "/Stray/Leaf");
    let grove = p(&mut store, "/Grove");
    let grove_leaf = p(&mut store, "/Grove/Leaf");

    let mut layer = Layer::new(LayerId(1));
    let mut parent = PrimSpec::def();
    parent.authored_children = vec![leaf_tok];
    layer.insert_prim(seedling, parent.clone());
    layer.insert_prim(
        seedling_leaf,
        PrimSpec::def().with_property(field_x, attr(1)),
    );
    layer.insert_prim(stray, parent);
    layer.insert_prim(stray_leaf, PrimSpec::def().with_property(field_x, attr(9)));
    let mut instance = PrimSpec::def().with_reference(Reference::new(LayerId(1), seedling));
    instance.instanceable = Some(true);
    instance.authored_children = vec![leaf_tok];
    layer.insert_prim(grove, instance);
    // The instance descendant authors a reference and a value.
    layer.insert_prim(
        grove_leaf,
        PrimSpec::over()
            .with_reference(Reference::new(LayerId(1), stray_leaf))
            .with_property(field_x, attr(5)),
    );
    store.insert_layer(layer);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_of = |live: &LiveStage| {
        live.stage()
            .resolve_field_path(PropertyPath::new(grove_leaf, field_x))
            .map(|resolved| resolved.value)
    };
    assert_eq!(x_of(&live), Some(Value::Int64(1)), "from the prototype");

    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .prims
        .get_mut(&grove_leaf)
        .unwrap()
        .set_property(field_x, attr(6));
    live.notify_layer_prim_edits(LayerId(1), &[grove_leaf]);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_eq!(
        x_of(&live),
        Some(Value::Int64(1)),
        "the local value is inert"
    );

    let set_instanceable = |store: &mut InMemoryStore, value: bool| {
        let layer = store.layers.get_mut(&LayerId(1)).unwrap();
        layer.prims.get_mut(&grove).unwrap().instanceable = Some(value);
    };
    set_instanceable(&mut store, false);
    live.notify_prim_edit(grove);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_eq!(x_of(&live), Some(Value::Int64(6)), "the local value wins");

    set_instanceable(&mut store, true);
    live.notify_prim_edit(grove);
    live.recompose(&mut store);
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_eq!(x_of(&live), Some(Value::Int64(1)));
}

/// Asserts that `live` reports the same composition errors as a fresh
/// composition, in the same order.
fn assert_errors_match_fresh(live: &LiveStage, store: &mut InMemoryStore) {
    let fresh = Stage::compose(store, live.root, live.options.clone());
    assert_eq!(
        live.stage().composition_errors(),
        fresh.composition_errors(),
        "composition errors differ"
    );
}

/// Editing an asset's `defaultPrim` retargets every reference and payload
/// with no authored prim path to that asset; each edit, once notified,
/// recomposes to the same stage as a clean composition.
///
/// Spec: AOUSD Core §10.3.2.1 (an omitted prim path assumes the target
/// layer's `defaultPrim`).
#[test]
fn default_prim_edit_recomposes_dependent_placements() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let a = p(&mut store, "/A");
    let b = p(&mut store, "/B");
    let c = p(&mut store, "/C");
    let model = p(&mut store, "/Model");
    let model_child = p(&mut store, "/Model/ModelChild");
    let other = p(&mut store, "/Other");
    let other_child = p(&mut store, "/Other/OtherChild");
    let model_tok = store.tokens.intern("Model");
    let other_tok = store.tokens.intern("Other");
    let model_child_tok = store.tokens.intern("ModelChild");
    let other_child_tok = store.tokens.intern("OtherChild");

    let mut root = Layer::new(LayerId(1));
    root.insert_prim(
        a,
        PrimSpec::def().with_reference(Reference::to_default_prim(LayerId(2))),
    );
    root.insert_prim(
        b,
        PrimSpec::def()
            .with_payload(Reference::to_default_prim(LayerId(2)))
            .with_property(field_x, attr(5_i64)),
    );
    root.insert_prim(
        c,
        PrimSpec::def().with_reference(Reference::new(LayerId(2), other)),
    );
    store.insert_layer(root);

    let mut asset = Layer::new(LayerId(2));
    asset.default_prim = Some(model_tok);
    asset.insert_prim(
        model,
        PrimSpec::def()
            .with_children(vec![model_child_tok])
            .with_property(field_x, attr(1_i64)),
    );
    asset.insert_prim(model_child, PrimSpec::def());
    asset.insert_prim(
        other,
        PrimSpec::def()
            .with_children(vec![other_child_tok])
            .with_property(field_x, attr(2_i64)),
    );
    asset.insert_prim(other_child, PrimSpec::def());
    store.insert_layer(asset);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    assert_eq!(live.prims_using_default_prim(LayerId(2), &store), [a, b]);
    assert!(live.prims_using_default_prim(LayerId(1), &store).is_empty());
    assert_matches_fresh(&live, &mut store, &[field_x]);

    store
        .layers
        .get_mut(&LayerId(2))
        .unwrap()
        .set_property(PropertyPath::new(model, field_x), attr(3));
    live.notify_layer_prim_edits(LayerId(2), &[model]);
    live.recompose(&mut store);
    assert_eq!(live.prims_using_default_prim(LayerId(2), &store), [a, b]);
    assert_matches_fresh(&live, &mut store, &[field_x]);

    let a_child = |live: &LiveStage, store: &mut InMemoryStore, name: &str| {
        let child = p(store, &alloc::format!("/A/{name}"));
        live.stage().children_of(a) == Some(&[child][..])
    };
    assert!(a_child(&live, &mut store, "ModelChild"));

    // Nothing targets the root layer's `defaultPrim`, and an opinion
    // edit keeps the recorded dependencies.
    live.notify_default_prim_edit(LayerId(1));
    assert!(live.recompose(&mut store).is_empty());
    live.notify_prim_edit(a);
    assert_eq!(live.recompose(&mut store), [a]);
    assert_eq!(live.prims_using_default_prim(LayerId(2), &store), [a, b]);
    assert_matches_fresh(&live, &mut store, &[field_x]);

    // Retarget: `/A` and `/B` now compose `/Other`; `/C` is unchanged.
    store.layers.get_mut(&LayerId(2)).unwrap().default_prim = Some(other_tok);
    live.notify_default_prim_edit(LayerId(2));
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&a) && updated.contains(&b));
    assert!(a_child(&live, &mut store, "OtherChild"));
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_errors_match_fresh(&live, &mut store);

    // Clear: both arcs are unresolved and contribute nothing.
    store.layers.get_mut(&LayerId(2)).unwrap().default_prim = None;
    live.notify_default_prim_edit(LayerId(2));
    live.recompose(&mut store);
    assert!(live.stage().children_of(a).unwrap_or(&[]).is_empty());
    assert_eq!(live.stage().composition_errors().len(), 2);
    assert_eq!(
        live.prims_using_default_prim(LayerId(2), &store),
        [a, b],
        "unresolved arcs still depend on the `defaultPrim`"
    );
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_errors_match_fresh(&live, &mut store);

    // Author it again: the placements resolve and the errors go away.
    store.layers.get_mut(&LayerId(2)).unwrap().default_prim = Some(model_tok);
    live.notify_default_prim_edit(LayerId(2));
    live.recompose(&mut store);
    assert!(a_child(&live, &mut store, "ModelChild"));
    assert_eq!(live.stage().composition_errors(), []);
    assert_matches_fresh(&live, &mut store, &[field_x]);
    assert_errors_match_fresh(&live, &mut store);
}

/// A scoped recomposition replaces the unresolved `defaultPrim` errors of
/// the prims it recomposes, keeping the others.
#[test]
fn scoped_recompose_keeps_default_prim_errors() {
    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let a = p(&mut store, "/A");
    let b = p(&mut store, "/B");

    let mut root = Layer::new(LayerId(1));
    for prim in [a, b] {
        root.insert_prim(
            prim,
            PrimSpec::def()
                .with_reference(Reference::to_default_prim(LayerId(2)))
                .with_property(field_x, attr(1_i64)),
        );
    }
    store.insert_layer(root);
    store.insert_layer(Layer::new(LayerId(2)));

    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(live.stage().composition_errors().len(), 2);

    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .set_property(PropertyPath::new(a, field_x), attr(2_i64));
    live.notify_prim_edit(a);
    assert_eq!(live.recompose(&mut store), [a]);
    assert_eq!(live.stage().composition_errors().len(), 2);
    assert_errors_match_fresh(&live, &mut store);
    assert_matches_fresh(&live, &mut store, &[field_x]);
}

/// `/A` references a library prim from a sublayer with an offset, so
/// its samples, and those of its namespace child, are read on that
/// sublayer's timeline. Editing the sublayer's offset and scale and
/// notifying the sublayer's layer recomposes both prims to match a
/// fresh composition, at the default time and at every probed time.
///
/// Spec: AOUSD Core §12.3.2.1 (layer offsets on sublayers and
/// references). OpenUSD: `_EvalRefOrPayloadArcs` in
/// `pxr/usd/pcp/primIndex.cpp`.
#[test]
fn sublayer_offset_edit_retimes_arcs_it_authors() {
    use crate::{LayerOffset, Time};

    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let a = p(&mut store, "/A");
    let a_child = p(&mut store, "/A/Child");
    let source = p(&mut store, "/Source");
    let source_child = p(&mut store, "/Source/Child");
    let sampled = |samples: [(f64, f64); 2]| {
        PropertySpec::attribute()
            .with_time_samples(samples.map(|(t, v)| (t, Value::Double(v))).to_vec())
    };

    let mut root = Layer::new(LayerId(1));
    root.sublayers = vec![SublayerEntry::with_offset(
        LayerId(2),
        LayerOffset {
            offset: 10.0,
            scale: 1.0,
        },
    )];
    store.insert_layer(root);

    let mut sub = Layer::new(LayerId(2));
    let mut reference = Reference::with_asset(LayerId(3), source, "library.usda");
    reference.layer_offset = LayerOffset {
        offset: 5.0,
        scale: 1.0,
    };
    sub.insert_prim(a, PrimSpec::def().with_reference(reference));
    store.insert_layer(sub);

    let mut library = Layer::new(LayerId(3));
    library.insert_prim(
        source,
        PrimSpec::def().with_property(field_x, sampled([(0.0, 0.0), (10.0, 100.0)])),
    );
    library.insert_prim(
        source_child,
        PrimSpec::def().with_property(field_x, sampled([(0.0, 0.0), (4.0, 8.0)])),
    );
    store.insert_layer(library);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_at = |stage: &Stage, prim: PathId, time: f64| {
        stage
            .resolve_property_path_at_time(PropertyPath::new(prim, field_x), Time::at(time))
            .map(|resolved| resolved.value)
    };
    // 10 (the sublayer) + 5 (the reference).
    assert_eq!(x_at(live.stage(), a, 20.0), Some(Value::Double(50.0)));
    assert_eq!(x_at(live.stage(), a_child, 17.0), Some(Value::Double(4.0)));

    store.layers.get_mut(&LayerId(1)).unwrap().sublayers[0].offset = LayerOffset {
        offset: 4.0,
        scale: 2.0,
    };
    live.notify_layer_edit(LayerId(2));
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&a), "`/A` authors its arc in the sublayer");
    assert!(updated.contains(&a_child), "`/A/Child` reads the arc");
    // 4 + 2 * (5 + t).
    assert_eq!(x_at(live.stage(), a, 19.0), Some(Value::Double(25.0)));
    assert_eq!(x_at(live.stage(), a_child, 18.0), Some(Value::Double(4.0)));
    assert_matches_fresh(&live, &mut store, &[field_x]);

    let fresh = Stage::compose(&mut store, LayerId(1), live.options.clone());
    for prim in [a, a_child] {
        for time in [0.0, 13.0, 14.0, 18.0, 22.0, 24.0, 34.0, 40.0] {
            assert_eq!(
                x_at(live.stage(), prim, time),
                x_at(&fresh, prim, time),
                "{prim:?} at {time}"
            );
        }
    }
}

/// Regression: `/A` references `/Source` from a sublayer with an
/// offset; `/Source` references `/Other`, which supplies `Child` and has
/// a payload to `/Extra`, which supplies `Deep`. Neither child has a
/// spec in the library `/A` references, only in the layers its nested
/// arcs reach, and both are read on the sublayer's timeline. Editing
/// the sublayer's offset recomposes them, as a fresh composition does.
///
/// Spec: AOUSD Core §12.3.2.1 (offsets compose along a chain of arcs).
#[test]
fn sublayer_offset_edit_retimes_prims_of_nested_arcs() {
    use crate::{LayerOffset, Time};

    let mut store = InMemoryStore::default();
    let field_x = store.tokens.intern("x");
    let a = p(&mut store, "/A");
    let a_child = p(&mut store, "/A/Child");
    let a_deep = p(&mut store, "/A/Deep");
    let source = p(&mut store, "/Source");
    let other = p(&mut store, "/Other");
    let other_child = p(&mut store, "/Other/Child");
    let extra = p(&mut store, "/Extra");
    let extra_deep = p(&mut store, "/Extra/Deep");
    let sampled = |samples: [(f64, f64); 2]| {
        PropertySpec::attribute()
            .with_time_samples(samples.map(|(t, v)| (t, Value::Double(v))).to_vec())
    };

    let mut root = Layer::new(LayerId(1));
    root.sublayers = vec![SublayerEntry::with_offset(
        LayerId(2),
        LayerOffset {
            offset: 10.0,
            scale: 1.0,
        },
    )];
    store.insert_layer(root);

    let mut sub = Layer::new(LayerId(2));
    let mut reference = Reference::with_asset(LayerId(3), source, "library.usda");
    reference.layer_offset = LayerOffset {
        offset: 5.0,
        scale: 1.0,
    };
    sub.insert_prim(a, PrimSpec::def().with_reference(reference));
    store.insert_layer(sub);

    let mut library = Layer::new(LayerId(3));
    library.insert_prim(
        source,
        PrimSpec::def().with_reference(Reference::with_asset(LayerId(4), other, "other.usda")),
    );
    store.insert_layer(library);

    let mut asset = Layer::new(LayerId(4));
    asset.insert_prim(
        other,
        PrimSpec::def().with_payload(Reference::with_asset(LayerId(5), extra, "extra.usda")),
    );
    asset.insert_prim(
        other_child,
        PrimSpec::def().with_property(field_x, sampled([(0.0, 0.0), (10.0, 100.0)])),
    );
    store.insert_layer(asset);

    let mut payload = Layer::new(LayerId(5));
    payload.insert_prim(extra, PrimSpec::def());
    payload.insert_prim(
        extra_deep,
        PrimSpec::def().with_property(field_x, sampled([(0.0, 0.0), (4.0, 8.0)])),
    );
    store.insert_layer(payload);

    let options = StageOptions {
        with_provenance: true,
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let x_at = |stage: &Stage, prim: PathId, time: f64| {
        stage
            .resolve_property_path_at_time(PropertyPath::new(prim, field_x), Time::at(time))
            .map(|resolved| resolved.value)
    };
    // 10 (the sublayer) + 5 (the reference).
    assert_eq!(x_at(live.stage(), a_child, 20.0), Some(Value::Double(50.0)));
    assert_eq!(x_at(live.stage(), a_deep, 17.0), Some(Value::Double(4.0)));

    store.layers.get_mut(&LayerId(1)).unwrap().sublayers[0].offset = LayerOffset {
        offset: 4.0,
        scale: 2.0,
    };
    live.notify_layer_edit(LayerId(2));
    let updated = live.recompose(&mut store);
    assert!(updated.contains(&a_child), "a nested reference supplies it");
    assert!(updated.contains(&a_deep), "a nested payload supplies it");
    // 4 + 2 * (5 + t).
    assert_eq!(x_at(live.stage(), a_child, 20.0), Some(Value::Double(30.0)));
    assert_eq!(x_at(live.stage(), a_deep, 20.0), Some(Value::Double(6.0)));
    assert_matches_fresh(&live, &mut store, &[field_x]);

    let fresh = Stage::compose(&mut store, LayerId(1), live.options.clone());
    for prim in [a_child, a_deep] {
        for time in [0.0, 13.0, 14.0, 15.0, 18.0, 20.0, 22.0, 34.0, 40.0] {
            assert_eq!(
                x_at(live.stage(), prim, time),
                x_at(&fresh, prim, time),
                "{prim:?} at {time}"
            );
        }
    }
}

/// The children a new order moves are all but a longest run kept in
/// their old order: one child moved to the front is the one moved.
#[test]
fn moved_children_are_those_out_of_the_longest_kept_run() {
    let mut store = InMemoryStore::default();
    let all: Vec<PathId> = ["/A", "/B", "/C", "/D", "/E"]
        .iter()
        .map(|path| p(&mut store, path))
        .collect();
    let ids = |list: &[usize]| list.iter().map(|&at| all[at - 1]).collect::<Vec<_>>();
    assert!(moved_children(&ids(&[1, 2, 3]), &ids(&[1, 2, 3])).is_empty());
    assert_eq!(
        moved_children(&ids(&[1, 2, 3, 4]), &ids(&[4, 1, 2, 3])),
        ids(&[4])
    );
    assert_eq!(
        moved_children(&ids(&[1, 2, 3, 4, 5]), &ids(&[1, 3, 2, 5, 4])).len(),
        2
    );
}

/// Setting a prim's `kind` resyncs it, as a change of its model
/// hierarchy, which its descendants read too; `documentation` changes
/// it info-only.
///
/// OpenUSD: `UsdStage::_HandleLayersDidChange` (`pxr/usd/usd/stage.cpp`)
/// recomposes a prim whose `kind` changed: the model hierarchy
/// (`UsdPrim::IsModel`) of it and its descendants follows `kind`.
#[test]
fn setting_kind_resyncs_the_prim() {
    use crate::edit::{EditTarget, Transaction};

    let mut store = InMemoryStore::default();
    let world = p(&mut store, "/World");
    let rock = p(&mut store, "/World/Rock");
    let kind = store.tokens.intern("kind");
    let component = store.tokens.intern("component");
    let documentation = store.tokens.intern("documentation");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(world, PrimSpec::def());
    layer.insert_prim(rock, PrimSpec::def());
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let at = EditTarget::for_layer(LayerId(1)).prim(world);
    let mut edit = Transaction::new();
    edit.set_metadata(at.clone(), kind, FieldValue::Value(Value::Token(component)));
    let applied = live.apply(&mut store, &edit).expect("applies");
    assert_eq!(applied.changes.resynced, [world]);
    assert!(applied.changes.changed_info_only.is_empty());
    let undone = live.apply(&mut store, &applied.inverse).expect("undo");
    assert_eq!(undone.changes.resynced, [world]);

    let mut edit = Transaction::new();
    edit.set_metadata(
        at,
        documentation,
        FieldValue::Value(Value::string("granite")),
    );
    let applied = live.apply(&mut store, &edit).expect("applies");
    assert!(applied.changes.resynced.is_empty());
    assert_eq!(applied.changes.changed_info_only, [world]);
}

/// A root layer field that composes nothing, `documentation`, changes
/// the pseudo-root info-only and recomposes nothing; another stage
/// reading the layer sees the edit too. `timeCodesPerSecond`, which
/// scales layer offsets, still recomposes the stage.
///
/// OpenUSD: `UsdStage::_HandleLayersDidChange` reports an info change
/// of the pseudo-root's entry info-only; `PcpChanges::DidChange` finds
/// a layer offsets change in the time code rates.
#[test]
fn a_layer_field_composing_nothing_changes_the_pseudo_root_info_only() {
    use crate::edit::Transaction;

    let mut store = InMemoryStore::default();
    let world = p(&mut store, "/World");
    let root = p(&mut store, "/");
    let documentation = store.tokens.intern("documentation");
    let rate = store.tokens.intern("timeCodesPerSecond");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(world, PrimSpec::def());
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let mut reader = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
    let mut edit = Transaction::new();
    edit.set_layer_metadata(
        LayerId(1),
        documentation,
        FieldValue::Value(Value::string("a scene")),
    );
    let applied = live.apply(&mut store, &edit).expect("applies");
    assert!(applied.changes.resynced.is_empty(), "{:?}", applied.changes);
    assert_eq!(applied.changes.changed_info_only, [root]);
    assert!(applied.recomposed.is_empty());
    assert!(!live.recomposition_work().full_rebuild);
    let undone = live.apply(&mut store, &applied.inverse).expect("undo");
    assert_eq!(undone.changes.changed_info_only, [root]);
    assert_eq!(reader.notify_changed_layers(&store), [LayerId(1)]);
    reader.recompose(&mut store);
    assert!(reader.stage().has_prim(world));

    let mut edit = Transaction::new();
    edit.set_layer_metadata(LayerId(1), rate, FieldValue::Value(Value::Double(48.0)));
    let applied = live.apply(&mut store, &edit).expect("applies");
    assert_eq!(applied.changes.resynced, [root]);
}

/// An edit that applies a multiple-apply instance recomposes the prim,
/// which interns the names the instance forms, so the stage lists and
/// resolves its properties without mutating the store.
///
/// Spec: AOUSD Core §13.3.2 (instance names form property names).
#[test]
fn an_edit_applying_a_multiple_apply_instance_lists_its_properties() {
    use crate::{
        edit::{Address, Transaction},
        listop::ListOp,
        schema::{PropertyDefinition, SchemaDefinition, SchemaKind, SchemaRegistry},
        spec_path::SpecPath,
    };
    use alloc::sync::Arc;

    let mut store = InMemoryStore::default();
    let prim = p(&mut store, "/Floor");
    let slot = store.tokens.intern("SlotAPI");
    let index = store.tokens.intern("slot:__INSTANCE_NAME__:index");
    let api_schemas = store.tokens.intern("apiSchemas");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(prim, PrimSpec::def());
    store.insert_layer(layer);
    let mut builder = SchemaRegistry::builder();
    builder.register(
        SchemaDefinition::new(slot, SchemaKind::MultipleApplyApi)
            .with_property(PropertyDefinition::attribute(index).with_fallback(3)),
    );
    let options = StageOptions {
        schemas: Some(Arc::new(builder.build(&store.tokens))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    assert!(live.stage().property_names(prim, &store).is_empty());

    let instance = store.tokens.intern("SlotAPI:left:upper");
    let mut edit = Transaction::new();
    edit.set_metadata(
        Address::spec(LayerId(1), SpecPath::from_prim_path(prim)),
        api_schemas,
        FieldValue::from(ListOp::prepended(vec![instance])),
    );
    live.apply(&mut store, &edit).expect("applies");

    let name = store
        .tokens
        .lookup("slot:left:upper:index")
        .expect("interned when the prim recomposed");
    let stage = live.stage();
    assert_eq!(stage.property_names(prim, &store), vec![name]);
    assert_eq!(
        stage
            .resolve_field_with_schema(prim, name)
            .map(|resolved| resolved.value),
        Some(Value::Int(3))
    );
    let left_upper = store.tokens.lookup("left:upper").expect("instance name");
    let definition = stage.prim_definition_ref(prim).expect("on the stage");
    assert!(definition.has_api_instance(slot, left_upper));
}

/// Setting a property only the prim's schemas declare creates its spec
/// with the definition's type and variability, as OpenUSD's
/// `UsdPrim::CreateAttribute` does for a schema attribute; a value of
/// another type is rejected; undo restores its absence exactly and redo
/// restores it.
///
/// Spec: AOUSD Core §13.3.2.3 (the prim definition).
#[test]
fn setting_a_schema_property_creates_it_as_the_schema_declares() {
    use crate::{
        PropertyKind,
        edit::{EditError, EditTarget, Rejection, Transaction},
        property::{PropertyType, Variability},
        schema::{PropertyDefinition, SchemaDefinition, SchemaRegistry},
    };
    use alloc::sync::Arc;

    let mut store = InMemoryStore::default();
    let prim = p(&mut store, "/Rock");
    let rock = store.tokens.intern("Rock");
    let width = store.tokens.intern("width");
    let target = store.tokens.intern("target");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(prim, PrimSpec::def().with_type_name(rock));
    store.insert_layer(layer);
    let mut builder = SchemaRegistry::builder();
    builder.register(
        SchemaDefinition::typed(rock)
            .with_property(
                PropertyDefinition::attribute(width)
                    .with_type(PropertyType::parse("float").unwrap())
                    .with_fallback(Value::Float(1.0))
                    .uniform(),
            )
            .with_property(PropertyDefinition::relationship(target)),
    );
    let options = StageOptions {
        schemas: Some(Arc::new(builder.build(&store.tokens))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let properties =
        |store: &InMemoryStore| store.layers[&LayerId(1)].prims[&prim].properties.clone();
    let absent = properties(&store);
    let at = |name| EditTarget::for_layer(LayerId(1)).property(PropertyPath::new(prim, name));
    let resolved = |live: &LiveStage| {
        live.stage()
            .resolve_field_with_schema(prim, width)
            .map(|r| r.value)
    };

    // A value of another type is rejected, and nothing is authored.
    let mut wrong = Transaction::new();
    wrong.set_default(at(width), Value::Int(3));
    assert!(matches!(
        live.apply(&mut store, &wrong),
        Err(EditError::Rejected {
            reason: Rejection::TypeMismatch { .. },
            ..
        })
    ));
    assert_eq!(properties(&store), absent);

    // A relationship is not an attribute.
    let mut relationship = Transaction::new();
    relationship.set_default(at(target), Value::Float(1.0));
    assert!(matches!(
        live.apply(&mut store, &relationship),
        Err(EditError::Rejected {
            reason: Rejection::NotAnAttribute(_),
            ..
        })
    ));

    let mut set = Transaction::new();
    set.set_default(at(width), Value::Float(2.0));
    let applied = live
        .apply(&mut store, &set)
        .expect("the schema declares it");
    let created = properties(&store);
    let spec = &created
        .iter()
        .find(|entry| entry.name == width)
        .expect("created")
        .spec;
    assert_eq!(spec.kind, PropertyKind::Attribute);
    assert_eq!(
        spec.type_name.as_ref().map(|t| t.type_name()),
        Some("float")
    );
    assert_eq!(spec.variability, Variability::Uniform);
    assert_eq!(spec.default, Some(Value::Float(2.0)));
    assert_eq!(resolved(&live), Some(Value::Float(2.0)));

    let undone = live.apply(&mut store, &applied.inverse).expect("undo");
    assert_eq!(properties(&store), absent, "no spec is left behind");
    assert_eq!(resolved(&live), Some(Value::Float(1.0)));

    live.apply(&mut store, &undone.inverse).expect("redo");
    assert_eq!(properties(&store), created);
    assert_eq!(resolved(&live), Some(Value::Float(2.0)));
}

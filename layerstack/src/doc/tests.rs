// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use alloc::boxed::Box;

#[test]
fn composed_token_list_opinion_shares_the_authored_payload() {
    let tokens = TokenInterner::default();
    let field = FieldEntry {
        name: tokens.intern("apiSchemas"),
        value: ListOp::prepended(alloc::vec![tokens.intern("CollectionAPI:test")]).into(),
    };
    let opinion = ComposedEntry::Field(&field).value();
    let (FieldValue::TokenListOp(authored), Some(FieldValue::TokenListOp(composed))) =
        (&field.value, opinion.as_field())
    else {
        panic!("expected token list operations");
    };
    assert!(Arc::ptr_eq(authored, composed));

    let mut flattened = field.value.clone();
    flattened.finalize();
    let FieldValue::TokenListOp(flattened) = flattened else {
        panic!("expected an explicit token list");
    };
    assert!(composed.explicit.is_none());
    assert_eq!(flattened.explicit.as_ref(), Some(&composed.prepend));
}

/// A released layer leaves with the bindings of its own assets; the
/// arcs bound to it resolve through their bindings, recording no
/// change; and a layer inserted again under its id continues its
/// generations.
#[test]
fn released_layers_defer_their_arcs_and_keep_their_generations() {
    let (root, asset) = (LayerId(1), LayerId(2));
    let mut store = InMemoryStore::default();
    let mut anchor = Layer::new(root);
    anchor.sublayers.push(SublayerEntry::with_asset(
        asset,
        "a.usda",
        LayerOffset::IDENTITY,
    ));
    store.insert_asset_layer(root, "a.usda", asset);
    store.insert_layer(anchor);
    store.insert_asset_layer(asset, "b.usda", LayerId(3));
    store.insert_layer(Layer::new(asset));
    store.insert_layer(Layer::new(asset));
    let seen = store.layer(asset).unwrap().generation();
    let root_generation = store.layer(root).unwrap().generation();

    let released = store.release_layers(&[asset, LayerId(9)]);
    assert_eq!(released.len(), 1, "only held layers are returned");
    assert!(store.layer(asset).is_none());
    assert!(
        store.asset_layer(asset, "b.usda").is_none(),
        "its own bindings go"
    );
    assert_eq!(
        store.asset_layer(root, "a.usda"),
        Some(asset),
        "bindings to it stay"
    );
    let root_layer = store.layer(root).unwrap();
    assert!(
        root_layer.sublayers[0].is_unresolved(),
        "resolved through the binding"
    );
    assert_eq!(
        root_layer.sublayers[0].asset_path.as_deref(),
        Some("a.usda")
    );
    assert_eq!(
        root_layer.generation(),
        root_generation,
        "no change recorded"
    );

    store.forget_unused_assets_bound_to(asset);
    assert!(store.asset_layer(root, "a.usda").is_none());
    assert_eq!(store.layer(root).unwrap().generation(), root_generation);

    store.insert_layer(Layer::new(asset));
    assert!(store.layer(asset).unwrap().generation() > seen);
}

/// A set has one selection; a new one replaces it, and iteration
/// visits each set once.
#[test]
fn variant_selections_hold_one_variant_per_set() {
    let store = InMemoryStore::default();
    let [shape, size, round, square, big] =
        ["shape", "size", "round", "square", "big"].map(|name| store.tokens.intern(name));
    let mut selections: VariantSelections = [(shape, round)].into_iter().collect();
    assert_eq!(selections.insert(shape, square), Some(round));
    selections.extend([(size, big)]);
    assert_eq!((selections.get(shape), selections.len()), (Some(square), 2));
    assert!(selections.contains(size) && !selections.contains(big));
    let mut all: Vec<_> = selections.iter().collect();
    all.sort();
    let mut expected = vec![(shape, square), (size, big)];
    expected.sort();
    assert_eq!(all, expected);
    assert_eq!(selections.remove(size), Some(big));
    assert_eq!(selections.remove(size), None);
    selections.clear();
    assert!(selections.is_empty());
    assert_eq!(selections, VariantSelections::new());
}

/// Variants keep the order they were added, a replaced one in place,
/// and compare equal by name whatever their order.
#[test]
fn variants_keep_their_order_and_compare_by_name() {
    let store = InMemoryStore::default();
    let [a, b, c] = ["a", "b", "c"].map(|name| store.tokens.intern(name));
    let marked = |name: TokenId| VariantSpec {
        authored_children: vec![name],
        ..VariantSpec::default()
    };
    let mut variants = Variants::from([(c, VariantSpec::default()), (a, marked(a))]);
    variants.insert(b, VariantSpec::default());
    assert_eq!(variants.insert(c, marked(c)), Some(VariantSpec::default()));
    assert_eq!(variants.keys().copied().collect::<Vec<_>>(), [c, a, b]);
    assert_eq!(variants[&c], marked(c));
    variants.insert_at(0, store.tokens.intern("d"), VariantSpec::default());
    assert_eq!(
        variants.remove(&store.tokens.intern("d")),
        Some(VariantSpec::default())
    );
    let reordered: Variants = [(b, VariantSpec::default()), (a, marked(a)), (c, marked(c))]
        .into_iter()
        .collect();
    assert_eq!(variants, reordered);
    assert_ne!(variants, Variants::from([(a, marked(a)), (c, marked(c))]));
    assert_ne!(
        variants,
        Variants::from([(a, marked(a)), (b, marked(b)), (c, marked(c))])
    );
}

/// A prim spec authoring no rare field allocates none, reads each as
/// unauthored, and compares equal to one whose rare fields were
/// allocated and emptied again.
#[test]
fn rare_prim_fields_read_as_unauthored_until_authored() {
    let store = InMemoryStore::default();
    let base = store.path("/Base");
    let (set, variant) = (store.tokens.intern("set"), store.tokens.intern("variant"));
    let plain = PrimSpec::def().with_outer_variant_sites(Vec::new());
    assert!(
        plain.rare().is_none(),
        "nothing authored, nothing allocated"
    );
    assert!(plain.inherits().is_empty() && plain.specializes().is_empty());
    assert!(plain.variant_sets().is_empty() && plain.variant_set_names().is_empty());
    assert_eq!(plain.variant_selections(), None);
    assert_eq!(plain.variant_selection(set), None);
    assert_eq!((plain.property_order(), plain.prim_order()), (None, None));
    assert!(plain.outer_variant_sites().is_empty());

    let mut authored = PrimSpec::def().with_inherit(base);
    authored.rare_mut().variant_selections.insert(set, variant);
    assert_eq!(authored.inherits().prepend, []);
    assert_eq!(authored.inherits().append, [base]);
    assert_eq!(authored.variant_selection(set), Some(variant));
    assert_ne!(authored, plain);

    let rare = authored.authored_rare_mut().expect("allocated");
    rare.inherits = SparseListOp::new();
    rare.variant_selections.clear();
    assert!(authored.rare().is_some_and(RarePrimFields::is_empty));
    assert_eq!(
        authored.variant_selections(),
        None,
        "an emptied map reads as none"
    );
    assert_eq!(authored, plain);
    assert_eq!(plain, authored);
}

/// Sets keep their order: a new one last, a replaced one in place, a
/// removed one leaving the others in order; `insert_at` places one.
#[test]
fn variant_sets_keep_their_order() {
    let tokens = TokenInterner::default();
    let [a, b, c, d, unknown] = ["a", "b", "c", "d", "e"].map(|name| tokens.intern(name));
    let names = |sets: &VariantSets| sets.keys().copied().collect::<Vec<_>>();
    let mut sets: VariantSets = [c, a, b]
        .into_iter()
        .map(|name| (name, VariantSetSpec::default()))
        .collect();
    assert_eq!(names(&sets), [c, a, b]);
    let mut one = VariantSetSpec::default();
    one.variants.insert(d, VariantSpec::default());
    assert!(sets.insert(a, one.clone()).is_some());
    assert_eq!(names(&sets), [c, a, b], "replaced in place");
    assert_eq!(sets[&a], one);
    sets.get_or_insert_default(d);
    assert_eq!(names(&sets), [c, a, b, d]);
    assert!(sets.remove(&a).is_some());
    assert_eq!(names(&sets), [c, b, d]);
    sets.insert_at(1, a, VariantSetSpec::default());
    assert_eq!(names(&sets), [c, a, b, d]);
    assert_eq!(sets.index_of(&b), Some(2));
    assert_eq!(sets.index_of(&unknown), None);
    let reversed: VariantSets = sets.clone().into_iter().rev().collect();
    assert_ne!(reversed, sets, "the order is part of the value");
}

/// Each constructor makes the source it names, and a source makes the
/// arc it was read from.
#[test]
fn reference_sources_name_one_layer_each() {
    let (scene, rock) = (LayerId(1), LayerId(2));
    let at = |offset| LayerOffset { offset, scale: 1.0 };
    let cases = [
        (
            Reference::to_default_prim(scene),
            ReferenceSource::Layer {
                layer: scene,
                asset_path: None,
            },
        ),
        (
            Reference::with_asset_default_prim(rock, "./rock.usda"),
            ReferenceSource::Layer {
                layer: rock,
                asset_path: Some("./rock.usda"),
            },
        ),
        (
            Reference::deferred(scene, "./plant.usda", ReferenceTarget::DefaultPrim, at(2.0)),
            ReferenceSource::Asset {
                anchor: scene,
                path: "./plant.usda",
            },
        ),
        (
            Reference::expression(
                scene,
                "`\"./${NAME}.usda\"`",
                ReferenceTarget::DefaultPrim,
                at(3.0),
            ),
            ReferenceSource::Expression {
                anchor: scene,
                text: "`\"./${NAME}.usda\"`",
            },
        ),
        (
            Reference::unresolved("./moss.usda", ReferenceTarget::DefaultPrim, at(4.0)),
            ReferenceSource::Unresolved {
                path: "./moss.usda",
            },
        ),
    ];
    for (reference, source) in cases {
        assert_eq!(reference.source(), source);
        let rebuilt = Reference::from_source(source, reference.target.clone())
            .with_layer_offset(reference.layer_offset);
        assert_eq!(rebuilt, reference, "{source:?}");
        assert_eq!(
            reference.asset_path(),
            match source {
                ReferenceSource::Layer {
                    asset_path: asset, ..
                } => asset,
                ReferenceSource::Asset { path, .. } | ReferenceSource::Unresolved { path } => {
                    Some(path)
                }
                ReferenceSource::Expression { text, .. } => Some(text),
            }
        );
    }
    // Rewriting the source keeps the target, offset and custom data.
    let localized =
        Reference::deferred(scene, "./plant.usda", ReferenceTarget::DefaultPrim, at(2.0))
            .with_custom_data(vec![("note".into(), Value::Bool(true).into())])
            .with_source(ReferenceSource::Layer {
                layer: rock,
                asset_path: Some("plant.usda"),
            });
    assert_eq!(localized.layer_offset, at(2.0));
    assert_eq!(localized.custom_data.len(), 1);
    assert!(!localized.is_unresolved());
}

/// A reference's custom data is a dictionary, which has no entry
/// order at any depth: OpenUSD's `SdfReference::operator==` compares
/// `VtDictionary`s, maps sorted by key, so `RemoveReference` of
/// `{dictionary m = {int b = 2; int q = 1}}` removes the item a layer
/// writes `{dictionary m = {int q = 1; int b = 2}}` (OpenUSD 26.11),
/// and a stronger layer's delete written one way removes a weaker
/// layer's item written the other. A differing value, however deep,
/// is another reference. AOUSD Core §10.3.2.1, §16.2.17.5.
#[test]
fn references_compare_nested_custom_data_in_any_key_order() {
    let int = |v: i32| FieldValue::from(Value::Int(v));
    let nested =
        |entries: Vec<(&'static str, FieldValue)>| FieldValue::from(Value::dictionary(entries));
    let reference = |custom_data: Vec<(&'static str, FieldValue)>| {
        Reference::with_asset_default_prim(LayerId(2), "./a.usda").with_custom_data(
            custom_data
                .into_iter()
                .map(|(key, value)| (Arc::from(key), value))
                .collect(),
        )
    };
    let written = reference(vec![
        ("z", int(1)),
        (
            "i",
            nested(vec![
                ("z", int(1)),
                ("m", nested(vec![("q", int(1)), ("b", int(2))])),
            ]),
        ),
    ]);
    let sorted = reference(vec![
        (
            "i",
            nested(vec![
                ("m", nested(vec![("b", int(2)), ("q", int(1))])),
                ("z", int(1)),
            ]),
        ),
        ("z", int(1)),
    ]);
    assert_eq!(written, sorted);
    assert_eq!(sorted, written);
    let other = reference(vec![
        (
            "i",
            nested(vec![
                ("m", nested(vec![("b", int(3)), ("q", int(1))])),
                ("z", int(1)),
            ]),
        ),
        ("z", int(1)),
    ]);
    assert_ne!(written, other, "a value two dictionaries deep differs");
    let fewer = reference(vec![
        ("i", nested(vec![("m", nested(vec![("b", int(2))]))])),
        ("z", int(1)),
    ]);
    assert_ne!(written, fewer);
    // Still reflexive for a NaN, at any depth.
    let nan = reference(vec![(
        "i",
        nested(vec![("n", FieldValue::from(Value::Double(f64::NAN)))]),
    )]);
    assert_eq!(nan, nan.clone());
}
use alloc::format;
use alloc::sync::Arc;
use alloc::vec;

fn entry(key: &str, val: Value) -> (Arc<str>, FieldValue) {
    (Arc::from(key), val.into())
}

/// `Layer::insert_prims` places specs as `Layer::insert_prim` does each,
/// a branch spec beside the namespace spec at its path, as one change
/// naming every path.
#[test]
fn binding_assets_together_bounds_the_change_only_by_deferred_arcs() {
    let mut store = InMemoryStore::default();
    let a = store.path("/A");
    let mut layer = Layer::new(LayerId(1));
    let mut spec = PrimSpec::def();
    spec.references.make_mut().prepend.push(Reference::deferred(
        LayerId(1),
        "a.usda",
        ReferenceTarget::DefaultPrim,
        LayerOffset::IDENTITY,
    ));
    layer.insert_prim(a, spec);
    store.insert_layer(layer);
    let since = store.layers[&LayerId(1)].generation();
    // The deferred arc's asset alone: the change is at its prim.
    store.insert_asset_layers(LayerId(1), [("a.usda", LayerId(2))]);
    assert_eq!(
        store.layers[&LayerId(1)].changed_paths_since(since),
        Some(alloc::vec![a])
    );
    // With an asset no deferred arc names, nothing bounds the change,
    // as binding that asset alone would not.
    let since = store.layers[&LayerId(1)].generation();
    store.insert_asset_layers(LayerId(1), [("a.usda", LayerId(3)), ("b.usda", LayerId(4))]);
    assert_eq!(store.layers[&LayerId(1)].changed_paths_since(since), None);
}

/// Binding an asset the layer also sublayers by asset path changes its
/// layer stack, so no prim path bounds the change, though a deferred
/// arc names the same asset.
#[test]
fn binding_a_sublayer_asset_bounds_the_change_by_no_prim() {
    let mut store = InMemoryStore::default();
    let a = store.path("/A");
    let mut layer = Layer::new(LayerId(1));
    layer
        .sublayers
        .push(SublayerEntry::unresolved("a.usda", LayerOffset::IDENTITY));
    let mut spec = PrimSpec::def();
    spec.references.make_mut().prepend.push(Reference::deferred(
        LayerId(1),
        "a.usda",
        ReferenceTarget::DefaultPrim,
        LayerOffset::IDENTITY,
    ));
    layer.insert_prim(a, spec);
    store.insert_layer(layer);
    let since = store.layers[&LayerId(1)].generation();
    store.insert_asset_layers(LayerId(1), [("a.usda", LayerId(2))]);
    assert_eq!(store.layers[&LayerId(1)].changed_paths_since(since), None);
}

/// A layer's bindings recorded before the store holds it change
/// nothing: the layer arrives with them at its own generation, its
/// note that it authors no reference arc intact. Once the store holds
/// it, binding another asset is a change of it again.
#[test]
fn binding_assets_before_their_anchor_arrives_records_no_change() {
    let mut store = InMemoryStore::default();
    let mut layer = Layer::new(LayerId(1));
    layer.sublayers.push(SublayerEntry::new(LayerId(2)));
    layer.note_no_reference_arcs();
    let generation = layer.generation();
    let shared: Arc<str> = Arc::from("sub.usda");
    store.insert_asset_layers(LayerId(1), [(Arc::clone(&shared), LayerId(2))]);
    store.insert_layer(layer);
    let arrived = &store.layers[&LayerId(1)];
    assert_eq!(arrived.generation(), generation);
    assert!(arrived.known_without_reference_arcs());
    assert_eq!(store.asset_layer(LayerId(1), "sub.usda"), Some(LayerId(2)));
    store.insert_asset_layers(LayerId(1), [("other.usda", LayerId(3))]);
    assert!(store.layers[&LayerId(1)].generation() > generation);
}

#[test]
fn reference_arc_note_lasts_until_the_layer_changes() {
    let store = InMemoryStore::default();
    let a = store.path("/A");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(a, PrimSpec::def());
    assert!(!layer.known_without_reference_arcs(), "unknown until noted");
    layer.note_no_reference_arcs();
    assert!(layer.known_without_reference_arcs());
    // Renumbering keeps it; any edit ends it.
    layer.map_layer_ids(|id| LayerId(id.0 + 1));
    assert!(layer.known_without_reference_arcs());
    let mut renumbered = layer.clone();
    renumbered
        .prim_mut(a)
        .unwrap()
        .references
        .make_mut()
        .prepend
        .push(Reference::new(LayerId(9), a));
    assert!(!renumbered.known_without_reference_arcs());
    renumbered.map_layer_ids(|id| if id == LayerId(9) { LayerId(10) } else { id });
    assert_eq!(
        renumbered.prim(a).unwrap().references.prepend[0].layer,
        LayerId(10),
        "a layer not known to author none has its arcs renumbered"
    );
    layer.insert_prim(a, PrimSpec::def());
    assert!(
        !layer.known_without_reference_arcs(),
        "a replaced spec ends it"
    );
}

#[test]
fn transferring_prim_specs_preserves_their_allocations() {
    let store = InMemoryStore::default();
    let (a, b) = (store.path("/A"), store.path("/B"));
    let mut source = Layer::new(LayerId(1));
    source.insert_prims([(a, PrimSpec::def()), (b, PrimSpec::over())]);
    let address = |layer: &Layer, path| core::ptr::from_ref(layer.prim(path).unwrap());
    let original = [address(&source, a), address(&source, b)];
    let prims = core::mem::take(source.prims_mut());
    let mut destination = Layer::new(LayerId(2));
    destination.insert_prims(prims.into_boxed_iter());
    assert_eq!(
        original,
        [address(&destination, a), address(&destination, b)]
    );
    assert_eq!(destination.generation(), 1);
}

#[test]
fn inserting_prims_together_places_them_as_one_change() {
    let store = InMemoryStore::default();
    let (a, b) = (store.path("/A"), store.path("/A/B"));
    let (set, variant) = (store.tokens.intern("look"), store.tokens.intern("red"));
    let mut branch = PrimSpec::over();
    branch.rare_mut().outer_variant_sites = vec![VariantSelectionSite {
        host_path: a,
        set,
        variant,
    }];
    let specs = || {
        [
            (a, PrimSpec::def()),
            (b, branch.clone()),
            (b, PrimSpec::def()),
        ]
    };
    let mut one_by_one = Layer::new(LayerId(1));
    for (path, spec) in specs() {
        one_by_one.insert_prim(path, spec);
    }
    let mut together = Layer::new(LayerId(1));
    together.insert_prims(specs());
    assert_eq!(together.prims, one_by_one.prims);
    assert_eq!(together.variant_prims, one_by_one.variant_prims);
    assert_eq!(together.generation(), 1);
    assert_eq!(together.changed_paths_since(0), Some(vec![a, b]));
    together.insert_prims::<PrimSpec>([]);
    assert_eq!(together.generation(), 1, "no specs, no change");
}

#[test]
fn checked_path_helpers_reject_malformed_text() {
    let store = InMemoryStore::default();
    let paths_before = store.paths.len();
    for bad in ["World/Rock", "/.radius", ""] {
        assert!(store.try_path(bad).is_err(), "try_path({bad:?})");
        assert!(
            store.try_property_path(bad).is_err(),
            "try_property_path({bad:?})"
        );
        assert!(
            store.try_target_path(bad).is_err(),
            "try_target_path({bad:?})"
        );
        assert!(store.try_spec_path(bad).is_err(), "try_spec_path({bad:?})");
    }
    assert_eq!(store.try_path("World/Rock"), Err(PathError::NotAbsolute));
    assert_eq!(store.try_path("/.radius"), Err(PathError::InvalidPrimName));
    assert_eq!(store.try_path(""), Err(PathError::NotAbsolute));
    assert_eq!(
        store.try_property_path("/.radius"),
        Err(PropertyPathError::RootPrimNotAllowed)
    );
    assert_eq!(
        store.try_property_path("World/Rock"),
        Err(PropertyPathError::MissingProperty)
    );
    assert_eq!(
        store.try_property_path("/World/Ro ck.radius"),
        Err(PropertyPathError::InvalidPrimPath)
    );
    assert_eq!(
        store.try_property_path("/World/Rock.ra dius"),
        Err(PropertyPathError::InvalidPropertyName)
    );
    assert_eq!(
        store.try_target_path("/.radius"),
        Err(TargetPathError::Property(
            PropertyPathError::RootPrimNotAllowed
        ))
    );
    assert_eq!(
        store.try_target_path(""),
        Err(TargetPathError::Prim(PathError::NotAbsolute))
    );
    assert_eq!(
        store.try_spec_path("/.radius"),
        Err(SpecPathError::RootPrimNotAllowed)
    );
    assert_eq!(store.try_spec_path(""), Err(SpecPathError::NotAbsolute));
    assert_eq!(
        store.try_spec_path("/World/Fern{1season=autumn}"),
        Err(SpecPathError::InvalidVariantSetName)
    );
    assert_eq!(
        store.try_spec_path("/World/Fern{season}"),
        Err(SpecPathError::MalformedVariantSelection)
    );
    assert_eq!(
        store.try_spec_path("/World/1Fern"),
        Err(SpecPathError::InvalidPrimName)
    );
    assert_eq!(
        store.try_spec_path("/World//Fern"),
        Err(SpecPathError::EmptySegment)
    );
    assert_eq!(
        store.try_path("/World/Rock{shape=jagged}"),
        Err(PathError::InvalidPrimName)
    );
    assert!(
        store.tokens.lookup("World/Rock").is_none() && store.tokens.lookup(".radius").is_none(),
        "a rejected path interns nothing"
    );
    assert_eq!(store.paths.len(), paths_before);
    assert_eq!(
        format!("{}", PathError::InvalidPrimName),
        "a segment of the path is not a prim name (an identifier)"
    );
}

#[test]
fn checked_path_helpers_intern_through_a_shared_reference() {
    let mut store = InMemoryStore::default();
    store.insert_layer(Layer::new(LayerId(1)));
    let stage = crate::Stage::compose(&mut store, LayerId(1), crate::StageOptions::default());
    let shared: &InMemoryStore = &store;
    // A view borrows the store while paths are still interned.
    let view = stage.view(shared);
    let rock = shared.try_path("/World/Rock").unwrap();
    assert!(view.prim(rock).is_none());
    assert_eq!(shared.path("/World/Rock"), rock);
    let root = shared.paths.lookup(&Path::root()).unwrap();
    assert_eq!(shared.try_path("/"), Ok(root));
    let radius = shared.try_property_path("/World/Rock.geom:radius").unwrap();
    assert_eq!(
        (radius.prim_path(), shared.tokens.resolve(radius.property())),
        (rock, "geom:radius")
    );
    assert_eq!(shared.property_path("/World/Rock.geom:radius"), radius);
    assert_eq!(
        shared.try_target_path("/World/Rock"),
        Ok(TargetPath::Prim(rock))
    );
    assert_eq!(
        shared.try_target_path("/World/Rock.geom:radius"),
        Ok(TargetPath::Property(radius))
    );
    assert_eq!(shared.target_path("/World/Rock"), TargetPath::Prim(rock));
    let branch = shared
        .try_spec_path("/World/Fern{season=autumn}Leaf.color")
        .unwrap();
    assert_eq!(
        branch.display(&shared.paths, &shared.tokens),
        "/World/Fern{season=autumn}Leaf.color"
    );
    assert_eq!(
        shared.spec_path("/World/Fern{season=}"),
        shared.try_spec_path("/World/Fern{season=}").unwrap()
    );
    assert_eq!(
        shared.try_spec_path("/"),
        Ok(SpecPath::from_prim_path(root))
    );
}

#[test]
fn defined_prims_are_listed_among_their_parents_children() {
    let store = InMemoryStore::default();
    let (abc, ad) = (store.path("/A/B/C"), store.path("/A/D"));
    let (root, a, b) = (store.path("/"), store.path("/A"), store.path("/A/B"));
    let name = |s: &str| store.tokens.intern(s);
    let mut layer = Layer::new(LayerId(1));
    layer.define_prim(abc, PrimSpec::def(), &store.paths);
    layer.define_prim(ad, PrimSpec::def(), &store.paths);
    layer.define_prim(ad, PrimSpec::def().with_active(false), &store.paths);
    assert_eq!(layer.prim(root).unwrap().authored_children, [name("A")]);
    assert_eq!(layer.prim(root).unwrap().specifier, None);
    let parent = layer.prim(a).unwrap();
    assert_eq!(parent.specifier, Some(Specifier::Over));
    assert_eq!(parent.authored_children, [name("B"), name("D")]);
    assert_eq!(layer.prim(b).unwrap().authored_children, [name("C")]);
    assert_eq!(layer.prim(abc).unwrap().specifier, Some(Specifier::Def));
    assert_eq!(layer.prim(ad).unwrap().active, Some(false));
}

#[test]
fn layer_methods_move_the_generation_forward() {
    let store = InMemoryStore::default();
    let size = store.tokens.intern("size");
    let rock = store.path("/Rock");
    let mut layer = Layer::new(LayerId(1));
    let pristine = layer.clone();
    let mut seen = layer.generation();

    let mut seen_structure = layer.structural_generation();
    let mut step = |layer: &Layer, what: &str, structural: bool| {
        assert!(layer.generation() > seen, "{what} moves the generation");
        assert_eq!(
            layer.structural_generation() > seen_structure,
            structural,
            "{what} is structural: {structural}"
        );
        seen = layer.generation();
        seen_structure = layer.structural_generation();
    };
    layer.insert_prim(rock, PrimSpec::def());
    step(&layer, "insert_prim", true);
    layer.set_property(PropertyPath::new(rock, size), PropertySpec::attribute());
    step(&layer, "set_property on an existing prim spec", false);
    let pebble = store.path("/Rock/Pebble");
    layer.set_property(PropertyPath::new(pebble, size), PropertySpec::attribute());
    step(&layer, "set_property creating the prim spec", true);
    let _ = layer.property_mut(PropertyPath::new(rock, size));
    step(&layer, "property_mut", false);
    layer.set_metadata(size, Value::Double(1.0));
    step(&layer, "set_metadata", true);
    let _ = layer.prim_mut(rock);
    step(&layer, "prim_mut", true);
    let _ = layer.prims_mut();
    step(&layer, "prims_mut", true);
    let _ = layer.sublayers_mut();
    step(&layer, "sublayers_mut", true);
    let _ = layer.relocates_mut();
    step(&layer, "relocates_mut", true);
    assert!(layer.has_relocates());
    layer.clear_relocates();
    step(&layer, "clear_relocates", true);
    assert!(!layer.has_relocates());
    let _ = layer.metadata_fields_mut();
    step(&layer, "metadata_fields_mut", true);
    layer.set_default_prim(Some(size));
    step(&layer, "set_default_prim", true);
    layer.map_layer_ids(|id| id);
    step(&layer, "map_layer_ids", true);
    assert!(layer.remove_prim(pebble).is_some());
    step(&layer, "remove_prim", true);
    let unchanged = layer.generation();
    assert!(layer.prim_mut(pebble).is_none());
    assert!(layer.remove_prim(pebble).is_none());
    assert_eq!(
        layer.generation(),
        unchanged,
        "a missing prim records nothing"
    );
    layer.touch();
    step(&layer, "touch", true);

    let mut same = pristine.clone();
    same.touch();
    assert_eq!(same, pristine, "equality compares content, not generations");
    assert_ne!(layer, pristine);
}

#[test]
fn prim_edits_record_their_path() {
    let store = InMemoryStore::default();
    let rock = store.path("/Rock");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(rock, PrimSpec::def());
    let seen = layer.generation();
    let _ = layer.prim_mut(rock);
    assert_eq!(layer.changed_paths_since(seen), Some(vec![rock]));
    assert!(layer.remove_prim(rock).is_some());
    assert_eq!(layer.changed_paths_since(seen), Some(vec![rock]));
    let _ = layer.prims_mut();
    assert_eq!(
        layer.changed_paths_since(seen),
        None,
        "bulk edits are unscoped"
    );
}

#[test]
fn interpolation_defaults_to_linear() {
    assert_eq!(
        InterpolationType::default(),
        InterpolationType::Linear,
        "an OpenUSD stage interpolates linearly unless told otherwise"
    );
}

#[test]
fn combine_stronger_scalar_wins() {
    let stronger = vec![entry("a", Value::Int(1))];
    let weaker = vec![entry("a", Value::Int(2))];
    let result = combine_dictionaries(&stronger, &weaker);
    assert_eq!(result, vec![entry("a", Value::Int(1))]);
}

#[test]
fn combine_weaker_only_keys_preserved() {
    let stronger = vec![entry("a", Value::Int(1))];
    let weaker = vec![entry("b", Value::Int(2))];
    let result = combine_dictionaries(&stronger, &weaker);
    assert_eq!(
        result,
        vec![entry("a", Value::Int(1)), entry("b", Value::Int(2))]
    );
}

/// List ops of one kind at a key compose, as `VtDictionaryOverRecursive`
/// composes them; a chain resolves each to the explicit list op of what
/// it gives an empty list, as `MetadataValueComposer::Finalize` does.
#[test]
fn dictionary_list_ops_compose_and_resolve() {
    let op = |key: &str, op: ListOp<i32>| (Arc::from(key), FieldValue::from(op));
    let stronger = vec![
        op("a", ListOp::default().with_prepended(vec![1])),
        op("b", ListOp::default().with_deleted(vec![2])),
        entry("c", Value::Int(3)),
    ];
    let weaker = vec![
        op("a", ListOp::default().with_appended(vec![9])),
        entry("b", Value::Int(4)),
        op("c", ListOp::default().with_appended(vec![5])),
    ];
    assert_eq!(
        combine_dictionaries(&stronger, &weaker),
        vec![
            op(
                "a",
                ListOp::default()
                    .with_prepended(vec![1])
                    .with_appended(vec![9])
            ),
            op("b", ListOp::default().with_deleted(vec![2])),
            entry("c", Value::Int(3)),
        ]
    );
    assert_eq!(
        combine_dictionary_chain([&stronger, &weaker]),
        vec![
            op("a", ListOp::explicit(vec![1, 9])),
            op("b", ListOp::explicit(Vec::new())),
            entry("c", Value::Int(3)),
        ]
    );
}

#[test]
fn combine_nested_dictionaries_recurse() {
    let stronger = vec![entry(
        "sub",
        Value::Dictionary(vec![entry("x", Value::Int(10))]),
    )];
    let weaker = vec![entry(
        "sub",
        Value::Dictionary(vec![entry("x", Value::Int(20)), entry("y", Value::Int(30))]),
    )];
    let result = combine_dictionaries(&stronger, &weaker);
    // x=10 from stronger wins; y=30 from weaker preserved.
    assert_eq!(
        result,
        vec![entry(
            "sub",
            Value::Dictionary(vec![entry("x", Value::Int(10)), entry("y", Value::Int(30))])
        )]
    );
}

#[test]
fn combine_stronger_dict_weaker_scalar_wins_stronger() {
    // When stronger has a dictionary and weaker has a scalar at the same key,
    // stronger wins (it's not a dict-dict merge).
    let stronger = vec![entry(
        "a",
        Value::Dictionary(vec![entry("x", Value::Int(1))]),
    )];
    let weaker = vec![entry("a", Value::Int(99))];
    let result = combine_dictionaries(&stronger, &weaker);
    assert_eq!(
        result,
        vec![entry(
            "a",
            Value::Dictionary(vec![entry("x", Value::Int(1))])
        )]
    );
}

#[test]
fn combine_stronger_scalar_weaker_dict_wins_stronger() {
    // When stronger is scalar and weaker is dictionary, stronger wins.
    let stronger = vec![entry("a", Value::Int(1))];
    let weaker = vec![entry(
        "a",
        Value::Dictionary(vec![entry("x", Value::Int(99))]),
    )];
    let result = combine_dictionaries(&stronger, &weaker);
    assert_eq!(result, vec![entry("a", Value::Int(1))]);
}

#[test]
fn combine_empty_stronger() {
    let stronger: Vec<(Arc<str>, FieldValue)> = vec![];
    let weaker = vec![entry("a", Value::Int(1))];
    let result = combine_dictionaries(&stronger, &weaker);
    assert_eq!(result, vec![entry("a", Value::Int(1))]);
}

#[test]
fn combine_empty_weaker() {
    let stronger = vec![entry("a", Value::Int(1))];
    let weaker: Vec<(Arc<str>, FieldValue)> = vec![];
    let result = combine_dictionaries(&stronger, &weaker);
    assert_eq!(result, vec![entry("a", Value::Int(1))]);
}

#[test]
fn combine_chain_three_opinions() {
    let strongest = vec![entry("a", Value::Int(1))];
    let middle = vec![entry("b", Value::Int(2))];
    let weakest = vec![entry("c", Value::Int(3)), entry("a", Value::Int(99))];
    let result = combine_dictionary_chain([strongest, middle, weakest]);
    assert_eq!(
        result,
        vec![
            entry("a", Value::Int(1)),
            entry("b", Value::Int(2)),
            entry("c", Value::Int(3)),
        ]
    );
}

#[test]
fn combine_chain_empty_yields_default() {
    let result = combine_dictionary_chain(Vec::<Vec<(Arc<str>, FieldValue)>>::new());
    assert!(result.is_empty());
}

#[test]
fn combine_chain_nested_across_three_layers() {
    // Three layers all contribute to a nested dictionary.
    let strongest = vec![entry(
        "d",
        Value::Dictionary(vec![entry("x", Value::Int(1))]),
    )];
    let middle = vec![entry(
        "d",
        Value::Dictionary(vec![entry("y", Value::Int(2))]),
    )];
    let weakest = vec![entry(
        "d",
        Value::Dictionary(vec![entry("x", Value::Int(99)), entry("z", Value::Int(3))]),
    )];
    let result = combine_dictionary_chain([strongest, middle, weakest]);
    assert_eq!(
        result,
        vec![entry(
            "d",
            Value::Dictionary(vec![
                entry("x", Value::Int(1)),
                entry("y", Value::Int(2)),
                entry("z", Value::Int(3)),
            ])
        )]
    );
}

#[test]
fn layer_offset_identity() {
    let id = LayerOffset::IDENTITY;
    assert!(id.is_identity());
    assert_eq!(id.map_time(42.0), 42.0);
}

#[test]
fn layer_offset_map_time() {
    let lo = LayerOffset {
        offset: 10.0,
        scale: 2.0,
    };
    // Local frame 5 plays at stage frame 5 * 2 + 10 = 20.
    assert_eq!(lo.map_time(20.0), 5.0);
    assert_eq!(lo.map_time(10.0), 0.0);
}

#[test]
fn layer_offset_map_time_inverts_composed_offsets_innermost_last() {
    // A layer reached through `outer` then `inner` maps a stage time
    // through `outer` first, then through `inner`.
    let outer = LayerOffset {
        offset: 10.0,
        scale: 2.0,
    };
    let inner = LayerOffset {
        offset: 5.0,
        scale: 3.0,
    };
    let stage_time = 47.0;
    assert_eq!(
        outer.compose(inner).map_time(stage_time),
        inner.map_time(outer.map_time(stage_time))
    );
}

#[test]
fn layer_offset_compose() {
    // outer (offset=10, scale=2) composed with inner (offset=5, scale=3)
    // composed_offset = 10 + 2*5 = 20
    // composed_scale  = 2 * 3 = 6
    let outer = LayerOffset {
        offset: 10.0,
        scale: 2.0,
    };
    let inner = LayerOffset {
        offset: 5.0,
        scale: 3.0,
    };
    let composed = outer.compose(inner);
    assert_eq!(
        composed,
        LayerOffset {
            offset: 20.0,
            scale: 6.0
        }
    );
}

#[test]
fn layer_offset_compose_identity_is_noop() {
    let lo = LayerOffset {
        offset: 10.0,
        scale: 2.0,
    };
    assert_eq!(lo.compose(LayerOffset::IDENTITY), lo);
    assert_eq!(LayerOffset::IDENTITY.compose(lo), lo);
}

// ── Dimensioned types (§6.3) ────────────────────────────────────

#[test]
fn vec3f_construction_and_display() {
    let v = Value::Vec3f([1.0, 2.0, 3.0]);
    assert_eq!(format!("{v}"), "(1, 2, 3)");
}

#[test]
fn vec2d_construction_and_display() {
    let v = Value::Vec2d([1.5, -2.5]);
    assert_eq!(format!("{v}"), "(1.5, -2.5)");
}

#[test]
fn vec4i_construction_and_display() {
    let v = Value::Vec4i([1, 2, 3, 4]);
    assert_eq!(format!("{v}"), "(1, 2, 3, 4)");
}

#[test]
fn matrix2d_display() {
    let m = Value::Matrix2d(Box::new([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(format!("{m}"), "((1, 0), (0, 1))");
}

#[test]
fn matrix4d_identity_display() {
    let mut elems = [0.0_f64; 16];
    elems[0] = 1.0;
    elems[5] = 1.0;
    elems[10] = 1.0;
    elems[15] = 1.0;
    let m = Value::Matrix4d(Box::new(elems));
    let s = format!("{m}");
    assert!(s.starts_with("((1, 0, 0, 0)"));
    assert!(s.ends_with("(0, 0, 0, 1))"));
}

#[test]
fn quatf_display_is_rijkr_order() {
    // Storage: [i, j, k, r] = [0.1, 0.2, 0.3, 0.9]
    // Display: (r, i, j, k) = (0.9, 0.1, 0.2, 0.3)
    let q = Value::Quatf([0.1, 0.2, 0.3, 0.9]);
    let s = format!("{q}");
    assert!(s.starts_with("(0.9,"));
}

#[test]
fn vec3f_equality() {
    assert_eq!(Value::Vec3f([1.0, 2.0, 3.0]), Value::Vec3f([1.0, 2.0, 3.0]));
    assert_ne!(Value::Vec3f([1.0, 2.0, 3.0]), Value::Vec3f([1.0, 2.0, 4.0]));
}

#[test]
fn vec3f_clone() {
    let v = Value::Vec3f([1.0, 2.0, 3.0]);
    let v2 = v.clone();
    assert_eq!(v, v2);
}

#[test]
fn matrix4d_clone() {
    let m = Value::Matrix4d(Box::new([1.0; 16]));
    let m2 = m.clone();
    assert_eq!(m, m2);
}

#[test]
fn array_of_vec3f() {
    let arr = Value::Array(vec![
        Value::Vec3f([1.0, 2.0, 3.0]),
        Value::Vec3f([4.0, 5.0, 6.0]),
    ]);
    assert_eq!(format!("{arr}"), "[(1, 2, 3), (4, 5, 6)]");
}

/// `defaultPrim` tokens and the prim paths they name, as recorded from
/// OpenUSD 26.11's `SdfLayer::GetDefaultPrimAsPath` (an empty path there
/// is `None` here).
#[test]
fn default_prim_path_matches_openusd() {
    let cases: &[(&str, Option<&str>)] = &[
        ("Model", Some("/Model")),
        ("Model/Geo", Some("/Model/Geo")),
        ("/Model/Geo", Some("/Model/Geo")),
        ("_x", Some("/_x")),
        ("Mödel", Some("/Mödel")),
        ("1Bad", None),
        ("Model.attr", None),
        ("/", None),
        ("", None),
        ("./Model", None),
        ("../X", None),
        ("Model{v=a}", None),
        ("Bad Name", None),
        ("Model/", None),
        ("a:b", None),
        (".", Some("/")),
        ("..", None),
        ("/.", None),
        ("é", Some("/é")),
        ("/A/😀", None),
        ("Ab😀", None),
        // OpenUSD reads `/A{v=x}B`, a variant path no `Path` holds.
        ("A{v=x}B", None),
    ];
    let tokens = TokenInterner::default();
    let mut layer = Layer::new(LayerId(1));
    assert_eq!(layer.default_prim_path(&tokens), None, "not authored");
    for (token, expected) in cases {
        layer.default_prim = Some(tokens.intern(token));
        let actual = layer
            .default_prim_path(&tokens)
            .map(|path| path.display(&tokens));
        assert_eq!(actual.as_deref(), *expected, "defaultPrim = {token:?}");
    }
}

/// Variant specs nest per branch: `/P{a=x}{a=x}` is a spec of its own
/// below `/P{a=x}`, and a set nested under two branches is two sets.
/// Both are addressed by their variant-qualified paths.
///
/// Spec: AOUSD Core §7.3.6 (variant specs may contain variant set
/// specs).
#[test]
fn variant_specs_nest_per_branch() {
    let mut tokens = TokenInterner::default();
    let mut paths = PathInterner::default();
    let [a, b, x, y, count] = ["a", "b", "x", "y", "count"].map(|t| tokens.intern(t));
    let p = paths.intern(Path::parse_absolute("/P", &tokens).unwrap());
    let variant = |value: i64, sets: Vec<(TokenId, TokenId, VariantSpec)>| {
        let mut spec = VariantSpec::default();
        spec.fields.push(FieldEntry {
            name: count,
            value: FieldValue::Value(Value::Int64(value)),
        });
        for (set, name, nested) in sets {
            if !spec.variant_set_names.prepend.contains(&set) {
                spec.variant_set_names.make_mut().prepend.push(set);
            }
            spec.variant_sets
                .get_or_insert_default(set)
                .variants
                .insert(name, nested);
        }
        spec
    };
    // `/P{a=x}` nests `a` again and `b`; `/P{a=y}` nests another `b`.
    let ax = variant(
        1,
        vec![(a, x, variant(2, vec![])), (b, y, variant(3, vec![]))],
    );
    let ay = variant(4, vec![(b, y, variant(5, vec![]))]);
    let mut prim = PrimSpec::def();
    prim.rare_mut().variant_set_names = ListOp::prepended(vec![a]).into();
    let set = prim.rare_mut().variant_sets.get_or_insert_default(a);
    set.variants.insert(x, ax);
    set.variants.insert(y, ay);
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(p, prim);

    let count_at = |path: &str, tokens: &TokenInterner, paths: &PathInterner| {
        let path = SpecPath::parse(path, tokens, paths).unwrap();
        match layer.variant_spec_at(&path, paths)?.fields[0].value {
            FieldValue::Value(Value::Int64(value)) => Some(value),
            _ => None,
        }
    };
    assert_eq!(count_at("/P{a=x}", &mut tokens, &mut paths), Some(1));
    assert_eq!(count_at("/P{a=x}{a=x}", &mut tokens, &mut paths), Some(2));
    assert_eq!(count_at("/P{a=x}{b=y}", &mut tokens, &mut paths), Some(3));
    assert_eq!(count_at("/P{a=y}{b=y}", &mut tokens, &mut paths), Some(5));
    assert_eq!(count_at("/P{b=y}", &mut tokens, &mut paths), None);
    assert_eq!(count_at("/P", &mut tokens, &mut paths), None);

    let sets_at = |path: &str, tokens: &TokenInterner, paths: &PathInterner| {
        let path = SpecPath::parse(path, tokens, paths).unwrap();
        layer
            .variant_sets_at(&path, paths)
            .map(|(_, names)| names.prepend.clone())
    };
    assert_eq!(sets_at("/P", &mut tokens, &mut paths), Some(vec![a]));
    assert_eq!(
        sets_at("/P{a=x}", &mut tokens, &mut paths),
        Some(vec![a, b])
    );
    assert_eq!(sets_at("/P{a=y}", &mut tokens, &mut paths), Some(vec![b]));
    assert_eq!(sets_at("/Q", &mut tokens, &mut paths), None);

    let prim = &layer.prims[&p];
    let mut chains: Vec<Vec<(TokenId, TokenId)>> = prim
        .variant_branches()
        .map(|branch| branch.chain().collect())
        .collect();
    chains.sort();
    let mut expected = vec![
        vec![(a, x)],
        vec![(a, x), (a, x)],
        vec![(a, x), (b, y)],
        vec![(a, y)],
        vec![(a, y), (b, y)],
    ];
    expected.sort();
    assert_eq!(chains, expected, "every variant spec, nested ones included");

    // Only fully selected branches are visited.
    let selections: VariantSelections = [(a, y), (b, y)].into_iter().collect();
    let mut selected: Vec<Vec<(TokenId, TokenId)>> = prim
        .selected_variant_branches(&selections)
        .map(|branch| branch.chain().collect())
        .collect();
    selected.sort();
    assert_eq!(selected, [vec![(a, y)], vec![(a, y), (b, y)]]);
}

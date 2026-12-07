// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use crate::{
    LayerOffset, OpinionKey,
    array_edit::{ArrayEdit, ArrayEditOp, ArrayEditOperand, ArrayIndex},
    interner::TokenInterner,
    path::{Path, PathInterner},
    property::PropertyType,
    spec_path::SpecPath,
};
use alloc::sync::Arc;
use alloc::vec;

#[test]
fn traversal_borrows_wide_child_lists_and_preserves_preorder() {
    let root = PathId::from_raw(0);
    let children: Vec<_> = (1..=100_000).map(PathId::from_raw).collect();
    let stage = Stage::from_parts(
        HashMap::from([(root, PrimIndex::new(PrimIndexGraph::default()))]),
        HashMap::from([
            (root, children.clone()),
            (PathId::from_raw(1), vec![PathId::from_raw(100_001)]),
        ]),
        false,
        None,
    );
    let mut walk = stage.traverse(root);
    assert!(walk.stack.is_empty());
    assert_eq!(walk.next(), Some(root));
    assert_eq!(
        walk.stack.len(),
        1,
        "one borrowed iterator, not 100k queued children"
    );
    assert_eq!(walk.next(), Some(PathId::from_raw(1)));
    assert_eq!(walk.stack.len(), 2);
    assert_eq!(walk.next(), Some(PathId::from_raw(100_001)));
    assert_eq!(walk.collect::<Vec<_>>(), children[1..]);
}

#[test]
fn shared_schema_identity_tracks_edits_and_undo_without_retaining_history() {
    use crate::{
        EditTarget, InMemoryStore, Layer, LiveStage, PrimSpec, SchemaDefinition, Transaction,
    };
    let mut store = InMemoryStore::default();
    let a = store.path("/A");
    let b = store.path("/B");
    let ty = store.tokens.intern("Thing");
    let api = store.tokens.intern("ExtraAPI");
    let field = store.tokens.intern("extra");
    let mut builder = SchemaRegistry::builder();
    builder.register(SchemaDefinition::typed(ty));
    builder.register(
        SchemaDefinition::api(api)
            .with_property(PropertyDefinition::attribute(field).with_fallback(7)),
    );
    let registry = Arc::new(builder.build(&store.tokens));
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(a, PrimSpec::def().with_type_name(ty));
    layer.insert_prim(b, PrimSpec::def().with_type_name(ty));
    store.insert_layer(layer);
    let mut live = LiveStage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            schemas: Some(registry.clone()),
            ..StageOptions::default()
        },
    );
    assert!(core::ptr::eq(
        live.stage().prim_definition_ref(a).unwrap(),
        registry.schema_definition(ty).unwrap()
    ));
    assert!(core::ptr::eq(
        live.stage().prim_definition_ref(a).unwrap(),
        live.stage().prim_definition_ref(b).unwrap()
    ));
    let at = EditTarget::for_layer(LayerId(1));
    let value = store.tokens.intern("value");
    let mut create_value = Transaction::new();
    create_value.create_property(
        at.property(PropertyPath::new(a, value)),
        PropertySpec::attribute()
            .with_type(PropertyType::parse("int").unwrap())
            .with_default(Value::Int(1)),
    );
    live.apply(&mut store, &create_value).unwrap();
    let held = live.stage().prims[&a].type_info.clone().unwrap();
    let mut change_value = Transaction::new();
    change_value.set_default(at.property(PropertyPath::new(a, value)), Value::Int(2));
    let changed = live.apply(&mut store, &change_value).unwrap();
    assert!(changed.changes.resynced.is_empty());
    assert!(Arc::ptr_eq(
        &held,
        live.stage().prims[&a].type_info.as_ref().unwrap()
    ));
    live.apply(&mut store, &changed.inverse).unwrap();
    drop(held);
    let mut add = Transaction::new();
    add.add_applied_schema(at.prim(a), api);
    let undo = live.apply(&mut store, &add).unwrap().inverse;
    assert_eq!(
        live.stage()
            .resolve_field_with_schema(a, field)
            .unwrap()
            .value,
        Value::Int(7)
    );
    assert!(live.stage().property_definition_ref(b, field).is_none());
    let mut add_b = Transaction::new();
    add_b.add_applied_schema(at.prim(b), api);
    let undo_b = live.apply(&mut store, &add_b).unwrap().inverse;
    assert!(core::ptr::eq(
        live.stage().prim_definition_ref(a).unwrap(),
        live.stage().prim_definition_ref(b).unwrap()
    ));
    live.apply(&mut store, &undo_b).unwrap();
    live.apply(&mut store, &undo).unwrap();
    for _ in 0..20 {
        let applied = live.apply(&mut store, &add).unwrap();
        let fresh = Stage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(registry.clone()),
                ..StageOptions::default()
            },
        );
        assert_eq!(
            live.stage().prim_definition_ref(a),
            fresh.prim_definition_ref(a)
        );
        live.apply(&mut store, &applied.inverse).unwrap();
    }
    assert!(live.stage().property_definition_ref(a, field).is_none());
    // Includes the pseudo-root identity; old combinations do not accumulate.
    assert!(live.stage().type_infos.len() <= 2);
}

#[test]
fn type_identity_is_a_composed_snapshot() {
    use crate::{InMemoryStore, Layer, LiveStage, PrimSpec, SchemaDefinition};
    let mut store = InMemoryStore::default();
    let path = store.path("/A");
    let a = store.tokens.intern("TypeA");
    let b = store.tokens.intern("TypeB");
    let field = store.tokens.intern("x");
    let mut builder = SchemaRegistry::builder();
    builder.register(
        SchemaDefinition::typed(a)
            .with_property(PropertyDefinition::attribute(field).with_fallback(1)),
    );
    builder.register(
        SchemaDefinition::typed(b)
            .with_property(PropertyDefinition::attribute(field).with_fallback(2)),
    );
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(path, PrimSpec::def().with_type_name(a));
    store.insert_layer(layer);
    let registry = Arc::new(builder.build(&store.tokens));
    let mut live = LiveStage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            schemas: Some(registry),
            ..StageOptions::default()
        },
    );
    store
        .layers
        .get_mut(&LayerId(1))
        .unwrap()
        .prims
        .get_mut(&path)
        .unwrap()
        .type_name = Some(b);
    assert_eq!(live.stage().resolve_type_name(path), Some(a));
    assert_eq!(
        live.stage()
            .resolve_field_with_schema(path, field)
            .unwrap()
            .value,
        Value::Int(1)
    );
    live.notify_layer_edit(LayerId(1));
    live.recompose(&mut store);
    assert_eq!(live.stage().resolve_type_name(path), Some(b));
    assert_eq!(
        live.stage()
            .resolve_field_with_schema(path, field)
            .unwrap()
            .value,
        Value::Int(2)
    );
}

/// Layer 1 authors `class "C"` and `over "A"`, which references `/B` of
/// layer 2; layer 2 authors `class "C"` and `def "B"`, which inherits
/// `/C`. `/A`'s specifier opinions, strongest first: `over` (`/A`),
/// `class` (`/C` of layer 1, implied), `def` (`/B`), `class` (`/C` of
/// layer 2).
fn inherited_class_scene(store: &mut crate::InMemoryStore) -> PathId {
    use crate::{Layer, PrimSpec, Reference};

    let (a, b, c) = (store.path("/A"), store.path("/B"), store.path("/C"));
    let mut root = Layer::new(LayerId(1));
    root.insert_prim(c, PrimSpec::class());
    let mut over = PrimSpec::over();
    over.references.make_mut().explicit = Some(vec![Reference::new(LayerId(2), b)]);
    root.insert_prim(a, over);
    store.insert_layer(root);
    let mut other = Layer::new(LayerId(2));
    other.insert_prim(c, PrimSpec::class());
    other.insert_prim(b, PrimSpec::def().with_inherit(c));
    store.insert_layer(other);
    a
}

#[test]
fn inheriting_a_class_does_not_make_a_prim_a_class() {
    // Spec: AOUSD Core §12.2.1. The `class` of a direct inherit is
    // weaker than every other defining specifier, as in OpenUSD's
    // `_GetPrimSpecifierImpl`: `/A` is a `def`.
    let mut store = crate::InMemoryStore::default();
    let a = inherited_class_scene(&mut store);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let layers: Vec<LayerId> = stage
        .prim_stack(a)
        .expect("composed")
        .into_iter()
        .map(|(layer, _)| layer)
        .collect();
    assert_eq!(
        layers,
        [LayerId(1), LayerId(1), LayerId(2), LayerId(2)],
        "the implied class of layer 1 is stronger than the referenced def"
    );
    assert_eq!(stage.resolve_specifier(a, &store), Some(Specifier::Def));
    let c = store.path("/C");
    assert_eq!(stage.resolve_specifier(c, &store), Some(Specifier::Class));
}

#[test]
fn a_prim_that_only_inherits_a_class_is_a_class() {
    // Spec: AOUSD Core §12.2.1. With no other defining opinion, the
    // inherited `class` still defines the prim.
    let mut store = crate::InMemoryStore::default();
    let (a, c) = (store.path("/A"), store.path("/C"));
    let mut root = crate::Layer::new(LayerId(1));
    root.insert_prim(c, PrimSpec::class());
    root.insert_prim(a, PrimSpec::over().with_inherit(c));
    store.insert_layer(root);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(stage.resolve_specifier(a, &store), Some(Specifier::Class));
}

#[test]
fn any_type_is_no_type_name_opinion() {
    // OpenUSD's `_ComposeTypeName` skips `__AnyType__`, so the
    // referenced prim's type wins.
    use crate::{Layer, PrimSpec, Reference};

    let mut store = crate::InMemoryStore::default();
    let (a, b) = (store.path("/A"), store.path("/B"));
    let any = store.tokens.intern("__AnyType__");
    let tree = store.tokens.intern("Tree");
    let mut root = Layer::new(LayerId(1));
    let mut spec = PrimSpec::def().with_type_name(any);
    spec.references.make_mut().explicit = Some(vec![Reference::new(LayerId(2), b)]);
    root.insert_prim(a, spec);
    store.insert_layer(root);
    let mut other = Layer::new(LayerId(2));
    other.insert_prim(b, PrimSpec::def().with_type_name(tree));
    store.insert_layer(other);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(stage.resolve_type_name(a), Some(tree));
}

#[test]
fn property_names_sort_as_openusd_does() {
    // As `sorted(names, key=cmp_to_key(Tf.DictionaryStrcmp))` orders
    // them in OpenUSD 26.11.
    let mut names = vec!["b", "A", "a10", "a2", "_x", "a_b", "aB", "a:b", "a1b", "a"];
    names.sort_by(|a, b| dictionary_cmp(a, b));
    assert_eq!(
        names,
        ["_x", "A", "a", "a1b", "a2", "a10", "a:b", "a_b", "aB", "b"]
    );
}

/// Test-only opinion payload: a property authoring only time samples.
fn samples(samples: Vec<(f64, Value)>) -> OpinionValue {
    OpinionValue::from(PropertySpec {
        time_samples: samples.into(),
        ..PropertySpec::default()
    })
}

fn array_value(values: &[i32]) -> Value {
    Value::Array(values.iter().copied().map(Value::Int).collect())
}

fn int_array_type() -> PropertyType {
    PropertyType::parse("int[]").unwrap()
}

fn test_key(layer: LayerId, lookup_path: PathId) -> OpinionKey {
    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let spec_path = SpecPath::parse("/A", &tokens, &paths).expect("spec path");
    OpinionKey {
        node: NodeId::ROOT,
        layer_strength: 0,
        layer,
        lookup_path,
        spec_path,
    }
}

#[test]
fn resolves_sparse_array_edit_over_dense_default() {
    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let prim = paths.intern(Path::parse_absolute("/A", &tokens).expect("valid path"));
    let field = tokens.intern("x");

    let mut index = PrimIndex::default();
    let key = test_key(LayerId(1), prim);
    index.add_keyed(
        key.clone(),
        LayerOffset::IDENTITY,
        field,
        PropertySpec::typed_attribute(int_array_type()).into(),
    );
    index.add_keyed(
        key.clone(),
        LayerOffset::IDENTITY,
        field,
        FieldValue::Value(Value::ArrayEdit(ArrayEdit {
            ops: vec![ArrayEditOp::Write {
                src: ArrayEditOperand::Literal(Value::Int(9)),
                index: ArrayIndex::Position(0),
            }],
        }))
        .into(),
    );
    index.add_keyed(
        OpinionKey {
            layer_strength: 1,
            ..key.clone()
        },
        LayerOffset::IDENTITY,
        field,
        FieldValue::Value(array_value(&[1, 2])).into(),
    );

    let stage = Stage::from_parts(HashMap::from([(prim, index)]), HashMap::new(), false, None);
    let resolved = stage.resolve_field(prim, field).expect("resolved value");
    assert_eq!(resolved.value, array_value(&[9, 2]));
}

#[test]
fn resolves_time_sampled_sparse_array_edits() {
    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let prim = paths.intern(Path::parse_absolute("/A", &tokens).expect("valid path"));
    let field = tokens.intern("x");

    let identity = Value::ArrayEdit(ArrayEdit::default());
    let override_sample = Value::ArrayEdit(ArrayEdit {
        ops: vec![ArrayEditOp::Write {
            src: ArrayEditOperand::Literal(Value::Int(9)),
            index: ArrayIndex::Position(0),
        }],
    });

    let mut index = PrimIndex::default();
    let key = test_key(LayerId(1), prim);
    index.add_keyed(
        key.clone(),
        LayerOffset::IDENTITY,
        field,
        PropertySpec::typed_attribute(int_array_type()).into(),
    );
    index.add_keyed(
        key.clone(),
        LayerOffset::IDENTITY,
        field,
        samples(vec![
            (0.0, identity.clone()),
            (2.0, override_sample),
            (3.0, identity),
        ]),
    );
    index.add_keyed(
        OpinionKey {
            layer_strength: 1,
            ..key.clone()
        },
        LayerOffset::IDENTITY,
        field,
        PropertySpec::attribute()
            .with_default(array_value(&[1, 2]))
            .into(),
    );

    let stage = Stage::from_parts(HashMap::from([(prim, index)]), HashMap::new(), false, None);
    assert_eq!(
        stage
            .resolve_property_path_at_time(PropertyPath::new(prim, field), Time::held(2.5))
            .expect("resolved override")
            .value,
        array_value(&[9, 2])
    );
    assert_eq!(
        stage
            .resolve_property_path_at_time(PropertyPath::new(prim, field), Time::held(3.5))
            .expect("resolved reset")
            .value,
        array_value(&[1, 2])
    );
}

#[test]
fn sampled_block_hides_weaker_array_at_time() {
    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let prim = paths.intern(Path::parse_absolute("/A", &tokens).expect("valid path"));
    let field = tokens.intern("x");

    let mut index = PrimIndex::default();
    let key = test_key(LayerId(1), prim);
    index.add_keyed(
        key.clone(),
        LayerOffset::IDENTITY,
        field,
        PropertySpec::typed_attribute(int_array_type()).into(),
    );
    index.add_keyed(
        key.clone(),
        LayerOffset::IDENTITY,
        field,
        samples(vec![(0.0, Value::Blocked)]),
    );
    index.add_keyed(
        OpinionKey {
            layer_strength: 1,
            ..key.clone()
        },
        LayerOffset::IDENTITY,
        field,
        PropertySpec::attribute()
            .with_default(array_value(&[42]))
            .into(),
    );

    // Spec: AOUSD Core §12.3.6 (individual time samples can be blocked).
    let stage = Stage::from_parts(HashMap::from([(prim, index)]), HashMap::new(), false, None);
    for time in [0.0, 1.0] {
        assert_eq!(
            stage.resolve_value_at_time(prim, field, Time::held(time)),
            None,
            "the sampled block must hide the weaker array at t={time}"
        );
    }
}

/// Builds a `Mesh`-typed `/A` whose `x` array field carries `opinions`
/// (strongest first) and whose schema fallback is `[5, 6]`.
fn schema_fallback_fixture(
    opinions: Vec<FieldValue>,
) -> (Stage, crate::doc::InMemoryStore, PathId, TokenId) {
    schema_fallback_fixture_of(opinions, array_value(&[5, 6]), int_array_type())
}

/// Like [`schema_fallback_fixture`], for a property of `property_type`
/// whose schema fallback is `fallback`.
fn schema_fallback_fixture_of(
    opinions: Vec<FieldValue>,
    fallback: Value,
    property_type: PropertyType,
) -> (Stage, crate::doc::InMemoryStore, PathId, TokenId) {
    let mut store = crate::doc::InMemoryStore::default();
    let prim = store.path("/A");
    let field = store.tokens.intern("x");
    let mesh = store.tokens.intern("Mesh");

    let mut layer = crate::doc::Layer::new(LayerId(1));
    layer.insert_prim(
        prim,
        PrimSpec {
            type_name: Some(mesh),
            ..PrimSpec::default()
        },
    );
    store.insert_layer(layer);

    let mut builder = SchemaRegistry::builder();
    builder.register(
        crate::schema::SchemaDefinition::typed(mesh)
            .with_property(PropertyDefinition::attribute(field).with_fallback(fallback)),
    );
    let registry = builder.build(&store.tokens);

    let mut index = PrimIndex::default();
    let key = test_key(LayerId(1), prim);
    index.add_source(OpinionSource {
        key: key.clone(),
        layer_offset: LayerOffset::IDENTITY,
    });
    for (strength, value) in opinions.into_iter().enumerate() {
        index.add_keyed(
            OpinionKey {
                layer_strength: u16::try_from(strength).expect("small fixture"),
                ..key.clone()
            },
            LayerOffset::IDENTITY,
            field,
            // Schema fallbacks are for properties: author each value as an
            // attribute default.
            match value {
                FieldValue::Value(default) => PropertySpec::typed_attribute(property_type.clone())
                    .with_default(default)
                    .into(),
                other => other.into(),
            },
        );
    }

    let mut stage = Stage::from_parts(HashMap::from([(prim, index)]), HashMap::new(), false, None);
    stage.schemas = Some(Arc::new(registry));
    stage.prepare_type_info(&mut store);
    (stage, store, prim, field)
}

#[test]
fn typed_default_read_borrows_the_winning_dense_array() {
    let (stage, _store, prim, field) = schema_fallback_fixture(vec![
        FieldValue::Value(Value::Double(2.0)),
        FieldValue::Value(array_value(&[1, 2])),
    ]);
    let opinions = stage.prims[&prim].property_opinions(field).unwrap();
    let Value::Array(original) = opinions.records()[1].value.default_value().unwrap() else {
        panic!("array opinion");
    };
    let resolved = stage
        .read_property(
            PropertyPath::new(prim, field),
            Time::Default,
            |value| match value {
                Value::Array(items) => Some(items.as_ptr()),
                _ => None,
            },
        )
        .unwrap();
    assert_eq!(resolved.value, original.as_ptr());
    assert!(resolved.provenance.is_none());
}

#[test]
fn typed_default_reads_preserve_compositional_families() {
    let edit = Value::ArrayEdit(ArrayEdit {
        ops: vec![ArrayEditOp::Write {
            src: ArrayEditOperand::Literal(Value::Int(9)),
            index: ArrayIndex::Position(0),
        }],
    });
    let expression = |text: &str| Value::PathExpression(text.into());
    let cases = [
        (
            vec![edit, array_value(&[1, 2])],
            array_value(&[5, 6]),
            int_array_type(),
            array_value(&[9, 2]),
        ),
        (
            vec![
                Value::Dictionary(vec![("a".into(), Value::Int(1).into())]),
                Value::Dictionary(vec![("b".into(), Value::Int(2).into())]),
            ],
            Value::Dictionary(vec![("c".into(), Value::Int(3).into())]),
            PropertyType::parse("dictionary").unwrap_or_else(PropertyType::unregistered),
            Value::Dictionary(vec![
                ("a".into(), Value::Int(1).into()),
                ("b".into(), Value::Int(2).into()),
                ("c".into(), Value::Int(3).into()),
            ]),
        ),
        (
            vec![expression("/Strong %_")],
            expression("/Fallback"),
            PropertyType::parse("pathExpression").unwrap(),
            expression("/Strong /Fallback"),
        ),
    ];
    for (opinions, fallback, ty, expected) in cases {
        // An incompatible dense opinion is skipped before the existing
        // family resolver sees the remaining source stack.
        let mut chain = vec![FieldValue::Value(Value::Double(2.0))];
        chain.extend(opinions.into_iter().map(FieldValue::Value));
        let (stage, _store, prim, field) = schema_fallback_fixture_of(chain, fallback, ty);
        let resolved = stage
            .read_property(PropertyPath::new(prim, field), Time::Default, |value| {
                (!matches!(value, Value::Double(_))).then(|| value.clone())
            })
            .unwrap();
        assert_eq!(resolved.value, expected);
        assert!(resolved.provenance.is_none());
    }
}

/// A path expression's `%_` composes over the next weaker opinion, and
/// over the schema fallback once no authored opinion is left, through
/// every resolution and explanation entry point.
///
/// Spec: AOUSD Core §12.3, §13.3.2.4. OpenUSD:
/// `SdfPathExpression::ComposeOver`.
#[test]
fn path_expressions_compose_over_the_schema_fallback() {
    let expression = |text: &str| Value::PathExpression(text.into());
    let (stage, _store, prim, field) = schema_fallback_fixture_of(
        vec![
            FieldValue::Value(expression("/Strong %_")),
            FieldValue::Value(expression("%_ /Weak")),
        ],
        expression("/Fallback"),
        PropertyType::parse("pathExpression").unwrap(),
    );
    let property = PropertyPath::new(prim, field);
    let authored = Some(expression("/Strong /Weak"));
    let composed = expression("/Strong (/Fallback /Weak)");

    assert_eq!(
        stage.resolve_field_path(property).map(|r| r.value),
        authored
    );
    assert_eq!(
        stage
            .resolve_property_path_at_time(property, Time::held(1.0))
            .map(|r| r.value),
        authored
    );
    assert_eq!(
        stage
            .resolve_value_with_schema(prim, field)
            .map(|r| r.value),
        Some(ResolvedValue::Scalar(composed.clone()))
    );
    assert_eq!(
        stage
            .resolve_value_at_time_with_schema(prim, field, Time::held(1.0),)
            .map(|r| r.value),
        Some(composed.clone())
    );
    let explained = stage
        .explain_value_with_schema(prim, field, Time::Default)
        .expect("authored");
    assert_eq!(explained.value, Some(composed.clone()));
    assert!(explained.seeded_by_fallback);
    assert_eq!(explained.contributors().count(), 2);
    let explained = stage
        .explain_value_with_schema(prim, field, Time::held(1.0))
        .expect("authored");
    assert_eq!(explained.value, Some(composed));
    assert_eq!(explained.contributors().count(), 2);
}

/// A stage over one prim `/A` whose attribute `x` has `specs`, strongest
/// first.
fn property_stack_fixture(specs: Vec<PropertySpec>) -> (Stage, PathId, TokenId) {
    property_stack_fixture_in(&crate::doc::InMemoryStore::default(), specs)
}

/// [`property_stack_fixture`] over `store`'s interners.
fn property_stack_fixture_in(
    store: &crate::doc::InMemoryStore,
    specs: Vec<PropertySpec>,
) -> (Stage, PathId, TokenId) {
    let prim = store.path("/A");
    let field = store.tokens.intern("x");
    let mut index = PrimIndex::default();
    let key = test_key(LayerId(1), prim);
    index.add_source(OpinionSource {
        key: key.clone(),
        layer_offset: LayerOffset::IDENTITY,
    });
    for (strength, spec) in specs.into_iter().enumerate() {
        index.add_keyed(
            OpinionKey {
                layer_strength: u16::try_from(strength).expect("small fixture"),
                ..key.clone()
            },
            LayerOffset::IDENTITY,
            field,
            spec.into(),
        );
    }
    let stage = Stage::from_parts(HashMap::from([(prim, index)]), HashMap::new(), false, None);
    (stage, prim, field)
}

/// A single time sample is a time-varying source although every
/// numeric time reads the same value: the default-time read differs.
/// A dense default over it is not. OpenUSD 26.11
/// `UsdResolveInfo::ValueSourceMightBeTimeVarying`.
///
/// Spec: AOUSD Core §12.3.2.
#[test]
fn single_sample_is_a_time_varying_source() {
    let ty = PropertyType::parse("double").unwrap();
    let sample = PropertySpec::typed_attribute(ty.clone())
        .with_time_samples(vec![(1.0, Value::Double(2.0))]);
    let (stage, prim, field) = property_stack_fixture(vec![sample.clone()]);
    assert!(!stage.property_might_be_time_varying(prim, field));
    assert!(stage.property_value_source_might_be_time_varying(prim, field));
    let dense = PropertySpec::typed_attribute(ty).with_default(Value::Double(4.0));
    let (stage, prim, field) = property_stack_fixture(vec![dense, sample]);
    assert!(!stage.property_value_source_might_be_time_varying(prim, field));
}

/// A sparse default over a single weaker time sample might vary: OpenUSD
/// resolves its source as the default and asks whether the source might
/// vary, though every numeric time reads the same. A single sample of a
/// type that composes might vary too, as OpenUSD asks its type
/// (`_ValueMightBeTimeVaryingFromResolveInfo`, `pxr/usd/usd/stage.cpp`).
///
/// Spec: AOUSD Core §12.3.2.
#[test]
fn sparse_defaults_and_composing_samples_might_vary() {
    let ty = PropertyType::parse("pathExpression").unwrap();
    let expression = |text: &str| Value::PathExpression(text.into());
    let weak = PropertySpec::typed_attribute(ty.clone())
        .with_time_samples(vec![(1.0, expression("/Weak"))]);
    let sparse = PropertySpec::typed_attribute(ty.clone()).with_default(expression("%_ /Other"));
    let (stage, prim, field) = property_stack_fixture(vec![sparse, weak.clone()]);
    assert!(stage.property_might_be_time_varying(prim, field));
    assert_eq!(stage.property_sample_times(prim, field), vec![1.0]);
    let sample =
        PropertySpec::typed_attribute(ty).with_time_samples(vec![(1.0, expression("%_ /Other"))]);
    let (stage, prim, field) = property_stack_fixture(vec![sample.clone(), weak]);
    assert!(stage.property_might_be_time_varying(prim, field));
    let (stage, prim, field) = property_stack_fixture(vec![sample]);
    assert!(stage.property_might_be_time_varying(prim, field));
    let dense = PropertySpec::typed_attribute(PropertyType::parse("double").unwrap())
        .with_time_samples(vec![(1.0, Value::Double(2.0))]);
    let (stage, prim, field) = property_stack_fixture(vec![dense]);
    assert!(!stage.property_might_be_time_varying(prim, field));
}

#[test]
fn authored_variation_matches_full_resolution_across_opinion_stacks() {
    let attr = PropertySpec::attribute();
    let dense = Value::Double(1.0);
    let sparse = Value::PathExpression("%_".into());
    let cases = [
        attr.clone(),
        attr.clone().with_default(dense.clone()),
        attr.clone().with_default(sparse.clone()),
        attr.clone().with_default(Value::Blocked),
        attr.clone().with_default(Value::AnimationBlock),
        attr.clone().with_time_samples(vec![]),
        attr.clone().with_time_samples(vec![(1.0, dense.clone())]),
        attr.clone().with_time_samples(vec![(1.0, sparse.clone())]),
        attr.with_default(Value::AnimationBlock)
            .with_time_samples(vec![(0.0, sparse), (2.0, dense)]),
    ];
    for strong in &cases {
        for middle in &cases {
            for weak in &cases {
                let (stage, prim, field) =
                    property_stack_fixture(vec![strong.clone(), middle.clone(), weak.clone()]);
                assert_eq!(
                    stage.property_might_be_time_varying(prim, field),
                    stage.property_time_info(prim, field).varying,
                    "{strong:?} over {middle:?} over {weak:?}"
                );
                assert_eq!(
                    stage.property_value_source_might_be_time_varying(prim, field),
                    stage.resident_value_source_might_be_time_varying(prim, field),
                    "{strong:?} over {middle:?} over {weak:?}"
                );
            }
        }
    }
}

/// A path expression's type composes over a weaker one, so the sample
/// grid keeps weaker samples under a stronger expression, with or
/// without `%_`, as OpenUSD's does (`VtValue::CanComposeOver`).
///
/// Spec: AOUSD Core §12.3.2.
#[test]
fn path_expressions_keep_weaker_sample_grids() {
    let ty = PropertyType::parse("pathExpression").unwrap();
    let expression = |text: &str| Value::PathExpression(text.into());
    let weak = PropertySpec::typed_attribute(ty.clone()).with_time_samples(vec![
        (1.0, expression("/Weak1")),
        (3.0, expression("/Weak3")),
    ]);
    let strong_samples = PropertySpec::typed_attribute(ty.clone())
        .with_time_samples(vec![(2.0, expression("/Other"))]);
    let (stage, prim, field) = property_stack_fixture(vec![strong_samples, weak.clone()]);
    assert_eq!(
        stage.property_sample_times(prim, field),
        vec![1.0, 2.0, 3.0]
    );

    let strong_default =
        PropertySpec::typed_attribute(ty.clone()).with_default(expression("%_ /Other"));
    let (stage, prim, field) = property_stack_fixture(vec![strong_default, weak.clone()]);
    assert_eq!(stage.property_sample_times(prim, field), vec![1.0, 3.0]);
    assert!(stage.property_might_be_time_varying(prim, field));

    // A block still hides them.
    let blocked = PropertySpec::typed_attribute(ty).with_default(Value::Blocked);
    let (stage, prim, field) = property_stack_fixture(vec![blocked, weak]);
    assert!(stage.property_sample_times(prim, field).is_empty());
    assert!(!stage.property_might_be_time_varying(prim, field));
}

/// An animation block hides weaker time samples and splines, not their
/// defaults, and the explanation says so (the value matrix's `absp_dbl`
/// covers splines): the weaker default answers
/// numeric times, as the read does (OpenUSD `UsdAttribute::BlockAnimation`;
/// `GetResolveInfo` names the default).
///
/// Spec: AOUSD Core §12.3.
#[test]
fn explanations_follow_animation_blocks() {
    let ty = PropertyType::parse("double").unwrap();
    let block = PropertySpec::typed_attribute(ty.clone()).with_default(Value::AnimationBlock);
    let sampled = PropertySpec::typed_attribute(ty.clone())
        .with_default(Value::Double(1.5))
        .with_time_samples(vec![(1.0, Value::Double(10.0)), (3.0, Value::Double(30.0))]);
    let (stage, prim, field) = property_stack_fixture(vec![block, sampled]);
    let property = PropertyPath::new(prim, field);
    for time in [
        Time::held(0.0),
        Time::held(2.0),
        Time::at(2.0),
        Time::held(5.0),
    ] {
        let read = stage.resolve_property_path_at_time(property, time);
        assert_eq!(read.map(|r| r.value), Some(Value::Double(1.5)));
        let explained = stage.explain_property_value(property, time).unwrap();
        assert_eq!(explained.value, Some(Value::Double(1.5)));
        assert_eq!(explained.source, ValueSource::Default);
        let contributors: Vec<_> = explained.contributors().collect();
        assert_eq!(contributors.len(), 1);
        assert_eq!(contributors[0].opinion.source().key.layer_strength, 1);
        assert!(
            contributors[0]
                .samples
                .iter()
                .all(|sample| !sample.time.is_finite())
        );
    }
}

fn append_edit(value: i32) -> Value {
    Value::ArrayEdit(ArrayEdit {
        ops: vec![ArrayEditOp::Insert {
            src: ArrayEditOperand::Literal(Value::Int(value)),
            index: ArrayIndex::End,
        }],
    })
}

/// Before the first composed sample, edits that compose over a weaker
/// default hold their first sample, and the explanation names it as the
/// time samples the value comes from, as OpenUSD's resolve info does.
///
/// Spec: AOUSD Core §12.5.1.
#[test]
fn edits_held_before_their_first_sample_explain_as_samples() {
    let ty = PropertyType::parse("int[]").unwrap();
    let strong = PropertySpec::typed_attribute(ty.clone())
        .with_time_samples(vec![(2.0, append_edit(9)), (4.0, append_edit(8))]);
    let weak = PropertySpec::typed_attribute(ty).with_default(array_value(&[1, 2]));
    let (stage, prim, field) = property_stack_fixture(vec![strong, weak]);
    let property = PropertyPath::new(prim, field);
    for time in [Time::held(0.0), Time::at(1.0), Time::held(2.0)] {
        let explained = stage.explain_property_value(property, time).unwrap();
        assert_eq!(
            explained.value,
            stage
                .resolve_property_path_at_time(property, time)
                .map(|r| r.value)
        );
        assert!(
            matches!(
                explained.source,
                ValueSource::TimeSamples {
                    lower: 2.0,
                    upper: 2.0,
                    ..
                }
            ),
            "{time:?}: {:?}",
            explained.source
        );
    }
}

/// A sampled block in effect says which of its samples blocks the value,
/// before the first sample too, and its time samples are the source, as
/// `UsdAttribute::GetResolveInfo(time)` names them; a default block
/// offers no sample and names no source.
///
/// Spec: AOUSD Core §12.3.6.
#[test]
fn explanations_name_the_held_sampled_block() {
    let ty = PropertyType::parse("double").unwrap();
    let strong = PropertySpec::typed_attribute(ty.clone())
        .with_time_samples(vec![(2.0, Value::Blocked), (4.0, Value::Double(400.0))]);
    let weak = PropertySpec::typed_attribute(ty.clone())
        .with_time_samples(vec![(1.0, Value::Double(10.0)), (3.0, Value::Double(30.0))]);
    let (stage, prim, field) = property_stack_fixture(vec![strong, weak.clone()]);
    let property = PropertyPath::new(prim, field);
    for time in [Time::held(0.0), Time::held(3.0), Time::at(3.0)] {
        let explained = stage.explain_property_value(property, time).unwrap();
        assert_eq!(explained.value, None);
        // `UsdAttribute::GetResolveInfo(time)` names the time samples.
        assert!(
            matches!(explained.source, ValueSource::TimeSamples { lower, .. } if lower == 2.0),
            "{:?}",
            explained.source
        );
        let block = &explained.opinions[0];
        assert_eq!(block.role, OpinionRole::Block);
        assert_eq!(
            block.samples,
            vec![SampleUse {
                time: 2.0,
                role: OpinionRole::Block
            }]
        );
    }
    let blocked = PropertySpec::typed_attribute(ty).with_default(Value::Blocked);
    let (stage, prim, field) = property_stack_fixture(vec![blocked, weak]);
    let explained = stage
        .explain_property_value(PropertyPath::new(prim, field), Time::held(3.0))
        .unwrap();
    assert_eq!(explained.source, ValueSource::None);
    assert_eq!(explained.opinions[0].role, OpinionRole::Block);
    assert!(explained.opinions[0].samples.is_empty());
}

/// A property's metadata explanation reads as `Property::metadata` does,
/// and names the opinion, and so the layer, that supplied each entry of
/// a composed dictionary.
///
/// Spec: AOUSD Core §12.2.5, §13.3.2.3.
#[test]
fn property_metadata_explanations_name_each_entry_supplier() {
    let store = crate::doc::InMemoryStore::default();
    let custom = store.tokens.intern("customData");
    let entry = |key: &str, value: Value| (Arc::<str>::from(key), FieldValue::Value(value));
    let strong = PropertySpec::attribute().with_metadata(
        custom,
        Value::Dictionary(vec![entry("a", Value::String("strong".into()))]),
    );
    let weak = PropertySpec::attribute().with_metadata(
        custom,
        Value::Dictionary(vec![
            entry("a", Value::String("weak".into())),
            entry("p", Value::Asset("./weak.usda".into())),
        ]),
    );
    let (stage, prim, field) = property_stack_fixture_in(&store, vec![strong, weak]);
    let explained = stage
        .explain_property_metadata(prim, field, custom)
        .expect("authored");
    assert_eq!(
        explained.value,
        stage
            .resolve_property_metadata(prim, field, custom)
            .map(|resolved| resolved.value)
    );
    let supplied: Vec<(u16, Vec<KeyPath>)> = explained
        .contributors()
        .map(|opinion| match &opinion.role {
            OpinionRole::Contributed(Contribution::Dictionary(merge)) => (
                opinion.opinion.source().key.layer_strength,
                merge.supplied.clone(),
            ),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        supplied,
        vec![
            (0, vec![vec![Arc::from("a")]]),
            (1, vec![vec![Arc::from("p")]])
        ]
    );
    assert!(
        stage
            .explain_property_metadata(prim, field, store.tokens.intern("assetInfo"))
            .is_none()
    );
}

/// A block discards weaker authored opinions (AOUSD Core §12.3.6), but
/// stronger sparse edits still compose over the weakest dense value that
/// survives it, the schema fallback or the empty array (sparse-array-edits
/// proposal, "Value Resolution").
#[test]
fn stronger_array_edit_over_block_materializes_over_fallback() {
    let (stage, _store, prim, field) = schema_fallback_fixture(vec![
        FieldValue::Value(append_edit(7)),
        FieldValue::Value(Value::Blocked),
        FieldValue::Value(array_value(&[1, 2])),
    ]);

    let without_schema = stage
        .resolve_property_path(PropertyPath::new(prim, field))
        .expect("edit resolves");
    assert_eq!(
        without_schema.value,
        ResolvedValue::Scalar(array_value(&[7])),
        "without a schema fallback the edit materializes over the empty array"
    );

    let with_schema = stage
        .resolve_value_with_schema(prim, field)
        .expect("edit resolves");
    assert_eq!(
        with_schema.value,
        ResolvedValue::Scalar(array_value(&[5, 6, 7])),
        "the edit composes over the schema fallback, never over the blocked [1, 2]"
    );
}

#[test]
fn strongest_array_block_resolves_to_schema_fallback() {
    let (stage, _store, prim, field) = schema_fallback_fixture(vec![
        FieldValue::Value(Value::Blocked),
        FieldValue::Value(append_edit(7)),
        FieldValue::Value(array_value(&[1, 2])),
    ]);

    assert_eq!(
        stage.resolve_property_path(PropertyPath::new(prim, field)),
        None
    );
    let with_schema = stage
        .resolve_value_with_schema(prim, field)
        .expect("fallback resolves");
    assert_eq!(
        with_schema.value,
        ResolvedValue::Scalar(array_value(&[5, 6])),
        "a strongest block yields the schema fallback unmodified (AOUSD Core §12.3.6)"
    );
}

/// The schema-aware time query shares the default-time fallback
/// contract: edits over a block compose over the fallback, and a
/// strongest block resolves the fallback itself.
///
/// Spec: AOUSD Core §12.3.6 (blocked attributes), §13.3.2.4 (fallback
/// value resolution).
#[test]
fn time_query_with_schema_shares_the_fallback_contract() {
    let resolve = |stage: &Stage, prim, field| {
        [InterpolationType::Held, InterpolationType::Linear].map(|interp| {
            stage
                .resolve_value_at_time_with_schema(
                    prim,
                    field,
                    Time::At {
                        code: 1.0,
                        interpolation: interp,
                    },
                )
                .map(|resolved| resolved.value)
        })
    };
    let (stage, _store, prim, field) = schema_fallback_fixture(vec![
        FieldValue::Value(append_edit(7)),
        FieldValue::Value(Value::Blocked),
        FieldValue::Value(array_value(&[1, 2])),
    ]);
    assert_eq!(
        resolve(&stage, prim, field),
        [Some(array_value(&[5, 6, 7])), Some(array_value(&[5, 6, 7]))],
        "the edit composes over the fallback, never over the blocked [1, 2]"
    );
    assert_eq!(
        stage
            .resolve_property_path_at_time(PropertyPath::new(prim, field), Time::held(1.0))
            .map(|resolved| resolved.value),
        Some(array_value(&[7])),
        "without a schema the edit composes over the empty array"
    );

    let (stage, _store, prim, field) = schema_fallback_fixture(vec![
        FieldValue::Value(Value::Blocked),
        FieldValue::Value(array_value(&[1, 2])),
    ]);
    assert_eq!(
        resolve(&stage, prim, field),
        [Some(array_value(&[5, 6])), Some(array_value(&[5, 6]))],
        "a strongest block resolves the fallback unmodified"
    );
}

/// A layer sublayered twice contributes its spec twice, as in OpenUSD's
/// prim stack for the supplemental `BasicDuplicateSublayer` fixture;
/// `prim_stack` keeps only the strongest occurrence.
#[test]
fn explain_prim_keeps_repeated_sites() {
    use crate::doc::{InMemoryStore, Layer, PrimSpec, SublayerEntry};

    let mut store = InMemoryStore::default();
    let prim = store.path("/B");
    let mut root = Layer::new(LayerId(1));
    root.sublayers = vec![
        SublayerEntry::new(LayerId(2)),
        SublayerEntry::new(LayerId(2)),
    ];
    store.insert_layer(root);
    let mut shared = Layer::new(LayerId(2));
    shared.insert_prim(prim, PrimSpec::def());
    store.insert_layer(shared);

    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let full: Vec<_> = stage
        .explain_prim(prim)
        .expect("composed prim")
        .iter()
        .map(|source| (source.key.layer, source.key.spec_path.clone()))
        .collect();
    let spec = SpecPath::from_prim_path(prim);
    assert_eq!(
        full,
        [(LayerId(2), spec.clone()), (LayerId(2), spec.clone())]
    );
    assert_eq!(stage.prim_stack(prim), Some(vec![(LayerId(2), spec)]));
}

/// `timecode` values read through a reference's offset (`offset = 5`,
/// `scale = 2`) are in stage time wherever they are: an attribute
/// default, time samples, prim metadata and property metadata, and the
/// explanations report the same values.
#[test]
fn timecode_values_are_read_in_stage_time() {
    use crate::{InMemoryStore, Layer, PrimSpec, Reference, stage::StageOptions};

    let mut store = InMemoryStore::default();
    let (tree, asset) = (store.path("/Tree"), store.path("/Asset"));
    let (bloom, cues, custom_data) = (
        store.tokens.intern("bloom"),
        store.tokens.intern("cues"),
        store.tokens.intern("customData"),
    );
    let mut root = Layer::new(LayerId(1));
    let mut reference = Reference::new(LayerId(2), asset);
    reference.asset = Some("./asset.usda".into());
    reference.layer_offset = LayerOffset {
        offset: 5.0,
        scale: 2.0,
    };
    root.insert_prim(tree, PrimSpec::def().with_reference(reference));
    store.insert_layer(root);
    let timecode = PropertyType::parse("timecode").unwrap();
    let timecodes = PropertyType::parse("timecode[]").unwrap();
    let mut layer = Layer::new(LayerId(2));
    layer.insert_prim(
        asset,
        PrimSpec::def()
            .with_field(
                custom_data,
                Value::Dictionary(vec![("budded".into(), Value::TimeCode(2.0).into())]),
            )
            .with_property(
                bloom,
                PropertySpec::typed_attribute(timecode)
                    .with_default(Value::TimeCode(4.0))
                    .with_metadata(
                        custom_data,
                        Value::Dictionary(vec![("peak".into(), Value::TimeCode(6.0).into())]),
                    ),
            )
            .with_property(
                cues,
                PropertySpec::typed_attribute(timecodes).with_time_samples(vec![
                    (0.0, Value::Array(vec![Value::TimeCode(1.0)])),
                    (10.0, Value::Array(vec![Value::TimeCode(3.0)])),
                ]),
            ),
    );
    store.insert_layer(layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());

    let bloom = PropertyPath::new(tree, bloom);
    let default = Some(ResolvedValue::Scalar(Value::TimeCode(13.0)));
    assert_eq!(stage.resolve_property_path(bloom).map(|r| r.value), default);
    assert_eq!(
        stage
            .explain_property_value(bloom, Time::Default)
            .and_then(|e| e.value),
        Some(Value::TimeCode(13.0))
    );
    assert_eq!(
        stage
            .resolve_property_metadata(tree, bloom.property(), custom_data)
            .map(|r| r.value),
        Some(ResolvedValue::Dictionary(vec![(
            "peak".into(),
            Value::TimeCode(17.0).into()
        )]))
    );
    let budded = Some(ResolvedValue::Dictionary(vec![(
        "budded".into(),
        Value::TimeCode(9.0).into(),
    )]));
    assert_eq!(
        stage.resolve_value(tree, custom_data).map(|r| r.value),
        budded
    );
    assert_eq!(
        stage.explain_value(tree, custom_data).and_then(|e| e.value),
        budded
    );

    // The sample at layer time 10 is at stage time 25.
    let cues = PropertyPath::new(tree, cues);
    let at_25 = Some(Value::Array(vec![Value::TimeCode(11.0)]));
    assert_eq!(
        stage
            .resolve_property_path_at_time(cues, Time::held(25.0))
            .map(|r| r.value),
        at_25
    );
    assert_eq!(
        stage
            .explain_property_value(cues, Time::held(25.0))
            .and_then(|e| e.value),
        at_25
    );
}

#[cfg(test)]
mod property_order_tests {
    use super::*;
    use crate::InMemoryStore;
    use alloc::vec;

    /// An empty order keeps the names; a name listed twice moves once.
    #[test]
    fn property_order_moves_each_listed_name_once() {
        let store = InMemoryStore::default();
        let [alpha, beta, gamma] =
            ["alpha", "beta", "gamma"].map(|name| store.tokens().intern(name));
        let mut names = vec![alpha, beta, gamma];
        apply_property_order(&[], &mut names);
        assert_eq!(names, [alpha, beta, gamma]);
        apply_property_order(&[beta, beta], &mut names);
        assert_eq!(names, [beta, alpha, gamma]);
    }
}

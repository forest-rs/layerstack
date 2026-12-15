// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `SchemaEdit::define_prim`, `override_prim` and `create_class_prim`
//! against OpenUSD's `UsdStage::DefinePrim`, `OverridePrim` and
//! `CreateClassPrim`; `layerstack_conformance/tests/conformance/define_prim.rs`
//! checks them call by call
//! against OpenUSD itself.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use layerstack::{
    InMemoryStore, Layer, LayerId, LiveStage, PrimSpec, Reference, Specifier, StageOptions,
};

use super::{CannotEdit, EditTarget, PathId, SchemaEdit};

const ROOT: LayerId = LayerId(1);

#[test]
fn targets_can_be_parsed_before_their_prim_is_defined() {
    let (mut store, live) = stage(|_, _| {});
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    assert!(edit.parse_target("relative").is_err());
    let target = edit.parse_target("/Future.color").unwrap();
    assert!(target.property_path().is_some());
    let prim = edit.define_prim("/Future", "").unwrap();
    assert_eq!(target.prim_path(), prim.path());
}

#[cfg(feature = "usd-geom")]
#[test]
fn schema_definitions_accept_text_for_new_prims() {
    use crate::usd_geom::{Sphere, SphereEdit};
    use layerstack::{PathError, Time};

    let (mut store, mut live) = stage(|_, _| {});
    let view = live.view(&store);
    let root = view.root_layer().unwrap();
    let target = view.edit_target_for_layer(&root).unwrap();
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
    for (path, error) in [
        ("Relative/Path", PathError::NotAbsolute),
        ("/Uninterned//Child", PathError::EmptySegment),
        ("/Uninterned.size", PathError::InvalidPrimName),
        ("/Uninterned{set=choice}", PathError::InvalidPrimName),
    ] {
        assert_eq!(
            Sphere::define(&mut edit, path).unwrap_err(),
            CannotEdit::InvalidPath(error)
        );
    }
    assert!(edit.transaction().is_empty());
    assert!(edit.tokens().lookup("Uninterned").is_none());

    edit.define_prim("/World", "Xform").unwrap();
    let sphere_path = String::from("/World/Orb");
    let sphere = Sphere::define(&mut edit, &sphere_path).unwrap();
    let prim = sphere.as_prim();
    assert_eq!(prim.path(), sphere.path());
    assert_eq!(crate::InstanceEdit::new(prim, "a").as_prim(), prim);
    sphere.set_radius(&mut edit, 2.5);
    assert!(SphereEdit::new(&edit, "/World/Orb").unwrap().is_some());
    edit.override_prim("/Override").unwrap();
    edit.create_class_prim("/Template").unwrap();

    let transaction = edit.finish();
    let applied = live.apply(&mut store, &transaction).unwrap();
    assert_eq!(applied.layers, [root]);
    let view = live.view(&store);
    assert_eq!(view.prim("/World").unwrap().type_name(), Some("Xform"));
    assert_eq!(
        view.attribute("/World/Orb.radius")
            .unwrap()
            .value::<f64>(Time::Default),
        Some(2.5)
    );
    assert_eq!(view.prim("/Override").unwrap().specifier(), Specifier::Over);
    assert_eq!(
        view.prim("/Template").unwrap().specifier(),
        Specifier::Class
    );
}

#[test]
fn schema_edit_validates_targets_before_preparing_and_binds_group_transactions() {
    use layerstack::{EditError, FieldValue, TargetPath, Value};

    let (mut store, mut live) = stage(|store, layer| {
        layer.insert_prim(store.path("/Rock"), PrimSpec::def());
    });
    let rock = store.path("/Rock");
    let view = live.view(&store);
    let target = view
        .edit_target_for_layer(&view.root_layer().unwrap())
        .unwrap();
    let mut foreign = store.snapshot();
    let mut foreign_live = LiveStage::compose(&mut foreign, ROOT, StageOptions::default());
    assert!(matches!(
        SchemaEdit::new(foreign_live.stage(), &mut foreign, target.clone()),
        Err(EditError::ForeignEditTarget { layer: ROOT })
    ));

    let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
    let child = edit
        .group(|child| {
            child.author_metadata_by_key(
                TargetPath::Prim(rock),
                "customData",
                "score",
                Some(FieldValue::Value(Value::Int(8))),
            )?;
            Ok::<_, super::MetadataError>(child.transaction().clone())
        })
        .unwrap();
    assert_eq!(
        foreign_live.apply(&mut foreign, &child).unwrap_err(),
        EditError::ForeignEditTarget { layer: ROOT }
    );
    let txn = edit.finish();
    live.apply(&mut store, &txn).unwrap();
}

#[test]
fn undeclared_dynamic_writes_collect_no_edits() {
    use alloc::string::ToString;
    use layerstack::{EditError, PropertyPath, Rejection, Value};

    use crate::{AttributeWriteError, PrimEdit};

    let (mut store, mut live) = stage(|store, layer| {
        layer.insert_prim(store.path("/Rock"), PrimSpec::def());
    });
    let path = store.path("/Rock");
    let name = "custom:rating";
    let target = EditTarget::for_layer(ROOT);
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target.clone()).unwrap();
    let prim = PrimEdit::new(&edit, path).unwrap().unwrap();
    let expected = AttributeWriteError::Undeclared {
        prim: path,
        name: name.into(),
    };
    let error = prim
        .write_value(&mut edit, name, Value::Float(1.0))
        .unwrap_err();
    assert_eq!(error, expected);

    let token = edit.tokens().lookup(name).unwrap();
    assert_eq!(
        prim.write_value_at(&mut edit, name, 2.0, Value::Float(1.0)),
        Err(expected)
    );
    assert!(edit.finish().is_empty());
    let diagnostic = error.display(&store).to_string();
    assert!(diagnostic.contains("/Rock.custom:rating"));
    assert!(diagnostic.contains("SchemaEdit::declare_property"));

    let mut raw = layerstack::Transaction::new();
    raw.set_default(
        target.property(PropertyPath::new(path, token)),
        Value::Float(1.0),
    );
    assert!(matches!(
        live.apply(&mut store, &raw),
        Err(EditError::Rejected {
            reason: Rejection::UndeclaredType(_),
            ..
        })
    ));
}

#[test]
fn dynamic_writes_use_authored_and_pending_custom_declarations() {
    use layerstack::{
        PropertyDeclaration, PropertyKind, PropertyPath, PropertySpec, PropertyType, Value,
        Variability,
    };

    let ty = PropertyType::parse("float").unwrap();
    let (mut store, mut live) = stage(|store, layer| {
        let path = store.path("/Rock");
        let weight = store.tokens().intern("custom:weight");
        let mut spec = PrimSpec::def();
        spec.set_property(weight, PropertySpec::typed_attribute(ty.clone()).custom());
        layer.insert_prim(path, spec);
    });
    let path = store.path("/Rock");
    let pending = store.tokens().intern("custom:rating");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    let prim = crate::PrimEdit::new(&edit, path).unwrap().unwrap();
    prim.write_value(&mut edit, "custom:weight", Value::Float(2.0))
        .unwrap();
    assert!(edit.declare_property(
        PropertyPath::new(path, pending),
        &PropertyDeclaration {
            kind: PropertyKind::Attribute,
            type_name: Some(ty.clone()),
            variability: Variability::Varying,
            custom: true,
        },
    ));
    edit.group(|child| prim.write_value_at(child, "custom:rating", 3.0, Value::Float(4.0)))
        .unwrap();

    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
    let rock = store.layer(ROOT).unwrap().prim(path).unwrap();
    let weight = rock
        .property(store.tokens().lookup("custom:weight").unwrap())
        .unwrap();
    assert!(weight.custom);
    assert_eq!(weight.default, Some(Value::Float(2.0)));
    let rating = rock.property(pending).unwrap();
    assert!(rating.custom);
    assert_eq!(rating.type_name.as_ref(), Some(&ty));
    assert_eq!(
        rating.time_samples.get().unwrap(),
        &[(3.0, Value::Float(4.0))]
    );
}

#[cfg(feature = "usd-geom")]
#[test]
fn dynamic_writes_use_typed_and_instance_schemas_in_the_edit() {
    use layerstack::{PropertyPath, Value};

    use crate::{AttributeWriteError, InstanceEdit};

    let (mut store, mut live) = stage(|_, _| {});
    let path = store.path("/Rock");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    let prim = edit.define_prim(path, "Cube").unwrap();
    prim.write_value_at(&mut edit, "size", 2.0, Value::Double(3.0))
        .unwrap();
    edit.apply_api(path, "CollectionAPI", Some("front"))
        .unwrap();
    let instance = InstanceEdit::new(prim, "front");
    instance
        .write_value(
            &mut edit,
            "collection:__INSTANCE_NAME__:includeRoot",
            Value::Bool(true),
        )
        .unwrap();
    assert_eq!(
        instance.write_value_at(
            &mut edit,
            "collection:__INSTANCE_NAME__:missing",
            2.0,
            Value::Bool(false)
        ),
        Err(AttributeWriteError::Undeclared {
            prim: path,
            name: "collection:front:missing".into(),
        })
    );
    // Expanding another instance in a discarded group must leave the
    // original handle usable and the diagnostic name intact.
    let failed = edit.group(|group| {
        let nested = InstanceEdit::new(prim, "left:top");
        nested.write_value(
            group,
            "collection:__INSTANCE_NAME__:__INSTANCE_NAME__",
            Value::Bool(false),
        )
    });
    assert_eq!(
        failed,
        Err(AttributeWriteError::Undeclared {
            prim: path,
            name: "collection:left:top:__INSTANCE_NAME__".into(),
        })
    );
    let relationship = edit.tokens().intern("collection:front:includes");
    assert_eq!(
        instance.write_value(
            &mut edit,
            "collection:__INSTANCE_NAME__:includes",
            Value::Bool(true)
        ),
        Err(AttributeWriteError::NotAnAttribute(PropertyPath::new(
            path,
            relationship
        )))
    );
    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
    let rock = store.layer(ROOT).unwrap().prim(path).unwrap();
    let size = rock
        .property(store.tokens().lookup("size").unwrap())
        .unwrap();
    assert_eq!(
        size.time_samples.get().unwrap(),
        &[(2.0, Value::Double(3.0))]
    );
    let include = rock
        .property(
            store
                .tokens()
                .lookup("collection:front:includeRoot")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(include.default, Some(Value::Bool(true)));
    assert!(rock.property(relationship).is_none());
}

#[test]
fn dynamic_write_uses_an_unselected_variants_authored_type() {
    use layerstack::{
        PropertyEntry, PropertySpec, PropertyType, SpecPath, Value, VariantSetSpec, VariantSpec,
        Variants,
    };

    let (mut store, mut live) = stage(|store, layer| {
        let path = store.path("/Rock");
        let tokens = store.tokens();
        let name = tokens.intern("custom:rating");
        let look = tokens.intern("look");
        let bare = tokens.intern("bare");
        let painted = tokens.intern("painted");
        let mut variants = Variants::new();
        variants.insert(bare, VariantSpec::default());
        variants.insert(
            painted,
            VariantSpec {
                properties: alloc::vec![PropertyEntry {
                    name,
                    spec: PropertySpec::typed_attribute(PropertyType::parse("float").unwrap())
                        .custom()
                        .into(),
                }],
                ..VariantSpec::default()
            },
        );
        let mut prim = PrimSpec::def();
        let rare = prim.rare_mut();
        rare.variant_sets.insert(look, VariantSetSpec { variants });
        rare.variant_set_names.make_mut().prepend.push(look);
        rare.variant_selections.insert(look, bare);
        layer.insert_prim(path, prim);
    });
    let prim = store.path("/Rock");
    let branch = SpecPath::parse("/Rock{look=painted}", store.tokens(), store.paths()).unwrap();
    let target = EditTarget::for_local_variant(ROOT, &branch);
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
    let handle = crate::PrimEdit::new(&edit, prim).unwrap().unwrap();
    handle
        .write_value(&mut edit, "custom:rating", Value::Float(2.0))
        .unwrap();
    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
    let variant = store
        .layer(ROOT)
        .unwrap()
        .variant_spec_at(&branch, store.paths())
        .unwrap();
    assert_eq!(variant.properties[0].spec.default, Some(Value::Float(2.0)));
}

#[cfg(feature = "usd-geom")]
#[test]
fn pending_concrete_types_take_precedence_over_fallbacks() {
    use layerstack::Value;

    let (mut store, live) = stage(|store, layer| {
        let tokens = store.tokens();
        let sphere = Value::Array(alloc::vec![Value::Token(tokens.intern("Sphere"))]);
        layer.set_metadata(
            tokens.intern("fallbackPrimTypes"),
            Value::Dictionary(alloc::vec![
                ("Cube".into(), sphere.clone().into()),
                ("FutureSphere".into(), sphere.into()),
            ]),
        );
    });
    let path = store.path("/Shape");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    edit.define_prim(path, "Cube").unwrap();
    assert!(edit.is_a(path, "Cube"));
    assert!(!edit.is_a(path, "Sphere"));
    edit.define_prim(path, "FutureSphere").unwrap();
    assert!(edit.is_a(path, "Sphere"));
    assert!(edit.attribute_type(path, "radius").is_some());
}

#[cfg(feature = "usd-geom")]
#[test]
fn wide_prim_edits_survive_revisits_and_group_shadowing() {
    use crate::usd::CollectionApi;
    use layerstack::Value;

    let (mut store, mut live) = stage(|_, _| {});
    let first = store.path("/First");
    let second = store.path("/Second");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    for path in [first, second] {
        edit.define_prim(path, "Scope").unwrap();
        assert!(edit.applied_names(path).is_empty());
        for name in ["a", "b", "c", "d", "e", "f"] {
            CollectionApi::apply(&mut edit, path, name)
                .unwrap()
                .set_include_root(&mut edit, path == first);
        }
    }

    // Redefining the same path cannot borrow it twice, and revisiting
    // the other prim must preserve its existing opinions.
    edit.define_prim(second, "Xform").unwrap();
    edit.define_prim(first, "Xform").unwrap();
    assert_eq!(edit.applied_names(first).len(), 6);
    let field = "collection:a:includeRoot";
    assert_eq!(edit.default_value(first, field), Some(Value::Bool(true)));
    assert_eq!(edit.default_value(second, field), Some(Value::Bool(false)));
    edit.group(|child| {
        child.set_value(first, field, None, Value::Bool(false));
        child.set_value(second, field, None, Value::Bool(true));
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(edit.default_value(first, field), Some(Value::Bool(false)));
    assert_eq!(edit.default_value(second, field), Some(Value::Bool(true)));
    assert!(
        edit.group(|child| {
            child.remove_property(first, field);
            child
                .apply_api(second, "CollectionAPI", Some("discarded"))
                .unwrap();
            Err::<(), _>(())
        })
        .is_err()
    );
    assert_eq!(edit.applied_names(second).len(), 6);
    assert_eq!(edit.default_value(first, field), Some(Value::Bool(false)));
    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
}

#[cfg(feature = "usd-geom")]
#[test]
fn grouped_pending_prims_keep_order_and_restore_parent_on_failure() {
    use layerstack::Value;

    let (mut store, mut live) = stage(|_, _| {});
    let world = store.path("/World");
    let a = store.path("/World/A");
    let discarded = store.path("/World/Discarded");
    let b = store.path("/World/B");
    let over = store.path("/World/Over");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    edit.define_prim(a, "Cube").unwrap();
    edit.set_value(a, "size", None, Value::Double(3.0));
    edit.apply_api(a, "CollectionAPI", Some("first")).unwrap();
    edit.override_prim(over).unwrap();

    let failure = edit.group(|outer| {
        assert!(outer.is_a(a, "Cube"));
        assert_eq!(outer.default_value(a, "size"), Some(Value::Double(3.0)));
        outer.group(|inner| {
            inner.remove_property(a, "size");
            inner.define_prim(a, "Sphere").unwrap();
            inner.define_prim(discarded, "Cube").unwrap();
            Ok::<_, ()>(())
        })?;
        assert!(outer.is_a(a, "Sphere"));
        assert_eq!(outer.all_children(world), [a, discarded, over]);
        Err::<(), _>(())
    });
    assert_eq!(failure, Err(()));
    assert!(edit.is_a(a, "Cube"));
    assert_eq!(edit.default_value(a, "size"), Some(Value::Double(3.0)));
    assert_eq!(edit.all_children(world), [a, over]);

    edit.group(|group| {
        group.define_prim(b, "Cube").unwrap();
        group.set_value(a, "size", None, Value::Double(5.0));
        group.apply_api(a, "CollectionAPI", Some("second")).unwrap();
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(
        edit.applied_names(a)
            .iter()
            .map(|&name| edit.store.tokens().resolve(name))
            .collect::<Vec<_>>(),
        ["CollectionAPI:first", "CollectionAPI:second"]
    );
    assert_eq!(edit.all_children(world), [a, b, over]);
    assert_eq!(edit.default_value(a, "size"), Some(Value::Double(5.0)));

    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
    let authored = store.layer(ROOT).unwrap();
    assert!(authored.prim(discarded).is_none());
    let prop = authored
        .prim(a)
        .unwrap()
        .property(store.tokens().lookup("size").unwrap())
        .unwrap();
    assert_eq!(prop.default, Some(Value::Double(5.0)));
}

#[test]
fn instance_setters_follow_the_strongest_live_declaration() {
    use crate::InstanceEdit;
    use layerstack::{
        ListOp, PropertyDefinition, PropertyType, SchemaDefinition, SchemaKind, SchemaRegistry,
        Value,
    };

    let mut store = InMemoryStore::default();
    let tokens = store.tokens();
    let attr = |name, ty| {
        PropertyDefinition::attribute(tokens.intern(name))
            .with_type(PropertyType::parse(ty).unwrap())
    };
    let template = "slot:__INSTANCE_NAME__:value";
    let mut builder = SchemaRegistry::builder();
    builder
        .register(
            SchemaDefinition::typed(tokens.intern("Panel"))
                .with_property(attr("slot:a:value", "double")),
        )
        .register(
            SchemaDefinition::new(tokens.intern("SlotAPI"), SchemaKind::MultipleApplyApi)
                .with_property(attr(template, "int"))
                .with_property(attr("slot:__INSTANCE_NAME__:sub:value", "float")),
        )
        .register(
            SchemaDefinition::new(tokens.intern("OtherAPI"), SchemaKind::MultipleApplyApi)
                .with_property(attr(template, "string")),
        );
    let options = StageOptions {
        schemas: Some(Arc::new(builder.build(tokens))),
        ..StageOptions::default()
    };
    let existing = store.path("/Existing");
    let fresh = store.path("/Fresh");
    let mixed = store.path("/Mixed");
    let mut layer = Layer::new(ROOT);
    layer.insert_prim(
        existing,
        PrimSpec::def().with_field(
            tokens.intern("apiSchemas"),
            ListOp::prepended(alloc::vec![tokens.intern("SlotAPI:b")]),
        ),
    );
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, ROOT, options);
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    edit.define_prim(fresh, "Panel").unwrap();
    let apply = |edit: &mut SchemaEdit<'_>, path: PathId, api: &str, instance: &str| {
        let prim = edit.apply_api(path, api, Some(instance)).unwrap();
        InstanceEdit::new(prim, instance)
    };
    let b = apply(&mut edit, fresh, "SlotAPI", "b");
    apply(&mut edit, fresh, "SlotAPI", "a").write_schema_value(
        &mut edit,
        template,
        Value::Double(1.0),
    );
    apply(&mut edit, fresh, "SlotAPI", "c").write_schema_value_at(
        &mut edit,
        template,
        1.0,
        Value::Int(2),
    );
    b.write_schema_value(&mut edit, template, Value::Int(3));
    apply(&mut edit, fresh, "SlotAPI", "b:sub").write_schema_value(
        &mut edit,
        template,
        Value::Float(4.0),
    );
    apply(&mut edit, existing, "OtherAPI", "a");
    apply(&mut edit, existing, "OtherAPI", "b").write_schema_value(
        &mut edit,
        template,
        Value::Int(5),
    );
    edit.define_prim(mixed, "Panel").unwrap();
    apply(&mut edit, mixed, "SlotAPI", "b");
    apply(&mut edit, mixed, "OtherAPI", "b").write_schema_value(&mut edit, template, Value::Int(6));
    let transaction = edit.finish();
    live.apply(&mut store, &transaction).unwrap();
    for (path, name, ty) in [
        (fresh, "slot:a:value", "double"),
        (fresh, "slot:b:value", "int"),
        (fresh, "slot:c:value", "int"),
        (fresh, "slot:b:sub:value", "float"),
        (existing, "slot:b:value", "int"),
        (mixed, "slot:b:value", "int"),
    ] {
        let property = store
            .layer(ROOT)
            .unwrap()
            .prim(path)
            .unwrap()
            .property(store.tokens().lookup(name).unwrap())
            .unwrap();
        assert_eq!(
            property.type_name.as_ref().unwrap().type_name(),
            ty,
            "{name}"
        );
    }
}

#[test]
fn application_restrictions_on_pending_schemas_work_on_typeless_prims() {
    use layerstack::{CannotApply, SchemaDefinition, SchemaKind, SchemaRegistry};
    let mut store = InMemoryStore::default();
    store.insert_layer(Layer::new(ROOT));
    let tokens = store.tokens();
    let base = tokens.intern("Base");
    let permit = tokens.intern("PermitAPI");
    let mut builder = SchemaRegistry::builder();
    builder.register(SchemaDefinition::new(base, SchemaKind::AbstractTyped));
    builder.register(SchemaDefinition::api(permit));
    builder.register(SchemaDefinition::api(tokens.intern("TypedAPI")).with_can_only_apply_to(base));
    builder.register(
        SchemaDefinition::api(tokens.intern("RestrictedAPI")).with_can_only_apply_to(permit),
    );
    let options = StageOptions {
        schemas: Some(Arc::new(builder.build(tokens))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, ROOT, options);
    for (path, type_name) in [
        ("/Plain", ""),
        ("/Abstract", "Base"),
        ("/Unknown", "Missing"),
    ] {
        let path = store.path(path);
        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
        edit.define_prim(path, type_name).unwrap();
        for api in ["TypedAPI", "RestrictedAPI"] {
            assert!(matches!(
                edit.apply_api(path, api, None),
                Err(super::ApplySchemaError::CannotApply(
                    CannotApply::NotATarget { .. }
                ))
            ));
        }
        edit.apply_api(path, "PermitAPI", None).unwrap();
        edit.apply_api(path, "RestrictedAPI", None).unwrap();
        let transaction = edit.finish();
        live.apply(&mut store, &transaction).unwrap();
    }
}

/// A stage over one layer, built by `build`.
fn stage(build: impl FnOnce(&mut InMemoryStore, &mut Layer)) -> (InMemoryStore, LiveStage) {
    let mut store = InMemoryStore::default();
    let mut layer = Layer::new(ROOT);
    build(&mut store, &mut layer);
    store.insert_layer(layer);
    let options = StageOptions {
        schemas: Some(Arc::new(crate::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let live = LiveStage::compose(&mut store, ROOT, options);
    (store, live)
}

/// Defines each `(path, schema)` in one edit and applies it; the number
/// of operations it collected.
fn define(store: &mut InMemoryStore, live: &mut LiveStage, prims: &[(&str, &str)]) -> usize {
    let paths: Vec<PathId> = prims.iter().map(|(path, _)| store.path(path)).collect();
    let mut edit = SchemaEdit::new(live.stage(), store, EditTarget::for_layer(ROOT)).unwrap();
    for (&path, (_, schema)) in paths.iter().zip(prims) {
        edit.define_prim(path, schema).expect("definable");
    }
    let transaction = edit.finish();
    live.apply(store, &transaction).expect("applies");
    transaction.len()
}

/// The root layer's spec at `path`: its specifier and type name.
fn spec(store: &mut InMemoryStore, path: &str) -> Option<(Option<Specifier>, Option<String>)> {
    let path = store.path(path);
    let spec = store.layer(ROOT)?.prim(path)?;
    let type_name = spec
        .type_name
        .map(|ty| String::from(store.tokens().resolve(ty)));
    Some((spec.specifier, type_name))
}

#[test]
fn malformed_ancestor_is_rejected_before_collecting_an_edit() {
    let (mut store, live) = stage(|_, _| {});
    let malformed =
        layerstack::Path::parse_absolute("/合法/bad name/Leaf", store.tokens()).unwrap();
    let path = store.paths().intern(malformed);
    let name = store.tokens().intern("bad name");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    assert!(
        matches!(edit.define_prim(path, "Xform"), Err(CannotEdit::InvalidPrimName(n)) if n == name)
    );
    assert!(matches!(edit.override_prim(path), Err(CannotEdit::InvalidPrimName(n)) if n == name));
    assert!(edit.finish().is_empty());
}

#[test]
fn undefined_ancestors_are_defined_first() {
    let (mut store, mut live) = stage(|store, layer| {
        let g = store.path("/G");
        layer.define_prim(g, PrimSpec::over(), store.paths());
    });
    define(&mut store, &mut live, &[("/G/H/I", "Xform")]);
    assert_eq!(spec(&mut store, "/G"), Some((Some(Specifier::Def), None)));
    assert_eq!(spec(&mut store, "/G/H"), Some((Some(Specifier::Def), None)));
    assert_eq!(
        spec(&mut store, "/G/H/I"),
        Some((Some(Specifier::Def), Some("Xform".into())))
    );
    let leaf = store.path("/G/H/I");
    assert!(
        live.stage()
            .prim(leaf, &store)
            .is_some_and(layerstack::Prim::is_defined),
        "the prim is defined, its ancestors too"
    );
}

#[test]
fn a_defined_parent_can_have_an_undefined_ancestor() {
    let (mut store, mut live) = stage(|store, layer| {
        let outer = store.path("/Outer");
        let inner = store.path("/Outer/Inner");
        layer.define_prim(outer, PrimSpec::over(), store.paths());
        layer.define_prim(inner, PrimSpec::def(), store.paths());
    });
    let ops = define(&mut store, &mut live, &[("/Outer/Inner/Leaf", "")]);
    assert_eq!(ops, 2, "only the over and leaf need definitions");
    assert_eq!(
        spec(&mut store, "/Outer"),
        Some((Some(Specifier::Def), None))
    );
}

#[test]
fn an_over_is_upgraded_and_a_defined_prim_left_alone() {
    let (mut store, mut live) = stage(|store, layer| {
        let over = store.path("/Over");
        layer.define_prim(over, PrimSpec::over(), store.paths());
        let xform = store.tokens().intern("Xform");
        let same = store.path("/Same");
        layer.define_prim(same, PrimSpec::def().with_type_name(xform), store.paths());
    });
    define(&mut store, &mut live, &[("/Over", "Xform")]);
    assert_eq!(
        spec(&mut store, "/Over"),
        Some((Some(Specifier::Def), Some("Xform".into())))
    );
    assert_eq!(
        define(&mut store, &mut live, &[("/Same", "Xform"), ("/Same", "")]),
        0,
        "already defined as the schema"
    );
    define(&mut store, &mut live, &[("/Same", "Scope")]);
    assert_eq!(
        spec(&mut store, "/Same"),
        Some((Some(Specifier::Def), Some("Scope".into())))
    );
}

#[test]
fn prims_defined_earlier_in_the_edit_count_as_defined() {
    let (mut store, mut live) = stage(|_, _| {});
    // `/Seq` gets `def` once, as `/Seq/A`'s ancestor; the second `/Seq/A`
    // is already an `Xform`; the last retypes it.
    let ops = define(
        &mut store,
        &mut live,
        &[
            ("/Seq/A", "Xform"),
            ("/Seq/A/B", ""),
            ("/Seq/A", "Xform"),
            ("/Seq", ""),
        ],
    );
    assert_eq!(
        ops, 4,
        "`/Seq`'s specifier, `/Seq/A`'s and its type, `/Seq/A/B`'s"
    );
    assert_eq!(spec(&mut store, "/Seq"), Some((Some(Specifier::Def), None)));
    assert_eq!(
        spec(&mut store, "/Seq/A/B"),
        Some((Some(Specifier::Def), None))
    );
}

#[test]
fn the_pseudo_root_is_never_authored() {
    let (mut store, mut live) = stage(|_, _| {});
    assert_eq!(define(&mut store, &mut live, &[("/", "Xform")]), 0);
}

#[test]
fn a_path_beneath_an_instance_or_in_a_prototype_is_refused() {
    let (mut store, live) = stage(|store, layer| {
        let prototype = store.path("/Prototype");
        let child = store.path("/Prototype/Child");
        let instance = store.path("/Instance");
        layer.define_prim(prototype, PrimSpec::def(), store.paths());
        layer.define_prim(child, PrimSpec::def(), store.paths());
        let spec = PrimSpec::def()
            .with_instanceable(true)
            .with_reference(Reference::new(ROOT, prototype));
        layer.define_prim(instance, spec, store.paths());
    });
    let instance = store.path("/Instance");
    let proxy = store.path("/Instance/Child");
    let beneath = store.path("/Instance/New/Leaf");
    let prototype = store.path("/__Prototype_1/Child");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    for path in [proxy, beneath] {
        assert_eq!(
            edit.define_prim(path, "Xform").err(),
            Some(CannotEdit::BeneathInstance { instance })
        );
    }
    assert_eq!(
        edit.define_prim(prototype, "Xform").err(),
        Some(CannotEdit::InPrototype)
    );
    assert!(edit.transaction().is_empty(), "a refusal authors nothing");
    edit.define_prim(instance, "Scope")
        .expect("the instance itself may be retyped");
    assert!(!edit.transaction().is_empty());
}

/// Every route that names a prim by path refuses an instance proxy and a
/// prototype prim through a local layer, before it authors anything; the
/// instance itself and a target that maps the proxy elsewhere are allowed.
#[cfg(feature = "usd-lux")]
#[test]
fn handles_and_applied_schemas_refuse_instance_proxies() {
    use layerstack::CannotApply;
    use layerstack::prim_index::ArcKind;

    use crate::usd_geom::{Xform, XformEdit};
    use crate::usd_lux::ShapingApi;
    use crate::{ApplySchemaError, PrimEdit};

    let (mut store, live) = stage(|store, layer| {
        let prototype = store.path("/Prototype");
        let child = store.path("/Prototype/Child");
        let instance = store.path("/Instance");
        layer.define_prim(prototype, PrimSpec::def(), store.paths());
        layer.define_prim(
            child,
            PrimSpec::def().with_type_name(store.tokens().intern("Xform")),
            store.paths(),
        );
        let spec = PrimSpec::def()
            .with_instanceable(true)
            .with_reference(Reference::new(ROOT, prototype));
        layer.define_prim(instance, spec, store.paths());
    });
    let instance = store.path("/Instance");
    let proxy = store.path("/Instance/Child");
    let missing = store.path("/Instance/New");
    let prototype = store.path("/__Prototype_1/Child");
    let nowhere = store.path("/Nowhere");
    let beneath = CannotEdit::BeneathInstance { instance };

    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    for (path, refusal) in [
        (proxy, beneath),
        (missing, beneath),
        (prototype, CannotEdit::InPrototype),
    ] {
        assert_eq!(edit.can_edit(path), Err(refusal));
        assert_eq!(PrimEdit::new(&edit, path), Err(refusal));
        assert_eq!(XformEdit::new(&edit, path), Err(refusal));
        assert_eq!(
            ShapingApi::apply(&mut edit, path).err(),
            Some(ApplySchemaError::CannotEdit(refusal))
        );
        assert_eq!(
            edit.apply_api(path, "NoSuchAPI", None),
            Err(ApplySchemaError::CannotEdit(refusal)),
            "checked before the schema"
        );
    }
    assert!(edit.transaction().is_empty(), "a refusal authors nothing");
    assert_eq!(
        edit.apply_api(nowhere, "ShapingAPI", None),
        Err(ApplySchemaError::CannotApply(CannotApply::NoSuchPrim))
    );
    assert_eq!(edit.can_edit(instance), Ok(()));
    PrimEdit::new(&edit, instance)
        .expect("the instance itself may be edited")
        .expect("a prim");
    ShapingApi::apply(&mut edit, instance).expect("the instance itself may be edited");
    assert!(!edit.transaction().is_empty());
    drop(edit);

    // Through the reference's node, the proxy maps to `/Prototype/Child`.
    let graph = live
        .stage()
        .prim(instance, &store)
        .expect("the instance")
        .composition_graph();
    let node = graph
        .depth_first()
        .into_iter()
        .find(|id| {
            graph
                .node(*id)
                .is_some_and(|node| node.arc_kind() == ArcKind::References)
        })
        .expect("the reference node");
    let target =
        EditTarget::for_node(live.stage(), &store, instance, node).expect("an edit target");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target).unwrap();
    assert_eq!(edit.can_edit(proxy), Ok(()));
    XformEdit::new(&edit, proxy)
        .expect("a target that maps the proxy elsewhere may edit it")
        .expect("an Xform")
        .set_visibility(&mut edit, crate::usd_geom::ImageableVisibility::Invisible);
    Xform::define(&mut edit, missing).expect("a new prim through the reference");
    assert!(!edit.transaction().is_empty());
}

#[test]
fn appended_generic_edits_keep_their_place_in_one_transaction() {
    let (mut store, mut live) = stage(|_, _| {});
    let rock = store.path("/Rock");
    let lamp = store.path("/Lamp");
    let mut generic = layerstack::Transaction::new();
    generic.create_prim(
        EditTarget::for_layer(ROOT).prim(lamp),
        Specifier::Over,
        None,
    );
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    edit.define_prim(rock, "Xform").expect("definable");
    let defined = edit.transaction().len();
    edit.append(generic);
    assert_eq!(edit.transaction().len(), defined + 1, "after the define");
    // The handles still see what this edit defined, not what it appended.
    assert!(edit.is_a(rock, "Xform"));
    assert!(
        edit.prim_path("/Lamp")
            .is_some_and(|lamp| !edit.is_a(lamp, "Xform"))
    );
    let transaction = edit.finish();
    live.apply(&mut store, &transaction).expect("applies");
    assert_eq!(
        spec(&mut store, "/Rock"),
        Some((Some(Specifier::Def), Some("Xform".into())))
    );
    assert_eq!(
        spec(&mut store, "/Lamp"),
        Some((Some(Specifier::Over), None))
    );
}

#[cfg(feature = "usd-shade")]
#[test]
fn material_surface_output_uses_its_render_context() {
    use crate::{shading::PortError, usd_shade::Material};

    let (mut store, mut live) = stage(|_, _| {});
    let path = store.path("/Paint");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    let material = Material::define(&mut edit, path).unwrap();
    for (context, name) in [
        ("", "outputs:surface"),
        ("mtlx", "outputs:mtlx:surface"),
        ("vendor:preview", "outputs:vendor:preview:surface"),
    ] {
        let output = material.create_surface_output(&mut edit, context).unwrap();
        assert_eq!(output.name(), name);
        assert_eq!(
            edit.attribute_type(path, name).unwrap().type_name(),
            "token"
        );
    }
    material
        .create_output(
            &mut edit,
            "other:surface",
            layerstack::PropertyType::parse("float").unwrap(),
        )
        .unwrap();
    assert!(matches!(
        material.create_surface_output(&mut edit, "other"),
        Err(PortError::TypeMismatch { .. })
    ));
    let tx = edit.finish();
    live.apply(&mut store, &tx).unwrap();
}

/// A property spec a host creates through `declare_property` is one the
/// handles see: a connection to it finds it rather than creating it again,
/// and declaring one a handle created collects nothing.
#[cfg(feature = "usd-shade")]
#[test]
fn declared_properties_are_seen_by_the_handles() {
    use crate::shading::{ConnectionModification, ConnectionSource};
    use layerstack::{
        PropertyDeclaration, PropertyKind, PropertyPath, PropertyType, Value, Variability,
    };

    let (mut store, mut live) = stage(|_, _| {});
    let texture = store.path("/Texture");
    let surface = store.path("/Surface");
    let rgb = PropertyPath::new(texture, store.tokens().intern("outputs:rgb"));
    let color = PropertyPath::new(surface, store.tokens().intern("inputs:diffuseColor"));
    let color3f = PropertyType::parse("color3f").expect("registered");
    let attribute = |type_name: &str| PropertyDeclaration {
        kind: PropertyKind::Attribute,
        type_name: Some(PropertyType::parse(type_name).expect("registered")),
        variability: Variability::Varying,
        custom: false,
    };
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    edit.define_prim(texture, "Shader").expect("definable");
    let shader = edit.define_prim(surface, "Shader").expect("definable");
    assert!(edit.declare_property(rgb, &attribute("color3f")));
    assert!(
        !edit.declare_property(rgb, &attribute("float")),
        "already created in this edit"
    );
    assert_eq!(
        edit.property_kind(texture, "outputs:rgb"),
        Some(PropertyKind::Attribute)
    );
    let input = shader
        .create_input(&mut edit, "diffuseColor", color3f.clone())
        .expect("a new input");
    input
        .connect_to_source(
            &mut edit,
            ConnectionSource::new(texture, "outputs:rgb"),
            ConnectionModification::Replace,
        )
        .expect("connects to the declared output");
    assert!(
        !edit.declare_property(color, &attribute("color3f")),
        "the handle created it"
    );
    let untyped = PropertyDeclaration {
        type_name: None,
        ..attribute("float")
    };
    let other = PropertyPath::new(texture, edit.tokens().intern("outputs:a"));
    assert!(
        !edit.declare_property(other, &untyped),
        "an attribute needs a type"
    );
    let transaction = edit.finish();
    live.apply(&mut store, &transaction)
        .expect("each spec is created once");
    let spec = store
        .layer(ROOT)
        .and_then(|layer| layer.prim(texture))
        .and_then(|prim| prim.property(rgb.property()))
        .expect("the declared output");
    assert_eq!(spec.type_name, Some(color3f));
    assert_eq!(spec.default, None::<Value>);
}

/// `CreateClassPrim` makes classes only in the local layer stack, or
/// through an arc's target: a layer outside the stack that maps every path
/// to itself is refused, before anything else is checked.
#[test]
fn classes_are_created_in_the_local_layer_stack() {
    use super::ClassPrimError;

    let (mut store, live) = stage(|_, _| {});
    let outside = LayerId(2);
    store.insert_layer(Layer::new(outside));
    let base = store.path("/Base");
    let root = store.path("/");
    let mut edit =
        SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(outside)).unwrap();
    assert_eq!(
        edit.create_class_prim(base).map(|_| ()),
        Err(ClassPrimError::NotLocal)
    );
    assert!(edit.transaction().is_empty(), "nothing is authored");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(ROOT)).unwrap();
    assert_eq!(
        edit.create_class_prim(root).map(|_| ()),
        Err(ClassPrimError::DefinedNotClass),
        "the pseudo-root is defined"
    );
    edit.create_class_prim(base).expect("a new class");
    assert_eq!(
        edit.override_prim(base).map(|_| ()),
        Ok(()),
        "the class is there"
    );
    assert_eq!(edit.transaction().len(), 2, "`def`, then `class`");
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use crate::sorted::SortedSet;
use crate::{
    ArcKind, InMemoryStore, Layer, LayerId, ListOp, LiveStage, PrimSpec, PropertyPath,
    PropertySpec, PropertyType, Reference, ReferenceTarget, SpecPath, Stage, StageOptions,
    SublayerEntry, TargetPath, Value,
};
use alloc::{string::ToString, sync::Arc, vec, vec::Vec};

const ROOT: LayerId = LayerId(1);
const ASSET: LayerId = LayerId(2);
fn attribute(value: f64) -> PropertySpec {
    PropertySpec::typed_attribute(PropertyType::parse("double").unwrap())
        .with_default(Value::Double(value))
}
fn base() -> InMemoryStore {
    let mut store = InMemoryStore::default();
    let a = store.path("/A");
    let child = store.path("/A/Child");
    let b = store.path("/B");
    let watch = store.path("/Watch");
    let name = store.tokens.intern("Child");
    let out = store.tokens.intern("outputs:value");
    let mut layer = Layer::new(ROOT);
    layer.default_prim = Some(store.tokens.intern("A"));
    layer.insert_prim(
        a,
        PrimSpec::def()
            .with_children(vec![name])
            .with_property(out, attribute(4.0)),
    );
    layer.insert_prim(child, PrimSpec::def());
    layer.insert_prim(b, PrimSpec::def());
    layer.insert_prim(watch, PrimSpec::def());
    store.insert_layer(layer);
    store
}
fn prim_move(
    stage: &Stage,
    store: &mut InMemoryStore,
    from: &str,
    to: &str,
) -> Result<NamespaceEdit, NamespaceError> {
    let from = TargetPath::Prim(store.path(from));
    let to = TargetPath::Prim(store.path(to));
    NamespaceEdit::prepare(stage, store, &EditTarget::for_layer(ROOT), from, to)
}
fn property_move(
    stage: &Stage,
    store: &mut InMemoryStore,
    from: &str,
    to: &str,
) -> Result<NamespaceEdit, NamespaceError> {
    let from = TargetPath::Property(store.property_path(from));
    let to = TargetPath::Property(store.property_path(to));
    NamespaceEdit::prepare(stage, store, &EditTarget::for_layer(ROOT), from, to)
}
fn reads(store: &InMemoryStore, layer: LayerId, property: PropertyPath) -> Vec<TargetPath> {
    store.layers[&layer]
        .property(property)
        .unwrap()
        .targets
        .as_ref()
        .unwrap()
        .apply_to(&[])
}

#[test]
fn namespace_plans_keep_the_layer_target_binding() {
    let mut store = base();
    let mut foreign_store = base();
    let live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let foreign = LiveStage::compose(&mut foreign_store, ROOT, StageOptions::default());
    let target = |view: crate::StageView<'_>| {
        view.edit_target_for_layer(&view.root_layer().unwrap())
            .unwrap()
    };
    let a = TargetPath::Prim(store.path("/A"));
    let renamed = TargetPath::Prim(store.path("/Renamed"));
    assert_eq!(
        NamespaceEdit::prepare(
            live.stage(),
            &mut store,
            &target(foreign.view(&foreign_store)),
            a,
            renamed
        ),
        Err(NamespaceError::EditTarget(EditError::ForeignEditTarget {
            layer: ROOT
        }))
    );

    let local = target(live.view(&store));
    let plan = NamespaceEdit::prepare(live.stage(), &mut store, &local, a, renamed).unwrap();
    assert_eq!(
        plan.transaction().apply(&mut foreign_store),
        Err(EditError::ForeignEditTarget { layer: ROOT })
    );
    let mut live = live;
    live.apply(&mut store, plan.transaction()).unwrap();
    assert!(live.stage().has_prim(renamed.prim_path()));
}

#[test]
fn move_subtree_repairs_dependent_targets_expressions_and_arcs_then_undoes() {
    let mut store = base();
    let a = store.path("/A");
    let child = store.path("/A/Child");
    let a_output = store.property_path("/A.outputs:value");
    let watch = store.path("/Watch");
    let rel = store.tokens.intern("look");
    let conn = store.tokens.intern("inputs:value");
    let expr = store.tokens.intern("expression");
    let relative = store.tokens.intern("relative");
    let expression_type = PropertyType::parse("pathExpression").unwrap();
    let layer = store.layers.get_mut(&ROOT).unwrap();
    let watcher = layer.prims.get_mut(&watch).unwrap();
    watcher.properties.push(crate::PropertyEntry {
        name: rel,
        spec: PropertySpec::relationship()
            .with_targets(ListOp::explicit(vec![
                TargetPath::Prim(a),
                TargetPath::Prim(child),
            ]))
            .into(),
    });
    watcher.properties.push(crate::PropertyEntry {
        name: conn,
        spec: attribute(0.0)
            .with_targets(ListOp::explicit(vec![TargetPath::Property(a_output)]))
            .into(),
    });
    watcher.properties.push(crate::PropertyEntry {
        name: expr,
        spec: PropertySpec::typed_attribute(expression_type.clone())
            .with_default(Value::PathExpression(Arc::from("/A// /AX//")))
            .into(),
    });
    layer
        .prims
        .get_mut(&a)
        .unwrap()
        .properties
        .push(crate::PropertyEntry {
            name: relative,
            spec: PropertySpec::typed_attribute(expression_type)
                .with_default(Value::PathExpression(Arc::from("Child//")))
                .into(),
        });
    let reference = store.path("/Reference");
    let inherit = store.path("/Inherit");
    let specialize = store.path("/Specialize");
    let payload = store.path("/Payload");
    let layer = store.layers.get_mut(&ROOT).unwrap();
    layer.insert_prim(
        reference,
        PrimSpec::def().with_reference(Reference::new(ROOT, a)),
    );
    layer.insert_prim(inherit, PrimSpec::def().with_inherit(a));
    layer.insert_prim(specialize, PrimSpec::def().with_specialize(a));
    let mut payload_spec = PrimSpec::def();
    payload_spec.payloads = ListOp::explicit(vec![Reference::new(ROOT, a)]).into();
    layer.insert_prim(payload, payload_spec);
    let before = layer.clone();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(live.stage(), &mut store, "/A", "/B/New").unwrap();
    assert_eq!(
        store.layers[&ROOT], before,
        "preview cannot mutate authored content"
    );
    assert_eq!(edit.layers_to_edit(), [ROOT]);
    let applied = live.apply(&mut store, edit.transaction()).unwrap();
    let new = store.path("/B/New");
    let new_child = store.path("/B/New/Child");
    assert!(live.stage().has_prim(new_child));
    assert!(!live.stage().has_prim(a));
    assert!(applied.changes.created.contains(&new));
    assert!(applied.changes.removed.contains(&child));
    assert_eq!(
        reads(&store, ROOT, PropertyPath::new(watch, rel)),
        vec![TargetPath::Prim(new), TargetPath::Prim(new_child)]
    );
    let newout = store.property_path("/B/New.outputs:value");
    assert_eq!(
        reads(&store, ROOT, PropertyPath::new(watch, conn)),
        vec![TargetPath::Property(newout)]
    );
    assert_eq!(
        store
            .tokens
            .resolve(store.layers[&ROOT].default_prim.unwrap()),
        "/B/New"
    );
    assert_eq!(
        live.stage()
            .resolve_field_path(PropertyPath::new(watch, expr))
            .unwrap()
            .value,
        Value::PathExpression(Arc::from("/B/New// /AX//"))
    );
    assert_eq!(
        store.layers[&ROOT]
            .property(PropertyPath::new(new, relative))
            .unwrap()
            .default,
        Some(Value::PathExpression(Arc::from("/B/New/Child//")))
    );
    let layer = &store.layers[&ROOT];
    assert_eq!(
        layer.prims[&reference].references.apply_to(&[])[0].target,
        ReferenceTarget::Prim(new)
    );
    assert_eq!(
        layer.prims[&payload].payloads.explicit.as_ref().unwrap()[0].target,
        ReferenceTarget::Prim(new)
    );
    assert_eq!(layer.prims[&inherit].inherits().apply_to(&[]), &[new]);
    assert_eq!(layer.prims[&specialize].specializes().apply_to(&[]), &[new]);
    assert!(live.stage().has_prim(store.path("/Reference/Child")));
    live.apply(&mut store, &applied.inverse).unwrap();
    assert_eq!(store.layers[&ROOT], before);
}

#[test]
fn property_move_repairs_every_list_bucket_and_preserves_authored_property_order() {
    let mut store = base();
    let source = store.property_path("/A.outputs:value");
    let dest = store.property_path("/B.inputs:renamed");
    let watch = store.path("/Watch");
    let rel = store.tokens.intern("look");
    let op = ListOp::prepended(vec![TargetPath::Property(source)])
        .with_appended(vec![TargetPath::Property(source)])
        .with_deleted(vec![TargetPath::Property(source)])
        .with_added(vec![TargetPath::Property(source)])
        .with_reordered(vec![TargetPath::Property(source)]);
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&watch)
        .unwrap()
        .properties
        .push(crate::PropertyEntry {
            name: rel,
            spec: PropertySpec::relationship().with_targets(op).into(),
        });
    let a = source.prim_path();
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&a)
        .unwrap()
        .rare_mut()
        .property_order = Some(vec![source.property()]);
    let before = store.layers[&ROOT].clone();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = property_move(
        live.stage(),
        &mut store,
        "/A.outputs:value",
        "/B.inputs:renamed",
    )
    .unwrap();
    let applied = live.apply(&mut store, edit.transaction()).unwrap();
    assert!(!live.stage().has_property_path(source));
    assert!(live.stage().has_property_path(dest));
    assert_eq!(
        store.layers[&ROOT].prims[&a].property_order(),
        Some(&[source.property()][..])
    );
    let op = store.layers[&ROOT]
        .property(PropertyPath::new(watch, rel))
        .unwrap()
        .targets
        .as_ref()
        .unwrap();
    for bucket in [&op.prepend, &op.append, &op.delete, &op.add, &op.reorder] {
        assert_eq!(bucket, &[TargetPath::Property(dest)]);
    }
    live.apply(&mut store, &applied.inverse).unwrap();
    assert_eq!(store.layers[&ROOT], before);
}

#[test]
fn property_reparent_anchors_relative_expression_at_its_previous_owner() {
    let mut store = base();
    let source = store.property_path("/A.expression");
    let property = PropertySpec::typed_attribute(PropertyType::parse("pathExpression").unwrap())
        .with_default(Value::PathExpression(Arc::from("Child//")));
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&source.prim_path())
        .unwrap()
        .properties
        .push(crate::PropertyEntry {
            name: source.property(),
            spec: property.into(),
        });
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = property_move(live.stage(), &mut store, "/A.expression", "/B.expression").unwrap();
    live.apply(&mut store, edit.transaction()).unwrap();
    let moved = store.property_path("/B.expression");
    assert_eq!(
        store.layers[&ROOT].property(moved).unwrap().default,
        Some(Value::PathExpression(Arc::from("/A/Child//")))
    );
}

#[test]
fn mapped_source_layer_move_repairs_primary_stage_dependents() {
    let mut store = InMemoryStore::default();
    let asset = store.path("/Asset");
    let child = store.path("/Asset/Child");
    let mount = store.path("/Mount");
    let watch = store.path("/Watch");
    let child_name = store.tokens.intern("Child");
    let rel = store.tokens.intern("look");
    let source = store.path("/Mount/Child");
    let dest = store.path("/Mount/Renamed");
    let mut layer = Layer::new(ASSET);
    layer.insert_prim(asset, PrimSpec::def().with_children(vec![child_name]));
    layer.insert_prim(child, PrimSpec::def());
    store.insert_layer(layer);
    let mut layer = Layer::new(ROOT);
    layer.insert_prim(
        mount,
        PrimSpec::def().with_reference(Reference::with_asset(ASSET, asset, "asset.usda")),
    );
    layer.insert_prim(
        watch,
        PrimSpec::def().with_property(
            rel,
            PropertySpec::relationship()
                .with_targets(ListOp::explicit(vec![TargetPath::Prim(source)])),
        ),
    );
    store.insert_layer(layer);
    let before_root = store.layers[&ROOT].clone();
    let before_asset = store.layers[&ASSET].clone();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let graph = live.stage().explain_prim_graph(mount).unwrap();
    let node = graph
        .nodes()
        .find(|(_, n)| n.arc_kind() == ArcKind::References)
        .unwrap()
        .0;
    let target = EditTarget::for_node(live.stage(), &store, mount, node).unwrap();
    let edit = NamespaceEdit::prepare(
        live.stage(),
        &mut store,
        &target,
        TargetPath::Prim(source),
        TargetPath::Prim(dest),
    )
    .unwrap();
    assert_eq!(edit.layers_to_edit(), [ROOT, ASSET]);
    let applied = live.apply(&mut store, edit.transaction()).unwrap();
    let spec_dest = store.path("/Asset/Renamed");
    assert!(store.layers[&ASSET].prims.contains_key(&spec_dest));
    assert!(live.stage().has_prim(dest));
    assert_eq!(
        reads(&store, ROOT, PropertyPath::new(watch, rel)),
        vec![TargetPath::Prim(dest)]
    );
    live.apply(&mut store, &applied.inverse).unwrap();
    assert_eq!(store.layers[&ROOT], before_root);
    assert_eq!(store.layers[&ASSET], before_asset);
    let outside = store.path("/Outside");
    assert_eq!(
        NamespaceEdit::prepare(
            live.stage(),
            &mut store,
            &target,
            TargetPath::Prim(source),
            TargetPath::Prim(outside)
        ),
        Err(NamespaceError::Unmappable)
    );
}

#[test]
fn collisions_cycles_missing_parents_and_split_opinions_change_nothing() {
    let mut store = base();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let before = store.layers[&ROOT].clone();
    assert_eq!(
        prim_move(live.stage(), &mut store, "/A", "/B"),
        Err(NamespaceError::Collision)
    );
    assert_eq!(
        prim_move(live.stage(), &mut store, "/A", "/A/Child/New"),
        Err(NamespaceError::Cycle)
    );
    assert_eq!(
        prim_move(live.stage(), &mut store, "/A", "/Missing/New"),
        Err(NamespaceError::MissingParent)
    );
    assert_eq!(store.layers[&ROOT], before);
    let a = store.path("/A");
    let mut weak = Layer::new(ASSET);
    weak.insert_prim(a, PrimSpec::over());
    store.insert_layer(weak);
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .sublayers
        .push(SublayerEntry::new(ASSET));
    live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(live.stage(), &mut store, "/A", "/Renamed").unwrap();
    assert_eq!(edit.layers_to_edit(), &[ROOT, ASSET]);
    let before_weak = store.layers[&ASSET].clone();
    let inverse = live.apply(&mut store, edit.transaction()).unwrap().inverse;
    let renamed = store.path("/Renamed");
    assert!(store.layers[&ASSET].prims.contains_key(&renamed));
    assert!(!store.layers[&ASSET].prims.contains_key(&a));
    live.apply(&mut store, &inverse).unwrap();
    assert_eq!(store.layers[&ASSET], before_weak);
}

#[test]
fn stale_preview_and_conflicting_undo_are_atomic() {
    let mut store = base();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(live.stage(), &mut store, "/A", "/Renamed").unwrap();
    store.layer_mut(ROOT).unwrap().touch();
    let before = store.layers[&ROOT].clone();
    assert!(matches!(
        live.apply(&mut store, edit.transaction()),
        Err(EditError::StaleGeneration { .. })
    ));
    assert_eq!(store.layers[&ROOT], before);
    let edit = prim_move(live.stage(), &mut store, "/A", "/Renamed").unwrap();
    let applied = live.apply(&mut store, edit.transaction()).unwrap();
    let property = store.property_path("/Renamed.outputs:value");
    let mut other = Transaction::new();
    other.set_default(
        EditTarget::for_layer(ROOT).property(property),
        Value::Double(99.0),
    );
    live.apply(&mut store, &other).unwrap();
    let before = store.layers[&ROOT].clone();
    let generation = store.layers[&ROOT].generation();
    assert!(matches!(
        live.apply(&mut store, &applied.inverse),
        Err(EditError::StaleValue { .. })
    ));
    assert_eq!(store.layers[&ROOT], before);
    assert_eq!(store.layers[&ROOT].generation(), generation);
}

#[test]
fn namespace_steps_roll_back_with_later_failed_transaction_operations() {
    let mut store = base();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let before = store.layers[&ROOT].clone();
    let generation = before.generation();
    let mut transaction = prim_move(live.stage(), &mut store, "/A", "/Renamed")
        .unwrap()
        .into_transaction();
    let nonexistent = store.property_path("/No.attribute");
    transaction.set_default(
        EditTarget::for_layer(ROOT).property(nonexistent),
        Value::Double(1.0),
    );
    assert!(live.apply(&mut store, &transaction).is_err());
    assert_eq!(store.layers[&ROOT], before);
    assert_eq!(store.layers[&ROOT].generation(), generation);
}

#[test]
fn edits_beneath_instances_are_rejected() {
    let mut store = base();
    let a = store.path("/A");
    let instance = store.path("/Instance");
    store.layers.get_mut(&ROOT).unwrap().insert_prim(
        instance,
        PrimSpec::def()
            .with_reference(Reference::new(ROOT, a))
            .with_instanceable(true),
    );
    let live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    assert!(live.stage().is_instance(instance));
    assert_eq!(
        prim_move(live.stage(), &mut store, "/Instance/Child", "/Instance/New"),
        Err(NamespaceError::InstanceProxy)
    );
    assert_eq!(
        property_move(
            live.stage(),
            &mut store,
            "/Instance.outputs:value",
            "/Instance.outputs:new"
        ),
        Err(NamespaceError::NoSuchObject)
    );
    let local = store.tokens.intern("local");
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&instance)
        .unwrap()
        .properties
        .push(crate::PropertyEntry {
            name: local,
            spec: attribute(1.0).into(),
        });
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = property_move(
        live.stage(),
        &mut store,
        "/Instance.local",
        "/Instance.renamed",
    )
    .unwrap();
    live.apply(&mut store, edit.transaction()).unwrap();
    assert!(
        live.stage()
            .has_property_path(store.property_path("/Instance.renamed")),
        "instance roots permit local property edits"
    );
}

#[test]
fn dependent_descendant_namespace_in_primary_stage_is_coordinated() {
    let mut store = base();
    let a = store.path("/A");
    let alias = store.path("/Alias");
    store.layers.get_mut(&ROOT).unwrap().insert_prim(
        alias,
        PrimSpec::def().with_reference(Reference::new(ROOT, a)),
    );
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(&stage, &mut store, "/A/Child", "/A/New").unwrap();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    live.apply(&mut store, edit.transaction()).unwrap();
    let old_alias = store.path("/Alias/Child");
    let new_alias = store.path("/Alias/New");
    assert!(!live.stage().has_prim(old_alias));
    assert!(live.stage().has_prim(new_alias));
}

#[test]
fn inactive_roots_and_their_dormant_namespace_are_rejected() {
    let mut store = base();
    let source = store.path("/A");
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&source)
        .unwrap()
        .active = Some(false);
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert!(stage.has_prim(source), "inactive roots remain inspectable");
    assert!(!stage.is_active(source), "the source remains inactive");
    let error = prim_move(&stage, &mut store, "/A", "/Renamed").unwrap_err();
    assert!(
        matches!(error, NamespaceError::UnsupportedComposition(_)),
        "a retained inactive root requires dormant namespace coordination"
    );
}

#[test]
fn active_parent_cannot_move_uncoordinated_inactive_children() {
    let mut store = base();
    let child = store.path("/A/Child");
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&child)
        .unwrap()
        .active = Some(false);
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert!(matches!(
        prim_move(&stage, &mut store, "/A", "/Renamed"),
        Err(NamespaceError::UnsupportedComposition(_))
    ));
}

#[test]
fn dormant_weak_specs_move_with_their_host() {
    // A variant no prim selects composes nothing, and its specs move with
    // the prim hosting the variant set, as `SdfLayer::Apply` moves a prim
    // spec with its variants.
    let mut store = base();
    let child = store.path("/A/Child");
    let host = store.path("/A");
    let mut weak = Layer::new(ASSET);
    let mut dormant = PrimSpec::over();
    dormant
        .rare_mut()
        .outer_variant_sites
        .push(crate::spec_path::VariantSelectionSite {
            host_path: host,
            set: store.tokens.intern("unselected"),
            variant: store.tokens.intern("dormant"),
        });
    weak.insert_prim(child, dormant);
    store.insert_layer(weak);
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .sublayers
        .push(SublayerEntry::new(ASSET));
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(&stage, &mut store, "/A", "/Renamed").unwrap();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    live.apply(&mut store, edit.transaction()).unwrap();
    let renamed = store.path("/Renamed");
    let moved = store.path("/Renamed/Child");
    let weak = store.layer(ASSET).unwrap();
    assert!(
        weak.prim_specs(child).next().is_none(),
        "nothing stays behind"
    );
    let spec = weak
        .prim_specs(moved)
        .next()
        .expect("the dormant spec moved");
    assert_eq!(spec.outer_variant_sites()[0].host_path, renamed);
}

#[test]
fn root_stack_referenced_child_uses_relocates_and_coordinated_dependent_overrides() {
    const DEP: LayerId = LayerId(3);
    const DIRECT: LayerId = LayerId(4);
    let mut store = InMemoryStore::default();
    let asset = store.path("/Asset");
    let asset_child = store.path("/Asset/Child");
    let model = store.path("/Model");
    let child = store.path("/Model/Child");
    let renamed = store.path("/Model/Renamed");
    let used = store.path("/Use");
    let used_child = store.path("/Use/Child");
    let used_renamed = store.path("/Use/Renamed");
    let direct = store.path("/Direct");
    let watch = store.path("/Watch");
    let size = store.tokens.intern("size");
    let rel = store.tokens.intern("look");
    let conn = store.tokens.intern("inputs:value");
    let expression = store.tokens.intern("expression");
    let mut source = Layer::new(ASSET);
    source.insert_prim(asset, PrimSpec::def());
    source.insert_prim(
        asset_child,
        PrimSpec::def().with_property(size, attribute(1.0)),
    );
    store.insert_layer(source);
    let mut layer = Layer::new(ROOT);
    layer.insert_prim(
        model,
        PrimSpec::def().with_reference(Reference::with_asset(ASSET, asset, "asset.usda")),
    );
    layer.insert_prim(child, PrimSpec::over().with_property(size, attribute(2.0)));
    store.insert_layer(layer);
    let mut dependent = Layer::new(DEP);
    dependent.insert_prim(
        used,
        PrimSpec::def().with_reference(Reference::with_asset(ROOT, model, "root.usda")),
    );
    dependent.insert_prim(
        used_child,
        PrimSpec::over().with_property(size, attribute(3.0)),
    );
    dependent.insert_prim(
        watch,
        PrimSpec::def()
            .with_property(
                rel,
                PropertySpec::relationship()
                    .with_targets(ListOp::explicit(vec![TargetPath::Prim(used_child)])),
            )
            .with_property(
                conn,
                attribute(0.0).with_targets(ListOp::explicit(vec![TargetPath::Property(
                    PropertyPath::new(used_child, size),
                )])),
            )
            .with_property(
                expression,
                PropertySpec::typed_attribute(PropertyType::parse("pathExpression").unwrap())
                    .with_default(Value::PathExpression(Arc::from("/Use/Child//"))),
            ),
    );
    store.insert_layer(dependent);
    let mut direct_layer = Layer::new(DIRECT);
    direct_layer.insert_prim(
        direct,
        PrimSpec::def().with_reference(Reference::with_asset(ROOT, child, "root.usda")),
    );
    store.insert_layer(direct_layer);
    let before: Vec<_> = [ROOT, ASSET, DEP, DIRECT]
        .into_iter()
        .map(|id| (id, store.layers[&id].clone()))
        .collect();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let mut dep = LiveStage::compose(&mut store, DEP, StageOptions::default());
    let mut direct_stage = LiveStage::compose(&mut store, DIRECT, StageOptions::default());
    let edit = NamespaceEdit::prepare_with_dependents(
        live.stage(),
        &[dep.stage(), direct_stage.stage()],
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(child),
        TargetPath::Prim(renamed),
    )
    .unwrap();
    assert_eq!(edit.layers_to_edit(), &[ROOT, DEP, DIRECT]);
    for (id, layer) in &before {
        assert_eq!(&store.layers[id], layer, "preview changed a layer");
    }
    let inverse = live.apply(&mut store, edit.transaction()).unwrap().inverse;
    dep.synchronize(&mut store);
    direct_stage.synchronize(&mut store);
    assert_eq!(
        store.layers[&ROOT].relocates(),
        vec![crate::Relocate {
            source: child,
            target: Some(renamed)
        }]
    );
    assert!(!live.stage().has_prim(child));
    assert!(live.stage().has_prim(renamed));
    assert!(!dep.stage().has_prim(used_child));
    assert!(dep.stage().has_prim(used_renamed));
    assert_eq!(
        store.layers[&DEP]
            .property(PropertyPath::new(used_renamed, size))
            .unwrap()
            .default,
        Some(Value::Double(3.0))
    );
    assert_eq!(
        reads(&store, DEP, PropertyPath::new(watch, rel)),
        vec![TargetPath::Prim(used_renamed)]
    );
    assert_eq!(
        reads(&store, DEP, PropertyPath::new(watch, conn)),
        vec![TargetPath::Property(PropertyPath::new(used_renamed, size))]
    );
    assert_eq!(
        store.layers[&DEP]
            .property(PropertyPath::new(watch, expression))
            .unwrap()
            .default,
        Some(Value::PathExpression(Arc::from("/Use/Renamed//")))
    );
    assert_eq!(
        store.layers[&DIRECT].prims[&direct]
            .references
            .items()
            .next()
            .unwrap()
            .target,
        ReferenceTarget::Prim(renamed)
    );
    assert!(direct_stage.stage().has_prim(direct));
    assert_eq!(
        store.layers[&ASSET],
        before.iter().find(|(id, _)| *id == ASSET).unwrap().1
    );
    let rename_again = store.path("/Model/Again");
    let second = NamespaceEdit::prepare_with_dependents(
        live.stage(),
        &[dep.stage(), direct_stage.stage()],
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(renamed),
        TargetPath::Prim(rename_again),
    )
    .unwrap();
    let second_inverse = live
        .apply(&mut store, second.transaction())
        .unwrap()
        .inverse;
    assert_eq!(
        store.layers[&ROOT].relocates(),
        vec![crate::Relocate {
            source: child,
            target: Some(rename_again)
        }]
    );
    live.apply(&mut store, &second_inverse).unwrap();
    dep.synchronize(&mut store);
    direct_stage.synchronize(&mut store);
    let restore_source = NamespaceEdit::prepare_with_dependents(
        live.stage(),
        &[dep.stage(), direct_stage.stage()],
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(renamed),
        TargetPath::Prim(child),
    )
    .unwrap();
    let restore_inverse = live
        .apply(&mut store, restore_source.transaction())
        .unwrap()
        .inverse;
    assert!(store.layers[&ROOT].relocates().is_empty());
    assert!(live.stage().has_prim(child));
    live.apply(&mut store, &restore_inverse).unwrap();
    live.apply(&mut store, &inverse).unwrap();
    for (id, layer) in before {
        assert_eq!(store.layers[&id], layer, "undo layer {id:?}");
    }
}

#[test]
fn split_opinions_create_destination_ancestors_and_undo_exactly() {
    let mut store = base();
    let a = store.path("/A");
    let child = store.path("/A/Child");
    let b = store.path("/B");
    let moved = store.path("/B/New");
    let mut weak = Layer::new(ASSET);
    weak.insert_prim(a, PrimSpec::over());
    weak.insert_prim(child, PrimSpec::over());
    store.insert_layer(weak);
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .sublayers
        .push(SublayerEntry::new(ASSET));
    let before = store.layers[&ASSET].clone();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(live.stage(), &mut store, "/A", "/B/New").unwrap();
    let inverse = live.apply(&mut store, edit.transaction()).unwrap().inverse;
    assert_eq!(
        store.layers[&ASSET].prims[&b].specifier,
        Some(crate::Specifier::Over)
    );
    assert!(store.layers[&ASSET].prims.contains_key(&moved));
    live.apply(&mut store, &inverse).unwrap();
    assert_eq!(store.layers[&ASSET], before);
}

#[test]
fn dependent_collisions_affinity_and_generation_fail_before_any_mutation() {
    const DEP: LayerId = LayerId(3);
    let mut store = base();
    let a = store.path("/A");
    let alias = store.path("/Alias");
    let collision = store.path("/Alias/New");
    let source = store.path("/A/Child");
    let destination = store.path("/A/New");
    let mut dependent = Layer::new(DEP);
    dependent.insert_prim(
        alias,
        PrimSpec::def().with_reference(Reference::with_asset(ROOT, a, "root.usda")),
    );
    dependent.insert_prim(collision, PrimSpec::def());
    store.insert_layer(dependent);
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let dep = Stage::compose(&mut store, DEP, StageOptions::default());
    let before_root = store.layers[&ROOT].clone();
    let before_dep = store.layers[&DEP].clone();
    assert_eq!(
        NamespaceEdit::prepare_with_dependents(
            live.stage(),
            &[&dep],
            &mut store,
            &EditTarget::for_layer(ROOT),
            TargetPath::Prim(source),
            TargetPath::Prim(destination)
        ),
        Err(NamespaceError::Collision)
    );
    assert_eq!(store.layers[&ROOT], before_root);
    assert_eq!(store.layers[&DEP], before_dep);
    store.layers.get_mut(&DEP).unwrap().prims.remove(&collision);
    store.layer_mut(DEP).unwrap().touch();
    let dep = Stage::compose(&mut store, DEP, StageOptions::default());
    let edit = NamespaceEdit::prepare_with_dependents(
        live.stage(),
        &[&dep],
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(source),
        TargetPath::Prim(destination),
    )
    .unwrap();
    store.layer_mut(DEP).unwrap().touch();
    let before_root = store.layers[&ROOT].clone();
    let before_dep = store.layers[&DEP].clone();
    assert!(matches!(
        live.apply(&mut store, edit.transaction()),
        Err(EditError::StaleGeneration { layer: DEP, .. })
    ));
    assert_eq!(store.layers[&ROOT], before_root);
    assert_eq!(store.layers[&DEP], before_dep);
    let mut other = base();
    let other_stage = Stage::compose(&mut other, ROOT, StageOptions::default());
    assert!(matches!(
        NamespaceEdit::prepare_with_dependents(
            live.stage(),
            &[&other_stage],
            &mut store,
            &EditTarget::for_layer(ROOT),
            TargetPath::Prim(source),
            TargetPath::Prim(destination)
        ),
        Err(NamespaceError::ForeignStore { dependent: Some(0) })
    ));
}

/// Each stage a preparation cannot trust has its own error, naming the
/// stage: stale, masked, muting other layers, or authoring an arc to a
/// layer the store does not hold.
#[test]
fn stage_preconditions_name_the_stage_they_fail() {
    let mut store = base();
    let a = TargetPath::Prim(store.path("/A"));
    let renamed = TargetPath::Prim(store.path("/Renamed"));
    let at_root = EditTarget::for_layer(ROOT);
    let prepare = |stage: &Stage, dependents: &[&Stage], store: &mut InMemoryStore| {
        NamespaceEdit::prepare_with_dependents(stage, dependents, store, &at_root, a, renamed)
    };

    let stale = Stage::compose(&mut store, ROOT, StageOptions::default());
    let late = store.path("/Late");
    store
        .layer_mut(ROOT)
        .unwrap()
        .insert_prim(late, PrimSpec::def());
    let current = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert_eq!(
        prepare(&stale, &[], &mut store).unwrap_err(),
        NamespaceError::StaleStage { dependent: None }
    );
    assert_eq!(
        prepare(&current, &[&stale], &mut store).unwrap_err(),
        NamespaceError::StaleStage { dependent: Some(0) }
    );

    let masked = Stage::compose(
        &mut store,
        ROOT,
        StageOptions {
            mask: Some(crate::PopulationMask {
                include: vec![a.prim_path()],
            }),
            ..StageOptions::default()
        },
    );
    assert_eq!(
        prepare(&current, &[&masked], &mut store).unwrap_err(),
        NamespaceError::IncompleteComposition {
            dependent: Some(0),
            reason: IncompleteReason::PopulationMask,
        }
    );

    let muting = Stage::compose(
        &mut store,
        ROOT,
        StageOptions {
            muted_layers: [ASSET].into_iter().collect(),
            ..StageOptions::default()
        },
    );
    let error = prepare(&current, &[&current, &muting], &mut store).unwrap_err();
    assert_eq!(error, NamespaceError::MismatchedMuting { dependent: 1 });
    assert_eq!(
        error.to_string(),
        "dependent stage 1 does not mute the layers the edited stage mutes"
    );
}

/// An authored path expression the move would repair that does not
/// parse stops the move, with the expression and why.
#[test]
fn invalid_authored_path_expressions_are_reported_with_their_text() {
    let mut store = base();
    let watch = store.path("/Watch");
    let name = store.tokens.intern("expression");
    let expression_type = PropertyType::parse("pathExpression").unwrap();
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&watch)
        .unwrap()
        .properties
        .push(crate::PropertyEntry {
            name,
            spec: PropertySpec::typed_attribute(expression_type)
                .with_default(Value::PathExpression(Arc::from("/A//(")))
                .into(),
        });
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    let error = prim_move(&stage, &mut store, "/A", "/Renamed").unwrap_err();
    assert!(
        matches!(
            &error,
            NamespaceError::InvalidPathExpression { expression, .. } if &**expression == "/A//("
        ),
        "{error:?}"
    );
}

/// A mapped edit target whose layer the stage does not reach is named.
#[test]
fn an_edit_target_off_the_stage_is_named() {
    const ELSEWHERE: LayerId = LayerId(9);
    let mut store = base();
    let a = store.path("/A");
    let mut layer = Layer::new(ELSEWHERE);
    layer.insert_prim(a, PrimSpec::def());
    store.insert_layer(layer);
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    let renamed = store.path("/Renamed");
    assert_eq!(
        NamespaceEdit::prepare(
            &stage,
            &mut store,
            &EditTarget::for_layer(ELSEWHERE),
            TargetPath::Prim(a),
            TargetPath::Prim(renamed)
        ),
        Err(NamespaceError::TargetNotOnStage(ELSEWHERE))
    );
}

#[test]
fn relocated_expression_arcs_keep_root_local_values_and_refresh_source_values() {
    // Native UsdStage keeps local root expressions in their authored namespace;
    // incoming arc expressions include the receiving stack's relocates.
    // AOUSD Core §10.3.2.6.1; PcpMapFunction::MapSourceToTarget.
    let mut store = InMemoryStore::default();
    let asset = store.path("/Asset");
    let child = store.path("/Asset/Child");
    let watch = store.path("/Asset/Watch");
    let model = store.path("/Model");
    let model_child = store.path("/Model/Child");
    let mapped_watch = store.path("/Model/Watch");
    let elsewhere = store.path("/Else");
    let parent = store.path("/Else/Deep");
    let moved = store.path("/Else/Deep/New");
    let local = store.path("/Model/Local");
    let name = store.tokens.intern("expression");
    let expression = |text: &str| {
        PropertySpec::typed_attribute(PropertyType::parse("pathExpression").unwrap())
            .with_default(Value::PathExpression(Arc::from(text)))
    };
    let mut layer = Layer::new(ASSET);
    layer.insert_prim(asset, PrimSpec::def());
    layer.insert_prim(child, PrimSpec::def());
    layer.insert_prim(
        watch,
        PrimSpec::def().with_property(
            name,
            expression("/Asset/Child.size %/Asset/Child:expression"),
        ),
    );
    store.insert_layer(layer);
    let mut layer = Layer::new(ROOT);
    layer.insert_prim(
        model,
        PrimSpec::def().with_reference(Reference::with_asset(ASSET, asset, "asset.usda")),
    );
    layer.insert_prim(elsewhere, PrimSpec::def());
    layer.insert_prim(parent, PrimSpec::def());
    layer.insert_prim(
        local,
        PrimSpec::over().with_property(name, expression("/Model/Child//")),
    );
    layer.relocates_mut().push(crate::Relocate {
        source: model_child,
        target: Some(moved),
    });
    store.insert_layer(layer);
    let before_asset = store.layers[&ASSET].clone();
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let mapped_property = PropertyPath::new(mapped_watch, name);
    assert_eq!(
        live.stage()
            .resolve_field_path(mapped_property)
            .unwrap()
            .value,
        Value::PathExpression(Arc::from("/Else/Deep/New.size %/Else/Deep/New:expression"))
    );
    assert_eq!(
        live.stage()
            .resolve_field_path(PropertyPath::new(local, name))
            .unwrap()
            .value,
        Value::PathExpression(Arc::from("/Model/Child//"))
    );
    assert_eq!(store.layers[&ASSET], before_asset);
    let mut transaction = Transaction::new();
    transaction.set_default(
        EditTarget::for_layer(ASSET).property(PropertyPath::new(watch, name)),
        Value::PathExpression(Arc::from("/Asset/Child//")),
    );
    live.apply(&mut store, &transaction).unwrap();
    assert_eq!(
        live.stage()
            .resolve_field_path(mapped_property)
            .unwrap()
            .value,
        Value::PathExpression(Arc::from("/Else/Deep/New//"))
    );
    let fresh = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert_eq!(
        live.stage().resolve_field_path(mapped_property),
        fresh.resolve_field_path(mapped_property)
    );
    // A muted layer's relocates never re-enter through fresh value mapping.
    const WEAK: LayerId = LayerId(3);
    let relocates = core::mem::take(&mut store.layers.get_mut(&ROOT).unwrap().relocates);
    let mut weak = Layer::new(WEAK);
    weak.relocates = relocates;
    store.insert_layer(weak);
    store
        .layer_mut(ROOT)
        .unwrap()
        .sublayers
        .push(SublayerEntry::new(WEAK));
    store.layer_mut(ROOT).unwrap().touch();
    let options = StageOptions {
        muted_layers: SortedSet::from([WEAK]),
        ..StageOptions::default()
    };
    let mut muted = LiveStage::compose(&mut store, ROOT, options);
    assert_eq!(
        muted
            .stage()
            .resolve_field_path(mapped_property)
            .unwrap()
            .value,
        Value::PathExpression(Arc::from("/Model/Child//"))
    );
    let mut transaction = Transaction::new();
    transaction.set_default(
        EditTarget::for_layer(ASSET).property(PropertyPath::new(watch, name)),
        Value::PathExpression(Arc::from("/Asset/Child.size")),
    );
    muted.apply(&mut store, &transaction).unwrap();
    assert_eq!(
        muted
            .stage()
            .resolve_field_path(mapped_property)
            .unwrap()
            .value,
        Value::PathExpression(Arc::from("/Model/Child.size"))
    );
}

#[test]
fn namespace_relocate_slot_has_atomic_rollback_and_conflicting_undo_guards() {
    let mut store = InMemoryStore::default();
    let asset = store.path("/Asset");
    let child = store.path("/Asset/Child");
    let model = store.path("/Model");
    let from = store.path("/Model/Child");
    let to = store.path("/Model/New");
    let mut layer = Layer::new(ASSET);
    layer.insert_prim(asset, PrimSpec::def());
    layer.insert_prim(child, PrimSpec::def());
    store.insert_layer(layer);
    let mut layer = Layer::new(ROOT);
    layer.insert_prim(
        model,
        PrimSpec::def().with_reference(Reference::with_asset(ASSET, asset, "asset.usda")),
    );
    store.insert_layer(layer);
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = NamespaceEdit::prepare(
        live.stage(),
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(from),
        TargetPath::Prim(to),
    )
    .unwrap();
    assert_eq!(
        edit.relocates_to_author(),
        &[(
            ROOT,
            vec![crate::Relocate {
                source: from,
                target: Some(to)
            }]
        )]
    );
    assert_eq!(
        edit.namespace_moves(),
        &[(ROOT, TargetPath::Prim(from), TargetPath::Prim(to))]
    );
    let before = store.layers[&ROOT].clone();
    let mut failed = edit.clone().into_transaction();
    let nonexistent = store.property_path("/Absent.value");
    failed.set_default(
        EditTarget::for_layer(ROOT).property(nonexistent),
        Value::Double(1.0),
    );
    assert!(live.apply(&mut store, &failed).is_err());
    assert_eq!(store.layers[&ROOT], before);
    let inverse = live.apply(&mut store, edit.transaction()).unwrap().inverse;
    let other = store.path("/Other");
    store.layers.get_mut(&ROOT).unwrap().relocates_mut()[0].target = Some(other);
    store.layer_mut(ROOT).unwrap().touch();
    let conflicting = store.layers[&ROOT].clone();
    assert!(matches!(
        live.apply(&mut store, &inverse),
        Err(EditError::StaleValue { .. })
    ));
    assert_eq!(store.layers[&ROOT], conflicting);
}

#[test]
fn dependent_session_on_same_root_moves_its_override_with_shared_source() {
    const SESSION: LayerId = LayerId(3);
    let mut store = base();
    let from = store.path("/A/Child");
    let to = store.path("/A/New");
    let a = store.path("/A");
    let value = store.tokens.intern("localValue");
    let mut session = Layer::new(SESSION);
    session.insert_prim(a, PrimSpec::over());
    session.insert_prim(from, PrimSpec::over().with_property(value, attribute(42.0)));
    store.insert_layer(session);
    let mut primary = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let mut dependent = LiveStage::compose(
        &mut store,
        ROOT,
        StageOptions {
            session_layer: Some(SESSION),
            ..StageOptions::default()
        },
    );
    let before_session = store.layers[&SESSION].clone();
    let edit = NamespaceEdit::prepare_with_dependents(
        primary.stage(),
        &[dependent.stage()],
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(from),
        TargetPath::Prim(to),
    )
    .unwrap();
    assert_eq!(edit.layers_to_edit(), &[ROOT, SESSION]);
    let inverse = primary
        .apply(&mut store, edit.transaction())
        .unwrap()
        .inverse;
    dependent.synchronize(&mut store);
    assert!(!dependent.stage().has_prim(from));
    assert_eq!(
        dependent
            .stage()
            .resolve_field_path(PropertyPath::new(to, value))
            .unwrap()
            .value,
        Value::Double(42.0)
    );
    primary.apply(&mut store, &inverse).unwrap();
    assert_eq!(store.layers[&SESSION], before_session);
}

/// `/Tier` references `/Asset`, whose `/Asset/Item` the root layer
/// relocates to `/Tier/Moved`.
fn relocated() -> InMemoryStore {
    let mut store = InMemoryStore::default();
    let (asset, item, tier) = (
        store.path("/Asset"),
        store.path("/Asset/Item"),
        store.path("/Tier"),
    );
    let (source, moved) = (store.path("/Tier/Item"), store.path("/Tier/Moved"));
    let item_name = store.tokens.intern("Item");
    let mut layer = Layer::new(ASSET);
    layer.insert_prim(asset, PrimSpec::def().with_children(vec![item_name]));
    layer.insert_prim(item, PrimSpec::def());
    store.insert_layer(layer);
    let mut root = Layer::new(ROOT);
    root.insert_prim(
        tier,
        PrimSpec::def().with_reference(Reference::new(ASSET, asset)),
    );
    root.relocates_mut().push(crate::Relocate {
        source,
        target: Some(moved),
    });
    store.insert_layer(root);
    store
}

#[test]
fn deleting_a_relocated_prim_relocates_its_source_away_then_undoes() {
    let mut store = relocated();
    let (source, moved) = (store.path("/Tier/Item"), store.path("/Tier/Moved"));
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    assert!(live.stage().has_prim(moved));
    let edit = NamespaceEdit::prepare_delete(
        live.stage(),
        &mut store,
        &EditTarget::for_layer(ROOT),
        TargetPath::Prim(moved),
    )
    .unwrap();
    assert_eq!(edit.destination(), None);
    assert_eq!(
        edit.relocates_to_author(),
        &[(
            ROOT,
            vec![crate::Relocate {
                source,
                target: None
            }]
        )]
    );
    let applied = live.apply(&mut store, edit.transaction()).unwrap();
    assert!(!live.stage().has_prim(moved));
    assert!(!live.stage().has_prim(source));
    live.apply(&mut store, &applied.inverse).unwrap();
    assert!(live.stage().has_prim(moved));
}

#[test]
fn deletes_reject_what_they_cannot_remove() {
    let mut store = relocated();
    let (tier, root) = (store.path("/Tier"), store.path("/"));
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    let delete = |store: &mut InMemoryStore, target: &EditTarget, object| {
        NamespaceEdit::prepare_delete(&stage, store, target, object).unwrap_err()
    };
    let at_root = EditTarget::for_layer(ROOT);
    assert_eq!(
        delete(&mut store, &at_root, TargetPath::Prim(root)),
        NamespaceError::InvalidPaths
    );
    let missing = store.path("/Missing");
    assert_eq!(
        delete(&mut store, &at_root, TargetPath::Prim(missing)),
        NamespaceError::NoSuchObject
    );
    // The asset is not in the stage's root layer stack.
    assert_eq!(
        delete(
            &mut store,
            &EditTarget::for_layer(ASSET),
            TargetPath::Prim(tier)
        ),
        NamespaceError::Unmappable
    );
}

#[test]
fn deleting_beneath_an_instance_is_an_instance_proxy_edit() {
    let mut store = relocated();
    let tier = store.path("/Tier");
    store.layers.get_mut(&ROOT).unwrap().clear_relocates();
    store
        .layers
        .get_mut(&ROOT)
        .unwrap()
        .prims
        .get_mut(&tier)
        .unwrap()
        .instanceable = Some(true);
    let item = store.path("/Tier/Item");
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert!(stage.is_instance(tier));
    assert_eq!(
        NamespaceEdit::prepare_delete(
            &stage,
            &mut store,
            &EditTarget::for_layer(ROOT),
            TargetPath::Prim(item)
        )
        .unwrap_err(),
        NamespaceError::InstanceProxy
    );
}

/// A variant's edit target maps a stage path into its branch, across the
/// variant arc, so a delete through it is refused, as `UsdNamespaceEditor`
/// refuses edit targets whose map is not the identity.
#[test]
fn deletes_reject_a_variant_edit_target() {
    let mut store = base();
    let child = store.path("/A/Child");
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    let variant = SpecPath::parse("/A{v=x}", &store.tokens, &store.paths).unwrap();
    let target = EditTarget::for_local_variant(ROOT, &variant);
    assert_eq!(
        NamespaceEdit::prepare_delete(&stage, &mut store, &target, TargetPath::Prim(child))
            .unwrap_err(),
        NamespaceError::Unmappable
    );
}

/// A reparent that needs an over for its new parent in a weaker layer
/// lists the over among its parent's children, as `SdfJustCreatePrimInLayer`
/// does, so the layer's child lists name every prim spec it holds.
#[test]
fn reparenting_lists_the_overs_it_creates_in_their_parents() {
    const WEAK: LayerId = LayerId(3);
    let mut store = base();
    let (root, a, child, b) = (
        store.path("/"),
        store.path("/A"),
        store.path("/A/Child"),
        store.path("/B"),
    );
    let [a_name, b_name, child_name] = ["A", "B", "Child"].map(|n| store.tokens.intern(n));
    let mut weak = Layer::new(WEAK);
    weak.insert_prim(root, PrimSpec::default().with_children(vec![a_name]));
    weak.insert_prim(a, PrimSpec::over().with_children(vec![child_name]));
    weak.insert_prim(child, PrimSpec::over());
    store.insert_layer(weak);
    store
        .layer_mut(ROOT)
        .unwrap()
        .sublayers
        .push(SublayerEntry::new(WEAK));
    let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
    let edit = prim_move(live.stage(), &mut store, "/A/Child", "/B/Child").unwrap();
    let applied = live.apply(&mut store, edit.transaction()).unwrap();
    let weak = &store.layers[&WEAK];
    assert_eq!(weak.prims[&root].authored_children, [a_name, b_name]);
    assert!(weak.prims[&a].authored_children.is_empty());
    assert_eq!(weak.prims[&b].authored_children, [child_name]);
    live.apply(&mut store, &applied.inverse).unwrap();
    assert_eq!(store.layers[&WEAK].prims[&root].authored_children, [a_name]);
}

/// `/B` with a child and a property, and `/X` inheriting `/B` with
/// overrides of both.
fn inheriting_overrides() -> InMemoryStore {
    let mut store = InMemoryStore::default();
    let b = store.path("/B");
    let kid = store.path("/B/Kid");
    let g = store.path("/G");
    let x = store.path("/X");
    let x_kid = store.path("/X/Kid");
    let name = store.tokens.intern("x");
    let mut layer = Layer::new(ROOT);
    layer.insert_prim(b, PrimSpec::def().with_property(name, attribute(1.0)));
    layer.insert_prim(kid, PrimSpec::def());
    layer.insert_prim(g, PrimSpec::def());
    let mut inherits = PrimSpec::def().with_property(name, attribute(2.0));
    inherits.rare_mut().inherits.make_mut().prepend.push(b);
    layer.insert_prim(x, inherits);
    layer.insert_prim(x_kid, PrimSpec::over());
    store.insert_layer(layer);
    store
}

/// Moving `/B/Kid` or `/B.x` out of `/B` leaves `/X`'s overrides of them
/// composing over nothing, and `UsdNamespaceEditor` deletes them
/// (`_MapNewPathToIntroducingNode`).
#[test]
fn moves_out_of_an_arcs_domain_delete_the_specs_over_them() {
    for (from, to) in [("/B/Kid", "/G/Kid"), ("/B.x", "/G.x")] {
        let mut store = inheriting_overrides();
        let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
        let edit = match from.split_once('.') {
            Some(_) => property_move(live.stage(), &mut store, from, to),
            None => prim_move(live.stage(), &mut store, from, to),
        }
        .unwrap();
        live.apply(&mut store, edit.transaction()).unwrap();
        let (x, x_kid) = (store.path("/X"), store.path("/X/Kid"));
        let prims = store.layers[&ROOT].prims();
        assert_eq!(
            prims.get(&x_kid).is_none(),
            from == "/B/Kid",
            "{from}: /X/Kid"
        );
        assert_eq!(
            prims[&x].properties.is_empty(),
            from == "/B.x",
            "{from}: /X.x"
        );
    }
}

/// A prim inheriting `/B` keeps its specs when `/B` goes and its inherit
/// is dropped, but its override of `/B/Kid` goes with `/B/Kid`, and its
/// opinion of `/B.x` with `/B.x`, as `UsdNamespaceEditor` deletes them
/// (`PcpGatherDependentNamespaceEdits`).
#[test]
fn deletes_take_the_local_specs_that_compose_over_them_through_an_arc() {
    let setup = inheriting_overrides;
    let delete = |object: &str| {
        let mut store = setup();
        let object = match object.split_once('.') {
            Some(_) => TargetPath::Property(store.property_path(object)),
            None => TargetPath::Prim(store.path(object)),
        };
        let mut live = LiveStage::compose(&mut store, ROOT, StageOptions::default());
        let edit = NamespaceEdit::prepare_delete(
            live.stage(),
            &mut store,
            &EditTarget::for_layer(ROOT),
            object,
        )
        .unwrap();
        live.apply(&mut store, edit.transaction()).unwrap();
        store
    };
    let store = delete("/B/Kid");
    let x_kid = store.path("/X/Kid");
    assert!(store.layers[&ROOT].prims().get(&x_kid).is_none());
    let store = delete("/B");
    let (x, x_kid) = (store.path("/X"), store.path("/X/Kid"));
    let spec = &store.layers[&ROOT].prims()[&x];
    assert!(spec.inherits().is_empty(), "the inherit goes");
    assert_eq!(spec.properties.len(), 1, "its own opinions stay");
    assert!(
        store.layers[&ROOT].prims().get(&x_kid).is_none(),
        "the override of /B/Kid goes"
    );
    let store = delete("/B.x");
    let x = store.path("/X");
    assert!(store.layers[&ROOT].prims()[&x].properties.is_empty());
}

#[test]
fn split_opinions_name_the_layer_and_spec() {
    let mut store = InMemoryStore::default();
    store.set_layer_identifier(LayerId(4), "./rock.usda");
    let spec = SpecPath::from_prim_path(store.path("/Rock/Moss"));
    let error = NamespaceError::SplitOpinions {
        layer: LayerId(4),
        spec,
    };
    assert_eq!(
        error.display(&store).to_string(),
        "moving split source opinions requires coordinated layer edits: /Rock/Moss in \
         @./rock.usda@"
    );
    assert_eq!(
        NamespaceError::Collision.display(&store).to_string(),
        NamespaceError::Collision.to_string()
    );
}

/// A stage composing with errors is incomplete; an arc the stage does
/// not compose, beneath an inactive prim, to a layer the store does not
/// hold names the layer authoring it.
#[test]
fn unresolved_arcs_are_reported_by_where_they_stand() {
    let mut store = base();
    let a = store.path("/A");
    let mount = store.path("/Mount");
    let missing =
        || PrimSpec::def().with_reference(Reference::with_asset(ASSET, a, "missing.usda"));
    let root = store.layers.get_mut(&ROOT).unwrap();
    root.insert_prim(mount, missing());
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert_eq!(
        prim_move(&stage, &mut store, "/A", "/Renamed").unwrap_err(),
        NamespaceError::IncompleteComposition {
            dependent: None,
            reason: IncompleteReason::CompositionErrors,
        }
    );
    let class = store.path("/_Class");
    let inner = store.path("/_Class/Inner");
    let root = store.layers.get_mut(&ROOT).unwrap();
    root.prims.remove(&mount);
    root.insert_prim(class, PrimSpec::def().with_active(false));
    root.insert_prim(inner, missing());
    let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
    assert!(stage.composition_errors().is_empty());
    assert_eq!(
        prim_move(&stage, &mut store, "/A", "/Renamed").unwrap_err(),
        NamespaceError::UnresolvedArc { layer: ROOT }
    );
}

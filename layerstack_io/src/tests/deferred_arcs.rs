// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Arcs inside variant branches the authoring layer does not select are
//! loaded only when composition reaches them (AOUSD Core §10.3.2.5).

use super::*;
use layerstack::{AssetUse, CompositionError, FieldValue, asset_dependencies::DependencyTarget};

/// A model whose variant set `look` selects `a`; each branch references
/// its own asset.
const MODEL: &str = r#"#usda 1.0
def "First" {}
def "Second" {}
def "Model" (
    variants = { string look = "a" }
    prepend variantSets = "look"
) {
    variantSet "look" = {
        "a" (prepend references = @a.usda@</Look>) {}
        "b" (prepend references = @b.usda@</Look>) {}
    }
}
"#;

fn look(name: &str) -> String {
    format!("#usda 1.0\ndef \"Look\" {{\n string name = \"{name}\"\n}}\n")
}

fn name(doc: &StageDocument<Memory>, prim: &str) -> Option<Value> {
    let segments = prim
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| doc.store.tokens().lookup(segment))
        .collect::<Option<Vec<_>>>()?;
    let prim = doc
        .store
        .paths()
        .lookup(&layerstack::Path::root().join(&segments))?;
    let property = layerstack::PropertyPath::new(prim, doc.store.tokens().lookup("name")?);
    doc.view()
        .attribute(property)
        .and_then(|a| a.authored_value(layerstack::Time::Default))
        .map(|resolved| resolved.value)
}

fn read(doc: &StageDocument<Memory>, identifier: &str) -> bool {
    doc.storage.reads.iter().any(|read| read == identifier)
}

fn select(doc: &mut StageDocument<Memory>, variant: &str) {
    let root = doc.stage.stage().root_layer().unwrap();
    let model = doc.store.path("/Model");
    let set = doc.store.tokens().intern("look");
    let variant = doc.store.tokens().intern(variant);
    let mut edit = Transaction::new();
    edit.set_variant_selection(EditTarget::for_layer(root).prim(model), set, Some(variant));
    let (store, stage) = doc.parts_mut();
    stage.apply(store, &edit).unwrap();
}

#[test]
fn opening_reads_only_the_branches_the_stage_selects() {
    let a = look("a");
    let b = look("b");
    let backend = Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", &b)]);
    let doc = StageDocument::open(backend, "model.usda", StageOptions::default()).unwrap();
    assert_eq!(name(&doc, "/Model"), Some(Value::string("a")));
    assert!(read(&doc, "a.usda"));
    assert!(!read(&doc, "b.usda"));
    assert!(doc.stage.stage().asset_requests().is_empty());
    assert!(doc.stage.stage().composition_errors().is_empty());

    // Every branch's arcs, when asked for.
    let backend = Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", &b)]);
    let loading = LoadOptions {
        variant_arcs: VariantArcLoading::All,
        ..Default::default()
    };
    let doc = StageDocument::open(
        backend,
        "model.usda",
        OpenOptions {
            loading,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    assert!(read(&doc, "b.usda"));
    assert_eq!(name(&doc, "/Model"), Some(Value::string("a")));
}

#[test]
fn opening_loads_branches_a_stronger_layer_selects() {
    let a = look("a");
    let b = look("b");
    let backend = Memory::with(&[
        (
            "root.usda",
            "#usda 1.0\n(\n subLayers = [@shot.usda@, @model.usda@]\n)\n",
        ),
        (
            "shot.usda",
            "#usda 1.0\nover \"Model\" (\n variants = { string look = \"b\" }\n) {}\n",
        ),
        ("model.usda", MODEL),
        ("a.usda", &a),
        ("b.usda", &b),
    ]);
    let doc = StageDocument::open(backend, "root.usda", StageOptions::default()).unwrap();
    assert_eq!(name(&doc, "/Model"), Some(Value::string("b")));
    assert!(read(&doc, "b.usda"));
    assert!(doc.stage.stage().asset_requests().is_empty());
    assert!(doc.stage.stage().composition_errors().is_empty());
    let b_layer = doc
        .store
        .layer_ids()
        .into_iter()
        .find(|&id| doc.identifier(id) == Some("b.usda"))
        .unwrap();
    assert!(doc.load_report().layers.contains(&b_layer));
    assert!(doc.stage.stage().used_layers(true).contains(&b_layer));
    // Recording where the asset resolved leaves its anchor clean.
    let model = doc
        .store
        .layer_ids()
        .into_iter()
        .find(|&id| doc.identifier(id) == Some("model.usda"))
        .unwrap();
    assert!(!doc.is_dirty(model));
}

#[test]
fn selecting_a_deferred_branch_asks_for_its_assets_until_they_load() {
    let a = look("a");
    let b = look("b");
    let backend = Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", &b)]);
    let mut doc = StageDocument::open(backend, "model.usda", StageOptions::default()).unwrap();
    let root = doc.stage.stage().root_layer().unwrap();
    let model = doc.store.path("/Model");
    select(&mut doc, "b");

    // Nothing is read implicitly: the arc contributes nothing yet, and the
    // stage names what it needs.
    assert!(!read(&doc, "b.usda"));
    assert_eq!(name(&doc, "/Model"), None);
    let requests = doc.stage.stage().asset_requests().to_vec();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].anchor, root);
    assert_eq!(requests[0].asset_path, "b.usda");
    assert_eq!(requests[0].prim, model);
    assert_eq!(requests[0].used_by, AssetUse::Reference);
    assert!(doc.stage.stage().composition_errors().is_empty());

    let report = doc.load_requested_assets().unwrap();
    assert_eq!(report.layers.len(), 1);
    assert_eq!(doc.identifier(report.layers[0]), Some("b.usda"));
    assert_eq!(name(&doc, "/Model"), Some(Value::string("b")));
    assert!(doc.stage.stage().asset_requests().is_empty());
    assert!(
        doc.stage
            .stage()
            .used_layers(true)
            .contains(&report.layers[0])
    );
    // Loading composes only the prim whose arc names the asset, and the
    // pseudo-root holding it, not its siblings.
    let work = doc.stage.recomposition_work();
    assert!(!work.full_rebuild, "{work:?}");
    assert_eq!(work.replaced_prim_indexes, 2, "{work:?}");

    // Switching back needs no load: `a.usda` is already bound.
    select(&mut doc, "a");
    assert_eq!(name(&doc, "/Model"), Some(Value::string("a")));
    assert!(doc.stage.stage().asset_requests().is_empty());
}

#[test]
fn loaded_deferred_assets_load_the_branches_they_select_in_turn() {
    // `b.usda`, loaded on request, selects a branch of its own whose arc it
    // defers to a stronger selection.
    let nested = r#"#usda 1.0
def "Look" (
    variants = { string tint = "light" }
    prepend variantSets = "tint"
) {
    variantSet "tint" = {
        "light" (prepend references = @light.usda@</Tint>) {}
        "dark" (prepend references = @dark.usda@</Tint>) {}
    }
}
"#;
    let tint = |name: &str| format!("#usda 1.0\ndef \"Tint\" {{\n string name = \"{name}\"\n}}\n");
    let light = tint("light");
    let dark = tint("dark");
    let a = look("a");
    let backend = Memory::with(&[
        (
            "root.usda",
            "#usda 1.0\n(\n subLayers = [@shot.usda@, @model.usda@]\n)\n",
        ),
        (
            "shot.usda",
            "#usda 1.0\nover \"Model\" (\n variants = { string look = \"b\"\n string tint = \"dark\" }\n) {}\n",
        ),
        ("model.usda", MODEL),
        ("a.usda", &a),
        ("b.usda", nested),
        ("light.usda", &light),
        ("dark.usda", &dark),
    ]);
    let doc = StageDocument::open(backend, "root.usda", StageOptions::default()).unwrap();
    assert_eq!(name(&doc, "/Model"), Some(Value::string("dark")));
    assert!(read(&doc, "dark.usda"));
    assert!(read(&doc, "light.usda"));
    assert!(doc.stage.stage().asset_requests().is_empty());
}

#[test]
fn missing_assets_in_unselected_branches_are_not_read_or_reported() {
    let a = look("a");
    for import_policy in [ImportPolicy::Strict, ImportPolicy::AllowRecovery] {
        let backend = Memory::with(&[("model.usda", MODEL), ("a.usda", &a)]);
        let loading = LoadOptions {
            import_policy,
            ..Default::default()
        };
        let mut doc = StageDocument::open(
            backend,
            "model.usda",
            OpenOptions {
                loading,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        assert!(doc.load_report().asset_failures.is_empty());
        assert!(doc.stage.stage().composition_errors().is_empty());

        // Either policy records the asset missing once composition asks
        // for it, and composition reports it (AOUSD Core §10.6).
        select(&mut doc, "b");
        let report = doc.load_requested_assets().unwrap();
        assert_eq!(report.asset_failures.len(), 1);
        assert_eq!(report.asset_failures[0].asset_path, "b.usda");
        assert!(report.asset_failures[0].is_missing());
        assert!(doc.stage.stage().asset_requests().is_empty());
        let root = doc.stage.stage().root_layer().unwrap();
        let model = doc.store.path("/Model");
        let [CompositionError::UnresolvedAsset(error)] = doc.stage.stage().composition_errors()
        else {
            panic!("{:?}", doc.stage.stage().composition_errors());
        };
        assert_eq!(
            (
                error.asset_path.as_str(),
                error.prim,
                error.introducing_layer
            ),
            ("b.usda", model, root)
        );
        let spec = error
            .introducing_spec
            .display(doc.store.paths(), doc.store.tokens());
        assert_eq!(spec, "/Model{look=b}");
    }
}

#[test]
fn a_missing_deferred_asset_that_appears_loads_after_a_reload() {
    // `shot.usda` selects the branch `model.usda` defers, whose asset is
    // missing when the stage opens.
    let a = look("a");
    let backend = Memory::with(&[
        (
            "root.usda",
            "#usda 1.0\n(\n subLayers = [@shot.usda@, @model.usda@]\n)\n",
        ),
        (
            "shot.usda",
            "#usda 1.0\nover \"Model\" (\n variants = { string look = \"b\" }\n) {}\n",
        ),
        ("model.usda", MODEL),
        ("a.usda", &a),
    ]);
    let mut doc = StageDocument::open(backend, "root.usda", StageOptions::default()).unwrap();
    assert_eq!(name(&doc, "/Model"), None);
    assert!(doc.load_report().asset_failures[0].is_missing());
    assert!(matches!(
        doc.stage.stage().composition_errors(),
        [CompositionError::UnresolvedAsset(error)] if error.asset_path == "b.usda"
    ));

    // The miss is recorded: asking again reads nothing.
    doc.storage
        .files
        .insert("b.usda".into(), look("b").into_bytes());
    doc.storage.reads.clear();
    assert!(doc.load_requested_assets().unwrap().layers.is_empty());
    assert!(!read(&doc, "b.usda"));

    // A reload retries it, as `UsdStage::Reload` retries every invalid
    // asset (`PcpChanges::DidMaybeFixAsset`): found now, it is read and
    // composed.
    let report = doc.reload(ReloadPolicy::PreserveDirty).unwrap();
    assert_eq!(report.layers.len(), 1);
    assert!(report.asset_failures.is_empty());
    assert!(doc.stage.stage().asset_requests().is_empty());
    assert_eq!(name(&doc, "/Model"), Some(Value::string("b")));
    assert!(doc.stage.stage().composition_errors().is_empty());
}

#[test]
fn binary_layers_defer_unselected_branch_arcs() {
    let a = look("a");
    let b = look("b");
    let mut doc = StageDocument::open(
        Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", &b)]),
        "model.usda",
        StageOptions::default(),
    )
    .unwrap();
    let root = doc.stage.stage().root_layer().unwrap();
    doc.export_layer(&doc.view().layer(root).unwrap(), "model.usdc")
        .unwrap();
    let usdc = doc.storage_mut().files.remove("model.usdc").unwrap();
    let mut backend = Memory::with(&[("a.usda", &a), ("b.usda", &b)]);
    backend.files.insert("model.usdc".into(), usdc);
    let doc = StageDocument::open(backend, "model.usdc", StageOptions::default()).unwrap();
    assert_eq!(name(&doc, "/Model"), Some(Value::string("a")));
    assert!(read(&doc, "a.usda"));
    assert!(!read(&doc, "b.usda"));
}

#[test]
fn packages_hold_deferred_assets_and_load_their_members_on_request() {
    let a = look("a");
    let b = look("b");
    let mut doc = StageDocument::open(
        Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", &b)]),
        "model.usda",
        StageOptions::default(),
    )
    .unwrap();
    let root = doc.stage.stage().root_layer().unwrap();
    // Packaging takes every branch's assets, deferred or not.
    let prepared = doc
        .prepare_package(
            root,
            "model.usda",
            PackagePreparationLimits::default(),
            |_| PackageInclusion::Include,
        )
        .unwrap();
    assert!(prepared.report().is_complete(), "{:?}", prepared.report());
    assert_eq!(prepared.plan().unwrap().layers.len(), 3);
    doc.export_package("out.usdz", &prepared).unwrap();

    let mut output = Memory::default();
    output
        .files
        .insert("out.usdz".into(), doc.storage.files["out.usdz"].clone());
    let mut doc = StageDocument::open(output, "out.usdz", StageOptions::default()).unwrap();
    assert_eq!(name(&doc, "/Model"), Some(Value::string("a")));
    // Localization renames the members; `b`'s is the one left unread.
    let loaded = doc.store.layer_count();
    assert_eq!(loaded, 2);
    select(&mut doc, "b");
    let report = doc.load_requested_assets().unwrap();
    assert_eq!(report.layers.len(), 1);
    assert!(
        doc.identifier(report.layers[0])
            .is_some_and(|identifier| identifier.starts_with("out.usdz["))
    );
    assert_eq!(name(&doc, "/Model"), Some(Value::string("b")));
}

#[test]
fn switching_an_instance_to_a_deferred_branch_uses_the_loaded_payload() {
    let asset = r#"#usda 1.0
(
    defaultPrim = "Asset"
)
def "Asset" (
    variants = { string geo = "render" }
    prepend variantSets = "geo"
) {
    def "Geo" {}
    variantSet "geo" = {
        "render" {
            over "Geo" (payload = @render.usda@) {}
        }
        "deform" {
            over "Geo" (payload = @deform.usda@) {}
        }
    }
}
"#;
    let mesh = |name: &str| {
        format!(
            "#usda 1.0\n(\n defaultPrim = \"Mesh\"\n)\ndef \"Mesh\" {{\n string name = \"{name}\"\n}}\n"
        )
    };
    let render = mesh("render");
    let deform = mesh("deform");
    let backend = Memory::with(&[
        (
            "root.usda",
            "#usda 1.0\ndef \"A\" (instanceable = true\n references = @asset.usda@) {}\ndef \"B\" (instanceable = true\n references = @asset.usda@) {}\n",
        ),
        ("asset.usda", asset),
        ("render.usda", &render),
        ("deform.usda", &deform),
    ]);
    let mut doc = StageDocument::open(backend, "root.usda", StageOptions::default()).unwrap();
    assert!(!read(&doc, "deform.usda"));
    let root = doc.stage.stage().root_layer().unwrap();
    let prim = doc.store.path("/A");
    let set = doc.store.tokens().intern("geo");
    let variant = doc.store.tokens().intern("deform");
    let mut edit = Transaction::new();
    edit.set_variant_selection(EditTarget::for_layer(root).prim(prim), set, Some(variant));
    let (store, stage) = doc.parts_mut();
    stage.apply(store, &edit).unwrap();
    let report = doc.load_requested_assets().unwrap();
    assert_eq!(report.layers.len(), 1);
    assert_eq!(doc.identifier(report.layers[0]), Some("deform.usda"));
    assert_eq!(name(&doc, "/A/Geo"), Some(Value::string("deform")));
    assert_eq!(name(&doc, "/B/Geo"), Some(Value::string("render")));
    assert!(
        doc.stage
            .stage()
            .used_layers(true)
            .contains(&report.layers[0])
    );
}

#[test]
fn layers_loaded_beneath_a_referenced_ancestor_count_as_used() {
    // The model sits inside a referenced set, so composing the set's root
    // reaches the model's arcs too.
    let a = look("a");
    let b = look("b");
    let backend = Memory::with(&[
        (
            "root.usda",
            "#usda 1.0\ndef \"Set\" (references = @set.usda@</Set>) {}\n",
        ),
        (
            "set.usda",
            "#usda 1.0\ndef \"Set\" {\n def \"Tier\" {\n def \"Model\" (references = @model.usda@</Model>) {}\n }\n}\n",
        ),
        ("model.usda", MODEL),
        ("a.usda", &a),
        ("b.usda", &b),
    ]);
    let mut doc = StageDocument::open(backend, "root.usda", StageOptions::default()).unwrap();
    assert!(!read(&doc, "b.usda"));
    let root = doc.stage.stage().root_layer().unwrap();
    let prim = doc.store.path("/Set/Tier/Model");
    let set = doc.store.tokens().intern("look");
    let variant = doc.store.tokens().intern("b");
    let mut edit = Transaction::new();
    edit.set_variant_selection(EditTarget::for_layer(root).prim(prim), set, Some(variant));
    let (store, stage) = doc.parts_mut();
    stage.apply(store, &edit).unwrap();
    let report = doc.load_requested_assets().unwrap();
    assert_eq!(report.layers.len(), 1);
    assert_eq!(name(&doc, "/Set/Tier/Model"), Some(Value::string("b")));
    assert!(!doc.stage.recomposition_work().full_rebuild);
    let fresh = layerstack::Stage::compose(&mut doc.store, root, StageOptions::default());
    assert_eq!(doc.stage.stage().used_layers(true), fresh.used_layers(true));
}

#[test]
fn edit_results_name_the_assets_a_transaction_asks_for() {
    use layerstack::{LayerOffset, ListPosition, Reference, ReferenceTarget, Specifier};
    let backend = Memory::with(&[("a.usda", &look("a")), ("b.usda", &look("b"))]);
    let mut doc = StageDocument::create(backend, "root.usda", StageOptions::default()).unwrap();
    let root = doc.stage.stage().root_layer().unwrap();
    let at = EditTarget::for_layer(root);
    let look_prim = doc.store.path("/Look");
    let payload = |asset: &str| {
        Reference::deferred(
            root,
            asset,
            ReferenceTarget::Prim(look_prim),
            LayerOffset::IDENTITY,
        )
    };
    let (a, b) = (doc.store.path("/A"), doc.store.path("/B"));

    // Applied on the live stage alone, the payload is only asked for.
    let mut edit = Transaction::new();
    edit.create_prim(at.prim(a), Specifier::Def, None);
    edit.add_payload(at.prim(a), payload("a.usda"), ListPosition::BackOfPrepend);
    let (store, stage) = doc.parts_mut();
    let applied = stage.apply(store, &edit).unwrap();
    let asked = |requests: &[layerstack::AssetRequest]| {
        let [request] = requests else {
            return false;
        };
        (
            request.anchor,
            request.asset_path.as_str(),
            request.prim,
            request.used_by,
        ) == (root, "a.usda", a, AssetUse::Payload)
    };
    assert!(asked(&applied.asset_requests));
    assert!(asked(doc.stage.stage().asset_requests()));
    assert!(!read(&doc, "a.usda"));

    // A request pending before an edit is not reported again.
    let mut edit = Transaction::new();
    edit.create_prim(at.prim(b), Specifier::Def, None);
    let (store, stage) = doc.parts_mut();
    assert!(stage.apply(store, &edit).unwrap().asset_requests.is_empty());

    // `StageDocument::apply` loads what is pending, its own requests and
    // earlier ones alike.
    let mut edit = Transaction::new();
    edit.add_payload(at.prim(b), payload("b.usda"), ListPosition::BackOfPrepend);
    let ApplyReport { applied, loaded } = doc.apply(&edit).unwrap();
    assert_eq!(applied.asset_requests.len(), 1);
    assert_eq!(applied.asset_requests[0].prim, b);
    assert_eq!(loaded.layers.len(), 2);
    assert!(doc.stage.stage().asset_requests().is_empty());
    assert_eq!(name(&doc, "/A"), Some(Value::string("a")));
    assert_eq!(name(&doc, "/B"), Some(Value::string("b")));

    // A rejected edit applies nothing and loads nothing.
    let mut edit = Transaction::new();
    edit.set_default(
        at.property(doc.store.property_path("/A.name")),
        Value::Int(1),
    );
    assert!(matches!(doc.apply(&edit), Err(ApplyError::Edit(_))));
}

/// A package names every variant's layers (OpenUSD's localization visits
/// each branch, `UsdUtils_LocalizationContext::_ProcessLayer`), so it reads
/// the layer of a branch the stage does not select into its own candidate.
/// A dependency that layer authors and the host has not supplied is
/// reported from a layer the document does not hold, which the candidate
/// names by identifier (AOUSD Core §16).
#[test]
fn a_package_names_the_unread_layer_whose_dependency_is_unresolved() {
    let a = look("a");
    let b = "#usda 1.0\ndef \"Look\" {\n asset image = @./b.png@\n}\n";
    let backend = Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", b)]);
    let mut doc = StageDocument::open(backend, "model.usda", StageOptions::default()).unwrap();
    assert!(!read(&doc, "b.usda"), "not selected, so not read");
    let root = doc.stage.stage().root_layer().unwrap();
    let package = doc
        .prepare_package(
            root,
            "model.usda",
            PackagePreparationLimits::default(),
            |_| PackageInclusion::Include,
        )
        .unwrap();
    assert!(package.plan().is_none(), "the image is not there");
    let unresolved: Vec<_> = package
        .report()
        .dependencies
        .iter()
        .filter(|dependency| {
            dependency
                .targets
                .iter()
                .any(|target| matches!(target, DependencyTarget::Unresolved(_)))
        })
        .collect();
    assert_eq!(unresolved.len(), 1, "{unresolved:?}");
    let layer = unresolved[0].source.layer;
    assert!(
        !doc.store().contains_layer(layer),
        "read for the package alone"
    );
    assert_eq!(doc.identifier(layer), None);
    assert_eq!(package.identifier(layer), Some("b.usda"));
    assert_eq!(package.identifier(root), Some("model.usda"));
}

#[test]
fn authors_and_saves_an_inspected_reference_source() {
    use layerstack::Time;

    let root = r#"#usda 1.0
def "Copy" (
    prepend references = @asset.usda@</Original> (offset = 10; scale = 2)
) {}
def "Other" (
    prepend references = @asset.usda@</Original>
) {}
"#;
    let asset = r#"#usda 1.0
def "Original" {
    double size.timeSamples = { 2: 10 }
}
"#;
    let mut doc = StageDocument::open(
        Memory::with(&[("root.usda", root), ("asset.usda", asset)]),
        "root.usda",
        StageOptions::default(),
    )
    .unwrap();
    let (layer, address) = {
        let view = doc.view();
        let size = view.attribute("/Copy.size").unwrap();
        let explanation = size.explain(Time::at(14.)).unwrap();
        let source = explanation.contributors().next().unwrap().opinion.source();
        let target = size.prim().edit_target_for_source(source).unwrap();
        let layer = target.layer_handle().unwrap().clone();
        assert_eq!(layer.identifier(), Some("asset.usda"));
        assert!(view.edit_target_for_layer(&layer).is_none());
        assert!(
            view.prim("/Other")
                .unwrap()
                .edit_target_for_source(source)
                .is_none()
        );
        assert_eq!(target.map_to_spec_time(14.), 2.);
        (layer, target.property(size.path()))
    };
    let mut edit = Transaction::new();
    edit.set_time_sample(address, 14., Value::Double(30.));

    // Recomposition can preserve the layer and path while remapping time.
    doc.storage.files.insert(
        "root.usda".into(),
        root.replace("offset = 10", "offset = 12").into_bytes(),
    );
    doc.reload(ReloadPolicy::PreserveDirty).unwrap();
    assert_eq!(
        doc.apply(&edit).unwrap_err().code(),
        "edit.stale_edit_target"
    );
    assert!(!doc.is_dirty(layer.id()));

    // An identical mapping is usable again after the original source returns.
    doc.storage
        .files
        .insert("root.usda".into(), root.as_bytes().to_vec());
    doc.reload(ReloadPolicy::PreserveDirty).unwrap();
    let root_id = doc.root_layer_id();
    let comment = doc.store().tokens().intern("comment");
    let mut unrelated = Transaction::new();
    unrelated.set_layer_metadata(
        root_id,
        comment,
        FieldValue::Value(Value::String("other edit".into())),
    );
    doc.apply(&unrelated).unwrap();

    let report = doc.apply(&edit).unwrap();
    assert_eq!(report.applied.layers, core::slice::from_ref(&layer));
    assert_eq!(
        doc.save_layers(&report.applied.layers).unwrap().saved,
        [layer.id()]
    );
    assert!(
        doc.is_dirty(root_id),
        "the unrelated root edit remains unsaved"
    );
    assert_eq!(doc.storage.writes.as_slice(), ["asset.usda"]);

    let saved = StageDocument::open(doc.storage, "asset.usda", StageOptions::default()).unwrap();
    let size = saved.view().attribute("/Original.size").unwrap();
    assert_eq!(size.value::<f64>(Time::at(2.)), Some(30.));
    assert_eq!(size.sample_times(), [2.]);
}

#[test]
fn foreign_targets_and_save_selections_are_refused_before_writes() {
    use layerstack::Time;

    let storage = || Memory::with(&[("root.usda", "#usda 1.0\ndef \"P\" { double size = 1; }\n")]);
    let mut source = StageDocument::open(storage(), "root.usda", StageOptions::default()).unwrap();
    let mut other = StageDocument::open(storage(), "root.usda", StageOptions::default()).unwrap();
    let source_layer = source.view().root_layer().unwrap();
    let other_layer = other.view().root_layer().unwrap();
    assert_eq!(source_layer.id(), other_layer.id());

    let target = source.view().edit_target_for_layer(&source_layer).unwrap();
    let other_target = other.view().edit_target_for_layer(&other_layer).unwrap();
    let attr = other.view().attribute("/P.size").unwrap();
    let property = attr.path();
    let mut edit = Transaction::new();
    edit.set_default(other_target.property(property), Value::Double(2.0));
    edit.set_default(target.property(property), Value::Double(3.0));
    assert_eq!(
        other.apply(&edit).unwrap_err().code(),
        "edit.foreign_edit_target"
    );
    assert_eq!(
        other
            .view()
            .attribute(property)
            .unwrap()
            .value::<f64>(Time::Default),
        Some(1.0)
    );

    let mut edit = Transaction::new();
    edit.set_default(other_target.property(property), Value::Double(2.0));
    let inverse = other.apply(&edit).unwrap().applied.inverse;
    let mut same_edit = Transaction::new();
    same_edit.set_default(target.property(property), Value::Double(2.0));
    source.apply(&same_edit).unwrap();
    assert_eq!(
        source.apply(&inverse).unwrap_err().code(),
        "edit.foreign_edit_target"
    );
    let redo = other.apply(&inverse).unwrap().applied.inverse;
    assert_eq!(
        source.apply(&redo).unwrap_err().code(),
        "edit.foreign_edit_target"
    );
    other.apply(&redo).unwrap();

    let failed = other
        .save_layers(&[other_layer.clone(), source_layer.clone()])
        .unwrap_err();
    assert_eq!(failed.failures[0].error.kind, IoErrorKind::ForeignLayer);
    assert!(failed.report.saved.is_empty());
    assert!(
        other.is_dirty(other_layer.id()),
        "invalid selection leaves the local edit dirty"
    );
    assert_eq!(
        other
            .export_layer(&source_layer, "copy.usda")
            .unwrap_err()
            .kind,
        IoErrorKind::ForeignLayer
    );
    assert!(other.storage.writes.is_empty());
}

fn masked(prim: &str, threads: usize) -> OpenOptions {
    let store = InMemoryStore::default();
    let mask = layerstack::PopulationMask {
        include: vec![store.path(prim)],
    };
    OpenOptions {
        stage: StageOptions {
            mask: Some(mask),
            threads,
            ..Default::default()
        },
        store: Some(store),
        ..Default::default()
    }
}

#[test]
fn demand_follows_only_reached_arcs_then_loads_new_population() {
    const ROOT: &str = r#"#usda 1.0
(
    subLayers = [@base.usda@]
)
def "A" (references = @a.usda@</Look>) {}
def "B" (payload = @b.usda@</Look>) {}
def "C" (references = @missing.usda@</Look>) {}
"#;
    let a = look("a");
    let b = look("b");
    let storage = Memory::with(&[
        ("root.usda", ROOT),
        ("base.usda", "#usda 1.0\ndef \"Base\" {}\n"),
        ("a.usda", &a),
        ("b.usda", &b),
    ]);
    for threads in [1, 4] {
        let mut doc =
            StageDocument::open_on_demand(storage.clone(), "root.usda", masked("/A", threads))
                .unwrap();
        assert!(doc.is_on_demand());
        assert!(read(&doc, "base.usda"));
        assert!(read(&doc, "a.usda"));
        assert!(!read(&doc, "b.usda"));
        assert!(!read(&doc, "missing.usda"));
        assert_eq!(name(&doc, "/A"), Some(Value::string("a")));
        assert!(doc.load_report().asset_failures.is_empty());

        doc.storage.reads.clear();
        doc.storage.files.insert(
            "root.usda".into(),
            format!("{ROOT}\n# revised\n").into_bytes(),
        );
        doc.reload(ReloadPolicy::PreserveDirty).unwrap();
        assert_eq!(name(&doc, "/A"), Some(Value::string("a")));
        assert!(!read(&doc, "b.usda"));
        assert!(!read(&doc, "missing.usda"));

        doc.parts_mut().1.set_population_mask(None);
        doc.synchronize();
        let report = doc.load_requested_assets().unwrap();
        assert_eq!(report.asset_failures.len(), 1);
        assert_eq!(report.asset_failures[0].asset_path, "missing.usda");
        assert_eq!(name(&doc, "/B"), Some(Value::string("b")));
        let fresh =
            StageDocument::open(storage.clone(), "root.usda", StageOptions::default()).unwrap();
        assert!(!fresh.is_on_demand());
        for prim in ["/A", "/B", "/C"] {
            assert_eq!(name(&doc, prim), name(&fresh, prim));
        }
    }
}

#[test]
fn demand_defers_locally_selected_variants_in_text_binary_and_packages() {
    let a = look("a");
    let b = look("b");
    let storage = Memory::with(&[("model.usda", MODEL), ("a.usda", &a), ("b.usda", &b)]);
    let mut exporter =
        StageDocument::open(storage.clone(), "model.usda", StageOptions::default()).unwrap();
    let root = exporter.root_layer_id();
    exporter
        .export_layer(&exporter.view().layer(root).unwrap(), "model.usdc")
        .unwrap();
    let prepared = exporter
        .prepare_package(
            root,
            "model.usda",
            PackagePreparationLimits::default(),
            |_| PackageInclusion::Include,
        )
        .unwrap();
    exporter.export_package("model.usdz", &prepared).unwrap();
    for asset in ["model.usda", "model.usdc", "model.usdz"] {
        let mut input = storage.clone();
        input
            .files
            .insert(asset.into(), exporter.storage.files[asset].clone());
        let mut doc = StageDocument::open_on_demand(input, asset, masked("/First", 1)).unwrap();
        assert_eq!(doc.load_report().layers.len(), 1, "{asset}");
        assert!(doc.view().prim("/First").is_some());
        doc.parts_mut().1.set_population_mask(None);
        doc.synchronize();
        doc.load_requested_assets().unwrap();
        assert_eq!(name(&doc, "/Model"), Some(Value::string("a")), "{asset}");
        select(&mut doc, "b");
        doc.load_requested_assets().unwrap();
        assert_eq!(name(&doc, "/Model"), Some(Value::string("b")), "{asset}");
    }
}

#[test]
fn demand_keeps_the_policy_when_a_requested_layer_has_unrelated_arcs() {
    let nested = r#"#usda 1.0
def "Asset" (references = @leaf.usda@</Look>) {}
def "Unrelated" (references = @broken.usda@</Look>) {}
"#;
    let leaf = look("leaf");
    let input = Memory::with(&[
        (
            "root.usda",
            "#usda 1.0\ndef \"Chosen\" (references = @nested.usda@</Asset>) {}\n",
        ),
        ("nested.usda", nested),
        ("leaf.usda", &leaf),
        ("broken.usda", "invalid"),
    ]);
    let doc = StageDocument::open_on_demand(input, "root.usda", masked("/Chosen", 1)).unwrap();
    assert_eq!(name(&doc, "/Chosen"), Some(Value::string("leaf")));
    assert!(!read(&doc, "broken.usda"));
    assert_eq!(doc.load_report().compositions.len(), 3);
    assert!(doc.stage.stage().asset_requests().is_empty());
}

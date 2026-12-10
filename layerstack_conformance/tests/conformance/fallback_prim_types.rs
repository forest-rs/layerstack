// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Prim typing through the `fallbackPrimTypes` stage metadata against
//! OpenUSD.
//!
//! `scripts/fallback_prim_types_oracle.py` opens
//! `fixtures/fallback_prim_types/scene.usda` with `session.usda` as its
//! session layer and records, for every prim, the authored type name, the
//! schema type the prim's definition is built from, `IsA` for a set of
//! schemas, the applied schemas, the definition's property names and
//! whether a schema restricted to `ParticleField` can be applied, and the
//! value of `subdivisionScheme`; the composed dictionary; collection
//! memberships selecting by `isa`; the extent of a mapped sphere; what
//! `Flatten` writes; the types after each of a series of edits on one
//! open stage; authoring calls on a new stage; and the typing of untyped
//! prims through the empty key. The tests compare all of it, the edits on
//! a [`LiveStage`] that must also agree with a fresh composition after
//! every step.
//!
//! OpenUSD types the descendants of instance prototypes with the mapping
//! of the composition before the current one when it runs on one worker
//! thread, and by scheduling on more (OpenUSD bug B043, see
//! [`instances_type_as_their_sources`]); layerstack types them as their
//! non-instanced sources. OpenUSD also keeps its mapping when the session
//! layer that changes it is muted (B044); layerstack types the prims as a
//! fresh composition does ([`muting_the_session_retypes_as_a_fresh_composition_does`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use layerstack::{
    EditTarget, FieldValue, InMemoryStore, LayerId, LiveStage, NoAssets, PathId, PrimPredicate,
    Stage, StageOptions, TargetPath, Time, Transaction, TypedArray, Value,
    stage::flatten::FlattenRequirements,
};
use layerstack_conformance::usda_real::{LoadedStage, load_entry_usda};
use layerstack_conformance::workspace_root;
use layerstack_io::usda::read_usda;
use layerstack_schemas::bounds::{BoundsCache, BoundsOptions};
use layerstack_schemas::usd::CollectionApi;
use layerstack_schemas::{Scene, SchemaEdit};
use serde::Deserialize;

const ORACLE: &str = include_str!("../../fixtures/fallback_prim_types/oracle.json");
const SESSION: &str = include_str!("../../fixtures/fallback_prim_types/session.usda");
const SCHEMAS: [&str; 8] = [
    "Mesh",
    "Gprim",
    "Boundable",
    "Imageable",
    "Typed",
    "Sphere",
    "Cube",
    "ParticleField",
];
const RESTRICTED_API: &str = "ParticleFieldKernelConstantSurfletAPI";
const SESSION_LAYER: LayerId = LayerId(1_000);

#[derive(Debug, Deserialize, PartialEq)]
struct PrimRecord {
    type_name: String,
    schema_type_name: String,
    is_a: BTreeMap<String, bool>,
    applied: Vec<String>,
    properties: Vec<String>,
    can_apply_restricted: bool,
    subdivision_scheme: Option<String>,
    instance_proxy: bool,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Entry {
    #[serde(rename = "type")]
    ty: String,
    value: Vec<String>,
}

#[derive(Deserialize)]
struct Flattened {
    metadata: BTreeMap<String, Entry>,
    types: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct EditStep {
    edit: String,
    types: BTreeMap<String, [String; 2]>,
}

#[derive(Deserialize)]
struct Authoring {
    calls: Vec<(String, bool)>,
    layer: String,
}

/// An untyped-stage prim: its authored type, its schema type and its
/// `radius`.
type UntypedRecord = (String, String, Option<String>);

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    metadata: BTreeMap<String, Entry>,
    prims: BTreeMap<String, PrimRecord>,
    collections: BTreeMap<String, Vec<String>>,
    ball_extent: [[f64; 3]; 2],
    flatten: Flattened,
    edits: Vec<EditStep>,
    authoring: Authoring,
    untyped: BTreeMap<String, UntypedRecord>,
}

fn oracle() -> Oracle {
    let oracle: Oracle = serde_json::from_str(ORACLE).expect("the oracle parses");
    assert_eq!(
        oracle.openusd_version,
        layerstack_schemas::OPENUSD_VERSION,
        "the oracle's OpenUSD version"
    );
    oracle
}

fn options(store: &InMemoryStore) -> StageOptions {
    StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        session_layer: Some(SESSION_LAYER),
        ..StageOptions::default()
    }
}

/// The scene with its sublayer, its referenced asset and the session
/// layer in one store.
fn load() -> LoadedStage {
    let mut loaded = load_entry_usda(
        &workspace_root().join("layerstack_conformance/fixtures/fallback_prim_types/scene.usda"),
    );
    assert!(
        loaded.invalid.is_empty(),
        "the scene parses: {:?}",
        loaded.invalid
    );
    let session = read_usda(
        SESSION,
        SESSION_LAYER,
        loaded.store.tokens(),
        loaded.store.paths(),
        &mut NoAssets,
    );
    assert!(
        !session.emitted.rejected,
        "{:?}",
        session.emitted.diagnostics
    );
    loaded.store.insert_layer(session.emitted.layer);
    loaded
}

fn root(store: &InMemoryStore) -> PathId {
    store
        .paths()
        .lookup(&layerstack::Path::root())
        .expect("the pseudo-root")
}

/// Every prim but the pseudo-root, instance proxies included when asked.
fn prims(stage: &Stage, store: &InMemoryStore, proxies: bool) -> Vec<PathId> {
    let predicate = PrimPredicate {
        traverse_instance_proxies: proxies,
        ..PrimPredicate::ALL
    };
    stage
        .prim_range(root(store), store, predicate)
        .skip(1)
        .collect()
}

fn prim_path(store: &InMemoryStore, text: &str) -> PathId {
    store
        .paths()
        .lookup(&layerstack::Path::parse_absolute(text, store.tokens()).expect("a prim path"))
        .expect("an interned prim path")
}

fn display(store: &InMemoryStore, path: PathId) -> String {
    store.paths().display(path, store.tokens()).to_string()
}

fn record(stage: &Stage, store: &InMemoryStore, path: PathId) -> PrimRecord {
    let scene = Scene::new(stage, store);
    let prim = stage.prim(path, store).expect("a composed prim");
    let definition = prim.definition().expect("typed at composition");
    let mut properties: Vec<String> = definition
        .iter_properties()
        .map(|property| store.tokens().resolve(property.name).to_owned())
        .collect();
    properties.sort();
    PrimRecord {
        type_name: prim.type_name().unwrap_or_default().to_owned(),
        schema_type_name: prim.schema_type_name().unwrap_or_default().to_owned(),
        is_a: SCHEMAS
            .iter()
            .map(|&name| (name.to_owned(), scene.is_a(path, name)))
            .collect(),
        applied: scene
            .applied_schemas(path)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        properties,
        can_apply_restricted: prim.can_apply(RESTRICTED_API, None).is_ok(),
        subdivision_scheme: value_text(stage, store, path, "subdivisionScheme"),
        instance_proxy: prim.is_instance_proxy(),
    }
}

/// The value of the prim's attribute `name` at the default time, as the
/// oracle spells it; `None` when the prim has no such attribute.
fn value_text(stage: &Stage, store: &InMemoryStore, path: PathId, name: &str) -> Option<String> {
    let attribute = stage.prim(path, store)?.attribute(name)?;
    Some(
        match attribute.get(Time::Default).map(|resolved| resolved.value) {
            Some(Value::Token(token)) => store.tokens().resolve(token).to_owned(),
            Some(Value::Double(value)) => format!("{value:?}"),
            other => panic!("an unexpected value of {name}: {other:?}"),
        },
    )
}

/// The dictionary entries as the oracle spells them.
fn entries(value: Option<Value>, store: &InMemoryStore) -> BTreeMap<String, Entry> {
    let Some(Value::Dictionary(entries)) = value else {
        panic!("fallbackPrimTypes is a dictionary: {value:?}");
    };
    entries
        .into_iter()
        .map(|(key, entry)| {
            let entry = entry.as_value().expect("a plain dictionary value");
            let text = |value: &Value| match value {
                Value::Token(token) => store.tokens().resolve(*token).to_owned(),
                Value::String(text) => text.to_string(),
                other => panic!("an unexpected entry: {other:?}"),
            };
            let entry = match entry.array_ref() {
                Some(items) => {
                    let items: Vec<Value> = items.iter().map(|item| item.into_owned()).collect();
                    let ty = match items.first() {
                        Some(Value::String(_)) => "string[]",
                        _ => "token[]",
                    };
                    Entry {
                        ty: ty.to_owned(),
                        value: items.iter().map(text).collect(),
                    }
                }
                None => Entry {
                    ty: "token".to_owned(),
                    value: vec![text(entry)],
                },
            };
            (key.to_string(), entry)
        })
        .collect()
}

/// Each prim's authored type and schema type, instance proxies excluded.
fn types(stage: &Stage, store: &InMemoryStore) -> BTreeMap<String, [String; 2]> {
    prims(stage, store, false)
        .into_iter()
        .map(|path| {
            let prim = stage.prim(path, store).expect("a composed prim");
            (
                display(store, path),
                [
                    prim.type_name().unwrap_or_default().to_owned(),
                    prim.schema_type_name().unwrap_or_default().to_owned(),
                ],
            )
        })
        .collect()
}

/// Whether `path` is a prototype's descendant seen through an instance.
fn below_instance(path: &str) -> bool {
    ["/First/", "/Second/"]
        .iter()
        .any(|instance| path.starts_with(instance))
}

#[test]
fn prims_type_through_fallback_prim_types_as_openusd_does() {
    let oracle = oracle();
    let mut loaded = load();
    let options = options(&loaded.store);
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, options);
    let store = &loaded.store;
    assert!(
        stage.composition_errors().is_empty(),
        "{:?}",
        stage.composition_errors()
    );
    let key = store.tokens().lookup("fallbackPrimTypes").unwrap();
    assert_eq!(
        entries(stage.layer_metadata(key, store), store),
        oracle.metadata,
        "composed fallbackPrimTypes"
    );
    let paths = prims(&stage, store, true);
    let mut failures = Vec::new();
    for &path in &paths {
        let name = display(store, path);
        let Some(expected) = oracle.prims.get(&name) else {
            failures.push(format!("{name}: OpenUSD has no such prim"));
            continue;
        };
        if below_instance(&name) {
            continue;
        }
        let got = record(&stage, store, path);
        if &got != expected {
            failures.push(format!(
                "{name}:\n  got      {got:?}\n  OpenUSD  {expected:?}"
            ));
        }
    }
    assert_eq!(paths.len(), oracle.prims.len(), "the same prims");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// OpenUSD 26.11 composes prototypes beside the pseudo-root, which is
/// where it computes the stage's type mapping, so a prototype's
/// descendants use the mapping of the composition before: none on open,
/// the old one after a `fallbackPrimTypes` edit (B043,
/// `UsdStage::_ComposeSubtreeImpl` and `_ComposeSubtreesInParallel` in
/// `pxr/usd/usd/stage.cpp`). layerstack types them with the stage's
/// mapping, as their non-instanced source is typed, which OpenUSD's
/// documented semantics (`Usd_OM_FallbackPrimTypes`) and its own live
/// edits of the prototype give.
#[test]
fn instances_type_as_their_sources() {
    let oracle = oracle();
    let mut loaded = load();
    let options = options(&loaded.store);
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, options);
    let store = &loaded.store;
    let source = &oracle.prims["/Prototype/Part"];
    for instance in ["/First/Part", "/Second/Part"] {
        let proxy = &oracle.prims[instance];
        assert!(proxy.instance_proxy);
        assert_eq!(
            proxy.schema_type_name, "",
            "OpenUSD still leaves {instance} unmapped; drop the divergence"
        );
        let got = record(&stage, store, prim_path(store, instance));
        assert!(got.instance_proxy);
        assert_eq!(
            PrimRecord {
                instance_proxy: true,
                ..got
            },
            PrimRecord {
                instance_proxy: true,
                type_name: source.type_name.clone(),
                schema_type_name: source.schema_type_name.clone(),
                is_a: source.is_a.clone(),
                applied: source.applied.clone(),
                properties: source.properties.clone(),
                can_apply_restricted: source.can_apply_restricted,
                subdivision_scheme: source.subdivision_scheme.clone(),
            },
            "{instance}"
        );
    }
}

#[test]
fn isa_collections_and_extents_use_the_mapped_type() {
    let oracle = oracle();
    let mut loaded = load();
    let options = options(&loaded.store);
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, options);
    let store = &loaded.store;
    let scene = Scene::new(&stage, store);
    let sets = prim_path(store, "/Sets");
    let candidates = prims(&stage, store, false);
    let mut seen = 0;
    for collection in CollectionApi::instances(&scene, sets) {
        seen += 1;
        let name = collection.instance().to_string();
        let query = collection.membership_query();
        let mut included: Vec<String> = candidates
            .iter()
            .filter(|&&path| {
                query
                    .is_included(&scene, TargetPath::prim(path))
                    .is_included()
            })
            .map(|&path| display(store, path))
            .collect();
        included.sort();
        assert_eq!(included, oracle.collections[&name], "collection {name}");
    }
    assert_eq!(seen, oracle.collections.len(), "every collection");

    let ball = prim_path(store, "/Ball");
    let hint = BoundsCache::new(Time::Default, BoundsOptions::default())
        .compute_extents_hint(&scene, ball)
        .expect("the sphere's extent");
    let extent = hint[0];
    assert_eq!(
        extent.map(|corner| corner.map(f64::from)),
        oracle.ball_extent
    );
}

#[test]
fn flatten_keeps_authored_types_and_the_composed_dictionary() {
    let oracle = oracle();
    let mut loaded = load();
    let options = options(&loaded.store);
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, options);
    let flat = stage
        .flatten(
            &mut loaded.store,
            &NoAssets,
            loaded.root_layer,
            LayerId(2_000),
            &FlattenRequirements::default(),
        )
        .expect("the flatten");
    let store = &loaded.store;
    let key = store.tokens().lookup("fallbackPrimTypes").unwrap();
    let metadata = match flat.layer.metadata(key) {
        Some(FieldValue::Value(value)) => Some(value.clone()),
        other => panic!("the flattened layer's fallbackPrimTypes: {other:?}"),
    };
    assert_eq!(entries(metadata, store), oracle.flatten.metadata);
    let root = root(store);
    let types: BTreeMap<String, String> = flat
        .layer
        .prims()
        .iter()
        .filter(|(path, _)| store.paths().parent(**path) == Some(root))
        .map(|(&child, specs)| {
            let ty = specs
                .type_name
                .map(|ty| store.tokens().resolve(ty).to_owned())
                .unwrap_or_default();
            (display(store, child), ty)
        })
        .collect();
    assert_eq!(types, oracle.flatten.types);
}

/// The edits OpenUSD's oracle makes, in order, on a live stage: each
/// step's types match OpenUSD's and a fresh composition's.
#[test]
fn live_edits_retype_as_a_fresh_composition_does() {
    let oracle = oracle();
    let mut loaded = load();
    let root_layer = loaded.root_layer;
    let options = options(&loaded.store);
    let mut live = LiveStage::compose(&mut loaded.store, root_layer, options.clone());
    let store = &mut loaded.store;
    let sub = loaded
        .layer_names
        .iter()
        .find_map(|(&id, name)| name.ends_with("sub.usda").then_some(id))
        .expect("the sublayer");
    let key = store.tokens().intern("fallbackPrimTypes");
    let cube = store.tokens().intern("Cube");
    let future_sphere = store.tokens().intern("FutureSphere");
    let typeless = store.path("/Typeless");
    let tokens = |names: &[layerstack::TokenId]| {
        FieldValue::Value(Value::Array(
            names.iter().map(|&name| Value::Token(name)).collect(),
        ))
    };
    let mut steps = oracle.edits.iter();
    let mut check = |live: &LiveStage, store: &mut InMemoryStore, edit: &str| {
        let step = steps.next().expect("an oracle step");
        assert_eq!(step.edit, edit);
        let got = types(live.stage(), store);
        assert_eq!(got, step.types, "{edit}: against OpenUSD");
        let fresh = Stage::compose(store, root_layer, options.clone());
        assert_eq!(
            got,
            types(&fresh, store),
            "{edit}: against a fresh composition"
        );
    };

    live.set_stage_metadata_dict_key(store, root_layer, key, "Unmapped", Some(tokens(&[cube])))
        .unwrap();
    check(&live, store, "root_add_key");

    let cleared = live
        .clear_stage_metadata(store, SESSION_LAYER, key)
        .unwrap();
    let after = types(live.stage(), store);
    // Undoing the edit and redoing it retypes the prims back and forth.
    let redo = live.apply(store, &cleared.inverse).unwrap().inverse;
    let undone = types(live.stage(), store);
    assert_ne!(undone, after, "the session's mapping restored");
    assert_eq!(
        undone,
        types(&Stage::compose(store, root_layer, options.clone()), store),
        "undone: against a fresh composition"
    );
    live.apply(store, &redo).unwrap();
    check(&live, store, "session_clear");

    let mut retype = Transaction::new();
    retype.set_type_name(
        EditTarget::for_layer(root_layer).prim(typeless),
        future_sphere,
    );
    live.apply(store, &retype).unwrap();
    check(&live, store, "retype_typeless");

    let mut sublayer = Transaction::new();
    sublayer.set_layer_metadata(
        sub,
        key,
        FieldValue::Value(Value::Dictionary(vec![(
            "Nothing".into(),
            Value::Array(vec![Value::Token(cube)]).into(),
        )])),
    );
    live.apply(store, &sublayer).unwrap();
    check(&live, store, "sublayer_set");

    live.clear_stage_metadata(store, root_layer, key).unwrap();
    check(&live, store, "root_clear");
    assert!(steps.next().is_none(), "every oracle step");
}

/// OpenUSD's calls, one by one, on a new stage whose root layer maps two
/// unknown types: a prim defined with one is the mapped type while the
/// edit is still pending, takes a property only that type defines as the
/// type defines it, and may have a schema restricted to that type
/// applied in the edit that defines it; a prim of an unmapped unknown type
/// may not, and one of an abstract type is not of its ancestors. Then, in
/// one transaction each, a prim's type is mapped and a property only the
/// mapped schema defines written, and unmapped and another written, which
/// is rejected: each write plans against the mapping the transaction's
/// earlier steps leave.
#[test]
fn schema_edits_author_against_the_mapped_type() {
    let oracle = oracle();
    let mut store = InMemoryStore::default();
    store.insert_layer(layerstack::Layer::new(LayerId(1)));
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, LayerId(1), options);
    let key = store.tokens().intern("fallbackPrimTypes");
    let (mesh, field) = (
        store.tokens().intern("Mesh"),
        store.tokens().intern("ParticleField"),
    );
    let entry =
        |types: &[layerstack::TokenId]| Value::TypedArray(TypedArray::Token(types.into())).into();
    let mapping = |later: &[layerstack::TokenId]| {
        FieldValue::Value(Value::Dictionary(vec![
            ("FutureField".into(), entry(&[field])),
            ("FutureLater".into(), entry(later)),
            ("FutureMesh".into(), entry(&[mesh])),
        ]))
    };
    let mut initial = Transaction::new();
    initial.set_layer_metadata(
        LayerId(1),
        key,
        FieldValue::Value(Value::Dictionary(vec![
            ("FutureMesh".into(), entry(&[mesh])),
            ("FutureField".into(), entry(&[field])),
        ])),
    );
    live.apply(&mut store, &initial).unwrap();
    let (new, field, unmapped, abstract_, later) = (
        store.path("/New"),
        store.path("/Field"),
        store.path("/Unmapped"),
        store.path("/Abstract"),
        store.path("/Later"),
    );
    let loop_ = store.tokens().intern("loop");
    let mut calls = Vec::new();
    let mut edit =
        SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
    let defined = edit.define_prim(new, "FutureMesh").unwrap();
    calls.push(("IsA /New Mesh".to_owned(), edit.is_a(new, "Mesh")));
    let set = defined.write_value(&mut edit, "subdivisionScheme", Value::Token(loop_));
    calls.push(("Set /New.subdivisionScheme".to_owned(), set.is_ok()));
    edit.define_prim(field, "FutureField").unwrap();
    let applied = edit.apply_api(field, RESTRICTED_API, None);
    calls.push(("ApplyAPI /Field".to_owned(), applied.is_ok()));
    edit.define_prim(unmapped, "Unknown").unwrap();
    edit.define_prim(abstract_, "Gprim").unwrap();
    let pending_abstract = edit.is_a(abstract_, "Imageable");
    let defines = edit.finish();
    live.apply(&mut store, &defines).unwrap();
    let can_apply = |live: &LiveStage, store: &InMemoryStore, path| {
        live.stage()
            .prim(path, store)
            .unwrap()
            .can_apply(RESTRICTED_API, None)
            .is_ok()
    };
    calls.push((
        "CanApplyAPI /Field".to_owned(),
        can_apply(&live, &store, field),
    ));
    calls.push((
        "CanApplyAPI /Unmapped".to_owned(),
        can_apply(&live, &store, unmapped),
    ));
    let committed_abstract = Scene::new(live.stage(), &store).is_a(abstract_, "Imageable");
    assert_eq!(
        pending_abstract, committed_abstract,
        "pending and committed"
    );
    calls.push(("IsA /Abstract Imageable".to_owned(), committed_abstract));

    let attribute = |store: &InMemoryStore, name: &str| {
        let name = store.tokens().intern(name);
        EditTarget::for_layer(LayerId(1)).property(layerstack::PropertyPath::new(later, name))
    };
    let mut map_and_write = Transaction::new();
    map_and_write
        .create_prim(
            EditTarget::for_layer(LayerId(1)).prim(later),
            layerstack::Specifier::Def,
            Some(store.tokens().intern("FutureLater")),
        )
        .set_layer_metadata(LayerId(1), key, mapping(&[mesh]))
        .set_default(
            attribute(&store, "subdivisionScheme"),
            Value::Token(store.tokens().intern("bilinear")),
        );
    calls.push((
        "Set /Later.subdivisionScheme mapped".to_owned(),
        live.apply(&mut store, &map_and_write).is_ok(),
    ));
    let mut unmap_and_write = Transaction::new();
    unmap_and_write
        .set_layer_metadata(LayerId(1), key, mapping(&[]))
        .set_default(
            attribute(&store, "orientation"),
            Value::Token(store.tokens().intern("leftHanded")),
        );
    calls.push((
        "Set /Later.orientation unmapped".to_owned(),
        live.apply(&mut store, &unmap_and_write).is_ok(),
    ));
    // OpenUSD's metadata edit stands while its write fails.
    let mut unmap = Transaction::new();
    unmap.set_layer_metadata(LayerId(1), key, mapping(&[]));
    live.apply(&mut store, &unmap).unwrap();

    assert_eq!(calls, oracle.authoring.calls);
    let layer = store.layer(LayerId(1)).unwrap();
    let text = layerstack_io::usda::save_usda(layer, store.tokens(), store.paths()).expect("saves");
    assert_eq!(text, oracle.authoring.layer);
}

/// The entry `""` types every untyped prim but the pseudo-root, whatever
/// its specifier, as OpenUSD looks up an empty type name; an untyped
/// prim inside an instance is typed as its source (B043 leaves OpenUSD's
/// untyped).
#[test]
fn the_empty_key_types_untyped_prims() {
    let oracle = oracle();
    let path =
        workspace_root().join("layerstack_conformance/fixtures/fallback_prim_types/untyped.usda");
    let mut loaded = load_entry_usda(&path);
    assert!(loaded.invalid.is_empty(), "{:?}", loaded.invalid);
    let options = options(&loaded.store);
    let stage = Stage::compose(
        &mut loaded.store,
        loaded.root_layer,
        StageOptions {
            session_layer: None,
            ..options
        },
    );
    let store = &loaded.store;
    let record = |path: PathId| {
        let prim = stage.prim(path, store).expect("a composed prim");
        (
            prim.type_name().unwrap_or_default().to_owned(),
            prim.schema_type_name().unwrap_or_default().to_owned(),
            value_text(&stage, store, path, "radius"),
        )
    };
    let paths = prims(&stage, store, true);
    assert_eq!(paths.len(), oracle.untyped.len(), "the same prims");
    for path in paths {
        let name = display(store, path);
        let expected = if name == "/Instance/Part" {
            assert_eq!(
                oracle.untyped[&name].1, "",
                "OpenUSD still leaves {name} unmapped; drop the divergence"
            );
            &oracle.untyped["/Prototype/Part"]
        } else {
            &oracle.untyped[&name]
        };
        assert_eq!(&record(path), expected, "{name}");
    }
    let pseudo_root = stage.prim(root(store), store).expect("the pseudo-root");
    assert_eq!(pseudo_root.schema_type_name(), None, "the pseudo-root");
}

/// Muting the session layer whose dictionary maps a type, and unmuting
/// it, retypes the prims as a fresh composition with the same muting
/// does, a later edit of one prim's type included. OpenUSD 26.11 keeps
/// the mapping it computed before (B044): its stage metadata changes, its
/// prims' types do not.
#[test]
fn muting_the_session_retypes_as_a_fresh_composition_does() {
    let mut loaded = load();
    let root_layer = loaded.root_layer;
    let options = options(&loaded.store);
    let mut live = LiveStage::compose(&mut loaded.store, root_layer, options);
    let store = &mut loaded.store;
    let overridden = store.path("/Overridden");
    let check = |live: &LiveStage, store: &mut InMemoryStore, step: &str| {
        let fresh = Stage::compose(store, root_layer, live.options().clone());
        assert_eq!(
            types(live.stage(), store),
            types(&fresh, store),
            "{step}: against a fresh composition"
        );
    };
    live.mute_layer(SESSION_LAYER).unwrap();
    live.synchronize(store);
    check(&live, store, "muted");
    assert_eq!(
        schema_type(live.stage(), store, overridden),
        "Cube",
        "the root's mapping"
    );
    for ty in ["Unmapped", "Overridden"] {
        let mut retype = Transaction::new();
        retype.set_type_name(
            EditTarget::for_layer(root_layer).prim(overridden),
            store.tokens().intern(ty),
        );
        live.apply(store, &retype).unwrap();
        check(&live, store, &format!("retyped {ty}"));
    }
    live.unmute_layer(SESSION_LAYER);
    live.synchronize(store);
    check(&live, store, "unmuted");
    assert_eq!(
        schema_type(live.stage(), store, overridden),
        "Sphere",
        "the session's mapping"
    );
}

fn schema_type(stage: &Stage, store: &InMemoryStore, path: PathId) -> String {
    stage
        .prim(path, store)
        .and_then(|prim| prim.schema_type_name())
        .unwrap_or_default()
        .to_owned()
}

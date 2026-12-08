// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Relationship target reads and the target path errors they meet, against
//! OpenUSD.
//!
//! `scripts/forwarded_targets_oracle.py` records, for relationships of
//! `fixtures/forwarded_targets/root.usda`, `UsdRelationship::GetTargets` and
//! `GetForwardedTargets`: the targets, how many target path errors each
//! read meets and the `bool` each returns. Reads forward through errors met
//! across a reference, a payload, an inherit and a variant of the referenced
//! asset, around cycles, into relationships with and without opinions,
//! through explicit lists that replace the erroneous one and edits that do
//! not, a relocation, weaker attribute specs of the relationship, and
//! instance proxies, shared (`shared.usda`) or not. [`Relationship::resolve_targets`] and
//! [`Relationship::resolve_forwarded_targets`] must agree on all of it, and
//! [`RelationshipQuery::resolve`] with the latter.

use std::collections::BTreeMap;
use std::sync::Arc;

use layerstack::{
    ArcKind, CompositionError, InMemoryStore, RelationshipQuery, RelationshipTargets, Stage,
    StageOptions, TargetPath,
};
use layerstack_conformance::usda_real::load_entry_usda;
use layerstack_conformance::workspace_root;
use serde::Deserialize;

const ORACLE: &str = include_str!("../../fixtures/forwarded_targets/oracle.json");

/// One relationship's two reads.
#[derive(Debug, Deserialize, PartialEq)]
struct Reads {
    targets: Vec<String>,
    target_errors: usize,
    targets_ok: bool,
    forwarded: Vec<String>,
    forwarded_errors: usize,
    forwarded_ok: bool,
}

/// `GetTargets` of a relationship a schema defines and a layer authors as
/// an attribute.
#[derive(Debug, Deserialize)]
struct AttributeDefined {
    exists: bool,
    targets: Vec<String>,
    raised: bool,
}

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    relationships: BTreeMap<String, Reads>,
    shared_relationships: BTreeMap<String, Reads>,
    attribute_defined: AttributeDefined,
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

/// The fixture `name` with what it references, composed with OpenUSD's
/// schemas.
fn compose(name: &str) -> (InMemoryStore, Stage) {
    let mut loaded = load_entry_usda(
        &workspace_root()
            .join("layerstack_conformance/fixtures/forwarded_targets")
            .join(name),
    );
    assert!(loaded.invalid.is_empty(), "{name}: {:?}", loaded.invalid);
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(loaded.store.tokens()))),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, options);
    (loaded.store, stage)
}

fn texts(store: &InMemoryStore, targets: &[TargetPath]) -> Vec<String> {
    targets
        .iter()
        .map(|target| target.display(store.paths(), store.tokens()).to_string())
        .collect()
}

fn reads(
    store: &InMemoryStore,
    direct: &RelationshipTargets,
    forwarded: &RelationshipTargets,
) -> Reads {
    Reads {
        targets: texts(store, &direct.targets),
        target_errors: direct.errors.len(),
        targets_ok: direct.is_ok(),
        forwarded: texts(store, &forwarded.targets),
        forwarded_errors: forwarded.errors.len(),
        forwarded_ok: forwarded.is_ok(),
    }
}

#[test]
fn relationship_reads_match_openusd() {
    let oracle = oracle();
    check_reads("root.usda", &oracle.relationships);
    // Instances that share their prototype: each proxy meets its own
    // errors.
    check_reads("shared.usda", &oracle.shared_relationships);
}

/// The reads of each relationship of `expected` on the fixture `name`.
fn check_reads(name: &str, expected: &BTreeMap<String, Reads>) {
    let (store, stage) = compose(name);
    let view = stage.view(&store);
    for (path, expected) in expected {
        let relationship = view.relationship(path.as_str()).expect(path);
        let direct = relationship.resolve_targets();
        let forwarded = relationship.resolve_forwarded_targets();
        assert_eq!(
            texts(&store, &relationship.targets()),
            texts(&store, &direct.targets),
            "{path}"
        );
        assert_eq!(
            texts(&store, &relationship.forwarded_targets()),
            texts(&store, &forwarded.targets),
            "{path}"
        );
        let mut query = RelationshipQuery::new(store.property_path(path));
        assert_eq!(query.resolve(&stage).as_ref(), Some(&forwarded), "{path}");
        let got = reads(&store, &direct, &forwarded);
        match path.as_str() {
            // OpenUSD's `UsdRelationship` does not check a class's target to
            // an instance of itself; layerstack drops it as
            // `PcpCache::ComputeRelationshipTargetPaths` does (see
            // `TargetError`).
            "/I2.t" => {
                let dropped = Reads {
                    targets: vec!["/I2/K".into()],
                    target_errors: 1,
                    targets_ok: false,
                    forwarded: vec!["/I2/K".into()],
                    forwarded_errors: 1,
                    forwarded_ok: false,
                };
                assert_eq!(got, dropped, "{path}");
                assert!(
                    matches!(
                        direct.errors[0].error,
                        CompositionError::InvalidInstanceTargetPath(_)
                    ),
                    "{path}"
                );
            }
            // Composition removes the only, unmappable, deleted path, so no
            // opinion is left to count (see `RelationshipTargets::authored`).
            "/Use.delOut" => {
                assert!(!direct.authored && direct.errors.is_empty(), "{path}");
                assert!(!forwarded.authored && forwarded.errors.is_empty(), "{path}");
                assert_eq!(
                    (got.targets.len(), got.forwarded.len()),
                    (expected.targets.len(), expected.forwarded.len()),
                    "{path}"
                );
            }
            _ => assert_eq!(&got, expected, "{path}"),
        }
    }
}

/// A relationship a schema defines whose strongest spec is an attribute
/// reads no target, unauthored and without error, as OpenUSD's read
/// returns `false` after its runtime error.
#[test]
fn attribute_specs_of_defined_relationships_read_no_targets() {
    let expected = oracle().attribute_defined;
    assert!(expected.exists && expected.raised && expected.targets.is_empty());
    let (store, stage) = compose("root.usda");
    let relationship = stage
        .view(&store)
        .relationship("/Bogus.prototypes")
        .expect("the schema defines it");
    assert!(relationship.targets().is_empty());
    assert_eq!(
        relationship.resolve_targets(),
        RelationshipTargets::default()
    );
    assert_eq!(
        relationship.resolve_forwarded_targets(),
        RelationshipTargets::default()
    );
}

/// Each error names the relationship that met it, the authored path and
/// why, wherever forwarding met it.
#[test]
fn errors_name_where_forwarding_met_them() {
    let (store, stage) = compose("root.usda");
    let view = stage.view(&store);
    let read = view
        .relationship("/Root.intoUse")
        .unwrap()
        .resolve_forwarded_targets();
    assert_eq!(read.errors.len(), 1);
    let error = &read.errors[0];
    assert_eq!(error.relationship, store.property_path("/Use.hop"));
    let CompositionError::InvalidExternalTargetPath(external) = &error.error else {
        panic!("{error:?}");
    };
    assert_eq!(external.target, TargetPath::Prim(store.path("/Outside")));
    assert_eq!(external.arc, ArcKind::References);
    assert!(read.authored, "a target survives");
    assert!(!read.is_ok());

    // Through an instance proxy, the proxy's own relationship is named.
    let read = view
        .relationship("/Root.intoInst")
        .unwrap()
        .resolve_forwarded_targets();
    assert_eq!(
        read.errors
            .iter()
            .map(|e| e.relationship)
            .collect::<Vec<_>>(),
        [store.property_path("/Inst/Child.bad")]
    );

    // A weaker attribute spec from another layer of the stack, met because
    // the relationship's own list is not explicit.
    let read = view
        .relationship("/Root.mixedPrepend")
        .unwrap()
        .resolve_targets();
    assert!(matches!(
        read.errors[..],
        [layerstack::TargetError {
            error: CompositionError::InconsistentPropertyType(_),
            ..
        }]
    ));

    // Around a cycle nothing is authored, and nothing is wrong.
    let read = view
        .relationship("/Use.cycleA")
        .unwrap()
        .resolve_forwarded_targets();
    assert!(read.targets.is_empty() && !read.authored && read.errors.is_empty());
}

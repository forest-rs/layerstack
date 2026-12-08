// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validators against OpenUSD's `UsdValidation`, case by case.
//!
//! `scripts/validators_oracle.py` composes each case's root layer, and its
//! session layer when it has one, runs OpenUSD's validators by name on the
//! stage, and records every error's identifier, type, sites and the
//! fixers that apply; a case with fixes applies them through the root
//! layer and validates again. The test runs the same built-in rules,
//! chosen by identifier, through `ValidationContext` and compares all of
//! it: the prims a run visits (no classes, overs or inactive prims;
//! instance proxies), `upAxis` and `metersPerUnit` from the session layer
//! as well as the root layer but the default prim from the root layer
//! alone, and `ApplyMaterialBindingAPI` collected through a `SchemaEdit`.
//!
//! A validator author adds cases to the script, regenerates the oracle and
//! lists any deliberate difference here, with its reason.

use crate::support::schema_scene as support;

use layerstack::{EditTarget, FieldValue, LayerId, StageOptions, Time};
use layerstack_io::{MemoryStorage, StageDocument};
use layerstack_schemas::validation::{
    CustomValidationProblem, Severity, ValidationContext, ValidationProblem, ValidationProblemKind,
    ValidationScope, ValidationSite, Validator, ValidatorDomain, ValidatorFailure,
    ValidatorMetadata, ValidatorTarget,
};
use layerstack_schemas::{Scene, SchemaEdit};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

const ORACLE: &str = include_str!("../../fixtures/validators/oracle.json");

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    case: String,
    validators: Vec<String>,
    root: String,
    session: Option<String>,
    errors: Vec<Error>,
    /// OpenUSD's messages, sorted, for the cases that pin them.
    #[serde(default)]
    messages: Option<Vec<String>>,
    #[serde(default)]
    fixed: Option<BTreeMap<String, Fixed>>,
    #[serde(default)]
    after_fixes: Option<Vec<Error>>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Error {
    identifier: String,
    #[serde(rename = "type")]
    severity: String,
    sites: Vec<String>,
    fixers: Vec<String>,
}

#[derive(Deserialize)]
struct Fixed {
    fixer: String,
    api_schemas: Vec<String>,
}

/// A site as the oracle writes it: the property or prim path, `/` for the
/// stage; for a layer, `@root` or `@session` and the spec path it names.
fn site(scene: &Scene<'_>, site: &ValidationSite) -> String {
    let (paths, tokens) = (scene.store().paths(), scene.store().tokens());
    match (site.prim, site.property, &site.source) {
        (Some(prim), Some(property), _) => layerstack::PropertyPath::new(prim, property)
            .display(paths, tokens)
            .to_string(),
        (Some(prim), None, _) => paths.display(prim, tokens),
        (None, _, Some(source)) => {
            let layer = if Some(source.layer) == scene.stage().root_layer() {
                "@root"
            } else {
                "@session"
            };
            match &source.spec {
                Some(spec) => format!("{layer}<{}>", spec.display(paths, tokens)),
                None => layer.into(),
            }
        }
        (None, _, None) => "/".into(),
    }
}

fn errors(context: &ValidationContext, scene: &Scene<'_>) -> (Vec<Error>, Vec<ValidationProblem>) {
    let report = context
        .validate(scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert!(report.is_complete(), "{:?}", report.failures);
    let mut errors: Vec<Error> = report
        .problems
        .iter()
        .map(|problem| Error {
            identifier: problem.identifier(),
            severity: match problem.severity {
                Severity::Error => "Error",
                Severity::Warning => "Warn",
                _ => "Info",
            }
            .into(),
            sites: core::iter::once(&problem.site)
                .chain(&problem.related)
                .map(|s| site(scene, s))
                .collect(),
            fixers: context
                .fixers(problem)
                .iter()
                .filter(|fixer| context.can_fix(problem, &fixer.name, scene))
                .map(|fixer| fixer.name.to_string())
                .collect(),
        })
        .collect();
    errors.sort();
    (errors, report.problems)
}

/// A problem's message, as OpenUSD's `UsdValidationError::GetMessage`.
fn message(problem: &ValidationProblem) -> String {
    match &problem.kind {
        ValidationProblemKind::Finding { message, .. } => message.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn validators_report_what_openusd_reports() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    for case in &oracle.cases {
        let (mut store, mut live) = support::session_scene(&case.root, case.session.as_deref());
        let context = ValidationContext::new(case.validators.iter().map(|name| {
            ValidationContext::builtin(name).unwrap_or_else(|| panic!("no built-in {name}"))
        }));
        let scene = Scene::new(live.stage(), &store);
        let (found, problems) = errors(&context, &scene);
        assert_eq!(found, case.errors, "{}", case.case);
        if let Some(messages) = &case.messages {
            let mut found: Vec<String> = problems.iter().map(message).collect();
            found.sort();
            assert_eq!(&found, messages, "{}", case.case);
        }
        let Some(fixed) = &case.fixed else {
            continue;
        };
        let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1)));
        for problem in &problems {
            for fixer in context.fixers(problem) {
                context.fix(problem, &fixer.name, &mut edit).unwrap();
            }
        }
        let transaction = edit.finish();
        assert_eq!(transaction.layers(), [LayerId(1)], "{}", case.case);
        live.apply(&mut store, &transaction).unwrap();
        let scene = Scene::new(live.stage(), &store);
        for (path, fixed) in fixed {
            let prim = store
                .paths()
                .lookup(&layerstack::Path::parse_absolute(path, store.tokens()).unwrap())
                .unwrap();
            assert_eq!(fixed.fixer, "ApplyMaterialBindingAPI");
            // What the fixer authored on the root layer, not only what composes.
            let api_schemas = store.tokens().lookup("apiSchemas").unwrap();
            let authored: Vec<&str> = match store
                .layer(LayerId(1))
                .and_then(|layer| layer.prim(prim))
                .and_then(|spec| spec.field(api_schemas))
            {
                Some(FieldValue::TokenListOp(op)) => op
                    .apply_to(&[])
                    .into_iter()
                    .map(|name| store.tokens().resolve(name))
                    .collect(),
                other => panic!("{}: {path} authors {other:?}", case.case),
            };
            assert_eq!(authored, fixed.api_schemas, "{}: {path}", case.case);
        }
        let (after, _) = errors(&context, &scene);
        assert_eq!(Some(&after), case.after_fixes.as_ref(), "{}", case.case);
    }
}

/// `usdValidation:CompositionErrorTest` is a stage validator: a prim run
/// does not report the prim's composition errors, a stage run does.
#[test]
fn composition_errors_are_reported_by_a_stage_run_alone() {
    let root = "#usda 1.0\ndef \"P\" (\n    references = </Missing>\n)\n{\n}\n";
    let (store, live) = support::session_scene(root, None);
    let scene = Scene::new(live.stage(), &store);
    let context =
        ValidationContext::new([
            ValidationContext::builtin("usdValidation:CompositionErrorTest").unwrap(),
        ]);
    let stage = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert_eq!(
        stage.problems.iter().map(|p| p.code()).collect::<Vec<_>>(),
        ["CompositionError"]
    );
    let prim = store
        .paths()
        .lookup(&layerstack::Path::parse_absolute("/P", store.tokens()).unwrap())
        .unwrap();
    for scope in [ValidationScope::Prim(prim), ValidationScope::Subtree(prim)] {
        let report = context.validate(&scene, scope, &[Time::Default]).unwrap();
        assert!(report.problems.is_empty(), "{scope:?}");
    }
}

/// A layer validator visits every layer the stage uses, the value clips it
/// has read among them, as OpenUSD's `GetUsedLayers()` lists them.
#[test]
fn layer_validators_visit_clip_layers() {
    struct Layers;
    impl Validator for Layers {
        fn metadata(&self) -> ValidatorMetadata {
            ValidatorMetadata::new("studio:layers", "Every layer", ValidatorDomain::Layer)
        }
        fn validate(
            &self,
            _: &Scene<'_>,
            target: ValidatorTarget,
            _: &[Time],
            output: &mut Vec<CustomValidationProblem>,
        ) -> Result<(), ValidatorFailure> {
            if let ValidatorTarget::Layer(layer) = target {
                output.push(CustomValidationProblem::new(
                    Severity::Info,
                    ValidationSite::layer(layer),
                    "Seen",
                    "seen",
                ));
            }
            Ok(())
        }
    }
    let mut storage = MemoryStorage::new();
    for (identifier, text) in [
        (
            "root.usda",
            "#usda 1.0\ndef \"Clipped\" (\n    clips = {\n        dictionary default = {\n            \
             double2[] active = [(0, 0)]\n            asset[] assetPaths = [@clip.usda@]\n            \
             string primPath = \"/C\"\n            double2[] times = [(0, 0), (10, 10)]\n        }\n    \
             }\n)\n{\n    double size\n}\n",
        ),
        (
            "clip.usda",
            "#usda 1.0\ndef \"C\"\n{\n    double size.timeSamples = {\n        0: 1,\n        10: 2,\n    }\n}\n",
        ),
    ] {
        storage.insert(identifier, text.as_bytes()).unwrap();
    }
    let mut doc = StageDocument::open(storage, "root.usda", StageOptions::default()).unwrap();
    // Preparing a sample's query reads the clip, which makes it resident.
    let size =
        layerstack::PropertyPath::parse("/Clipped.size", doc.store().tokens(), doc.store().paths())
            .unwrap();
    assert!(
        doc.prepare_clip_query(size, Time::at(5.0), 8, 32)
            .plan
            .is_complete()
    );
    let stage = doc.stage().stage();
    let clip = doc
        .find_layer_named("clip.usda")
        .unwrap()
        .expect("clip read");
    assert!(stage.used_layers(true).contains(&clip));
    assert!(!stage.used_layers(false).contains(&clip));
    let mut context = ValidationContext::new([]);
    context.add_validator(Arc::new(Layers)).unwrap();
    let report = context
        .validate(
            &Scene::new(stage, doc.store()),
            ValidationScope::Stage,
            &[Time::Default],
        )
        .unwrap();
    let seen: Vec<_> = report
        .problems
        .iter()
        .filter_map(|p| p.site.source.as_ref().map(|s| s.layer))
        .collect();
    assert!(seen.contains(&clip), "{seen:?}");
}

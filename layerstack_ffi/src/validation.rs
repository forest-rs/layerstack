// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Detached findings from the same validation context as Wasm.
//! AOUSD Core §7, §9 and §16.4. OpenUSD: `UsdValidationContext::Validate`.

use crate::{
    abi::LsList,
    composition::Origin,
    document::{Document, Failure, INVALID_ARGUMENT},
    navigation,
};
use layerstack::Time;
use layerstack_io::validation::{PackageRule, ValidatorSelection};
use layerstack_schemas::{
    Scene,
    sdr::ShaderNodeRegistry,
    validation::{
        BuiltinRule, ExecutionFailure, Severity, ValidationContext, ValidationScope,
        ValidationSite, ValidationWork,
    },
};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct Site {
    pub(crate) path: String,
    pub(crate) source: Option<Origin>,
    pub(crate) spec: String,
}

impl Site {
    fn new(doc: &Document, site: &ValidationSite) -> Self {
        let store = doc.store();
        let mut path = site
            .prim
            .map(|id| store.paths().display(id, store.tokens()))
            .unwrap_or_default();
        if let Some(property) = site.property {
            path.push('.');
            path.push_str(store.tokens().resolve(property));
        }
        let origin = site.source.as_ref();
        Self {
            path,
            source: origin.map(|s| Origin {
                layer: s.layer,
                identifier: doc.identifier(s.layer).unwrap_or_default().to_owned(),
            }),
            spec: origin
                .and_then(|s| s.spec.as_ref())
                .map(|p| p.display(store.paths(), store.tokens()))
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Problem {
    pub(crate) rule: String,
    pub(crate) code: String,
    pub(crate) severity: &'static str,
    pub(crate) message: String,
    pub(crate) site: Site,
    pub(crate) related: Vec<Site>,
    pub(crate) time: Option<Time>,
    pub(crate) fixers: LsList,
}

#[derive(Debug)]
pub(crate) struct FailureRow {
    pub(crate) rule: String,
    pub(crate) code: String,
    pub(crate) message: String,
}

#[derive(Debug)]
pub(crate) struct Report {
    pub(crate) valid: bool,
    pub(crate) rules: LsList,
    pub(crate) problems: Vec<Problem>,
    pub(crate) failures: Vec<FailureRow>,
    pub(crate) work: ValidationWork,
}

pub(crate) fn validators() -> LsList {
    let scene = ValidationContext::builtins().iter().map(|rule| {
        (
            rule.identifier().to_owned(),
            rule.metadata().description.to_string(),
        )
    });
    let package = PackageRule::ALL
        .into_iter()
        .map(|rule| (rule.identifier().to_owned(), rule.description().to_owned()));
    LsList(scene.chain(package).collect())
}

pub(crate) fn validate(
    doc: &Document,
    names: &[String],
    keywords: &[String],
    prim: &str,
    subtree: bool,
    times: &[Time],
) -> Result<Report, Failure> {
    let selection = ValidatorSelection::new(names, keywords).map_err(|name| {
        Failure::new(
            INVALID_ARGUMENT,
            "validation.unknown_validator",
            format!("no validator is named `{name}`"),
        )
    })?;
    let scope = match (prim, subtree) {
        ("", false) => ValidationScope::Stage,
        ("", true) => return Err(Failure::argument("a subtree requires a prim path")),
        (_, true) => ValidationScope::Subtree(navigation::prim(doc, prim)?.path()),
        (_, false) => ValidationScope::Prim(navigation::prim(doc, prim)?.path()),
    };
    let mut context = selection.context(doc, scope);
    if context.rules().contains(&BuiltinRule::ShaderSdrCompliance) {
        context = context.with_shader_nodes(Arc::new(ShaderNodeRegistry::openusd()));
    }
    let store = doc.store();
    let scene = Scene::new(doc.stage().stage(), store);
    let report = context
        .validate_with_resolver(&scene, scope, times, &doc.layer_locations())
        .map_err(|e| Failure::argument(e.display(store).to_string()))?;
    let problems = report
        .problems
        .iter()
        .map(|p| {
            let fixers = context
                .fixers(p)
                .into_iter()
                .filter(|f| context.can_fix(p, &f.name, &scene))
                .map(|f| (f.name.to_string(), f.description.to_string()))
                .collect();
            Problem {
                rule: p.rule.identifier().to_owned(),
                code: p.code().to_owned(),
                severity: match p.severity {
                    Severity::Warning => "warning",
                    Severity::Info => "info",
                    _ => "error",
                },
                message: p.display(store).to_string(),
                site: Site::new(doc, &p.site),
                related: p.related.iter().map(|s| Site::new(doc, s)).collect(),
                time: p.time,
                fixers: LsList(fixers),
            }
        })
        .collect();
    let failures = report
        .failures
        .iter()
        .map(|failure| {
            let (code, message) = match &failure.failure {
                ExecutionFailure::Validator(found) => (&*found.code, &*found.message),
                ExecutionFailure::NonFiniteTime => (
                    "NonFiniteTime",
                    "a finding was reported at a time that is not finite",
                ),
                ExecutionFailure::UnknownSchemaType(_) => (
                    "UnknownSchemaType",
                    "the validator names an unknown schema type",
                ),
                _ => ("Failed", "the validator did not complete"),
            };
            FailureRow {
                rule: failure.rule.identifier().to_owned(),
                code: code.to_owned(),
                message: message.to_owned(),
            }
        })
        .collect();
    Ok(Report {
        valid: report.is_valid(),
        rules: LsList(
            report
                .rules
                .iter()
                .map(|r| (r.identifier().to_owned(), String::new()))
                .collect(),
        ),
        problems,
        failures,
        work: report.work,
    })
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validation, as records for the wrapper's `Stage.validators`,
//! `Stage.validate` and the `fixValidationProblem` edit: OpenUSD's
//! `UsdValidation` framework through `layerstack_schemas::validation`.
//!
//! Validators are the built-in rules, named by OpenUSD's validator name
//! (`usdGeomValidators:StageMetadataChecker`) or layerstack's own
//! (`layerstack:MeshTopology`), then OpenUSD's package validators
//! (`usdUtilsValidators:MissingReferenceValidator`,
//! `layerstack_io::validation`), which check the stage's files; a run
//! selects them by name and keyword, and a whole-stage run that selects
//! a package validator reads the files through the host's storage. A
//! fix finds its problem again by validating the problem's prim, so the
//! wrapper names a problem by its site, validator and code rather than
//! holding a native object.
//!
//! Spec: AOUSD Core §7 (scene description), §12 (resolution). OpenUSD:
//! `UsdValidationContext`, `UsdValidationError`, `UsdValidationFixer`.

use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};

use layerstack::{InMemoryStore, Time};
use layerstack_io::validation::PackageRule;
use layerstack_schemas::sdr::ShaderNodeRegistry;
use layerstack_schemas::validation::{
    BuiltinRule, ExecutionFailure, FixError, FixerMetadata, RuleTimeDomain, Severity,
    ValidationContext, ValidationError, ValidationProblem, ValidationProblemKind, ValidationScope,
    ValidationSite, ValidatorDomain,
};
use layerstack_schemas::{Scene, SchemaEdit};

use crate::{
    error::Error,
    schemas::{path_text, property_text},
    stage::Stage,
    wire::Wire,
};

/// Texts as a list.
fn texts<'a>(items: impl IntoIterator<Item = &'a str>) -> Wire {
    Wire::List(items.into_iter().map(Wire::text).collect())
}

/// `[name, description, code, keywords]` for a fixer: `code` is the
/// problem code it fixes, `null` for every finding of its validator.
fn fixer_record(fixer: &FixerMetadata) -> Wire {
    Wire::List(vec![
        Wire::text(&*fixer.name),
        Wire::text(&*fixer.description),
        fixer.code.as_deref().map_or(Wire::Null, Wire::text),
        texts(fixer.keywords.iter().map(|k| &**k)),
    ])
}

/// `[identifier, name, description, keywords, schemaTypes, domain,
/// timeDomain, fixers]` per built-in rule, in execution order: `domain`
/// is `stage`, `prim` or `layer`; `timeDomain` `structural`,
/// `requestedTimes`, `allSubsetSamples` or `authoredTimes`; `fixers` as
/// [`fixer_record`] writes them.
pub(crate) fn validators_record() -> Wire {
    let packages = PackageRule::ALL.into_iter().map(|rule| {
        Wire::List(vec![
            Wire::text(rule.identifier()),
            Wire::text(rule.name()),
            Wire::text(rule.description()),
            texts(rule.keywords().iter().copied()),
            Wire::List(Vec::new()),
            Wire::text("stage"),
            Wire::text("structural"),
            Wire::List(Vec::new()),
        ])
    });
    Wire::List(
        ValidationContext::builtins()
            .iter()
            .map(|&rule| {
                let metadata = rule.metadata();
                Wire::List(vec![
                    Wire::text(&*metadata.id),
                    Wire::text(rule.name()),
                    Wire::text(&*metadata.description),
                    texts(metadata.keywords.iter().map(|k| &**k)),
                    texts(metadata.schema_types.iter().map(|s| &**s)),
                    Wire::text(domain_name(metadata.domain)),
                    Wire::text(match rule.time_domain() {
                        RuleTimeDomain::RequestedTimes => "requestedTimes",
                        RuleTimeDomain::AllSubsetSamples => "allSubsetSamples",
                        RuleTimeDomain::AuthoredTimes => "authoredTimes",
                        _ => "structural",
                    }),
                    Wire::List(metadata.fixers.iter().map(fixer_record).collect()),
                ])
            })
            .chain(packages)
            .collect(),
    )
}

fn domain_name(domain: ValidatorDomain) -> &'static str {
    match domain {
        ValidatorDomain::Prim => "prim",
        ValidatorDomain::Layer => "layer",
        _ => "stage",
    }
}

/// The built-in rule named `name`, by identifier or name.
fn rule(name: &str) -> Result<BuiltinRule, Error> {
    ValidationContext::builtin(name).ok_or_else(|| {
        Error::new(
            "validation.unknown_validator",
            alloc::format!("no validator is named `{name}`; Stage.validators lists them"),
        )
    })
}

/// `[prim, property, layer, spec]` for a site: the prim path (`null` for
/// the stage or a layer), the property path when the site is a property,
/// the authored source's layer id and spec path when known.
fn site_record(store: &InMemoryStore, site: &ValidationSite) -> Wire {
    let source = site.source.as_ref();
    Wire::List(vec![
        site.prim.map_or(Wire::Null, |prim| path_text(store, prim)),
        match (site.prim, site.property) {
            (Some(prim), Some(property)) => {
                property_text(store, layerstack::PropertyPath::new(prim, property))
            }
            _ => Wire::Null,
        },
        source.map_or(Wire::Null, |source| Wire::UInt64(source.layer.0)),
        source
            .and_then(|source| source.spec.as_ref())
            .map_or(Wire::Null, |spec| {
                Wire::Text(spec.display(store.paths(), store.tokens()))
            }),
    ])
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Warning => "warning",
        Severity::Info => "info",
        _ => "error",
    }
}

/// The request an `UnregisteredShaderSource` problem names, as the request
/// record `shaderSourceRequests` writes (anchored as the run anchored it,
/// so a host registers the node it parses under it); `null` for any other
/// problem.
fn shader_source_record(kind: &ValidationProblemKind) -> Wire {
    match kind {
        ValidationProblemKind::UnregisteredShaderSource(request) => {
            crate::sdr::implementation_record(request)
        }
        _ => Wire::Null,
    }
}

impl Stage {
    /// Runs the validators named in `validators` (by identifier or
    /// name), and those with any of `keywords` (every one when both are
    /// empty), on the stage, at the default time or at `times` (NaN for
    /// the default time): the whole stage, or the prim at `path` (with
    /// `subtree`, the prims beneath it too). `[valid, problems,
    /// failures]`: whether every validator completed and no problem is an
    /// error; per problem `[validator, code, identifier, severity, site,
    /// related, time, message, fixers, shaderSource]`, sites as
    /// [`site_record`] writes them, `time` `null` for a structural finding
    /// or the default time, `message` the problem in words, `fixers` the
    /// names of the fixers that apply to it and `shaderSource` the source
    /// request an `UnregisteredShaderSource` names
    /// ([`shader_source_record`]), `null` for any other; per validator
    /// that could not complete `[validator, code, message]`, such as a
    /// package validator's `DependencyUnavailable` while the host has not
    /// supplied a file. A whole-stage run with package validators first
    /// gathers what they check from the document's files
    /// ([`StageDocument::package_checks`]), changing nothing; a prim run
    /// runs none of them.
    ///
    /// Shaders are checked against `shader_nodes`, the caller's registry
    /// shared, or a stock OpenUSD install's nodes when there is none, with
    /// source assets anchored as the document locates its layers, as
    /// `shaderSourceRequests` lists them.
    ///
    /// OpenUSD: `UsdValidationContext::Validate`.
    ///
    /// # Errors
    ///
    /// `validation.unknown_validator` for a name no validator has,
    /// `argument.invalid` for times that are empty or not finite, and
    /// `path.invalid` and `prim.not_found` for `path`.
    ///
    /// [`StageDocument::package_checks`]: layerstack_io::StageDocument::package_checks
    pub(crate) fn validate(
        &self,
        validators: &[String],
        keywords: &[String],
        path: Option<&str>,
        subtree: bool,
        times: Option<&[f64]>,
        shader_nodes: Option<Arc<ShaderNodeRegistry>>,
    ) -> Result<Wire, Error> {
        let mut rules = Vec::new();
        let mut packages = Vec::new();
        for name in validators {
            match PackageRule::named(name) {
                Some(rule) => packages.push(rule),
                None => rules.push(rule(name)?),
            }
        }
        packages.extend(PackageRule::ALL.into_iter().filter(|rule| {
            (validators.is_empty() && keywords.is_empty())
                || keywords
                    .iter()
                    .any(|keyword| rule.keywords().contains(&&**keyword))
        }));
        rules.extend(
            ValidationContext::builtins()
                .iter()
                .copied()
                .filter(|rule| {
                    (validators.is_empty() && keywords.is_empty())
                        || keywords.iter().any(|keyword| rule.has_keyword(keyword))
                }),
        );
        let scope = match path {
            None => ValidationScope::Stage,
            Some(path) => {
                let prim = self.existing_prim(path)?.path();
                if subtree {
                    ValidationScope::Subtree(prim)
                } else {
                    ValidationScope::Prim(prim)
                }
            }
        };
        let times: Vec<Time> = match times {
            None => vec![Time::Default],
            // The wrapper sends the default time as NaN.
            Some(times) => times
                .iter()
                .map(|&code| {
                    if code.is_nan() {
                        Time::Default
                    } else {
                        Time::at(code)
                    }
                })
                .collect(),
        };
        if times.is_empty()
            || times
                .iter()
                .any(|time| matches!(time, Time::At { code, .. } if !code.is_finite()))
        {
            return Err(invalid_times());
        }
        // Only `ShaderSdrCompliance` reads the nodes: the stock ones are
        // built for a run that has it.
        let reads_nodes = rules.contains(&BuiltinRule::ShaderSdrCompliance);
        let mut context = ValidationContext::new(rules);
        if let Some(nodes) = shader_nodes {
            context = context.with_shader_nodes(nodes);
        } else if reads_nodes {
            context = context.with_shader_nodes(Arc::new(ShaderNodeRegistry::openusd()));
        }
        // Package rules check the stage's files, so a prim or subtree run
        // runs none and reads nothing.
        if scope == ValidationScope::Stage && !packages.is_empty() {
            for validator in self.document().package_checks(&packages).validators() {
                context
                    .add_validator(validator)
                    .expect("package rules have distinct identifiers no built-in rule has");
            }
        }
        let scene = self.scene();
        let store = self.document().store();
        let report = context
            .validate_with_resolver(&scene, scope, &times, &self.document().layer_locations())
            .map_err(|error| match error {
                ValidationError::InvalidTimes => invalid_times(),
                error => Error::new("prim.not_found", error.display(store).to_string()),
            })?;
        let problems = report
            .problems
            .iter()
            .map(|problem| {
                let fixers = context
                    .fixers(problem)
                    .into_iter()
                    .filter(|fixer| context.can_fix(problem, &fixer.name, &scene))
                    .map(|fixer| Wire::text(&*fixer.name))
                    .collect();
                Wire::List(vec![
                    Wire::text(problem.rule.identifier()),
                    Wire::text(problem.code()),
                    Wire::Text(problem.identifier()),
                    Wire::text(severity_name(problem.severity)),
                    site_record(store, &problem.site),
                    Wire::List(
                        problem
                            .related
                            .iter()
                            .map(|site| site_record(store, site))
                            .collect(),
                    ),
                    match problem.time {
                        Some(Time::At { code, .. }) => Wire::Number(code),
                        _ => Wire::Null,
                    },
                    Wire::Text(problem.display(store).to_string()),
                    Wire::List(fixers),
                    shader_source_record(&problem.kind),
                ])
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
                        "the validator's schema type names no schema the stage knows",
                    ),
                    _ => ("Failed", "the validator did not complete"),
                };
                Wire::List(vec![
                    Wire::text(failure.rule.identifier()),
                    Wire::text(code),
                    Wire::text(message),
                ])
            })
            .collect();
        Ok(Wire::List(vec![
            Wire::Bool(report.is_valid()),
            Wire::List(problems),
            Wire::List(failures),
        ]))
    }
}

fn invalid_times() -> Error {
    Error::new(
        "argument.invalid",
        "the times are empty or one is not finite",
    )
}

/// A `fixValidationProblem` edit, prepared: the context with the
/// problem's validator, the problem found again, and the fixer's name.
#[derive(Debug)]
pub(crate) struct PreparedFix {
    context: ValidationContext,
    problem: ValidationProblem,
    fixer: String,
}

/// Finds the problem of `validator` with `code` at `path` (a prim or
/// property path, `/` for the stage or a spec site) and, when given, at
/// the spec `spec` (its site's spec path, variant selections included)
/// again, by validating its prim at the default time. The spec tells a
/// problem authored in one variant from the same problem authored in
/// another once the selection changes.
///
/// # Errors
///
/// `validation.unknown_validator`, `path.invalid`, and
/// `validation.no_problem` when the validator finds no such problem
/// there now.
pub(crate) fn prepare_fix(
    scene: &Scene<'_>,
    store: &InMemoryStore,
    path: &str,
    spec: Option<&str>,
    validator: &str,
    code: &str,
    fixer: &str,
) -> Result<PreparedFix, Error> {
    let context = ValidationContext::new([rule(validator)?]);
    let (prim, property) = if path == "/" {
        (None, None)
    } else if path.contains('.') {
        let property = store
            .try_property_path(path)
            .map_err(|error| Error::new("path.invalid", error.to_string()))?;
        (Some(property.prim_path()), Some(property.property()))
    } else {
        let prim = store
            .try_path(path)
            .map_err(|error| Error::new("path.invalid", error.to_string()))?;
        (Some(prim), None)
    };
    let no_problem = || {
        Error::new(
            "validation.no_problem",
            alloc::format!("`{validator}` reports no `{code}` problem here now"),
        )
    };
    let scope = match prim {
        Some(prim) if scene.view().prim(prim).is_some() => ValidationScope::Prim(prim),
        Some(_) => return Err(no_problem()),
        None => ValidationScope::Stage,
    };
    let report = context
        .validate(scene, scope, &[Time::Default])
        .map_err(|_| no_problem())?;
    let problem = report
        .problems
        .into_iter()
        .find(|problem| {
            problem.code() == code
                && problem.site.prim == prim
                && problem.site.property == property
                && spec.is_none_or(|spec| {
                    problem
                        .site
                        .source
                        .as_ref()
                        .and_then(|source| source.spec.as_ref())
                        .is_some_and(|found| found.display(store.paths(), store.tokens()) == spec)
                })
        })
        .ok_or_else(no_problem)?;
    Ok(PreparedFix {
        context,
        problem,
        fixer: fixer.to_string(),
    })
}

/// Collects a prepared fix's edits through the batch's schema edit.
pub(crate) fn author_fix(edit: &mut SchemaEdit<'_>, fix: &PreparedFix) -> Result<(), FixError> {
    fix.context.fix(&fix.problem, &fix.fixer, edit)
}

/// A fix's refusal as an error: `validation.unknown_fixer`,
/// `validation.fix_not_applicable`, or the schema refusal of what it
/// authors.
pub(crate) fn fix_error(error: FixError, store: &InMemoryStore) -> Error {
    let code = match error {
        // As the `applyAPI` edit refuses it: `schema.cannot_edit` beneath
        // an instance, `schema.cannot_apply` otherwise.
        FixError::ApplySchema(refusal) => {
            return crate::schema_edit::Refusal::Apply(refusal).into_error(store);
        }
        FixError::UnknownFixer(_) => "validation.unknown_fixer",
        FixError::NotApplicable => "validation.fix_not_applicable",
        _ => "validation.fix_failed",
    };
    Error::new(code, error.display(store).to_string())
}

#[cfg(test)]
mod tests {
    use alloc::{string::String, vec, vec::Vec};

    use crate::edit::EditBatch;
    use crate::schemas::tests::{SHADED, open, show};
    use crate::wire::Wire;

    use super::*;

    const BINDING: &str = "usdShadeValidators:MaterialBindingApiAppliedValidator";

    fn problems(wire: &Wire) -> &[Wire] {
        let Wire::List(report) = wire else {
            panic!("a report")
        };
        let Wire::List(problems) = &report[1] else {
            panic!("problems")
        };
        problems
    }

    #[test]
    fn an_editor_lists_the_validators_it_can_run() {
        let record = show(&validators_record());
        assert!(record.contains(
            "[usdShadeValidators:MaterialBindingApiAppliedValidator, MaterialBindingApi, "
        ));
        assert!(record.contains(
            "[[ApplyMaterialBindingAPI, Applies the MaterialBindingAPI to the prim., \
             MissingMaterialBindingAPI, []]]"
        ));
        assert!(record.contains("[UsdGeomValidators, UsdGeomSubset], [GeomSubset], prim"));
        assert!(record.contains(
            "[usdUtilsValidators:MissingReferenceValidator, MissingReferenceValidator, "
        ));
    }

    #[test]
    fn an_editor_finds_the_files_a_stage_is_missing() {
        let mut stage =
            open("#usda 1.0\ndef \"Root\" (\n    references = @missing.usda@\n)\n{\n}\n");
        // Until the host confirms the file absent, it may yet be supplied.
        stage.js_confirm_absent("missing.usda");
        let report = stage
            .validate(&[], &["UsdUtilsValidators".into()], None, false, None, None)
            .unwrap();
        let [problem] = problems(&report) else {
            panic!("one problem: {}", show(&report))
        };
        let shown = show(problem);
        assert!(
            shown.starts_with(
                "[usdUtilsValidators:MissingReferenceValidator, UnresolvableDependency, \
                 usdUtilsValidators:MissingReferenceValidator.UnresolvableDependency, error, \
                 [null, null, "
            ),
            "{shown}"
        );
        assert!(
            shown.contains("Found unresolvable external dependency 'missing.usda'."),
            "{shown}"
        );
    }

    #[test]
    fn an_editor_validates_and_fixes_a_binding_without_its_api() {
        let mut stage = open(SHADED);
        let report = stage
            .validate(&[BINDING.into()], &[], None, false, None, None)
            .unwrap();
        let [problem] = problems(&report) else {
            panic!("one problem: {}", show(&report))
        };
        let root = stage.document().stage().stage().root_layer().unwrap();
        let shown = show(problem);
        assert!(
            shown.starts_with(&alloc::format!(
                "[usdShadeValidators:MaterialBindingApiAppliedValidator, MissingMaterialBindingAPI, \
                 usdShadeValidators:MaterialBindingApiAppliedValidator.MissingMaterialBindingAPI, \
                 error, [/World/Lamp, null, {}, /World/Lamp], [], null, ",
                root.0
            )),
            "{shown}"
        );
        assert!(
            shown.ends_with(", [ApplyMaterialBindingAPI], null]"),
            "{shown}"
        );
        // The same through its keyword, and scoped to the prim.
        let keyword = stage
            .validate(
                &[],
                &["UsdShadeValidators".into()],
                Some("/World/Lamp"),
                false,
                None,
                None,
            )
            .unwrap();
        assert!(problems(&keyword).iter().any(|p| show(p) == shown));

        let mut batch = EditBatch::new();
        batch.fix_validation_problem(
            "/World/Lamp".into(),
            None,
            BINDING.into(),
            "MissingMaterialBindingAPI".into(),
            "ApplyMaterialBindingAPI".into(),
        );
        stage.apply(root.0, &mut batch).unwrap();
        let after = stage
            .validate(&[BINDING.into()], &[], None, false, None, None)
            .unwrap();
        assert_eq!(show(&after), "[true, [], []]");
        // The problem is gone, so fixing it again finds nothing.
        let mut batch = EditBatch::new();
        batch.fix_validation_problem(
            "/World/Lamp".into(),
            None,
            BINDING.into(),
            "MissingMaterialBindingAPI".into(),
            "ApplyMaterialBindingAPI".into(),
        );
        assert_eq!(
            stage.apply(root.0, &mut batch).unwrap_err().code,
            "validation.no_problem"
        );
    }

    /// A fix for `path` at `spec` of the binding validator.
    fn fix(path: &str, spec: Option<&str>) -> EditBatch {
        let mut batch = EditBatch::new();
        batch.fix_validation_problem(
            path.into(),
            spec.map(Into::into),
            BINDING.into(),
            "MissingMaterialBindingAPI".into(),
            "ApplyMaterialBindingAPI".into(),
        );
        batch
    }

    fn root(stage: &Stage) -> u64 {
        stage.document().stage().stage().root_layer().unwrap().0
    }

    /// A fix saved for the problem authored in one variant refuses once
    /// the problem comes from another, and authors nothing there.
    #[test]
    fn a_fix_names_the_spec_its_problem_was_authored_in() {
        let mut stage = open(
            "#usda 1.0\ndef Material \"Look\"\n{\n}\ndef Xform \"World\" (\n    \
             variants = {\n        string model = \"a\"\n    }\n    \
             prepend variantSets = \"model\"\n)\n{\n    variantSet \"model\" = {\n        \
             \"a\" {\n            def Xform \"Bound\"\n            {\n                \
             rel material:binding = </Look>\n            }\n        }\n        \
             \"b\" {\n            def Xform \"Bound\"\n            {\n                \
             rel material:binding = </Look>\n            }\n        }\n    }\n}\n",
        );
        let report = stage
            .validate(&[BINDING.into()], &[], None, false, None, None)
            .unwrap();
        let [problem] = problems(&report) else {
            panic!("one problem: {}", show(&report))
        };
        assert!(
            show(problem).contains("/World{model=a}Bound]"),
            "{}",
            show(problem)
        );
        let root = root(&stage);
        let mut select = EditBatch::new();
        select.set_variant_selection("/World".into(), "model".into(), Some("b".into()));
        stage.apply(root, &mut select).unwrap();
        assert_eq!(
            stage
                .apply(root, &mut fix("/World/Bound", Some("/World{model=a}Bound")))
                .unwrap_err()
                .code,
            "validation.no_problem"
        );
        assert_eq!(
            problems(
                &stage
                    .validate(&[BINDING.into()], &[], None, false, None, None)
                    .unwrap()
            )
            .len(),
            1,
            "variant b is untouched"
        );
        stage
            .apply(root, &mut fix("/World/Bound", Some("/World{model=b}Bound")))
            .unwrap();
    }

    /// An instance proxy offers the fixer, as OpenUSD's `CanApplyFix`
    /// does, and applying it refuses as `applyAPI` there does.
    #[test]
    fn a_fix_beneath_an_instance_refuses_as_apply_api_does() {
        let mut stage = open(
            "#usda 1.0\ndef Material \"Look\"\n{\n}\ndef Xform \"Source\"\n{\n    \
             def Xform \"Bound\"\n    {\n        rel material:binding = </Look>\n    }\n}\n\
             def Xform \"Instance\" (\n    instanceable = true\n    references = </Source>\n)\n\
             {\n}\n",
        );
        let report = stage
            .validate(
                &[BINDING.into()],
                &[],
                Some("/Instance/Bound"),
                false,
                None,
                None,
            )
            .unwrap();
        let [problem] = problems(&report) else {
            panic!("one problem: {}", show(&report))
        };
        assert!(show(problem).ends_with(", [ApplyMaterialBindingAPI], null]"));
        let root = root(&stage);
        assert_eq!(
            stage
                .apply(root, &mut fix("/Instance/Bound", None))
                .unwrap_err()
                .code,
            "schema.cannot_edit"
        );
    }

    /// A fix sees the stage as the apply begins, so it may not follow
    /// another edit of the apply.
    #[test]
    fn a_fix_comes_before_the_other_edits_of_its_apply() {
        let mut stage = open(SHADED);
        let root = root(&stage);
        let mut batch = EditBatch::new();
        batch.remove_property("/World/Lamp.material:binding".into());
        let mut after = fix("/World/Lamp", None);
        batch.edits.append(&mut after.edits);
        assert_eq!(
            stage.apply(root, &mut batch).unwrap_err().code,
            "validation.fix_after_edit"
        );
        let mut batch = fix("/World/Lamp", None);
        batch.remove_property("/World/Lamp.material:binding".into());
        stage.apply(root, &mut batch).unwrap();
    }

    #[test]
    fn requests_name_what_they_cannot_run() {
        let stage = open(SHADED);
        let codes: Vec<String> = [
            stage.validate(&["nothing:Here".into()], &[], None, false, None, None),
            stage.validate(&[], &[], Some("/Nowhere"), false, None, None),
            stage.validate(&[], &[], None, false, Some(&[f64::INFINITY]), None),
        ]
        .into_iter()
        .map(|result| result.unwrap_err().code.to_string())
        .collect();
        assert_eq!(
            codes,
            vec![
                "validation.unknown_validator",
                "prim.not_found",
                "argument.invalid"
            ]
        );
    }

    /// Package validators run on the whole stage alone, and read the
    /// host's files without releasing them: the payload the stage has not
    /// loaded stays supplied.
    #[test]
    fn package_validators_leave_the_hosts_files_supplied() {
        use crate::stage::SessionLayer;
        use layerstack::{CompositionLimits, PayloadRule};
        let mut stage = Stage::open_with_provenance(
            "scene.usda",
            b"#usda 1.0\ndef \"Root\" (\n    payload = @part.usda@</Part>\n)\n{\n}\n".to_vec(),
            false,
            SessionLayer::None,
            CompositionLimits::default(),
            false,
            &[],
            &[("/".into(), PayloadRule::None)],
        )
        .unwrap();
        stage.js_supply("part.usda", b"#usda 1.0\ndef \"Part\"\n{\n}\n".to_vec());
        let before = stage.released_bytes();
        for path in [Some("/Root"), None] {
            let report = stage
                .validate(&[], &["UsdUtilsValidators".into()], path, false, None, None)
                .unwrap();
            assert_eq!(show(&report), "[true, [], []]");
        }
        assert_eq!(stage.released_bytes(), before);
    }

    /// A package validator named without its plugin runs; one whose file
    /// the host has not supplied reports that it could not complete.
    #[test]
    fn package_validators_say_what_they_wait_for() {
        let stage = open("#usda 1.0\ndef \"Root\" (\n    references = @part.usda@\n)\n{\n}\n");
        let report = stage
            .validate(
                &["MissingReferenceValidator".into()],
                &[],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let shown = show(&report);
        assert!(
            shown.starts_with(
                "[false, [], [[usdUtilsValidators:MissingReferenceValidator, \
                 DependencyUnavailable, "
            ),
            "{shown}"
        );
    }
}

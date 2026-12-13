// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{
    deps,
    query::{self, Arguments, Record},
    stage::{self, Document, QueryError},
};
use std::{collections::BTreeSet, ffi::OsString, io::Write};

use layerstack::{
    AssetResolveError, CompositionError, LayerId, OpinionRole, Path, PathId, PrimPredicate,
    PropertyPath, SpecPath, Time,
};
use layerstack_io::{ImportPolicy, usdz::ImportDiagnostic, validation::PackageRule};
use layerstack_schemas::{
    Scene,
    sdr::ShaderImplementation,
    subset::MeshTopologyError,
    usd_geom::Mesh,
    validation::{
        BuiltinRule, ExecutionFailure, RuleTimeDomain, ValidationContext,
        ValidationExecutionFailure, ValidationProblem, ValidationProblemKind, ValidationScope,
        ValidationSite, ValidatorId, ValidatorTarget,
    },
};

mod fix;
mod rules;
mod shaders;

use rules::{Rule, time_domain};

const HELP: &str = "\
Usage: layerstack check [--json] [--rule NAME|ID]... [--keyword WORD]... [--time N]... [OPTIONS] STAGE
       layerstack check [--json] --list-rules [--rule NAME|ID]... [--keyword WORD]...
       layerstack check [--json] --fix NAME --rule NAME|ID --prim PATH [--in-place] STAGE

Default rules: Assets, CompositionErrors, MeshTopology.
--all                 Run every available validator for the selected scope.
--rule NAME|ID        Select a validator by its short name or full identifier.
--keyword WORD        Include every validator with this catalog keyword.
--list-rules          Show rule metadata and available fixers.
--prim PATH           Check one composed prim. Add --subtree to include descendants.
--time N              Check a finite stage time. Repeat for multiple times (default time otherwise).
--shader-defs FILE    Extend stock shader definitions with a USD or MaterialX definition file.
--strict              Treat warnings as failures.
--fix NAME            Preview a fixer for one current finding. --in-place saves to the root layer.

Exit status: 0 no errors (warnings or unchecked uses may remain), 1 errors
or strict-mode warnings, 2 invalid invocation or incomplete check.
";

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<u8, String> {
    query::run_report(
        args,
        out,
        HELP,
        &[
            "--time",
            "--rule",
            "--keyword",
            "--prim",
            "--shader-defs",
            "--fix",
        ],
        &[
            "--list-rules",
            "--all",
            "--subtree",
            "--strict",
            "--in-place",
        ],
        check,
        |out, records, json| {
            query::report(out, records, json)?;
            Ok(status(records))
        },
    )
}

fn check(args: Arguments) -> Result<Vec<Record>, QueryError> {
    if args.switch("--list-rules") {
        return rules::catalog(&args);
    }
    let [root] = args.positional.as_slice() else {
        return Err(QueryError(
            "usage",
            "expected STAGE. See 'check --help'".into(),
        ));
    };
    if args.option("--fix")?.is_some() || args.switch("--in-place") {
        return fix::run(&args, root);
    }
    let prim = args.option("--prim")?;
    if args.switch("--subtree") && prim.is_none() {
        return Err(QueryError("usage", "--subtree requires --prim PATH".into()));
    }
    let selected = rules::select(&args, false)?;
    let assets = selected.contains(&Rule::Assets);
    let rules: Vec<_> = selected
        .iter()
        .filter_map(|rule| match rule {
            Rule::Scene(rule) => Some(*rule),
            _ => None,
        })
        .collect();
    let packages: Vec<PackageRule> = selected
        .iter()
        .filter_map(|rule| match rule {
            Rule::Package(rule) => Some(*rule),
            _ => None,
        })
        .collect();
    if args.options.iter().any(|(flag, _)| flag == "--time")
        && !rules
            .iter()
            .any(|rule| rule.time_domain() == RuleTimeDomain::RequestedTimes)
    {
        return Err(QueryError(
            "usage",
            "--time requires a rule that evaluates requested times".into(),
        ));
    }
    let times = requested_times(&args)?;
    let mesh = rules.contains(&BuiltinRule::MeshTopology);
    let definitions: Vec<_> = args
        .options
        .iter()
        .filter_map(|(flag, value)| (flag == "--shader-defs").then_some(value.as_str()))
        .collect();
    let checks_shaders = rules.contains(&BuiltinRule::ShaderSdrCompliance);
    if !definitions.is_empty() && !checks_shaders {
        return Err(QueryError(
            "usage",
            "--shader-defs requires ShaderSdrCompliance".into(),
        ));
    }
    let mut options = stage::schema_options();
    if !packages.is_empty() {
        // AOUSD Core §16.4. Package validators must see members that strict
        // USDZ import would otherwise reject (OpenUSD usdUtilsValidators).
        options.loading.import_policy = ImportPolicy::AllowRecovery;
    }
    let mut doc = if assets {
        deps::open(root, options)?
    } else {
        stage::open_document(root, options)?
    };
    let mut records = if assets {
        check_assets(root, &doc)?
    } else {
        Vec::new()
    };

    let scope = match prim {
        None => ValidationScope::Stage,
        Some(path) => {
            let prim = doc.view().prim(path).ok_or_else(|| {
                QueryError(
                    "missing_prim",
                    format!("{root}: no composed prim at {path}"),
                )
            })?;
            if args.switch("--subtree") {
                ValidationScope::Subtree(prim.path())
            } else {
                ValidationScope::Prim(prim.path())
            }
        }
    };
    let mut skip_tokens = false;
    if rules.contains(&BuiltinRule::AllowedTokens)
        && times != [Time::Default]
        && let Err(error) = stage::load_clip_values(&mut doc)
    {
        skip_tokens = true;
        records.push(Record {
            kind: "validationFailure",
            fields: vec![
                ("validator", BuiltinRule::AllowedTokens.identifier().into()),
                ("status", "failed".into()),
                ("code", "clipResolution".into()),
                ("message", error.1),
            ],
        });
    }

    let (complete, partial) = if mesh {
        prepare_mesh_times(&mut doc, scope, &times, &mut records)
    } else {
        (Vec::new(), Vec::new())
    };
    let split_mesh = mesh && complete != times;
    let mut context = ValidationContext::new(rules.iter().copied().filter(|rule| {
        !(split_mesh && *rule == BuiltinRule::MeshTopology
            || skip_tokens && *rule == BuiltinRule::AllowedTokens)
    }));
    if checks_shaders {
        context = context.with_shader_nodes(shaders::registry(&doc, &definitions)?);
    }
    if !packages.is_empty() {
        for validator in doc.package_checks(&packages).validators() {
            context
                .add_validator(validator)
                .map_err(|e| QueryError("validation", e.to_string()))?;
        }
    }
    let mut work = Work::default();
    validate(&doc, &context, scope, &times, &mut records, &mut work)?;
    if split_mesh {
        let mesh_context = ValidationContext::new([BuiltinRule::MeshTopology]);
        if !complete.is_empty() {
            validate(
                &doc,
                &mesh_context,
                scope,
                &complete,
                &mut records,
                &mut work,
            )?;
        }
        for (prim, time) in partial {
            validate(
                &doc,
                &mesh_context,
                ValidationScope::Prim(prim),
                &[time],
                &mut records,
                &mut work,
            )?;
        }
    }

    records.sort_unstable_by(|a, b| a.kind.cmp(b.kind).then(a.fields.cmp(&b.fields)));
    records.dedup_by(|a, b| a.kind == b.kind && a.fields == b.fields);
    let mut fields = vec![("stage", root.clone())];
    if mesh {
        fields.push(if times == [Time::Default] {
            ("meshTime", "default".into())
        } else {
            ("meshTimes", time_list(&times))
        });
    }
    fields.extend([
        ("meshEvaluations", work.mesh.to_string()),
        (
            "errors",
            count(&records, |s| matches!(s, "missing" | "error")).to_string(),
        ),
        ("incomplete", count(&records, |s| s == "failed").to_string()),
        (
            "unchecked",
            count(&records, |s| s == "unchecked").to_string(),
        ),
    ]);
    if mesh && complete.len() != times.len() {
        fields.push(("meshFullyEvaluatedTimes", time_list(&complete)));
    }
    if assets {
        fields.push(("assetCoverage", "allAuthoredVariantsInLoadedLayers".into()));
    }
    fields.extend([
        (
            "rules",
            selected
                .iter()
                .map(|rule| rule.name())
                .collect::<Vec<_>>()
                .join(","),
        ),
        ("validatorInvocations", work.invocations.to_string()),
        ("warnings", count(&records, |s| s == "warning").to_string()),
        ("info", count(&records, |s| s == "info").to_string()),
    ]);
    if args.switch("--strict") {
        fields.push(("strict", "true".into()));
    }
    if let Some(path) = prim {
        fields.push(("path", path.into()));
        fields.push((
            "scope",
            if args.switch("--subtree") {
                "subtree"
            } else {
                "prim"
            }
            .into(),
        ));
    }
    if rules
        .iter()
        .any(|rule| rule.time_domain() == RuleTimeDomain::RequestedTimes)
    {
        fields.push((
            "requestedTimes",
            if times == [Time::Default] {
                "default".into()
            } else {
                time_list(&times)
            },
        ));
    }
    records.insert(
        0,
        Record {
            kind: "check",
            fields,
        },
    );
    Ok(records)
}

#[derive(Default)]
struct Work {
    mesh: usize,
    invocations: usize,
}

fn validate(
    doc: &Document,
    context: &ValidationContext,
    scope: ValidationScope,
    times: &[Time],
    records: &mut Vec<Record>,
    work: &mut Work,
) -> Result<(), QueryError> {
    if context.validators().next().is_none() {
        return Ok(());
    }
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let validation = context
        .validate_with_resolver(&scene, scope, times, &doc.layer_locations())
        .map_err(|e| QueryError("validation", e.display(doc.store()).to_string()))?;
    work.mesh += validation.work.mesh_time_evaluations;
    work.invocations += validation.work.rule_invocations;
    for problem in &validation.problems {
        let Some(mut record) = finding(doc, problem) else {
            continue;
        };
        let fixers = context
            .fixers(problem)
            .into_iter()
            .filter(|fixer| context.can_fix(problem, &fixer.name, &scene))
            .map(|fixer| fixer.name.to_string())
            .collect::<Vec<_>>();
        if !fixers.is_empty() {
            record.fields.push(("fixers", fixers.join(",")));
        }
        if !problem.related.is_empty() {
            let id = records.len().to_string();
            record.fields.push(("finding", id.clone()));
            for (index, site) in problem.related.iter().enumerate() {
                let mut fields = vec![("finding", id.clone()), ("index", index.to_string())];
                site_fields(doc, site, &mut fields);
                records.push(Record {
                    kind: "relatedSite",
                    fields,
                });
            }
        }
        records.push(record);
    }
    records.extend(
        validation
            .failures
            .iter()
            .map(|failure| failure_record(doc, failure)),
    );
    Ok(())
}

fn failure_record(doc: &Document, failure: &ValidationExecutionFailure) -> Record {
    let (code, message) = match &failure.failure {
        ExecutionFailure::Validator(error) => (&*error.code, error.message.to_string()),
        ExecutionFailure::UnknownSchemaType(schema) => {
            ("UnknownSchemaType", format!("unknown schema type {schema}"))
        }
        ExecutionFailure::NonFiniteTime => {
            ("NonFiniteTime", "the finding time was not finite".into())
        }
        _ => ("Failed", "the validator could not complete".into()),
    };
    let mut fields = vec![
        ("validator", failure.rule.identifier().into()),
        ("status", "failed".into()),
        ("code", code.into()),
        ("message", message),
    ];
    match failure.target {
        ValidatorTarget::Prim(prim) => {
            fields.push((
                "path",
                doc.store().paths().display(prim, doc.store().tokens()),
            ));
        }
        ValidatorTarget::Layer(layer) => {
            add_source(doc, &mut fields, layer, None, ("layer", "spec"));
        }
        _ => {}
    }
    Record {
        kind: "validationFailure",
        fields,
    }
}

fn check_assets(root: &str, doc: &Document) -> Result<Vec<Record>, QueryError> {
    let mut records = deps::inventory(
        doc,
        root,
        deps::Inventory::Findings,
        deps::Filter::default(),
    )?;
    let reported: BTreeSet<_> = records
        .iter()
        .filter(|row| matches!(row.get("status"), Some("missing" | "failed")))
        .filter_map(|row| Some((row.get("layer")?, row.get("asset")?)))
        .collect();
    let mut unmatched = Vec::new();
    for failure in &doc.load_report().asset_failures {
        let layer = failure
            .anchor
            .and_then(|id| doc.identifier(id))
            .unwrap_or(root);
        if !reported.contains(&(layer, &failure.asset_path)) {
            unmatched.push(Record {
                kind: "assetLoad",
                fields: vec![
                    ("layer", layer.into()),
                    ("asset", failure.asset_path.clone()),
                    (
                        "status",
                        if failure.is_missing() {
                            "missing"
                        } else {
                            "failed"
                        }
                        .into(),
                    ),
                    ("message", failure.to_string()),
                ],
            });
        }
    }
    records.extend(unmatched);
    // Strict import accepts missing package dependencies, retaining their
    // resolver diagnostics even when the affected variant is unselected.
    for diagnostic in &doc.load_report().diagnostics {
        if diagnostic.diagnostic.is_error() {
            let status = match &diagnostic.diagnostic {
                ImportDiagnostic::AssetResolve {
                    error: AssetResolveError::NotFound,
                    ..
                } => "missing",
                _ => "failed",
            };
            records.push(Record {
                kind: "assetLoad",
                fields: vec![
                    (
                        "layer",
                        doc.identifier(diagnostic.layer).unwrap_or(root).into(),
                    ),
                    ("member", diagnostic.member.to_string()),
                    ("status", status.into()),
                    ("message", diagnostic.diagnostic.to_string()),
                ],
            });
        }
    }
    Ok(records)
}

fn requested_times(args: &Arguments) -> Result<Vec<Time>, QueryError> {
    let mut codes = Vec::new();
    for (_, value) in args.options.iter().filter(|(flag, _)| flag == "--time") {
        let code = value
            .parse::<f64>()
            .ok()
            .filter(|code| code.is_finite())
            .ok_or_else(|| {
                QueryError("invalid_time", "--time expects a finite stage time".into())
            })?;
        codes.push(if code == 0.0 { 0.0 } else { code });
    }
    if codes.is_empty() {
        return Ok(vec![Time::Default]);
    }
    codes.sort_unstable_by(f64::total_cmp);
    codes.dedup();
    Ok(codes.into_iter().map(Time::at).collect())
}

fn time_label(time: Time) -> String {
    match time {
        Time::Default => "default".into(),
        Time::At { code, .. } => code.to_string(),
    }
}

fn time_list(times: &[Time]) -> String {
    times
        .iter()
        .copied()
        .map(time_label)
        .collect::<Vec<_>>()
        .join(",")
}

fn prepare_mesh_times(
    doc: &mut Document,
    scope: ValidationScope,
    times: &[Time],
    records: &mut Vec<Record>,
) -> (Vec<Time>, Vec<(PathId, Time)>) {
    if times == [Time::Default] {
        return (times.to_vec(), Vec::new());
    }
    let meshes = mesh_properties(doc, scope);
    let mut complete = Vec::new();
    let mut partial = Vec::new();
    let mut ready = Vec::new();
    for &time in times {
        ready.clear();
        for (prim, properties) in &meshes {
            let mut failed = false;
            for &property in properties {
                if let Err(message) = stage::prepare_clip_value(doc, property, time) {
                    failed = true;
                    let store = doc.store();
                    records.push(Record {
                        kind: "meshTopology",
                        fields: vec![
                            ("path", store.paths().display(*prim, store.tokens())),
                            ("status", "failed".into()),
                            ("time", time_label(time)),
                            ("code", "clipResolution".into()),
                            ("property", property.display(store.paths(), store.tokens())),
                            ("message", message),
                        ],
                    });
                }
            }
            if !failed {
                ready.push((*prim, time));
            }
        }
        if ready.len() == meshes.len() {
            complete.push(time);
        } else {
            partial.extend_from_slice(&ready);
        }
    }
    (complete, partial)
}

fn mesh_properties(doc: &Document, scope: ValidationScope) -> Vec<(PathId, Vec<PropertyPath>)> {
    let store = doc.store();
    let scene = Scene::new(doc.stage().stage(), store);
    let mesh = |prim| {
        let mesh = Mesh::get(&scene, prim)?;
        let properties = [COUNTS, INDICES, POINTS]
            .into_iter()
            .filter_map(|input| mesh.property_path(input.name))
            .filter(|&property| doc.view().attribute(property).is_some())
            .collect();
        Some((prim, properties))
    };
    let root = match scope {
        ValidationScope::Prim(prim) => return mesh(prim).into_iter().collect(),
        ValidationScope::Subtree(prim) => Some(prim),
        _ => store.paths().lookup(&Path::root()),
    };
    // Match UsdValidationContext's prim selection, including instance proxies
    // (AOUSD Core §11.3). Prepare the same properties the mesh rule will read.
    let predicate = PrimPredicate {
        traverse_instance_proxies: true,
        ..PrimPredicate::DEFAULT
    };
    root.into_iter()
        .flat_map(|root| scene.stage().prim_range(root, store, predicate))
        .filter_map(mesh)
        .collect()
}

fn count(records: &[Record], include: impl Fn(&str) -> bool) -> usize {
    records
        .iter()
        .filter(|row| row.get("status").is_some_and(&include))
        .count()
}

fn status(records: &[Record]) -> u8 {
    if records
        .iter()
        .any(|row| row.get("status") == Some("failed"))
    {
        2
    } else {
        let strict = records.first().and_then(|row| row.get("strict")) == Some("true");
        u8::from(records.iter().any(|row| match row.get("status") {
            Some("error" | "missing") => true,
            Some("warning") => strict,
            _ => false,
        }))
    }
}

fn finding(doc: &Document, problem: &ValidationProblem) -> Option<Record> {
    let store = doc.store();
    let mut fields = Vec::new();
    if let Some(prim) = problem.site.prim {
        // The meshTopology record names the mesh. Its input fields below
        // identify the contributing arrays, including both clip endpoints.
        let property = problem
            .site
            .property
            .filter(|_| !matches!(problem.kind, ValidationProblemKind::MeshTopology(_)));
        let path = property.map_or_else(
            || store.paths().display(prim, store.tokens()),
            |property| PropertyPath::new(prim, property).display(store.paths(), store.tokens()),
        );
        fields.push(("path", path));
    }
    let kind = match &problem.kind {
        ValidationProblemKind::Composition(error) => {
            let status = if matches!(
                error,
                CompositionError::LimitExceeded(_) | CompositionError::MissingLayer(_)
            ) {
                "failed"
            } else {
                "error"
            };
            fields.push(("status", status.into()));
            fields.push(("code", error.code().into()));
            let source = match error {
                CompositionError::UnresolvedAsset(e) => {
                    Some((e.introducing_layer, Some(&e.introducing_spec)))
                }
                CompositionError::UnresolvedPrimPath(e) => e
                    .introducing_layer
                    .map(|layer| (layer, Some(&e.introducing_spec))),
                _ => problem
                    .site
                    .source
                    .as_ref()
                    .map(|source| (source.layer, source.spec.as_ref())),
            };
            if let Some((layer, spec)) = source {
                add_source(doc, &mut fields, layer, spec, ("layer", "spec"));
            }
            fields.push(("message", error.display(store).to_string()));
            "composition"
        }
        ValidationProblemKind::MeshTopology(error) => {
            fields.push((
                "status",
                if matches!(error, MeshTopologyError::Decode { .. }) {
                    "failed"
                } else {
                    "error"
                }
                .into(),
            ));
            let time = problem.time?;
            fields.push(("time", time_label(time)));
            let (code, inputs): (_, &[&Input]) = match error {
                MeshTopologyError::InvalidFaceCounts => ("invalidFaceCounts", &[&COUNTS]),
                MeshTopologyError::SizeMismatch => ("faceCountMismatch", &[&COUNTS, &INDICES]),
                MeshTopologyError::InvalidVertexIndex(index) => {
                    fields.push(("index", index.to_string()));
                    ("invalidVertexIndex", &[&INDICES, &POINTS])
                }
                MeshTopologyError::Decode { property, .. } => {
                    fields.push(("property", property.display(store.paths(), store.tokens())));
                    ("decode", &[&COUNTS, &INDICES, &POINTS])
                }
                _ => ("invalidMeshTopology", &[&COUNTS, &INDICES, &POINTS]),
            };
            fields.push(("code", code.into()));
            if let Some(prim) = problem.site.prim.and_then(|p| doc.view().prim(p)) {
                for input in inputs {
                    let Some(why) = prim.attribute(input.name).and_then(|a| a.explain(time)) else {
                        continue;
                    };
                    if let Some(clip) = why.clip {
                        if let Some(layer) = clip.lower.layer {
                            add_source(
                                doc,
                                &mut fields,
                                layer,
                                Some(&clip.lower.spec_path),
                                input.source_fields,
                            );
                        }
                        if clip.lower != clip.upper
                            && let Some(layer) = clip.upper.layer
                        {
                            add_source(
                                doc,
                                &mut fields,
                                layer,
                                Some(&clip.upper.spec_path),
                                input.upper_source_fields,
                            );
                        }
                    } else if let Some(opinion) = why.opinions.into_iter().find(|op| {
                        matches!(op.role, OpinionRole::Contributed(_) | OpinionRole::Block)
                    }) {
                        add_source(
                            doc,
                            &mut fields,
                            opinion.layer(),
                            Some(&opinion.spec_path()),
                            input.source_fields,
                        );
                    }
                }
            }
            fields.push(("message", error.display(store).to_string()));
            "meshTopology"
        }
        _ => {
            if let ValidatorId::Builtin(rule) = problem.rule {
                fields.push(("rule", rule.name().into()));
                fields.push(("timeDomain", time_domain(rule).into()));
            }
            fields.push(("status", problem.severity.name().into()));
            fields.push(("code", problem.code().into()));
            if let Some(time) = problem.time {
                fields.push(("time", time_label(time)));
            }
            if let Some(source) = &problem.site.source {
                add_source(
                    doc,
                    &mut fields,
                    source.layer,
                    source.spec.as_ref(),
                    ("layer", "spec"),
                );
            }
            if let ValidationProblemKind::UnregisteredShaderSource(request) = &problem.kind {
                shader_source_fields(request, &mut fields);
            }
            fields.push(("message", problem.display(store).to_string()));
            "validation"
        }
    };
    fields.extend([
        ("validator", problem.rule.identifier().into()),
        ("identifier", problem.identifier()),
        ("severity", problem.severity.name().into()),
    ]);
    Some(Record { kind, fields })
}

fn site_fields(doc: &Document, site: &ValidationSite, fields: &mut Vec<(&'static str, String)>) {
    let store = doc.store();
    if let Some(prim) = site.prim {
        let path = site.property.map_or_else(
            || store.paths().display(prim, store.tokens()),
            |property| PropertyPath::new(prim, property).display(store.paths(), store.tokens()),
        );
        fields.push(("path", path));
    }
    if let Some(source) = &site.source {
        add_source(
            doc,
            fields,
            source.layer,
            source.spec.as_ref(),
            ("layer", "spec"),
        );
    }
}

fn shader_source_fields(request: &ShaderImplementation, fields: &mut Vec<(&'static str, String)>) {
    match request {
        ShaderImplementation::Identifier(id) => fields.push(("shaderId", id.to_string())),
        ShaderImplementation::SourceAsset(request) => {
            fields.push(("shadingSystem", request.shading_system.to_string()));
            fields.push(("asset", request.asset.asset_path.clone()));
            if let Some(layer) = &request.authoring_layer {
                fields.push(("sourceLayer", layer.to_string()));
            }
            if let Some(identifier) = &request.anchored_identifier {
                fields.push(("sourceIdentifier", identifier.to_string()));
            }
            if let Some(name) = &request.sub_identifier {
                fields.push(("subIdentifier", name.to_string()));
            }
        }
        ShaderImplementation::SourceCode(request) => {
            fields.push(("shadingSystem", request.shading_system.to_string()));
        }
        _ => {}
    }
}

struct Input {
    name: &'static str,
    source_fields: (&'static str, &'static str),
    upper_source_fields: (&'static str, &'static str),
}

const COUNTS: Input = Input {
    name: "faceVertexCounts",
    source_fields: ("countsLayer", "countsSpec"),
    upper_source_fields: ("countsUpperLayer", "countsUpperSpec"),
};
const INDICES: Input = Input {
    name: "faceVertexIndices",
    source_fields: ("indicesLayer", "indicesSpec"),
    upper_source_fields: ("indicesUpperLayer", "indicesUpperSpec"),
};
const POINTS: Input = Input {
    name: "points",
    source_fields: ("pointsLayer", "pointsSpec"),
    upper_source_fields: ("pointsUpperLayer", "pointsUpperSpec"),
};

fn add_source(
    doc: &Document,
    fields: &mut Vec<(&'static str, String)>,
    layer: LayerId,
    spec: Option<&SpecPath>,
    (layer_field, spec_field): (&'static str, &'static str),
) {
    if let Some(identifier) = doc.identifier(layer) {
        fields.push((layer_field, identifier.into()));
    }
    if let Some(spec) = spec {
        fields.push((
            spec_field,
            spec.display(doc.store().paths(), doc.store().tokens()),
        ));
    }
}

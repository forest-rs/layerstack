// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{
    deps,
    query::{self, Arguments, Record},
    stage::{self, Document, QueryError},
};
use std::{collections::BTreeSet, ffi::OsString, io::Write};

use layerstack::{
    AssetResolveError, CompositionError, LayerId, OpinionRole, Path, PathId, PropertyPath,
    SpecPath, Time,
};
use layerstack_io::usdz::ImportDiagnostic;
use layerstack_schemas::{
    Scene,
    subset::MeshTopologyError,
    usd_geom::Mesh,
    validation::{
        BuiltinRule, RuleTimeDomain, ValidationContext, ValidationProblem, ValidationProblemKind,
        ValidationScope, ValidatorId,
    },
};

const HELP: &str = "\
Usage: layerstack check [--json] [--rule NAME]... [--time N]... STAGE
       layerstack check [--json] --list-rules

Default rules: Assets, CompositionErrors, MeshTopology. Repeat --rule to
select named rules. --list-rules includes each rule's time coverage.
Asset discovery visits all variant branches in the layers it can load.
With no --time, mesh checks use active composition at USD default time.
Repeat --time to check only the given finite stage time codes, with standard
USD interpolation. Unavailable clip inputs make the affected mesh and time incomplete.
Asset contents such as texture pixels are outside the check's scope.

Exit status: 0 no errors (unchecked uses may remain), 1 errors found,
2 invalid invocation or incomplete check.
";

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<u8, String> {
    query::run_report(
        args,
        out,
        HELP,
        &["--time", "--rule"],
        &["--list-rules"],
        check,
        |out, records, json| {
            query::report(out, records, json)?;
            Ok(status(records))
        },
    )
}

const DEFAULT_RULES: &[BuiltinRule] = &[BuiltinRule::CompositionErrors, BuiltinRule::MeshTopology];

fn check(args: Arguments) -> Result<Vec<Record>, QueryError> {
    if args.switch("--list-rules") {
        if !args.positional.is_empty() || !args.options.is_empty() {
            return Err(QueryError(
                "usage",
                "--list-rules takes no stage or rule options".into(),
            ));
        }
        return Ok(std::iter::once(rule_record("Assets", "structural", true))
            .chain(ValidationContext::builtins().iter().map(|&rule| {
                rule_record(
                    rule.name(),
                    time_domain(rule),
                    DEFAULT_RULES.contains(&rule),
                )
            }))
            .collect());
    }
    let [root] = args.positional.as_slice() else {
        return Err(QueryError(
            "usage",
            "expected STAGE. See 'check --help'".into(),
        ));
    };
    let (assets, rules) = selected_rules(&args)?;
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
    let options = stage::schema_options();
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

    if rules.contains(&BuiltinRule::AllowedTokens) && times != [Time::Default] {
        stage::load_clip_sources(&mut doc)?;
    }

    let (complete, partial) = if mesh {
        prepare_mesh_times(&mut doc, &times, &mut records)
    } else {
        (Vec::new(), Vec::new())
    };
    let scene = Scene::new(doc.stage().stage(), doc.store());

    let mut evaluations = if !mesh || complete == times {
        validate(
            &doc,
            &scene,
            rules.iter().copied(),
            ValidationScope::Stage,
            &times,
            &mut records,
        )?
    } else {
        // Other validators keep their requested time coverage when a clip
        // prevents an individual mesh evaluation.
        let mut work = validate(
            &doc,
            &scene,
            rules
                .iter()
                .copied()
                .filter(|rule| *rule != BuiltinRule::MeshTopology),
            ValidationScope::Stage,
            &times,
            &mut records,
        )?;
        if !complete.is_empty() {
            work += validate(
                &doc,
                &scene,
                [BuiltinRule::MeshTopology],
                ValidationScope::Stage,
                &complete,
                &mut records,
            )?;
        }
        work
    };
    for (prim, time) in partial {
        evaluations += validate(
            &doc,
            &scene,
            [BuiltinRule::MeshTopology],
            ValidationScope::Prim(prim),
            &[time],
            &mut records,
        )?;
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
        ("meshEvaluations", evaluations.to_string()),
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
    let mut covered = Vec::with_capacity(rules.len() + usize::from(assets));
    if assets {
        covered.push("Assets");
        fields.push(("assetCoverage", "allAuthoredVariantsInLoadedLayers".into()));
    }
    covered.extend(rules.iter().map(|rule| rule.name()));
    fields.push(("rules", covered.join(",")));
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

fn rule_record(name: &str, domain: &str, default: bool) -> Record {
    Record {
        kind: "rule",
        fields: vec![
            ("name", name.into()),
            ("timeDomain", domain.into()),
            ("default", default.to_string()),
        ],
    }
}

fn time_domain(rule: BuiltinRule) -> &'static str {
    match rule.time_domain() {
        RuleTimeDomain::Structural => "structural",
        RuleTimeDomain::RequestedTimes => "requestedTimes",
        RuleTimeDomain::AllSubsetSamples => "allSubsetSamples",
        _ => "authoredTimes",
    }
}

fn selected_rules(args: &Arguments) -> Result<(bool, Vec<BuiltinRule>), QueryError> {
    let mut names = args
        .options
        .iter()
        .filter(|(flag, _)| flag == "--rule")
        .peekable();
    if names.peek().is_none() {
        return Ok((true, DEFAULT_RULES.to_vec()));
    }
    let mut assets = false;
    let mut rules = BTreeSet::new();
    for (_, name) in names {
        if name == "Assets" {
            assets = true;
        } else {
            let rule = ValidationContext::builtins()
                .iter()
                .copied()
                .find(|rule| rule.name() == name)
                .ok_or_else(|| {
                    QueryError("unknown_rule", format!("{name}: see 'check --list-rules'"))
                })?;
            rules.insert(rule);
        }
    }
    Ok((assets, rules.into_iter().collect()))
}

fn validate(
    doc: &Document,
    scene: &Scene<'_>,
    rules: impl IntoIterator<Item = BuiltinRule>,
    scope: ValidationScope,
    times: &[Time],
    records: &mut Vec<Record>,
) -> Result<usize, QueryError> {
    let mut rules = rules.into_iter().peekable();
    if rules.peek().is_none() {
        return Ok(0);
    }
    let validation = ValidationContext::new(rules)
        .validate(scene, scope, times)
        .map_err(|e| QueryError("validation", e.to_string()))?;
    records.extend(
        validation
            .problems
            .iter()
            .filter_map(|problem| finding(doc, problem)),
    );
    Ok(validation.work.mesh_time_evaluations)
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
    times: &[Time],
    records: &mut Vec<Record>,
) -> (Vec<Time>, Vec<(PathId, Time)>) {
    if times == [Time::Default] {
        return (times.to_vec(), Vec::new());
    }
    let meshes = mesh_properties(doc);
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

fn mesh_properties(doc: &Document) -> Vec<(PathId, Vec<PropertyPath>)> {
    let store = doc.store();
    let scene = Scene::new(doc.stage().stage(), store);
    let Some(root) = store.paths().lookup(&Path::root()) else {
        return Vec::new();
    };
    scene
        .stage()
        .traverse(root)
        .filter_map(|prim| {
            let mesh = Mesh::get(&scene, prim)?;
            let properties = [COUNTS, INDICES, POINTS]
                .into_iter()
                .filter_map(|input| mesh.property_path(input.name))
                .filter(|&property| doc.view().attribute(property).is_some())
                .collect();
            Some((prim, properties))
        })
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
        u8::from(
            records
                .iter()
                .any(|row| matches!(row.get("status"), Some("error" | "missing"))),
        )
    }
}

fn finding(doc: &Document, problem: &ValidationProblem) -> Option<Record> {
    let store = doc.store();
    let mut fields = Vec::new();
    if let Some(prim) = problem.site.prim {
        let path = problem.site.property.map_or_else(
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
            fields.push(("status", "error".into()));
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
            fields.push(("message", problem.display(store).to_string()));
            "validation"
        }
    };
    Some(Record { kind, fields })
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

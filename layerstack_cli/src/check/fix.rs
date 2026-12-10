// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{
    Arguments, Document, QueryError, Record, Scene, Time, ValidationContext, ValidationScope,
    rules::Rule, stage,
};
use layerstack::PathId;
use layerstack_schemas::SchemaEdit;

pub(super) fn run(args: &Arguments, root: &str) -> Result<Vec<Record>, QueryError> {
    if args
        .options
        .iter()
        .any(|(flag, _)| !matches!(flag.as_str(), "--fix" | "--rule" | "--prim"))
        || args.switches.iter().any(|flag| flag != "--in-place")
    {
        return Err(usage());
    }
    let (Some(name), Some(rule), Some(path)) = (
        args.option("--fix")?,
        args.option("--rule")?,
        args.option("--prim")?,
    ) else {
        return Err(usage());
    };
    let Some(Rule::Scene(rule)) = Rule::named(rule).filter(|rule| rule.prim_scope()) else {
        return Err(QueryError(
            "invalid_fixer_rule",
            format!("{rule}: expected a prim validator"),
        ));
    };
    if !rule
        .metadata()
        .fixers
        .iter()
        .any(|fixer| &*fixer.name == name)
    {
        return Err(QueryError(
            "unknown_fixer",
            format!("{} has no fixer {name}", rule.name()),
        ));
    }
    let mut doc = stage::open_with(root, stage::schema_options())?;
    let prim = doc
        .view()
        .prim(path)
        .ok_or_else(|| QueryError("missing_prim", path.into()))?
        .path();
    let context = ValidationContext::new([rule]);
    let txn = prepare(&mut doc, &context, prim, name)?;
    let in_place = args.switch("--in-place");
    if in_place {
        doc.apply(&txn)
            .map_err(|e| QueryError("apply_fix", e.to_string()))?;
        let scene = Scene::new(doc.stage().stage(), doc.store());
        let report = context
            .validate_with_resolver(
                &scene,
                ValidationScope::Prim(prim),
                &[Time::Default],
                &doc.layer_locations(),
            )
            .map_err(|e| QueryError("verify_fix", e.to_string()))?;
        if !report.is_valid() {
            return Err(QueryError(
                "verify_fix",
                format!("{} still reports an error at {path}", rule.name()),
            ));
        }
        doc.save_layers(&[doc.view().root_layer().expect("resident root")])
            .map_err(|e| QueryError("save_fix", e.to_string()))?;
    }
    Ok(vec![Record {
        kind: "fix",
        fields: vec![
            ("stage", root.into()),
            ("path", path.into()),
            ("validator", rule.identifier().into()),
            ("fixer", name.into()),
            ("status", if in_place { "saved" } else { "preview" }.into()),
        ],
    }])
}

fn prepare(
    doc: &mut Document,
    context: &ValidationContext,
    prim: PathId,
    name: &str,
) -> Result<layerstack::Transaction, QueryError> {
    let view = doc.view();
    let root = view.root_layer().expect("resident root");
    let target = view.edit_target_for_layer(&root).expect("local root");
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let report = context
        .validate_with_resolver(
            &scene,
            ValidationScope::Prim(prim),
            &[Time::Default],
            &doc.layer_locations(),
        )
        .map_err(|e| QueryError("validation", e.to_string()))?;
    let mut candidates = report
        .problems
        .iter()
        .filter(|p| context.can_fix(p, name, &scene));
    let Some(problem) = candidates.next() else {
        return Err(QueryError(
            "no_applicable_fix",
            format!("no finding at this prim can use {name}"),
        ));
    };
    if candidates.next().is_some() {
        return Err(QueryError(
            "ambiguous_fix",
            format!("more than one finding at this prim can use {name}"),
        ));
    }
    let (store, live) = doc.parts_mut();
    let mut edit = SchemaEdit::new(live.stage(), store, target)
        .map_err(|error| QueryError("prepare_fix", error.to_string()))?;
    context
        .fix(problem, name, &mut edit)
        .map_err(|e| QueryError("prepare_fix", e.to_string()))?;
    let mut txn = edit.finish();
    txn.expect_unchanged(store)
        .map_err(|error| QueryError("prepare_fix", error.display(store).to_string()))?;
    Ok(txn)
}

fn usage() -> QueryError {
    QueryError(
        "usage",
        "--fix NAME requires one --rule NAME and one --prim PATH, with optional --in-place".into(),
    )
}

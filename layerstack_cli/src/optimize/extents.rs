// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use layerstack_optimize::{ExtentIssue, prepare_extents};
use layerstack_schemas::Scene;

use super::{
    Arguments, Destination, QueryError, Record, attach_session, destination, display_path, open,
    path_id, reject_source_output, save_overlay, selected_ids, usage,
};

pub(super) const HELP: &str = "\
Usage: layerstack optimize compute-extents --prim PATH [--prim PATH ...]
       (--dry-run | --out LAYER) STAGE

Compute local-space bounds from the composed points of selected static leaf meshes.
--prim PATH  Select a mesh by absolute composed prim path. Repeat as needed.
--dry-run   Report the bounds without writing a file.
--out LAYER Write extent overrides (.usda, .usd or .usdc).
            Open as the session layer over STAGE to apply them.
--json      Write report records or an error as JSON.
";

pub(super) fn run(args: Arguments) -> Result<Vec<Record>, QueryError> {
    let [root] = args.positional.as_slice() else {
        return Err(usage("expected one stage identifier"));
    };
    let output = destination(args.option("--out")?.map(str::to_owned), &args.switches)?;
    let paths: Vec<_> = args
        .options
        .into_iter()
        .filter_map(|(flag, value)| (flag == "--prim").then_some(value))
        .collect();
    if paths.is_empty() {
        return Err(usage("select at least one mesh with --prim PATH"));
    }
    let mut doc = open(root, None)?;
    if let Destination::Overlay(path) = &output {
        reject_source_output(&doc, path)?;
    }
    let target = attach_session(&mut doc)?;
    let ids = selected_ids(&doc, &paths)?;
    let prepared = {
        let (store, live) = doc.parts_mut();
        prepare_extents(live, store, target, &ids)
    }
    .map_err(|error| {
        let code = match error.issue {
            ExtentIssue::InvalidSelection => "invalid_selection",
            ExtentIssue::InvalidTarget => "invalid_target",
            ExtentIssue::Animated => "animated_mesh",
            ExtentIssue::HasChildren => "mesh_has_children",
            ExtentIssue::InvalidPoints => "invalid_points",
            ExtentIssue::Authoring => "extent_authoring",
            ExtentIssue::Stale => "stale_edit",
            _ => "extent_optimization",
        };
        let message = match error.prim {
            Some(path) => format!("{}: {error}", display_path(&doc, path)),
            None => error.to_string(),
        };
        QueryError(code, message)
    })?;
    let selected: Vec<_> = prepared
        .meshes()
        .iter()
        .map(|mesh| display_path(&doc, mesh.prim))
        .collect();
    let mut records: Vec<_> = prepared
        .meshes()
        .iter()
        .zip(&selected)
        .map(|(mesh, path)| Record {
            kind: "mesh",
            fields: vec![
                ("path", path.clone()),
                ("min", format!("{:?}", mesh.extent[0])),
                ("max", format!("{:?}", mesh.extent[1])),
            ],
        })
        .collect();
    let mut fields = vec![
        ("stage", root.clone()),
        ("mesh_count", selected.len().to_string()),
    ];
    match output {
        Destination::DryRun => fields.push(("mode", "dry-run".into())),
        Destination::Overlay(path) => {
            let transaction = prepared
                .transaction_for(doc.stage(), doc.store())
                .map_err(|e| QueryError("stale_edit", e.to_string()))?;
            let (save_ns, verify_ns) =
                save_overlay(doc, root, &path, target, transaction, |doc| {
                    let scene = Scene::new(doc.stage().stage(), doc.store());
                    for (result, path) in prepared.meshes().iter().zip(&selected) {
                        if !result.matches(&scene, path_id(doc, path)?) {
                            return Err(QueryError(
                                "verify",
                                format!("{path}: the generated extent did not compose"),
                            ));
                        }
                    }
                    Ok(())
                })?;
            fields.extend([
                ("mode", "overlay".into()),
                ("output", path),
                ("save_ns", save_ns.to_string()),
                ("verify_ns", verify_ns.to_string()),
            ]);
        }
    }
    records.push(Record {
        kind: "compute-extents",
        fields,
    });
    Ok(records)
}

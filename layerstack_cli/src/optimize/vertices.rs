// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::cmp::Reverse;

use layerstack::Time;
use layerstack_optimize::count_vertices;
use layerstack_schemas::Scene;

use super::{Arguments, QueryError, Record, display_path, open, path_id, usage};

pub(super) const HELP: &str = "\
Usage: layerstack optimize count-vertices [OPTIONS] STAGE

Count points on composed mesh occurrences, including native instance proxies.
Results are listed from largest to smallest.
--root PATH         Count meshes under this prim (default /).
--min-vertices N    Include meshes with at least N vertices in the report (default 0).
--time CODE         Sample at this time code (default USD default time).
--json              Write report records or an error as JSON.
";

pub(super) fn run(args: Arguments) -> Result<Vec<Record>, QueryError> {
    let [stage] = args.positional.as_slice() else {
        return Err(usage("expected one stage identifier"));
    };
    let root = args.option("--root")?.unwrap_or("/");
    let min = args
        .option("--min-vertices")?
        .map(|value| value.parse::<usize>())
        .transpose()
        .map_err(|_| usage("--min-vertices expects a nonnegative integer"))?
        .unwrap_or(0);
    let time = args.option("--time")?;
    let sample = match time {
        None => Time::Default,
        Some(time) => Time::at(
            time.parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| usage("--time expects a finite time code"))?,
        ),
    };
    let doc = open(stage, None)?;
    let root_id = path_id(&doc, root)?;
    let scene = Scene::new(doc.stage().stage(), doc.store());
    if !doc
        .view()
        .prim(root_id)
        .is_some_and(|prim| prim.is_active() && prim.is_loaded())
    {
        return Err(QueryError(
            "invalid_selection",
            format!("{root}: expected an active, loaded composed prim"),
        ));
    }
    let mut counts = count_vertices(&scene, root_id, sample).map_err(|error| {
        QueryError(
            "points_read",
            format!("{}: {error}", display_path(&doc, error.prim)),
        )
    })?;
    let mesh_count = counts.len();
    let vertices: u128 = counts.iter().map(|mesh| mesh.vertices as u128).sum();
    counts.retain(|mesh| mesh.vertices >= min);
    counts.sort_by_key(|mesh| Reverse(mesh.vertices));
    let mut records: Vec<_> = counts
        .iter()
        .map(|mesh| Record {
            kind: "mesh",
            fields: vec![
                ("path", display_path(&doc, mesh.prim)),
                ("vertices", mesh.vertices.to_string()),
            ],
        })
        .collect();
    records.push(Record {
        kind: "count-vertices",
        fields: vec![
            ("stage", stage.clone()),
            ("root", root.into()),
            ("time", time.unwrap_or("default").into()),
            ("min_vertices", min.to_string()),
            ("mesh_count", mesh_count.to_string()),
            ("reported_mesh_count", counts.len().to_string()),
            ("total_vertices", vertices.to_string()),
        ],
    });
    Ok(records)
}

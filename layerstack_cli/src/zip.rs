// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Plan, write or list a USDZ package.

use std::{ffi::OsString, io::Write, path::Path};

use layerstack::asset_dependencies::DependencyTarget;
use layerstack_io::{
    Filesystem, OpenOptions, PackageInclusion, PackagePreparationLimits, Storage,
    usdz::range::{RangeLimits, RangePackage},
};

use super::{
    deps,
    query::{self, Arguments, Record},
    stage::QueryError,
};

const HELP: &str = "\
Usage: layerstack zip [--json] -o OUTPUT.usdz STAGE
       layerstack zip [--json] --dry-run STAGE
       layerstack zip [--json] --list INPUT.usdz

Localize a stage and its authored dependencies, including unselected variants.
Report exact asset rewrites and planned members. --dry-run prepares the package
without writing it. --list reads only the outer archive directory.

Exit status: 0 complete, 1 unresolved dependencies, 2 usage or I/O error.
";

struct Report {
    rows: Vec<Record>,
    status: u8,
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<u8, String> {
    query::run_report(
        args,
        out,
        HELP,
        &["-o", "--out"],
        &["--dry-run", "--list"],
        run_command,
        |out, result, json| {
            query::report(out, &result.rows, json)?;
            Ok(result.status)
        },
    )
}

fn run_command(args: Arguments) -> Result<Report, QueryError> {
    let [source] = args.positional.as_slice() else {
        return Err(QueryError(
            "usage",
            "expected a single stage or package path".into(),
        ));
    };
    let output = match (args.option("-o")?, args.option("--out")?) {
        (Some(_), Some(_)) => return Err(QueryError("usage", "use one output option".into())),
        (output, alias) => output.or(alias),
    };
    match (args.switch("--list"), args.switch("--dry-run"), output) {
        (true, false, None) => list(source),
        (false, true, None) => package(source, None),
        (false, false, Some(output)) if is_usdz(output) => package(source, Some(output)),
        _ => Err(QueryError(
            "usage",
            "choose --list, --dry-run, or -o OUTPUT.usdz".into(),
        )),
    }
}

fn is_usdz(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("usdz"))
}

fn list(source: &str) -> Result<Report, QueryError> {
    let error = |error: &dyn std::fmt::Display| QueryError("package", format!("{source}: {error}"));
    let fs = Filesystem::new(".", []).map_err(|e| error(&e))?;
    let id = fs.identify(source, None).map_err(|e| error(&e))?;
    let file = fs.open_ranges(&id).map_err(|e| error(&e))?;
    let package = RangePackage::open(file, RangeLimits::default()).map_err(|e| error(&e))?;
    let mut fields = vec![
        ("source", source.into()),
        ("verification", "directoryOnly".into()),
    ];
    if let Some(root) = package.root_member() {
        fields.push(("root", root.into()));
    }
    let mut rows = vec![Record {
        kind: "package",
        fields,
    }];
    rows.extend(package.members().map(|member| Record {
        kind: "member",
        fields: vec![("path", member.into())],
    }));
    Ok(Report { rows, status: 0 })
}

fn package(source: &str, output: Option<&str>) -> Result<Report, QueryError> {
    let mut doc = deps::open(source, OpenOptions::default())?;
    let mut rewrites = Vec::new();
    let candidate = doc
        .prepare_package_with_rewrites(
            doc.root_layer_id(),
            "scene.usda",
            PackagePreparationLimits::default(),
            |_| PackageInclusion::Include,
            |rewrite| {
                let mut fields = vec![
                    ("authored", rewrite.source.identifier.to_string()),
                    ("rewritten", rewrite.spelling.to_owned()),
                ];
                if let Some(spec) = rewrite.spec_path() {
                    fields.push(("spec", spec));
                }
                if let Some(field) = rewrite.field() {
                    fields.push(("field", field.into()));
                }
                rewrites.push((rewrite.source.layer, fields));
            },
        )
        .map_err(|e| QueryError("package", format!("{source}: {e}")))?;
    let plan = candidate.plan();
    let mut fields = vec![
        ("source", source.into()),
        (
            "status",
            match (plan.is_some(), output) {
                (false, _) => "incomplete",
                (true, Some(_)) => "written",
                (true, None) => "planned",
            }
            .into(),
        ),
    ];
    if let Some(output) = output {
        fields.push(("output", output.into()));
    }
    let mut rows = vec![Record {
        kind: "package",
        fields,
    }];
    if let Some(plan) = plan {
        if let Some(output) = output {
            doc.export_package(output, &candidate)
                .map_err(|e| QueryError("package", format!("{output}: {e}")))?;
        }
        rows.extend(plan.layers.iter().map(|layer| Record {
            kind: "layer",
            fields: vec![
                ("source", candidate.identifier(layer.source).unwrap_or("(anonymous)").into()),
                ("member", layer.member.to_string()),
            ],
        }));
        rows.extend(plan.assets.iter().map(|asset| Record {
            kind: "resource",
            fields: vec![
                ("member", asset.member.to_string()),
                ("bytes", asset.data.len().to_string()),
            ],
        }));
        rows.extend(rewrites.into_iter().map(|(layer, mut fields)| {
            fields.insert(
                0,
                (
                    "layer",
                    candidate.identifier(layer).unwrap_or("(anonymous)").into(),
                ),
            );
            Record {
                kind: "rewrite",
                fields,
            }
        }));
        return Ok(Report { rows, status: 0 });
    }

    for dependency in &candidate.report().dependencies {
        for target in &dependency.targets {
            if let DependencyTarget::Unresolved(reason) = target {
                rows.push(Record {
                    kind: "unresolved",
                    fields: vec![
                        (
                            "layer",
                            candidate
                                .identifier(dependency.source.layer)
                                .unwrap_or("(anonymous)")
                                .into(),
                        ),
                        ("asset", dependency.source.identifier.to_string()),
                        ("message", reason.to_string()),
                    ],
                });
            }
        }
    }
    for layer in &candidate.report().missing_layers {
        rows.push(Record {
            kind: "missingLayer",
            fields: vec![("layerId", layer.0.to_string())],
        });
    }
    Ok(Report { rows, status: 1 })
}

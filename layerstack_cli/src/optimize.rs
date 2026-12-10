// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::{ffi::OsString, fs, io::Write, path::Path, time::Instant};

use layerstack::{AssetResolver, LayerId, PathId, Transaction};
use layerstack_io::{Storage, UsdcArrayLoading};
use layerstack_optimize::{NormalOptions, NormalWeighting, PreparedNormals, prepare_normals};
use layerstack_schemas::Scene;

use super::{
    is_help,
    query::{self, Arguments, Record},
    stage::{self, Document, QueryError},
};

mod extents;
mod vertices;

const HELP: &str = "\
Usage: layerstack optimize OPERATION [OPTIONS] STAGE

  normals          Generate normals for selected static polygonal meshes.
  compute-extents  Bake local-space bounds for selected static leaf meshes.
  count-vertices   Report mesh vertex counts for a stage or subtree.

Run 'layerstack optimize OPERATION --help' for options.
";

const NORMALS_HELP: &str = "\
Usage: layerstack optimize normals --prim PATH [--prim PATH ...]
       (--dry-run | --out LAYER) [OPTIONS] STAGE

Generate face-varying normals for each selected static polygonal mesh.
--prim PATH            Select one mesh by absolute composed prim path. Repeat as needed.
--sharp-angle DEGREES  Smooth across edges at or below this angle (default 60).
--weighting MODE      angle, area or angle-area (default).
--dry-run             Calculate and report without writing a file.
--out LAYER           Create a new normals override (.usda, .usd or .usdc).
                      Open it as the session layer over STAGE to apply it.
--json                Write report records or an error as JSON.
";

pub(super) fn run(
    mut args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<u8, String> {
    type Operation = fn(Arguments) -> Result<Vec<Record>, QueryError>;
    let operation = args.next();
    let (help, options, switches, execute): (&str, &[_], &[_], Operation) =
        match operation.as_deref().and_then(|name| name.to_str()) {
            Some("normals") => (
                NORMALS_HELP,
                &["--prim", "--out", "--sharp-angle", "--weighting"],
                &["--dry-run"],
                optimize_normals,
            ),
            Some("compute-extents") => (
                extents::HELP,
                &["--prim", "--out"],
                &["--dry-run"],
                extents::run,
            ),
            Some("count-vertices") => (
                vertices::HELP,
                &["--root", "--time", "--min-vertices"],
                &[],
                vertices::run,
            ),
            _ if operation.as_ref().is_none_or(|name| is_help(name)) => {
                return out
                    .write_all(HELP.as_bytes())
                    .and_then(|()| out.flush())
                    .map(|()| 0)
                    .map_err(|e| e.to_string());
            }
            _ => {
                return Err(format!(
                    "unknown optimization {:?}. See 'layerstack optimize --help'",
                    operation.expect("operation is present")
                ));
            }
        };
    query::run_report(
        args,
        out,
        help,
        options,
        switches,
        execute,
        |out, records, json| {
            query::report(out, records, json)?;
            Ok(0)
        },
    )
}

#[derive(Debug)]
enum Destination {
    DryRun,
    Overlay(String),
}

struct NormalsCommand {
    root: String,
    paths: Vec<String>,
    destination: Destination,
    options: NormalOptions,
}

fn parse(args: Arguments) -> Result<NormalsCommand, QueryError> {
    let [root] = args.positional.as_slice() else {
        return Err(usage("expected one stage identifier"));
    };
    let mut paths = Vec::new();
    let mut output = None;
    let mut angle = None;
    let mut weighting = None;
    for (flag, value) in args.options {
        match flag.as_str() {
            "--prim" => paths.push(value),
            "--out" => set_once(&mut output, value, &flag)?,
            "--sharp-angle" => {
                let angle_value = value
                    .parse()
                    .ok()
                    .filter(|a| (0.0..=180.0).contains(a))
                    .ok_or_else(|| usage("--sharp-angle expects degrees between 0 and 180"))?;
                set_once(&mut angle, angle_value, &flag)?;
            }
            "--weighting" => {
                let parsed = match value.as_str() {
                    "angle" => NormalWeighting::Angle,
                    "area" => NormalWeighting::Area,
                    "angle-area" => NormalWeighting::AngleArea,
                    _ => return Err(usage("--weighting expects angle, area or angle-area")),
                };
                set_once(&mut weighting, parsed, &flag)?;
            }
            _ => unreachable!("only parsed options are provided"),
        }
    }
    if paths.is_empty() {
        return Err(usage("select at least one mesh with --prim PATH"));
    }
    let destination = destination(output, &args.switches)?;
    let options = NormalOptions {
        sharp_angle_degrees: angle.unwrap_or(NormalOptions::default().sharp_angle_degrees),
        weighting: weighting.unwrap_or_default(),
    };
    Ok(NormalsCommand {
        root: root.clone(),
        paths,
        destination,
        options,
    })
}

fn destination(output: Option<String>, switches: &[String]) -> Result<Destination, QueryError> {
    match (output, switches) {
        (Some(path), [])
            if matches!(
                Path::new(&path).extension().and_then(|ext| ext.to_str()),
                Some("usd" | "usda" | "usdc")
            ) =>
        {
            Ok(Destination::Overlay(path))
        }
        (Some(_), []) => Err(usage("--out expects a .usda, .usd or .usdc path")),
        (None, [switch]) if switch == "--dry-run" => Ok(Destination::DryRun),
        _ => Err(usage("choose either --dry-run or --out LAYER")),
    }
}

fn selected_ids(doc: &Document, paths: &[String]) -> Result<Vec<PathId>, QueryError> {
    paths.iter().map(|path| path_id(doc, path)).collect()
}

fn path_id(doc: &Document, path: &str) -> Result<PathId, QueryError> {
    doc.store()
        .try_path(path)
        .map_err(|e| QueryError("invalid_path", format!("{path}: {e}")))
}

fn display_path(doc: &Document, path: PathId) -> String {
    doc.store().paths().display(path, doc.store().tokens())
}

fn optimize_normals(args: Arguments) -> Result<Vec<Record>, QueryError> {
    let NormalsCommand {
        root,
        paths,
        destination,
        options,
    } = parse(args)?;
    let start = Instant::now();
    let clock = || u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
    let mut doc = open(&root, None)?;
    let opened = clock();
    if let Destination::Overlay(path) = &destination {
        check_output(&doc, path)?;
    }
    let target = attach_session(&mut doc)?;
    let ids = selected_ids(&doc, &paths)?;
    let prepared = {
        let (store, live) = doc.parts_mut();
        prepare_normals(live, store, target, &ids, options, Some(&clock))
    }
    .map_err(|error| {
        let message = match error.prim {
            Some(path) => format!("{}: {error}", display_path(&doc, path)),
            None => error.to_string(),
        };
        use layerstack_optimize::NormalIssue;
        let code = match error.issue {
            NormalIssue::InvalidOptions => "invalid_options",
            NormalIssue::InvalidTarget => "invalid_target",
            NormalIssue::InvalidSelection => "invalid_selection",
            NormalIssue::Animated => "animated_mesh",
            NormalIssue::UnsupportedMesh => "unsupported_mesh",
            NormalIssue::InvalidGeometry => "invalid_geometry",
            NormalIssue::Kernel => "normal_generation",
            NormalIssue::Authoring => "normal_authoring",
            NormalIssue::Stale => "stale_edit",
            _ => "normal_optimization",
        };
        QueryError(code, message)
    })?;
    let prepared_at = clock();
    let mut records = Vec::new();
    let mut selected = Vec::new();
    for result in prepared.meshes() {
        let path = display_path(&doc, result.prim);
        selected.push(path.clone());
        let timing = result.timings.expect("clock supplied");
        records.push(Record {
            kind: "mesh",
            fields: vec![
                ("path", path),
                ("points", result.points.to_string()),
                ("faces", result.faces.to_string()),
                ("corners", result.normals.len().to_string()),
                ("read_ns", timing.read_ns.to_string()),
                ("build_ns", timing.build_ns.to_string()),
                ("generate_ns", timing.generate_ns.to_string()),
            ],
        });
    }
    let (mode, written, save_ns, verify_ns) = if let Destination::Overlay(path) = destination {
        let txn = prepared
            .transaction_for(doc.stage(), doc.store())
            .map_err(|e| QueryError("stale_edit", e.to_string()))?;
        let (save_ns, verify_ns) = save_overlay(doc, &root, &path, target, txn, |doc| {
            verify(doc, &prepared, &selected)
        })?;
        ("overlay", Some(path), save_ns, verify_ns)
    } else {
        ("dry-run", None, 0, 0)
    };
    let weighting = match options.weighting {
        NormalWeighting::Angle => "angle",
        NormalWeighting::Area => "area",
        NormalWeighting::AngleArea => "angle-area",
    };
    let mut fields = vec![
        ("stage", root),
        ("mode", mode.into()),
        ("mesh_count", selected.len().to_string()),
        (
            "sharp_angle_degrees",
            options.sharp_angle_degrees.to_string(),
        ),
        ("weighting", weighting.into()),
        ("open_ns", opened.to_string()),
        ("prepare_ns", (prepared_at - opened).to_string()),
    ];
    if let Some(path) = written {
        fields.extend([
            ("output", path),
            ("save_ns", save_ns.to_string()),
            ("verify_ns", verify_ns.to_string()),
        ]);
    }
    records.push(Record {
        kind: "normals",
        fields,
    });
    Ok(records)
}

fn save_overlay(
    mut doc: Document,
    root: &str,
    path: &str,
    target: LayerId,
    transaction: &Transaction,
    verify: impl Fn(&Document) -> Result<(), QueryError>,
) -> Result<(u64, u64), QueryError> {
    doc.apply(transaction)
        .map_err(|e| QueryError("apply", e.to_string()))?;
    verify(&doc)?;
    let before_save = Instant::now();
    *doc.storage_mut() = doc.storage().clone().with_new_files_only();
    let layer = doc.view().layer(target).expect("resident override");
    if let Err(error) = doc.export_layer(&layer, path) {
        check_output(&doc, path)?;
        return Err(QueryError("save", error.to_string()));
    }
    let saved = Instant::now();
    drop(doc);
    open(root, Some(path.to_owned()))
        .and_then(|doc| verify(&doc))
        .map_err(|e| {
            QueryError(
                "verify_saved",
                format!("wrote {path}, but could not verify it: {}", e.1),
            )
        })?;
    Ok((
        u64::try_from((saved - before_save).as_nanos()).unwrap_or(u64::MAX),
        u64::try_from(saved.elapsed().as_nanos()).unwrap_or(u64::MAX),
    ))
}

fn open(root: &str, session: Option<String>) -> Result<Document, QueryError> {
    let mut options = stage::schema_options();
    options.session_layer = session;
    options.loading.usdc.arrays = UsdcArrayLoading::Retained;
    stage::open_with(root, options)
}

fn attach_session(doc: &mut Document) -> Result<LayerId, QueryError> {
    let layer = doc
        .create_anonymous_layer()
        .map_err(|e| QueryError("session_layer", e.to_string()))?;
    doc.parts_mut().1.set_session_layer(Some(layer));
    doc.synchronize();
    Ok(layer)
}

fn check_output(doc: &Document, path: &str) -> Result<(), QueryError> {
    let identifier = doc
        .storage()
        .identify(path, None)
        .map_err(|e| QueryError("invalid_output", e.to_string()))?;
    let output = fs::canonicalize(&identifier).ok();
    let locations = doc.layer_locations();
    if doc.store().layer_ids().into_iter().any(|layer| {
        locations.resolved_path(layer).is_some_and(|source| {
            source == identifier
                || output.as_ref().is_some_and(|output| {
                    fs::canonicalize(source).is_ok_and(|source| source == *output)
                })
        })
    }) {
        return Err(QueryError(
            "output_is_source",
            format!("{path} identifies a source layer. Choose a separate output"),
        ));
    }
    match fs::symlink_metadata(identifier) {
        Ok(_) => Err(QueryError(
            "output_exists",
            format!("{path} already exists. Choose an unused output path"),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(QueryError("invalid_output", format!("{path}: {error}"))),
    }
}

fn verify(doc: &Document, prepared: &PreparedNormals, paths: &[String]) -> Result<(), QueryError> {
    let scene = Scene::new(doc.stage().stage(), doc.store());
    for (mesh, path) in prepared.meshes().iter().zip(paths) {
        if !doc
            .store()
            .try_path(path)
            .is_ok_and(|id| mesh.matches(&scene, id))
        {
            return Err(QueryError(
                "verify",
                format!(
                    "{path}: the generated normals did not compose as an unindexed face-varying primvar"
                ),
            ));
        }
    }
    Ok(())
}

fn set_once<T>(slot: &mut Option<T>, value: T, flag: &str) -> Result<(), QueryError> {
    if slot.replace(value).is_some() {
        return Err(usage(format!("{flag} may only be given once")));
    }
    Ok(())
}

fn usage(detail: impl Into<String>) -> QueryError {
    QueryError("usage", detail.into())
}

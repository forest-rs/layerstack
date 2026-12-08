// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Stitch authored layers or write a value-clip bundle.

use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use layerstack::{
    InMemoryStore, Layer, LayerId, LayerOffset,
    asset::PackagePath,
    asset_dependencies::{AssetDependencyKind, rewrite_layer_assets},
    clip_authoring::{ClipBundleOptions, ClipSource, stitch_clip_sequence},
    stitch::{StitchReport, stitch_layers},
};

use layerstack_io::{Filesystem, Storage};

use super::{
    layer_file::{self, Format, Sources},
    query::{self, Arguments, Record},
    stage::QueryError,
};

const STITCH_HELP: &str = "\
Usage: layerstack stitch [--json] -o OUTPUT LAYER...

Merge authored layers in strongest-first order. Time samples are unioned and
the strongest layer wins duplicate times. External asset paths are retained
and anchored to their source layers where possible.
";

const CLIPS_HELP: &str = "\
Usage: layerstack stitch-clips [--json] --clip-path PRIM -o NEW_DIRECTORY CLIP...

Build scene.usda, topology.usda and manifest.usda for an explicit value-clip
sequence. Clip intervals come from the input layers' authored start and end
time codes. The bundle refers to the original sources from its new location.
";

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
    clips: bool,
) -> Result<(), String> {
    let (help, flags): (&str, &[&str]) = if clips {
        (CLIPS_HELP, &["-o", "--out", "--clip-path", "--clip-set"])
    } else {
        (STITCH_HELP, &["-o", "--out"])
    };
    query::run(args, out, help, flags, |args| stitch(args, clips))
}

fn stitch(args: Arguments, clips: bool) -> Result<Vec<Record>, QueryError> {
    let output = output(&args)?;
    if args.positional.is_empty() {
        return Err(QueryError(
            "usage",
            "expected at least one input layer".into(),
        ));
    }
    let store = InMemoryStore::default();
    let (locations, layers) = read_layers(&args.positional, &store)?;

    let mut rows = if clips {
        write_clips(&args, &store, &locations, &layers, output)?
    } else {
        write_stitched(&store, layers, output)?
    };
    rows.extend(locations.into_iter().map(|location| Record {
        kind: "source",
        fields: vec![("layer", location)],
    }));
    Ok(rows)
}

fn output(args: &Arguments) -> Result<&str, QueryError> {
    match (args.option("-o")?, args.option("--out")?) {
        (Some(path), None) | (None, Some(path)) => Ok(path),
        _ => Err(QueryError(
            "usage",
            "specify exactly one output with -o or --out".into(),
        )),
    }
}

fn read_layers(
    inputs: &[String],
    store: &InMemoryStore,
) -> Result<(Vec<String>, Vec<Layer>), QueryError> {
    let mut sources = Sources::new().map_err(read_error)?;
    let mut locations = Vec::with_capacity(inputs.len());
    let mut layers = Vec::with_capacity(inputs.len());
    for (index, path) in inputs.iter().enumerate() {
        let id = LayerId(index as u64 + 1);
        let location = sources.identify(path, None).map_err(read_error)?;
        let layer = sources.read(&location, id, store).map_err(read_error)?;
        // AOUSD Core §9.4–§9.5. Moved opinions retain their source anchor.
        // Expressions and identity fields retain their authored spellings.
        let layer = rewrite_layer_assets(&layer, store.paths(), store.tokens(), |dependency| {
            let identifier = &dependency.identifier;
            let anchored = (dependency.kind != AssetDependencyKind::Identity)
                .then(|| sources.anchor(identifier, &location))
                .flatten();
            Ok::<_, std::convert::Infallible>(
                anchored.map_or_else(|| Arc::clone(identifier), Arc::from),
            )
        })
        .expect("anchoring falls back to the authored spelling");
        layers.push(layer);
        locations.push(location);
    }
    Ok((locations, layers))
}

fn write_stitched(
    store: &InMemoryStore,
    layers: Vec<Layer>,
    output: &str,
) -> Result<Vec<Record>, QueryError> {
    let mut layers = layers.into_iter();
    let mut combined = layers.next().expect("at least one layer");
    let mut report = StitchReport::default();
    for weak in layers {
        let next = stitch_layers(&mut combined, &weak, store.tokens())
            .map_err(|e| QueryError("stitch", e.to_string()))?;
        report.approximated_list_ops += next.approximated_list_ops;
        report
            .retained_metadata_conflicts
            .extend(next.retained_metadata_conflicts);
    }
    let format = Format::from_path(Path::new(output)).map_err(|e| QueryError("usage", e))?;
    save(
        output,
        &format.encode(&combined, store).map_err(write_error)?,
    )?;
    Ok(vec![
        Record {
            kind: "layer",
            fields: vec![("output", output.into())],
        },
        stitch_report(store, report),
    ])
}

fn write_clips(
    args: &Arguments,
    store: &InMemoryStore,
    locations: &[String],
    layers: &[Layer],
    output: &str,
) -> Result<Vec<Record>, QueryError> {
    let path = args
        .option("--clip-path")?
        .ok_or_else(|| QueryError("usage", "--clip-path expects an absolute prim path".into()))?;
    let prim = store
        .try_path(path)
        .map_err(|e| QueryError("invalid_path", format!("{path}: {e}")))?;
    let clip_set = args.option("--clip-set")?.unwrap_or("default");
    let fs = Filesystem::new(".", []).map_err(|e| write_error(e.to_string()))?;
    let directory = fs
        .identify(output, None)
        .map_err(|e| write_error(e.to_string()))?;
    let identifiers = locations
        .iter()
        .map(|location| relative_to_bundle(location, Path::new(&directory)))
        .collect::<Result<Vec<_>, _>>()?;
    let sources: Vec<_> = layers
        .iter()
        .zip(&identifiers)
        .map(|(layer, asset)| ClipSource {
            layer,
            asset_path: asset,
            offset: LayerOffset::IDENTITY,
        })
        .collect();
    let count = layers.len() as u64;
    let bundle = stitch_clip_sequence(
        &sources,
        &ClipBundleOptions {
            root_id: LayerId(count + 1),
            topology_id: LayerId(count + 2),
            manifest_id: LayerId(count + 3),
            clip_prim_path: prim,
            clip_set: clip_set.into(),
            topology_asset_path: "./topology.usda".into(),
            manifest_asset_path: "./manifest.usda".into(),
            start_time: None,
            end_time: None,
        },
        store.tokens(),
        store.paths(),
    )
    .map_err(|e| QueryError("clip_bundle", e.to_string()))?;

    let output = Path::new(output);
    let mut encoded = Vec::new();
    for (name, layer) in [
        ("topology.usda", &bundle.topology),
        ("manifest.usda", &bundle.manifest),
        ("scene.usda", &bundle.root),
    ] {
        let path = output.join(name);
        let bytes = Format::Usda.encode(layer, store).map_err(write_error)?;
        encoded.push((
            layer_file::utf8_path(&path)
                .map_err(write_error)?
                .to_owned(),
            bytes,
        ));
    }

    // Encode everything before creating the destination. The root is
    // published last, after both of the layers it names have been written.
    fs::create_dir(output).map_err(|e| write_error(format!("{}: {e}", output.display())))?;
    let mut written = Vec::new();
    for (path, bytes) in &encoded {
        if let Err(error) = save(path, bytes) {
            for path in written {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_dir(output);
            return Err(error);
        }
        written.push(path);
    }

    let mut rows: Vec<_> = encoded
        .into_iter()
        .map(|(output, _)| Record {
            kind: "layer",
            fields: vec![("output", output)],
        })
        .collect();
    rows.push(stitch_report(store, bundle.stitch_report));
    Ok(rows)
}

/// Prefer explicit paths relative to the new bundle. Cross-volume sources
/// keep their absolute identifiers. Package member selections stay intact.
fn relative_to_bundle(identifier: &str, directory: &Path) -> Result<String, QueryError> {
    let id =
        PackagePath::parse(identifier, 32).map_err(|e| read_error(format!("{identifier}: {e}")))?;
    let source = Path::new(id.outer());
    let Some(common) = directory
        .ancestors()
        .find(|path| !path.as_os_str().is_empty() && source.starts_with(path))
    else {
        return Ok(identifier.into());
    };
    let levels = directory
        .strip_prefix(common)
        .expect("common ancestor")
        .components()
        .count();
    let from_common = source.strip_prefix(common).expect("common ancestor");
    let mut relative = PathBuf::new();
    for _ in 0..levels {
        relative.push("..");
    }
    relative.push(from_common);
    let path = layer_file::utf8_path(&relative)
        .map_err(read_error)?
        .replace('\\', "/");
    let authored = if levels == 0 {
        format!("./{path}")
    } else {
        path
    };
    Ok(id.with_outer(&authored))
}

fn read_error(message: String) -> QueryError {
    QueryError("read", message)
}

fn write_error(message: String) -> QueryError {
    QueryError("write", message)
}

fn save(output: &str, bytes: &[u8]) -> Result<(), QueryError> {
    layer_file::write(output, bytes).map_err(write_error)
}

fn stitch_report(store: &InMemoryStore, report: StitchReport) -> Record {
    let mut conflicts: Vec<_> = report
        .retained_metadata_conflicts
        .into_iter()
        .map(|name| store.tokens().resolve(name))
        .collect();
    conflicts.sort_unstable();
    conflicts.dedup();
    Record {
        kind: "stitch",
        fields: vec![
            (
                "approximatedListOps",
                report.approximated_list_ops.to_string(),
            ),
            ("retainedMetadataConflicts", conflicts.join(",")),
        ],
    }
}

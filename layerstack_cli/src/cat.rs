// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Convert, print or flatten a USD layer (`layerstack cat`).

use super::{
    is_help,
    layer_file::{self, Format, Sources},
    stage,
};
use layerstack::{
    FlattenRequirements, InMemoryStore, LayerId, LayerStackIdentifier, flatten_layer_stack,
    variable_expression::VariableExpression,
};
use std::{collections::HashMap, ffi::OsString, io::Write, path::PathBuf};

const HELP: &str = "\
Usage: layerstack cat [OPTIONS] INPUT

Convert, print or flatten USDA, USDC and USDZ layer content.
By default, reads a single layer without composing external dependencies and
prints USDA text to stdout.

Options:
  -o, --out PATH              Write output to PATH instead of stdout
      --format FMT            Output format: usda or usdc (inferred from
                              --out extension, or usda for stdout)
      --flatten               Open as a stage and flatten the composed scene
      --flatten-layer-stack   Flatten the root layer stack (sublayers only),
                              preserving references, payloads and variants
  -h, --help                  Show this help message

Binary USDC output requires -o/--out and is never written to stdout.

Exit status: 0 written, 2 invalid usage, read error or serialization error.
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlattenMode {
    None,
    Stage,
    LayerStack,
}

struct Options {
    input: PathBuf,
    out_path: Option<PathBuf>,
    format: Format,
    flatten: FlattenMode,
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<(), String> {
    let Some(opts) = parse(args)? else {
        let output_error = |e: std::io::Error| format!("writing output: {e}");
        out.write_all(HELP.as_bytes()).map_err(output_error)?;
        out.flush().map_err(output_error)?;
        return Ok(());
    };

    if opts.format == Format::Usdc && opts.out_path.is_none() {
        return Err(String::from(
            "refusing to write binary USDC to stdout; pass -o/--out PATH",
        ));
    }

    let input = layer_file::utf8_path(&opts.input)?;
    let encoded = match opts.flatten {
        FlattenMode::None => {
            let store = InMemoryStore::default();
            let mut sources = Sources::new()?;
            let input = sources.identify(input, None)?;
            let layer = sources.read(&input, LayerId(1), &store)?;
            opts.format.encode(&layer, &store)?
        }
        FlattenMode::Stage => {
            let mut doc = stage::open(input).map_err(|e| e.1)?;
            stage::load_clip_sources(&mut doc).map_err(|e| e.1)?;
            // AOUSD Core §11–§12: flatten active composed stage into one layer.
            let flat = doc
                .flatten(&FlattenRequirements::default())
                .map_err(|e| format!("{input}: flatten failed: {e}"))?;
            opts.format.encode(&flat.layer, doc.store())?
        }
        FlattenMode::LayerStack => flatten_sublayers(input, opts.format)?,
    };

    if let Some(path) = opts.out_path {
        layer_file::write(layer_file::utf8_path(&path)?, &encoded)?;
    } else {
        let output_error = |e: std::io::Error| format!("writing output: {e}");
        out.write_all(&encoded).map_err(output_error)?;
        out.flush().map_err(output_error)?;
    }

    Ok(())
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut out_path: Option<PathBuf> = None;
    let mut explicit_format: Option<Format> = None;
    let mut flatten = FlattenMode::None;
    let mut positional: Vec<PathBuf> = Vec::new();
    let mut options = true;

    while let Some(arg) = args.next() {
        if options && is_help(&arg) {
            return Ok(None);
        }
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "-o" || arg == "--out") {
            if out_path.is_some() {
                return Err(String::from("-o/--out may only be given once"));
            }
            let value = args
                .next()
                .ok_or_else(|| String::from("-o/--out expects a file path"))?;
            out_path = Some(PathBuf::from(value));
        } else if options && arg == "--format" {
            if explicit_format.is_some() {
                return Err(String::from("--format may only be given once"));
            }
            let value = args
                .next()
                .and_then(|v| v.into_string().ok())
                .ok_or_else(|| String::from("--format expects usda or usdc"))?;
            explicit_format = Some(parse_format(&value)?);
        } else if options && arg == "--flatten" {
            if flatten == FlattenMode::LayerStack {
                return Err(String::from(
                    "--flatten cannot be combined with --flatten-layer-stack",
                ));
            }
            flatten = FlattenMode::Stage;
        } else if options && arg == "--flatten-layer-stack" {
            if flatten == FlattenMode::Stage {
                return Err(String::from(
                    "--flatten-layer-stack cannot be combined with --flatten",
                ));
            }
            flatten = FlattenMode::LayerStack;
        } else if options && arg.as_encoded_bytes().starts_with(b"-") {
            return Err(format!("unknown option {arg:?}; see 'cat --help'"));
        } else {
            positional.push(PathBuf::from(arg));
        }
    }

    let [input] = positional.as_slice() else {
        return Err(String::from("expected a single INPUT; see 'cat --help'"));
    };

    let format = match (explicit_format, &out_path) {
        (Some(fmt), _) => fmt,
        (None, Some(path)) => Format::from_path(path)?,
        (None, None) => Format::Usda,
    };

    Ok(Some(Options {
        input: input.clone(),
        out_path,
        format,
        flatten,
    }))
}

fn parse_format(value: &str) -> Result<Format, String> {
    match value.to_ascii_lowercase().as_str() {
        "usda" => Ok(Format::Usda),
        "usdc" => Ok(Format::Usdc),
        _ => Err(format!(
            "unsupported format {value:?}; expected usda or usdc"
        )),
    }
}

/// Load only the stack's authored sublayers. The CLI owns file locations;
/// the kernel does the merge, offsets and arc rewrites (AOUSD Core §10.3.1).
fn flatten_sublayers(input: &str, format: Format) -> Result<Vec<u8>, String> {
    let mut sources = Sources::new()?;
    let mut store = InMemoryStore::default();
    let root = LayerId(1);
    let root_location = sources.identify(input, None)?;
    let root_layer = sources.read(&root_location, root, &store)?;
    let variables = root_layer.expression_variables(store.tokens());
    store.insert_layer(root_layer);
    let mut locations = vec![root_location.clone()];
    let mut identities = HashMap::from([(root_location, root)]);

    // Intern an identity before following its sublayers so a cycle reaches
    // the kernel as a cycle, rather than causing repeated reads.
    let mut index = 0;
    while index < locations.len() {
        let anchor = LayerId(index as u64 + 1);
        let location = locations[index].clone();
        let sublayers = store
            .layer(anchor)
            .expect("loaded sublayer")
            .sublayers()
            .to_vec();
        for sublayer in sublayers {
            let authored = sublayer.asset_path.as_deref().ok_or("unnamed sublayer")?;
            let evaluated;
            let asset = if sublayer.is_expression() {
                evaluated = VariableExpression::parse(authored)
                    .evaluate(&variables)
                    .into_string()
                    .map_err(|errors| {
                        let errors = errors
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{location}: sublayer {authored}: {errors}")
                    })?;
                let Some(asset) = evaluated.as_deref().filter(|s| !s.is_empty()) else {
                    continue;
                };
                asset
            } else {
                authored
            };
            let target = sources
                .identify(asset, Some(&location))
                .map_err(|e| format!("{location}: sublayer {asset}: {e}"))?;
            let id = match identities.get(&target) {
                Some(&id) => id,
                None => {
                    let id = LayerId(locations.len() as u64 + 1);
                    let layer = sources
                        .read(&target, id, &store)
                        .map_err(|e| format!("{location}: sublayer {asset}: {e}"))?;
                    identities.insert(target.clone(), id);
                    locations.push(target);
                    store.insert_layer(layer);
                    id
                }
            };
            store.insert_asset_layer(anchor, asset, id);
        }
        index += 1;
    }

    let flat = flatten_layer_stack(
        &store,
        LayerStackIdentifier::from(root),
        LayerId(locations.len() as u64 + 1),
        &mut |layer, path| {
            let index = usize::try_from(layer.0.checked_sub(1)?).ok()?;
            sources.anchor(path, locations.get(index)?)
        },
    )
    .map_err(|e| format!("{input}: flatten-layer-stack failed: {e}"))?;
    format.encode(&flat.layer, &store)
}

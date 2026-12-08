// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Generates `layerstack_schemas`' tables and typed views from OpenUSD's own
//! schema definitions, and compiles downstream schemas the way OpenUSD's
//! `usdGenSchema` does ([`compile`]).
//!
//! ```text
//! cargo run -p layerstack_schemagen -- --help
//! cargo run -p layerstack_schemagen -- --pxr <site-packages>/pxr --source <OpenUSD> [--check]
//! cargo run -p layerstack_schemagen -- compile <schema.usda> [--out <dir> | --install <dir>] \
//!     [--rust <file.rs>] [--search <dir>]... [--openusd-source <OpenUSD>] [--plugin-root <dir>] \
//!     [--check]
//! ```
//!
//! `compile` writes the `generatedSchema.usda` and `plugInfo.json` that
//! `usdGenSchema` writes for a `schema.usda`, so its schemas load in OpenUSD
//! and in layerstack alike; `plugInfo.json` is built on the one already in
//! `<dir>`, keeping its edits. `--out` writes them as usdGenSchema does,
//! `plugInfo.json` as OpenUSD's template, which its build installs;
//! `--install <dir>` writes both into `<dir>/resources` installed, ready to
//! register (`PXR_PLUGINPATH_NAME=<dir>/resources`). `--rust <file.rs>`
//! writes the library's Rust views and registration, formatted (see
//! [Rust views](compile#rust-views)). Sublayers such as `@usdGeom/schema.usda@`
//! resolve next to the layer naming them, then in each `--search`
//! directory, an OpenUSD checkout's `pxr/usd` (`--openusd-source`) and each
//! `<plugin>/resources` of a plugin directory (`--plugin-root`, such as the
//! usd-core wheel's `pxr/pluginfo`). With `--check` it writes nothing and
//! fails when any file differs. See [`compile`] for the library API.
//!
//! `--pxr` names the `pxr` package of a usd-core wheel, whose
//! `pluginfo/<plugin>/resources` directories hold each schema plugin's
//! `generatedSchema.usda` and `plugInfo.json`. The generator reads the
//! domains `model::DOMAINS` lists, parses each `generatedSchema.usda` with
//! `layerstack_io::usda`, reads its schemas with
//! `layerstack::schema::read_generated_schema`, and takes each schema's
//! kind, base and auto-applies from `plugInfo.json`. Its `SdfMetadata`
//! declarations generate registry fields and typed metadata readers. Standard
//! shader nodes come from the wheel's `usdShaders/shaders/shaderDefs.usda`;
//! the generator composes it before reading ports and defaults so inherited
//! inputs are included.
//!
//! `--source` names a checkout of OpenUSD's sources at the release the wheel
//! is (the generator refuses any other version, from
//! `cmake/defaults/Version.cmake`). Each property's `apiName`, which
//! `generatedSchema.usda` does not keep, is read from its
//! `pxr/usd/<plugin>/schema.usda`; it names the views' accessors. A domain
//! the wheel is built without (`usdMtlx`, which needs `MaterialX`) is read
//! entirely from the source, `pxr/usd/<plugin>/generatedSchema.usda` and
//! `plugInfo.json` (`model::Origin::Source`), and its generated docs say
//! so.
//!
//! It writes `layerstack_schemas/src/generated` (the tables, and the views in
//! `views/`), the domain features of `layerstack_schemas/Cargo.toml`, and
//! the conformance test table `layerstack_conformance/tests/generated`.
//! Run it by hand when OpenUSD is upgraded.
//!
//! With `--check` it writes nothing, and fails when the checked-in files
//! differ from what it would write. Normal generation leaves identical files and
//! their timestamps untouched. Changed files are written completely to unique
//! siblings before replacement; a write failure preserves that file's old output.
//! Publication is atomic per file, not a transaction across the generated tree.
//! Symlink outputs are rejected. This does not promise crash durability or ACL
//! preservation beyond ordinary file permissions.

pub mod compile;
mod emit;
pub mod kinds;
mod library;
mod materialx;
pub mod metadata;
mod model;
mod output;
mod shader_defs;
mod shader_nodes;
mod views;

pub use materialx::MaterialXLibrary;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(test)]
use layerstack::NoAssets;

/// The directories whose every file the generator writes.
const GENERATED_DIRS: &[&str] = &[
    "layerstack_schemas/src/generated",
    "layerstack_schemas/src/generated/views",
];

/// The features block of `layerstack_schemas/Cargo.toml` the generator
/// writes, between these markers.
const FEATURES_BEGIN: &str = "# BEGIN GENERATED FEATURES (layerstack_schemagen)";
const FEATURES_END: &str = "# END GENERATED FEATURES";

/// What `layerstack_schemagen --help` prints: each mode and its flags.
pub const USAGE: &str = "\
layerstack_schemagen: generates layerstack_schemas from OpenUSD's schema definitions,
and compiles schema.usda files as OpenUSD's usdGenSchema does.

Usage:
  layerstack_schemagen --pxr <site-packages>/pxr --source <OpenUSD> [--check]
  layerstack_schemagen compile <schema.usda> [options]
  layerstack_schemagen --shader-defs <shaderDefs.usda> --out <file.rs> [--check]
  layerstack_schemagen --materialx <file.mtlx> --node <NodeDef>... --out <file.rs> [--check]
  layerstack_schemagen --materialx-library <file.mtlx> [--materialx-graphs <graphs.mtlx>]
      --out <file.rs> --attributes-out <file> [--check]
  layerstack_schemagen --kind-plugin <plugInfo.json>... --out <file.rs> [--check]
  layerstack_schemagen --help

Commands:
  (none)     Regenerate layerstack_schemas' tables and views from a usd-core wheel's
             pxr package (--pxr) and the OpenUSD sources at its tag (--source).
  compile    Compile a schema library: generatedSchema.usda, plugInfo.json and
             Rust views. See `layerstack_schemagen compile --help`.

Generators:
  --shader-defs  Typed shader node APIs from a shaderDefs.usda.
  --materialx    Typed APIs for the selected MaterialX NodeDefs (--node, repeatable).
  --materialx-library
                 The signature of every MaterialX NodeDef, packed for materialx::standard_library
                 (--out), and the attributes usdMtlx reads, as a MaterialXAttributes table
                 (--attributes-out), with the nodes of each definition's node graph
                 that usdMtlx reads for primvars (--materialx-graphs).
  --kind-plugin  Kind registrations from plugInfo.json files (repeatable).

Options:
  --check        Write nothing; fail when a checked-in file differs.
  -h, --help     Print this help.

Requirements:
  Every mode formats the Rust it writes, and --check compares, with rustfmt, so
  rustfmt must be on PATH (rustup component add rustfmt). The library functions
  build scripts call, such as generate_shader_library, do not run it.
";

/// What `layerstack_schemagen compile --help` prints.
pub const COMPILE_USAGE: &str = "\
layerstack_schemagen compile: compiles a schema.usda as OpenUSD's usdGenSchema does.

Usage:
  layerstack_schemagen compile <schema.usda> [--out <dir> | --install <dir>]
      [--rust <file.rs>] [--search <dir>]... [--openusd-source <OpenUSD>]
      [--plugin-root <dir>]... [--check]

Outputs (at least one):
  --out <dir>        Write generatedSchema.usda and plugInfo.json into <dir>, as
                     usdGenSchema does, building on a plugInfo.json already there.
  --install <dir>    Write both into <dir>/resources, installed, ready to register
                     (PXR_PLUGINPATH_NAME=<dir>/resources).
  --rust <file.rs>   Write the library's Rust views and registration, formatted
                     with rustfmt, which must be on PATH.

Where sublayers such as @usdGeom/schema.usda@ resolve, after the directory of the
layer naming them, in order:
  --search <dir>               A directory (repeatable).
  --openusd-source <OpenUSD>   An OpenUSD checkout's pxr/usd.
  --plugin-root <dir>          Each <plugin>/resources under <dir>, such as the
                               usd-core wheel's pxr/pluginfo (repeatable).

Options:
  --check        Write nothing; fail when any file differs.
  -h, --help     Print this help.
";

/// Whether `arg` asks for help.
fn is_help(arg: &str) -> bool {
    matches!(arg, "-h" | "--help")
}

/// Runs the generation CLI with the process arguments.
///
/// # Errors
///
/// What failed, as the CLI prints it.
pub fn run() -> Result<String, String> {
    run_with(std::env::args().skip(1))
}

/// Runs the generation CLI with `args`, the arguments after the program
/// name: [`USAGE`] for `help`, `--help`, `-h` or no arguments (the latter
/// as an error), [`COMPILE_USAGE`] for `compile --help`.
///
/// # Errors
///
/// What failed, as the CLI prints it.
pub fn run_with(args: impl IntoIterator<Item = String>) -> Result<String, String> {
    let mut args = args.into_iter().peekable();
    match args.peek().map(String::as_str) {
        None => return Err(format!("no command or flags given\n\n{}", USAGE.trim_end())),
        Some("help") => return Ok(USAGE.trim_end().into()),
        Some("compile") => {
            let mut args = args.skip(1).peekable();
            if args.peek().is_none() {
                return Err(format!(
                    "compile requires a schema.usda\n\n{}",
                    COMPILE_USAGE.trim_end()
                ));
            }
            let args: Vec<String> = args.collect();
            if args.iter().any(|arg| is_help(arg)) {
                return Ok(COMPILE_USAGE.trim_end().into());
            }
            return compile::run(args.into_iter());
        }
        Some(_) => {}
    }
    let args: Vec<String> = args.collect();
    if args.iter().any(|arg| is_help(arg)) {
        return Ok(USAGE.trim_end().into());
    }
    generate(args.into_iter())
}

/// The generation modes other than `compile`.
fn generate(args: impl Iterator<Item = String>) -> Result<String, String> {
    let mut pxr = None;
    let mut source = None;
    let mut check = false;
    let mut definitions = None;
    let mut output = None;
    let mut materialx = None;
    let mut materialx_library = None;
    let mut materialx_graphs = None;
    let mut attributes_output = None;
    let mut kind_plugins = Vec::new();
    let mut selected = Vec::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pxr" => pxr = args.next().map(PathBuf::from),
            "--source" => source = args.next().map(PathBuf::from),
            "--check" => check = true,
            "--shader-defs" => definitions = args.next().map(PathBuf::from),
            "--out" => output = args.next().map(PathBuf::from),
            "--materialx" => materialx = args.next().map(PathBuf::from),
            "--materialx-library" => materialx_library = args.next().map(PathBuf::from),
            "--materialx-graphs" => materialx_graphs = args.next().map(PathBuf::from),
            "--attributes-out" => attributes_output = args.next().map(PathBuf::from),
            "--kind-plugin" => kind_plugins.push(PathBuf::from(
                args.next()
                    .ok_or("--kind-plugin requires a plugInfo.json path")?,
            )),
            "--node" => selected.push(args.next().ok_or("--node requires a NodeDef name")?),
            other => return Err(format!("unknown argument {other}; see `--help`")),
        }
    }
    if !kind_plugins.is_empty() {
        if pxr.is_some()
            || source.is_some()
            || definitions.is_some()
            || materialx.is_some()
            || attributes_output.is_some()
            || !selected.is_empty()
        {
            return Err("--kind-plugin cannot be combined with schema or shader generation".into());
        }
        let output = output.ok_or("--out <Rust file> is required for kind libraries")?;
        let text = rustfmt(&generate_kind_library(&kind_plugins).map_err(|e| e.to_string())?)?;
        if check {
            if fs::read_to_string(&output).ok().as_deref() != Some(text.as_str()) {
                return Err(format!("{} is stale", output.display()));
            }
        } else {
            output::write_if_changed(&output, &text)?;
        }
        return Ok(format!(
            "{} kind library {}",
            if check { "checked" } else { "wrote" },
            output.display()
        ));
    }
    if let Some(path) = materialx_library {
        if pxr.is_some()
            || source.is_some()
            || definitions.is_some()
            || materialx.is_some()
            || !selected.is_empty()
        {
            return Err("--materialx-library cannot be combined with other generators".into());
        }
        let output = output.ok_or("--out <Rust file> is required for a MaterialX library")?;
        let attributes_output = attributes_output
            .ok_or("--attributes-out <file> is required for a MaterialX library")?;
        let library = generate_materialx_signatures(&path, materialx_graphs.as_deref())?;
        let files = [
            (&output, rustfmt(&library.signatures)?),
            (&attributes_output, library.attributes),
        ];
        for (path, text) in &files {
            if check {
                if fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
                    return Err(format!("{} is stale", path.display()));
                }
            } else {
                output::write_if_changed(path, text)?;
            }
        }
        return Ok(format!(
            "{} MaterialX library {} and {}",
            if check { "checked" } else { "wrote" },
            output.display(),
            attributes_output.display()
        ));
    }
    if definitions.is_some() && materialx.is_some() {
        return Err("select either --shader-defs or --materialx".into());
    }
    if !selected.is_empty() && materialx.is_none() {
        return Err("--node requires --materialx".into());
    }
    if let Some(path) = definitions.as_ref().or(materialx.as_ref()) {
        if pxr.is_some() || source.is_some() {
            return Err("--shader-defs cannot be combined with --pxr or --source".into());
        }
        let output = output.ok_or("--out <Rust file> is required for shader libraries")?;
        // Formatted, as a checked-in module is, so `--check` passes on one.
        let text = rustfmt(&if materialx.is_some() {
            generate_materialx_library(
                path,
                &selected.iter().map(String::as_str).collect::<Vec<_>>(),
            )?
        } else {
            generate_shader_library(path)?
        })?;
        if check {
            if fs::read_to_string(&output).ok().as_deref() != Some(text.as_str()) {
                return Err(format!("{} is stale", output.display()));
            }
        } else {
            output::write_if_changed(&output, &text)?;
        }
        return Ok(format!(
            "{} shader library {}",
            if check { "checked" } else { "wrote" },
            output.display()
        ));
    }
    if attributes_output.is_some() {
        return Err("--attributes-out requires --materialx-library".into());
    }
    if materialx_graphs.is_some() {
        return Err("--materialx-graphs requires --materialx-library".into());
    }
    if output.is_some() {
        return Err("--out requires --shader-defs or --materialx".into());
    }
    let pxr = pxr.ok_or("--pxr <site-packages>/pxr is required; see `--help`")?;
    let source = source.ok_or("--source <OpenUSD checkout at the wheel's tag> is required")?;
    let model = model::read(&pxr, &source)?;

    let mut files: Vec<(String, String)> = Vec::new();
    for (name, text) in emit::files(&model)?
        .into_iter()
        .chain(views::files(&model)?)
        .chain(metadata::files(&model)?)
        .chain(shader_nodes::files(&model)?)
        .chain(shader_defs::files(&model)?)
    {
        let path = if name == "shader_node_test_table" {
            "layerstack_conformance/tests/generated/shader_nodes.rs".to_string()
        } else if name == "test_table" {
            "layerstack_conformance/tests/generated/schema_views.rs".to_string()
        } else {
            format!("layerstack_schemas/src/generated/{name}")
        };
        files.push((path, rustfmt(&text)?));
    }
    let manifest = "layerstack_schemas/Cargo.toml";
    let current =
        fs::read_to_string(root.join(manifest)).map_err(|e| format!("{manifest}: {e}"))?;
    files.push((manifest.into(), with_features(&current, &features(&model))?));

    if check {
        let mut stale = Vec::new();
        for (name, text) in &files {
            if fs::read_to_string(root.join(name)).ok().as_deref() != Some(text.as_str()) {
                stale.push(name.clone());
            }
        }
        for dir in GENERATED_DIRS {
            for entry in fs::read_dir(root.join(dir)).map_err(|e| format!("{dir}: {e}"))? {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.path().is_dir() {
                    continue;
                }
                let name = format!("{dir}/{}", entry.file_name().to_string_lossy());
                if !files.iter().any(|(generated, _)| *generated == name) {
                    stale.push(format!("{name} (not generated)"));
                }
            }
        }
        if !stale.is_empty() {
            return Err(format!(
                "stale against OpenUSD {}: {}; regenerate without --check",
                model.version,
                stale.join(", ")
            ));
        }
        return Ok(format!(
            "the generated files match OpenUSD {}",
            model.version
        ));
    }

    for (name, text) in &files {
        let path = root.join(name);
        output::write_if_changed(&path, text)?;
    }
    Ok(format!(
        "wrote {} files for OpenUSD {}",
        files.len(),
        model.version
    ))
}

/// The Cargo features of `layerstack_schemas`: one per domain, enabling
/// the domains it depends on, and `all`; the default is `all` with the
/// embedded `MaterialX` attribute table. Runtime features such as `std`,
/// `simd` and `materialx-attributes` remain owned by the handwritten
/// manifest.
fn features(model: &model::Model) -> String {
    let quoted = |names: &mut dyn Iterator<Item = String>| {
        names
            .map(|n| format!("{n:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = format!(
        "{FEATURES_BEGIN}\n[features]\ndefault = [\"all\", \"materialx-attributes\"]\n# Every domain.\nall = [{}]\n",
        quoted(&mut model.domains.iter().map(|d| views::feature(d.plugin)))
    );
    for domain in &model.domains {
        out.push_str(&format!(
            "{} = [{}]\n",
            views::feature(domain.plugin),
            quoted(&mut domain.dependencies.iter().map(|p| views::feature(p)))
        ));
    }
    out.push_str(FEATURES_END);
    out
}

/// `manifest` with its generated features block replaced by `features`.
fn with_features(manifest: &str, features: &str) -> Result<String, String> {
    let begin = manifest
        .find(FEATURES_BEGIN)
        .ok_or("layerstack_schemas/Cargo.toml has no generated features block")?;
    let end = manifest[begin..]
        .find(FEATURES_END)
        .map(|end| begin + end + FEATURES_END.len())
        .ok_or("layerstack_schemas/Cargo.toml's generated features block has no end")?;
    Ok(format!(
        "{}{features}{}",
        &manifest[..begin],
        &manifest[end..]
    ))
}

/// `source` as `rustfmt` formats it, so the files pass `cargo fmt --check`.
pub(crate) fn rustfmt(source: &str) -> Result<String, String> {
    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout", "--quiet"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| rustfmt_launch_error(&e))?;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(source.as_bytes())
        .map_err(|e| format!("writing to rustfmt: {e}"))?;
    let output = child
        .wait_with_output()
        .map_err(|e| format!("rustfmt: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("rustfmt failed: {}", stderr.trim()));
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

/// Why `rustfmt` could not be started: when it is not on `PATH`, how to
/// install it, since every CLI mode formats the Rust it writes.
fn rustfmt_launch_error(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        format!(
            "rustfmt is not on PATH; the CLI formats the Rust it writes with it \
             (install it with `rustup component add rustfmt`): {error}"
        )
    } else {
        format!("running rustfmt: {error}")
    }
}

/// Generates a standalone Rust module for a local `shaderDefs.usda` library.
///
/// Composes relative sublayers, references and inherited ports. The generated
/// module uses `layerstack` and `layerstack_schemas` (with `usd-shade`) and
/// works with `no_std` plus `alloc`. Inputs preserve authored absence; node
/// defaults are separate functions. Unknown types, invalid symbols, missing
/// assets and composition failures return an error instead of partial output.
/// File loading happens only during generation. Returns unformatted Rust source;
/// build-script consumers do not need an installed `rustfmt` component.
pub fn generate_shader_library(path: impl AsRef<Path>) -> Result<String, String> {
    let mut store = layerstack::InMemoryStore::default();
    let nodes = shader_nodes::read_path(path.as_ref(), &mut store)?;
    render_library(nodes, store)
}

#[cfg(test)]
fn generate_shader_text(text: &str) -> Result<String, String> {
    let mut store = layerstack::InMemoryStore::default();
    let read = layerstack_io::usda::read_usda(
        text,
        layerstack::LayerId(0),
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    );
    if read.diagnostics().next().is_some() {
        return Err(format!(
            "shader definitions: {:?} {:?} {:?}",
            read.parse_diagnostics, read.lower_diagnostics, read.emitted.diagnostics
        ));
    }
    store.insert_layer(read.emitted.layer);
    let nodes = shader_nodes::read_store(layerstack::LayerId(0), &mut store)?;
    render_library(nodes, store)
}

fn render_library(
    nodes: Vec<shader_nodes::Node>,
    store: layerstack::InMemoryStore,
) -> Result<String, String> {
    let model = model::Model {
        nodes,
        definitions: Vec::new(),
        hydra_definitions: Vec::new(),
        version: "custom".into(),
        files: Vec::new(),
        domains: Vec::new(),
        store,
    };
    Ok(shader_nodes::render(&model, true)?.remove(0).1)
}

/// Generates a kind-registration module from explicit `plugInfo.json` files.
///
/// Reads each plugin's `Info.Kinds` as OpenUSD's `KindRegistry` does
/// ([`kinds::read`]): forward bases, bases no plugin declares and cycles
/// are kept, as OpenUSD keeps them. No plugin discovery or execution
/// occurs; whole-line `#` comments are accepted. The module's `KINDS`
/// table and `register` function need `layerstack_schemas` and `alloc`
/// (`no_std` works); `register` adds the kinds to a caller-owned
/// `KindRegistry` and returns those already registered there. Built-in
/// kinds remain the registry's. Returns unformatted Rust for build
/// scripts. CLI: `--kind-plugin <plugInfo.json> [--kind-plugin ...] --out
/// <file> [--check]`.
///
/// AOUSD Core §7.6.2.4.4 and §11.4 (kind/model hierarchy).
///
/// # Errors
///
/// [`kinds::KindLibraryError`]: no file, an unreadable or malformed file,
/// or every declaration OpenUSD refuses (an invalid name, a declaration or
/// `baseKind` of the wrong type, a built-in kind, a kind an earlier plugin
/// declares), each with its plugin, kind and field.
pub fn generate_kind_library(
    paths: &[impl AsRef<Path>],
) -> Result<String, kinds::KindLibraryError> {
    kinds::generate(paths)
}

/// Generates typed USD APIs for explicitly selected `MaterialX` `NodeDefs`.
///
/// Uses `python3` and its standard XML reader during generation only. Local
/// whole-file `XIncludes` and `NodeDef` inheritance are resolved. Generated
/// `DEFINITION` constants preserve the `MaterialX` port names, directions, types
/// and defaults alongside the USD property names and types. The module's
/// `NODE_DEFINITIONS` collects all selected interfaces in identifier order. The sole
/// `surfaceshader` output named `out` uses the USD material terminal name
/// `outputs:surface`. Literal input defaults are available as typed associated
/// functions. Geometry property defaults and output pass-through defaults are
/// descriptors for consumers of the interface.
///
/// `NodeDef` names become USD identifiers. Runtime evaluation requires a
/// compatible renderer registry. Returns unformatted Rust for build scripts.
///
/// # Errors
///
/// Reports unreadable or malformed XML, invalid selections, unsupported port
/// types, invalid defaults and conflicting generated Rust names.
pub fn generate_materialx_library(
    path: impl AsRef<Path>,
    definitions: &[&str],
) -> Result<String, String> {
    let nodes = materialx::read(path.as_ref(), definitions)?;
    render_library(nodes, layerstack::InMemoryStore::default())
}

/// Generates the signature of every `MaterialX` `NodeDef` in `path` and its
/// includes, packed for `layerstack_schemas`' `materialx::standard_library`:
/// name, node, version and ports, which is what OpenUSD's `usdMtlx` matches
/// a node against, as unformatted Rust; and the attributes its parser reads,
/// as the `materialx::MaterialXAttributes` table that pairs with them.
/// `graphs`, a file of the library's node graphs (`materialx/graphs.mtlx`),
/// adds the nodes of each definition's graph that the parser reads for its
/// primvars.
///
/// # Errors
///
/// Reports unreadable or malformed XML, cyclic inheritance, port names or
/// types the packed table cannot spell, and a graph that implements no
/// definition of `path`.
pub fn generate_materialx_signatures(
    path: impl AsRef<Path>,
    graphs: Option<&Path>,
) -> Result<MaterialXLibrary, String> {
    materialx::render_signatures(path.as_ref(), graphs)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cli(args: &[&str]) -> Result<String, String> {
        run_with(args.iter().map(|arg| (*arg).to_owned()))
    }
    #[test]
    fn help_lists_the_commands_and_a_bare_run_prints_it() {
        for help in [&["--help"][..], &["-h"], &["help"], &["--check", "-h"]] {
            let text = cli(help).unwrap();
            assert_eq!(text, USAGE.trim_end(), "{help:?}");
        }
        for mode in [
            "--pxr <site-packages>/pxr --source <OpenUSD>",
            "compile <schema.usda>",
            "--shader-defs",
            "--materialx",
            "--materialx-library",
            "--kind-plugin",
            "Commands:",
        ] {
            assert!(USAGE.contains(mode), "{mode}");
        }
        // A bare run fails with the usage, not with a missing `--pxr`.
        let bare = cli(&[]).unwrap_err();
        assert!(bare.ends_with(USAGE.trim_end()), "{bare}");
        assert!(!bare.contains("is required"), "{bare}");
        for help in [
            &["compile", "--help"][..],
            &["compile", "schema.usda", "-h"],
        ] {
            assert_eq!(cli(help).unwrap(), COMPILE_USAGE.trim_end(), "{help:?}");
        }
        for flag in ["--search", "--openusd-source", "--plugin-root", "--rust"] {
            assert!(COMPILE_USAGE.contains(flag), "{flag}");
        }
        assert!(
            cli(&["compile"])
                .unwrap_err()
                .ends_with(COMPILE_USAGE.trim_end())
        );
        assert!(cli(&["--frobnicate"]).unwrap_err().contains("--help"));
    }
    /// The help names the `rustfmt` the CLI formats with, and a missing
    /// one says how to install it.
    #[test]
    fn a_missing_rustfmt_says_how_to_install_it() {
        assert!(USAGE.contains("rustup component add rustfmt"));
        assert!(COMPILE_USAGE.contains("rustfmt"));
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        let message = rustfmt_launch_error(&missing);
        assert!(
            message.starts_with("rustfmt is not on PATH")
                && message.contains("rustup component add rustfmt"),
            "{message}"
        );
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(rustfmt_launch_error(&denied).starts_with("running rustfmt: "));
    }
    #[test]
    fn rejects_colliding_and_invalid_generated_names() {
        for ports in [
            "float inputs:new",
            "float inputs:foo\nfloat inputs:foo_input",
            "float inputs:type",
        ] {
            let text = format!(
                "#usda 1.0\ndef Shader \"Foo\" {{\nuniform token info:id = \"Foo\"\n{ports}\n}}"
            );
            assert!(generate_shader_text(&text).is_err(), "{ports}");
        }
        assert!(generate_shader_text("#usda 1.0\ndef Shader \"Foo\" {}").is_err());
    }
    #[test]
    fn rejects_names_that_shadow_generated_imports_or_prelude_types() {
        for id in [
            "Shader",
            "ShaderEdit",
            "Scene",
            "SchemaEdit",
            "Value",
            "PathId",
            "PropertyType",
            "Port",
            "PortEdit",
            "PortError",
            "Deref",
            "Arc",
            "NodeDefApiImplementationSource",
            "Option",
            "Result",
            "Some",
            "None",
            "Ok",
            "Err",
            "Vec",
            "Box",
        ] {
            let text =
                format!("#usda 1.0\ndef Shader \"Node\" {{\nuniform token info:id = {id:?}\n}}");
            assert!(generate_shader_text(&text).is_err(), "{id}");
        }
    }
    #[test]
    fn library_identifiers_are_not_rust_path_fragments() {
        let text = r#"#usda 1.0
        def Shader "Node" {
            uniform token info:id = "crate::literal"
            string inputs:label = "crate::example" (
                doc = "The standard `crate::example` uses alloc::sync::Arc::from"
            )
        }"#;
        let generated = generate_shader_text(text).unwrap();
        assert!(generated.contains(r#"ID: &'static str = "crate::literal""#));
    }
    #[test]
    fn materialx_selection_bounds_the_supported_interface() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../layerstack_conformance/fixtures/custom_nodes/nodes.mtlx");
        assert!(
            generate_materialx_library(&path, &[])
                .unwrap_err()
                .contains("select at least")
        );
        assert!(
            generate_materialx_library(&path, &["missing"])
                .unwrap_err()
                .contains("unknown NodeDef")
        );
        assert!(
            generate_materialx_library(&path, &["ND_unsupported"])
                .unwrap_err()
                .contains("unsupported MaterialX type")
        );
        assert!(
            generate_materialx_library(&path, &["ND_paint", "ND_paint"])
                .unwrap_err()
                .contains("duplicate")
        );
    }
    /// The CLI formats a shader module as it does a `MaterialX` one, so a
    /// module formatted before check-in passes `--check`.
    #[test]
    fn shader_defs_cli_writes_and_checks_a_formatted_module() {
        let definitions = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../layerstack_conformance/fixtures/custom_nodes/shaderDefs.usda");
        let out = std::env::temp_dir().join(format!(
            "layerstack-schemagen-shader-defs-{}.rs",
            std::process::id()
        ));
        let (definitions, out_text) =
            (definitions.display().to_string(), out.display().to_string());
        let args = [
            "--shader-defs",
            definitions.as_str(),
            "--out",
            out_text.as_str(),
        ];
        let check = [&args[..], &["--check"]].concat();
        let run = || -> Result<(String, String), String> {
            cli(&args)?;
            let written = fs::read_to_string(&out).map_err(|e| e.to_string())?;
            // As a module is checked in: formatted.
            let formatted = rustfmt(&written)?;
            fs::write(&out, &formatted).map_err(|e| e.to_string())?;
            cli(&check)?;
            Ok((written, formatted))
        };
        let result = run();
        let _ = fs::remove_file(&out);
        let (written, formatted) = result.unwrap();
        assert_eq!(written, formatted, "the CLI writes formatted Rust");
    }
    #[test]
    fn missing_assets_fail_instead_of_dropping_ports() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../layerstack_conformance/fixtures/custom_nodes/missing.usda");
        assert!(generate_shader_library(path).is_err());
    }
}

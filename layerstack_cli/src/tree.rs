// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Display the composed prim hierarchy as an ASCII tree (`layerstack tree`).

use super::{
    json_string,
    query::{self, Arguments},
    stage::{self, Document, QueryError},
};
use layerstack::{Prim, PropertyKind, ResolvedValue, Specifier, Value};
use std::{
    ffi::OsString,
    io::{self, Write},
};

const HELP: &str = "\
Usage: layerstack tree [OPTIONS] STAGE [PRIM]

Display the composed prim hierarchy of a stage as an ASCII tree.
Optionally starts at PRIM (an absolute prim path such as /World).

Options:
      --simple       Omit type names, status flags, metadata and properties
      --properties   List authored attributes and relationships under each prim
      --attributes   List authored attributes under each prim
      --metadata     Show key stage and prim metadata (defaultPrim, upAxis, kind, ...)
      --depth N      Maximum prim depth below the starting prim (0 shows root only)
      --unloaded     Compose without loading payloads
      --json         Emit the hierarchy as structured JSON
  -h, --help         Show this help message

Exit status: 0 displayed, 2 invalid usage, missing prim or incomplete stage.
";

#[derive(Clone, Copy, Debug)]
struct Config {
    simple: bool,
    show_attributes: bool,
    show_relationships: bool,
    metadata: bool,
    max_depth: Option<usize>,
    unloaded: bool,
}

struct PropertyNode {
    name: String,
    kind: &'static str,
    type_name: Option<String>,
}

struct TreeNode {
    name: String,
    path: String,
    specifier: &'static str,
    type_name: Option<String>,
    active: bool,
    loaded: bool,
    has_payload: bool,
    defined: bool,
    abstract_: bool,
    instance: bool,
    metadata: Vec<(&'static str, String)>,
    properties: Vec<PropertyNode>,
    children: Vec<usize>,
}

struct TreeReport {
    stage: String,
    root_path: String,
    stage_metadata: Vec<(&'static str, String)>,
    nodes: Vec<TreeNode>,
    config: Config,
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<u8, String> {
    query::run_report(
        args,
        out,
        HELP,
        &["--depth"],
        &[
            "--simple",
            "--properties",
            "--attributes",
            "--metadata",
            "--unloaded",
        ],
        build_report,
        |out, report, json| {
            if json {
                write_json(out, report)?;
            } else {
                write_ascii(out, report)?;
            }
            Ok(0)
        },
    )
}

fn build_report(args: Arguments) -> Result<TreeReport, QueryError> {
    let (stage_path, prim_path) = match args.positional.as_slice() {
        [stage] => (stage.as_str(), "/"),
        [stage, prim] => (stage.as_str(), prim.as_str()),
        _ => {
            return Err(QueryError(
                "usage",
                "expected STAGE and an optional PRIM".into(),
            ));
        }
    };
    let config = Config {
        simple: args.switch("--simple"),
        show_attributes: args.switch("--attributes") || args.switch("--properties"),
        show_relationships: args.switch("--properties"),
        metadata: args.switch("--metadata"),
        max_depth: args
            .option("--depth")?
            .map(str::parse)
            .transpose()
            .map_err(|_| QueryError("usage", "--depth expects a non-negative integer".into()))?,
        unloaded: args.switch("--unloaded"),
    };
    let doc = stage::open_hierarchy(stage_path, config.unloaded)?;
    let store = doc.store();
    let id = store.try_path(prim_path).map_err(|e| {
        QueryError(
            "invalid_path",
            format!("{prim_path}: {e}; expected an absolute prim path"),
        )
    })?;
    let prim = doc.view().prim(id).ok_or_else(|| {
        QueryError(
            "missing_prim",
            format!("{stage_path}: no composed prim at {prim_path}"),
        )
    })?;

    let stage_metadata = if config.metadata && !config.simple {
        collect_stage_metadata(&doc)
    } else {
        Vec::new()
    };

    // Keep traversal, rendering and destruction iterative for deep namespaces.
    let mut nodes: Vec<TreeNode> = Vec::new();
    let mut pending = vec![(prim, 0, None::<usize>)];
    while let Some((prim, depth, parent)) = pending.pop() {
        let index = nodes.len();
        if let Some(parent) = parent {
            nodes[parent].children.push(index);
        }
        nodes.push(build_node(&doc, prim, config));
        if config.max_depth.is_none_or(|limit| depth < limit) {
            let first = pending.len();
            pending.extend(
                prim.all_children()
                    .map(|child| (child, depth + 1, Some(index))),
            );
            pending[first..].reverse();
        }
    }

    Ok(TreeReport {
        stage: stage_path.into(),
        root_path: store.paths().display(id, store.tokens()),
        stage_metadata,
        nodes,
        config,
    })
}

fn collect_stage_metadata(doc: &Document) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    let stage = doc.stage().stage();
    let store = doc.store();
    let tokens = store.tokens();

    if let Some(default_prim) = doc.view().default_prim() {
        fields.push((
            "defaultPrim",
            store.paths().display(default_prim.path(), tokens),
        ));
    }
    for key in [
        "upAxis",
        "metersPerUnit",
        "startTimeCode",
        "endTimeCode",
        "timeCodesPerSecond",
        "framesPerSecond",
    ] {
        if stage.has_authored_metadata(key, store)
            && let Some(value) = stage.layer_metadata(key, store)
        {
            fields.push((key, format_scalar(&value, store)));
        }
    }
    fields
}

fn collect_prim_metadata(doc: &Document, prim: Prim<'_>) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    let store = doc.store();
    let tokens = store.tokens();

    if let Some(kind) = prim.metadata("kind")
        && let ResolvedValue::Scalar(value) = kind.value()
    {
        fields.push(("kind", format_scalar(value, store)));
    }
    if let Some(schemas) = prim.metadata("apiSchemas")
        && let ResolvedValue::TokenList(list) = schemas.value()
        && !list.is_empty()
    {
        let names: Vec<_> = list.iter().map(|t| tokens.resolve(*t)).collect();
        fields.push(("apiSchemas", format!("[{}]", names.join(", "))));
    }
    if let Some(inst) = prim.metadata("instanceable")
        && let ResolvedValue::Scalar(Value::Bool(true)) = inst.value()
    {
        fields.push(("instanceable", String::from("true")));
    }
    if !prim.is_active() {
        fields.push(("active", String::from("false")));
    }
    let variants = prim.variant_selections();
    if !variants.is_empty() {
        let pairs: Vec<_> = variants
            .into_iter()
            .map(|(set, sel)| format!("{set}={sel}"))
            .collect();
        fields.push(("variants", format!("{{{}}}", pairs.join(", "))));
    }
    fields
}

fn format_scalar(value: &Value, store: &layerstack::InMemoryStore) -> String {
    match value {
        Value::Token(id) => store.tokens().resolve(*id).into(),
        Value::String(s) => s.as_ref().into(),
        other => other.to_string(),
    }
}

fn build_node(doc: &Document, prim: Prim<'_>, config: Config) -> TreeNode {
    let store = doc.store();
    let path = store.paths().display(prim.path(), store.tokens());
    let name = if path == "/" {
        String::from("/")
    } else {
        prim.name().into()
    };
    let specifier = match prim.specifier() {
        Specifier::Def => "def",
        Specifier::Over => "over",
        Specifier::Class => "class",
    };

    let metadata = if config.metadata && !config.simple {
        collect_prim_metadata(doc, prim)
    } else {
        Vec::new()
    };

    let mut properties = Vec::new();
    if !config.simple && (config.show_attributes || config.show_relationships) {
        for prop in prim.authored_properties() {
            match prop.kind() {
                PropertyKind::Attribute if config.show_attributes => {
                    let type_name = prop
                        .as_attribute()
                        .and_then(|a| a.type_name().map(str::to_owned));
                    properties.push(PropertyNode {
                        name: prop.name().into(),
                        kind: "attribute",
                        type_name,
                    });
                }
                PropertyKind::Relationship if config.show_relationships => {
                    properties.push(PropertyNode {
                        name: prop.name().into(),
                        kind: "relationship",
                        type_name: None,
                    });
                }
                _ => {}
            }
        }
    }

    TreeNode {
        name,
        path,
        specifier,
        type_name: prim.type_name().map(str::to_owned),
        active: prim.is_active(),
        loaded: prim.is_loaded(),
        has_payload: prim.has_authored_payloads(),
        defined: prim.is_defined(),
        abstract_: prim.is_abstract(),
        instance: prim.is_instance(),
        metadata,
        properties,
        children: Vec::new(),
    }
}

fn write_ascii(out: &mut impl Write, report: &TreeReport) -> io::Result<()> {
    let config = report.config;
    let root = &report.nodes[0];
    let root_label = if root.path == "/" {
        format_root_label(&report.stage_metadata, config)
    } else {
        format_prim_label(root, true, config)
    };
    writeln!(out, "{root_label}")?;

    // Each frame retains only the next child and the indentation at that depth.
    let mut stack = vec![(0, 0)];
    let mut prefix = String::new();
    write_properties(out, root, &prefix)?;
    while let Some((node, next_child)) = stack.last_mut() {
        let parent = &report.nodes[*node];
        let Some(&index) = parent.children.get(*next_child) else {
            stack.pop();
            prefix.truncate(prefix.len().saturating_sub(4));
            continue;
        };
        *next_child += 1;
        let last = *next_child == parent.children.len();
        let branch = if last { "`-- " } else { "|-- " };
        let child = &report.nodes[index];
        let label = format_prim_label(child, false, config);
        writeln!(out, "{prefix}{branch}{label}")?;
        prefix.push_str(if last { "    " } else { "|   " });
        write_properties(out, child, &prefix)?;
        stack.push((index, 0));
    }
    Ok(())
}

fn format_root_label(stage_metadata: &[(&'static str, String)], config: Config) -> String {
    if config.simple || stage_metadata.is_empty() {
        return String::from("/");
    }
    let pairs: Vec<_> = stage_metadata
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    format!("/ {{{}}}", pairs.join(", "))
}

fn format_prim_label(node: &TreeNode, use_full_path: bool, config: Config) -> String {
    let mut label = if use_full_path {
        node.path.clone()
    } else {
        node.name.clone()
    };
    if config.simple {
        return label;
    }
    if let Some(ty) = &node.type_name {
        label.push_str(" [");
        label.push_str(ty);
        label.push(']');
    }
    let mut tags = Vec::new();
    if node.specifier == "over" {
        tags.push("over");
    } else if node.specifier == "class" {
        tags.push("class");
    }
    if !node.active {
        tags.push("inactive");
    }
    if node.has_payload && !node.loaded {
        tags.push("unloaded payload");
    }
    if node.instance {
        tags.push("instance");
    }
    if !tags.is_empty() {
        label.push_str(" (");
        label.push_str(&tags.join(", "));
        label.push(')');
    }
    if !node.metadata.is_empty() {
        let pairs: Vec<_> = node
            .metadata
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        label.push_str(" {");
        label.push_str(&pairs.join(", "));
        label.push('}');
    }
    label
}

fn write_properties(out: &mut impl Write, node: &TreeNode, prefix: &str) -> io::Result<()> {
    for (index, prop) in node.properties.iter().enumerate() {
        let last = node.children.is_empty() && index + 1 == node.properties.len();
        let branch = if last { "`-- " } else { "|-- " };
        match (prop.kind, &prop.type_name) {
            ("attribute", Some(ty)) => writeln!(out, "{prefix}{branch}.{} [{ty}]", prop.name)?,
            ("attribute", None) => writeln!(out, "{prefix}{branch}.{}", prop.name)?,
            _ => writeln!(out, "{prefix}{branch}.{} (rel)", prop.name)?,
        }
    }
    Ok(())
}

fn write_json(out: &mut impl Write, report: &TreeReport) -> io::Result<()> {
    let config = report.config;
    out.write_all(b"{\"stage\":")?;
    json_string(out, Some(&report.stage))?;
    out.write_all(b",\"root\":")?;
    json_string(out, Some(&report.root_path))?;
    if config.metadata && !config.simple {
        out.write_all(b",\"metadata\":{")?;
        for (i, (k, v)) in report.stage_metadata.iter().enumerate() {
            if i > 0 {
                out.write_all(b",")?;
            }
            json_string(out, Some(k))?;
            out.write_all(b":")?;
            json_string(out, Some(v))?;
        }
        out.write_all(b"}")?;
    }
    out.write_all(b",\"tree\":")?;
    write_json_node(out, &report.nodes[0], config)?;
    let mut stack = vec![(0, 0)];
    while let Some((index, next_child)) = stack.last_mut() {
        let Some(&child) = report.nodes[*index].children.get(*next_child) else {
            out.write_all(b"]}")?;
            stack.pop();
            continue;
        };
        if *next_child != 0 {
            out.write_all(b",")?;
        }
        *next_child += 1;
        write_json_node(out, &report.nodes[child], config)?;
        stack.push((child, 0));
    }
    writeln!(out, "}}")
}

fn write_json_node(out: &mut impl Write, node: &TreeNode, config: Config) -> io::Result<()> {
    out.write_all(b"{\"name\":")?;
    json_string(out, Some(&node.name))?;
    out.write_all(b",\"path\":")?;
    json_string(out, Some(&node.path))?;
    if !config.simple {
        out.write_all(b",\"specifier\":")?;
        json_string(out, Some(node.specifier))?;
        out.write_all(b",\"type\":")?;
        json_string(out, node.type_name.as_deref())?;
        write!(
            out,
            ",\"active\":{},\"loaded\":{},\"hasPayload\":{},\"defined\":{},\"abstract\":{},\"instance\":{}",
            node.active, node.loaded, node.has_payload, node.defined, node.abstract_, node.instance
        )?;
        if config.metadata {
            out.write_all(b",\"metadata\":{")?;
            for (i, (k, v)) in node.metadata.iter().enumerate() {
                if i > 0 {
                    out.write_all(b",")?;
                }
                json_string(out, Some(k))?;
                out.write_all(b":")?;
                json_string(out, Some(v))?;
            }
            out.write_all(b"}")?;
        }
        if config.show_attributes || config.show_relationships {
            out.write_all(b",\"properties\":[")?;
            for (i, prop) in node.properties.iter().enumerate() {
                if i > 0 {
                    out.write_all(b",")?;
                }
                out.write_all(b"{\"name\":")?;
                json_string(out, Some(&prop.name))?;
                out.write_all(b",\"kind\":")?;
                json_string(out, Some(prop.kind))?;
                out.write_all(b",\"type\":")?;
                json_string(out, prop.type_name.as_deref())?;
                out.write_all(b"}")?;
            }
            out.write_all(b"]")?;
        }
    }
    out.write_all(b",\"children\":[")
}

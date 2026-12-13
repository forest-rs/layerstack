// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Detached shading observations. The schema engine owns connection order,
//! node graph traversal and context fallback (AOUSD Core §12.4, `UsdShade`).

use crate::{
    abi::LsList,
    document::{Document, Failure},
    navigation,
};
use layerstack::{PathId, PropertyPath};
use layerstack_schemas::{
    PrimView, Scene,
    shading::{MaterialTerminal, Port, PortKind, ShadingIssue, ValueSourceKind},
    usd_shade::{Material, Shader},
};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct Shading {
    pub id: Option<String>,
    pub implementation: String,
    pub base: String,
    pub metadata: LsList,
    pub ports: Vec<PortRow>,
    pub inputs: usize,
}

#[derive(Debug)]
pub(crate) struct PortRow {
    pub name: String,
    pub ty: String,
    pub authored: bool,
    pub metadata: LsList,
    pub connections: LsList,
    pub invalid: LsList,
}

fn metadata(entries: Vec<(Arc<str>, String)>) -> LsList {
    LsList(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn prim_path(doc: &Document, path: PathId) -> String {
    doc.store().paths().display(path, doc.store().tokens())
}

fn properties(doc: &Document, paths: Vec<PropertyPath>) -> LsList {
    let store = doc.store();
    LsList(
        paths
            .into_iter()
            .map(|p| (p.display(store.paths(), store.tokens()), String::new()))
            .collect(),
    )
}

pub(crate) fn inspect(doc: &Document, path: &str, authored_only: u32) -> Result<Shading, Failure> {
    if authored_only > 1 {
        return Err(Failure::argument("authored_only must be zero or one"));
    }
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let at = navigation::prim(doc, path)?.path();
    let prim = PrimView::new(scene, at);
    let mut ports = Vec::new();
    let mut inputs = 0;
    for kind in [PortKind::Input, PortKind::Output] {
        for port in prim.ports(kind) {
            let authored = port.is_authored();
            if authored_only != 0 && !authored {
                continue;
            }
            let connected = port.connected_sources();
            ports.push(PortRow {
                name: port.name().into(),
                ty: port
                    .property_type()
                    .map_or_else(String::new, |ty| ty.type_name().into()),
                authored,
                metadata: metadata(port.sdr_metadata_strings()),
                connections: properties(doc, connected.sources),
                invalid: LsList(navigation::targets(doc, connected.invalid)),
            });
        }
        if kind == PortKind::Input {
            inputs = ports.len();
        }
    }
    let shader = Shader::get(&scene, at);
    let node = shader.as_ref().map(|s| s.node_def_api());
    Ok(Shading {
        id: node.as_ref().and_then(|n| n.id()).map(|id| id.to_string()),
        implementation: node.map_or_else(String::new, |n| {
            n.implementation_source()
                .map_or_else(|| "id".into(), |s| s.as_str().to_owned())
        }),
        base: Material::get(&scene, at)
            .and_then(|m| m.base_material_path())
            .map_or_else(String::new, |base| prim_path(doc, base)),
        metadata: metadata(shader.map_or_else(Vec::new, |s| s.sdr_metadata_strings())),
        ports,
        inputs,
    })
}

#[derive(Debug)]
pub(crate) struct Trace {
    pub shader: String,
    pub context: Option<String>,
    pub issues: LsList,
    // The last element is the producer. Keep paths only once per branch.
    pub sources: Vec<(ValueSourceKind, LsList)>,
}

fn issues(doc: &Document, found: &[ShadingIssue]) -> LsList {
    let store = doc.store();
    LsList(
        found
            .iter()
            .map(|issue| {
                let (code, path) = issue.diagnostic();
                (code.to_owned(), path.display(store.paths(), store.tokens()))
            })
            .collect(),
    )
}

pub(crate) fn terminal(
    doc: &Document,
    path: &str,
    name: &str,
    contexts: &[&str],
) -> Result<Trace, Failure> {
    let terminal = match name {
        "surface" => MaterialTerminal::Surface,
        "volume" => MaterialTerminal::Volume,
        "displacement" => MaterialTerminal::Displacement,
        _ => {
            return Err(Failure::argument(
                "expected surface, displacement or volume",
            ));
        }
    };
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let material = Material::get(&scene, navigation::prim(doc, path)?.path())
        .ok_or_else(|| Failure::missing("prim.not_found", path))?;
    let source = material.compute_terminal_source(terminal, contexts);
    Ok(Trace {
        shader: source
            .shader
            .map_or_else(String::new, |path| prim_path(doc, path)),
        context: source.context,
        issues: issues(doc, &source.trace.issues),
        sources: source
            .trace
            .sources
            .into_iter()
            .map(|s| (ValueSourceKind::ShaderOutput, properties(doc, s.chain)))
            .collect(),
    })
}

pub(crate) fn values(doc: &Document, path: &str) -> Result<Trace, Failure> {
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let port = doc
        .store()
        .try_property_path(path)
        .ok()
        .and_then(|p| Port::get(&scene, p))
        .ok_or_else(|| Failure::missing("prim.not_found", path))?;
    let trace = port.value_sources();
    Ok(Trace {
        shader: String::new(),
        context: None,
        issues: issues(doc, &trace.issues),
        sources: trace
            .sources
            .into_iter()
            .map(|s| (s.kind, properties(doc, s.chain)))
            .collect(),
    })
}

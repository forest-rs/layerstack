// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{Document, QueryError, Scene, stage};
use layerstack_io::Storage;
use layerstack_mtlx::sdr::{
    ShaderNodeOptions, shader_node_for, shader_nodes, standard_shader_nodes,
};
use layerstack_schemas::sdr::{
    ShaderDefinitionOptions, ShaderImplementation, ShaderNode, ShaderNodeRegistry,
    SourceAssetRequest, parse_shader_definition_for, parse_shader_definitions,
    shader_source_requests,
};
use std::{fs, path::Path, sync::Arc};

pub(super) fn registry(
    doc: &Document,
    paths: &[&str],
) -> Result<Arc<ShaderNodeRegistry>, QueryError> {
    let mut registry = ShaderNodeRegistry::openusd();
    let _ = registry.register_all(standard_shader_nodes(&ShaderNodeOptions::default()));
    if paths.is_empty() {
        return Ok(Arc::new(registry));
    }
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let locations = doc.layer_locations();
    let requests: Vec<_> = shader_source_requests(&scene)
        .into_iter()
        .filter_map(
            |request| match request.implementation.anchored_by(&locations) {
                ShaderImplementation::SourceAsset(asset) => Some(asset),
                _ => None,
            },
        )
        .collect();
    for &path in paths {
        let failed = |message| QueryError("shader_defs", format!("{path}: {message}"));
        let identifier = doc
            .storage()
            .identify(path, None)
            .map_err(|e| failed(e.to_string()))?;
        // USD anchors use forward slashes. Filesystem identifiers use native
        // separators. Match paths and register under the original request key.
        let matching = requests.iter().filter(|request| {
            request.anchored_identifier.as_deref().map(Path::new) == Some(Path::new(&identifier))
        });
        let nodes = read(&identifier, matching, &mut registry).map_err(failed)?;
        if nodes.is_empty() {
            return Err(failed("no shader definitions".into()));
        }
        if let Some(error) = registry.register_all(nodes).conflicts.first() {
            return Err(failed(error.to_string()));
        }
    }
    Ok(Arc::new(registry))
}

fn read<'a>(
    path: &str,
    requests: impl Iterator<Item = &'a SourceAssetRequest>,
    registry: &mut ShaderNodeRegistry,
) -> Result<Vec<ShaderNode>, String> {
    if Path::new(path).extension().is_some_and(|ext| ext == "mtlx") {
        let xml = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut doc = layerstack_mtlx::parse_mtlx(&xml).map_err(|e| e.to_string())?;
        doc.source_uri = Some(path.into());
        let options = ShaderNodeOptions::default();
        let definitions = shader_nodes(&doc, &options);
        if let Some(include) = definitions.unresolved_includes.first() {
            return Err(format!("unresolved MaterialX include {}", include.href));
        }
        for request in requests {
            if let Some(node) = shader_node_for(&doc, request, &options)
                .nodes
                .into_iter()
                .next()
            {
                registry.register_source(request.key(), node);
            }
        }
        return Ok(definitions.nodes);
    }
    let doc = stage::open_with(path, stage::schema_options()).map_err(|e| e.1)?;
    let scene = Scene::new(doc.stage().stage(), doc.store());
    let resolver = doc.layer_locations();
    let options = ShaderDefinitionOptions::new().anchored_by(&resolver);
    for request in requests {
        if let Some(node) = parse_shader_definition_for(&scene, request, &options)
            .nodes
            .into_iter()
            .next()
        {
            registry.register_source(request.key(), node);
        }
    }
    Ok(parse_shader_definitions(&scene, &options).nodes)
}

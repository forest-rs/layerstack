# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""List upstream texture assets and broken connections for mesh surface bindings."""

import argparse
import json
from pathlib import Path

from layerstack import LayerstackError, Prim, Stage


def inspect_material(material: Prim, contexts: list[str]) -> dict:
    surface = material.material_terminal(contexts=contexts)
    issues = [{"kind": i.kind, "at": i.at} for i in surface.issues]
    pending = [s.attribute.prim for s in surface.sources]
    visited = set()
    textures = {}
    while pending:
        shader = pending.pop()
        if shader.path in visited:
            continue
        visited.add(shader.path)
        node = shader.inspect_shading()
        for port in node.inputs.values():
            trace = port.value_sources()
            for issue in trace.issues:
                issues.append({"input": port.attribute.path, "kind": issue.kind, "at": issue.at})
            for source in trace.sources:
                if source.kind == "shaderOutput":
                    pending.append(source.attribute.prim)
                elif node.shader_id == "UsdUVTexture" and port.name == "file":
                    try:
                        textures[source.attribute.path] = source.attribute.read_scalar().value.value
                    except LayerstackError as error:
                        issues.append({"kind": error.code, "at": source.attribute.path})

    return {
        "context": surface.context,
        "surface": surface.shader.path if surface.shader else None,
        "textures": textures,
        "issues": issues,
    }


def audit(scene: Path, contexts: list[str]) -> dict:
    materials = {}
    bindings = {}
    with Stage.open(scene) as stage:
        for mesh in stage.traverse(is_a="Mesh", instance_proxies=True):
            binding = mesh.material_binding()
            if binding is None:
                continue
            bindings[mesh.path] = binding.target
            if binding.resolved and binding.target not in materials:
                materials[binding.target] = inspect_material(stage.prim(binding.target), contexts)
    return {"bindings": bindings, "materials": materials}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--context", action="append", default=[], help="Render context in preference order")
    args = parser.parse_args()
    print(json.dumps(audit(args.scene, args.context), indent=2, sort_keys=True))

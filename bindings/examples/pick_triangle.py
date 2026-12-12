# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Map a renderer's triangle selection back to its USD face, points and binding."""

import argparse
from dataclasses import asdict
import json

from layerstack import Stage


def pick(stage: Stage, path: str, triangle: int, time: float | None, uv_sets: list[str]) -> dict:
    mesh = stage.read_mesh(path, time=time, uv_sets=uv_sets)
    if not 0 <= triangle < len(mesh.triangle_faces):
        raise ValueError(f"Expected a triangle in [0, {len(mesh.triangle_faces)})")

    first = triangle * 3
    group = next(r for r in mesh.ranges if r.first <= first < r.first + r.count)
    binding = stage.prim(group.subset_path or path).material_binding()
    channels = dict(mesh.uv_sets)
    if mesh.st is not None:
        channels["st"] = mesh.st

    corners = []
    for v in mesh.indices[first:first + 3]:
        corners.append({
            "point": mesh.vertex_points[v],
            "localPosition": list(mesh.positions[3*v:3*v+3]),
            "uv": {name: list(values[2*v:2*v+2]) for name, values in channels.items()},
        })
    return {
        "mesh": path,
        "face": mesh.triangle_faces[triangle],
        "subset": group.subset_path,
        "binding": asdict(binding) if binding else None,
        "corners": corners,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene")
    parser.add_argument("mesh")
    parser.add_argument("triangle", type=int)
    parser.add_argument("--time", type=float)
    parser.add_argument("--uv", action="append", default=[])
    args = parser.parse_args()
    with Stage.open(args.scene) as stage:
        try:
            result = pick(stage, args.mesh, args.triangle, args.time, args.uv)
        except ValueError as error:
            parser.error(str(error))
        print(json.dumps(result, indent=2))

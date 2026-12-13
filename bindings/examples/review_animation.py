# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Inventory animated attributes and property links on a composed USD stage."""

import argparse
import json
from pathlib import Path

from layerstack import Stage, ValueSourceKind


def review(scene: Path, *, instance_proxies: bool = False) -> dict:
    with Stage.open(scene) as stage:
        report = stage.open_report()
        assets = stage.asset_status()
        if report.has_errors or assets:
            raise SystemExit(f"Incomplete scene {report.failures} {report.diagnostics} {assets}")

        default = stage.default_prim()
        tracks = []
        links = []
        for prim in stage.traverse(instance_proxies=instance_proxies):
            for attr in prim.attributes(authored_only=True):
                times = attr.time_samples()
                count = "samples"
                if not times and attr.value_source(time=0).kind == ValueSourceKind.SPLINE:
                    with attr.spline() as curve:
                        times = [k.time for k in curve.knots()]
                    count = "knots"
                if times:
                    tracks.append({
                        "path": attr.path, count: len(times),
                        "start": times[0], "end": times[-1],
                        "specs": [
                            {"layer": site.identifier, "path": site.spec_path,
                             "offset": site.offset, "scale": site.scale}
                            for site in attr.property_stack()
                        ],
                    })
                sources = attr.connections()
                if sources:
                    links.append({"path": attr.path, "connections": sources})

            for rel in prim.relationships(authored_only=True):
                targets = rel.targets()
                forwarded = rel.targets(forwarded=True)
                if targets:
                    link = {"path": rel.path, "targets": targets}
                    if forwarded != targets:
                        link["forwarded"] = forwarded
                    links.append(link)

        result = {"defaultPrim": default.path if default else None, "tracks": tracks, "links": links}
        if instance_proxies:
            result["prototypeGroups"] = [group.instances for group in stage.prototypes()]
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--instance-proxies", action="store_true",
                        help="inspect each native instance and list shared prototypes")
    args = parser.parse_args()
    print(json.dumps(review(args.scene, instance_proxies=args.instance_proxies), indent=2, allow_nan=False))

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Print a JSON inventory of composed meshes, in stage units."""

import argparse
import json
from pathlib import Path

from layerstack import Stage


def inventory(scene: Path) -> list[dict]:
    with Stage.open(scene) as stage:
        report = stage.open_report()
        assets = stage.asset_status()
        if report.has_errors or assets:
            raise SystemExit(f"Incomplete stage {report.failures} {report.diagnostics} {assets}")
        rows = stage.inspect(report_bounds_errors=True)

    # All the data in the snapshot survives closing the stage.
    return [
        {
            "path": row.path,
            "matrix": row.world_transform,
            "min": row.world_bounds.minimum if row.world_bounds else None,
            "max": row.world_bounds.maximum if row.world_bounds else None,
            "boundsError": vars(row.bounds_error) if row.bounds_error else None,
            "target": row.material_binding.target if row.material_binding else None,
            "resolved": row.material_binding.resolved if row.material_binding else None,
        }
        for row in rows if row.is_mesh
    ]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    print(json.dumps(inventory(parser.parse_args().scene), indent=2, allow_nan=False))

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Raise one of two roofs without editing the shared canopy asset."""

import argparse
from pathlib import Path

from layerstack import LayerstackError, LoadReport, Stage, ValueEdit


def check_load(stage: Stage, report: LoadReport) -> None:
    for failure in report.failures:
        print(f"{failure.identifier}  {failure.code}  {failure.message}")
    for diagnostic in report.diagnostics:
        print(diagnostic.message)
    remaining = stage.asset_status()
    for asset in remaining:
        print(f"{asset.asset_path} needed by {', '.join(asset.prims)}")
    if report.has_errors or remaining:
        raise SystemExit("Incomplete market. Check canopy.usdc in the output directory.")


def assemble(directory: Path) -> None:
    # The layout lives in the application. Its identifiers are relative to
    # the eventual output, so the finished scene can move with its assets.
    layout = Path(__file__).with_name("market.usda").read_bytes()
    assets = {"canopy.usdc": directory / "canopy.usdc"}
    with Stage.open_bytes("market.usda", layout) as stage, stage.root_layer() as root:
        # Several prims can request the same source. Read each only once.
        for identifier in sorted({item.identifier for item in stage.pending_assets()}):
            source = assets.get(identifier)
            stage.supply_asset(identifier, source.read_bytes() if source and source.is_file() else None)

        check_load(stage, stage.load_supplied())

        roof = "/Market/East/Roof"
        if not stage.inspect_schema(roof).is_a("Mesh"):
            raise SystemExit(f"{roof} must reference a Mesh")

        # Double the rise above the eaves. Author positions and their local
        # bounds together so a reader never sees a stale extent.
        with (
            stage.read_numeric(roof + ".points") as points,
            stage.read_numeric(roof + ".extent") as extent,
        ):
            xyz = points.copy()
            bounds = extent.copy()
            if not xyz or len(bounds) != 6:
                raise SystemExit("The roof needs points and a two-corner extent")
            eaves, peak = bounds[1], bounds[4]
            for i in range(1, len(xyz), 3):
                xyz[i] = eaves + 2 * (xyz[i] - eaves)
            bounds[4] = max(xyz[1::3])

            with (
                points.with_components(xyz) as raised,
                extent.with_components(bounds) as updated,
                stage.apply_edits(root, ValueEdit(roof + ".points", raised),
                                  ValueEdit(roof + ".extent", updated)) as edit,
            ):
                check_load(stage, edit.load)
                print("Edited", sorted({change.path for change in edit.changes}))
                print(f"Peak height {peak:g} m -> {bounds[4]:g} m")

        # Export only the stronger layer. Both reference arcs remain live.
        output = directory / root.identifier
        output.write_bytes(stage.export_layer(root))
        print(f"Wrote {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Directory containing canopy.usdc")
    try:
        assemble(parser.parse_args().directory)
    except (LayerstackError, OSError) as error:
        raise SystemExit(str(error)) from error

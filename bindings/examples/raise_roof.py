# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Raise one of two roofs without editing the shared canopy asset."""

import argparse
from pathlib import Path

from layerstack import LayerstackError, LoadReport, Scalar, ScalarKind, Stage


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
    assets = {"canopy.usdc": directory / "canopy.usdc"}
    with Stage.create("market.usda") as stage, stage.root_layer() as root:
        with stage.edit() as edit:
            edit.set_up_axis("Y")
            edit.set_meters_per_unit(1)
            market = edit.define_xform("/Market")
            market.make_default()
            fabric = edit.define_material("/Market/Fabric")
            surface = edit.define_shader(f"{fabric.path}/Surface", "UsdPreviewSurface")
            surface.set_shader_input("roughness", Scalar(ScalarKind.REAL, 0.75), type_name="float")
            reader = edit.define_shader(f"{fabric.path}/Stripes", "UsdPrimvarReader_float3")
            reader.set_shader_input("varname", Scalar(ScalarKind.STRING, "displayColor"), type_name="string")
            surface.connect_to_source("inputs:diffuseColor", reader.create_output("result", "float3"),
                                      type_name="color3f")
            fabric.connect_to_source("outputs:surface", surface.create_output("surface", "token"))
            market.bind_material(fabric.path)
            for side, x in (("West", -2.25), ("East", 2.25)):
                stall = edit.define_xform(f"/Market/{side}")
                stall.translate(x, 0, 0)
                # Leave the type and default prim to the referenced asset.
                edit.define_prim(f"{stall.path}/Roof").add_reference("./canopy.usdc")
            with edit.commit() as layout:
                if layout.load.has_errors:
                    check_load(stage, layout.load)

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

            with stage.edit(root) as edit:
                east = edit.prim(roof)
                with points.with_components(xyz) as raised, extent.with_components(bounds) as updated:
                    east.set("points", raised)
                    east.set("extent", updated)
                with edit.commit() as receipt:
                    check_load(stage, receipt.load)
                    print("Edited", sorted({change.path for change in receipt.changes}))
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

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Preview a palette change on every roof sharing the east stall's canopy."""

import argparse
from pathlib import Path

from layerstack import LayerstackError, Stage


def preview(scene: Path) -> None:
    with Stage.open(scene) as stage:
        east = stage.prim("/Market/East/Roof")
        west = stage.prim("/Market/West/Roof")
        if not east or not west:
            raise SystemExit("Expected two roofs. Run bindings/run.py examples first.")
        arc = next((a for a in east.composition_arcs() if a.asset_path == "./canopy.usdc"), None)
        palette = east.primvar("displayColor")
        other = west.primvar("displayColor")
        if arc is None or not palette or not other:
            raise SystemExit("Expected a shared canopy with displayColor on both roofs.")

        # Work on the two palette entries. Leave the panel indices alone.
        with east.arc_edit_target(arc) as target, palette.attribute.read_numeric() as colors:
            source = target.map_to_spec_path(palette.attribute.path)
            print(f"{palette.attribute.path} -> {arc.stack.identifier} {source}")
            original = colors.copy()
            if len(original) != 6:
                raise SystemExit("Expected two RGB colors.")
            swapped = original[3:] + original[:3]
            with target.edit() as edit, colors.with_components(swapped) as replacement:
                edit.prim(east.path).set("primvars:displayColor", replacement)
                with edit.commit() as receipt:
                    # A viewer can use the receipt to update just the
                    # affected palettes and leave the geometry buffers alone.
                    for stripe in (palette, other):
                        if not receipt.impact(stripe.attribute.path).affected:
                            raise SystemExit(f"No palette change reported for {stripe.prim.path}")
                        if receipt.impact(stripe.prim.path + ".points").affected:
                            raise SystemExit("Unexpected geometry change")
                        with stripe.attribute.read_numeric() as current:
                            if current.copy() != swapped:
                                raise SystemExit(f"Palette override on {stripe.prim.path}")
                            print(f"Reversed stripes on {stripe.prim.path}")
                    stage.undo(receipt).close()

            with other.attribute.read_numeric() as restored:
                if restored.copy() != original:
                    raise SystemExit("Undo did not restore the shared palette.")
            print("Restored the shared palette. No files written.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path, help="Market scene created by raise_roof.py")
    try:
        preview(parser.parse_args().scene)
    except (LayerstackError, OSError) as error:
        raise SystemExit(str(error)) from error

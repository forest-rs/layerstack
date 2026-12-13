# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Compare an animated zoom with a fixed lens on the same camera move."""

import argparse
from pathlib import Path

from layerstack import AttributeValue, Scalar, ScalarKind, Stage


def preview(market: Path) -> None:
    # The camera and its authored 35 mm default live in the weaker shot.
    # Put the proposed take in its own in-memory layer.
    root = b'#usda 1.0\n( subLayers = [@./shot.usdc@] )\n'
    with Stage.open_bytes("preview.usda", root) as stage:
        for name in ("shot.usdc", "canopy.usdc"):
            stage.supply_asset(name, (market / name).read_bytes())
        stage.load_supplied()
        camera = stage.prim("/Shot/Camera")
        shot = stage.prim("/Shot")
        if not camera or not shot:
            raise SystemExit("Expected the camera move from the market example.")
        lens = camera.attribute("focalLength")
        motion = camera.attribute("xformOp:translate")
        if not lens or not motion:
            raise SystemExit("Missing lens or camera translation.")

        def check_take(number: int, expected: list[float]) -> None:
            take = shot.metadata("customData", "production:take")
            lengths = [lens.read_scalar(time=t).value.value for t in (1, 13, 25)]
            if take != AttributeValue("int", Scalar(ScalarKind.SIGNED, number)) or lengths != expected:
                raise SystemExit(f"Unexpected take or focal lengths: {take}, {lengths}")
            if motion.time_samples() != [1, 25]:
                raise SystemExit("The camera should still move.")
            print(f"Take {number} at time codes 1, 13, 25: {lengths} mm")

        check_take(1, [35, 40, 45])
        with stage.edit() as edit:
            edit.prim(shot.path).set_metadata(
                "customData", AttributeValue("int", Scalar(ScalarKind.SIGNED, 2)), "production:take"
            )
            edit.camera(camera.path).focal_length.block_animation()
            with edit.commit() as preview_edit:
                check_take(2, [35, 35, 35])
                if lens.time_samples():
                    raise SystemExit("Expected the shot's static focal length.")
                stage.undo(preview_edit).close()
        check_take(1, [35, 40, 45])
        print("Restored take 1. No files written.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("market", type=Path)
    preview(parser.parse_args().market)

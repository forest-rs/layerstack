# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Turn AnimateFin's rig into a standalone point cache for a mesh-only reader."""

import argparse
from pathlib import Path

from layerstack import LayerFormat, Stage


def bake(directory: Path):
    # This example's skeleton and output mesh share a coordinate system.
    # Its topology is static and its playback rate is one time code per frame.
    with Stage.open(directory / "fin.usdc") as rig, Stage.create("baked.usdc") as cache:
        fin = rig.prim("/Fish/Fin")
        t = rig.timing()
        if not t.has_range or t.frames_per_second != t.time_codes_per_second:
            raise ValueError("Expected the playback settings from AnimateFin")
        frames = range(int(t.start), int(t.end) + 1)
        with cache.edit() as edit:
            edit.set_timing(t.start, t.end, time_codes_per_second=t.time_codes_per_second,
                            frames_per_second=t.frames_per_second)
            mesh = edit.define_mesh("/Fin")
            mesh.make_default()
            for name in ("faceVertexCounts", "faceVertexIndices"):
                with fin.attribute(name).read_numeric() as topology:
                    mesh.set(name, topology)
            # Transfer owned arrays directly. No per-component Python loop.
            for frame in frames:
                with fin.deformed_points(frame) as pose:
                    mesh.set("points", pose, time=frame)
            edit.commit().close()

        output = directory / "baked.usdc"
        with cache.root_layer() as root:
            output.write_bytes(cache.export_layer(root, LayerFormat.USDC))
        with Stage.open(output) as playback:
            points = playback.attribute("/Fin.points")
            if points.time_samples() != list(frames):
                raise ValueError("Lost time samples")
            for frame in frames:
                with points.read_numeric(time=frame) as actual, fin.deformed_points(frame) as expected:
                    if actual.copy() != expected.copy():
                        raise ValueError(f"Point cache differs at frame {frame}")
        print(f"Replayed all {len(frames)} frames from {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    bake(parser.parse_args().directory)

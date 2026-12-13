# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Diagnose a misplaced mesh index and preview a reversible repair."""

from pathlib import Path

from layerstack import Stage


def preview():
    # Place a faulty supplier asset under a different path in our assembly.
    assembly = b"""#usda 1.0
def Xform "World" {
    def "Sign" (references = @./bad_mesh.usda@</Plate>) {}
}
"""
    source = Path(__file__).resolve().parents[1] / "tests" / "bad_mesh.usda"
    with Stage.open_bytes("assembly.usda", assembly) as stage:
        stage.supply_asset(source.name, source.read_bytes())
        stage.load_supplied()
        sign = stage.prim("/World/Sign")

        def inspect():
            report = stage.validate(prim=sign.path, validators=["MeshTopology"])
            if report.failures:
                raise SystemExit(report.failures[0].message)
            return report

        finding, = inspect().problems
        print(finding.message)
        print(f"Check against {finding.related[0].path}")

        # This particular sign is a single triangle with three points.
        # The user knows which point was intended. Never guess from a
        # validation error on an arbitrary mesh.
        with stage.read_numeric(finding.site.path) as indices:
            corners = indices.copy()
            if list(corners) != [0, 1, 9]:
                raise SystemExit("Expected the example triangle")
            corners[2] = 2
            with indices.with_components(corners) as repaired, stage.edit() as edit:
                edit.prim(sign.path).set("faceVertexIndices", repaired)
                receipt = edit.commit()

        with receipt:
            if not inspect().valid:
                raise SystemExit("The proposed edit failed validation")
            print("Valid with a local override. The supplier asset is unchanged.")
            stage.undo(receipt).close()
        restored, = inspect().problems
        if restored.site != finding.site:
            raise SystemExit("Undo did not restore the original source")
        print("Undid the preview. No files written.")


if __name__ == "__main__":
    preview()

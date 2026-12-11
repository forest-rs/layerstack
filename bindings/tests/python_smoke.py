# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

import sys
import unittest

from layerstack import DefaultEdit, LayerstackError, Scalar, ScalarKind, Stage

FIXTURE = sys.argv.pop(1)


class NativeSmoke(unittest.TestCase):
    def test_file_edit_mesh_and_round_trip(self):
        with Stage.open(FIXTURE) as stage, stage.root_layer() as root:
            self.assertEqual([prim.path for prim in stage.prims()], ["/World", "/World/Plate"])
            self.assertEqual(stage.read_scalar("/World.label").value.value, "café")
            mesh = stage.read_mesh("/World/Plate")
            stage.apply_defaults(root, DefaultEdit("/World.weight", Scalar(ScalarKind.REAL, 42.0)))
            exported = stage.export_layer(root)
        self.assertEqual(mesh.vertex_count, 4)
        self.assertEqual(list(mesh.indices), [0, 1, 2, 0, 2, 3])
        with Stage.open_bytes("roundtrip.usda", exported) as reopened:
            self.assertEqual(reopened.read_scalar("/World.weight").value.value, 42.0)
        with self.assertRaisesRegex(RuntimeError, "closed"):
            stage.prims()

    def test_host_dependency_round(self):
        root = b'''#usda 1.0
(
    subLayers = [@./edits.usda@]
)
def Xform "Model" (prepend references = @./part.usda@</Part>) {}
def Xform "Missing" (prepend references = @./absent.usda@</Part>) {}
'''
        part = b'''#usda 1.0
def Xform "Part" {
    custom token material = "oak"
}
'''
        with Stage.open_bytes("set/root.usda", root) as stage:
            self.assertEqual(
                {item.identifier for item in stage.pending_assets()},
                {"set/part.usda", "set/absent.usda", "set/edits.usda"},
            )
            stage.supply_asset("set/part.usda", part)
            stage.supply_asset("set/absent.usda", None)
            stage.supply_asset("set/edits.usda", b'#usda 1.0\nover "Model" {\n custom double weight = 1\n}\n')
            stage.load_supplied()
            self.assertEqual(stage.pending_assets(), [])
            self.assertEqual(stage.read_scalar("/Model.material").value, Scalar(ScalarKind.TOKEN, "oak"))
            with stage.local_layer("set/edits.usda") as layer, stage.root_layer() as root_layer:
                stage.apply_defaults(layer, DefaultEdit("/Model.weight", Scalar(ScalarKind.REAL, 8.0)))
                self.assertEqual(stage.read_scalar("/Model.weight").value.value, 8.0)
                self.assertIn(b"weight = 8", stage.export_layer(layer))
                self.assertNotIn(b"weight", stage.export_layer(root_layer))
            with self.assertRaises(LayerstackError) as missing:
                stage.read_scalar("/Missing.material")
            self.assertEqual(missing.exception.code, "attribute.not_found")


if __name__ == "__main__":
    unittest.main()

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

import sys
import unittest

from layerstack import (
    DefaultEdit, LayerstackError, PropertyFlags, Scalar, ScalarKind, SchemaKind,
    Stage, ValueSourceKind,
)

FIXTURE = sys.argv.pop(1)


class NativeSmoke(unittest.TestCase):
    def test_file_edit_mesh_and_round_trip(self):
        with Stage.open(FIXTURE) as stage, stage.root_layer() as root:
            self.assertEqual([prim.path for prim in stage.prims()], ["/World", "/World/Plate"])
            self.assertEqual(stage.read_scalar("/World.label").value.value, "café")
            schema = stage.inspect_schema("/World/Plate")
            self.assertEqual((schema.type_name, schema.schema_type), ("FutureMesh", "Mesh"))
            self.assertTrue(schema.is_a("Imageable"))
            visible = next(prop for prop in schema.properties if prop.name == "visibility")
            self.assertEqual(visible.flags & (PropertyFlags.AUTHORED | PropertyFlags.HAS_FALLBACK),
                             PropertyFlags.AUTHORED | PropertyFlags.HAS_FALLBACK)
            self.assertEqual(stage.get_value_source("/World/Plate.visibility").kind, ValueSourceKind.FALLBACK)
            self.assertTrue(stage.inspect_schema("/World").has_api("CollectionAPI", "render"))
            self.assertEqual(stage.relationship_targets("/World.renderTarget"), ["/World/Plate"])
            self.assertTrue(any(info.name == "Mesh" and info.kind == SchemaKind.CONCRETE_TYPED
                                for info in stage.schemas()))
            collection = stage.schema_definition("CollectionAPI")
            self.assertTrue(any("__INSTANCE_NAME__" in prop.name for prop in collection.properties))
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

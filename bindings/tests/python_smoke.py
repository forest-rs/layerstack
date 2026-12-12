# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

import sys
import unittest
from array import array

from layerstack import (
    ApplySchemaEdit, DefaultEdit, DefinePrimEdit, LayerstackError, NumericKind, NumericValue,
    PropertyFlags, Scalar, ScalarKind, SchemaKind, Stage, ValueEdit, ValueSourceKind,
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

    def test_numeric_roles_and_mixed_batch(self):
        with Stage.open(FIXTURE) as stage, stage.root_layer() as root:
            original = stage.read_numeric("/World/Plate.points")
            self.assertEqual(original.layout.type_name, "point3f[]")
            self.assertEqual(original.layout.dimensions, (3,))
            self.assertEqual(original.layout.element_count, 4)
            values = original.copy()
            values[2::3] = array("f", [2.0] * 4)
            with NumericValue.create("float3[]", NumericKind.F32, values) as wrong_role:
                with self.assertRaises(LayerstackError) as error:
                    stage.apply_values(root,
                                       ValueEdit("/World.weight", Scalar(ScalarKind.REAL, 8.0)),
                                       ValueEdit("/World/Plate.points", wrong_role))
                self.assertEqual(error.exception.code, "value.type")
            self.assertEqual(stage.read_scalar("/World.weight").value.value, 2.5)
            with NumericValue.create("point3f[]", NumericKind.F32, values) as points:
                stage.apply_values(root, ValueEdit("/World/Plate.points", points),
                                   ValueEdit("/World.weight", Scalar(ScalarKind.REAL, 8.0), time=1))
            self.assertEqual(stage.read_scalar("/World.weight", time=1).value.value, 8.0)
            self.assertEqual(stage.read_mesh("/World/Plate").positions[2], 2.0)
            raw = stage.export_layer(root)
        with original:
            self.assertEqual(original.copy()[2], 0.0)
            with Stage.open_bytes("roundtrip.usda", raw) as reopened, reopened.root_layer() as layer:
                reopened.apply_values(layer, ValueEdit("/World/Plate.points", original))
                self.assertEqual(reopened.read_mesh("/World/Plate").positions[2], 0.0)

    def test_exact_numeric_scalar_storage(self):
        items = array("q", [9_007_199_254_740_993, -9_007_199_254_740_993])
        with NumericValue.create("int64[]", NumericKind.I64, items) as counts:
            self.assertEqual(counts.copy(), items)
        with NumericValue.create("matrix2d", NumericKind.F64, array("d", [1, 2, 3, 4])) as matrix:
            self.assertEqual(matrix.layout.dimensions, (2, 2))
            self.assertFalse(matrix.layout.is_array)
            self.assertEqual(matrix.copy(), array("d", [1, 2, 3, 4]))
        with NumericValue.create("half[]", NumericKind.HALF_BITS, array("H", [0x3c00, 0x8000])) as half:
            self.assertEqual(half.copy(), array("H", [0x3c00, 0x8000]))
        with NumericValue.create("point3f[]", NumericKind.F32, array("f")) as empty:
            self.assertEqual(empty.layout.type_name, "point3f[]")
            self.assertEqual(empty.layout.components, 3)
            self.assertEqual(empty.copy(), array("f"))

    def test_schema_authoring_batch(self):
        path = "/New/Plate"
        with Stage.open(FIXTURE) as stage, stage.root_layer() as root:
            before = stage.export_layer(root)
            with self.assertRaises(LayerstackError) as invalid:
                stage.apply_edits(root, DefinePrimEdit(path, "Mesh"),
                                  ApplySchemaEdit(path, "CollectionAPI"))
            self.assertEqual(invalid.exception.code, "schema.cannot_apply")
            self.assertEqual(stage.export_layer(root), before)
            with NumericValue.create("point3f[]", NumericKind.F32, array("f", [0, 0, 7])) as points:
                stage.apply_edits(root, DefinePrimEdit(path, "Mesh"),
                                  ApplySchemaEdit(path, "CollectionAPI", "draw"),
                                  ValueEdit(path + ".collection:draw:includeRoot", Scalar(ScalarKind.BOOL, True)),
                                  ValueEdit(path + ".points", points, time=3))
            self.assertTrue(stage.inspect_schema(path).is_a("Mesh"))
            self.assertTrue(stage.inspect_schema(path).has_api("CollectionAPI", "draw"))
            self.assertTrue(stage.read_scalar(path + ".collection:draw:includeRoot").value.value)
            raw = stage.export_layer(root)
        with Stage.open_bytes("roundtrip.usda", raw) as reopened:
            self.assertTrue(reopened.inspect_schema(path).has_api("CollectionAPI", "draw"))
            with reopened.read_numeric(path + ".points", time=3) as points:
                self.assertEqual(points.copy(), array("f", [0, 0, 7]))

    def test_sample_maps_stage_time_to_selected_layer(self):
        root = b'''#usda 1.0
(subLayers = [@./edits.usda@ (offset = 10; scale = 2)])
def Mesh "Plate" {}
'''
        with Stage.open_bytes("set/root.usda", root) as stage:
            stage.supply_asset("set/edits.usda", b"#usda 1.0\n")
            stage.load_supplied()
            with stage.local_layer("set/edits.usda") as layer:
                with NumericValue.create("point3f[]", NumericKind.F32, array("f", [0, 0, 7])) as points:
                    stage.apply_values(layer, ValueEdit("/Plate.points", points, time=14))
                with stage.read_numeric("/Plate.points", time=14) as read:
                    self.assertEqual(read.copy(), array("f", [0, 0, 7]))
                raw = stage.export_layer(layer)
        with Stage.open_bytes("edits.usda", raw) as reopened:
            with reopened.read_numeric("/Plate.points", time=2) as read:
                self.assertEqual(read.copy(), array("f", [0, 0, 7]))
        self.assertRegex(raw, rb"(?m)^\s*2:\s*\[")

if __name__ == "__main__":
    unittest.main()

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

import inspect
import json
import sys
import unittest
import xml.etree.ElementTree as ET
from array import array
from pathlib import Path
from tempfile import TemporaryDirectory

from layerstack import (
    AttributeEdit, RelationshipEdit, ApplySchemaEdit, CreateAttributeEdit, SetTargetsEdit, DefaultEdit, DefinePrimEdit, LayerstackError, NumericKind, NumericValue,
    AttributeValue, LayerFormat, ListPosition, MetadataEdit, PropertyFlags, Scalar, ScalarKind, SchemaKind, Stage, Sublayer, ValueEdit, ValueSourceKind,
)

FIXTURE = sys.argv.pop(1)
MARKET = Path(sys.argv.pop(1))


class NativeSmoke(unittest.TestCase):
    def test_clip_preparation(self):
        with Stage.open_bytes("models/root.usda", b"""#usda 1.0
def "Model" (
    clips = {
        dictionary default = {
            asset[] assetPaths = [@./clip.usda@]
            string primPath = "/Clip"
            double2[] active = [(0, 0)]
        }
    }
) {
    double height
}""") as stage:
            attr = stage.attribute("/Model.height")
            with self.assertRaises(ValueError):
                attr.prepare_clip_query(2, max_loads=-1)
            plan = attr.prepare_clip_query(2, max_loads=0)
            self.assertTrue(plan.budget_exhausted)
            self.assertEqual(plan.load_attempts, 0)
            self.assertEqual(plan.demands[0].reason, "automaticManifest")
            pending = attr.prepare_clip_query(2)
            self.assertFalse(pending.complete)
            key = pending.unavailable[0].identifier
            self.assertEqual(key, "models/clip.usda")
            stage.supply_asset(key, b"damaged")
            failed = attr.prepare_clip_query(2)
            self.assertFalse(failed.complete)
            self.assertTrue(failed.failures[0].message)
            self.assertEqual(failed.failures[0].anchor, plan.demands[0].anchor)
            stage.supply_asset(key, b'#usda 1.0\ndef "Clip" {\n double height.timeSamples = {1: 10, 3: 20}\n}')
            self.assertTrue(attr.prepare_clip_query(2).complete)
            self.assertEqual(attr.read_scalar(time=2).value.value, 15)
            self.assertEqual(attr.prepare_clip_query(2).load_attempts, 0)

    def test_clip_openusd_schedules(self):
        folder = Path(__file__).resolve().parents[2] / "layerstack_conformance/fixtures/clip_schedules"
        oracle = json.loads((folder / "oracle.json").read_text())
        with Stage.open(folder / "root.usda") as stage:
            for row in oracle["get"]:
                attr = stage.attribute(row["attribute"])
                for time, expected in zip(oracle["times"], row["values"], strict=True):
                    with self.subTest(path=row["attribute"], time=time):
                        plan = attr.prepare_clip_query(time)
                        if expected == "error":
                            self.assertTrue(plan.failures)
                        elif expected is None:
                            with self.assertRaises(LayerstackError) as error:
                                attr.read_scalar(time=time)
                            self.assertEqual(error.exception.code, "value.not_found")
                        else:
                            self.assertAlmostEqual(attr.read_scalar(time=time).value.value, expected, places=5)

    def test_spline_timing(self):
        with Stage.create("shot.usda", session=True) as stage:
            self.assertFalse(stage.timing().has_range)
            with stage.edit() as edit:
                with self.assertRaises(LayerstackError):
                    edit.set_timing(5, 4, time_codes_per_second=24, frames_per_second=30)
                edit.set_timing(1, 121, time_codes_per_second=24, frames_per_second=30)
                with edit.commit() as receipt:
                    timing = stage.timing()
                    self.assertEqual((timing.start, timing.end, timing.time_codes_per_second,
                                      timing.frames_per_second, timing.has_range), (1, 121, 24, 30, True))
                    stage.undo(receipt).close()
            self.assertFalse(stage.timing().has_range)
            stage.supply_asset("curve.usda", b"""#usda 1.0
def "Model" {
    double fade.spline = { 1: 2; post linear, 5: 10; post held, 6: 3; post held }
}
""")
            with stage.edit() as edit:
                edit.define_xform("/Panel").add_reference("curve.usda", "/Model", offset=10, scale=2)
                edit.commit().close()
            fade = stage.attribute("/Panel.fade")
            spline = fade.spline()
            self.addCleanup(spline.close)
            self.assertEqual([k.time for k in spline.knots()], [12, 20, 22])
            self.assertEqual(spline.evaluate(16), fade.read_scalar(time=16).value.value)
            self.assertEqual(spline.evaluate(16, derivative=True), 1)
            self.assertEqual(spline.evaluate(22, before=True), 10)
            with stage.session_layer() as layer, stage.edit(layer) as edit:
                edit.prim("/Panel").set("fade", Scalar(ScalarKind.REAL, 4.0))
                edit.commit().close()
                with self.assertRaises(LayerstackError) as error:
                    fade.spline()
                self.assertEqual(error.exception.code, "spline.not_found")
        self.assertEqual(spline.evaluate(22), 3)
        with self.assertRaises(LayerstackError):
            spline.evaluate(float("nan"))

    def test_skel_openusd_samples(self):
        fixture = Path(__file__).resolve().parents[2] / "layerstack_conformance/fixtures/skel_blend_shapes.usda"
        frames = json.loads(fixture.with_suffix(".json").read_text())["frames"]
        # Match the normals supplied by skel_blend_shapes_oracle.py.
        source = fixture.read_text().replace('point3f[] points =',
            'normal3f[] normals = [(0,0,1),(0,0,1)] (interpolation = "vertex")\n            point3f[] points =', 1)
        with Stage.open_bytes("rig.usda", source.encode()) as stage:
            mesh = stage.prim("/Rig/Geometry/Mesh")
            binding = mesh.skinning()
            self.assertEqual((binding.skeleton, binding.animation), ("/Rig/Skeleton", "/Rig/Animation"))
            self.assertEqual((binding.method, binding.element_size, binding.interpolation),
                             ("classicLinear", 2, "vertex"))
            skeleton = stage.prim(binding.skeleton)
            self.assertEqual(skeleton.joints(), [("root", None), ("root/child", "root"), ("other", None)])
            self.assertEqual(skeleton.attribute("joints").read_tokens(), ["root", "root/child", "other"])
            self.assertEqual(mesh.blend_shapes(), [("smile", "/Rig/Smile"), ("frown", "/Rig/Frown")])
            for frame in frames:
                with mesh.blend_shape_weights(frame["time"]) as weights:
                    self.assertEqual(list(weights.copy()), frame["weights"])
                for sample, field in [(mesh.blend_shaped_points, "local"),
                                      (mesh.blend_shaped_normals, "normals"),
                                      (mesh.deformed_points, "skinned"),
                                      (mesh.deformed_normals, "skinned_normals")]:
                    with sample(frame["time"]) as data:
                        expected = [v for xyz in frame[field] for v in xyz]
                        for x, y in zip(data.copy(), expected, strict=True):
                            self.assertAlmostEqual(x, y, places=5)
            with mesh.joint_indices() as indices, mesh.joint_weights() as weights:
                self.assertEqual(list(indices.copy()), [0, 2, 1, 2])
                self.assertEqual(list(weights.copy()), [1, 0, 0.25, 0.75])
            with mesh.geom_bind_transform() as geom:
                self.assertEqual(list(geom.copy()[12:15]), [1, 1, 0])
            for sample in (mesh.skinning_transforms, skeleton.local_transforms,
                           skeleton.skeleton_transforms, skeleton.rest_transforms):
                with sample(2) as palette:
                    self.assertEqual(len(palette.copy()), 48)
            with self.assertRaises(LayerstackError) as error:
                stage.prim("/Rig/Unbound").deformed_points()
            self.assertEqual(error.exception.code, "skel.unbound")

    def test_skel_live_animation(self):
        with Stage.open(MARKET / "fin.usdc", session=True) as stage, stage.session_layer() as session:
            fin = stage.prim("/Fish/Fin")
            original = fin.deformed_points(13)
            self.addCleanup(original.close)
            self.assertEqual(list(original.copy()[-3:]), [1, 1, 1])
            with stage.edit(session) as edit:
                anim = edit.prim("/Fish/Swim")
                anim.set_tokens("blendShapes", ["other"])
                with edit.commit() as receipt:
                    with fin.deformed_points(13) as changed:
                        self.assertEqual(list(changed.copy()[-3:]), [1, 1, 0])
                    stage.undo(receipt).close()
            with fin.deformed_points(13) as restored:
                self.assertEqual(restored.copy(), original.copy())
            with stage.edit(session) as edit:
                with NumericValue.create("float[]", NumericKind.F32, array("f", [0.25])) as value:
                    edit.prim("/Fish/Swim").set("blendShapeWeights", value, time=13)
                edit.commit().close()
            with fin.deformed_points(13) as changed:
                self.assertEqual(list(changed.copy()[-3:]), [1, 1, 0.5])
        self.assertEqual(list(original.copy()[-3:]), [1, 1, 1])

    def test_payload_control_and_composition_edits(self):
        with Stage.create("set.usda", load_payloads=False) as stage, stage.root_layer() as root:
            stage.supply_asset("tree.usda", b'#usda 1.0\ndef Xform "Tree" {\n def Mesh "Leaves" {}\n}')
            with stage.edit() as edit:
                asset = edit.define_xform("/Asset")
                asset.add_payload("tree.usda", "/Tree", offset=3, scale=2)
                asset.add_variant("season", "winter")
                asset.add_variant("season", "winter")  # Still one branch in this batch.
                asset.set_variant_selection("season", "winter")
                asset.create_relationship("owner")
                asset.apply_api("MaterialBindingAPI")
                edit.commit().close()
            paths = lambda: [p.path for p in stage.prims()]
            self.assertNotIn("/Asset/Leaves", paths())
            stage.set_payload_loaded("/Asset", True)
            self.assertIn("/Asset/Leaves", paths())
            before = stage.export_layer(root)
            stage.set_payload_loaded("/Asset", False)
            self.assertNotIn("/Asset/Leaves", paths())
            self.assertEqual(stage.export_layer(root), before)
            stage.set_payload_loaded("/Asset", True)
            with stage.variant_edit_target("/Asset{season=winter}") as target, target.edit() as edit:
                edit.define_mesh("/Asset/Snow")
                edit.commit().close()
            self.assertIn("/Asset/Snow", paths())
            with stage.edit() as edit:
                asset = edit.prim("/Asset")
                asset.remove_api("MaterialBindingAPI")
                asset.remove_payload("tree.usda", "/Tree", offset=3, scale=2)
                copy = edit.define_xform("/Copy")
                copy.add_reference("", "/Asset")
                copy.set_instanceable(True)
                edit.commit().close()
            self.assertTrue(stage.prim("/Copy").status().instance)
            stage.set_payload_loaded("/Asset", True)
            self.assertNotIn("/Asset/Leaves", paths())
            with stage.edit() as edit:
                edit.prim("/Copy").set_active(False)
                with edit.commit() as receipt:
                    self.assertNotIn("/Copy", paths())
                    stage.undo(receipt).close()
            self.assertIn("/Copy", paths())
            with stage.edit() as edit:
                copy = edit.prim("/Copy")
                copy.set_instanceable(None)
                copy.clear_references()
                edit.commit().close()
            self.assertFalse(stage.prim("/Copy").status().instance)

    def test_session_and_sublayers(self):
        with Stage.create("main.usda", session=True, schemas={"Panel": "Mesh", "Door": "Panel"}) as stage, \
                stage.root_layer() as root, stage.session_layer() as session:
            base = stage.export_layer(root)
            with stage.edit(session) as edit:
                edit.define_prim("/Preview", "Door")
                with edit.commit() as receipt:
                    self.assertEqual([p.path for p in stage.traverse(is_a="Mesh")], ["/Preview"])
                    self.assertEqual(stage.export_layer(root), base)
                    self.assertIn(b"Preview", stage.export_layer(session))
                    with stage.undo(receipt):
                        self.assertFalse(stage.prims())
            self.assertEqual(stage.local_layers(), ["main.usda"])
            stage.supply_asset("a.usda", b'#usda 1.0\ndef Mesh "A" {}')
            stage.supply_asset("b.usda", b'#usda 1.0\ndef Mesh "B" {}')
            rows = [Sublayer("a.usda", 10, 2), Sublayer("b.usda")]
            with stage.edit() as edit:
                with self.assertRaises(LayerstackError):
                    edit.set_sublayers([Sublayer("a", 0, 0)])
                edit.set_sublayers(rows)
                edit.commit().close()
            self.assertEqual(stage.sublayers(root), rows)
            with stage.edit() as edit:
                edit.set_sublayers(reversed(rows))
                with edit.commit() as receipt:
                    self.assertEqual(stage.local_layers(), ["main.usda", "b.usda", "a.usda"])
                    stage.undo(receipt).close()
            self.assertEqual(stage.sublayers(root), rows)
            stage.set_muted("a.usda", True)
            self.assertEqual(stage.muted_layers(), ["a.usda"])
            self.assertEqual([p.path for p in stage.prims()], ["/B"])
            stage.set_muted("a.usda", False)
            self.assertEqual({p.path for p in stage.prims()}, {"/A", "/B"})
            with self.assertRaises(LayerstackError):
                stage.set_muted("main.usda", True)
        with Stage.create("clean.usda") as stage:
            with self.assertRaises(LayerstackError):
                stage.session_layer()
        for schemas in ({"Mesh": "Xform"}, {"Bad": "NoBase"}, {"Foo": "ModelAPI"}, {"a:b": "Mesh"}):
            with self.assertRaises(LayerstackError):
                Stage.create("bad.usda", schemas=schemas)

    def test_metadata_on_csharp_camera_move(self):
        with Stage.open(MARKET / "shot.usdc") as stage:
            shot = stage.prim("/Shot")
            original = shot.metadata("customData", "production")
            self.assertEqual(original["move"], AttributeValue("token", Scalar(ScalarKind.TOKEN, "westToEast")))
            self.assertEqual(original["take"], AttributeValue("int", Scalar(ScalarKind.SIGNED, 1)))
            with stage.edit() as edit:
                second = AttributeValue("int", Scalar(ScalarKind.SIGNED, 2))
                edit.prim("/Shot").set_metadata("customData", second, "production:take")
                with edit.commit():
                    self.assertEqual(shot.metadata("customData", "production"), {**original, "take": second})

    def test_metadata_roundtrip_and_atomic_validation(self):
        token = AttributeValue("token", Scalar(ScalarKind.TOKEN, "oak"))
        revision = AttributeValue("int", Scalar(ScalarKind.SIGNED, 7))
        note = AttributeValue("string", Scalar(ScalarKind.STRING, "façade"))
        data = {"rig": {"id": token, "revision": revision}, "note": note}
        with Stage.create("look.usda") as stage, stage.root_layer() as root:
            with stage.edit() as edit:
                prim = edit.define_prim("/Lens", "Camera")
                prim.set_metadata("customData", data)
                edit.add(MetadataEdit("/Lens.focalLength", "customData", note, "ui:label"))
                with edit.commit():
                    pass
            lens = stage.prim("/Lens")
            snapshot = lens.metadata("customData")
            self.assertEqual(snapshot, data)
            self.assertEqual(lens.attribute("focalLength").metadata("customData", "ui:label"), note)
            self.assertIsNone(lens.metadata("customData", "rig:missing"))
            for fmt in LayerFormat:
                with Stage.open_bytes("look.usd", stage.export_layer(root, fmt)) as saved:
                    self.assertEqual(saved.metadata("/Lens", "customData"), data)
                    self.assertEqual(saved.metadata("/Lens.focalLength", "customData", "ui:label"), note)
            with self.assertRaises(LayerstackError) as failure:
                stage.apply_edits(root, MetadataEdit("/Lens", "customData", None),
                                  MetadataEdit("/Lens", "hidden", token))
            self.assertEqual(failure.exception.edit_index, 1)
            self.assertEqual(lens.metadata("customData"), data)
            with self.assertRaises(LayerstackError):
                stage.apply_edits(root, MetadataEdit("/Lens", "customData", note, "rig::label"))
            with stage.apply_edits(root, MetadataEdit("/Lens", "customData", None)):
                self.assertIsNone(lens.metadata("customData"))
        self.assertEqual(snapshot, data)

    def test_metadata_in_a_mapped_edit_target(self):
        with Stage.open(Path(FIXTURE).with_name("opinions.usda")) as stage:
            placed = stage.prim("/Delayed")
            start = AttributeValue("timecode", Scalar(ScalarKind.REAL, 14))
            version = AttributeValue("int", Scalar(ScalarKind.SIGNED, 3))
            with placed.arc_edit_target(placed.composition_arcs()[1]) as target, target.edit() as edit:
                edit.prim(placed.path).set_metadata("customData", start, "clock:start")
                edit.add(MetadataEdit("/Delayed.owner", "customData", version, "version"))
                with edit.commit():
                    self.assertEqual(placed.metadata("customData", "clock:start"), start)
                    source = stage.prim("/Source")
                    self.assertEqual(source.metadata("customData", "clock:start"),
                                     AttributeValue("timecode", Scalar(ScalarKind.REAL, 2)))
                    self.assertEqual(source.relationship("owner").metadata("customData", "version"), version)

    def test_metadata_unsupported_sibling_is_preserved(self):
        source = b'#usda 1.0\ndef "P" (customData = { int[] numbers = [1, 2]; string name = "ok" }) {}'
        with Stage.open_bytes("data.usda", source) as stage, stage.root_layer() as root:
            with self.assertRaises(LayerstackError) as error:
                stage.metadata("/P", "customData")
            self.assertEqual(error.exception.code, "value.unsupported")
            self.assertEqual(stage.metadata("/P", "customData", "name").value.value, "ok")
            with stage.edit() as edit:
                edit.prim("/P").set_metadata("customData", AttributeValue("string", Scalar(ScalarKind.STRING, "new")), "name")
                with edit.commit():
                    self.assertIn(b"int[] numbers = [1, 2]", stage.export_layer(root))

    def test_metadata_key_edits_do_not_pin_weaker_dictionary(self):
        with Stage.open_bytes("scene.usda", b'#usda 1.0\n( subLayers = [@./base.usda@] )\n') as stage:
            stage.supply_asset("base.usda", b"""#usda 1.0
def Xform "Set" (
    customData = { dictionary rig = {
        int revision = 1
        string label = "from base"
    } }
) {}
""")
            stage.load_supplied()
            prim = stage.prim("/Set")
            newer = AttributeValue("int", Scalar(ScalarKind.SIGNED, 2))
            with stage.edit() as edit:
                target = edit.prim("/Set")
                target.set_metadata("customData", newer, "rig:revision")
                target.set_metadata("customData", newer, "rig:other")
                with edit.commit():
                    pass
            self.assertEqual(prim.metadata("customData", "rig:revision"), newer)
            self.assertEqual(prim.metadata("customData", "rig:label").value.value, "from base")
            with stage.root_layer() as root:
                self.assertNotIn(b"from base", stage.export_layer(root))
            with stage.edit() as edit:
                edit.prim("/Set").clear_metadata("customData", "rig:revision")
                with edit.commit() as receipt:
                    self.assertEqual(prim.metadata("customData", "rig:revision").value.value, 1)
                    self.assertEqual(prim.metadata("customData", "rig:other"), newer)
                    with stage.undo(receipt):
                        self.assertEqual(prim.metadata("customData", "rig:revision"), newer)

    def test_validation_reports_the_authored_mesh_and_sample(self):
        source = Path(FIXTURE).with_name("bad_mesh.usda")
        with Stage.open_bytes("assembly.usda", b'#usda 1.0\ndef "World" {\n def "Placed" '
                              b'(references = @./bad_mesh.usda@</Plate>) {}\n}\n') as stage:
            self.assertIn("layerstack:MeshTopology", stage.validators())
            stage.supply_asset("bad_mesh.usda", source.read_bytes())
            stage.load_supplied()
            report = stage.validate(validators=["MeshTopology", "layerstack:MeshTopology"],
                                    prim="/World", subtree=True, times=[3, 1, 3])
            with self.assertRaises(LayerstackError) as error:
                stage.validate(validators=["unknown"])
            self.assertEqual(error.exception.code, "validation.unknown_validator")
            with self.assertRaises(LayerstackError):
                stage.validate(times=[float("inf")])
            with self.assertRaises(ValueError):
                stage.validate(times=[])
        self.assertFalse(report.valid)
        self.assertEqual(report.failures, ())
        self.assertEqual(report.rules, ("layerstack:MeshTopology",))
        self.assertEqual(report.work.mesh_time_evaluations, 2)
        self.assertEqual([p.time for p in report.problems], [1, 3])
        problem = report.problems[0]
        self.assertEqual(problem.code, "InvalidMeshTopology")
        self.assertEqual(problem.site.path, "/World/Placed.faceVertexIndices")
        self.assertEqual(problem.site.spec, "/Plate.faceVertexIndices")
        self.assertEqual(problem.related[0].spec, "/Plate.points")
        self.assertEqual(problem.site.layer.identifier, "bad_mesh.usda")
        self.assertIn("index 9", problem.message)

    def test_validation_disambiguates_unavailable_from_absent(self):
        scene = b'#usda 1.0\ndef "Root" (references=@./missing.usda@) {}\n'
        with Stage.open_bytes("root.usda", scene) as stage:
            scoped = stage.validate(prim="/Root", keywords=["UsdUtilsValidators"])
            self.assertTrue(scoped.valid)
            self.assertEqual(scoped.rules, ())
            names = ["MissingReferenceValidator"]
            waiting = stage.validate(validators=names)
            self.assertFalse(waiting.valid)
            self.assertEqual(waiting.problems, ())
            self.assertEqual(waiting.failures[0].code, "DependencyUnavailable")
            stage.supply_asset("missing.usda", None)
            absent = stage.validate(validators=names)
            self.assertEqual(absent.failures, ())
            self.assertEqual(absent.problems[0].code, "UnresolvableDependency")

    def test_validation_lists_applicable_fixes(self):
        data = b'#usda 1.0\ndef Material "M" {}\ndef Mesh "A" {\n rel material:binding = </M>\n}\n'
        with Stage.open_bytes("looks.usda", data) as stage:
            problem, = stage.validate(validators=["MaterialBindingApi"]).problems
        self.assertIn("ApplyMaterialBindingAPI", problem.fixers)

    def test_material_edits_connect_disconnect_and_undo(self):
        with Stage.create("clay.usda") as stage:
            with stage.edit() as edit:
                mesh = edit.define_mesh("/Plate")
                material = edit.define_material("/Clay")
                shader = edit.define_shader("/Clay/Surface", "UsdPreviewSurface")
                shader.set_shader_input("roughness", Scalar(ScalarKind.REAL, 0.25), type_name="float", time=2)
                with NumericValue.create("color3f", NumericKind.F32, array("f", [1, 0, 0])) as red:
                    shader.set_shader_input("diffuseColor", red)
                upstream = shader.create_output("surface", "token")
                material.connect_to_source("outputs:surface", upstream)
                mesh.bind_material(material.path, purpose="preview", strength="strongerThanDescendants")
                created = edit.commit()
            with created:
                plate = stage.prim("/Plate")
                self.assertIsNone(plate.bound_material())
                clay = plate.bound_material("preview")
                inputs = clay.material_terminal().shader.inspect_shading().inputs
                self.assertEqual(inputs["roughness"].attribute.read_scalar(time=2).value.value, 0.25)
                with inputs["diffuseColor"].attribute.read_numeric() as color:
                    self.assertEqual(color.copy().tolist(), [1, 0, 0])
                with stage.edit() as edit:
                    edit.prim("/Clay").disconnect_source("outputs:surface", upstream)
                    edit.prim("/Plate").unbind_material(purpose="preview")
                    with edit.commit() as removal:
                        self.assertIsNone(plate.bound_material("preview"))
                        self.assertIsNone(clay.material_terminal().shader)
                        stage.undo(removal).close()
                self.assertEqual(plate.bound_material("preview").material_terminal().shader.path, shader.path)
                stage.undo(created).close()
                self.assertEqual(stage.traverse(), [])

    def test_material_sources_keep_list_order_and_live_attributes(self):
        with Stage.create("paint.usda") as stage:
            with stage.edit() as edit:
                material = edit.define_material("/Paint")
                first = edit.define_shader("/Paint/First", "UsdPreviewSurface")
                second = edit.define_shader("/Paint/Second", "UsdPreviewSurface")
                a = first.create_output("surface", "token")
                b = second.create_output("surface", "token")
                material.connect_to_source("outputs:surface", a)
                material.connect_to_source("outputs:surface", b, mode="prepend")
                scale = material.create_input("scale", "float")
                first.connect_to_source("inputs:roughness", scale, type_name="float")
                edit.commit().close()
            paint = stage.prim("/Paint")
            surface = paint.inspect_shading().outputs["surface"]
            self.assertEqual(surface.connections, (b, a))
            with stage.edit() as edit:
                edit.prim("/Paint").disconnect_source("outputs:surface", b)
                edit.prim("/Paint").set_shader_input("scale", Scalar(ScalarKind.REAL, 0.5), type_name="float")
                edit.commit().close()
            self.assertEqual(surface.connections, (b, a))
            self.assertEqual(surface.attribute.connections(), [a])
            roughness = paint.material_terminal().shader.inspect_shading().inputs["roughness"]
            self.assertEqual(roughness.value_sources().sources[0].attribute.path, scale)

    def test_invalid_shader_edits_leave_no_partial_network(self):
        with Stage.create("clay.usda") as stage:
            for missing, code in [(True, "material.not_found"), (False, "shading.type_mismatch")]:
                with stage.edit() as edit:
                    shader = edit.define_prim("/Surface", "Shader")
                    shader.set_shader_input("scale", Scalar(ScalarKind.REAL, 1), type_name="float")
                    if missing:
                        shader.bind_material("/Missing")
                    else:
                        shader.set_shader_input("scale", Scalar(ScalarKind.REAL, 1), type_name="double")
                    with self.assertRaises(LayerstackError) as refused:
                        edit.commit()
                self.assertEqual(refused.exception.code, code)
                self.assertEqual(refused.exception.edit_index, 2)
                self.assertEqual(stage.traverse(), [])

    def test_material_fallback_keeps_broken_paths(self):
        with Stage.open(Path(FIXTURE).with_name("shading.usda")) as stage:
            material = stage.prim("/Plate").bound_material()
            self.assertEqual(stage.prim("/Clear").inspect_shading().base_material, material)
            self.assertIsNone(stage.prim("/Empty").material_terminal().context)
            self.assertFalse(material.material_terminal("volume").sources)
            self.assertFalse(material.material_terminal().issues)
            with self.assertRaises(TypeError):
                material.material_terminal(contexts="preview")
            with self.assertRaises(LayerstackError):
                material.material_terminal("glow")
            surface = material.material_terminal(contexts=["preview"])
            self.assertEqual(surface.context, "")
            self.assertEqual(surface.sources[0].chain, (
                "/Glaze.outputs:surface", "/Glaze/Graph.outputs:out", "/Glaze/Graph/Surface.outputs:surface"))
            self.assertEqual(surface.issues[0].kind, "invalidTarget")
            self.assertEqual(surface.issues[0].at, "/Glaze/Missing.outputs:surface")
            shader = surface.shader.inspect_shading()
            self.assertEqual(shader.shader_id, "UsdPreviewSurface")
            self.assertEqual(shader.implementation_source, "id")
            self.assertEqual(shader.sdr_metadata, {"role": "surface"})
            self.assertEqual(shader.outputs["surface"].attribute, surface.sources[0].attribute)
            roughness = shader.inputs["roughness"]
            self.assertEqual(roughness.sdr_metadata, {"page": "basic"})
            value = roughness.value_sources().sources[0]
            self.assertEqual(value.kind, "authoredValue")
            self.assertEqual(value.attribute.read_scalar().value.value, 0.75)
            texture = shader.inputs["diffuseColor"].value_sources().sources[0]
            self.assertEqual(texture.kind, "shaderOutput")
            file = texture.attribute.prim.inspect_shading().inputs["file"]
            self.assertEqual(file.attribute.read_scalar().value.value, "glaze.png")
            metal = shader.inputs["metallic"]
            self.assertEqual(metal.value_sources().issues[0].at, metal.invalid_connections[0])
        self.assertEqual(metal.invalid_connections, ("/Glaze/Graph/Missing.outputs:r",))
        self.assertEqual(shader.inputs["diffuseColor"].connections, ("/Glaze/Graph/Texture.outputs:rgb",))

    def test_authored_and_schema_shading_ports(self):
        with Stage.open(Path(FIXTURE).with_name("shading.usda")) as stage:
            light = stage.prim("/Light")
            self.assertFalse(light.inspect_shading().inputs["color"].authored)
            authored = light.inspect_shading(authored_only=True).inputs
            self.assertEqual(list(authored), ["intensity"])
            self.assertTrue(authored["intensity"].authored)

    def test_mesh_snapshot_maps_seams_to_source_points(self):
        with Stage.open(Path(FIXTURE).with_name("geometry.usda")) as stage:
            mesh = stage.prim("/Plate").as_mesh()
            self.assertEqual(mesh.read().vertex_count, 4)
            with self.assertRaises(TypeError):
                mesh.read(uv_sets="st1")
            data = mesh.read(uv_sets=["st1", "absent", "st", "st1"])

        self.assertEqual(data.vertex_count, 5)
        self.assertEqual(list(data.uv_sets), ["st1"])
        self.assertEqual(list(data.colors), [0.25, 0.5, 0.75] * 5)
        self.assertEqual([(r.subset_path, r.first, r.count) for r in data.ranges],
                         [("/Plate/Paint", 0, 3), (None, 3, 3)])
        self.assertEqual(list(data.triangle_faces), [1, 0])
        seam = {}
        for i, vertex in enumerate(data.indices):
            self.assertEqual(data.st[2*vertex:2*vertex+2], data.positions[3*vertex:3*vertex+2])
            if data.vertex_points[vertex] == 2:
                seam[data.triangle_faces[i // 3]] = tuple(data.uv_sets["st1"][2*vertex:2*vertex+2])
        self.assertEqual(seam, {0: (1, 1), 1: (2, 1)})

    def test_primvar_edits_are_atomic_and_reversible(self):
        with Stage.create("plate.usda") as stage:
            with stage.edit() as edit:
                mesh = edit.define_mesh("/Plate")
                indices = array("i", [1, 0])
                with NumericValue.create("float[]", NumericKind.F32, array("f", [1, 2, 3, 4])) as data:
                    mesh.set_primvar("weight", data, "vertex", indices=indices, element_size=2)
                    mesh.set_primvar("empty", data, "vertex", indices=[])
                indices[0] = 0
                edit.commit().close()
            prim = stage.prim("/Plate")
            self.assertEqual(prim.primvar("empty").indices().tolist(), [])
            weight = prim.primvar("weight")
            with weight.flattened() as data:
                self.assertEqual(data.copy().tolist(), [3, 4, 1, 2])
                with stage.edit() as edit:
                    edit.prim("/Plate").set_primvar("weight", data, "uniform")
                    with edit.commit() as receipt:
                        self.assertIsNone(weight.indices())
                        self.assertEqual(prim.primvar("weight").element_size, 1)
                        stage.undo(receipt).close()
                self.assertEqual(weight.indices().tolist(), [1, 0])
                with stage.edit() as edit:
                    mesh = edit.prim("/Plate")
                    mesh.set_primvar("valid", data, "vertex")
                    mesh.set_primvar("invalid", data, "perCorner")
                    with self.assertRaises(LayerstackError) as failure:
                        edit.commit()
                    self.assertEqual(failure.exception.edit_index, 1)
                    self.assertIsNone(prim.primvar("valid"))

    def test_primvar_values_match_openusd(self):
        fixture = Path(__file__).resolve().parents[2] / "layerstack_conformance/fixtures/primvar_behavior.usda"
        oracle = json.loads(fixture.with_suffix(".json").read_bytes())
        with Stage.open(fixture) as stage:
            prim = stage.prim("/Root/Group/Mesh")
            self.assertIsNone(prim.primvar("tint"))
            tint = prim.primvar("tint", inherited=True)
            self.assertEqual(tint.prim.path, "/Root")
            self.assertIn(tint, prim.primvars(inherited=True))
            self.assertNotIn(tint, prim.primvars())
            self.assertIsNone(prim.primvar("barrier", inherited=True))
            self.assertIsNone(prim.primvar("packed:indices"))
            self.assertIsNone(prim.primvar("blockedIndices").indices())
            self.assertEqual(prim.primvar("empty").indices().tolist(), [])
            pv = prim.primvar("primvars:packed")
            self.assertEqual(pv.indices().tolist(), [2, 0, 1])
            self.assertEqual((pv.element_size, pv.unauthored_values_index), (2, 1))
            with pv.attribute.read_numeric() as raw:
                self.assertEqual(raw.copy().tolist(), [10, 20, 30, 40, 50, 60])
            for name in ("packed", "blockedIndices", "empty"):
                with prim.primvar(name).flattened() as flat:
                    self.assertEqual(flat.copy().tolist(), oracle[name]["default"])
            for name, code in (("invalid", "primvar.index"), ("tag", "value.unsupported"),
                               ("displayColor", "value.not_found")):
                with self.assertRaises(LayerstackError) as error:
                    prim.primvar(name).flattened()
                self.assertEqual(error.exception.code, code)
            animated = prim.primvar("animated")
            self.assertTrue(animated.might_be_time_varying)
            result = animated.flattened(time=1)
        with result:
            self.assertEqual(result.copy().tolist(), oracle["animated"]["at1"])

    def test_point_instances(self):
        with Stage.open(Path(FIXTURE).with_name("point_instances.usda")) as stage:
            visible = stage.point_instances("/Rocks")
            self.assertEqual(stage.instance_mask("/Rocks"), bytes([1, 0, 1]))
            all_rows = stage.point_instances("/Rocks", apply_mask=False)
            self.assertEqual(all_rows.prototype_indices.tolist(), [0, 1, 0])
            self.assertEqual(all_rows.matrices[28:31].tolist(), [2, 5, 0])
            local = stage.point_instances("/Rocks", time=1, apply_mask=False,
                                          include_prototype_transform=False)
            self.assertEqual(local.matrices[28:31].tolist(), [2, 0, 0])
            for path, code in (("/Loose", "instancer.not_instancer"), ("/Bad", "instancer.prototype_index")):
                with self.assertRaises(LayerstackError) as failure:
                    stage.point_instances(path)
                self.assertEqual(failure.exception.code, code)
        self.assertEqual(visible.count, 2)
        self.assertEqual(visible.prototypes, ("/Rocks/Pebble", "/Rocks/Boulder"))
        self.assertEqual(visible.indices.tolist(), [0, 2])
        self.assertEqual(visible.ids.tolist(), [10, 9007199254740993])
        self.assertEqual(visible.matrices[28:31].tolist(), [4, 0, 0])

    def test_native_instances(self):
        with Stage.open(Path(FIXTURE).with_name("instances.usda")) as stage:
            groups = stage.prototypes()
            north = stage.prim("/North")
            self.assertTrue(north.status().instance)
            self.assertEqual(north.children(include_all=True), [])
            bulb, = north.children(instance_proxies=True)
            self.assertEqual(bulb.path, "/North/Bulb")
            self.assertTrue(bulb.status().instance_proxy)
            self.assertTrue(stage.prim("/Beacon").status().abstract)
            def spheres(**options):
                return [p.path for p in stage.traverse(is_a="Sphere", **options)]
            self.assertEqual(spheres(), ["/Loose/Bulb"])
            self.assertEqual(spheres(include_all=True), ["/Beacon/Bulb", "/Loose/Bulb"])
            expanded = ["/South/Bulb", "/North/Bulb", "/Loose/Bulb"]
            self.assertEqual(spheres(instance_proxies=True), expanded)
            self.assertEqual(spheres(instance_proxies=True, include_all=True), ["/Beacon/Bulb", *expanded])
        self.assertEqual([g.instances for g in groups], [("/South", "/North"), ("/Desk",)])

    def test_scene_navigation(self):
        with Stage.open(Path(FIXTURE).with_name("navigation.usda")) as stage:
            root = stage.pseudo_root()
            self.assertIsNone(root.parent())
            group = stage.default_prim()
            self.assertEqual(group.parent(), root)
            self.assertEqual(group, root.children()[0])
            self.assertEqual([p.name for p in group.children()], ["Animated", "Plate"])
            self.assertEqual([p.name for p in group.children(include_all=True)],
                             ["Animated", "Base", "Undeclared", "Off", "Plate"])
            self.assertEqual([p.path for p in stage.traverse(is_a="Mesh")], ["/Set/Plate"])
            self.assertEqual({a.name for a in group.attributes(authored_only=True)}, {"source", "signal"})
            self.assertEqual({r.name for r in group.relationships(authored_only=True)}, {"focus", "proxy"})
            self.assertIsNone(group.attribute("focus"))
            self.assertIsNone(group.relationship("source"))
            self.assertIsNone(stage.attribute("/Set.absent"))
            self.assertEqual(group.attribute("signal").connections(), ["/Set.source"])
            self.assertEqual(group.attribute("source").time_samples(), [])
            self.assertEqual(group.relationship("focus").targets(), ["/Set.proxy"])
            self.assertEqual(group.relationship("focus").targets(forwarded=True), ["/Set/Animated"])
            size = stage.attribute("/Set/Animated.size")
            self.assertEqual(size.prim.name, "Animated")
            self.assertEqual(size.time_samples(), [-0.5, 1.5])
            self.assertEqual(size.read_scalar(time=0.5).value.value, 4)
            self.assertTrue(size.prim.schema().is_a("Cube"))
            self.assertTrue(size.prim.attribute("visibility").value_source().has_value)
            with stage.edit() as edit:
                edit.prim(group.path).set_targets("focus", "/Set/Plate")
                with edit.commit() as receipt:
                    self.assertEqual(group.relationship("focus").targets(), ["/Set/Plate"])
                    with stage.undo(receipt):
                        self.assertEqual(group.relationship("focus").targets(), ["/Set.proxy"])
        with self.assertRaises(RuntimeError):
            size.time_samples()
        with Stage.create("empty.usda") as stage:
            self.assertIsNone(stage.default_prim())
        with Stage.open(FIXTURE) as stage:
            [plate] = stage.traverse(is_a="Mesh")
            self.assertEqual(plate.schema().type_name, "FutureMesh")
            with plate.attribute("points").read_numeric() as points:
                self.assertEqual(len(points.copy()), 12)

    def test_live_prim_and_detached_inspection(self):
        with Stage.open(FIXTURE) as stage:
            world, plate = stage.traverse()
            self.assertIsNone(world.as_mesh())
            self.assertEqual(plate, stage.prim("/World/Plate"))
            self.assertTrue(plate.is_a("Imageable"))
            self.assertEqual(len(plate.as_mesh().read().indices), 6)
            self.assertEqual(stage.inspect([]), [])
            rows = stage.inspect([plate.path, world.path, plate.path])
            self.assertEqual(rows[0], rows[2])
            self.assertEqual(rows[1].path, world.path)
            self.assertEqual(rows[0].type_name, "FutureMesh")
            self.assertTrue(rows[0].is_mesh)
            self.assertIsNone(plate.material_binding())
            with self.assertRaises(LayerstackError) as error:
                stage.inspect([plate.path, "/Missing"])
            self.assertEqual(error.exception.code, "prim.not_found")

            with stage.edit() as edit:
                parent = edit.prim(world.path)
                parent.translate(1, 2, 3)
                parent.apply_api("MaterialBindingAPI")
                parent.set_targets("material:binding", "/World/Fabric")
                parent.set_targets("material:binding:preview", "/Missing")
                edit.define_prim("/World/Fabric", "Material")
                with edit.commit() as receipt:
                    self.assertEqual(plate.world_transform()[12:15], (1, 2, 3))
                    self.assertEqual(plate.world_bounds().minimum, (1, 2, 3))
                    self.assertEqual(world.world_bounds().maximum, (2, 3, 3))
                    self.assertEqual(plate.material_binding().relationship, "/World.material:binding")
                    material = plate.bound_material()
                    self.assertTrue(material.is_a("Material"))
                    self.assertIsNone(material.world_bounds())
                    self.assertIsNone(plate.bound_material("preview"))
                    self.assertEqual(plate.material_binding("preview").target, "/Missing")
                    with stage.undo(receipt):
                        self.assertEqual(plate.world_bounds(), rows[0].world_bounds)
                        self.assertIsNone(plate.material_binding())
                        with self.assertRaises(LayerstackError):
                            material.is_a("Material")
        self.assertEqual(rows[0].world_bounds.maximum, (1, 1, 0))
        with self.assertRaises(RuntimeError):
            plate.world_bounds()

    def test_bounds_failures_are_local_to_each_row(self):
        with Stage.open(Path(FIXTURE).with_name("inspection.usda")) as stage:
            with self.assertRaises(LayerstackError) as strict:
                stage.inspect()
            self.assertEqual(strict.exception.code, "bounds.failed")
            paths = ["/World", "/World/Broken", "/World/Empty", "/World/Triangle", "/World/Broken"]
            rows = stage.inspect(paths, report_bounds_errors=True)
            self.assertEqual([row.path for row in rows], paths)
            self.assertEqual(rows[1], rows[4])
            self.assertIsNone(rows[2].world_bounds)
            self.assertIsNone(rows[2].bounds_error)
            self.assertEqual(rows[3].world_bounds.maximum, (6, 1, 0))
            self.assertIsNone(rows[3].bounds_error)
            self.assertEqual(rows[1].world_transform[12], 5)
            self.assertEqual(rows[1].material_binding.target, "/World/Fabric")
            with self.assertRaises(LayerstackError) as missing:
                stage.inspect(["/World/Broken", "/Gone"], report_bounds_errors=True)
            self.assertEqual(missing.exception.code, "prim.not_found")
            with self.assertRaises(LayerstackError):
                stage.prim("/World/Broken").world_bounds()

            # Repair the mesh after warming both the parent and child queries.
            with stage.read_numeric("/World/Triangle.points") as points, stage.edit() as edit:
                edit.prim("/World/Broken").set("points", points)
                with edit.commit():
                    for row in stage.inspect(paths[:2], report_bounds_errors=True):
                        self.assertIsNone(row.bounds_error)
                        self.assertEqual(row.world_bounds.maximum, (6, 1, 0))
        for row in rows[:2]:
            self.assertIsNone(row.world_bounds)
            self.assertEqual(row.bounds_error.code, "bounds.extent")
            self.assertIn("/World/Broken", row.bounds_error.message)

    def test_inspection_time_changes(self):
        scene = b"""#usda 1.0
def Cube "Box" {
    double3 xformOp:translate.timeSamples = { 1: (0,0,0), 3: (4,0,0) }
    uniform token[] xformOpOrder = ["xformOp:translate"]
}
"""
        with Stage.open_bytes("cube.usda", scene) as stage:
            box = stage.prim("/Box")
            for t, x in [(1, 0), (3, 4), (2, 2), (1, 0)]:
                self.assertEqual(box.world_transform(time=t)[12], x)
                self.assertEqual(box.world_bounds(time=t).minimum[0], x - 1)

    def test_composed_lists_replace_clear_and_undo(self):
        with Stage.open(Path(FIXTURE).with_name("property_lists.usda")) as stage, stage.root_layer() as root:
            def check(scene, subjects, sources):
                placed = scene.prim("/Placed")
                self.assertEqual(placed.relationship("subjects").targets(), [f"/Placed/{n}" for n in subjects])
                drive = placed.attribute("drive")
                self.assertEqual(drive.connections(), [f"/Placed/{n}.out" for n in sources])
                self.assertEqual(drive.read_scalar().value.value, 7)

            check(stage, "AB", "AB")
            with stage.edit() as edit:
                placed = edit.prim("/Placed")
                placed.remove_target("subjects", "/Placed/A")
                placed.add_target("subjects", "/Placed/C", ListPosition.BACK_OF_APPEND)
                placed.remove_connection("drive", "/Placed/A.out")
                placed.add_connection("drive", "/Placed/C.out")
                with edit.commit():
                    check(stage, "BC", "CB")
                    for fmt in LayerFormat:
                        with Stage.open_bytes("round.usd", stage.export_layer(root, fmt)) as saved:
                            check(saved, "BC", "CB")

            with stage.edit() as edit:
                placed = edit.prim("/Placed")
                placed.set_targets("subjects")
                placed.set_connections("drive")
                with edit.commit():
                    check(stage, "", "")

            with stage.edit() as edit:
                placed = edit.prim("/Placed")
                placed.clear_targets("subjects")
                placed.clear_connections("drive")
                with edit.commit() as receipt:
                    check(stage, "AB", "AB")
                    stage.undo(receipt).close()
                check(stage, "", "")

    def test_mapped_lists_and_invalid_property_kinds(self):
        with Stage.open(Path(FIXTURE).with_name("property_lists.usda")) as stage:
            placed = stage.prim("/Placed")
            with placed.arc_edit_target(placed.composition_arcs()[1]) as target, target.edit() as edit:
                prim = edit.prim("/Placed")
                prim.add_target("subjects", "/Placed/C", ListPosition.FRONT_OF_PREPEND)
                prim.set_connections("drive", "/Placed/C.out", "/Placed/A.out")
                with edit.commit():
                    rig = stage.prim("/Rig")
                    self.assertEqual(rig.relationship("subjects").targets(), ["/Rig/C", "/Rig/A", "/Rig/B"])
                    self.assertEqual(rig.attribute("drive").connections(), ["/Rig/C.out", "/Rig/A.out"])
                    self.assertEqual(placed.attribute("drive").connections(), ["/Placed/C.out", "/Placed/A.out"])

            for method, name in [("clear_targets", "drive"), ("clear_connections", "subjects"),
                                 ("set_connections", "missing")]:
                with self.subTest(method=method), stage.edit() as edit:
                    prim = edit.prim("/Placed")
                    prim.set_targets("subjects")
                    getattr(prim, method)(name)
                    with self.assertRaises(LayerstackError) as failure:
                        edit.commit()
                    self.assertEqual(failure.exception.edit_index, 1)
                    self.assertEqual(len(placed.relationship("subjects").targets()), 3)

    def test_clear_and_block_attribute_values(self):
        source = b"""#usda 1.0
def "Base" {
    custom double weight = 10
    double weight.timeSamples = { 1: 1, 3: 9 }
}
def "Shot" (references = </Base>) {
    custom double weight = 20 (documentation = "Keep me")
    double weight.timeSamples = { 2: 12, 4: 14 }
    custom rel owner = </Base>
}
"""
        with Stage.open_bytes("take.usda", source) as stage, stage.root_layer() as root:
            weight = stage.attribute("/Shot.weight")

            def check(attr, default, sampled, times):
                self.assertEqual(attr.time_samples(), times)
                self.assertEqual(attr.metadata("documentation").value.value, "Keep me")
                for time, expected in [(None, default), (2, sampled)]:
                    if expected is None:
                        self.assertFalse(attr.explain(time=time).source.has_value)
                    else:
                        self.assertEqual(attr.read_scalar(time=time).value.value, expected)

            for method, default, sample, times in [
                ("clear_value", 10, 12, [2, 4]),
                ("clear_attribute", 10, 5, [1, 3]),
                ("block_animation", 10, 10, []),
                ("block_value", None, None, []),
            ]:
                with self.subTest(method=method), stage.edit() as edit:
                    getattr(edit.prim("/Shot"), method)("weight")
                    with edit.commit() as receipt:
                        check(weight, default, sample, times)
                        for fmt in LayerFormat:
                            with Stage.open_bytes("saved.usd", stage.export_layer(root, fmt)) as saved:
                                check(saved.attribute("/Shot.weight"), default, sample, times)
                        stage.undo(receipt).close()
                    check(weight, 20, 12, [2, 4])

            with stage.edit() as edit:
                prim = edit.prim("/Shot")
                prim.clear_attribute("weight")
                prim.block_value("owner")
                with self.assertRaises(LayerstackError) as failure:
                    edit.commit()
                self.assertEqual(failure.exception.edit_index, 1)
            check(weight, 20, 12, [2, 4])

    def test_clear_sample_in_stage_time(self):
        with Stage.open(Path(FIXTURE).with_name("opinions.usda")) as stage:
            delayed = stage.prim("/Delayed")
            with delayed.arc_edit_target(delayed.composition_arcs()[1]) as target, target.edit() as edit:
                prim = edit.prim(delayed.path)
                with self.assertRaises(LayerstackError):
                    prim.clear_value("size", time=float("nan"))
                prim.clear_value("size", time=12)
                with edit.commit() as receipt:
                    self.assertEqual(stage.attribute("/Source.size").time_samples(), [3])
                    self.assertEqual(delayed.attribute("size").time_samples(), [16])
                    stage.undo(receipt).close()
                self.assertEqual(delayed.attribute("size").time_samples(), [12, 16])

    def test_edit_through_a_retimed_reference(self):
        with Stage.open(Path(FIXTURE).with_name("opinions.usda")) as stage:
            delayed = stage.prim("/Delayed")
            original = stage.prim("/Source").attribute("size")
            with delayed.arc_edit_target(delayed.composition_arcs()[1]) as target:
                self.assertEqual(target.map_to_spec_path("/Delayed.size"), "/Source.size")
                self.assertIsNone(target.map_to_spec_path("/Blocked"))
                # The source also lives in the root layer. A mapped edit
                # must not move outside the reference and change stage units.
                with target.edit() as edit:
                    edit.set_meters_per_unit(100)
                    with self.assertRaisesRegex(LayerstackError, "direct root"):
                        edit.commit()
                with target.edit() as edit:
                    edit.prim(delayed.path).set("size", Scalar(ScalarKind.REAL, 12), time=14)
                    with edit.commit() as receipt:
                        self.assertEqual(original.time_samples(), [1, 2, 3])
                        self.assertEqual(original.read_scalar(time=2).value.value, 12)
                        stage.undo(receipt).close()
                self.assertEqual(original.time_samples(), [1, 3])

    def test_direct_variant_and_stale_arc(self):
        with Stage.open(Path(FIXTURE).with_name("composition.usda")) as stage:
            placed = stage.prim("/Placed")
            with placed.arc_edit_target(placed.composition_arcs()[2]) as target:
                with target.edit() as pending, stage.edit() as switch:
                    pending.prim("/Placed/Shape").set("size", Scalar(ScalarKind.REAL, 9))
                    switch.prim(placed.path).set_variant_selection("style", "round")
                    switch.commit().close()
                    with self.assertRaises(LayerstackError) as stale:
                        pending.commit()
                    self.assertEqual(stale.exception.code, "edit.stale_edit_target")
            with stage.variant_edit_target("/Asset{style=plain}") as direct, direct.edit() as edit:
                self.assertEqual(direct.map_to_spec_path("/Asset/Shape.size"), "/Asset{style=plain}Shape.size")
                edit.prim("/Asset/Shape").set("size", Scalar(ScalarKind.REAL, 8))
                edit.commit().close()
            self.assertEqual(stage.prim("/Asset/Shape").attribute("size").read_scalar().value.value, 8)
            self.assertTrue(stage.prim("/Placed/Shape").is_a("Sphere"))

    def test_edit_shared_source_and_export_only_the_asset(self):
        with Stage.open(MARKET / "market.usda") as stage, stage.root_layer() as root:
            before = stage.export_layer(root)
            east = stage.prim("/Market/East/Roof")
            west = stage.prim("/Market/West/Roof")
            with east.arc_edit_target(east.composition_arcs()[1]) as target, target.layer() as asset:
                with target.edit() as edit:
                    edit.prim(east.path).set("doubleSided", Scalar(ScalarKind.BOOL, False))
                    edit.prim(west.path).set("doubleSided", Scalar(ScalarKind.BOOL, False))
                    with self.assertRaises(LayerstackError) as unmapped:
                        edit.commit()
                    self.assertEqual(unmapped.exception.code, "edit.rejected.unmappable")
                    self.assertEqual(unmapped.exception.edit_index, 1)
                self.assertTrue(east.attribute("doubleSided").read_scalar().value.value)
                with target.edit() as edit:
                    edit.prim(east.path).set("doubleSided", Scalar(ScalarKind.BOOL, False))
                    with edit.commit() as receipt:
                        self.assertFalse(west.attribute("doubleSided").read_scalar().value.value)
                        self.assertEqual(stage.export_layer(root), before)
                        data = stage.export_layer(asset)
                        with Stage.open_bytes("asset.usda", data) as exported:
                            self.assertFalse(exported.prim("/Canopy").attribute("doubleSided").read_scalar().value.value)
                        stage.undo(receipt).close()
                self.assertTrue(west.attribute("doubleSided").read_scalar().value.value)

    def test_variant_switch_recomposes_a_retimed_reference(self):
        with Stage.open(Path(FIXTURE).with_name("composition.usda")) as stage:
            placed = stage.prim("/Placed")
            shape = stage.prim("/Placed/Shape")
            old = placed.variant_sets()
            self.assertIsNone(old["finish"].selection)
            self.assertEqual(old["style"].choices, ("plain", "round"))
            self.assertTrue(shape.is_a("Cube"))
            arcs = placed.composition_arcs()
            self.assertEqual([(a.kind, a.parent) for a in arcs],
                             [("local", None), ("references", 0), ("variants", 1)])
            self.assertIsNone(arcs[1].asset_path)
            self.assertEqual(arcs[1].authoring_layer, arcs[0].stack)
            self.assertEqual((arcs[2].layers[0].offset, arcs[2].layers[0].scale), (10, 2))
            with stage.edit() as edit:
                edit.prim(placed.path).set_variant_selection("style", "round")
                with edit.commit() as changed:
                    self.assertTrue(shape.is_a("Sphere"))
                    self.assertEqual(placed.variant_sets()["style"].selection, "round")
                    self.assertEqual(placed.composition_arcs()[-1].site, "/Asset{style=round}")
                    stage.undo(changed).close()
            self.assertTrue(shape.is_a("Cube"))
        self.assertEqual(arcs[2].site, "/Asset{style=plain}")
        self.assertEqual(old["style"].selection, "plain")

    def test_spec_stacks_and_stage_time_explanations(self):
        with Stage.open(Path(FIXTURE).with_name("opinions.usda")) as stage:
            prim = stage.prim("/Delayed")
            self.assertEqual([o.spec_path for o in prim.prim_stack()], ["/Delayed", "/Source"])
            self.assertEqual([o.spec_path for o in prim.relationship("owner").property_stack()],
                             ["/Delayed.owner", "/Source.owner"])
            self.assertFalse(prim.attribute("visibility").property_stack())
            size = prim.attribute("size")
            why = size.explain(time=14)
            self.assertEqual(why.source, size.value_source(time=14))
            self.assertEqual(why.samples, (12, 16))
            self.assertEqual(size.read_scalar(time=14).value.value, 4)
            self.assertEqual(why.opinions[0].layer_id, size.property_stack()[0].layer_id)
            blocked = stage.prim("/Blocked").attribute("size").explain(time=2)
            self.assertEqual(blocked.source.kind, ValueSourceKind.FALLBACK)
            self.assertIsNone(blocked.samples)
            self.assertEqual([(o.role, o.detail) for o in blocked.opinions],
                             [("block", None), ("ignored", "cutOffByBlock")])
        source, = why.opinions
        self.assertEqual((source.spec_path, source.arc, source.offset, source.scale),
                         ("/Source.size", "references", 10, 2))

    def test_market_inventory(self):
        rows = json.loads((MARKET / "python.json").read_bytes())
        self.assertEqual([row["path"] for row in rows], ["/Market/West/Roof", "/Market/East/Roof"])
        for row, x, peak in zip(rows, [-2.25, 2.25], [3.5, 4.5]):
            self.assertEqual(row["matrix"][12:15], [x, 0, 0])
            self.assertEqual(row["min"], [x - 2, 2.5, -1.5])
            self.assertEqual(row["max"], [x + 2, peak, 1.5])
            self.assertEqual(row["target"], "/Market/Fabric")
            self.assertIs(row["resolved"], True)

    def test_market_round_trip_across_bindings(self):
        # The C# asset stays reusable. Only the east roof overrides geometry.
        with Stage.open(MARKET / "canopy.usdc") as source, Stage.open(MARKET / "market.usda") as stage:
            self.assertEqual(stage.asset_status(), [])
            east = stage.prim("/Market/East/Roof")
            local, reference = east.composition_arcs()
            self.assertEqual(reference.asset_path, "./canopy.usdc")
            self.assertEqual(reference.authoring_layer, local.stack)
            self.assertEqual(Path(reference.authoring_layer.identifier).name, "market.usda")
            self.assertEqual(Path(reference.stack.identifier).name, "canopy.usdc")
            why = east.attribute("points").explain()
            self.assertEqual([(Path(o.identifier).name, o.spec_path, o.detail) for o in why.opinions], [
                ("market.usda", "/Market/East/Roof.points", "value"),
                ("canopy.usdc", "/Canopy.points", "shadowed"),
            ])
            fabric = east.bound_material()
            surface = fabric.material_terminal().shader.inspect_shading()
            self.assertEqual(surface.shader_id, "UsdPreviewSurface")
            stripes = surface.inputs["diffuseColor"].value_sources().sources[0].attribute
            self.assertEqual(stripes.path, "/Market/Fabric/Stripes.outputs:result")
            reader = stripes.prim.inspect_shading()
            self.assertEqual(reader.shader_id, "UsdPrimvarReader_float3")
            self.assertEqual(reader.inputs["varname"].attribute.read_scalar().value.value, "displayColor")
            original = source.read_mesh("/Canopy")
            self.assertEqual(len(original.indices), 72)
            for side, peak in [("West", 3.5), ("East", 4.5)]:
                path = f"/Market/{side}/Roof"
                with stage.read_numeric(f"/Market/{side}.xformOp:translate") as position:
                    self.assertEqual(list(position.copy()), [-2.25 if side == "West" else 2.25, 0, 0])
                mesh = stage.read_mesh(path)
                self.assertEqual(mesh.indices, original.indices)
                self.assertEqual(mesh.colors, original.colors)
                stripes = stage.prim(path).primvar("displayColor")
                self.assertEqual(stripes.interpolation, "uniform")
                self.assertEqual(stripes.indices().tolist(), [0, 1] * 6)
                self.assertEqual(max(mesh.positions[1::3]), peak)
                with stage.read_numeric(path + ".extent") as extent:
                    self.assertEqual(extent.copy()[4], peak)
                if side == "West":
                    self.assertEqual(mesh.positions, original.positions)
            with stage.root_layer() as root:
                layer = stage.export_layer(root)
                self.assertEqual(layer.count(b"@./canopy.usdc@"), 2)
                self.assertNotIn(b"faceVertexIndices", layer)
        if sys.platform != "win32":
            preview = ET.parse(MARKET / "roofs.svg")
            fills = [p.get("fill") for p in preview.findall(".//{*}polygon")]
            self.assertEqual(fills, ["#a4dfc8", "#a4dfc8", "#15786f", "#15786f"] * 12)
            self.assertEqual([e.text for e in preview.findall(".//{*}text") if e.text.endswith(" m")],
                             ["3.5 m", "4.5 m"])

    def test_unindexed_override_blocks_referenced_indices(self):
        east = "/Market/East/Roof"
        with Stage.open(MARKET / "market.usda") as stage, stage.edit() as edit:
            color = stage.prim(east).primvar("displayColor")
            self.assertEqual(color.indices().tolist(), [0, 1] * 6)
            with NumericValue.create("color3f[]", NumericKind.F32, array("f", [1, 0, 0])) as red:
                edit.prim(east).set_primvar("displayColor", red, "constant")
            with edit.commit() as receipt:
                self.assertIsNone(color.indices())
                painted = stage.read_mesh(east)
                self.assertEqual(painted.colors.tolist(), [1, 0, 0] * painted.vertex_count)
                stage.undo(receipt).close()
            self.assertEqual(color.indices().tolist(), [0, 1] * 6)

    def test_generated_editors_match_the_native_registry(self):
        with Stage.create("schemas.usda") as stage:
            with stage.transaction() as edit:
                editors = [define("/" + name) for name, define in inspect.getmembers(edit, inspect.ismethod)
                           if name.startswith("define_") and name != "define_prim"]
            concrete = {s.name for s in stage.schemas() if s.kind == SchemaKind.CONCRETE_TYPED}
            self.assertEqual({p.type_name for p in stage.prims()}, concrete)
            for editor in editors:
                schema = stage.inspect_schema(editor.path)
                self.assertEqual(type(editor).__name__, schema.type_name + "Edit")
                declared = {p.name: p.type_name for p in schema.properties}
                for _, field in inspect.getmembers(editor):
                    if isinstance(field, AttributeEdit):
                        self.assertEqual(declared[field.name], field.type_name, editor.path)
                    elif isinstance(field, RelationshipEdit):
                        self.assertIsNone(declared[field.name], editor.path)

    def test_generated_camera_and_light(self):
        with Stage.create("shot.usda") as stage:
            with stage.transaction() as edit:
                camera = edit.define_camera("/Cam")
                with self.assertRaises(AttributeError):
                    camera.focal_length = 50
                camera.projection.set("perspective")
                camera.clipping_range.set((0.125, 1000))
                camera.focal_length.set(35, time=1)
                camera.focal_length.set(55, time=25)
                camera.visibility.set("inherited")
                subjects = camera.apply_collection("shot:subjects")
                subjects.includes.set_targets("/Fill")
                camera.apply_collection("background").include_root.set(True)
                fill = edit.define_dome_light("/Fill")
                fill.intensity.set(2)
                fill.texture_file.set("sky.exr")
            self.assertEqual(stage.relationship_targets("/Cam.collection:shot:subjects:includes"), ["/Fill"])
            self.assertEqual(stage.read_scalar("/Cam.collection:background:includeRoot").value,
                             Scalar(ScalarKind.BOOL, True))
            self.assertEqual(stage.read_scalar("/Cam.focalLength", time=13),
                             AttributeValue("float", Scalar(ScalarKind.REAL, 45)))
            self.assertEqual(stage.read_scalar("/Fill.inputs:texture:file").value, Scalar(ScalarKind.ASSET, "sky.exr"))
            self.assertEqual(stage.read_scalar("/Cam.visibility").value, Scalar(ScalarKind.TOKEN, "inherited"))
            with stage.read_numeric("/Cam.clippingRange") as value:
                self.assertEqual(value.copy().tolist(), [0.125, 1000])
            with self.assertRaises(RuntimeError):
                camera.focal_length.set(85)
            with self.assertRaises(TypeError):
                with stage.transaction() as edit:
                    camera = edit.define_camera("/Rejected")
                    camera.focal_length.set(True)
            self.assertNotIn("/Rejected", [p.path for p in stage.prims()])
            with self.assertRaises(ValueError):
                with stage.transaction() as edit:
                    edit.define_mesh("/Bad").points.set([(1, 2), (3, 4, 5, 6)])
            self.assertNotIn("/Bad", [p.path for p in stage.prims()])

    def test_generated_skinning_and_half_values(self):
        with Stage.create("rig.usda") as stage, stage.edit() as edit:
            rig = edit.define_skel_root("/Rig")
            rig.apply_skel_binding().animation_source.set_targets("/Rig/Move")
            anim = edit.define_skel_animation("/Rig/Move")
            anim.joints.set(["root", "root/child"])
            anim.scales.set([(1, 1, 1), (1, 0.5, 1)])
            anim.rotations.set([(0, 0, 0, 1), (0, 1, 0, 0)])
            mesh = edit.define_mesh("/Rig/Body")
            points = array("f", [1, 2, 3])
            mesh.points.set(points)
            points[0] = 99
            with edit.commit() as receipt:
                self.assertEqual(stage.relationship_targets("/Rig.skel:animationSource"), ["/Rig/Move"])
                self.assertEqual(stage.attribute("/Rig/Move.joints").read_tokens(), ["root", "root/child"])
                with stage.read_numeric("/Rig/Body.points") as value:
                    self.assertEqual(value.layout.type_name, "point3f[]")
                    self.assertEqual(value.copy().tolist(), [1, 2, 3])
                with stage.read_numeric("/Rig/Move.scales") as value:
                    self.assertEqual(value.copy().tolist(), [0x3c00] * 4 + [0x3800, 0x3c00])
                with stage.read_numeric("/Rig/Move.rotations") as value:
                    self.assertEqual(value.copy().tolist(), [0, 0, 0, 1, 0, 1, 0, 0])
                stage.undo(receipt).close()
                self.assertNotIn("/Rig", [p.path for p in stage.prims()])

    def test_scene_session_undo_and_lifetime(self):
        with Stage.create("set/model.usda") as stage, stage.root_layer() as root:
            before = stage.export_layer(root)
            with stage.edit() as edit:
                abandoned = edit.define_mesh("/Discard")
            with self.assertRaisesRegex(RuntimeError, "closed"):
                abandoned.make_default()
            with stage.edit() as edit:
                prim = edit.define_xform("/Model")
                prim.make_default()
                edit.set_up_axis("Z")
                edit.set_meters_per_unit(0.01)
                prim.apply_api("CollectionAPI", "parts")
                prim.set("collection:parts:includeRoot", Scalar(ScalarKind.BOOL, True))
                prim.set_targets("link", "/Model")
                prim.add_reference("./part.usda", "/Part")
                self.assertEqual(stage.export_layer(root), before)
                with edit.commit() as receipt:
                    after = stage.export_layer(root)
                    self.assertIn(b'defaultPrim = "Model"', after)
                    self.assertIn(b'upAxis = "Z"', after)
                    self.assertIn(b'metersPerUnit = 0.01', after)
                    self.assertEqual(stage.relationship_targets("/Model.link"), ["/Model"])
                    self.assertEqual(stage.pending_assets()[0].identifier, "set/part.usda")
                    with stage.undo(receipt) as undo:
                        self.assertEqual(stage.export_layer(root), before)
                        with stage.undo(undo):
                            self.assertEqual(stage.export_layer(root), after)
                with self.assertRaisesRegex(RuntimeError, "closed"):
                    edit.commit()

    def test_external_payload_and_variant_selection(self):
        asset = b"""#usda 1.0
(defaultPrim = "Asset")
def Xform "Asset" (
    variants = { string finish = "plain" }
    prepend variantSets = "finish"
) {
    variantSet "finish" = {
        "plain" {
            def "Paint" {}
        }
        "oak" {
            def "Wood" {}
        }
    }
}
"""
        with Stage.create("set/model.usda") as stage, stage.root_layer() as root:
            with stage.edit() as edit:
                model = edit.define_xform("/Model")
                model.add_payload("./asset.usda")
                model.set_variant_selection("finish", "oak")
                with edit.commit():
                    self.assertEqual(stage.pending_assets()[0].identifier, "set/asset.usda")
            stage.supply_asset("set/asset.usda", asset)
            self.assertFalse(stage.load_supplied().failures)

            def paths():
                return [prim.path for prim in stage.prims()]

            self.assertIn("/Model/Wood", paths())
            with stage.edit() as edit:
                model = edit.prim("/Model")
                model.add_payload("./asset.usda")
                model.set_variant_selection("finish", None)
                with edit.commit() as receipt:
                    self.assertEqual(stage.export_layer(root).count(b"@./asset.usda@"), 1)
                    self.assertIn("/Model/Paint", paths())
                    with stage.undo(receipt):
                        self.assertIn("/Model/Wood", paths())

    def test_scene_session_rejection(self):
        with Stage.create("model.usda") as stage, stage.root_layer() as root:
            before = stage.export_layer(root)
            with stage.edit() as edit:
                edit.define_mesh("/Model").set_variant_selection("finish", "foo bar")
                with self.assertRaises(LayerstackError) as rejected:
                    edit.commit()
                self.assertEqual(rejected.exception.edit_index, 1)
                self.assertEqual(stage.export_layer(root), before)
            for target in ["/", "relative", "/Part.attr", "/Part{v=bad}"]:
                with self.subTest(target=target), stage.edit() as edit:
                    edit.set_up_axis("Y")
                    item = edit.define_mesh("/Model/Part")
                    item.add_reference("./part.usda", target)
                    with self.assertRaises(LayerstackError) as rejected:
                        edit.commit()
                    self.assertEqual(rejected.exception.edit_index, 2)
                    with self.assertRaisesRegex(RuntimeError, "closed"):
                        item.translate(1, 2, 3)
            with stage.edit() as edit:
                for meters in [0, -1, float("inf"), float("nan")]:
                    with self.assertRaises(LayerstackError):
                        edit.set_meters_per_unit(meters)
                edit.define_mesh("/Model/Part").make_default()
                with self.assertRaises(LayerstackError):
                    edit.commit()
            self.assertEqual(stage.export_layer(root), before)

    def test_translate_preserves_order_and_precision(self):
        scene = b"""#usda 1.0
def Xform "Model" {
    float3 xformOp:translate = (1, 2, 3)
    float3 xformOp:scale = (2, 2, 2)
    uniform token[] xformOpOrder = ["!resetXformStack!", "xformOp:scale", "xformOp:translate"]
}
"""
        with Stage.open_bytes("model.usda", scene) as stage, stage.root_layer() as root:
            with stage.edit() as edit:
                prim = edit.prim("/Model")
                prim.translate(4, 5, 6)
                prim.translate(7, 8, 9)
                with edit.commit():
                    raw = stage.export_layer(root)
                    self.assertIn(b'float3 xformOp:translate = (7, 8, 9)', raw)
                    self.assertIn(b'["!resetXformStack!", "xformOp:scale", "xformOp:translate"]', raw)

    def test_add_loaded_reference_matches_authored_item(self):
        scene = b"""#usda 1.0
def "Model" (prepend references = @./part.usda@</Part>) {}
"""
        with Stage.open_bytes("set/model.usda", scene) as stage, stage.root_layer() as root:
            stage.supply_asset("set/part.usda", b'#usda 1.0\ndef Mesh "Part" {}\n')
            stage.load_supplied()
            with stage.edit() as edit:
                edit.prim("/Model").add_reference("./part.usda", "/Part")
                with edit.commit():
                    self.assertEqual(stage.export_layer(root).count(b"@./part.usda@"), 1)
                    self.assertEqual(stage.asset_status(), [])
                    self.assertTrue(stage.inspect_schema("/Model").is_a("Mesh"))

    def test_create_is_in_memory_and_uses_registered_schemas(self):
        with TemporaryDirectory() as directory:
            dest = Path(directory) / "fresh.usda"
            with Stage.create(dest.as_posix()) as stage, stage.root_layer() as root:
                self.assertEqual(stage.prims(), [])
                self.assertEqual(stage.local_layers(), [root.identifier])
                with stage.apply_edits(root, DefinePrimEdit("/Ball", "Sphere")):
                    self.assertEqual(stage.read_scalar("/Ball.radius").value.value, 1.0)
                    encoded = stage.export_layer(root)
            self.assertFalse(dest.exists())
            with Stage.open_bytes("result.usda", encoded) as reopened:
                self.assertTrue(reopened.inspect_schema("/Ball").is_a("Sphere"))
        with self.assertRaises(LayerstackError):
            Stage.create("new.usdz")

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

    def test_receipt_impact_survives_undo_and_stage_close(self):
        with Stage.open(FIXTURE) as stage, stage.edit() as edit:
            edit.prim("/World").set("weight", Scalar(ScalarKind.REAL, 9.5))
            edit.prim("/World").set("weight", Scalar(ScalarKind.REAL, 10), time=2)
            edit.define_xform("/World/Plateau")
            receipt = edit.commit()
            with stage.undo(receipt) as inverse:
                self.assertTrue(inverse.impact("/World/Plateau").resynced)
        with receipt:
            self.assertEqual(receipt.impact("/World.weight").fields, ("default", "timeSamples"))
            self.assertTrue(receipt.impact("/World.weight").info_only)
            self.assertTrue(receipt.impact("/World").affected)
            self.assertFalse(receipt.impact("/World").info_only)
            self.assertFalse(receipt.impact("/World/Plate").subtree_affected)
            self.assertTrue(receipt.impact("/World/Plateau/Child.value").resynced)
            self.assertTrue(receipt.impact("/").subtree_affected)
            self.assertFalse(receipt.impact("/").affected)
            with self.assertRaises(LayerstackError):
                receipt.impact("relative")
        with self.assertRaises(RuntimeError):
            receipt.impact("/World")

    def test_property_resync_stays_local(self):
        with Stage.open(MARKET / "market.usda") as stage, stage.edit() as edit:
            roof = "/Market/East/Roof"
            edit.prim(roof).set("doubleSided", Scalar(ScalarKind.BOOL, False))
            with edit.commit() as receipt:
                self.assertTrue(receipt.impact(roof + ".doubleSided").resynced)
                self.assertFalse(receipt.impact(roof + ".points").affected)
                self.assertTrue(receipt.impact(roof).affected)
                self.assertFalse(receipt.impact(roof).resynced)
                self.assertTrue(receipt.impact("/Market/East").subtree_affected)
                self.assertFalse(receipt.impact("/Market/West").subtree_affected)

    def test_receipt_undo_and_property_creation(self):
        with Stage.open(FIXTURE) as stage, stage.root_layer() as root, Stage.open(FIXTURE) as other:
            with self.assertRaises(LayerstackError) as rejected:
                stage.apply_edits(root, DefinePrimEdit("/New"), CreateAttributeEdit("/New.n", "int"),
                                  ValueEdit("/New.n", Scalar(ScalarKind.STRING, "invalid")))
            self.assertEqual(rejected.exception.edit_index, 2)
            self.assertIn("/New.n", str(rejected.exception))
            self.assertNotIn("/New", [p.path for p in stage.prims()])
            with stage.apply_edits(
                root, DefinePrimEdit("/New"), CreateAttributeEdit("/New.n", "int"),
                ValueEdit("/New.n", Scalar(ScalarKind.SIGNED, 7)),
                SetTargetsEdit("/New.link", ("/World", "/World/Plate")),
            ) as receipt:
                self.assertEqual(receipt.target, root.id)
                self.assertEqual(receipt.written_layers, (root.id,))
                self.assertEqual(stage.read_scalar("/New.n").value.value, 7)
                self.assertEqual(stage.relationship_targets("/New.link"), ["/World", "/World/Plate"])
                with self.assertRaises(LayerstackError) as foreign:
                    other.undo(receipt)
                self.assertEqual(foreign.exception.code, "receipt.affinity")
                with stage.undo(receipt) as inverse:
                    self.assertNotIn("/New", [p.path for p in stage.prims()])
                    with self.assertRaises(LayerstackError) as spent:
                        stage.undo(receipt)
                    self.assertEqual(spent.exception.code, "receipt.released")
                    with stage.undo(inverse):
                        self.assertEqual(stage.read_scalar("/New.n").value.value, 7)
        self.assertTrue(any(c.path == "/New" for c in receipt.changes))
        self.assertFalse(receipt.load.has_errors)

    def test_conflicting_undo_protects_later_edits(self):
        with Stage.open(FIXTURE) as stage, stage.root_layer() as root:
            def change(n):
                return stage.apply_edits(root, ValueEdit("/World.weight", Scalar(ScalarKind.REAL, n)))

            with change(4.0) as first, change(7.0) as second:
                with self.assertRaises(LayerstackError) as stale:
                    stage.undo(first)
                self.assertEqual(stale.exception.code, "edit.stale")
                self.assertEqual(stage.read_scalar("/World.weight").value.value, 7.0)
                with stage.undo(second), stage.undo(first):
                    self.assertEqual(stage.read_scalar("/World.weight").value.value, 2.5)

    def test_initial_file_failure_survives_reload(self):
        with TemporaryDirectory() as directory:
            source = Path(directory) / "root.usda"
            source.write_bytes(b'#usda 1.0\ndef "Model" (references = @./child.usda@</Part>) {}\n')
            with Stage.open(str(source)) as stage:
                initial = stage.open_report()
                failure, = initial.failures
                self.assertEqual(failure.code, "io.not_found")
                self.assertEqual(stage.asset_status()[0].identifier, failure.identifier)
                source.with_name("child.usda").write_bytes(b'#usda 1.0\ndef "Part" {}\n')
                self.assertFalse(stage.reload().has_errors)
                self.assertEqual(stage.asset_status(), [])
                self.assertEqual(stage.open_report(), initial)

    def test_nested_identifiers_and_retry(self):
        root = (b'#usda 1.0\ndef "Left" (references = @left/model.usda@</Model>) {}\n'
                b'def "Right" (references = @right/model.usda@</Model>) {}\n')
        model = b'#usda 1.0\ndef "Model" (references = @part.usda@</Part>) {}\n'
        part = b'#usda 1.0\ndef "Part" {\n custom int value = 1\n}\n'
        with Stage.open_bytes("set/root.usda", root) as stage:
            initial = stage.open_report()
            for side in ("left", "right"):
                stage.supply_asset(f"set/{side}/model.usda", model)
            stage.load_supplied()
            self.assertEqual({a.identifier for a in stage.asset_status()},
                             {"set/left/part.usda", "set/right/part.usda"})
            stage.supply_asset("set/left/part.usda", part)
            stage.supply_asset("set/right/part.usda", None)
            self.assertTrue(stage.load_supplied().has_errors)
            missing, = stage.asset_status()
            self.assertEqual((missing.anchor_identifier, missing.reason, missing.prims),
                             ("set/right/model.usda", "io.not_found", ("/Right",)))
            stage.supply_asset("set/right/part.usda", part.replace(b"value = 1", b"value = 2"))
            self.assertFalse(stage.reload().has_errors)
            self.assertEqual(stage.asset_status(), [])
            self.assertEqual(stage.open_report(), initial)
            self.assertEqual(stage.read_scalar("/Left.value").value.value, 1)
            self.assertEqual(stage.read_scalar("/Right.value").value.value, 2)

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
            report = stage.load_supplied()
            self.assertEqual(len(report.loaded), 2)
            self.assertTrue(report.has_errors)
            self.assertEqual([(item.identifier, item.code) for item in report.failures],
                             [("set/absent.usda", "io.not_found")])
            self.assertEqual(stage.pending_assets(), [])
            self.assertEqual(stage.read_scalar("/Model.material").value, Scalar(ScalarKind.TOKEN, "oak"))
            self.assertEqual(stage.local_layers(), ["set/root.usda", "set/edits.usda"])
            with stage.local_layer("set/edits.usda") as layer, stage.root_layer() as root_layer:
                stage.apply_defaults(layer, DefaultEdit("/Model.weight", Scalar(ScalarKind.REAL, 8.0)))
                self.assertEqual(stage.read_scalar("/Model.weight").value.value, 8.0)
                self.assertIn(b"weight = 8", stage.export_layer(layer))
                self.assertNotIn(b"weight", stage.export_layer(root_layer))
            with self.assertRaises(LayerstackError) as missing:
                stage.read_scalar("/Missing.material")
            self.assertEqual(missing.exception.code, "attribute.not_found")

    def test_load_report_preserves_mixed_batch_and_later_rounds(self):
        root = b'''#usda 1.0
def "Good" (references = @./good.usda@</Part>) {}
def "Bad" (references = @./bad.usda@</Part>) {}
def "Missing" (references = @./missing.usda@</Part>) {}
def "Later" (references = @./later.usda@</Part>) {}
'''
        good = b'#usda 1.0\ndef "Part" {\n custom int answer = 42\n}\n'
        bad = b'#usda 1.0\ndef "Part" {\n float[] size = [1,\n}\n'
        with Stage.open_bytes("set/root.usda", root) as stage:
            stage.supply_asset("set/good.usda", good)
            stage.supply_asset("set/bad.usda", bad)
            stage.supply_asset("set/missing.usda", None)
            report = stage.load_supplied()
            self.assertTrue(report.has_errors)
            self.assertEqual(len(report.loaded), 1)
            failures = {item.identifier: item for item in report.failures}
            self.assertEqual(set(failures), {"set/bad.usda", "set/missing.usda"})
            self.assertEqual(failures["set/bad.usda"].code, "io.rejected")
            self.assertEqual(failures["set/bad.usda"].asset_path, "./bad.usda")
            self.assertEqual(failures["set/missing.usda"].code, "io.not_found")
            self.assertEqual(failures["set/missing.usda"].asset_path, "./missing.usda")
            self.assertIsNotNone(failures["set/bad.usda"].anchor)
            self.assertEqual(failures["set/bad.usda"].anchor, failures["set/missing.usda"].anchor)
            self.assertTrue(all(item.message for item in report.failures))
            reads = {item.identifier: item for item in report.reads}
            self.assertEqual(set(reads), {"set/good.usda", "set/bad.usda"})
            self.assertEqual((reads["set/good.usda"].bytes, reads["set/good.usda"].prims), (len(good), 1))
            self.assertEqual(reads["set/good.usda"].layer, report.loaded[0])
            self.assertEqual((reads["set/bad.usda"].bytes, reads["set/bad.usda"].prims), (len(bad), 0))
            self.assertNotIn(reads["set/bad.usda"].layer, report.loaded)
            self.assertTrue(all((item.start_ms, item.end_ms, item.own_ms) == (None, None, None)
                                for item in report.reads))
            self.assertEqual(sum(item.layers for item in report.compositions), 1)
            self.assertTrue(all((item.start_ms, item.end_ms) == (None, None) for item in report.compositions))
            self.assertTrue(report.diagnostics)
            self.assertTrue(all(item.identifier == "set/bad.usda" and item.member == "set/bad.usda"
                                and item.is_error and "USDA parse error at bytes" in item.message
                                for item in report.diagnostics))
            self.assertEqual(stage.read_scalar("/Good.answer").value.value, 42)
            with self.assertRaises(LayerstackError):
                stage.read_scalar("/Bad.size")
            self.assertEqual([item.identifier for item in stage.pending_assets()], ["set/later.usda"])
            waiting = stage.load_supplied()
            self.assertEqual((waiting.loaded, waiting.failures, waiting.reads, waiting.diagnostics), ((), (), (), ()))
            self.assertFalse(waiting.has_errors)
            stage.supply_asset("set/later.usda", good)
            later = stage.load_supplied()
            self.assertEqual(len(later.loaded), 1)
            self.assertEqual(later.failures, ())
            self.assertFalse(later.has_errors)
            self.assertEqual(stage.read_scalar("/Later.answer").value.value, 42)
            self.assertEqual(stage.pending_assets(), [])
            empty = stage.load_supplied()
            self.assertEqual((empty.loaded, empty.failures, empty.reads, empty.compositions, empty.diagnostics),
                             ((), (), (), (), ()))
        # Both native reports were freed by the wrapper; copied evidence survives closure.
        self.assertEqual(failures["set/bad.usda"].identifier, "set/bad.usda")
        self.assertEqual(reads["set/good.usda"].bytes, len(good))
        self.assertTrue(report.diagnostics[0].message)
        self.assertNotEqual(report.loaded, later.loaded)
        with self.assertRaisesRegex(RuntimeError, "closed"):
            stage.load_supplied()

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
            with self.assertRaises(ValueError):
                original.with_components(array("d", values))
            with self.assertRaises(LayerstackError):
                original.with_components(values[:-1])
            with original.with_components(array("f")) as empty:
                self.assertEqual(empty.layout.element_count, 0)
                self.assertEqual(empty.layout.type_name, "point3f[]")
            with original.with_components(values) as points:
                self.assertEqual(points.layout, original.layout)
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
            self.assertEqual(stage.local_layers(), ["set/root.usda", "set/edits.usda"])
            with stage.local_layer("set/edits.usda") as layer:
                with stage.edit(layer) as edit:
                    edit.set_up_axis("Z")
                    with self.assertRaises(LayerstackError):
                        edit.commit()
                with stage.edit(layer) as edit:
                    edit.prim("/Plate").translate(1, 2, 3, time=14)
                    with edit.commit():
                        self.assertNotIn(b"upAxis", stage.export_layer(layer))
                with NumericValue.create("point3f[]", NumericKind.F32, array("f", [0, 0, 7])) as points:
                    stage.apply_values(layer, ValueEdit("/Plate.points", points, time=14))
                with stage.read_numeric("/Plate.points", time=14) as read:
                    self.assertEqual(read.copy(), array("f", [0, 0, 7]))
                raw = stage.export_layer(layer)
        with Stage.open_bytes("edits.usda", raw) as reopened:
            with reopened.read_numeric("/Plate.xformOp:translate", time=2) as read:
                self.assertEqual(list(read.copy()), [1, 2, 3])
            self.assertRegex(raw, rb"(?m)^\s*2:\s*\(1, 2, 3\)")
            with reopened.read_numeric("/Plate.points", time=2) as read:
                self.assertEqual(read.copy(), array("f", [0, 0, 7]))
        self.assertRegex(raw, rb"(?m)^\s*2:\s*\[")

if __name__ == "__main__":
    unittest.main()

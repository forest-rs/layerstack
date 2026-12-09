# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Regenerate BBoxCache evidence for native instances and point instances.

Native instances: `UsdGeomBBoxCache` resolves a prototype's children once
per inheritable instance purpose and places them with each instance's
transform, so the scene covers what that sharing must keep: model flags
of instance proxies, rotated nested hierarchies, transform resets inside
the prototype, purposes authored on and above instances, invisible and
excluded prototype children, extents hints on models inside prototypes,
nested instances, animated prototypes and instance proxies queried
directly.

Point instances: `ComputePointInstance*Bounds` with masked ids, prototypes
that are native instances, invisible and transformed prototypes, guide
purposes and invalid prototype indices. Relative bounds are recorded both
as OpenUSD 26.11 computes them (`relative_cpp`, which multiplies the
ancestor's inverse on the wrong side) and as the instance's world bound
expressed in the ancestor's frame (`relative`), which layerstack returns.
"""
import json
import math
import subprocess
import sys
from pathlib import Path
from pxr import Gf, Sdf, Tf, Usd, UsdGeom, Vt

DEST = Path(__file__).resolve().parents[1] / "fixtures" / "instance_bounds"
stage = Usd.Stage.CreateInMemory()


def xform(path, angle=0, shift=(0, 0, 0), kind=None, reset=False, scale=None):
    obj = UsdGeom.Xform.Define(stage, path)
    obj.AddTranslateOp().Set(Gf.Vec3d(*shift))
    obj.AddRotateZOp().Set(angle)
    if scale:
        obj.AddScaleOp().Set(Gf.Vec3f(*scale))
    if reset:
        obj.SetResetXformStack(True)
    if kind:
        Usd.ModelAPI(obj).SetKind(kind)
    return obj


def mesh(path, lo=(-1, -1, -1), hi=(1, 1, 1), purpose=None, invisible=False):
    obj = UsdGeom.Mesh.Define(stage, path)
    obj.CreateExtentAttr([lo, hi])
    if purpose:
        obj.CreatePurposeAttr(purpose)
    if invisible:
        obj.CreateVisibilityAttr("invisible")
    return obj


def instance(path, source, angle=0, shift=(0, 0, 0), scale=None):
    obj = xform(path, angle, shift, scale=scale)
    obj.GetPrim().GetReferences().AddInternalReference(source)
    obj.GetPrim().SetInstanceable(True)
    return obj


# Defined first, so that /Asset/Nested never refers to a missing prim.
xform("/Small")
mesh("/Small/Cube", (-0.25, -0.25, -0.25), (0.25, 0.25, 0.25))
xform("/Small/Tilt", 45)
mesh("/Small/Tilt/Cube", (0, 0, 0), (0.5, 0.5, 0.5))

# The asset most instances share.
xform("/Asset", kind="component")
mesh("/Asset/Body")
xform("/Asset/Arm", 30, (2, 0, 0))
mesh("/Asset/Arm/Hand", (0, 0, 0), (2, 1, 1))
xform("/Asset/Arm/Nub", 20, (1, 0, 0))
mesh("/Asset/Arm/Nub/Tip", (-0.5, -0.5, -0.5), (0.5, 0.5, 0.5))
xform("/Asset/Reset", 10, (0, 5, 0), reset=True)
mesh("/Asset/Reset/Leaf")
xform("/Asset/Deep", 0, (0, -3, 0))
xform("/Asset/Deep/Reset", 25, (1, 1, 0), reset=True)
mesh("/Asset/Deep/Reset/Leaf")
mesh("/Asset/Hidden", (-50, -50, -50), (50, 50, 50), invisible=True)
xform("/Asset/HiddenGroup").CreateVisibilityAttr("invisible")
mesh("/Asset/HiddenGroup/Leaf", (-60, -60, -60), (60, 60, 60))
mesh("/Asset/Guide", (-3, -3, -3), (3, 3, 3), purpose="guide")
mesh("/Asset/Render", (4, 4, 4), (6, 6, 6), purpose="render")
xform("/Asset/Plain", 0, (0, 0, 3))
mesh("/Asset/Plain/Leaf", (-1, -1, -1), (1, 1, 2))
xform("/Asset/Sub", 15, (-2, 0, 0), kind="subcomponent")
xform("/Asset/Sub/Turn", 40)
mesh("/Asset/Sub/Turn/Leaf", (0, 0, 0), (1, 2, 1))
stage.DefinePrim("/Asset/Look", "Material")
mesh("/Asset/Look/Leaf", (-70, -70, -70), (70, 70, 70))
mesh("/Asset/Abstract", (-80, -80, -80), (80, 80, 80)).GetPrim().SetSpecifier(Sdf.SpecifierClass)
stage.OverridePrim("/Asset/Undefined")
mesh("/Asset/Undefined/Leaf", (-90, -90, -90), (90, 90, 90))
stage.GetPrimAtPath("/Asset/Undefined").SetSpecifier(Sdf.SpecifierOver)
instance("/Asset/Nested", "/Small", 60, (0, 0, -4))
animated = mesh("/Asset/Animated", (7, 0, 0), (8, 1, 1))
animated.GetExtentAttr().Set([(7, 0, 0), (8, 1, 1)], 0.0)
animated.GetExtentAttr().Set([(7, 0, 0), (12, 1, 1)], 2.0)

# A model inside the prototype: the prototype is a group, so `Part` is a
# model whose extents hint a hinted cache uses, wherever its instance is.
xform("/HintAsset", kind="assembly")
part = xform("/HintAsset/Part", 0, (1, 0, 0), kind="component")
part.GetPrim().CreateAttribute("extentsHint", Sdf.ValueTypeNames.Float3Array).Set(
    [(-7, -7, -7), (7, 7, 7), (-8, -8, -8), (8, 8, 8)])
mesh("/HintAsset/Part/In", (0, 0, 0), (1, 1, 1))

# An instance whose root is boundable: its own extent is its bound.
mesh("/MeshAsset", (-2, -2, -2), (2, 2, 2))
mesh("/MeshAsset/Child", (-100, -100, -100), (100, 100, 100))

xform("/Outer")
instance("/Outer/Inner1", "/Small", 30)
instance("/Outer/Inner2", "/Asset", 0, (10, 0, 0))

xform("/World", 10, (3, 4, 5), kind="group")
instance("/World/I0", "/Asset", 45, (5, 0, 0))
instance("/World/I1", "/Asset", 0, (-5, 0, 0), scale=(1, 2, 1))
instance("/World/I2", "/Asset")
UsdGeom.Imageable(xform("/World/RenderGroup", 0, (0, 10, 0))).CreatePurposeAttr("render")
instance("/World/RenderGroup/I", "/Asset")
UsdGeom.Imageable(instance("/World/ProxyI", "/Asset", 90)).CreatePurposeAttr("proxy")
UsdGeom.Imageable(instance("/World/GuideI", "/Asset", 0, (0, 0, 9))).CreatePurposeAttr("guide")
UsdGeom.Imageable(instance("/World/Invisible", "/Asset", 0, (100, 0, 0))).CreateVisibilityAttr("invisible")
xform("/World/Model", 25, (0, -10, 0), kind="component")
instance("/World/Model/I", "/Asset", 35)
xform("/World/Hints", kind="group")
instance("/World/Hints/H1", "/HintAsset", 0, (20, 0, 0))
instance("/World/Hints/H2", "/HintAsset")
instance("/World/MeshI", "/MeshAsset", 0, (0, 30, 0))
instance("/World/Outer1", "/Outer")
instance("/World/Outer2", "/Outer", 90, (0, 0, -20))
moving = instance("/World/Anim", "/Asset")
moving.GetPrim().GetAttribute("xformOp:translate").Set(Gf.Vec3d(0, 0, 0), 0.0)
moving.GetPrim().GetAttribute("xformOp:translate").Set(Gf.Vec3d(0, 10, 0), 2.0)
xform("/Loose")
instance("/Loose/H", "/HintAsset")

# Point instancers.
pi = UsdGeom.PointInstancer.Define(stage, "/World/PI")
pi.AddTranslateOp().Set(Gf.Vec3d(0, 0, 20))
pi.AddRotateZOp().Set(15.0)
xform("/World/PI/Protos")
mesh("/World/PI/Protos/Box").AddTranslateOp().Set(Gf.Vec3d(0.5, 0, 0))
instance("/World/PI/Protos/Inst", "/Small", 30)
xform("/World/PI/Protos/Group", 20)
mesh("/World/PI/Protos/Group/Leaf", (0, 0, 0), (2, 1, 1))
mesh("/World/PI/Protos/Group/Guide", (-9, -9, -9), (9, 9, 9), purpose="guide")
mesh("/World/PI/Protos/Hidden", (-3, -3, -3), (3, 3, 3), invisible=True)
pi.CreatePrototypesRel().SetTargets(
    ["/World/PI/Protos/Box", "/World/PI/Protos/Inst", "/World/PI/Protos/Group", "/World/PI/Protos/Hidden"])
pi.CreatePositionsAttr([(0, 0, 0), (10, 0, 0), (0, 10, 0), (0, 0, 10), (-10, 0, 0), (5, 5, 5)])
pi.CreateProtoIndicesAttr([0, 1, 2, 3, 1, 0])
pi.CreateOrientationsAttr([Gf.Quath(1, 0, 0, 0), Gf.Quath(0.7071068, 0, 0, 0.7071068),
                           Gf.Quath(1, 0, 0, 0), Gf.Quath(0.9238795, 0.3826834, 0, 0),
                           Gf.Quath(1, 0, 0, 0), Gf.Quath(0.7071068, 0, 0.7071068, 0)])
pi.CreateScalesAttr([(1, 1, 1), (2, 2, 2), (1, 3, 1), (1, 1, 1), (0.5, 0.5, 0.5), (1, 1, 1)])
pi.CreateIdsAttr([10, 11, 12, 13, 14, 15])
pi.CreateInvisibleIdsAttr([12])
pi.DeactivateId(13)
moving_pi = pi.GetPositionsAttr()
moving_pi.Set([(0, 0, 0), (10, 0, 0), (0, 10, 0), (0, 0, 10), (-10, 0, 0), (5, 5, 5)], 0.0)
moving_pi.Set([(0, 0, 0), (20, 0, 0), (0, 10, 0), (0, 0, 10), (-10, 0, 0), (5, 5, 5)], 2.0)
bad = UsdGeom.PointInstancer.Define(stage, "/World/BadPI")
bad.CreatePrototypesRel().SetTargets(["/World/PI/Protos/Box"])
bad.CreatePositionsAttr([(0, 0, 0), (1, 0, 0)])
bad.CreateProtoIndicesAttr([0, 5])
# An authored extent keeps its own bound defined; its instances' are not.
bad.CreateExtentAttr([(0, 0, 0), (1, 1, 1)])

DEST.mkdir(parents=True, exist_ok=True)
scene_text = stage.GetRootLayer().ExportToString().rstrip() + "\n"
if "--check" in sys.argv:
    assert (DEST / "scene.usda").read_text() == scene_text, "instance bounds scene differs"
else:
    (DEST / "scene.usda").write_text(scene_text)


def box_record(box):
    extent = box.GetRange()
    return {"min": list(extent.GetMin()), "max": list(extent.GetMax()),
            "matrix": [list(row) for row in box.GetMatrix()]}


def time_code(time):
    return Usd.TimeCode.Default() if time is None else Usd.TimeCode(time)


# Instance proxies queried directly, beside every prim TraverseAll visits.
PROXIES = ["/World/I0/Arm", "/World/I0/Plain", "/World/RenderGroup/I/Plain",
           "/World/RenderGroup/I/Nested", "/World/ProxyI/Sub", "/Loose/H/Part",
           "/World/Hints/H1/Part", "/World/Outer2/Inner2", "/World/Outer2/Inner2/Plain",
           "/World/Model/I/Reset"]
records = []
for hints in (False, True):
    for ignore in (False, True):
        for purposes in (["default"], ["render"], ["proxy"], ["guide"],
                         ["default", "render", "proxy", "guide"]):
            cache = UsdGeom.BBoxCache(Usd.TimeCode.Default(), purposes, hints, ignore)
            prims = [stage.GetPseudoRoot()] + list(stage.TraverseAll())
            prims += [stage.GetPrimAtPath(path) for path in PROXIES]
            for prim in prims:
                bounds = {}
                for name, method in (("world", cache.ComputeWorldBound),
                                     ("local", cache.ComputeLocalBound),
                                     ("untransformed", cache.ComputeUntransformedBound)):
                    bounds[name] = box_record(method(prim))
                records.append({"path": str(prim.GetPath()), "hints": hints, "ignore": ignore,
                                "purposes": purposes, "bounds": bounds})
for time in (0.0, 1.0, 2.0, None):
    cache = UsdGeom.BBoxCache(time_code(time), ["default"])
    # OpenUSD 26.11 `_Resolve` computes a cold non-component query's
    # component inverse with a cache swapped out at time zero; resolve
    # through /World first, as bounds_oracle.py does.
    cache.ComputeWorldBound(stage.GetPrimAtPath("/World"))
    for path in ("/World", "/World/I0", "/World/Anim", "/World/Outer2", "/World/I0/Animated"):
        prim = stage.GetPrimAtPath(path)
        bounds = {}
        for name, method in (("world", cache.ComputeWorldBound),
                             ("local", cache.ComputeLocalBound),
                             ("untransformed", cache.ComputeUntransformedBound)):
            bounds[name] = box_record(method(prim))
        records.append({"path": path, "time": time, "hints": False, "ignore": False,
                        "purposes": ["default"], "bounds": bounds})

instancer_records = []
xforms = {}
for instancer, indices, purposes, time in (
        ("/World/PI", [0, 1, 2, 3, 4, 5], ["default"], None),
        ("/World/PI", [0, 1, 2, 3, 4, 5], ["default", "guide"], None),
        ("/World/PI", [3, 1, 1], ["default"], 0.0),
        ("/World/PI", [1, 5], ["default"], 1.0),
        ("/World/PI", [1], ["default"], 2.0),
        ("/World/PI", [], ["default"], None),
        ("/World/BadPI", [0], ["default"], None)):
    cache = UsdGeom.BBoxCache(time_code(time), purposes)
    xform_cache = UsdGeom.XformCache(time_code(time))
    prim = UsdGeom.PointInstancer(stage.GetPrimAtPath(instancer))
    record = {"instancer": instancer, "indices": indices, "purposes": purposes, "time": time}
    world = cache.ComputePointInstanceWorldBounds(prim, indices)
    if world is None:
        record["bounds"] = None
        instancer_records.append(record)
        continue
    bounds = {"world": [box_record(box) for box in world]}
    bounds["local"] = [box_record(box) for box in cache.ComputePointInstanceLocalBounds(prim, indices)]
    bounds["untransformed"] = [
        box_record(box) for box in cache.ComputePointInstanceUntransformedBounds(prim, indices)]
    for ancestor in ("/World", "/"):
        target = stage.GetPrimAtPath(ancestor)
        bounds["relative_cpp:" + ancestor] = [
            box_record(box) for box in cache.ComputePointInstanceRelativeBounds(prim, indices, target)]
        inverse = xform_cache.GetLocalToWorldTransform(target).GetInverse()
        relative = []
        for box in world:
            box = Gf.BBox3d(box)
            box.Transform(inverse)
            relative.append(box_record(box))
        bounds["relative:" + ancestor] = relative
    # The singular form is the plural form of one index.
    for index, box in zip(indices, world):
        assert cache.ComputePointInstanceWorldBound(prim, index) == box
    record["bounds"] = bounds
    instancer_records.append(record)

# Small stages for what the main scene cannot hold, each saved beside it as
# `<name>.usda`. `cycle`: a point instancer inside a prototype that places
# its own instance, which OpenUSD 26.11 recurses on until it crashes.
# `prototype_instancer`: a point instancer inside a prototype whose
# instances differ in purpose; OpenUSD computes its extent in the
# prototype, with no instance's purpose, and files it under the purpose the
# instance gives it.
CASES = {
    "cycle": """#usda 1.0
def Xform "Asset" {
    def PointInstancer "PI" {
        rel prototypes = </Asset>
        int[] protoIndices = [0]
        point3f[] positions = [(0, 0, 0)]
    }
    def Cube "Cube" {
    }
}
def Xform "A" (
    instanceable = true
    references = </Asset>
) {
}
""",
    "prototype_instancer": """#usda 1.0
def Xform "Asset" {
    def PointInstancer "PI" {
        rel prototypes = </Asset/PI/Cube>
        int[] protoIndices = [0]
        point3f[] positions = [(10, 0, 0)]
        def Cube "Cube" {
        }
    }
}
def Xform "A" (
    instanceable = true
    references = </Asset>
) {
}
def Xform "B" (
    instanceable = true
    references = </Asset>
) {
    uniform token purpose = "guide"
}
""",
}
CASE_QUERIES = {
    "cycle": ["/A"],
    "prototype_instancer": ["/A", "/B", "/A/PI", "/B/PI"],
}
CASE_CHILD = r"""
import json, sys
from pxr import Usd, UsdGeom
stage = Usd.Stage.Open(sys.argv[1])
records = []
for hints in (False, True):
    for purposes in (["default"], ["guide"]):
        cache = UsdGeom.BBoxCache(Usd.TimeCode.Default(), purposes, hints)
        for path in json.loads(sys.argv[2]):
            box = cache.ComputeUntransformedBound(stage.GetPrimAtPath(path))
            extent = box.GetRange()
            records.append({"path": path, "hints": hints, "ignore": False, "purposes": purposes,
                            "bounds": {"untransformed": {
                                "min": list(extent.GetMin()), "max": list(extent.GetMax()),
                                "matrix": [list(row) for row in box.GetMatrix()]}}})
print(json.dumps(records))
"""
cases = {}
for name, text in CASES.items():
    case_layer = Sdf.Layer.CreateAnonymous(".usda")
    case_layer.ImportFromString(text)
    case_text = case_layer.ExportToString().rstrip() + "\n"
    case_path = DEST / (name + ".usda")
    if "--check" in sys.argv:
        assert case_path.read_text() == case_text, name + " differs"
    else:
        case_path.write_text(case_text)
    # A crash is a result: run each case in its own process.
    run = subprocess.run([sys.executable, "-I", "-c", CASE_CHILD, str(case_path),
                          json.dumps(CASE_QUERIES[name])],
                         capture_output=True, text=True, timeout=600)
    if run.returncode == 0:
        cases[name] = {"crashed": False, "records": json.loads(run.stdout)}
    else:
        assert run.returncode < 0, run.stderr
        cases[name] = {"crashed": True, "records": []}

# Per-instance bounds read only what places the requested instances: ids
# of another length than the instances, and a prototype target that is a
# property or names no prim, matter only to the instances that use it.
INSTANCE_CASE = """#usda 1.0
def PointInstancer "Ids" {
    rel prototypes = </Ids/P>
    int[] protoIndices = [0]
    point3f[] positions = [(3, 0, 0)]
    int64[] ids = [7, 8]
    def Cube "P" {
    }
}
def PointInstancer "Extra" {
    rel prototypes = [</Extra/P>, </Extra/P.size>]
    int[] protoIndices = [0, 1]
    point3f[] positions = [(3, 0, 0), (5, 0, 0)]
    def Cube "P" {
    }
}
def PointInstancer "Missing" {
    rel prototypes = [</Missing/P>, </Missing/Gone>]
    int[] protoIndices = [0, 1]
    point3f[] positions = [(3, 0, 0), (5, 0, 0)]
    def Cube "P" {
    }
}
"""
instance_layer = Sdf.Layer.CreateAnonymous(".usda")
instance_layer.ImportFromString(INSTANCE_CASE)
instance_text = instance_layer.ExportToString().rstrip() + "\n"
if "--check" in sys.argv:
    assert (DEST / "instance_validation.usda").read_text() == instance_text
else:
    (DEST / "instance_validation.usda").write_text(instance_text)
instance_stage = Usd.Stage.Open(instance_layer)
instance_cache = UsdGeom.BBoxCache(Usd.TimeCode.Default(), ["default"])
instance_cases = []
for instancer, indices in (("/Ids", [0]), ("/Extra", [0]), ("/Extra", [1]), ("/Missing", [0]),
                           ("/Missing", [1])):
    prim = UsdGeom.PointInstancer(instance_stage.GetPrimAtPath(instancer))
    try:
        world = [box_record(box)
                 for box in instance_cache.ComputePointInstanceWorldBounds(prim, indices)]
    except Tf.ErrorException:
        # An invalid prototype prim is a coding error, which Python raises.
        world = None
    instance_cases.append({"instancer": instancer, "indices": indices, "world": world})

# An instance proxy has its prototype prim's model flags: the prototype is
# a model and a group wherever its instances are, so models inside it are
# models (and use their extents hints) even under a prim that is not.
models = []
for prim in Usd.PrimRange(stage.GetPseudoRoot(),
                          Usd.TraverseInstanceProxies(Usd.PrimAllPrimsPredicate)):
    models.append({"path": str(prim.GetPath()), "model": prim.IsModel(), "group": prim.IsGroup()})

# One record per line keeps oracle diffs local without redundant indentation.
header = json.dumps({"openusd_version": ".".join(map(str, Usd.GetVersion()[1:]))})[:-1]
output = (header + ',"models":[\n'
          + ',\n'.join(json.dumps(record, separators=(",", ":")) for record in models)
          + '\n],"records":[\n'
          + ',\n'.join(json.dumps(record, separators=(",", ":")) for record in records)
          + '\n],"instancers":[\n'
          + ',\n'.join(json.dumps(record, separators=(",", ":")) for record in instancer_records)
          + '\n],"instance_cases":[\n'
          + ',\n'.join(json.dumps(record, separators=(",", ":")) for record in instance_cases)
          + '\n],"cases":{\n'
          + ',\n'.join(json.dumps(name) + ":" + json.dumps(case, separators=(",", ":"))
                       for name, case in cases.items())
          + '\n}}\n')


def compare(expected, actual, path=""):
    if isinstance(expected, dict):
        assert expected.keys() == actual.keys(), path
        for key in expected:
            compare(expected[key], actual[key], path + "/" + key)
    elif isinstance(expected, list):
        assert len(expected) == len(actual), path
        for index, (left, right) in enumerate(zip(expected, actual)):
            compare(left, right, path + "/" + str(index))
    elif isinstance(expected, float):
        assert math.isclose(expected, actual, rel_tol=1e-12, abs_tol=1e-12), (path, expected, actual)
    else:
        assert expected == actual, (path, expected, actual)


if "--check" in sys.argv:
    compare(json.loads((DEST / "oracle.json").read_text()), json.loads(output))
else:
    (DEST / "oracle.json").write_text(output)

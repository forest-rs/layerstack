# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Records OpenUSD's relationship target reads and their results.

Usage: forwarded_targets_oracle.py [--check]

Needs OpenUSD through Python `pxr`, for example `pip install usd-core==26.11`.

Opens `fixtures/forwarded_targets/root.usda` and records, for each
relationship named in `RELATIONSHIPS`, `GetTargets` and
`GetForwardedTargets` with the warnings each read raises (OpenUSD warns
once for each target path error it meets), and `HasAuthoredTargets`.
Python drops the `bool` both reads return, so the script reads
`GetForwardedTargets`'s through `UsdSkelBindingAPI::GetSkeleton`, which
returns it for a `skel:skeleton` relationship whose one target is the
relationship read: on a session layer, `/Probe/Parent` binds
`/Probe/Skel`, and each child forwards to one relationship; the child
inherits the parent's skeleton exactly when the read returns `false`.
`GetTargets` returns `true` exactly when it raises no warning and the
relationship has target opinions (`PcpComposeTargetPaths`).

The scene forwards through target path errors met across a reference, a
payload, an inherit and a variant inside the referenced asset, around a
cycle, into relationships with and without opinions, through an explicit
list that replaces the erroneous one, a prepend and a delete that do not,
a relocation, a weaker attribute spec of the relationship (from another
layer of the stack, across a reference, with connections the reference
cannot map, and from a layer two referenced layer stacks share, one of
which reads it after an explicit list), instance proxies, and a class's
targets to its own instances. `shared.usda` reads the proxies of
instances that share their prototype, and `/Bogus.prototypes`, which a
schema defines as a relationship, is authored as an attribute.

It also opens `fixtures/forwarded_targets/callers.usda`, whose `/World/Use`
references `kit.usda`'s `/Kit`, where every relationship also targets a
path outside the reference, and records what each schema read that
forwards or reads targets makes of it: coordinate-system bindings (under
each value of `USD_SHADE_COORD_SYS_IS_MULTI_APPLY`, which OpenUSD reads
once per process, so the script runs itself once per value), the bound
material, the inherited skeleton, volume field paths, string primvars read
from targets, point instancer transforms and extents, level-of-detail
query extents and light lists; and the forwarded targets render settings
read (the render spec is not in the Python bindings, and ignores the
read's result).

`tests/conformance/forwarded_targets.rs` compares everything.
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys

from pxr import Sdf, Tf, Usd, UsdGeom, UsdLod, UsdLux, UsdShade, UsdSkel, UsdVol

ROOT = pathlib.Path(__file__).resolve().parents[1] / "fixtures" / "forwarded_targets"
RELATIONSHIPS = [
    "/Use.hop", "/Use.clean", "/Use.fwdHop", "/Use.fwdOut", "/Use.cycleA", "/Use.toEmpty",
    "/Use.empty", "/Use.toNone", "/Use.none", "/Use.toNoneAndPrim", "/Use.toAttr",
    "/Use.missingPrim", "/Use.delOut", "/Use.inherited", "/Use.vr",
    "/Pay.hop", "/Explicit.hop", "/Prepend.hop", "/Deleted.hop", "/Reloc.clean", "/Reloc.hop",
    "/Clash.attr",
    "/Root.mixed", "/Root.mixedPrepend", "/Root.toPre", "/Root.intoUse", "/Root.intoUseClean",
    "/Root.intoInst", "/Root.intoInstGood", "/Root.cycleOrder",
    "/Inst/Child.bad", "/Inst2/Child.bad", "/NotInst/Child.bad", "/Inst/Child.good",
    "/_C.t", "/I1.t", "/I2.t", "/Use.allOut", "/Twice.r", "/Conn.conn",
]
# Read on `shared.usda`, whose instances share their prototype.
SHARED_RELATIONSHIPS = ["/S1/Child.bad", "/S2/Child.bad", "/S1/Child.good", "/S2/Child.good"]


def paths(values):
    return [str(v) for v in values]


def read(relationship, method):
    """`method`'s targets and the warnings it raised."""
    with Tf.DiagnosticTrap() as trap:
        targets = paths(method(relationship)())
        warnings = len(trap.GetWarnings())
        trap.Clear()
    return targets, warnings


def forwarded_results(name, relationships):
    """Each relationship's `GetForwardedTargets` result, through
    `UsdSkelBindingAPI::GetSkeleton` (see the module docs)."""
    stage = Usd.Stage.Open(Sdf.Layer.FindOrOpen(str(ROOT / name)), Sdf.Layer.CreateAnonymous())
    stage.SetEditTarget(stage.GetSessionLayer())
    UsdSkel.Root.Define(stage, "/Probe")
    UsdSkel.Skeleton.Define(stage, "/Probe/Skel")
    parent = stage.DefinePrim("/Probe/Parent")
    UsdSkel.BindingAPI.Apply(parent).CreateSkeletonRel().SetTargets(["/Probe/Skel"])
    for i, path in enumerate(relationships):
        child = stage.DefinePrim(f"/Probe/Parent/C{i}")
        UsdSkel.BindingAPI.Apply(child).CreateSkeletonRel().SetTargets([path])
    results = {}
    with Tf.DiagnosticTrap() as trap:
        for i, path in enumerate(relationships):
            child = stage.GetPrimAtPath(f"/Probe/Parent/C{i}")
            skeleton = UsdSkel.BindingAPI(child).GetInheritedSkeleton()
            results[path] = not (skeleton and skeleton.GetPath() == Sdf.Path("/Probe/Skel"))
        trap.Clear()
    return results


def relationship_reads(name, names):
    """The two reads of each relationship of `names` on the stage `name`."""
    stage = Usd.Stage.Open(str(ROOT / name))
    ok = forwarded_results(name, names)
    relationships = {}
    for path in names:
        p = Sdf.Path(path)
        relationship = stage.GetPrimAtPath(p.GetPrimPath()).GetRelationship(p.name)
        assert relationship, path
        targets, target_warnings = read(relationship, lambda r: r.GetTargets)
        forwarded, forwarded_warnings = read(relationship, lambda r: r.GetForwardedTargets)
        relationships[path] = {
            "targets": targets,
            "target_errors": target_warnings,
            "targets_ok": target_warnings == 0 and relationship.HasAuthoredTargets(),
            "forwarded": forwarded,
            "forwarded_errors": forwarded_warnings,
            "forwarded_ok": ok[path],
        }
    return relationships


def attribute_defined():
    """`GetTargets` of `/Bogus.prototypes`, which the `PointInstancer`
    schema defines as a relationship and `root.usda` authors as an
    attribute: `PcpComposeTargetPaths` raises a runtime error and composes
    nothing, so the read returns `false` with no target (Python raises)."""
    stage = Usd.Stage.Open(str(ROOT / "root.usda"))
    relationship = stage.GetPrimAtPath("/Bogus").GetRelationship("prototypes")
    targets = []
    try:
        targets = paths(relationship.GetTargets())
        raised = False
    except Tf.ErrorException:
        raised = True
    return {"exists": bool(relationship), "targets": targets, "raised": raised}


MODES = ["True", "Warn", "False"]


def binding(b):
    name, relationship, target = b
    if not relationship:
        return None
    return {"name": str(name), "relationship": str(relationship), "target": str(target)}


def coord_sys_mode():
    """`/World/Use`'s coordinate-system reads under the setting this
    process was started with."""
    stage = Usd.Stage.Open(str(ROOT / "callers.usda"))
    use = stage.GetPrimAtPath("/World/Use")
    deprecated = UsdShade.CoordSysAPI(use, "")
    with Tf.DiagnosticTrap() as trap:
        result = {
            "local": [binding(b) for b in UsdShade.CoordSysAPI.GetLocalBindingsForPrim(use)],
            "inherited": [binding(b) for b in
                          UsdShade.CoordSysAPI.FindBindingsWithInheritanceForPrim(use)],
            "find_a": binding(UsdShade.CoordSysAPI(use, "a").FindBindingWithInheritance()),
            "deprecated_local": [binding(b) for b in deprecated.GetLocalBindings()],
            "deprecated_inherited": [binding(b) for b in deprecated.FindBindingsWithInheritance()],
        }
        trap.Clear()
    return result


def callers():
    """What each schema read makes of `/World/Use` in `callers.usda`."""
    stage = Usd.Stage.Open(str(ROOT / "callers.usda"))
    prim = lambda path: stage.GetPrimAtPath("/World/Use" + path)
    default = Usd.TimeCode.Default()
    result = {}
    with Tf.DiagnosticTrap() as trap:
        material, _ = UsdShade.MaterialBindingAPI(prim("")).ComputeBoundMaterial()
        result["material"] = str(material.GetPath()) if material else None
        skeleton = UsdSkel.BindingAPI(prim("")).GetInheritedSkeleton()
        result["skeleton"] = str(skeleton.GetPath()) if skeleton else None
        result["fields"] = {str(k): str(v) for k, v in
                            UsdVol.Volume(prim("/Vol")).GetFieldPaths().items()}
        primvars = UsdGeom.PrimvarsAPI(prim("/Mesh"))
        result["primvars"] = {name: primvars.GetPrimvar(name).Get() for name in ["bad", "good"]}
        instancers = {}
        for name in ["Instancer", "CleanInstancer"]:
            instancer = UsdGeom.PointInstancer(prim("/" + name))
            transforms = instancer.ComputeInstanceTransformsAtTime(default, default)
            extent = instancer.ComputeExtentAtTime(default, default)
            instancers[name] = {
                "transforms": [[list(row) for row in m] for m in transforms],
                "extent": [list(v) for v in extent] if extent else None,
            }
        result["instancers"] = instancers
        lods = {}
        for name in ["Lod", "CleanLod"]:
            query = UsdLod.DistanceHeuristic(prim("/" + name)).CreateDistanceHeuristicQuery(default)
            extent = query.extent
            lods[name] = None if extent.IsEmpty() else [list(extent.min), list(extent.max)]
        result["lods"] = lods
        result["lights"] = paths(UsdLux.LightListAPI(prim("/Lights")).ComputeLightList(
            UsdLux.LightListAPI.ComputeModeConsultModelHierarchyCache))
        settings, product = prim("/Settings"), prim("/Product")
        result["render"] = {
            "camera": paths(settings.GetRelationship("camera").GetForwardedTargets()),
            "products": paths(settings.GetRelationship("products").GetForwardedTargets()),
            "ordered_vars": paths(product.GetRelationship("orderedVars").GetForwardedTargets()),
        }
        trap.Clear()
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--mode", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.mode:
        json.dump(coord_sys_mode(), sys.stdout)
        return
    modes = {}
    for mode in MODES:
        env = dict(os.environ, USD_SHADE_COORD_SYS_IS_MULTI_APPLY=mode)
        output = subprocess.run([sys.executable, __file__, "--mode", mode], env=env,
                                check=True, capture_output=True, text=True).stdout
        modes[mode] = json.loads(output)
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "relationships": relationship_reads("root.usda", RELATIONSHIPS),
        "shared_relationships": relationship_reads("shared.usda", SHARED_RELATIONSHIPS),
        "attribute_defined": attribute_defined(),
        "coord_sys": modes,
        "callers": callers(),
    }
    text = json.dumps(result, indent=2, sort_keys=True) + "\n"
    output = ROOT / "oracle.json"
    if args.check:
        assert output.read_text() == text, "oracle.json is out of date"
    else:
        output.write_text(text)


main()

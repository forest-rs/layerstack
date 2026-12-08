# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Records how OpenUSD types prims through the `fallbackPrimTypes` stage
metadata.

Usage: fallback_prim_types_oracle.py [--check]

Needs OpenUSD through Python `pxr`, for example `pip install usd-core==26.11`.

Opens `fixtures/fallback_prim_types/scene.usda` with `session.usda` as its
session layer. The root's dictionary maps unknown type names to lists of
candidates: unknown, abstract and API-schema candidates before a concrete
one, a chain through another mapped name, a concrete and an abstract type
as keys, string and single-token values, an empty list and one with no
known candidate. The session layer overrides one key and adds another; a
sublayer and a referenced asset declare dictionaries of their own. The
scene also holds applied schemas on a mapped prim, a schema that can only
apply to the mapped type, a mapped sphere with an authored radius,
instances of a prototype holding a mapped prim, and collections selecting
by `isa`.

Records, for every prim (instance proxies included), `GetTypeName`, the
type info's `GetSchemaTypeName`, `IsA` for a set of schemas, the applied
schemas, the prim definition's property names, the value of
`subdivisionScheme` (a mapped `Mesh`'s fallback) and `CanApplyAPI` of a
`ParticleField`-only schema; the composed `fallbackPrimTypes`; the
membership of the collections; `ComputeExtentFromPlugins` of the sphere;
what `Flatten` writes; each non-instance-proxy prim's type and schema
type after each of a series of edits on one open stage; and, call by
call, authoring on prims of mapped types in a new stage: `DefinePrim`,
`IsA`, setting a property only the mapped schema defines, `CanApplyAPI`
and `ApplyAPI` of a schema restricted to the mapped type, with the
root layer's text after the calls, among them mapping a type and then
writing a property only the mapped schema defines, and unmapping it; and,
on `untyped.usda`, the typing of untyped prims through the empty key.

`tests/conformance/fallback_prim_types.rs` compares everything.
"""
import argparse
import json
import pathlib

from pxr import Sdf, Usd, UsdGeom, Vt, Work

# OpenUSD composes instance prototypes beside the pseudo-root, which
# rebuilds the type mapping they read: with more than one worker thread
# their typing depends on scheduling, and an edit of the mapping can
# crash (layerstack's B043). One thread gives the previous composition's
# mapping every time.
Work.SetConcurrencyLimit(1)

ROOT = pathlib.Path(__file__).resolve().parents[1] / "fixtures" / "fallback_prim_types"
SCHEMAS = ["Mesh", "Gprim", "Boundable", "Imageable", "Typed", "Sphere", "Cube", "ParticleField"]
RESTRICTED_API = "ParticleFieldKernelConstantSurfletAPI"


def open_stage():
    root = Sdf.Layer.FindOrOpen(str(ROOT / "scene.usda"))
    session = Sdf.Layer.OpenAsAnonymous(str(ROOT / "session.usda"))
    return Usd.Stage.Open(root, session)


def dictionary(value):
    """A `fallbackPrimTypes` dictionary, each entry with its value type."""
    entries = {}
    for key, entry in sorted(value.items()):
        if isinstance(entry, Vt.TokenArray):
            entries[key] = {"type": "token[]", "value": [str(t) for t in entry]}
        elif isinstance(entry, Vt.StringArray):
            entries[key] = {"type": "string[]", "value": [str(t) for t in entry]}
        else:
            entries[key] = {"type": "token", "value": [str(entry)]}
    return entries


def text_or_none(attribute):
    """An attribute's value as text, `None` when the prim has no such
    attribute."""
    return str(attribute.Get()) if attribute else None


def prim_record(prim):
    info = prim.GetPrimTypeInfo()
    return {
        "type_name": str(prim.GetTypeName()),
        "schema_type_name": str(info.GetSchemaTypeName()),
        "is_a": {name: prim.IsA(name) for name in SCHEMAS},
        "applied": [str(s) for s in prim.GetAppliedSchemas()],
        "properties": sorted(str(n) for n in prim.GetPrimDefinition().GetPropertyNames()),
        "can_apply_restricted": bool(prim.CanApplyAPI(RESTRICTED_API)),
        "subdivision_scheme": text_or_none(prim.GetAttribute("subdivisionScheme")),
        "instance_proxy": prim.IsInstanceProxy(),
    }


def types(stage):
    return {
        str(prim.GetPath()): [str(prim.GetTypeName()),
                              str(prim.GetPrimTypeInfo().GetSchemaTypeName())]
        for prim in stage.Traverse(Usd.PrimAllPrimsPredicate)
    }


def edits():
    stage = open_stage()
    root, session = stage.GetRootLayer(), stage.GetSessionLayer()
    sub = Sdf.Layer.FindOrOpen(str(ROOT / "sub.usda"))
    steps = []

    stage.SetEditTarget(root)
    stage.SetMetadataByDictKey("fallbackPrimTypes", "Unmapped", Vt.TokenArray(["Cube"]))
    steps.append({"edit": "root_add_key", "types": types(stage)})

    stage.SetEditTarget(session)
    stage.ClearMetadata("fallbackPrimTypes")
    steps.append({"edit": "session_clear", "types": types(stage)})

    root.GetPrimAtPath("/Typeless").typeName = "FutureSphere"
    steps.append({"edit": "retype_typeless", "types": types(stage)})

    sub.pseudoRoot.SetInfo("fallbackPrimTypes", {"Nothing": Vt.TokenArray(["Cube"])})
    steps.append({"edit": "sublayer_set", "types": types(stage)})
    sub.Reload(force=True)

    stage.SetEditTarget(root)
    stage.ClearMetadata("fallbackPrimTypes")
    steps.append({"edit": "root_clear", "types": types(stage)})
    return steps


def set_value(prim, name, value):
    """`UsdAttribute::Set` of the prim's attribute `name`, `False` when the
    prim has no such attribute (OpenUSD raises)."""
    attribute = prim.GetAttribute(name)
    if not attribute:
        return False
    return attribute.Set(value)


def authoring():
    stage = Usd.Stage.CreateInMemory()
    stage.SetMetadata("fallbackPrimTypes", {
        "FutureMesh": Vt.TokenArray(["Mesh"]),
        "FutureField": Vt.TokenArray(["ParticleField"]),
    })
    calls = []
    mesh = stage.DefinePrim("/New", "FutureMesh")
    calls.append(["IsA /New Mesh", mesh.IsA("Mesh")])
    calls.append(["Set /New.subdivisionScheme", set_value(mesh, "subdivisionScheme", "loop")])
    field = stage.DefinePrim("/Field", "FutureField")
    calls.append(["ApplyAPI /Field", field.ApplyAPI(RESTRICTED_API)])
    calls.append(["CanApplyAPI /Field", bool(field.CanApplyAPI(RESTRICTED_API))])
    unknown = stage.DefinePrim("/Unmapped", "Unknown")
    calls.append(["CanApplyAPI /Unmapped", bool(unknown.CanApplyAPI(RESTRICTED_API))])
    abstract = stage.DefinePrim("/Abstract", "Gprim")
    calls.append(["IsA /Abstract Imageable", abstract.IsA("Imageable")])
    # Mapping a type and then writing a property only the mapped schema
    # defines, and unmapping it and writing again.
    later = stage.DefinePrim("/Later", "FutureLater")
    stage.SetMetadataByDictKey("fallbackPrimTypes", "FutureLater", Vt.TokenArray(["Mesh"]))
    calls.append(["Set /Later.subdivisionScheme mapped", set_value(later, "subdivisionScheme", "bilinear")])
    stage.SetMetadataByDictKey("fallbackPrimTypes", "FutureLater", Vt.TokenArray([]))
    calls.append(["Set /Later.orientation unmapped", set_value(later, "orientation", "leftHanded")])
    return {"calls": calls, "layer": stage.GetRootLayer().ExportToString()}


def untyped():
    """Each prim's authored type, schema type and `radius` on a stage whose
    dictionary maps the empty type name: untyped prims of every specifier
    and an instance's untyped child."""
    layer = Sdf.Layer.FindOrOpen(str(ROOT / "untyped.usda"))
    stage = Usd.Stage.Open(layer)
    return {
        str(prim.GetPath()): [str(prim.GetTypeName()),
                              str(prim.GetPrimTypeInfo().GetSchemaTypeName()),
                              text_or_none(prim.GetAttribute("radius"))]
        for prim in stage.Traverse(Usd.TraverseInstanceProxies(Usd.PrimAllPrimsPredicate))
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    stage = open_stage()
    prims = {
        str(prim.GetPath()): prim_record(prim)
        for prim in stage.Traverse(Usd.TraverseInstanceProxies(Usd.PrimAllPrimsPredicate))
    }
    sets = stage.GetPrimAtPath("/Sets")
    collections = {}
    for api in Usd.CollectionAPI.GetAllCollections(sets):
        query = api.ComputeMembershipQuery()
        paths = Usd.CollectionAPI.ComputeIncludedPaths(query, stage)
        collections[str(api.GetName())] = sorted(str(p) for p in paths)
    extent = UsdGeom.Boundable.ComputeExtentFromPlugins(
        UsdGeom.Boundable(stage.GetPrimAtPath("/Ball")), Usd.TimeCode.Default())
    flat = stage.Flatten()
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "metadata": dictionary(stage.GetMetadata("fallbackPrimTypes")),
        "prims": prims,
        "collections": collections,
        "ball_extent": [[float(c) for c in corner] for corner in extent],
        "flatten": {
            "metadata": dictionary(flat.pseudoRoot.GetInfo("fallbackPrimTypes")),
            "types": {
                str(spec.path): str(spec.typeName)
                for spec in flat.rootPrims
            },
        },
        "edits": edits(),
        "authoring": authoring(),
        "untyped": untyped(),
    }
    text = json.dumps(result, indent=2, sort_keys=True) + "\n"
    output = ROOT / "oracle.json"
    if args.check:
        assert output.read_text() == text, "oracle.json is out of date"
    else:
        output.write_text(text)


main()

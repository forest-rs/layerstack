# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Records what OpenUSD's validators report on hand-written stages.

Usage: validators_oracle.py [--check]

Needs OpenUSD through Python `pxr` with `UsdValidation`, for example
`pip install usd-core==26.11`.

Each case composes a root layer, and a session layer when it has one,
from USDA text, and runs `UsdValidation.ValidationContext` with the
case's validators, by name, on the stage, as `Validate(stage)` traverses
it (`UsdTraverseInstanceProxies` of the default predicate). For each
error it records the identifier (`validator.ErrorName`), the type
(`Error`, `Warn`, `Info`), its sites (the prim or property path, `/` for
the stage, `@root` or `@session` and the spec path for a layer), and the
fixers that `CanApplyFix` on the root layer as edit target, as
`usdchecker` lists them. A case with
`fix` then applies each of those fixers through the root layer (which
`ApplyFix` saves, so the root layer is a file in a scratch directory),
records the root layer's `apiSchemas` on each fixed prim and validates
again.
OpenUSD reports errors in the order its threads finish, so they are
sorted by identifier and sites.

`tests/conformance/validators.rs` runs the same cases through
`ValidationContext`, choosing each built-in rule by identifier
(`ValidationContext::builtin`), and compares everything. A validator
author adds cases here, regenerates the oracle and lists the rule's
deliberate differences in that test.
"""
import argparse
import json
import pathlib
import tempfile

from pxr import Sdf, Usd, UsdValidation

OUT = pathlib.Path(__file__).resolve().parents[1] / "fixtures" / "validators" / "oracle.json"

STAGE_METADATA = "usdGeomValidators:StageMetadataChecker"
DEFAULT_PRIM = "usdValidation:StageMetadataChecker"
ENCAPSULATION = "usdGeomValidators:EncapsulationChecker"
BINDING_API = "usdShadeValidators:MaterialBindingApiAppliedValidator"
ATTRIBUTE_TYPES = "usdValidation:AttributeTypeMismatch"
SUBSET_FAMILIES = "usdGeomValidators:SubsetFamilies"
MATERIAL_BIND_FAMILY = "usdShadeValidators:SubsetsMaterialBindFamily"

# Each case: label, validator names, root layer text, session layer text
# (or None), and whether to apply the fixers.
CASES = [
    (
        "stage metadata on the root layer",
        [STAGE_METADATA],
        '#usda 1.0\n(\n    metersPerUnit = 0.01\n    upAxis = "Z"\n)\n',
        None,
        False,
    ),
    ("stage metadata missing", [STAGE_METADATA], "#usda 1.0\n", None, False),
    (
        "stage metadata on the session layer",
        [STAGE_METADATA],
        "#usda 1.0\n",
        '#usda 1.0\n(\n    metersPerUnit = 1\n    upAxis = "Y"\n)\n',
        False,
    ),
    (
        "stage metadata split between session and root",
        [STAGE_METADATA],
        "#usda 1.0\n(\n    metersPerUnit = 1\n)\n",
        '#usda 1.0\n(\n    upAxis = "Z"\n)\n',
        False,
    ),
    (
        "default prim on the session layer only",
        [DEFAULT_PRIM],
        '#usda 1.0\ndef Xform "World"\n{\n}\n',
        '#usda 1.0\n(\n    defaultPrim = "World"\n)\n',
        False,
    ),
    (
        "prims a stage run visits",
        [ENCAPSULATION],
        """#usda 1.0
def Mesh "Gprim"
{
    def Cube "Nested"
    {
    }
}
class Mesh "Class"
{
    def Cube "InClass"
    {
    }
}
over Mesh "Over"
{
    def Cube "InOver"
    {
    }
}
def Mesh "Inactive" (
    active = false
)
{
    def Cube "InInactive"
    {
    }
}
def "Instance" (
    instanceable = true
    references = </Gprim>
)
{
}
""",
        None,
        False,
    ),
    (
        "material binding without its API, fixed",
        [BINDING_API],
        """#usda 1.0
def Material "Look"
{
}
def Xform "Bound"
{
    rel material:binding = </Look>
}
def Xform "Applied" (
    prepend apiSchemas = ["MaterialBindingAPI"]
)
{
    rel material:binding = </Look>
}
def Xform "Collected" (
    prepend apiSchemas = ["CollectionAPI:extra"]
)
{
    rel material:binding = </Look>
}
""",
        None,
        True,
    ),
    (
        "an attribute of another type than its schema's",
        [ATTRIBUTE_TYPES],
        """#usda 1.0
def Sphere "S"
{
    string radius = "bad"
}
""",
        None,
        False,
    ),
    (
        "subset families seen from an instance",
        [SUBSET_FAMILIES, MATERIAL_BIND_FAMILY],
        """#usda 1.0
def Mesh "Source"
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
    def GeomSubset "Bound"
    {
        uniform token elementType = "face"
        uniform token familyName = "materialBind"
        int[] indices = [7]
    }
}
def "Instance" (
    instanceable = true
    references = </Source>
)
{
}
""",
        None,
        False,
    ),
    (
        "a subset family invalid at several times",
        [SUBSET_FAMILIES],
        """#usda 1.0
def Mesh "M"
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
    def GeomSubset "F"
    {
        uniform token elementType = "face"
        uniform token familyName = "faces"
        int[] indices = [9, 10]
        int[] indices.timeSamples = {
            1: [7],
            2: [8],
        }
    }
}
""",
        None,
        False,
    ),
]


def site_text(stage, site):
    """The prim or property path; `/` for the stage; for a layer, `@root`
    or `@session` and the spec path when the site names one."""
    if site.IsProperty():
        return str(site.GetProperty().GetPath())
    if site.IsPrim():
        return str(site.GetPrim().GetPath())
    layer = site.GetLayer()
    if layer:
        name = "@root" if layer == stage.GetRootLayer() else "@session"
        spec = site.GetPropertySpec() or site.GetPrimSpec()
        return name + (f"<{spec.path}>" if spec else "")
    return "/"


def report(stage, validators):
    errors = []
    target = Usd.EditTarget(stage.GetRootLayer())
    for error in UsdValidation.ValidationContext(validators).Validate(stage):
        errors.append({
            "identifier": str(error.GetIdentifier()),
            "type": str(error.GetType()).rsplit(".", 1)[-1],
            "sites": [site_text(stage, site) for site in error.GetSites()],
            "fixers": [
                str(fixer.name)
                for fixer in error.GetFixers()
                if fixer.CanApplyFix(error, target, Usd.TimeCode.Default())
            ],
        })
    errors.sort(key=lambda e: (e["identifier"], e["sites"]))
    return errors


def run(label, names, root, session, fix):
    registry = UsdValidation.ValidationRegistry()
    validators = [registry.GetOrLoadValidatorByName(name) for name in names]
    # `ApplyFix` saves the edit target's layer, so the root is a file.
    scratch = tempfile.TemporaryDirectory()
    root_layer = Sdf.Layer.CreateNew(str(pathlib.Path(scratch.name) / "root.usda"))
    root_layer.ImportFromString(root)
    session_layer = Sdf.Layer.CreateAnonymous(".usda")
    if session is not None:
        session_layer.ImportFromString(session)
    stage = Usd.Stage.Open(root_layer, session_layer)
    case = {
        "case": label,
        "validators": names,
        "root": root,
        "session": session,
        "errors": report(stage, validators),
    }
    if fix:
        target = Usd.EditTarget(stage.GetRootLayer())
        fixed = {}
        for error in UsdValidation.ValidationContext(validators).Validate(stage):
            for fixer in error.GetFixers():
                if fixer.CanApplyFix(error, target, Usd.TimeCode.Default()):
                    assert fixer.ApplyFix(error, target, Usd.TimeCode.Default())
                    path = error.GetSites()[0].GetPrim().GetPath()
                    spec = stage.GetRootLayer().GetPrimAtPath(path)
                    items = spec.GetInfo("apiSchemas")
                    fixed[str(path)] = {
                        "fixer": str(fixer.name),
                        "api_schemas": [str(name) for name in items.GetAddedOrExplicitItems()],
                    }
        case["fixed"] = fixed
        case["after_fixes"] = report(stage, validators)
    scratch.cleanup()
    return case


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "cases": [run(*case) for case in CASES],
    }
    text = json.dumps(result, indent=2, sort_keys=True) + "\n"
    if args.check:
        assert OUT.read_text() == text, "oracle.json is out of date"
    else:
        OUT.write_text(text)


main()

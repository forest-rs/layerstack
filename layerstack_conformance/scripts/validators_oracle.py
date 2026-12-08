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
    # The physics and media validators' messages name what is wrong (an
    # authorship instance, a scale), so their cases pin them too.
    if all(name.startswith(("usdPhysicsValidators:", "usdMediaValidators:")) for name in names):
        case["messages"] = sorted(
            error.GetMessage()
            for error in UsdValidation.ValidationContext(validators).Validate(stage)
        )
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


RIGID_BODY = "usdPhysicsValidators:RigidBodyChecker"
COLLIDER = "usdPhysicsValidators:ColliderChecker"
ARTICULATION = "usdPhysicsValidators:ArticulationChecker"
JOINT = "usdPhysicsValidators:PhysicsJointChecker"

PHYSICS_CASES = [
    (
        "rigid bodies",
        [RIGID_BODY],
        """#usda 1.0
def Scope "NotXformable" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
}
def Xform "Stretched" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    double3 xformOp:scale = (1, 2, 3)
    uniform token[] xformOpOrder = ["xformOp:scale"]
    def Cube "Turned" (
        prepend apiSchemas = ["PhysicsRigidBodyAPI"]
    )
    {
        float xformOp:rotateZ = 30
        uniform token[] xformOpOrder = ["xformOp:rotateZ"]
    }
    def Cube "Aligned" (
        prepend apiSchemas = ["PhysicsRigidBodyAPI"]
    )
    {
        float xformOp:rotateZ = 90
        uniform token[] xformOpOrder = ["xformOp:rotateZ"]
    }
}
def Xform "Uniform"
{
    double3 xformOp:scale = (2, 2, 2)
    uniform token[] xformOpOrder = ["xformOp:scale"]
    def Cube "Turned" (
        prepend apiSchemas = ["PhysicsRigidBodyAPI"]
    )
    {
        float xformOp:rotateZ = 30
        uniform token[] xformOpOrder = ["xformOp:rotateZ"]
    }
}
def Xform "Prototype"
{
    def Cube "Dynamic" (
        prepend apiSchemas = ["PhysicsRigidBodyAPI"]
    )
    {
    }
    def Cube "Kinematic" (
        prepend apiSchemas = ["PhysicsRigidBodyAPI"]
    )
    {
        bool physics:kinematicEnabled = 1
    }
    def Cube "Disabled" (
        prepend apiSchemas = ["PhysicsRigidBodyAPI"]
    )
    {
        bool physics:rigidBodyEnabled = 0
    }
}
def Xform "Instance" (
    instanceable = true
    references = </Prototype>
)
{
}
def Xform "Heavy" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI", "PhysicsMassAPI"]
)
{
    float physics:density = -1
    float physics:mass = -2
}
def Xform "AxesOnly" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI", "PhysicsMassAPI"]
)
{
    quatf physics:principalAxes = (1, 0, 0, 0)
}
def Xform "BadInertia" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI", "PhysicsMassAPI"]
)
{
    float3 physics:diagonalInertia = (1, 0, 2)
    quatf physics:principalAxes = (2, 0, 0, 0)
}
def Xform "HalfFallback" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI", "PhysicsMassAPI"]
)
{
    float3 physics:diagonalInertia = (0, 0, 0)
    quatf physics:principalAxes = (1, 0, 0, 0)
}
def Xform "BothFallback" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI", "PhysicsMassAPI"]
)
{
    float3 physics:diagonalInertia = (0, 0, 0)
    quatf physics:principalAxes = (0, 0, 0, 0)
}
def Xform "GoodInertia" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI", "PhysicsMassAPI"]
)
{
    float3 physics:diagonalInertia = (1, 2, 3)
    quatf physics:principalAxes = (0.70710677, 0, 0.70710677, 0)
}
""",
        None,
        False,
    ),
    (
        "colliders",
        [COLLIDER],
        """#usda 1.0
def Xform "Body" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    def Plane "Ground" (
        prepend apiSchemas = ["PhysicsCollisionAPI"]
    )
    {
    }
}
def Xform "Kinematic" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    bool physics:kinematicEnabled = 1
    def Plane "Ground" (
        prepend apiSchemas = ["PhysicsCollisionAPI"]
    )
    {
    }
}
def Xform "Disabled" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    bool physics:rigidBodyEnabled = 0
    def Plane "Ground" (
        prepend apiSchemas = ["PhysicsCollisionAPI"]
    )
    {
    }
}
def Plane "StaticGround" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
}
def Sphere "Stretched" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    double3 xformOp:scale = (1, 2, 3)
    uniform token[] xformOpOrder = ["xformOp:scale"]
}
def Xform "Mirror"
{
    double3 xformOp:scale = (-1, 1, 1)
    uniform token[] xformOpOrder = ["xformOp:scale"]
    def Capsule "Flipped" (
        prepend apiSchemas = ["PhysicsCollisionAPI"]
    )
    {
    }
}
def Cube "StretchedCube" (
    prepend apiSchemas = ["PhysicsCollisionAPI", "PhysicsMassAPI"]
)
{
    double3 xformOp:scale = (1, 2, 3)
    uniform token[] xformOpOrder = ["xformOp:scale"]
    float physics:mass = -1
}
def Xform "NotGprim" (
    prepend apiSchemas = ["PhysicsCollisionAPI", "PhysicsMassAPI"]
)
{
    float physics:mass = -1
}
def Points "Matched" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    point3f[] points = [(0, 0, 0), (1, 1, 1)]
    float[] widths = [1, 2]
}
def Points "Unmatched" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    point3f[] points = [(0, 0, 0)]
    float[] widths = [1, 2]
}
def Points "Empty" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
}
def Points "PrimvarWidths" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    point3f[] points = [(0, 0, 0), (1, 1, 1)]
    float[] primvars:widths = [1]
    float[] widths = [1, 2]
}
def Points "IndexedWidths" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    point3f[] points = [(0, 0, 0), (1, 1, 1)]
    float[] primvars:widths = [1]
    int[] primvars:widths:indices = [0, 0]
}
""",
        None,
        False,
    ),
    (
        "articulation roots",
        [ARTICULATION],
        """#usda 1.0
def Xform "Outer" (
    prepend apiSchemas = ["PhysicsArticulationRootAPI"]
)
{
    def Xform "Middle"
    {
        def Xform "Inner" (
            prepend apiSchemas = ["PhysicsArticulationRootAPI"]
        )
        {
        }
    }
}
def Xform "Static" (
    prepend apiSchemas = ["PhysicsArticulationRootAPI", "PhysicsRigidBodyAPI"]
)
{
    bool physics:rigidBodyEnabled = 0
}
def Xform "Dynamic" (
    prepend apiSchemas = ["PhysicsArticulationRootAPI", "PhysicsRigidBodyAPI"]
)
{
}
""",
        None,
        False,
    ),
    (
        "joints",
        [JOINT],
        """#usda 1.0
def Xform "Body" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    def Cube "Collider" (
        prepend apiSchemas = ["PhysicsCollisionAPI"]
    )
    {
    }
}
def Xform "Other" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
}
def Xform "Off" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    bool physics:rigidBodyEnabled = 0
    def Scope "Inside"
    {
    }
}
def Scope "Group"
{
}
def PhysicsJoint "Valid"
{
    rel physics:body0 = </Body>
    rel physics:body1 = </Other>
}
def PhysicsJoint "ToCollider"
{
    rel physics:body0 = </Body/Collider>
}
def PhysicsJoint "Missing"
{
    rel physics:body0 = </Nowhere>
    rel physics:body1 = </Body>
}
def PhysicsJoint "ToScope"
{
    rel physics:body0 = </Group>
    rel physics:body1 = </Body>
}
def PhysicsJoint "Bodiless"
{
}
def PhysicsJoint "ToDisabled"
{
    rel physics:body0 = </Off>
    rel physics:body1 = </Off/Inside>
}
def PhysicsJoint "ToProperty"
{
    rel physics:body0 = </Body.physics:velocity>
}
def PhysicsJoint "Several"
{
    rel physics:body0 = [</Body>, </Other>]
}
def PhysicsRevoluteJoint "Revolute"
{
    rel physics:body1 = </Other>
}
""",
        None,
        False,
    ),
    (
        "colliders scaled by non-finite factors",
        [COLLIDER, RIGID_BODY],
        """#usda 1.0
def Sphere "Infinite" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    double3 xformOp:scale = (inf, 1, 1)
    uniform token[] xformOpOrder = ["xformOp:scale"]
}
def Sphere "NotANumber" (
    prepend apiSchemas = ["PhysicsCollisionAPI"]
)
{
    double3 xformOp:scale = (nan, 1, 1)
    uniform token[] xformOpOrder = ["xformOp:scale"]
}
def Xform "Body" (
    prepend apiSchemas = ["PhysicsRigidBodyAPI"]
)
{
    double3 xformOp:scale = (inf, 1, 1)
    uniform token[] xformOpOrder = ["xformOp:scale"]
}
""",
        None,
        False,
    ),
]


AUTHORSHIP_SHADOWING = "usdMediaValidators:ShadowedOrDuplicateAuthorship"
AUTHORSHIP_INPUTS = "usdMediaValidators:AuthorshipInputsPaired"

MEDIA_CASES = [
    (
        "authorship records shadowed or duplicated",
        [AUTHORSHIP_SHADOWING],
        """#usda 1.0
def "Source" (
    prepend apiSchemas = ["AuthorshipAPI:scan"]
)
{
}
def "Referencing" (
    prepend apiSchemas = ["AuthorshipAPI:scan", "AuthorshipAPI:edit"]
    references = </Source>
)
{
}
def "Shadowed" (
    prepend apiSchemas = ["AuthorshipAPI:first", "AuthorshipAPI:second"]
)
{
}
def "Varied" (
    prepend apiSchemas = ["AuthorshipAPI:render"]
    variants = {
        string look = "plain"
    }
    prepend variantSets = "look"
)
{
    variantSet "look" = {
        "plain" (
            append apiSchemas = ["AuthorshipAPI:render"]
        ) {
        }
    }
}
def "Deleted" (
    delete apiSchemas = ["AuthorshipAPI:gone"]
)
{
}
def "Unnamed" (
    prepend apiSchemas = ["AuthorshipAPI"]
)
{
}
""",
        """#usda 1.0
over "Shadowed" (
    apiSchemas = ["AuthorshipAPI:second"]
)
{
}
over "Deleted" (
    prepend apiSchemas = ["AuthorshipAPI:gone"]
)
{
}
""",
        False,
    ),
    (
        "authorship inputs in pairs",
        [AUTHORSHIP_INPUTS],
        """#usda 1.0
def "Asset" (
    prepend apiSchemas = ["AuthorshipAPI:odd", "AuthorshipAPI:even", "AuthorshipAPI:triples", "AuthorshipAPI:unconstrained", "AuthorshipAPI:empty", "AuthorshipAPI:blocked"]
)
{
    uniform string[] authorship:odd:inputs = ["prompt", "a hill", "seed"]
    uniform string[] authorship:even:inputs = ["prompt", "a hill", "seed", "7"]
    uniform string[] authorship:triples:inputs = ["a", "b", "c"] (
        arraySizeConstraint = -3
    )
    uniform string[] authorship:unconstrained:inputs = ["a"] (
        arraySizeConstraint = 0
    )
    uniform string[] authorship:empty:inputs = []
    uniform string[] authorship:blocked:inputs = None
    uniform string[] authorship:unapplied:inputs = ["a"]
}
""",
        """#usda 1.0
over "Asset"
{
    uniform string[] authorship:blocked:inputs = ["a"]
}
""",
        False,
    ),
    (
        "authorship records through a reference diamond",
        [AUTHORSHIP_SHADOWING],
        """#usda 1.0
def "Base" (
    prepend apiSchemas = ["AuthorshipAPI:scan"]
)
{
}
def "Left" (
    references = </Base>
)
{
}
def "Right" (
    references = </Base>
)
{
}
def "Joined" (
    references = [</Left>, </Right>]
)
{
}
def "Withdrawn" (
    delete apiSchemas = ["AuthorshipAPI:scan"]
    references = </Base>
)
{
}
""",
        None,
        False,
    ),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "cases": [run(*case) for case in CASES + PHYSICS_CASES + MEDIA_CASES],
    }
    text = json.dumps(result, indent=2, sort_keys=True) + "\n"
    if args.check:
        assert OUT.read_text() == text, "oracle.json is out of date"
    else:
        OUT.write_text(text)


main()

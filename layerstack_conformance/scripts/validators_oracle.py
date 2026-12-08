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
LIGHT_ENCAPSULATION = "usdLuxValidators:EncapsulationRulesValidator"
BINDING_COLLECTION = "usdShadeValidators:MaterialBindingCollectionValidator"
NORMAL_MAP = "usdShadeValidators:NormalMapTextureValidator"
SDR_COMPLIANCE = "usdShadeValidators:ShaderSdrCompliance"
SKEL_BINDING_APPLIED = "usdSkelValidators:SkelBindingApiAppliedValidator"
SKEL_BINDING = "usdSkelValidators:SkelBindingApiValidator"
MATERIAL_ENCAPSULATION = "usdShadeValidators:EncapsulationMaterialValidator"
SHADE_ENCAPSULATION = "usdShadeValidators:EncapsulationRulesValidator"
ATTRIBUTE_TYPES = "usdValidation:AttributeTypeMismatch"
SUBSET_FAMILIES = "usdGeomValidators:SubsetFamilies"
MATERIAL_BIND_FAMILY = "usdShadeValidators:SubsetsMaterialBindFamily"

# Each case: label, validator names, root layer text, session layer text
# (or None), whether to apply the fixers, and optionally the files, by
# name and text, written beside the root layer.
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
    (
        "shading encapsulation",
        [SHADE_ENCAPSULATION, MATERIAL_ENCAPSULATION],
        """#usda 1.0
def Material "Look"
{
    def Shader "Surface"
    {
        def Shader "InShader"
        {
        }
        def Material "MaterialInShader"
        {
        }
    }
    def Scope "Group"
    {
        def Shader "InScope"
        {
        }
        def Scope "Deeper"
        {
            def NodeGraph "Graph"
            {
            }
        }
    }
    def NodeGraph "Graph"
    {
        def Shader "InGraph"
        {
        }
        def Material "MaterialInGraph"
        {
        }
    }
    def Material "Inner"
    {
    }
    def Mesh "Geometry"
    {
    }
    def Xform "Grouping"
    {
    }
    def Shader "Inactive" (
        active = false
    )
    {
    }
}
def Scope "Shaders"
{
    def Shader "Free"
    {
    }
    def Material "Nested"
    {
    }
}
def Xform "Model"
{
    def Material "ModelLook"
    {
        def Shader "Surface"
        {
        }
    }
}
def "Instance" (
    instanceable = true
    references = </Look>
)
{
}
""",
        None,
        False,
    ),
    (
        "a material inside an instance",
        [MATERIAL_ENCAPSULATION],
        """#usda 1.0
def Xform "Prototype"
{
    def Material "Look"
    {
        def Mesh "Patch"
        {
        }
    }
}
def Xform "Instance" (
    instanceable = true
    references = </Prototype>
)
{
}
""",
        None,
        False,
    ),
    (
        "light encapsulation",
        [LIGHT_ENCAPSULATION],
        """#usda 1.0
def DomeLight "Dome"
{
    def PortalLight "Portal"
    {
    }
    def LightFilter "DomeFilter"
    {
    }
}
def Material "Look"
{
    def SphereLight "InMaterial"
    {
    }
    def LightFilter "FilterInMaterial"
    {
    }
    def Scope "Group"
    {
        def RectLight "InScope"
        {
        }
    }
    def Shader "Surface"
    {
        def DiskLight "InShader"
        {
        }
    }
}
def LightFilter "Filter"
{
    def LightFilter "Nested"
    {
    }
    def CylinderLight "InFilter"
    {
    }
}
def Xform "Rig"
{
    def DistantLight "Sun"
    {
    }
    def Xform "Mesh" (
        prepend apiSchemas = ["MeshLightAPI"]
    )
    {
    }
}
def NodeGraph "Graph"
{
    def SphereLight "InGraph"
    {
    }
}
""",
        None,
        False,
    ),
    (
        "skeleton bindings",
        [SKEL_BINDING_APPLIED, SKEL_BINDING],
        """#usda 1.0
def SkelRoot "Character"
{
    def Mesh "Bound" (
        prepend apiSchemas = ["SkelBindingAPI"]
    )
    {
        rel skel:skeleton = </Character/Skeleton>
    }
    def Xform "Group"
    {
        def Mesh "Deeper" (
            prepend apiSchemas = ["SkelBindingAPI"]
        )
        {
        }
        def Mesh "Unapplied"
        {
            int[] primvars:skel:jointIndices = [0]
            rel skel:skeleton = </Character/Skeleton>
        }
    }
    def Skeleton "Skeleton"
    {
    }
}
def SkelRoot "Root" (
    prepend apiSchemas = ["SkelBindingAPI"]
)
{
}
def Xform "Loose" (
    prepend apiSchemas = ["SkelBindingAPI"]
)
{
    def Mesh "Inside" (
        prepend apiSchemas = ["SkelBindingAPI"]
    )
    {
    }
}
def Mesh "Custom"
{
    custom token skel:skinningMethod = "classicLinear"
    float skel:other = 1
}
def Mesh "Unrelated"
{
    float skel:other = 1
}
""",
        None,
        False,
    ),
    (
        "material binding collections",
        [BINDING_COLLECTION],
        """#usda 1.0
def Material "Look"
{
}
def Xform "NotMaterial"
{
}
def "Single" (
    prepend apiSchemas = ["MaterialBindingAPI"]
)
{
    rel material:binding:collection = </Look>
}
def "Holder" (
    prepend apiSchemas = ["CollectionAPI:set"]
)
{
    rel collection:set:includes = </Holder/Bound>
    def "Bound" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    )
    {
        rel material:binding:collection:good = [
            </Holder.collection:set>,
            </Look>,
        ]
        rel material:binding:collection:missing = [
            </Holder.collection:other>,
            </Look>,
        ]
        rel material:binding:collection:notMaterial = [
            </NotMaterial>,
            </Holder.collection:set>,
        ]
        rel material:binding:collection:twoPrims = [
            </Look>,
            </NotMaterial>,
        ]
        rel material:binding:collection:schemaProperty = [
            </Holder.collection:set:includes>,
            </Look>,
        ]
    }
}
def "Direct" (
    prepend apiSchemas = ["MaterialBindingAPI"]
)
{
    rel material:binding = </Look>
    rel material:binding:preview = </NotMaterial>
    rel material:binding:full = </Nowhere>
    rel material:binding:three = [</Look>, </Direct>, </NotMaterial>]
    rel material:binding:none
    rel material:binding:toProperty = </Look.outputs:surface>
    custom float material:binding:attribute = 1
}
def "Unapplied"
{
    rel material:binding = </NotMaterial>
}
def "Forwarding" (
    prepend apiSchemas = ["MaterialBindingAPI"]
)
{
    rel material:binding = </Forwarding.forward>
    rel forward = </Look>
}
""",
        None,
        False,
    ),
    (
        "normal map textures",
        [NORMAL_MAP],
        """#usda 1.0
def Scope "Looks"
{
    def Material "Good"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Good/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "raw"
            float4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "Srgb"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Srgb/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "sRGB"
            float4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "NoScale"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/NoScale/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "raw"
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "DoubleScale"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/DoubleScale/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "raw"
            double4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "HalfScale"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/HalfScale/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "raw"
            float4 inputs:scale = (1, 1, 1, 1)
            float4 inputs:bias = (0, 0, 0, 0)
            float3 outputs:rgb
        }
    }
    def Material "Unbiased"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Unbiased/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "raw"
            float4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (0, 0, 0, 0)
            float3 outputs:rgb
        }
    }
    def Material "Float"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Float/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @normal.exr@
            float3 outputs:rgb
        }
    }
    def Material "Upper"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Upper/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @UPPER.JPG@
            token inputs:sourceColorSpace = "auto"
            float4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "NoFile"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/NoFile/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            token inputs:sourceColorSpace = "raw"
            float3 outputs:rgb
        }
    }
    def Material "EmptyFile"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/EmptyFile/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @@
            float3 outputs:rgb
        }
    }
    def Material "Unresolved"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Unresolved/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @./missing.png@
            token inputs:sourceColorSpace = "sRGB"
            float3 outputs:rgb
        }
    }
    def Material "Transform"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Transform/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdTransform2d"
            asset inputs:file = @normal.png@
            token inputs:sourceColorSpace = "raw"
            float4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "Interface"
    {
        asset inputs:file = @normal.png@
        token inputs:colorSpace = "sRGB"
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/Interface/Texture.outputs:rgb>
        }
        def Shader "Texture"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file.connect = </Looks/Interface.inputs:file>
            token inputs:sourceColorSpace.connect = </Looks/Interface.inputs:colorSpace>
            float4 inputs:scale = (2, 2, 2, 1)
            float4 inputs:bias = (-1, -1, -1, 0)
            float3 outputs:rgb
        }
    }
    def Material "Authored"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal = (0, 0, 1)
        }
    }
    def Material "NotShader"
    {
        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            normal3f inputs:normal.connect = </Looks/NotShader/Group.outputs:rgb>
        }
        def Scope "Group"
        {
            float3 outputs:rgb = (0, 0, 1)
        }
    }
}
""",
        None,
        False,
        {"normal.png": "", "normal.exr": "", "UPPER.JPG": ""},
    ),
    (
        "shaders against their shader nodes",
        [SDR_COMPLIANCE],
        """#usda 1.0
def Material "Look"
{
    def Shader "Preview"
    {
        uniform token info:id = "UsdPreviewSurface"
        float3 inputs:diffuseColor = (1, 1, 1)
        color3f inputs:emissiveColor = (0, 0, 0)
        float inputs:roughness = 0.5
        int inputs:useSpecularWorkflow = 0
        normal3f inputs:normal = (0, 0, 1)
        float inputs:notOnTheNode = 1
        token outputs:surface
    }
    def Shader "Texture"
    {
        uniform token info:id = "UsdUVTexture"
        float4 inputs:scale = (1, 1, 1, 1)
        asset inputs:file = @texture.png@
        token inputs:sourceColorSpace = "raw"
        string inputs:wrapS = "repeat"
    }
    def Shader "Unknown"
    {
        uniform token info:id = "NoSuchNode"
        float inputs:a = 1
    }
    def Shader "NoId"
    {
        float inputs:a = 1
    }
    def Shader "UnknownSource"
    {
        uniform token info:implementationSource = "bogus"
        uniform token info:id = "UsdPreviewSurface"
        float inputs:diffuseColor = 1
    }
    def Shader "Universal"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:sourceAsset = @defs.usda@
    }
    def Shader "Unparsed"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:glslfx:sourceAsset = @thing.glslfx@
    }
    def Shader "Defined"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:glslfx:sourceAsset = @defs.usda@
        uniform token info:glslfx:sourceAsset:subIdentifier = "Thing"
        float3 inputs:b = (1, 1, 1)
        float inputs:a = 2
    }
    def Shader "Two"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:glslfx:sourceAsset = @defs.usda@
        uniform token info:glslfx:sourceAsset:subIdentifier = "Thing"
        uniform asset info:osl:sourceAsset = @defs.usda@
        uniform token info:osl:sourceAsset:subIdentifier = "Other"
        float3 inputs:b = (1, 1, 1)
    }
    def Shader "Code"
    {
        uniform token info:implementationSource = "sourceCode"
        uniform string info:osl:sourceCode = "shader x() {}"
    }
    def Shader "TokenCode"
    {
        uniform token info:implementationSource = "sourceCode"
        uniform token info:osl:sourceCode = "shader x() {}"
    }
    def Shader "NoValue"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:glslfx:sourceAsset
    }
    def Shader "Reordered"
    {
        reorder properties = ["info:osl:sourceAsset", "info:glslfx:sourceAsset"]
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:glslfx:sourceAsset = @defs.usda@
        uniform token info:glslfx:sourceAsset:subIdentifier = "Thing"
        uniform asset info:osl:sourceAsset = @defs.usda@
        uniform token info:osl:sourceAsset:subIdentifier = "Other"
        float3 inputs:a = (1, 1, 1)
    }
    def Shader "Related"
    {
        uniform token info:implementationSource = "sourceCode"
        rel info:osl:sourceCode
    }
    def Shader "Suffixed"
    {
        uniform token info:implementationSource = "sourceCode"
        custom string info:osl:altsourceCode = "shader x() {}"
    }
    def Shader "Light" (
        prepend apiSchemas = ["LightAPI"]
    )
    {
        uniform token info:id = "SphereLight"
        float3 inputs:color = (1, 1, 1)
        float inputs:radius = 1
    }
    def Shader "Hydra"
    {
        uniform token info:id = "HwUvTexture_1"
        float2 inputs:uv = (0, 0)
        float3 inputs:fallback = (0, 0, 0)
    }
}
""",
        None,
        False,
        {
            "defs.usda": """#usda 1.0
def Shader "Thing"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @./thing.glslfx@
    float inputs:a = 1
    color3f inputs:b = (1, 1, 1)
    token outputs:out
}
def Shader "Other"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:osl:sourceAsset = @./thing.osl@
    float3 inputs:a = (1, 1, 1)
    color3f inputs:b = (1, 1, 1)
}
""",
            "thing.glslfx": "-- glslfx version 0.1\n",
            "thing.osl": "shader x() {}\n",
            "texture.png": "",
        },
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


def run(label, names, root, session, fix, files=None):
    registry = UsdValidation.ValidationRegistry()
    validators = [registry.GetOrLoadValidatorByName(name) for name in names]
    # `ApplyFix` saves the edit target's layer, so the root is a file.
    scratch = tempfile.TemporaryDirectory()
    for name, text in (files or {}).items():
        (pathlib.Path(scratch.name) / name).write_text(text)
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
    if files:
        case["files"] = files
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


UTILS = [
    "usdUtilsValidators:FileExtensionValidator",
    "usdUtilsValidators:MissingReferenceValidator",
    "usdUtilsValidators:PackageEncapsulationValidator",
    "usdUtilsValidators:RootPackageValidator",
    "usdUtilsValidators:UsdzPackageValidator",
]

PACKAGES = OUT.parent / "packages"

# Each package case: label, validators, the root file in `PACKAGES`.
PACKAGE_CASES = [
    ("a self-contained package", UTILS, "clean.usdz"),
    ("a package that depends on files beside it", UTILS, "leaky.usdz"),
    ("a package with members of other types", UTILS, "extensions.usdz"),
    ("a layer with missing dependencies", UTILS, "loose.usda"),
    ("a layer referencing a compressed, misaligned package", UTILS, "referencing.usda"),
    ("a compressed, misaligned package as the root", UTILS, "compressed.usdz"),
    ("a member of a package as the root", UTILS, "extensions.usdz[root.usda]"),
    ("a layer referencing a package nested in another", UTILS, "nesting.usda"),
    ("dependencies to expand, and one with format arguments", UTILS, "expanding.usda"),
    ("one missing file authored in two directories", UTILS, "anchoring.usda"),
    ("the clips a template matches", UTILS, "clipped.usda"),
]

PNG = b"\x89PNG\r\n\x1a\n"


def write_zip(path, members, aligned=True, deflated=()):
    """Writes `members` (name, bytes) as a ZIP archive with fixed times:
    stored and padded to 64-byte data offsets as USDZ requires, unless
    `aligned` is false or the member is `deflated`."""
    import struct
    import zipfile

    with open(path, "wb") as out, zipfile.ZipFile(out, "w") as archive:
        for name, data in members:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            if name in deflated:
                info.compress_type = zipfile.ZIP_DEFLATED
            elif aligned:
                start = out.tell() + 30 + len(name.encode()) + 4
                pad = -start % 64
                info.extra = struct.pack("<HH", 0x1986, pad) + b"\0" * pad
            archive.writestr(info, data)


def write_package_fixtures():
    PACKAGES.mkdir(exist_ok=True)
    (PACKAGES / "outside").mkdir(exist_ok=True)
    texts = {
        "part.usda": '#usda 1.0\ndef "Part"\n{\n}\n',
        "outside/layer.usda": '#usda 1.0\ndef "Layer"\n{\n}\n',
        "loose.usda": """#usda 1.0
def "Root" (
    prepend references = [@part.usda@</Part>, @missing.usda@</Part>]
    variants = {
        string look = "plain"
    }
    prepend variantSets = "look"
)
{
    asset texture = @missing.png@
    asset found = @outside/image.png@
    variantSet "look" = {
        "plain" {
        }
        "unselected" (
            prepend references = @gone.usda@</Part>
        ) {
        }
    }
}
""",
        "referencing.usda": """#usda 1.0
def "Root" (
    prepend references = @compressed.usdz@
)
{
}
""",
        "nesting.usda": """#usda 1.0
def "Root" (
    prepend references = @outer.usdz[inner.usdz]@
)
{
}
""",
        "expanding.usda": """#usda 1.0
(
    expressionVariables = {
        string NAME = "expr"
    }
)
def "Root" (
    clips = {
        dictionary default = {
            double2[] active = [(0, 0)]
            string primPath = "/Clip"
            string templateAssetPath = "./outside/frame.#.usda"
            double templateEndTime = 2
            double templateStartTime = 1
            double templateStride = 1
        }
    }
)
{
    asset expression = @`"missing-${NAME}.png"`@
    asset literal = @image#one.png@
    asset star = @image*two.png@
    asset parameterized = @./part.usda:SDF_FORMAT_ARGS:foo=bar@
}
""",
        "anchoring.usda": """#usda 1.0
(
    subLayers = [@a/part.usda@, @b/part.usda@]
)
""",
        "clipped.usda": """#usda 1.0
def "Root" (
    clips = {
        dictionary default = {
            double2[] active = [(0, 0)]
            string primPath = "/Clip"
            string templateAssetPath = "./clips/frame.#.usda"
            double templateEndTime = 12
            double templateStartTime = 1
            double templateStride = 1
        }
    }
)
{
}
""",
        "clips/frame.1.usda": '#usda 1.0\ndef "Clip"\n{\n    asset lost = @./gone-1.png@\n}\n',
        "clips/frame.12.usda": '#usda 1.0\ndef "Clip"\n{\n    asset lost = @./gone-12.png@\n}\n',
        "clips/other.1.usda": '#usda 1.0\ndef "Clip"\n{\n    asset lost = @./never.png@\n}\n',
        "a/part.usda": """#usda 1.0
def "A"
{
    asset lost = @./lost.png@
}
""",
        "b/part.usda": """#usda 1.0
def "B"
{
    asset lost = @./lost.png@
}
""",
    }
    for directory in ("a", "b", "clips"):
        (PACKAGES / directory).mkdir(exist_ok=True)
    for name, text in texts.items():
        (PACKAGES / name).write_text(text)
    (PACKAGES / "outside/image.png").write_bytes(PNG)
    root = b"""#usda 1.0
def "Root" (
    prepend references = @layers/part.usda@</Part>
)
{
    asset texture = @textures/a.png@
}
"""
    part = b'#usda 1.0\ndef "Part"\n{\n}\n'
    write_zip(
        PACKAGES / "clean.usdz",
        [("root.usda", root), ("layers/part.usda", part), ("textures/a.png", PNG)],
    )
    leaky = b"""#usda 1.0
def "Root" (
    prepend references = @outside/layer.usda@</Layer>
)
{
    asset texture = @outside/image.png@
}
"""
    write_zip(PACKAGES / "leaky.usdz", [("root.usda", leaky)])
    write_zip(
        PACKAGES / "extensions.usdz",
        [
            ("root.usda", b'#usda 1.0\ndef "Root"\n{\n}\n'),
            ("notes.txt", b"notes"),
            ("cache.pmc", b"pmc"),
            ("more.pmc", b"pmc"),
            ("sound.wav", b"RIFF"),
            ("image.avif", b"avif"),
            ("textures/.png", PNG),
        ],
    )
    inner = PACKAGES / "inner.usdz"
    write_zip(
        inner,
        [("root.usda", b'#usda 1.0\ndef "Inner"\n{\n}\n'), ("texture.png", PNG * 64)],
        deflated=("texture.png",),
    )
    write_zip(
        PACKAGES / "outer.usdz",
        [("root.usda", b'#usda 1.0\ndef "Outer"\n{\n}\n'), ("inner.usdz", inner.read_bytes())],
    )
    inner.unlink()
    write_zip(
        PACKAGES / "compressed.usdz",
        [("root.usda", b'#usda 1.0\ndef "Root"\n{\n}\n'), ("texture.png", PNG * 64)],
        aligned=False,
        deflated=("texture.png",),
    )


def package_site(stage, site, prefix):
    """A package problem's site: `@root`, or `@` and the identifier of
    another layer relative to `PACKAGES`, then the spec path when the site
    names a spec of that layer."""
    layer = site.GetLayer()
    if not layer or layer == stage.GetRootLayer():
        return site_text(stage, site)
    spec = site.GetPropertySpec() or site.GetPrimSpec()
    name = "@" + layer.identifier.replace(prefix, "")
    return name + (f"<{spec.path}>" if spec else "")


def run_package(label, names, root):
    registry = UsdValidation.ValidationRegistry()
    validators = [registry.GetOrLoadValidatorByName(name) for name in names]
    stage = Usd.Stage.Open(str(PACKAGES / root))
    # Messages name files by path: keep them relative to `PACKAGES`.
    prefix = str(PACKAGES.resolve()) + "/"
    errors = sorted(
        (
            {
                "identifier": str(error.GetIdentifier()),
                "type": str(error.GetType()).rsplit(".", 1)[-1],
                "sites": [package_site(stage, site, prefix) for site in error.GetSites()],
                "message": error.GetMessage().replace(prefix, ""),
            }
            for error in UsdValidation.ValidationContext(validators).Validate(stage)
        ),
        key=lambda e: (e["identifier"], e["message"]),
    )
    return {"case": label, "validators": names, "root": root, "errors": errors}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    write_package_fixtures()
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "cases": [run(*case) for case in CASES + PHYSICS_CASES + MEDIA_CASES],
        "package_cases": [run_package(*case) for case in PACKAGE_CASES],
    }
    text = json.dumps(result, indent=2, sort_keys=True) + "\n"
    if args.check:
        assert OUT.read_text() == text, "oracle.json is out of date"
    else:
        OUT.write_text(text)


main()

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Records OpenUSD's Sdr shader nodes.

Usage: sdr_oracle.py [--check]

Needs OpenUSD through Python `pxr`, for example `pip install usd-core==26.11`.

`shader_defs`: the nodes OpenUSD's shader-definition parser makes of
`fixtures/sdr/shaderDefs.usda`. Each root shader's discovery results
(`UsdShade.ShaderDefUtils.GetDiscoveryResults`) are added to the registry
and parsed, and every node is recorded with every property: types, the
USD type each maps to, defaults in both forms, connectability, UI
metadata, options, hints and the legacy metadata maps. Shaders with no
discovery results are listed by name.

A default is written as its type and value. Python reads tokens as
strings, so a token and a string are both `string`, and token and string
arrays both `TextArray`. URIs are written as their last path segment.

`builtins`: the nodes a stock install registers from the `usdShaders`
plugin (`shaderDefs.usda`) and the `usdLux` plugin, in identifier order.
The deprecated `usdHydra` nodes (`HwUvTexture_1`, …) are left out.

`tests/conformance/sdr.rs` compares everything.
"""
import argparse
import json
import pathlib

from pxr import Sdf, Sdr, Tf, Usd, UsdShade

HERE = pathlib.Path(__file__).resolve().parents[1] / "fixtures" / "sdr"


def encode(value):
    if value is None:
        return None
    if isinstance(value, bool):
        return {"bool": value}
    if isinstance(value, int):
        return {"int": value}
    if isinstance(value, float):
        return {"float": value}
    if isinstance(value, str):
        return {"string": value}
    if isinstance(value, Sdf.AssetPath):
        return {"asset": value.path}
    kind = type(value).__name__
    if kind.endswith("Array"):
        if kind in ("TokenArray", "StringArray"):
            kind = "TextArray"
        return {kind: [encode(item) for item in value]}
    if kind.startswith("Vec"):
        return {kind: list(value)}
    if kind.startswith("Matrix"):
        return {kind: [list(row) for row in value]}
    raise TypeError(f"no encoding for {kind}")


def tail(uri):
    return uri.replace("\\", "/").split("/")[-1]


def node_record(node):
    properties = []
    for get, names in ((node.GetShaderInput, node.GetShaderInputNames()),
                       (node.GetShaderOutput, node.GetShaderOutputNames())):
        for name in names:
            prop = get(name)
            sdf = prop.GetTypeAsSdfType()
            properties.append({
                "name": prop.GetName(),
                "output": prop.IsOutput(),
                "type": prop.GetType(),
                "arraySize": prop.GetArraySize(),
                "tupleSize": prop.GetTupleSize(),
                "isArray": prop.IsArray(),
                "isDynamicArray": prop.IsDynamicArray(),
                "sdfType": str(sdf.GetSdfType()),
                "hasSdfType": sdf.HasSdfType(),
                "default": encode(prop.GetDefaultValue()),
                "sdfDefault": encode(prop.GetDefaultValueAsSdfType()),
                "connectable": prop.IsConnectable(),
                "label": prop.GetLabel(),
                "help": prop.GetHelp(),
                "page": prop.GetPage(),
                "widget": prop.GetWidget(),
                "hints": dict(prop.GetHints()),
                "options": [[name, value] for name, value in prop.GetOptions()],
                "implementationName": prop.GetImplementationName(),
                "isVStruct": prop.IsVStruct(),
                "isAssetIdentifier": prop.IsAssetIdentifier(),
                "isDefaultInput": prop.IsDefaultInput(),
                "validConnectionTypes": list(prop.GetValidConnectionTypes()),
                "metadata": dict(prop.GetMetadata()),
            })
    default_input = node.GetDefaultInput()
    version = node.GetShaderVersion()
    return {
        "identifier": node.GetIdentifier(),
        "name": node.GetName(),
        "function": node.GetFunction(),
        "shadingSystem": node.GetShadingSystem(),
        "version": [version.GetMajor(), version.GetMinor()] if version else None,
        "versionIsDefault": version.IsDefault(),
        "context": node.GetContext(),
        "domain": node.GetDomain(),
        "subdomain": node.GetSubdomain(),
        "role": node.GetRole(),
        "label": node.GetLabel(),
        "category": node.GetCategory(),
        "help": node.GetHelp(),
        "departments": list(node.GetDepartments()),
        "pages": list(node.GetPages()),
        "openPages": list(node.GetOpenPages()),
        "primvars": list(node.GetPrimvars()),
        "additionalPrimvarProperties": list(node.GetAdditionalPrimvarProperties()),
        "implementationName": node.GetImplementationName(),
        "assetIdentifierInputNames": list(node.GetAssetIdentifierInputNames()),
        "defaultInput": default_input.GetName() if default_input else None,
        "vstructNames": sorted(node.GetAllVstructNames()),
        "metadata": dict(node.GetMetadata()),
        "definitionUri": tail(node.GetResolvedDefinitionURI()),
        "implementationUri": tail(node.GetResolvedImplementationURI()),
        "properties": properties,
    }


def builtins():
    registry = Sdr.Registry()
    nodes = []
    for identifier in sorted(registry.GetShaderNodeIdentifiers(
            "", Sdr.VersionFilterAllVersions)):
        for node in registry.GetShaderNodesByIdentifier(identifier):
            usd_shaders = "/usdShaders/" in node.GetResolvedDefinitionURI()
            if usd_shaders or node.GetShadingSystem() == "USD":
                nodes.append(node_record(node))
    return nodes


def shader_defs():
    path = HERE / "shaderDefs.usda"
    stage = Usd.Stage.Open(str(path))
    registry = Sdr.Registry()
    nodes = []
    without = []
    for prim in stage.GetPseudoRoot().GetChildren():
        shader = UsdShade.Shader(prim)
        if not shader:
            continue
        results = UsdShade.ShaderDefUtils.GetDiscoveryResults(shader, str(path))
        if not results:
            without.append(prim.GetName())
        for result in results:
            registry.AddDiscoveryResult(result)
            record = {"errors": []}
            try:
                node = registry.GetShaderNodeByIdentifierAndType(
                    result.identifier, result.sourceType)
            except Tf.ErrorException as error:
                # A property of an unsupported type is a runtime error, but
                # the node is still parsed and cached.
                record["errors"].append(str(error).strip().split(" : ")[-1])
                node = registry.GetShaderNodeByIdentifierAndType(
                    result.identifier, result.sourceType)
            record.update(node_record(node))
            nodes.append(record)
    return {"nodes": nodes, "without_nodes": without}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "builtins": builtins(),
        "shader_defs": shader_defs(),
    }
    text = json.dumps(result, indent=1, sort_keys=True) + "\n"
    output = HERE / "oracle.json"
    if args.check:
        assert output.read_text() == text, "oracle.json is out of date"
    else:
        output.write_text(text)


main()

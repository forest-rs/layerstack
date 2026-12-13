// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// An editor's validation pass: list the validators, run them, show each
// problem where it is, and apply the fix a problem offers.
import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { LayerstackError, fixValidationProblem, loadLayerstack } from "../dist/index.js";
import type { Layerstack } from "../dist/index.js";

const layerstack: Layerstack = await loadLayerstack();
const text = new TextEncoder();

/** A mesh nested in a mesh, and a prim bound to a material without `MaterialBindingAPI`. */
const scene = `#usda 1.0
(
    upAxis = "Z"
)
def Material "Look" {
}
def Mesh "Rock" {
    def Cube "Pebble" {
    }
}
def Xform "Lamp" {
    rel material:binding = </Look>
}
`;

const BINDING = "usdShadeValidators:MaterialBindingApiAppliedValidator";

describe("validation", () => {
  it("lists OpenUSD's validators with their keywords, schema types and fixers", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: text.encode(scene) });
    const validators = stage.validators();
    const binding = validators.find((v) => v.identifier === BINDING);
    assert.deepEqual(binding?.fixers, [
      {
        name: "ApplyMaterialBindingAPI",
        description: "Applies the MaterialBindingAPI to the prim.",
        code: "MissingMaterialBindingAPI",
        keywords: [],
      },
    ]);
    const nested = validators.find((v) => v.identifier === "usdGeomValidators:EncapsulationChecker");
    assert.deepEqual(nested?.schemaTypes, ["Boundable"]);
    assert.equal(nested?.domain, "prim");
    assert.ok(nested?.keywords.includes("UsdGeomValidators"));
  });

  it("reports problems by validator, code, severity and site", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: text.encode(scene) });
    const report = stage.validate({ keywords: ["UsdGeomValidators"] });
    assert.equal(report.valid, false);
    assert.deepEqual(
      report.problems.map((p) => [p.identifier, p.severity, p.site.prim]),
      [
        ["usdGeomValidators:StageMetadataChecker.MissingMetersPerUnitMetadata", "error", null],
        ["usdGeomValidators:EncapsulationChecker.InvalidNestedGprims", "error", "/Rock/Pebble"],
      ],
    );
    const nested = report.problems[1];
    assert.equal(nested?.site.layer, stage.root);
    assert.equal(nested?.site.spec, "/Rock/Pebble");
    assert.match(nested?.message ?? "", /Gprim/);
  });

  it("locates invalid indices through a reference and a stronger declaration", () => {
    const bytes = text.encode(`#usda 1.0
def Mesh "Source" {
    point3f[] points = [(0,0,0), (1,0,0), (0,1,0)]
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0,1,9]
}
def "Placed" (references = </Source>) {
    int[] faceVertexIndices
}
`);
    using stage = layerstack.open({ identifier: "scene.usda", bytes });
    const report = stage.validate({ validators: ["MeshTopology"], prim: "/Placed" });
    const [problem] = report.problems;
    assert.equal(problem?.site.property, "/Placed.faceVertexIndices");
    assert.equal(problem?.site.spec, "/Source.faceVertexIndices");
    assert.equal(problem?.related[0]?.spec, "/Source.points");
  });

  it("applies the fixer a problem offers", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: text.encode(scene) });
    const [problem] = stage.validate({ validators: [BINDING] }).problems;
    assert.ok(problem);
    assert.equal(problem.code, "MissingMaterialBindingAPI");
    assert.deepEqual(problem.fixers, ["ApplyMaterialBindingAPI"]);
    const receipt = stage.apply([fixValidationProblem(problem, "ApplyMaterialBindingAPI")]);
    assert.deepEqual(stage.validate({ validators: [BINDING] }), { valid: true, problems: [], failures: [] });
    receipt.undo();
    assert.equal(stage.validate({ validators: [BINDING], prim: "/Lamp" }).problems.length, 1);
  });

  it("validates the default time and a stage time in one request", () => {
    const mesh = `#usda 1.0
def Mesh "M"
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 7]
    int[] faceVertexIndices.timeSamples = {
        2: [0, 1, 8],
    }
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
}
`;
    using stage = layerstack.open({ identifier: "mesh.usda", bytes: text.encode(mesh) });
    const report = stage.validate({ validators: ["layerstack:MeshTopology"], times: [null, 2] });
    assert.deepEqual(
      report.problems.map((p) => [p.site.prim, p.time]),
      [
        ["/M", null],
        ["/M", 2],
      ],
    );
  });

  it("waits for the files a package validator needs, then reports the missing ones", () => {
    using stage = layerstack.open({
      identifier: "scene.usda",
      bytes: text.encode(`#usda 1.0\ndef "Root" (\n    references = @part.usda@\n)\n{\n}\n`),
    });
    const waiting = stage.validate({ validators: ["MissingReferenceValidator"] });
    assert.equal(waiting.valid, false);
    assert.deepEqual(waiting.problems, []);
    assert.deepEqual(
      waiting.failures.map((f) => [f.validator, f.code]),
      [["usdUtilsValidators:MissingReferenceValidator", "DependencyUnavailable"]],
    );
    stage.supply("part.usda", null);
    const report = stage.validate({ validators: ["MissingReferenceValidator"] });
    assert.deepEqual(report.failures, []);
    const [problem, ...rest] = report.problems;
    assert.deepEqual(rest, []);
    assert.equal(problem?.identifier, "usdUtilsValidators:MissingReferenceValidator.UnresolvableDependency");
    assert.ok(problem?.message.endsWith("Found unresolvable external dependency 'part.usda'."), problem?.message);
  });

  it("names what it cannot run", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: text.encode(scene) });
    assert.throws(
      () => stage.validate({ validators: ["nothing:Here"] }),
      (error: unknown) => error instanceof LayerstackError && error.code === "validation.unknown_validator",
    );
    assert.throws(
      () =>
        stage.apply([
          {
            type: "fixValidationProblem",
            path: "/Rock",
            validator: BINDING,
            code: "MissingMaterialBindingAPI",
            fixer: "ApplyMaterialBindingAPI",
          },
        ]),
      (error: unknown) => error instanceof LayerstackError && error.code === "validation.no_problem",
    );
  });
  it("checks shaders against the caller's shader nodes, once their sources are registered", () => {
    const shaders = `#usda 1.0
def Shader "Preview" {
    uniform token info:id = "UsdPreviewSurface"
    float3 inputs:diffuseColor = (1, 1, 1)
}
def Shader "Ramp" {
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @./defs.usda@
    uniform token info:glslfx:sourceAsset:subIdentifier = "Ramp"
    float inputs:steps = 2
}
`;
    const definitions = `#usda 1.0
def Shader "Ramp" {
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @./ramp.glslfx@
    int inputs:steps = 4
}
`;
    const SDR = "usdShadeValidators:ShaderSdrCompliance";
    using stage = layerstack.open({ identifier: "/looks/shaders.usda", bytes: text.encode(shaders) });
    const issues = (report: ReturnType<typeof stage.validate>) =>
      report.problems.map((p) => [p.code, p.site.prim, p.site.property]);

    // Without a registry, a stock OpenUSD install's nodes: the identifier is
    // checked, the source cannot be, and the problem names it.
    const stock = stage.validate({ validators: [SDR] });
    assert.deepEqual(issues(stock), [
      ["MismatchedPropertyType", "/Preview", "/Preview.inputs:diffuseColor"],
      ["UnregisteredShaderSource", "/Ramp", "/Ramp.info:glslfx:sourceAsset"],
    ]);
    assert.equal(stock.problems[0]?.shaderSource, null);
    const named = stock.problems[1]?.shaderSource;
    assert.equal(named?.kind === "sourceAsset" && named.anchoredIdentifier, "/looks/defs.usda");

    // The host lists every source, parses each and registers its node.
    using registry = layerstack.createShaderNodeRegistry();
    registry.registerOpenUsd();
    const requests = stage.shaderSourceRequests();
    assert.deepEqual(
      requests.map((r) => [r.shader, r.sourceType, r.request.kind === "sourceAsset" && r.request.anchoredIdentifier]),
      [["/Ramp", "glslfx", "/looks/defs.usda"]],
    );
    const [ramp] = requests;
    if (ramp?.request.kind !== "sourceAsset") assert.fail();
    using assetStage = layerstack.open({ identifier: ramp.request.anchoredIdentifier!, bytes: text.encode(definitions) });
    assert.equal(registry.registerShaderDefinitionFor(ramp.request, assetStage).node?.identifier, "Ramp");
    assert.deepEqual(issues(stage.validate({ validators: [SDR], shaderNodes: registry })), [
      ["MismatchedPropertyType", "/Preview", "/Preview.inputs:diffuseColor"],
      ["MismatchedPropertyType", "/Ramp", "/Ramp.inputs:steps"],
    ]);
    // The run reads the registry where it lives: a source removed from it
    // is unregistered for the next run.
    assert.equal(registry.removeSource(ramp.request)?.identifier, "Ramp");
    assert.deepEqual(issues(stage.validate({ validators: [SDR], shaderNodes: registry })), [
      ["MismatchedPropertyType", "/Preview", "/Preview.inputs:diffuseColor"],
      ["UnregisteredShaderSource", "/Ramp", "/Ramp.info:glslfx:sourceAsset"],
    ]);
  });
});

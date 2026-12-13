// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// The traces a renderer takes through materials: each mesh's bound
// material (subsets included), its shader network's inputs and their
// sources, and the coordinate systems a shader may name.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import { ArrayCopy, LayerstackError, Material, Shader, loadLayerstack } from "../dist/index.js";
import type { Edit, Layerstack, Stage } from "../dist/index.js";
import { createBindings } from "../wasm/layerstack.js";
import { mockSource } from "./fixtures.ts";

const layerstack: Layerstack = await loadLayerstack();
const text = new TextEncoder();

async function freshLayerstack(): Promise<Layerstack> {
  const glue = createBindings();
  const { memory } = await glue.init({ module_or_path: readFileSync(new URL("../wasm/layerstack_bg.wasm", import.meta.url)) });
  return loadLayerstack({ ...glue, memory });
}

/** A rock bound to stone through its parent, a moss face subset, a lamp bound to nothing that exists, and a projector space. */
export const shaded = `#usda 1.0
def Xform "World" (
    prepend apiSchemas = ["MaterialBindingAPI", "CoordSysAPI:paint"]
) {
    rel material:binding = </Looks/Stone>
    rel coordSys:paint:binding = </World/Projector>
    def Xform "Projector" {
    }
    def Mesh "Rock" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {
        int[] faceVertexCounts = [4, 4]
        int[] faceVertexIndices = [0, 1, 2, 3, 3, 2, 4, 5]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (1, 2, 0), (0, 2, 0)]
        uniform token subsetFamily:materialBind:familyType = "partition"
        def GeomSubset "Top" (
            prepend apiSchemas = ["MaterialBindingAPI"]
        ) {
            uniform token elementType = "face"
            uniform token familyName = "materialBind"
            int[] indices = [1]
            rel material:binding = </Looks/Moss>
        }
    }
    def Mesh "Lamp" {
        rel material:binding = </Looks/Missing>
    }
}
def Scope "Looks" {
    def Material "Stone" {
        token outputs:surface.connect = </Looks/Stone/Surface.outputs:surface>
        def Shader "Surface" (
            sdrMetadata = {
                string role = "surface"
            }
        ) {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </Looks/Stone/Texture.outputs:rgb>
            float inputs:roughness = 0.75 (
                sdrMetadata = {
                    string page = "basic"
                }
            )
            token outputs:surface
        }
        def Shader "Texture" {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @stone.png@
            float3 outputs:rgb
        }
    }
    def Material "Moss" (
        specializes = </Looks/Stone>
    ) {
    }
}
`;

export function openShaded(source = shaded, editLayer: "root" | "session" = "root"): Stage {
  return layerstack.open({ identifier: "scene.usda", bytes: text.encode(source) }, { editLayer });
}

const decoder = new TextDecoder();

/** Runs `f` and returns the `LayerstackError` it throws. */
function failure(f: () => unknown): LayerstackError {
  try {
    f();
  } catch (error) {
    assert.ok(error instanceof LayerstackError, `expected a LayerstackError, got ${String(error)}`);
    return error;
  }
  assert.fail("expected a LayerstackError");
}

describe("a renderer resolving materials", () => {
  it("finds each mesh's bound material, inherited, legacy or missing", () => {
    using stage = openShaded();
    const [rock, lamp] = stage.boundMaterials(["/World/Rock", "/World/Lamp"]);
    assert.deepEqual(rock, {
      material: "/Looks/Stone",
      target: "/Looks/Stone",
      relationship: "/World.material:binding",
      kind: "direct",
      collection: null,
      strength: "weakerThanDescendants",
      purpose: "",
      withoutBindingApi: false,
    });
    // A binding to a path where no material is: nothing to shade with, and
    // the binding still says where it came from.
    assert.equal(lamp?.material, null);
    assert.equal(lamp?.target, "/Looks/Missing");
    assert.equal(lamp?.withoutBindingApi, true);
    assert.equal(stage.prim("/World/Rock")?.boundMaterial({ purpose: "preview" })?.purpose, "");
    assert.equal(stage.prim("/Looks")?.boundMaterial(), null);
    const error = failure(() => stage.boundMaterials(["/World/Gone"]));
    assert.equal(error.code, "prim.not_found");
    assert.equal(error.path, "/World/Gone");
  });

  it("draws a mesh by its material subsets, with the family's problems beside them", () => {
    using stage = openShaded();
    const subsets = stage.prim("/World/Rock")!.materialSubsets();
    assert.equal(subsets.familyType, "partition");
    assert.equal(subsets.fallback?.material, "/Looks/Stone");
    assert.equal(subsets.subsets.length, 1);
    const [top] = subsets.subsets;
    assert.equal(top?.path, "/World/Rock/Top");
    assert.equal(top?.binding?.material, "/Looks/Moss");
    assert.ok(top?.indices.view() instanceof Int32Array);
    assert.deepEqual([...(top?.indices.copy() as Int32Array)], [1]);
    top?.indices.release();
    assert.deepEqual(
      subsets.problems.map(({ prim, kind, time }) => ({ prim, kind, time })),
      [{ prim: "/World/Rock", kind: "incompletePartition", time: null }],
    );
    const error = failure(() => stage.prim("/World")!.materialSubsets());
    assert.equal(error.code, "subset.geometry");
    assert.match(error.message, /\/World is not a mesh/);
  });

  it("keeps a failed context's diagnostics when a universal shader resolves through a graph", () => {
    using stage = openShaded(readFileSync(new URL("../../../bindings/tests/shading.usda", import.meta.url), "utf8"));
    const surface = stage.material("/Glaze")!.surface(["preview"]);
    assert.equal(surface.shader, "/Glaze/Graph/Surface");
    assert.equal(surface.context, "");
    assert.deepEqual(surface.issues, [{ kind: "invalidTarget", at: "/Glaze/Missing.outputs:surface" }]);
    assert.deepEqual(surface.sources[0]?.chain, [
      "/Glaze.outputs:surface",
      "/Glaze/Graph.outputs:out",
      "/Glaze/Graph/Surface.outputs:surface",
    ]);
    assert.equal(stage.material("/Empty")!.surface().context, null);
    assert.deepEqual(stage.material("/Glaze")!.surface().issues, []);
  });

  it("walks a material's network to its inputs' values and sources", () => {
    using stage = openShaded();
    const material = stage.material("/Looks/Moss");
    assert.ok(material instanceof Material);
    assert.equal(material.baseMaterial, "/Looks/Stone");
    const surface = material.surface();
    assert.equal(surface.shader, "/Looks/Moss/Surface");
    assert.equal(surface.context, "");
    assert.equal(stage.material("/World/Rock"), null);

    const shader = stage.shader("/Looks/Stone/Surface");
    assert.ok(shader instanceof Shader);
    assert.equal(shader.id, "UsdPreviewSurface");
    assert.equal(shader.implementationSource, "id");
    assert.deepEqual([...shader.sdrMetadata], [["role", "surface"]]);
    assert.deepEqual(
      shader.inputs().map((input) => [input.name, input.typeName, input.connections]),
      [
        ["diffuseColor", "color3f", ["/Looks/Stone/Texture.outputs:rgb"]],
        ["roughness", "float", []],
      ],
    );
    const roughness = shader.input("roughness")!;
    assert.deepEqual([...roughness.sdrMetadata], [["page", "basic"]]);
    assert.deepEqual(roughness.get(), { kind: "scalar", type: "float", value: 0.75 });
    // Unconnected: its own value is its source.
    assert.deepEqual(roughness.valueSources().sources, [
      { attribute: roughness.path, kind: "authoredValue", chain: [roughness.path] },
    ]);
    const diffuse = shader.input("diffuseColor")!;
    assert.equal(diffuse.get(), null);
    assert.deepEqual(
      diffuse.valueSources().sources.map(({ attribute, kind }) => [attribute, kind]),
      [["/Looks/Stone/Texture.outputs:rgb", "shaderOutput"]],
    );
    assert.equal(shader.input("glow"), null);
    assert.equal(stage.port("/Looks/Stone/Surface.info:id"), null);
    assert.deepEqual(
      stage.prim("/Looks/Stone/Texture")!.outputs().map((output) => output.path),
      ["/Looks/Stone/Texture.outputs:rgb"],
    );
    assert.equal(failure(() => material.terminal("glow" as "surface")).code, "argument.invalid");
  });

  it("reads geometry subsets and coordinate systems", () => {
    using stage = openShaded();
    const rock = stage.prim("/World/Rock")!;
    const [top] = rock.geomSubsets({ elementType: "face" });
    assert.equal(top?.path, "/World/Rock/Top");
    assert.equal(top?.familyName, "materialBind");
    assert.deepEqual([...(top?.indices?.copy() as Int32Array)], [1]);
    assert.deepEqual(rock.geomSubsets({ familyName: "other" }), []);
    assert.equal(rock.subsetFamilyType("materialBind"), "partition");
    assert.equal(rock.validateSubsetFamily("materialBind", "face", { time: 0 })[0]?.kind, "incompletePartition");
    assert.equal(failure(() => rock.geomSubsets({ elementType: "corner" as "face" })).code, "argument.invalid");
    assert.deepEqual(rock.coordSysBindings(), [
      { name: "paint", relationship: "/World.coordSys:paint:binding", target: "/World/Projector", form: "multiApply" },
    ]);
    assert.deepEqual(rock.coordSysBindings({ inherited: false }), []);
  });

  it("reads coordinate systems older assets bind without CoordSysAPI", () => {
    using stage = openShaded(`#usda 1.0
def Xform "World" {
    rel coordSys:paint = </World/Projector>
    def Xform "Projector" {
    }
    def Mesh "Rock" {
    }
    def Xform "Both" (
        prepend apiSchemas = ["CoordSysAPI:paint"]
    ) {
        rel coordSys:other = </World>
        rel coordSys:paint:binding = </World/Projector>
    }
}
`);
    const rock = stage.prim("/World/Rock")!;
    assert.deepEqual(rock.coordSysBindings(), [
      { name: "paint", relationship: "/World.coordSys:paint", target: "/World/Projector", form: "nonApplied" },
    ]);
    assert.deepEqual(rock.coordSysBindings({ mode: "multiApply" }), []);
    const both = stage.prim("/World/Both")!;
    assert.deepEqual(both.coordSysBindings({ inherited: false }), [
      { name: "paint", relationship: "/World/Both.coordSys:paint:binding", target: "/World/Projector", form: "multiApply" },
    ]);
    assert.deepEqual(both.coordSysBindings({ inherited: false, mode: "nonApplied" }), [
      { name: "other", relationship: "/World/Both.coordSys:other", target: "/World", form: "nonApplied" },
      { name: "binding", relationship: "/World/Both.coordSys:paint:binding", target: "/World/Projector", form: "nonApplied" },
    ]);
    assert.equal(failure(() => rock.coordSysBindings({ mode: "warn" as "fallback" })).code, "argument.invalid");
  });
});

describe("an editor authoring materials", () => {
  /** A new clay material with a surface shader, bound to the lamp and to a new subset of the rock, in one undoable apply. */
  const newMaterial: Edit[] = [
    { type: "definePrim", path: "/Looks/Clay", typeName: "Material" },
    { type: "definePrim", path: "/Looks/Clay/Surface", typeName: "Shader" },
    { type: "setShaderInput", path: "/Looks/Clay/Surface.inputs:roughness", value: { type: "float", value: 0.25 } },
    {
      type: "connectToSource",
      path: "/Looks/Clay.outputs:surface",
      source: "/Looks/Clay/Surface.outputs:surface",
      typeName: "token",
    },
    { type: "setSdrMetadata", path: "/Looks/Clay/Surface", key: "role", value: "surface" },
    { type: "setBaseMaterial", path: "/Looks/Clay", base: "/Looks/Stone" },
    { type: "bindMaterial", path: "/World/Lamp", material: "/Looks/Clay", strength: "strongerThanDescendants" },
    { type: "createMaterialSubset", path: "/World/Rock", name: "Bottom", indices: [0] },
    { type: "bindMaterial", path: "/World/Rock/Bottom", material: "/Looks/Clay" },
    { type: "bindCoordSys", path: "/World/Rock", name: "decal", target: "/World/Projector" },
  ];

  it("builds, binds and undoes a material through the session layer", () => {
    using stage = openShaded(shaded, "session");
    const session = stage.editLayer!;
    const before = decoder.decode(stage.exportLayer(session, "usda"));
    const heard: string[][] = [];
    stage.onChange((changes) => heard.push([...changes.resynced]));
    const receipt = stage.apply(newMaterial);
    assert.equal(receipt.target.layer, session);
    assert.ok(heard.length > 0, "listeners hear the edits");

    assert.equal(stage.prim("/World/Lamp")!.boundMaterial()?.material, "/Looks/Clay");
    assert.equal(stage.prim("/World/Lamp")!.boundMaterial()?.strength, "strongerThanDescendants");
    const subsets = stage.prim("/World/Rock")!.materialSubsets();
    assert.deepEqual(
      subsets.subsets.map(({ path, binding }) => [path, binding?.material]),
      [
        ["/World/Rock/Top", "/Looks/Moss"],
        ["/World/Rock/Bottom", "/Looks/Clay"],
      ],
    );
    assert.deepEqual(subsets.problems, [], "the bottom face completes the partition");
    const clay = stage.material("/Looks/Clay")!;
    assert.equal(clay.baseMaterial, "/Looks/Stone");
    assert.equal(clay.surface().shader, "/Looks/Clay/Surface");
    const surface = stage.shader("/Looks/Clay/Surface")!;
    assert.equal(surface.sdrMetadata.get("role"), "surface");
    assert.deepEqual(surface.input("roughness")?.get(), { kind: "scalar", type: "float", value: 0.25 });
    assert.deepEqual(
      stage.prim("/World/Rock")!.coordSysBindings({ inherited: false }).map(({ name }) => name),
      ["decal"],
    );

    const redo = receipt.undo();
    assert.equal(decoder.decode(stage.exportLayer(session, "usda")), before);
    assert.equal(stage.material("/Looks/Clay"), null);
    redo.undo();
    assert.equal(stage.prim("/World/Lamp")!.boundMaterial()?.material, "/Looks/Clay");
  });

  it("connects, disconnects and unbinds", () => {
    using stage = openShaded();
    stage.apply([
      { type: "disconnectSource", path: "/Looks/Stone/Surface.inputs:diffuseColor" },
      { type: "unbindMaterial", path: "/World/Rock/Top" },
      { type: "setSubsetFamilyType", path: "/World/Rock", familyName: "materialBind", familyType: "nonOverlapping" },
      { type: "blockCoordSys", path: "/World/Rock", name: "paint" },
      // Any existing prim binds, whatever its type, as in OpenUSD.
      { type: "bindMaterial", path: "/World/Lamp", material: "/World/Projector" },
    ]);
    const lamp = stage.prim("/World/Lamp")!.boundMaterial();
    assert.equal(lamp?.material, null, "a prim that is not a material resolves none");
    assert.equal(lamp?.target, "/World/Projector");
    assert.deepEqual(stage.port("/Looks/Stone/Surface.inputs:diffuseColor")?.connections, []);
    assert.equal(stage.prim("/World/Rock/Top")!.boundMaterial()?.material, "/Looks/Stone");
    assert.equal(stage.prim("/World/Rock")!.subsetFamilyType("materialBind"), "nonOverlapping");
    assert.deepEqual(stage.relationship("/World/Rock.coordSys:paint:binding")?.targets(), []);
    stage.apply([
      {
        type: "connectToSource",
        path: "/Looks/Stone/Surface.inputs:diffuseColor",
        source: "/Looks/Stone/Texture.outputs:rgb",
        position: "append",
      },
      { type: "setSdrMetadata", path: "/Looks/Stone/Surface.inputs:roughness", key: "page", value: null },
      {
        type: "createGeomSubset",
        path: "/World/Rock",
        name: "Corners",
        elementType: "point",
        indices: new Int32Array([0, 5]),
        familyName: "pins",
        familyType: "nonOverlapping",
      },
    ]);
    assert.deepEqual(stage.port("/Looks/Stone/Surface.inputs:diffuseColor")?.connections, [
      "/Looks/Stone/Texture.outputs:rgb",
    ]);
    assert.equal(stage.port("/Looks/Stone/Surface.inputs:roughness")?.sdrMetadata.size, 0);
    const [corners] = stage.prim("/World/Rock")!.geomSubsets({ familyName: "pins" });
    assert.deepEqual([...(corners?.indices?.copy() as Int32Array)], [0, 5]);
    assert.equal(stage.prim("/World/Rock")!.subsetFamilyType("pins"), "nonOverlapping");
  });

  it("sees, in one apply, the attributes earlier edits create, generic or shading", () => {
    const texture = "/Looks/Stone/Texture";
    const surface = "/Looks/Stone/Surface";
    const specular = `${surface}.inputs:specularColor`;
    const white: Edit = { type: "setShaderInput", path: specular, value: { type: "color3f", value: [1, 1, 1] } };
    const batches: Record<string, Edit[]> = {
      "createAttribute, then a connection to it": [
        { type: "createAttribute", path: `${texture}.outputs:a`, typeName: "float" },
        { type: "connectToSource", path: `${surface}.inputs:roughness`, source: `${texture}.outputs:a` },
      ],
      "a connection, then createAttribute of its source": [
        { type: "connectToSource", path: `${surface}.inputs:roughness`, source: `${texture}.outputs:a` },
        { type: "createAttribute", path: `${texture}.outputs:a`, typeName: "float" },
      ],
      "createAttribute, then a connection from it": [
        { type: "createAttribute", path: specular, typeName: "color3f" },
        { type: "connectToSource", path: specular, source: `${texture}.outputs:rgb` },
      ],
      "a connection creating its input, then createAttribute of it": [
        { type: "connectToSource", path: specular, source: `${texture}.outputs:rgb`, typeName: "color3f" },
        { type: "createAttribute", path: specular, typeName: "float" },
      ],
      "createAttribute, then setValue": [
        { type: "createAttribute", path: specular, typeName: "color3f" },
        { type: "setValue", path: specular, value: { type: "color3f", value: [1, 1, 1] } },
      ],
      "a new shader, then a connection to its new output": [
        { type: "definePrim", path: "/Looks/Stone/Noise", typeName: "Shader" },
        { type: "connectToSource", path: `${surface}.inputs:roughness`, source: "/Looks/Stone/Noise.outputs:a" },
      ],
      "createAttribute, then addConnection": [
        { type: "createAttribute", path: specular, typeName: "color3f" },
        { type: "addConnection", path: specular, source: `${texture}.outputs:rgb` },
      ],
      "a connection creating its input, then addConnection": [
        { type: "connectToSource", path: specular, source: `${texture}.outputs:rgb`, typeName: "color3f" },
        { type: "addConnection", path: specular, source: `${texture}.outputs:a` },
      ],
      "setShaderInput, then a connection": [
        white,
        { type: "connectToSource", path: specular, source: `${texture}.outputs:rgb` },
      ],
      "setShaderInput, then createAttribute": [white, { type: "createAttribute", path: specular, typeName: "color3f" }],
      "createAttribute, then setShaderInput": [{ type: "createAttribute", path: specular, typeName: "color3f" }, white],
      "createAttribute, then sdrMetadata": [
        { type: "createAttribute", path: specular, typeName: "color3f" },
        { type: "setSdrMetadata", path: specular, key: "page", value: "basic" },
      ],
      "setMetadata, then a connection": [
        { type: "setMetadata", path: `${texture}.outputs:rgb`, key: "documentation", value: { type: "string", value: "colour" } },
        { type: "connectToSource", path: specular, source: `${texture}.outputs:rgb`, typeName: "color3f" },
      ],
    };
    for (const editLayer of ["root", "session"] as const) {
      for (const [name, edits] of Object.entries(batches)) {
        using stage = openShaded(shaded, editLayer);
        const layer = stage.editLayer!;
        const before = decoder.decode(stage.exportLayer(layer, "usda"));
        const receipt = stage.apply(edits);
        receipt.undo();
        assert.equal(decoder.decode(stage.exportLayer(layer, "usda")), before, `${name} undoes`);
      }
    }

    using stage = openShaded();
    stage.apply(batches["a connection, then createAttribute of its source"]!);
    assert.deepEqual(stage.port(`${surface}.inputs:roughness`)?.connections, [`${texture}.outputs:a`]);
    assert.equal(stage.attribute(`${texture}.outputs:a`)?.typeName, "float", "created once, with the input's type");
    stage.apply(batches["a connection creating its input, then createAttribute of it"]!);
    assert.equal(
      stage.attribute(specular)?.typeName,
      "color3f",
      "createAttribute keeps the spec the connection created, as UsdPrim::CreateAttribute keeps one",
    );
    stage.apply(batches["a connection creating its input, then addConnection"]!);
    assert.deepEqual(stage.port(specular)?.connections, [`${texture}.outputs:rgb`, `${texture}.outputs:a`]);

    // A connection edit of a property an earlier edit makes a relationship is still refused.
    const refused = failure(() =>
      stage.apply([
        { type: "setTargets", path: `${surface}.inputs:link`, targets: [texture] },
        { type: "addConnection", path: `${surface}.inputs:link`, source: `${texture}.outputs:rgb` },
      ]),
    );
    assert.equal(refused.edit, 1);
    assert.equal(refused.code, "edit.rejected.undeclared_type");
  });

  it("refuses invalid edits with their codes, naming the edit, and changes nothing", () => {
    using stage = openShaded();
    const before = decoder.decode(stage.exportLayer(stage.root, "usda"));
    const refused = (edit: Edit): LayerstackError => {
      const error = failure(() => stage.apply([{ type: "setActive", path: "/World/Projector", active: false }, edit]));
      assert.equal(error.edit, 1, error.message);
      return error;
    };
    const missing = refused({ type: "bindMaterial", path: "/World/Rock", material: "/Looks/Missing" });
    assert.equal(missing.code, "material.not_found");
    assert.equal(missing.path, "/World/Rock");
    assert.match(missing.message, /no prim is at the material path \/Looks\/Missing/);
    const unconnected = refused({
      type: "connectToSource",
      path: "/Looks/Stone/Surface.inputs:metallic",
      source: "/Looks/Stone/Texture.outputs:rgb",
    });
    assert.equal(unconnected.code, "shading.no_port");
    assert.equal(refused({ type: "disconnectSource", path: "/Looks/Stone/Surface.inputs:metallic" }).code, "shading.no_port");
    assert.equal(
      refused({ type: "setShaderInput", path: "/Looks/Stone/Surface.inputs:roughness", value: { type: "double", value: 1 } }).code,
      "shading.type_mismatch",
    );
    assert.equal(refused({ type: "setBaseMaterial", path: "/World/Rock", base: "/Looks/Stone" }).code, "material.not_material");
    assert.equal(refused({ type: "createMaterialSubset", path: "/World/Rock", name: "Far", indices: [7] }).code, "subset.indices");
    assert.equal(refused({ type: "clearCoordSys", path: "/World/Rock", name: "decal" }).code, "coord_sys.no_binding");
    assert.equal(refused({ type: "setSdrMetadata", path: "/Looks/Stone", key: "role", value: "x" }).code, "shading.not_shader");
    assert.equal(
      refused({ type: "bindMaterial", path: "/World/Rock", material: "/Looks/Stone", strength: "strongest" as "weakerThanDescendants" }).code,
      "argument.invalid",
    );
    assert.equal(
      refused({ type: "createGeomSubset", path: "/World/Rock", name: "Big", elementType: "face", indices: [2 ** 40] }).code,
      "argument.invalid",
    );
    assert.equal(decoder.decode(stage.exportLayer(stage.root, "usda")), before);
  });

  it("binds a material inside a referenced asset through the reference's edit target", async () => {
    using stage = layerstack.open({
      identifier: "scene.usda",
      bytes: text.encode(`#usda 1.0
def Xform "World" {
    def "Robot" (
        prepend references = @./robot.usda@</Robot>
    ) {
    }
}
`),
    });
    await stage.resolve(
      mockSource({
        "robot.usda": `#usda 1.0
def Xform "Robot" {
    def Cube "Body" {
    }
    def Material "Paint" {
    }
}
`,
      }),
    );
    const arc = stage.prim("/World/Robot")!.compositionArcs().find((found) => found.arc === "references")!;
    const target = arc.editTarget();
    const receipt = stage.apply(
      [
        { type: "bindMaterial", path: "/World/Robot/Body", material: "/World/Robot/Paint" },
        { type: "setShaderInput", path: "/World/Robot/Paint.inputs:tint", value: { type: "color3f", value: [1, 0, 0] } },
      ],
      target,
    );
    const asset = stage.layers().find((layer) => layer.identifier === "robot.usda")!;
    const written = decoder.decode(stage.exportLayer(asset, "usda"));
    assert.match(written, /rel material:binding = <\/Robot\/Paint>/, "the target is mapped into the asset");
    assert.match(written, /color3f inputs:tint = \(1, 0, 0\)/);
    assert.equal(stage.prim("/World/Robot/Body")!.boundMaterial()?.material, "/World/Robot/Paint");
    receipt.undo();
    assert.equal(stage.prim("/World/Robot/Body")!.boundMaterial(), null);
  });
});

describe("an editor checking a connection source path", () => {
  // `connection_source_info_oracle.py`: OpenUSD 26.11's
  // `UsdShadeConnectionSourceInfo(stage, sourcePath)` for each path text.
  const fixtures = new URL("../../../layerstack_conformance/fixtures/connection_source_info/", import.meta.url);
  const oracle = JSON.parse(readFileSync(new URL("oracle.json", fixtures), "utf8")) as {
    sources: { path: string; valid: boolean; name: string; type: string; type_name: string; source: string }[];
  };
  // OpenUSD reads this relational attribute path as `inputs:y` of
  // `/Mat/Source`, an attribute the path does not name; layerstack reads no
  // property path there.
  const relational = "/Mat/Source.outputs:out[/X].inputs:y";

  it("reads each path as OpenUSD does", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: readFileSync(new URL("scene.usda", fixtures)) });
    assert.ok(oracle.sources.length >= 30);
    for (const expected of oracle.sources) {
      const info = stage.connectionSourceInfo(expected.path);
      if (expected.path === relational) {
        assert.ok(expected.valid);
        assert.deepEqual(info, { prim: null, name: "", kind: null, typeName: null, source: null, valid: false });
        continue;
      }
      assert.deepEqual(
        {
          valid: info.valid,
          name: info.name,
          type: info.kind === "input" ? "Input" : info.kind === "output" ? "Output" : "Invalid",
          type_name: info.typeName ?? "",
          source: info.prim ?? "",
        },
        {
          valid: expected.valid,
          name: expected.name,
          type: expected.type,
          type_name: expected.type_name,
          source: expected.source,
        },
        expected.path,
      );
      assert.equal(
        info.source,
        expected.valid ? `${expected.source}.${expected.type === "Input" ? "inputs" : "outputs"}:${expected.name}` : null,
        expected.path,
      );
    }
  });

  it("connects to the source a valid info names", () => {
    using stage = openShaded();
    const info = stage.connectionSourceInfo("/Looks/Stone/Texture.outputs:rgb");
    assert.deepEqual(info, {
      prim: "/Looks/Stone/Texture",
      name: "rgb",
      kind: "output",
      typeName: "float3",
      source: "/Looks/Stone/Texture.outputs:rgb",
      valid: true,
    });
    assert.ok(Object.isFrozen(info));
    assert.equal(stage.connectionSourceInfo("/Looks/Gone.outputs:rgb").valid, false);
    stage.apply([
      {
        type: "connectToSource",
        path: "/Looks/Stone/Surface.inputs:roughness",
        source: info.source!,
      },
    ]);
    assert.deepEqual(stage.port("/Looks/Stone/Surface.inputs:roughness")?.connections, [
      "/Looks/Stone/Texture.outputs:rgb",
    ]);
  });
});

describe("a renderer linking lights", () => {
  // usd-core's answers for `stagehand_links/scene.usda` (`stagehand_links_oracle.py`).
  const base = new URL("../../../layerstack_conformance/fixtures/stagehand_links/", import.meta.url);
  const oracle = JSON.parse(readFileSync(new URL("oracle.json", base), "utf8")) as {
    targets: { path: string }[];
    links: { light: string; link: string; trivial: boolean; shares: number; included: string[] }[];
  };

  it("asks each light's link collections what OpenUSD's membership queries answer", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: readFileSync(new URL("scene.usda", base)) });
    const targets = oracle.targets.map((target) => target.path);
    const keys = new Map<number, string>();
    for (const link of oracle.links) {
      const membership = stage.collectionMembership(link.light, link.link, targets);
      assert.equal(membership.everything, link.trivial, `${link.light} ${link.link}`);
      assert.deepEqual(
        targets.filter((_, at) => membership.included[at]),
        link.included,
        `${link.light} ${link.link}`,
      );
      // Equal keys exactly where OpenUSD's queries are equal.
      const shared = keys.get(link.shares);
      if (shared === undefined) {
        assert.ok(![...keys.values()].includes(membership.key), `${link.light} ${link.link}`);
        keys.set(link.shares, membership.key);
      } else {
        assert.equal(membership.key, shared, `${link.light} ${link.link}`);
      }
    }
    const error = failure(() => stage.collectionMembership("/World/Lights/Spot", "lightLink", ["/World/Gone"]));
    assert.equal(error.code, "prim.not_found");
    assert.equal(error.path, "/World/Gone");
  });
});

describe("MaterialX authoring signatures", () => {
  it("give each port its USD name, type and declared default", () => {
    const nodes = layerstack.materialxAuthoringSignatures();
    assert.equal(layerstack.materialxAuthoringSignatures(), nodes, "read once");
    const surface = nodes.get("ND_open_pbr_surface_surfaceshader");
    assert.ok(surface !== undefined);
    const baseColor = surface.ports.find((port) => port.name === "base_color");
    assert.deepEqual(baseColor, {
      name: "base_color",
      kind: "input",
      typeName: "color3",
      usdName: "inputs:base_color",
      usdTypeName: "color3f",
      default: { kind: "literal", value: "0.8, 0.8, 0.8" },
    });
    assert.equal(surface.ports.find((port) => port.kind === "output")?.usdTypeName, "token");
    // Texture coordinates read from geometry by default.
    const texcoord = nodes.get("ND_image_color3")?.ports.find((port) => port.name === "texcoord");
    assert.deepEqual(texcoord?.default, { kind: "geomProp", name: "UV0" });
  });
});

/** A preview-surface network, shaders a source asset or source code implements, and a prim that is not a shader. */
const looks = `#usda 1.0
def Material "Stone"
{
    def Shader "Surface"
    {
        uniform token info:id = "UsdPreviewSurface"
        color3f inputs:diffuseColor.connect = </Stone/Texture.outputs:rgb>
        float inputs:roughness = 0.4
        token outputs:surface
    }
    def Shader "Texture"
    {
        uniform token info:id = "UsdUVTexture"
        asset inputs:file = @stone.png@
        float3 outputs:rgb
    }
    def Shader "Glow"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:mtlx:sourceAsset = @./nodes/glow.mtlx@
        uniform token info:mtlx:sourceAsset:subIdentifier = "ND_glow"
    }
    def Shader "Ramp"
    {
        uniform token info:implementationSource = "sourceAsset"
        uniform asset info:glslfx:sourceAsset = @./defs.usda@
        uniform token info:glslfx:sourceAsset:subIdentifier = "Ramp"
    }
    def Shader "Coded"
    {
        uniform token info:implementationSource = "sourceCode"
        uniform string info:osl:sourceCode = "shader coded() {}"
    }
}
`;

/** Custom nodes as shader-definition prims (a `shaderDefs.usda`). */
const definitions = `#usda 1.0
def Shader "Ramp" (
    sdrMetadata = {
        string role = "texture"
        string primvars = "st|$uvSet"
    }
)
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @./ramp.glslfx@
    float inputs:position = 0.5 (
        sdrMetadata = {
            string label = "Position"
            string uimin = "0"
        }
    )
    string inputs:uvSet = "st"
    color3f outputs:result
}
def Shader "Wave"
{
    uniform token info:implementationSource = "sourceAsset"
    uniform asset info:glslfx:sourceAsset = @./wave.glslfx@
    float outputs:result
}
def Shader "Surface"
{
    uniform token info:id = "UsdPreviewSurface"
}
`;

const glowDocument = `<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="base.mtlx" />
  <nodedef name="ND_glow" node="glow" inherit="ND_base" nodegroup="texture2d">
    <input name="strength" type="float" value="0.5" uiname="Strength" uisoftmax="2" />
    <output name="out" type="color3" />
  </nodedef>
</materialx>`;

const baseDocument = `<materialx version="1.39">
  <nodedef name="ND_base" node="base">
    <input name="tint" type="color3" value="1, 1, 1" />
    <output name="out" type="color3" />
  </nodedef>
</materialx>`;

function openLooks(): Stage {
  return layerstack.open({ identifier: "/scenes/looks.usda", bytes: text.encode(looks) });
}

describe("shader nodes", () => {
  it("give an engine the node a shader names, OpenUSD's and the MaterialX library's", async () => {
    using stage = openLooks();
    using registry = layerstack.createShaderNodeRegistry();
    const update = registry.registerOpenUsd();
    assert.ok(update.changed && update.conflicts.length === 0);
    assert.equal(update.added.length, registry.size);
    assert.deepEqual(registry.shadingSystems(), ["USD", "glslfx"]);

    const surface = registry.nodeForShader(stage.shader("/Stone/Surface")!, "glslfx");
    assert.equal(surface.kind, "found");
    const node = surface.kind === "found" ? surface.node : assert.fail();
    assert.equal(node.context, "usda");
    assert.deepEqual(node.origin, { kind: "bundled", library: "usdShaders", version: node.origin.kind === "bundled" ? node.origin.version : "", relativePath: "resources/shaders/shaderDefs.usda" });
    assert.equal(node.sourceKey, null);
    const diffuse = node.input("diffuseColor")!;
    assert.equal(diffuse.type, "color");
    assert.equal(diffuse.sdfTypeName, "color3f");
    assert.deepEqual(diffuse.sdfDefault, { kind: "tuple", type: "color3f", value: [0.18, 0.18, 0.18].map(Math.fround) });
    assert.deepEqual(
      node.outputs.map((output) => [output.name, output.type, output.hasSdfType]),
      [["displacement", "terminal", true], ["surface", "terminal", true]],
    );
    // Another system defines it; this one does not.
    assert.deepEqual(registry.nodeForShader(stage.shader("/Stone/Surface")!, "osl"), {
      kind: "unavailableInSystem",
      identifier: "UsdPreviewSurface",
      requested: "osl",
      availableSystems: ["glslfx"],
    });
    assert.deepEqual(registry.nodesByIdentifier("UsdPreviewSurface").map((other) => other.shadingSystem), ["glslfx"]);
    assert.equal(registry.nodeByIdentifier("UsdPreviewSurface", ["osl", "glslfx"])?.shadingSystem, "glslfx");
    assert.equal(registry.node("SphereLight", "USD")?.context, "light");

    // MaterialX nodes come in only when asked for.
    assert.equal(registry.node("ND_image_color3", "mtlx"), null);
    const library = await registry.registerMaterialXStandardLibrary();
    assert.ok(library.added.length > 500 && library.conflicts.length === 0);
    const image = registry.node("ND_image_color3", "mtlx")!;
    assert.equal(image.role, "texture");
    assert.deepEqual(image.origin.kind, "bundled");
    const mode = image.input("uaddressmode")!;
    assert.equal(mode.label, "Address Mode U");
    assert.deepEqual(mode.sdfDefault, { kind: "scalar", type: "string", value: "periodic" });
    assert.deepEqual(mode.options.map((option) => option.name), ["constant", "clamp", "periodic", "mirror"]);
    // Versions share a name; a lookup by name picks the default one.
    assert.equal(registry.nodeByName("ND_UsdUVTexture", ["mtlx"])?.identifier, "ND_UsdUVTexture_23");
    assert.ok(registry.nodesByName("ND_UsdUVTexture", "allVersions").length >= 2);
    // A second registration conflicts with the first, key by key.
    const again = await registry.registerMaterialXStandardLibrary();
    assert.equal(again.added.length, 0);
    assert.equal(again.conflicts[0]?.registered.identifier, again.conflicts[0]?.rejected.identifier);
    assert.match(again.conflicts[0]!.message, /bundled MaterialX/);
  });

  it("parse a source asset's node on request and find it from then on", () => {
    using stage = openLooks();
    using registry = layerstack.createShaderNodeRegistry();
    const glow = registry.nodeForShader(stage.shader("/Stone/Glow")!, "mtlx");
    assert.equal(glow.kind, "unregisteredAsset");
    const request = glow.kind === "unregisteredAsset" ? glow.request : assert.fail();
    assert.deepEqual(
      [request.assetPath, request.authoringLayer, request.anchoredIdentifier, request.subIdentifier, request.shadingSystem],
      ["./nodes/glow.mtlx", "/scenes/looks.usda", "/scenes/nodes/glow.mtlx", "ND_glow", "mtlx"],
    );
    assert.deepEqual(stage.shader("/Stone/Glow")!.implementation("mtlx"), request);
    // The host fetches the asset where it was anchored, and its includes.
    const read = registry.registerMaterialXNodeFor(request, glowDocument, request.anchoredIdentifier!, {
      includes: { "base.mtlx": baseDocument },
    });
    assert.deepEqual([read.unresolvedIncludes, read.issues], [[], []]);
    assert.deepEqual(read.node?.inputs.map((input) => input.name), ["strength", "tint"]);
    const found = registry.nodeForShader(stage.shader("/Stone/Glow")!, "mtlx");
    assert.equal(found.kind === "found" && found.node.name, "glow.mtlx");
    // Anchored, the asset is keyed by where it was anchored, not as authored.
    assert.deepEqual(found.kind === "found" && found.node.sourceKey, {
      kind: "sourceAsset",
      anchoredIdentifier: "/scenes/nodes/glow.mtlx",
      assetPath: null,
      authoringLayer: null,
      subIdentifier: "ND_glow",
      shadingSystem: "mtlx",
      sdrMetadata: new Map(),
    });
    assert.equal(registry.sources().length, 1);
    assert.equal(registry.size, 0, "source nodes are apart from the identifier index");

    // A USD shader-definition asset, read as a stage of its own.
    const ramp = registry.nodeForShader(stage.shader("/Stone/Ramp")!, "glslfx");
    const rampRequest = ramp.kind === "unregisteredAsset" ? ramp.request : assert.fail();
    using assetStage = layerstack.open({ identifier: rampRequest.anchoredIdentifier!, bytes: text.encode(definitions) });
    const parsed = registry.registerShaderDefinitionFor(rampRequest, assetStage);
    assert.deepEqual(parsed.issues, []);
    assert.equal(parsed.node?.identifier, "Ramp");
    assert.equal(registry.nodeForShader(stage.shader("/Stone/Ramp")!, "glslfx").kind, "found");
    // A request naming no definition there says so.
    const missing = registry.registerShaderDefinitionFor({ ...rampRequest, subIdentifier: "Gone" }, assetStage);
    assert.equal(missing.node, null);
    assert.deepEqual(
      missing.issues.map((issue) => [issue.kind, issue.kind === "missingDefinition" && issue.name]),
      [["missingDefinition", "Gone"]],
    );

    // Source code: the host parses it and registers a node it describes.
    const coded = registry.nodeForShader(stage.shader("/Stone/Coded")!, "osl");
    const codeRequest = coded.kind === "unregisteredCode" ? coded.request : assert.fail();
    assert.equal(codeRequest.sourceCode, "shader coded() {}");
    assert.equal(
      registry.registerSource(codeRequest, { identifier: "coded", shadingSystem: "osl", properties: [{ name: "out", type: "color", isOutput: true }] }),
      null,
    );
    assert.equal(registry.nodeBySource(codeRequest)?.identifier, "coded");
    // Parsed again, it displaces the node, which keeps its key.
    const displaced = registry.registerSource(codeRequest, { identifier: "coded", shadingSystem: "osl", properties: [] });
    assert.equal(displaced?.sourceKey?.kind, "sourceCode");
    assert.equal(registry.removeSource(codeRequest)?.identifier, "coded");
    assert.equal(registry.nodeForShader(stage.shader("/Stone/Coded")!, "osl").kind, "unregisteredCode");
  });

  it("keep an editor's definitions current as their file changes", () => {
    using stage = layerstack.open({ identifier: "/library/defs.usda", bytes: text.encode(definitions) });
    using registry = layerstack.createShaderNodeRegistry();
    const read = stage.shaderDefinitions();
    // Only `sourceAsset` shaders define nodes.
    assert.deepEqual(
      read.issues.map((issue) => [issue.kind, issue.kind === "noNodes" && issue.primPath]),
      [["noNodes", "/Surface"]],
    );
    const ramp = read.nodes[0]!;
    assert.deepEqual([ramp.identifier, ramp.context, ramp.definitionUri], ["Ramp", "usda", "/library/defs.usda"]);
    assert.deepEqual(ramp.origin, { kind: "file", uri: "/library/defs.usda" });
    assert.deepEqual(ramp.implementationAsset, {
      assetPath: "./ramp.glslfx",
      authoringLayer: "/library/defs.usda",
      anchoredIdentifier: "/library/ramp.glslfx",
    });
    assert.equal(ramp.implementationUri, "/library/ramp.glslfx");
    assert.equal(ramp.role, "texture");
    assert.deepEqual(ramp.primvars, ["st"]);
    assert.deepEqual(ramp.additionalPrimvarProperties, ["uvSet"]);
    const position = ramp.input("position")!;
    assert.equal(position.label, "Position");
    // The USD parser keeps UI metadata as metadata; only other parsers fill hints.
    assert.equal(position.metadata.get("uimin"), "0");
    assert.equal(position.hints.size, 0);
    assert.deepEqual(position.sdrDefault, { kind: "scalar", type: "float", value: 0.5 });
    // Unanchored, the asset stays as authored.
    assert.equal(stage.shaderDefinitions({ anchorAssets: false }).nodes[0]?.implementationUri, "./ramp.glslfx");

    const first = registry.reloadShaderDefinitions(stage);
    assert.deepEqual(first.update.added, [
      { identifier: "Ramp", shadingSystem: "glslfx" },
      { identifier: "Wave", shadingSystem: "glslfx" },
    ]);
    // Read again unchanged, nothing changes; after the file loses a definition, it is removed.
    assert.equal(registry.reloadShaderDefinitions(stage).update.changed, false);
    stage.apply([{ type: "removePrim", path: "/Wave" }]);
    const second = registry.reloadShaderDefinitions(stage);
    assert.deepEqual(second.update.removed, [{ identifier: "Wave", shadingSystem: "glslfx" }]);
    assert.deepEqual(second.update.unchanged, [{ identifier: "Ramp", shadingSystem: "glslfx" }]);
    assert.equal(registry.node("Wave", "glslfx"), null);
    // A file that defines no node any more loses the last one too.
    stage.apply([{ type: "removePrim", path: "/Ramp" }]);
    assert.deepEqual(registry.reloadShaderDefinitions(stage).update.removed, [{ identifier: "Ramp", shadingSystem: "glslfx" }]);
    assert.equal(registry.size, 0);

    // A stale selection says what happened to it.
    using looksStage = openLooks();
    const texture = looksStage.shader("/Stone/Texture")!;
    looksStage.apply([{ type: "removePrim", path: "/Stone/Texture" }]);
    assert.deepEqual(registry.nodeForShader(texture, "glslfx"), { kind: "missingPrim" });
    assert.equal(texture.implementation("glslfx"), null);
    looksStage.apply([{ type: "definePrim", path: "/Stone/Texture", specifier: "def", typeName: "Xform" }]);
    assert.deepEqual(registry.nodeForShader(texture, "glslfx"), { kind: "notShader" });
    assert.deepEqual(registry.nodeForShader(looksStage.shader("/Stone/Surface")!, "glslfx"), {
      kind: "unknownIdentifier",
      identifier: "UsdPreviewSurface",
    });
  });

  it("give a validator both defaults, the full type and connectability", () => {
    using stage = openLooks();
    using registry = layerstack.createShaderNodeRegistry();
    registry.registerOpenUsd();
    const surfaceShader = stage.shader("/Stone/Surface")!;
    const surface = registry.node("UsdPreviewSurface", "glslfx")!;
    // Each authored input against its definition's type.
    for (const port of surfaceShader.inputs()) {
      const property = surface.input(port.name);
      assert.ok(property !== null, port.name);
      assert.equal(port.typeName, property.sdfTypeName, port.name);
    }
    const roughness = surface.input("roughness")!;
    assert.deepEqual(roughness.sdrDefault, { kind: "scalar", type: "float", value: 0.5 });
    assert.deepEqual(roughness.sdfDefault, roughness.sdrDefault);
    assert.equal(roughness.hasSdfType, true);
    const texture = registry.node("UsdUVTexture", "glslfx")!;
    assert.equal(texture.input("file")?.isAssetIdentifier, true);
    assert.equal(registry.canConnect(texture, "rgb", surface, "diffuseColor"), true);
    assert.equal(registry.canConnect(texture, "rgb", surface, "roughness"), false);
    assert.equal(registry.canConnect(texture, "r", surface, "roughness"), true);
    assert.throws(() => registry.canConnect(texture, "rgb", surface, "nope"), { code: "argument.invalid" });
  });

  it("register a custom schema's nodes, refusing a taken key unless replaced", () => {
    using registry = layerstack.createShaderNodeRegistry();
    const glow = {
      identifier: "Glow",
      shadingSystem: "glslfx",
      origin: { kind: "file", uri: "studio.usda" },
      metadata: { role: "texture", label: "Glow", primvars: "st|$uvSet" },
      collections: ["studio"],
      pagesShownIf: { Advanced: "strength > 1" },
      properties: [
        { name: "strength", type: "float", default: { type: "float", value: 0.25 }, metadata: { page: "Advanced" } },
        { name: "tint", type: "color", default: { type: "color3f", value: [1, 0.5, 0] } },
        { name: "uvSet", type: "string", default: { type: "string", value: "st" } },
        { name: "out", type: "color", isOutput: true },
      ],
    } as const;
    registry.register(glow);
    const node = registry.node("Glow", "glslfx")!;
    assert.deepEqual([node.role, node.label, node.collections, node.pages], ["texture", "Glow", ["studio"], ["Advanced", ""]]);
    assert.equal(node.pagesShownIf.get("Advanced"), "strength > 1");
    assert.deepEqual([node.primvars, node.additionalPrimvarProperties], [["st"], ["uvSet"]]);
    // Rust derives the USD types and conforms the defaults.
    const tint = node.input("tint")!;
    assert.deepEqual([tint.sdfTypeName, tint.sdfDefault], ["color3f", { kind: "tuple", type: "color3f", value: [1, 0.5, 0] }]);
    assert.deepEqual(node.input("strength")?.sdfDefault, { kind: "scalar", type: "float", value: 0.25 });

    assert.throws(() => registry.register({ ...glow, origin: { kind: "file", uri: "other.usda" } }), (error: LayerstackError) => {
      assert.equal(error.code, "shader_node.duplicate");
      assert.match(error.message, /other\.usda.*studio\.usda/);
      return true;
    });
    // An override hides the registered node until it is removed.
    assert.equal(registry.replace({ ...glow, metadata: { label: "Glow 2" } }), null);
    assert.equal(registry.node("Glow", "glslfx")?.label, "Glow 2");
    assert.equal(registry.removeOverride("Glow", "glslfx")?.label, "Glow 2");
    assert.equal(registry.node("Glow", "glslfx")?.label, "Glow");
    const bulk = registry.registerAll([{ ...glow, identifier: "Spark" }, glow]);
    assert.deepEqual(bulk.added, [{ identifier: "Spark", shadingSystem: "glslfx" }]);
    assert.equal(bulk.conflicts[0]?.key.identifier, "Glow");
    // A provider owns what it reloads, and may not take a key registered without one.
    const first = registry.reload("studio.usda", [{ ...glow, identifier: "Flare" }, { ...glow, identifier: "Spark" }]);
    assert.deepEqual(first.added, [{ identifier: "Flare", shadingSystem: "glslfx" }]);
    assert.equal(first.conflicts[0]?.key.identifier, "Spark");
    // Reloaded under an override, the registered node goes and the override stays.
    registry.replace({ ...glow, identifier: "Flare", metadata: { label: "Studio flare" } });
    const second = registry.reload("studio.usda", []);
    assert.deepEqual([second.removed, second.overridden], [[{ identifier: "Flare", shadingSystem: "glslfx" }], [{ identifier: "Flare", shadingSystem: "glslfx" }]]);
    assert.equal(registry.node("Flare", "glslfx")?.label, "Studio flare");
    assert.throws(() => registry.reload("", []), { code: "argument.invalid" });
    for (const identifier of ["Flare", "Spark", "Glow"]) assert.equal(registry.remove(identifier, "glslfx")?.identifier, identifier);
    assert.equal(registry.size, 0);
    // A `token[]` default keeps its tokens, as text, in both types.
    registry.register({
      identifier: "Tags",
      shadingSystem: "glslfx",
      function: "tag",
      properties: [{ name: "tags", type: "string", metadata: { isDynamicArray: "1", sdrUsdDefinitionType: "token[]" }, default: { type: "token[]", value: ["red", "blue"] } }],
    });
    const tags = registry.node("Tags", "glslfx")!.input("tags")!;
    for (const value of [tags.sdfDefault, tags.sdrDefault]) {
      assert.deepEqual(value?.kind === "array" && value.array.copy(), ["red", "blue"]);
    }
    // A numeric array default is a copy the snapshot owns, not a view of the registry.
    registry.register({
      identifier: "Weights",
      shadingSystem: "glslfx",
      properties: [{ name: "weights", type: "float", metadata: { isDynamicArray: "1" }, default: { type: "float[]", value: [0.25, 0.5] } }],
    });
    const weights = registry.node("Weights", "glslfx")!.input("weights")!;
    for (const value of [weights.sdfDefault, weights.sdrDefault]) {
      assert.ok(value?.kind === "array" && value.array instanceof ArrayCopy);
      assert.deepEqual(value.kind === "array" && [...value.array.view()], [0.25, 0.5]);
    }
    registry.remove("Weights", "glslfx");
    // An empty function is any function, as OpenUSD's empty token.
    assert.deepEqual([registry.identifiers("", "allVersions"), registry.nodesByFunction("", "allVersions").length], [["Tags"], 1]);
    registry.remove("Tags", "glslfx");
    // Malformed definitions name what is wrong.
    assert.throws(() => registry.register({ identifier: "Bad", shadingSystem: "glslfx", properties: [{ name: "x", type: "float", default: { type: "float", value: "no" } }] }), {
      code: "value.kind",
    });
    assert.throws(() => registry.register({ identifier: 1 } as never), { code: "argument.invalid" });
    registry.free();
    assert.equal(registry.disposed, true);
    assert.throws(() => registry.size, { code: "registry.disposed" });
  });

  it("read a MaterialX document's nodes with the includes the host fetched", () => {
    const alone = layerstack.materialxDocumentShaderNodes(glowDocument, "glow.mtlx");
    assert.deepEqual(alone.unresolvedIncludes, [{ document: "glow.mtlx", href: "base.mtlx" }]);
    assert.deepEqual(
      alone.issues.map((issue) => [issue.kind, issue.kind === "unknownInherit" && issue.inherit]),
      [["unknownInherit", "ND_base"]],
    );
    assert.deepEqual(alone.nodes[0]?.inputs.map((input) => input.name), ["strength"]);
    const merged = layerstack.materialxDocumentShaderNodes(glowDocument, "glow.mtlx", {
      includes: new Map([["base.mtlx", baseDocument]]),
    });
    assert.deepEqual([merged.unresolvedIncludes, merged.issues], [[], []]);
    const glow = merged.nodes.find((node) => node.identifier === "ND_glow")!;
    assert.deepEqual(glow.inputs.map((input) => input.name), ["strength", "tint"]);
    assert.equal(glow.input("strength")?.hints.get("uisoftmax"), "2");
    assert.deepEqual(glow.origin, { kind: "file", uri: "glow.mtlx" });
    assert.throws(() => layerstack.materialxDocumentShaderNodes("<nope/>", "bad.mtlx"), { code: "argument.invalid" });

    using registry = layerstack.createShaderNodeRegistry();
    const first = registry.reloadMaterialXDocument(glowDocument, "glow.mtlx", { includes: { "base.mtlx": baseDocument } });
    assert.equal(first.update.added.length, 2);
    // The included definitions keep their own origin across reloads.
    const second = registry.reloadMaterialXDocument(glowDocument, "glow.mtlx", { includes: { "base.mtlx": baseDocument } });
    assert.deepEqual([second.update.changed, second.update.conflicts.length], [false, 0]);
    assert.deepEqual(registry.node("ND_base", "mtlx")?.origin, { kind: "file", uri: "./base.mtlx" });
    // A document that declares and includes nothing any more loses every node it provided.
    const emptied = registry.reloadMaterialXDocument(`<materialx version="1.39" />`, "glow.mtlx");
    assert.deepEqual(emptied.update.removed, [
      { identifier: "ND_base", shadingSystem: "mtlx" },
      { identifier: "ND_glow", shadingSystem: "mtlx" },
    ]);
    assert.equal(registry.size, 0);

    // A definition moving between includes stays registered, in either order.
    const def = (name: string) => `<nodedef name="${name}" node="${name}"><output name="out" type="float" /></nodedef>`;
    const doc = (body: string, hrefs: string[] = []) =>
      `<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">${hrefs.map((href) => `<xi:include href="${href}" />`).join("")}${body}</materialx>`;
    for (const order of [["b.mtlx", "a.mtlx"], ["a.mtlx", "b.mtlx"]]) {
      using moving = layerstack.createShaderNodeRegistry();
      moving.reloadMaterialXDocument(doc("", order), "/m/main.mtlx", { includes: { "a.mtlx": doc(def("K") + def("A")), "b.mtlx": doc(def("B")) } });
      const moved = moving.reloadMaterialXDocument(doc("", order), "/m/main.mtlx", { includes: { "a.mtlx": doc(def("A")), "b.mtlx": doc(def("B") + def("K")) } });
      assert.deepEqual(moved.update.conflicts, [], order.join());
      assert.deepEqual(moving.node("K", "mtlx")?.origin, { kind: "file", uri: "/m/b.mtlx" }, order.join());
    }
    // An include an include names, not given, is the one to fetch.
    const nested = layerstack.materialxDocumentShaderNodes(doc(def("R"), ["a.mtlx"]), "root.mtlx", { includes: { "a.mtlx": doc(def("A"), ["b.mtlx"]) } });
    assert.deepEqual(nested.unresolvedIncludes, [{ document: "a.mtlx", href: "b.mtlx" }]);
    // A document older than 1.39 is read without MaterialX's upgrade, and says so.
    const older = layerstack.materialxDocumentShaderNodes(`<materialx version="1.36">${def("ND_old")}</materialx>`, "old.mtlx");
    assert.deepEqual(older.issues.map((issue) => [issue.kind, issue.kind === "olderVersion" && issue.version]), [["olderVersion", "1.36"]]);
  });

  it("read the library's attributes from the file beside the module, or from where they are given", async () => {
    // A fresh instance that has not read the file.
    const own: Layerstack = await freshLayerstack();
    using registry = own.createShaderNodeRegistry();
    const file = new URL("../wasm/materialx_attributes.txt", import.meta.url);
    await assert.rejects(registry.registerMaterialXStandardLibrary({ source: new URL("missing.txt", file) }), (error: LayerstackError) => {
      assert.equal(error.code, "data.load");
      assert.match(error.message, /missing\.txt/);
      return true;
    });
    const bytes = readFileSync(file);
    // A failure is not kept: the next call reads again.
    await assert.rejects(registry.registerMaterialXStandardLibrary({ source: bytes.subarray(0, bytes.length - 2) }), (error: LayerstackError) => {
      assert.equal(error.code, "data.invalid");
      assert.match(error.message, /truncated or edited/);
      return true;
    });
    const update = await registry.registerMaterialXStandardLibrary({ source: bytes });
    assert.ok(update.added.length > 500);
    // A freed registry reads nothing.
    const freed = own.createShaderNodeRegistry();
    freed.free();
    await assert.rejects(freed.registerMaterialXStandardLibrary({ source: new URL("missing.txt", file) }), { code: "registry.disposed" });
  });

  it("refuse another build's attribute table", async () => {
    const own: Layerstack = await freshLayerstack();
    using registry = own.createShaderNodeRegistry();
    const bytes = readFileSync(new URL("../wasm/materialx_attributes.txt", import.meta.url));
    const other = Buffer.concat([Buffer.from("layerstack-materialx-attributes 1 0123456789abcdef"), bytes.subarray(bytes.indexOf(10))]);
    await assert.rejects(registry.registerMaterialXStandardLibrary({ source: other }), { code: "data.invalid" });
    // A refused table is not kept, so the right one reads next, and then once.
    using fresh = own.createShaderNodeRegistry();
    const update = await fresh.registerMaterialXStandardLibrary({ source: bytes });
    assert.ok(update.added.length > 500);
    using second = own.createShaderNodeRegistry();
    const reused = await second.registerMaterialXStandardLibrary({ source: new URL("missing.txt", import.meta.url) });
    assert.equal(reused.added.length, update.added.length, "the bytes are read once per module instance");
  });
});


it("distinguishes authored shading ports from schema outputs", () => {
  using stage = layerstack.open({
    identifier: "ports.usda",
    bytes: new TextEncoder().encode('#usda 1.0\ndef Material "M" {\n    token outputs:surface\n}\n'),
  });
  const prim = stage.prim("/M")!;
  const outputs = prim.outputs();
  assert.ok(outputs.some((port) => port.name === "surface" && port.authored));
  assert.ok(outputs.some((port) => port.name === "displacement" && !port.authored));
  assert.deepEqual(prim.outputs({ authoredOnly: true }).map((port) => port.name), ["surface"]);
});

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { loadLayerstack } from "../dist/index.js";
import type { Stage } from "../dist/index.js";

const ls = await loadLayerstack();
const text = (stage: Stage) => new TextDecoder().decode(stage.exportLayer(stage.root, "usda"));

describe("authoring sessions", () => {
  it("uses the schema for camera, light, mesh and animation values in one transaction", () => {
    using stage = ls.create("shot.usda");
    using edit = stage.edit();
    const camera = edit.defineCamera("/Cam");
    camera.focalLength.set(35, 1);
    camera.focalLength.set(55, 25);
    camera.clippingRange.set([0.125, 1000]);
    camera.visibility.set("inherited");
    camera.applyCollection("shot:subjects").includes.setTargets("/Fin");
    edit.defineDomeLight("/Fill").textureFile.set("sky.exr");
    const mesh = edit.defineMesh("/Fin");
    const points = new Float32Array([1, 2, 3]);
    mesh.points.set(points);
    points.fill(0);
    mesh.applySkelBinding().animationSource.setTargets("/Swim");
    const swim = edit.defineSkelAnimation("/Swim");
    swim.joints.set(["root"]);
    swim.scales.set([[1, 0.5, 1]]);
    using receipt = edit.commit();
    assert.deepEqual(stage.attribute("/Cam.focalLength")?.get(13), { kind: "scalar", type: "float", value: 45 });
    assert.match(text(stage), /rel collection:shot:subjects:includes = <\/Fin>/);
    assert.match(text(stage), /float2 clippingRange = \(0.125, 1000\)/);
    assert.match(text(stage), /asset inputs:texture:file = @sky.exr@/);
    assert.match(text(stage), /points = \[\(1, 2, 3\)\]/);
    assert.match(text(stage), /rel skel:animationSource = <\/Swim>/);
    assert.match(text(stage), /scales = \[\(1, 0.5, 1\)\]/);
    assert.throws(() => camera.focalLength.set(85), { code: "edit.closed" });
    using undo = receipt.undo();
    assert.equal(stage.prim("/Cam"), null);
  });

  it("creates a reusable asset and composes a reference and payload in one undoable transaction", async () => {
    using asset = ls.create("canopy.usdc");
    using build = asset.edit();
    const canopy = build.defineMesh("/Canopy");
    canopy.makeDefault();
    const points = new Float32Array([1, 2, 3]);
    canopy.set("points", { type: "point3f[]", value: points });
    points[0] = 99;
    using built = build.commit();
    assert.match(text(asset), /points = \[\(1, 2, 3\)\]/);
    const bytes = asset.exportLayer(asset.root, "usdc");

    using stage = ls.create("set/market.usda");
    const before = text(stage);
    using edit = stage.edit();
    edit.setUpAxis("Y");
    edit.setMetersPerUnit(1);
    edit.defineXform("/Market").makeDefault();
    const roof = edit.defineMesh("/Market/East/Roof");
    roof.addReference("./canopy.usdc");
    roof.addPayload("./detail.usda", "/Detail");
    roof.setVariantSelection("finish", "oak");
    roof.translate(2.25, 0, 0);
    roof.applyAPI("CollectionAPI", "draw");
    roof.setTargets("link", "/Market");
    assert.equal(text(stage), before);
    using receipt = edit.commit();
    assert.throws(() => roof.translate(0, 0, 0), { code: "edit.closed" });
    assert.deepEqual(receipt.unavailable.map((a) => a.identifier).sort(), ["set/canopy.usdc", "set/detail.usda"]);
    const after = text(stage);
    assert.match(after, /defaultPrim = "Market"/);
    assert.match(after, /string finish = "oak"/);
    assert.match(after, /xformOp:translate = \(2.25, 0, 0\)/);
    assert.match(after, /CollectionAPI:draw/);
    assert.match(after, /rel link = <\/Market>/);
    using undo = receipt.undo();
    assert.equal(text(stage), before);
    using redo = undo.undo();
    assert.equal(text(stage), after);
    const report = await stage.resolve({ fetch: async (id) => id === "set/canopy.usdc" ? bytes :
      new TextEncoder().encode('#usda 1.0\ndef "Detail" {\n    def "Trim" {}\n}\n') });
    assert.deepEqual(report.failures, []);
    const value = stage.attribute(roof.path + ".points")?.get();
    assert.equal(value?.kind, "array");
    using loaded = value.array;
    assert.equal(loaded.length, 1);
    assert.ok(stage.prim(roof.path + "/Trim"));
  });

  it("discards abandoned batches and reports indices across calls", () => {
    using stage = ls.create("scene.usda");
    const before = text(stage);
    {
      using edit = stage.edit();
      edit.definePrim("/Abandoned");
    }
    using edit = stage.edit(stage.root);
    const mesh = edit.defineMesh("/Plate");
    assert.throws(() => mesh.translate(NaN, 0, 0), { code: "argument.invalid", edit: 1 });
    edit.add({ type: "definePrim", path: "relative" });
    assert.throws(() => edit.commit(), { edit: 1 });
    assert.throws(() => edit.commit(), { code: "edit.closed" });
    assert.equal(text(stage), before);
  });

  it("requires an existing top-level default prim and rejects the whole batch", () => {
    using stage = ls.create("scene.usda");
    using edit = stage.edit();
    edit.setUpAxis("Z");
    edit.prim("/Missing").makeDefault();
    assert.throws(() => edit.commit(), { code: "prim.not_found", edit: 1 });
    assert.doesNotMatch(text(stage), /upAxis/);
    using nested = stage.edit();
    nested.defineMesh("/Root/Mesh").makeDefault();
    assert.throws(() => nested.commit(), { code: "path.invalid", edit: 1 });
    assert.equal(stage.prim("/Root"), null);
    using invalid = stage.edit();
    invalid.defineMesh("/Model").setVariantSelection("finish", "foo bar");
    assert.throws(() => invalid.commit(), { code: "argument.invalid", edit: 1 });
    assert.equal(stage.prim("/Model"), null);
  });

  it("keeps the common API strict while editing a non-common op in place", () => {
    const bytes = new TextEncoder().encode(`#usda 1.0
def Xform "Model" {
    float3 xformOp:translate = (1, 2, 3)
    float3 xformOp:scale = (2, 2, 2)
    uniform token[] xformOpOrder = ["!resetXformStack!", "xformOp:scale", "xformOp:translate"]
}
`);
    using stage = ls.open({ identifier: "model.usda", bytes });
    assert.throws(() => stage.apply([{ type: "setTranslate", path: "/Model", value: [4, 5, 6] }]),
      { code: "xform.incompatible_ops" });
    using edit = stage.edit();
    const model = edit.prim("/Model");
    model.translate(7, 8, 9);
    model.translate(10, 11, 12, 24);
    using receipt = edit.commit();
    const result = text(stage);
    assert.match(result, /float3 xformOp:translate = \(7, 8, 9\)/);
    assert.match(result, /24: \(10, 11, 12\)/);
    assert.match(result, /\["!resetXformStack!", "xformOp:scale", "xformOp:translate"\]/);
  });
});

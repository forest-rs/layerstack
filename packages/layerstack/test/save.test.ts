// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { LayerstackError, loadLayerstack } from "../dist/index.js";
import type { Layerstack, Stage } from "../dist/index.js";
import { bytes, mockSource, scene, usdz } from "./fixtures.ts";

const layerstack: Layerstack = await loadLayerstack();
const decoder = new TextDecoder();

/** The fixture scene, every dependency resolved. */
async function resolvedScene(root: Uint8Array = bytes("scene.usda"), identifier = "scene.usda"): Promise<Stage> {
  const stage = layerstack.open({ identifier, bytes: root });
  await stage.resolve(mockSource(scene));
  assert.ok(stage.status().complete);
  return stage;
}

/** What the stage composes, as text: its flattened USDA. */
function composed(stage: Stage): string {
  const flat = stage.exportFlattened("usda");
  assert.ok(flat.lossless, JSON.stringify(flat.lost));
  return decoder.decode(flat.bytes);
}

async function failure(f: () => unknown): Promise<LayerstackError> {
  try {
    await f();
  } catch (error) {
    assert.ok(error instanceof LayerstackError, `expected a LayerstackError, got ${String(error)}`);
    return error;
  }
  assert.fail("expected a LayerstackError");
}

describe("saving", () => {
  it("writes an asset edited through its reference, and lists dirty layers it skips", async () => {
    using stage = await resolvedScene();
    const radius = stage.attribute("/Ball.radius")?.explain()?.opinions[0];
    assert.equal(radius?.layer.identifier, "parts/ball.usda");
    assert.ok(radius?.editTarget);
    stage.apply([{ type: "setValue", path: "/Ball.radius", value: { type: "double", value: 0.75 } }], radius.editTarget).release();
    const saved = stage.save();
    assert.deepEqual(saved.written.map((layer) => layer.identifier), ["parts/ball.usda"]);
    assert.match(decoder.decode(saved.written[0]?.bytes), /double radius = 0.75/);

    stage.apply([{ type: "setValue", path: "/Ball.radius", value: { type: "double", value: 1 } }], radius.editTarget).release();
    const sub = stage.layers().find((layer) => layer.identifier === "sub.usda");
    assert.ok(sub);
    stage.apply([{ type: "setValue", path: "/Ball.size", value: { type: "double", value: 6 } }], sub).release();
    stage.muteLayer(sub);
    stage.apply([{ type: "removeReference", path: "/Ball", asset: "./parts/ball.usda", primPath: "/Ball" }]).release();
    const skipping = stage.save();
    assert.deepEqual(skipping.written.map((layer) => layer.identifier), ["scene.usda"]);
    assert.deepEqual(
      skipping.skipped.map(({ layer, reason }) => `${layer.identifier} ${reason}`).sort(),
      ["parts/ball.usda unused", "sub.usda muted"],
    );
    assert.equal(stage.isDirty(radius.layer), true, "left dirty");
    assert.deepEqual(stage.save(radius.layer).written.map((layer) => layer.identifier), ["parts/ball.usda"]);
  });

  it("hands the host each dirty layer, and reopening the saved bytes gives the same stage", async () => {
    using stage = await resolvedScene();
    stage
      .apply([
        { type: "setValue", path: "/Ball.size", value: { type: "double", value: 7 } },
        { type: "definePrim", path: "/Garden/Clover", typeName: "Xform" },
      ], stage.root)
      .release();
    assert.ok(stage.isDirty(stage.root));
    const before = layerstack.transfer().bytesOut;
    const saved = stage.save();
    assert.deepEqual(
      saved.written.map((layer) => layer.identifier),
      ["scene.usda"],
      "only the edited root was dirty",
    );
    assert.deepEqual(saved.failures, []);
    assert.deepEqual(saved.anonymous, []);
    assert.deepEqual(saved.skipped, []);
    const [root] = saved.written;
    assert.ok(root);
    assert.equal(root.layer, stage.root);
    assert.equal(saved.bytes, root.bytes.byteLength);
    assert.equal(layerstack.transfer().bytesOut - before, saved.bytes);
    assert.equal(stage.isDirty(stage.root), false);
    assert.match(decoder.decode(root.bytes), /double size = 7/);
    assert.deepEqual(stage.save().written, [], "nothing is dirty now");

    using reopened = await resolvedScene(root.bytes);
    assert.equal(composed(reopened), composed(stage));
    assert.deepEqual(reopened.attribute("/Ball.size")?.get(), { kind: "scalar", type: "double", value: 7 });
    assert.ok(reopened.prim("/Garden/Clover"));
  });

  it("saves one layer when asked, and refuses another stage's", async () => {
    using stage = await resolvedScene();
    const sub = stage.layers().find((layer) => layer.identifier === "sub.usda");
    assert.ok(sub);
    stage.apply([{ type: "setValue", path: "/Ball.size", value: { type: "double", value: 6 } }], sub).release();
    stage.apply([{ type: "setActive", path: "/Garden", active: false }], stage.root).release();
    const saved = stage.save(sub);
    assert.deepEqual(
      saved.written.map((layer) => layer.identifier),
      ["sub.usda"],
    );
    assert.ok(stage.isDirty(stage.root), "the root was not asked for");
    using other = await resolvedScene();
    assert.equal((await failure(() => other.save(sub))).code, "layer.affinity");
  });

  it("lists the session layer as anonymous, and exports it", async () => {
    const pack = usdz([
      ["root.usda", '#usda 1.0\ndef Sphere "Ball" {\n    double radius = 1\n}\n'],
    ]);
    using stage = layerstack.open({ identifier: "ball.usdz", bytes: pack }, { editLayer: "session" });
    const session = stage.editLayer;
    assert.ok(session?.anonymous);
    stage.apply([{ type: "setValue", path: "/Ball.radius", value: { type: "double", value: 2 } }], session).release();
    const saved = stage.save();
    assert.deepEqual(saved.written, []);
    assert.deepEqual(saved.failures, [], "the package was not edited");
    assert.deepEqual(saved.anonymous, [], "a stage's save leaves its session layer alone");
    assert.deepEqual(stage.save(session).anonymous, [session]);
    const text = decoder.decode(stage.exportLayer(session, "usda"));
    assert.match(text, /double radius = 2/);
    assert.ok(stage.isDirty(session), "an export changes nothing");
    const packaged = stage.exportPackage();
    assert.deepEqual(packaged.omitted, [session]);
    assert.ok(packaged.bytes);
    using repackaged = layerstack.open({ identifier: "again.usdz", bytes: packaged.bytes });
    assert.deepEqual(repackaged.attribute("/Ball.radius")?.get(), { kind: "scalar", type: "double", value: 1 }, "the package as read");
    using flat = layerstack.open({ identifier: "flat.usda", bytes: stage.exportFlattened().bytes });
    assert.deepEqual(flat.attribute("/Ball.radius")?.get(), { kind: "scalar", type: "double", value: 2 }, "the flattened stage has the edit");
  });

  it("leaves a sublayer authored on the session layer, as it leaves the session layer", async () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") }, { editLayer: "session" });
    const session = stage.editLayer;
    assert.ok(session?.anonymous);
    stage.apply([{ type: "insertSublayer", asset: "patch.usda" }], session).release();
    await stage.resolve(mockSource({ ...scene, "patch.usda": '#usda 1.0\nover "Ball" {\n}\n' }));
    const patch = stage.layers().find((layer) => layer.identifier === "patch.usda");
    assert.ok(patch);
    stage.apply([{ type: "setValue", path: "/Ball.size", value: { type: "double", value: 9 } }], patch).release();
    stage.apply([{ type: "setValue", path: "/Ball.size", value: { type: "double", value: 4 } }], stage.root).release();
    // `UsdStage::Save` leaves the session layer's stack: the patch stays dirty, and is not "skipped" as a muted layer is.
    const saved = stage.save();
    assert.deepEqual(saved.written.map((layer) => layer.identifier), ["scene.usda"]);
    assert.deepEqual(saved.skipped, []);
    assert.ok(stage.isDirty(patch));
    assert.deepEqual(stage.save(patch).written.map((layer) => layer.identifier), ["patch.usda"]);
  });
});

describe("a session layer from bytes", () => {
  const encoder = new TextEncoder();
  const root = '#usda 1.0\ndef "Rock"\n{\n    double size = 1\n}\n';
  const session = '#usda 1.0\n(\n    subLayers = [\n        @./weak.usda@\n    ]\n)\n\nover "Rock"\n{\n    asset look = @./look.png@\n}\n';
  const weak = '#usda 1.0\n\nover "Rock"\n{\n    asset moss = @./moss.png@\n    double size = 2\n}\n';
  const open = () =>
    layerstack.open(
      { identifier: "set/rock.usda", bytes: encoder.encode(root) },
      { sessionLayer: { identifier: "edits/session.usda", bytes: encoder.encode(session) } },
    );

  it("takes the edits, wants its sublayers and anchors their asset paths", () => {
    using stage = open();
    const layer = stage.editLayer;
    assert.ok(layer);
    assert.equal(layer.identifier, "edits/session.usda");
    assert.deepEqual(
      stage.unavailable().map((asset) => asset.identifier),
      ["edits/weak.usda"],
      "its sublayer is a dependency",
    );
    stage.supply("edits/weak.usda", encoder.encode(weak));
    stage.loadSupplied();
    assert.deepEqual(stage.attribute("/Rock.size")?.get(), { kind: "scalar", type: "double", value: 2 }, "the session stack is stronger");
    const flat = stage.exportFlattened();
    assert.ok(flat.lossless, JSON.stringify(flat.lost));
    const written = decoder.decode(flat.bytes);
    assert.match(written, /asset look = @\.\/edits\/look\.png@/);
    assert.match(written, /asset moss = @\.\/edits\/moss\.png@/);
  });

  it("is saved alone, to its identifier", () => {
    using stage = open();
    const layer = stage.editLayer;
    assert.ok(layer);
    stage.apply([{ type: "setValue", path: "/Rock.size", value: { type: "double", value: 3 } }], layer).release();
    assert.deepEqual(stage.save().written, [], "a save of the stage leaves the session layer alone");
    const saved = stage.save(layer);
    assert.deepEqual(saved.anonymous, []);
    assert.deepEqual(saved.written.map((each) => each.identifier), ["edits/session.usda"]);
    assert.match(decoder.decode(saved.written[0]?.bytes), /double size = 3/);
  });

  it("is the edit layer, so editLayer cannot be the root", async () => {
    const error = await failure(() =>
      layerstack.open(
        { identifier: "set/rock.usda", bytes: encoder.encode(root) },
        { editLayer: "root", sessionLayer: { identifier: "edits/session.usda", bytes: encoder.encode(session) } },
      ),
    );
    assert.equal(error.code, "argument.invalid");
    const same = await failure(() =>
      layerstack.open(
        { identifier: "set/rock.usda", bytes: encoder.encode(root) },
        { sessionLayer: { identifier: "set/rock.usda", bytes: encoder.encode(session) } },
      ),
    );
    assert.equal(same.code, "io.rejected", "the root is not its own session layer");
  });
});

describe("exporting", () => {
  it("exports a layer in each format, which reopens", async () => {
    using stage = await resolvedScene();
    for (const format of ["usda", "usdc"] as const) {
      const exported = stage.exportLayer(stage.root, format);
      using copy = await resolvedScene(exported, `copy.${format}`);
      assert.equal(composed(copy), composed(stage), format);
    }
    assert.match(decoder.decode(stage.exportLayer(stage.root, "usda")), /^#usda 1\.0/);
    assert.equal(decoder.decode(stage.exportLayer(stage.root, "usdc").subarray(0, 8)), "PXR-USDC");
    assert.equal((await failure(() => stage.exportLayer(stage.root, "usdz" as "usda"))).code, "argument.invalid");
  });

  it("flattens the composed stage in each format, which reopens with nothing unavailable", async () => {
    using stage = await resolvedScene();
    for (const format of ["usda", "usdc"] as const) {
      const flat = stage.exportFlattened(format);
      assert.ok(flat.lossless);
      using reopened = layerstack.open({ identifier: `flat.${format}`, bytes: flat.bytes });
      assert.deepEqual(reopened.unavailable(), [], "no arcs are left");
      assert.equal(composed(reopened), composed(stage), format);
      assert.deepEqual(reopened.attribute("/Ball.tag")?.get(), { kind: "scalar", type: "token", value: "trim" });
    }
  });

  it("anchors the flattened stage's asset paths to the layers authoring them", () => {
    const text = [
      "#usda 1.0",
      'def "Rock"',
      "{",
      "    asset albedo = @./albedo.png@",
      "    asset lichen = @textures/lichen.png@",
      "    asset moss = @textures/moss.png@",
      "    asset up = @../up.png@",
      "    asset shared = @/shared/stone.png@",
      "    asset remote = @https://example.com/rock.png@",
      "}",
      "",
    ].join("\n");
    using stage = layerstack.open({ identifier: "set/rock.usda", bytes: new TextEncoder().encode(text) });
    stage.supply("set/textures/lichen.png", new Uint8Array());
    const flat = stage.exportFlattened();
    assert.ok(flat.lossless, JSON.stringify(flat.lost));
    const written = decoder.decode(flat.bytes);
    // Relative to the host's root, marked so: `set/albedo.png` would be a search path.
    assert.match(written, /asset albedo = @\.\/set\/albedo\.png@/);
    assert.match(written, /asset lichen = @\.\/set\/textures\/lichen\.png@/, "a search path supplied beside its layer");
    assert.match(written, /asset moss = @textures\/moss\.png@/, "a search path nothing supplied beside its layer is kept");
    assert.match(written, /asset up = @\.\/up\.png@/);
    assert.match(written, /asset shared = @\/shared\/stone\.png@/);
    assert.match(written, /asset remote = @https:\/\/example\.com\/rock\.png@/);
  });

  it("packages a layered stage as a USDZ that reopens complete", async () => {
    using stage = await resolvedScene();
    stage.apply([{ type: "setValue", path: "/Ball.radius", value: { type: "double", value: 3 } }], stage.root).release();
    const packaged = stage.exportPackage();
    assert.ok(packaged.bytes);
    assert.equal(packaged.layers, 4, "the root, its sublayer and two referenced layers");
    assert.deepEqual(packaged.unresolved, []);
    assert.deepEqual(packaged.omitted, []);
    assert.ok(stage.isDirty(stage.root), "packaging saves nothing");
    using reopened = layerstack.open({ identifier: "scene.usdz", bytes: packaged.bytes });
    assert.ok(reopened.status().complete, "every layer is inside the package");
    assert.equal(composed(reopened), composed(stage), "with the unsaved edit");
  });

  it("reports what keeps a package from being made", async () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
    const packaged = stage.exportPackage();
    assert.equal(packaged.bytes, null);
    assert.deepEqual(packaged.unresolved.map((use) => use.assetPath).sort(), ["./parts/ball.usda", "./sub.usda"]);
    assert.ok(packaged.unresolved.every((use) => use.layer === stage.root && use.identifier === "scene.usda" && use.reason.length > 0));
    assert.deepEqual(
      packaged.unresolved.map((use) => use.kind),
      ["unavailable", "unavailable"],
      "a layer the host has not supplied yet is unavailable, not missing",
    );
  });

  it("names the layer of a variant not selected whose dependency keeps a package from being made", () => {
    const text = new TextEncoder();
    const root = [
      "#usda 1.0",
      'def Xform "World" (',
      '    variants = { string look = "plain" }',
      '    prepend variantSets = "look"',
      ") {",
      '    variantSet "look" = {',
      '        "plain" {}',
      '        "fancy" (references = @./fancy.usda@) {}',
      "    }",
      "}",
      "",
    ].join("\n");
    using stage = layerstack.open({ identifier: "world.usda", bytes: text.encode(root) });
    assert.ok(stage.status().complete, "the stage never asks for the layer of the variant not selected");
    // The package holds every variant, as OpenUSD's does: it asks for the layer, then for what that layer names.
    assert.deepEqual(stage.exportPackage().unresolved.map((use) => [use.layer, use.assetPath]), [[stage.root, "./fancy.usda"]]);
    stage.supply("fancy.usda", text.encode('#usda 1.0\n(\n    defaultPrim = "Fancy"\n)\ndef Xform "Fancy" {\n    asset image = @./fancy.png@\n}\n'));
    const wanting = stage.exportPackage();
    assert.equal(wanting.bytes, null);
    assert.deepEqual(
      wanting.unresolved.map((use) => [use.layer, use.identifier, use.assetPath]),
      [[null, "fancy.usda", "./fancy.png"]],
      "a layer the stage does not hold is named, not handed out",
    );
    assert.equal(wanting.unresolved[0]!.kind, "unavailable");
    stage.supply("fancy.usda", text.encode('#usda 1.0\n(\n    defaultPrim = "Fancy"\n)\ndef Xform "Fancy" {\n    asset image = @./fancy.png@\n}\n'));
    stage.supply("fancy.png", new Uint8Array([1, 2, 3]));
    const packaged = stage.exportPackage();
    assert.ok(packaged.bytes, JSON.stringify(packaged.unresolved.map((use) => use.reason)));
    assert.equal(packaged.layers, 2);
    assert.equal(packaged.assets, 1);
  });

  it("flattens with an asset path it cannot anchor reported, and every other path anchored", () => {
    const text = new TextEncoder();
    const root = '#usda 1.0\ndef "Model" (\n    references = @./assets/model.usda@\n) {\n}\n';
    const model = '#usda 1.0\n(\n    defaultPrim = "Model"\n)\ndef Xform "Model" {\n    asset bark = @./textures/bark.png@\n    asset leaf = @./textures/leaf.png@\n}\n';
    using stage = layerstack.open({ identifier: "root.usda", bytes: text.encode(root) }, { editLayer: "session" });
    stage.supply("assets/model.usda", text.encode(model));
    stage.loadSupplied();
    assert.ok(stage.exportFlattened().lossless);
    // A path relative to the anonymous session layer has nothing to be anchored to.
    stage.apply([{ type: "setValue", path: "/Model.leaf", value: { type: "asset", value: "./other.png" } }]).release();
    const flat = stage.exportFlattened();
    assert.equal(flat.lossless, false);
    assert.deepEqual(flat.lost.map((loss) => loss.path), ["/Model.leaf"]);
    const written = decoder.decode(flat.bytes);
    assert.match(written, /asset leaf = @\.\/other\.png@/, "written as authored");
    assert.match(written, /asset bark = @\.\/assets\/textures\/bark\.png@/, "the model's own path is anchored all the same");
  });
});

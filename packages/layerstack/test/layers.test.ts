// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { LayerstackError, loadLayerstack } from "../dist/index.js";
import { bytes, mockSource, scene } from "./fixtures.ts";

const layerstack = await loadLayerstack();

function failure(f: () => unknown): LayerstackError {
  try {
    f();
  } catch (error) {
    assert.ok(error instanceof LayerstackError, String(error));
    return error;
  }
  assert.fail("expected a LayerstackError");
}

describe("layers by id", () => {
  it("gives the same layer for an id, one reached through an arc included", async () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
    await stage.resolve(mockSource(scene));
    for (const layer of stage.layers()) assert.equal(stage.layer(layer.id), layer);
    const explained = stage.attribute("/Ball.radius")?.explain();
    assert.ok(explained);
    assert.deepEqual(
      explained.opinions.map((opinion) => stage.layer(opinion.layer.id).identifier),
      ["parts/ball.usda"],
      "the referenced layer's opinion",
    );
  });

  it("refuses an id the stage holds no layer for", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
    const unknown = failure(() => stage.layer(2n ** 64n - 1n));
    assert.equal(unknown.code, "layer.unknown");
    assert.equal(unknown.operation, "layer");
    assert.equal(failure(() => stage.layer(1 as unknown as bigint)).code, "argument.invalid");
    stage.free();
    assert.equal(failure(() => stage.layer(0n)).code, "stage.disposed");
  });
});

describe("external asset dependencies", () => {
  it("wants a look's include, reads the look with it and lists it", async () => {
    const files: Record<string, string> = {
      "scene.usda": '#usda 1.0\ndef "Looks" (prepend references = @looks/look.mtlx@) {}\n',
      "looks/look.mtlx": `<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib/defs.mtlx" />
  <surfacematerial name="M" type="material" />
</materialx>`,
      "looks/lib/defs.mtlx": `<materialx version="1.39">
  <standard_surface name="SR" type="surfaceshader" />
</materialx>`,
    };
    const encode = (identifier: string) => new TextEncoder().encode(files[identifier]);
    using stage = layerstack.open({ identifier: "scene.usda", bytes: encode("scene.usda") });
    stage.supply("looks/look.mtlx", encode("looks/look.mtlx"));
    stage.loadSupplied();
    // The include is wanted under its own identifier, for the reference
    // that wants the look.
    assert.deepEqual(
      stage.unavailable().map(({ identifier, assetPath }) => [identifier, assetPath]),
      [["looks/lib/defs.mtlx", "looks/look.mtlx"]],
    );
    assert.equal(stage.prim("/Looks/Materials/M"), null);
    const source = mockSource(files);
    await stage.resolve(source);
    assert.deepEqual(source.asked, ["looks/lib/defs.mtlx"]);
    assert.notEqual(stage.prim("/Looks/Materials/M"), null);
    const look = stage.layers().find((layer) => layer.identifier === "looks/look.mtlx")!;
    assert.deepEqual(stage.externalAssetDependencies(look), [
      { identifier: "looks/lib/defs.mtlx", assetPath: "lib/defs.mtlx", anchor: null, error: null },
    ]);
    assert.deepEqual(stage.externalAssetDependencies(stage.root), []);
  });

  const look = (includes: string[], elements: string) =>
    `<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">${includes
      .map((href) => `<xi:include href="${href}"/>`)
      .join("")}${elements}</materialx>`;
  const constant = (name: string, value: number) =>
    `<constant name="${name}" type="float"><input name="value" type="float" value="${value}"/></constant>`;
  const value = (stage: { attribute(path: string): { get(): unknown } | null }, name: string) => {
    const read = stage.attribute(`/MaterialX/NodeGraphs/${name}.inputs:value`)?.get() as
      | { kind: string; value: unknown }
      | undefined;
    return read?.kind === "scalar" ? read.value : null;
  };

  it("opens a root waiting on its includes empty, and resolves it", async () => {
    const files: Record<string, string> = {
      "looks/look.mtlx": look(["lib/a.mtlx", "lib/b.mtlx"], constant("own", 1)),
      "looks/lib/a.mtlx": look([], constant("a", 2)),
      "looks/lib/b.mtlx": look([], constant("b", 3)),
    };
    const encode = (identifier: string) => new TextEncoder().encode(files[identifier]);
    using stage = layerstack.open({ identifier: "looks/look.mtlx", bytes: encode("looks/look.mtlx") });
    // Both includes are asked for at once, as the root's dependencies; the
    // root is empty until they arrive.
    assert.deepEqual(
      stage.unavailable().map(({ identifier, assetPath, usedBy, anchor }) => [identifier, assetPath, usedBy, anchor]),
      [
        ["looks/lib/a.mtlx", "lib/a.mtlx", "dependency", stage.root],
        ["looks/lib/b.mtlx", "lib/b.mtlx", "dependency", stage.root],
      ],
    );
    assert.equal(stage.prim("/MaterialX"), null);
    const source = mockSource(files);
    await stage.resolve(source);
    assert.deepEqual(source.asked, ["looks/lib/a.mtlx", "looks/lib/b.mtlx"]);
    assert.deepEqual(stage.unavailable(), []);
    assert.deepEqual([value(stage, "own"), value(stage, "a"), value(stage, "b")], [1, 2, 3]);
    assert.deepEqual(
      stage.externalAssetDependencies(stage.root).map(({ identifier }) => identifier),
      ["looks/lib/a.mtlx", "looks/lib/b.mtlx"],
    );
  });

  it("keeps a layer whose reload needs a file not supplied yet, and reads it once it is", async () => {
    const files: Record<string, string> = {
      "look.mtlx": look(["lib/defs.mtlx"], ""),
      "lib/defs.mtlx": look([], constant("k", 1)),
    };
    const encode = (identifier: string) => new TextEncoder().encode(files[identifier]);
    using stage = layerstack.open({ identifier: "look.mtlx", bytes: encode("look.mtlx") });
    await stage.resolve(mockSource(files));
    assert.equal(value(stage, "k"), 1);
    // The include changes, and now includes a file the host has not
    // supplied: the layer keeps what it had, and the file is asked for.
    files["lib/defs.mtlx"] = look(["more.mtlx"], constant("k", 2));
    files["lib/more.mtlx"] = look([], constant("m", 5));
    stage.supply("lib/defs.mtlx", encode("lib/defs.mtlx"));
    const reloaded = stage.reload();
    assert.deepEqual(reloaded.reloaded, []);
    assert.deepEqual(
      reloaded.failures.map(({ code, identifier }) => [code, identifier]),
      [["io.unavailable", "lib/more.mtlx"]],
    );
    assert.equal(value(stage, "k"), 1);
    assert.deepEqual(
      stage.unavailable().map(({ identifier, assetPath, usedBy }) => [identifier, assetPath, usedBy]),
      [["lib/more.mtlx", "more.mtlx", "dependency"]],
    );
    const source = mockSource(files);
    await stage.resolve(source);
    assert.deepEqual(source.asked, ["lib/more.mtlx"]);
    assert.deepEqual([value(stage, "k"), value(stage, "m")], [2, 5]);
    assert.deepEqual(stage.unavailable(), []);
  });
});

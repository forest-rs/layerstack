// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { it } from "node:test";

import { decodeHalf, formatValue, loadLayerstack } from "../dist/index.js";

it("decodes finite, subnormal and special half floats", () => {
  assert.equal(decodeHalf(0x3c00), 1);
  assert.equal(decodeHalf(0xc000), -2);
  assert.equal(decodeHalf(0x0001), 2 ** -24);
  assert.equal(decodeHalf(0x8000), -0);
  assert.equal(decodeHalf(0xfc00), -Infinity);
  assert.ok(Number.isNaN(decodeHalf(0x7e00)));
  assert.throws(() => decodeHalf(0x10000), { code: "argument.invalid" });
});

it("formats typed array elements without releasing the handle", async () => {
  const layerstack = await loadLayerstack();
  const bytes = new TextEncoder().encode(`#usda 1.0
def "Prim" {
    half2[] pairs = [(1, -2), (3, 4)]
}
`);
  using stage = layerstack.open({ identifier: "display.usda", bytes });
  const value = stage.attribute("/Prim.pairs")?.get();
  assert.ok(value?.kind === "array");
  using array = value.array;
  assert.equal(formatValue(value, 1), "[(1, -2), … (1 more)]");
  assert.equal(formatValue(value, 0), "[… (2 more)]");
  assert.equal(array.released, false);
  assert.equal(formatValue({ kind: "scalar", type: "int64", value: 9007199254740993n }), "9007199254740993");
  assert.equal(formatValue(null), "None");
});

it("formats floats, quaternion tuples and asset paths as USD display text", async () => {
  const layerstack = await loadLayerstack();
  using stage = layerstack.open({
    identifier: "display.usda",
    bytes: new TextEncoder().encode(`#usda 1.0
def "Prim" {
    float opacity = 0.8
    color3f color = (0.8, 0.2, 0.1)
    quatf rotation = (1, 0.8, 0.2, 0.1)
    quatf[] rotations = [(1, 0.8, 0.2, 0.1)]
    asset texture = @image.png@
    asset[] textures = [@image.png@, @@@image@2.png@@@]
}
`),
  });
  for (const [name, expected] of [
    ["opacity", "0.8"],
    ["color", "(0.8, 0.2, 0.1)"],
    ["rotation", "(1, 0.8, 0.2, 0.1)"],
    ["rotations", "[(1, 0.8, 0.2, 0.1)]"],
    ["texture", "@image.png@"],
    ["textures", "[@image.png@, @@@image@2.png@@@]"],
  ]) {
    const value = stage.attribute("/Prim." + name)?.get();
    assert.ok(value);
    using handle = value.kind === "array" ? value.array : undefined;
    assert.equal(formatValue(value), expected, name);
  }
  assert.equal(formatValue({ kind: "scalar", type: "double", value: Math.fround(0.8) }), "0.800000011920929");
  assert.equal(formatValue({ kind: "scalar", type: "float", value: -0 }), "-0");
});

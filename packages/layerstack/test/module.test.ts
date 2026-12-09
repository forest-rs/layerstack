// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { it } from "node:test";

import { LayerstackError, loadLayerstack } from "../dist/index.js";

it("shares a fresh instance after a trap and leaves old handles invalid", async () => {
  const first = await loadLayerstack();
  const root = { identifier: "root.usda", bytes: new TextEncoder().encode('#usda 1.0\ndef "Old" {\n    int[] data = [1, 2]\n}\n') };
  using old = first.open(root);
  using original = old.attribute("/Old.data")!.array()!;
  const originalMemory = original.view();
  assert.ok(ArrayBuffer.isView(originalMemory));
  assert.equal(first.trapped(), false);
  const trap = new WebAssembly.RuntimeError("unreachable");
  assert.throws(
    () => old.withNative("test.trap", () => { throw trap; }),
    (error) => error instanceof LayerstackError && error.code === "module.trapped" && error.cause === trap,
  );
  assert.equal(first.trapped(), true);

  const [next, concurrent] = await Promise.all([loadLayerstack(), loadLayerstack()]);
  assert.notEqual(next, first);
  assert.equal(next, concurrent);
  assert.equal(next.trapped(), false);
  assert.equal(next.transfer().bytesIn, 0);
  using stage = next.open({ ...root, bytes: new TextEncoder().encode('#usda 1.0\ndef "New" {\n    int[] data = [3, 4]\n}\n') });
  using replacement = stage.attribute("/New.data")!.array()!;
  const replacementMemory = replacement.view();
  assert.ok(ArrayBuffer.isView(replacementMemory));
  assert.notEqual(replacementMemory.buffer, originalMemory.buffer);
  assert.ok(stage.prim("/New"));
  assert.equal(stage.prim("/Old"), null);
  assert.throws(() => old.status(), LayerstackError);
});

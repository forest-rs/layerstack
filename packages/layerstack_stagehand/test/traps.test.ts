// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { it } from "node:test";
import type { Runtime } from "../dist/native.js";
import { Stagehand, StagehandError, loadStagehand } from "../dist/index.js";

it("records an unclassified build trap, poisons the instance and preserves the original error", async (test) => {
  const before = new Stagehand();
  const stagehand = await loadStagehand();
  assert.ok(before.pointShape("discs").indices.length > 0);
  const after = new Stagehand();
  assert.ok(after.pointShape("discs").indices.length > 0);
  assert.equal(stagehand.trapped(), false);
  const { MeshBuilder, StagehandMesh: NativeMesh, trapCause } =
    (stagehand as typeof stagehand & { runtime: Runtime }).runtime.bindings;
  const input = {
    faceVertexCounts: Int32Array.of(3),
    faceVertexIndices: Int32Array.of(0, 1, 2),
    points: Float32Array.of(0, 0, 0, 1, 0, 0, 0, 1, 0),
  };
  using mesh = stagehand.buildMesh(input);

  const original = new WebAssembly.RuntimeError("unreachable");
  // The exported panic state remains empty for a trap outside Rust's panic handler.
  test.mock.method(MeshBuilder.prototype, "build", () => { throw original; });
  const failed = (operation: string) => (error: unknown) =>
    error instanceof StagehandError &&
    error.code === "module.trapped" &&
    error.message.startsWith(`${operation}:`) &&
    error.cause === original;

  assert.throws(() => stagehand.buildMesh(input), failed("buildMesh"));
  assert.equal(trapCause(), 0);
  assert.equal(stagehand.trapCause(), "unknown");
  assert.throws(() => stagehand.pointShape("discs"), failed("pointShape"));
  assert.throws(() => mesh.refill(input.points), failed("refill"));
  assert.equal(stagehand.trapped(), true);

  const [fresh, concurrent] = await Promise.all([loadStagehand(), loadStagehand()]);
  assert.equal(fresh, concurrent);
  assert.notEqual(fresh, stagehand);
  assert.equal(fresh.trapped(), false);
  assert.equal(before.trapped(), true);
  assert.equal(after.trapped(), true);
  assert.ok(new Stagehand().pointShape("discs").indices.length > 0);
  using replacement = fresh.buildMesh(input);
  assert.deepEqual(replacement.indices, mesh.indices);
  assert.throws(() => mesh.refill(input.points), failed("refill"));

  const free = test.mock.method(NativeMesh.prototype, "free");
  mesh.dispose();
  replacement.refill(input.points);
  assert.equal(free.mock.callCount(), 0, "disposal must leave the trapped instance alone");
});

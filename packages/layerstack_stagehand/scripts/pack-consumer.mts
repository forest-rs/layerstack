// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { loadLayerstack } from "@forest-rs/layerstack";
import { loadStagehand, readMesh } from "@forest-rs/layerstack_stagehand";

const layerstack = await loadLayerstack();
const stagehand = await loadStagehand();
const bytes = new TextEncoder().encode(`#usda 1.0
def Mesh "Face" {
    uniform token subdivisionScheme = "none"
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    int[] faceVertexCounts = [4]
    int[] faceVertexIndices = [0, 1, 2, 3]
}
`);
const stage = layerstack.open({ identifier: "scene.usda", bytes });
try {
  const input = readMesh(stage, "/Face");
  assert.ok(input);
  const mesh = stagehand.buildMesh(input);
  try {
    assert.equal(mesh.report?.triangles, 2);
    assert.equal(mesh.positions.length, 12);
    assert.equal(mesh.indices.length, 6);
  } finally {
    mesh.dispose();
  }

  const list = stagehand.drawList(stage);
  try {
    const diff = list.refresh();
    assert.equal(diff.added.length, 1);
    assert.equal(list.items()[0]?.prim, "/Face");
  } finally {
    list.dispose();
  }
} finally {
  stage.free();
}

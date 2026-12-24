// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import { loadLayerstack } from "@forest-rs/layerstack";
import type { Changes } from "@forest-rs/layerstack";
import { loadStagehand } from "../dist/index.js";

const layerstack = await loadLayerstack();
const stagehand = await loadStagehand();
const bytes = readFileSync(new URL("../../../layerstack_stagehand/tests/data/fields.usda", import.meta.url));
const plate = "/World/Plate";

for (const vertexFormat of ["compact", "float32"] as const) {
  it(`retains a shared source surface only on request (${vertexFormat})`, () => {
    const stage = layerstack.open({ identifier: "fields.usda", bytes });
    const plain = stagehand.drawList(stage, { vertexFormat });
    const list = stagehand.drawList(stage, { vertexFormat, mesh: { retainSurface: true } });
    try {
      plain.refresh();
      assert.equal(plain.buffers(plain.items()[0]!.buffer)!.mesh.surface, null);
      list.refresh();
      const key = list.items()[0]!.buffer;
      const buffer = list.buffers(key)!;
      assert.equal(buffer.vertices.count, 4);
      const surface = buffer.mesh.surface!;
      assert.deepEqual([...surface.faces], [0, 1]);
      assert.deepEqual([...surface.corners], [0, 1, 2, 3, 4, 5]);
      assert.deepEqual([...surface.points], [0, 1, 2, 0, 2, 3]);
      assert.equal(list.cost().total.gpuBytes, plain.cost().total.gpuBytes);
      assert.equal(list.cost().total.cpuBytes - plain.cost().total.cpuBytes, vertexFormat === "compact" ? 56 : 48);
      assert.deepEqual(list.estimate().total, list.cost().total);
      assert.equal(list.release(key, buffer.revision), true);

      const overlay = () => {
        const value = stage.primvar(plate, "heat")!.flattened();
        assert.ok(value?.kind === "array");
        try {
          const heat = value.array.copy();
          assert.ok(heat instanceof Float32Array);
          const layout = surface.packBy((_point, _face, corner) => heat[corner]);
          const values = Float32Array.from(layout.vertices, (offset) => heat[surface.corners[offset]!]!);
          assert.deepEqual(Array.from(layout.indices, (i) => values[i]), Array.from(heat));
          return [...values];
        } finally {
          value.array.release();
        }
      };
      assert.deepEqual(overlay(), [1, 2, 3, 4]);
      const heard: Changes[] = [];
      stage.onChange((changes) => heard.push(changes));
      stage.apply([{
        type: "setValue", path: plate + ".primvars:heat:indices", value: { type: "int[]", value: [0, 1, 2, 0, 4, 3] },
      }], stage.root).release();
      const diff = list.applyChanges(heard[0]!);
      assert.equal(diff.work.itemsRead, 0);
      assert.equal(list.buffers(key)!.mesh.surface, surface);
      assert.deepEqual(overlay(), [1, 2, 3, 9, 4]);
    } finally {
      list.dispose();
      plain.dispose();
      stage.free();
    }
  });
}

for (const [name, type] of [["normals", "normal3f"], ["displayColor", "color3f"]] as const) {
  it(`rebuilds a welded surface when animated ${name} split one corner`, () => {
    const shared = "(0, 0, 1)";
    const values = (other: string) => [shared, shared, shared, shared, other, shared].join(", ");
    const scene = bytes.toString().replace("        float[] primvars:heat =", `
        ${type}[] primvars:${name} (
            interpolation = "faceVarying"
        )
        ${type}[] primvars:${name}.timeSamples = {
            1: [${values(shared)}],
            2: [${values("(0, 1, 0)")}],
        }
        float[] primvars:heat =`);
    using stage = layerstack.open({ identifier: "seam.usda", bytes: new TextEncoder().encode(scene) });
    using list = stagehand.drawList(stage, { time: 1, vertexFormat: "float32" });
    const mesh = () => list.buffers(list.items()[0]!.buffer)!.mesh;
    list.refresh();
    assert.equal(mesh().vertexPoints!.length, 4);
    list.setTime(2);
    assert.equal(mesh().vertexPoints!.length, 5);
    const field = name === "normals" ? mesh().normals : mesh().colors!;
    assert.deepEqual(Array.from(mesh().indices, (vertex) => field[3 * vertex + 1]), [0, 0, 0, 0, 1, 0]);
    list.setTime(1);
    assert.equal(mesh().vertexPoints!.length, 4);
  });
}

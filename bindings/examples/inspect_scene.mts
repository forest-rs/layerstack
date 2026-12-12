// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { readFile, realpath } from "node:fs/promises";
import { basename, dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { loadLayerstack } from "../../packages/layerstack/dist/index.js";

if (!process.argv[2]) throw new Error("Usage: node inspect_scene.mts SCENE");
const scene = await realpath(process.argv[2]);
const directory = dirname(scene);
const layerstack = await loadLayerstack();
using stage = layerstack.open({ identifier: basename(scene), bytes: await readFile(scene) });

// This example only resolves local dependencies beneath the scene directory.
function inside(path: string) {
  const name = relative(directory, path);
  return !isAbsolute(name) && name !== ".." && !name.startsWith(`..${sep}`);
}
const report = await stage.resolve({
  async fetch(identifier) {
    const path = resolve(directory, identifier);
    if (!inside(path)) return null;
    try {
      const file = await realpath(path);
      return inside(file) ? await readFile(file) : null;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
      throw error;
    }
  },
});
const status = stage.status();
if (report.failures.length || status.compositionErrors.length || !status.complete) {
  throw new Error(`Incomplete stage: ${JSON.stringify({ failures: report.failures, errors: status.compositionErrors, unresolved: status.unresolved.map(a => a.assetPath) })}`);
}

// All three batches preserve input order. Keep the reads together without an await.
const paths = stage.primPaths({ isA: "Mesh" });
const matrices = stage.worldTransforms(paths);
const { alignedRanges, failures } = stage.inspectWorldBounds(paths);
const errors = new Map(failures.map(({ index, code, message }) => [index, { code, message }]));
const bindings = stage.boundMaterials(paths);
const meshes = paths.map((path, i) => {
  const box = alignedRanges.subarray(6 * i, 6 * (i + 1));
  const empty = box[0] > box[3] || box[1] > box[4] || box[2] > box[5];
  const binding = bindings[i];
  return {
    path,
    matrix: Array.from(matrices.subarray(16 * i, 16 * (i + 1))),
    min: empty ? null : Array.from(box.subarray(0, 3)),
    max: empty ? null : Array.from(box.subarray(3)),
    boundsError: errors.get(i) ?? null,
    target: binding?.target ?? null,
    resolved: binding ? binding.material !== null : null,
  };
});
console.log(JSON.stringify(meshes, null, 2));

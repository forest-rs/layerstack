// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Place three copies of the Python layout along an aisle. Only the host
// reads files. The Wasm stage sees the same relative identifiers as a browser.
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { loadLayerstack } from "../../packages/layerstack/dist/index.js";

const directory = process.argv[2];
if (!directory) throw new Error("Usage: node arrange_market.mts DIRECTORY");
const layerstack = await loadLayerstack();
const identifier = "aisle.usda";
using stage = layerstack.create(identifier);
using edit = stage.edit();
edit.setUpAxis("Y");
edit.setMetersPerUnit(1);
edit.defineXform("/Aisle").makeDefault();

for (const [index, z] of [-4, 0, 4].entries()) {
  const stall = edit.defineXform(`/Aisle/Stall${index + 1}`);
  stall.addReference("./market.usda");
  stall.translate(0, 0, z);
}
using receipt = edit.commit();
const report = await stage.resolve({
  async fetch(identifier) {
    if (identifier !== "market.usda" && identifier !== "canopy.usdc") return null;
    return readFile(join(directory, identifier));
  },
});
if (report.failures.length || stage.unavailable().length) {
  throw new Error(`Incomplete aisle: ${JSON.stringify(report.failures)}`);
}

for (const index of [1, 2, 3]) {
  for (const side of ["East", "West"]) {
    const roof = `/Aisle/Stall${index}/${side}/Roof`;
    const value = stage.attribute(`${roof}.points`)?.get();
    if (value?.kind !== "array") throw new Error(`Missing geometry at ${roof}`);
    using points = value.array;
    if (!points.length) throw new Error(`Empty roof at ${roof}`);
  }
}
const output = join(directory, identifier);
await writeFile(output, stage.exportLayer(stage.root, "usda"));
console.log(`Wrote ${output} with six roofs from ${report.fetched} shared assets`);

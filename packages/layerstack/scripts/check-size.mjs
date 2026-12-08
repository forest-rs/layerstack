// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Reports the default module's sizes and fails over the budget in
// size-budget.json, and the size of the MaterialX attribute table beside
// it. Run after `npm run build:wasm`.
//
// The table has no budget: it is fetched only by
// `ShaderNodeRegistry.registerMaterialXStandardLibrary()`, and its contents are the attributes
// of the pinned MaterialX library that usdMtlx reads, which change only
// with the pin or that list, both reviewed in the generator's output.
import { readFileSync, writeFileSync } from "node:fs";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const root = new URL("../", import.meta.url);
const budget = JSON.parse(readFileSync(new URL("size-budget.json", root), "utf8"));
const optimized = readFileSync(new URL("wasm/layerstack_bg.wasm", root));
const unoptimized = readFileSync(new URL("wasm/layerstack_bg.unoptimized.wasm", root));
const attributes = readFileSync(new URL("wasm/materialx_attributes.txt", root));
const compressed = (bytes) => ({
  gzip: gzipSync(bytes, { level: 9 }).byteLength,
  brotli: brotliCompressSync(bytes, {
    params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: bytes.byteLength },
  }).byteLength,
});
const sizes = {
  raw: unoptimized.byteLength,
  optimized: optimized.byteLength,
  ...compressed(optimized),
  materialxAttributes: { raw: attributes.byteLength, ...compressed(attributes) },
};
writeFileSync(new URL("wasm/sizes.json", root), `${JSON.stringify(sizes, null, 2)}\n`);
const mb = (bytes) => `${(bytes / 1e6).toFixed(3)} MB`;
console.log(
  `layerstack_bg.wasm: raw ${mb(sizes.raw)}, wasm-opt ${mb(sizes.optimized)}, gzip ${mb(sizes.gzip)}, brotli ${mb(sizes.brotli)}`,
);
const table = sizes.materialxAttributes;
console.log(`materialx_attributes.txt: raw ${mb(table.raw)}, gzip ${mb(table.gzip)}, brotli ${mb(table.brotli)}`);
let over = false;
for (const key of ["optimized", "gzip"]) {
  if (sizes[key] > budget[key]) {
    console.error(`over budget: ${key} ${mb(sizes[key])} > ${mb(budget[key])}`);
    over = true;
  }
}
process.exit(over ? 1 : 0);

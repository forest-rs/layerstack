// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { build } from "vite";

// Vite can emit the default Wasm asset before dropping an unused loader.
// Exercise the real export map and check emitted files, including orphan assets.
async function wasmAssets(entry: string) {
  const result = await build({
    configFile: false,
    publicDir: false,
    logLevel: "error",
    build: {
      write: false,
      assetsInlineLimit: 0,
      rolldownOptions: {
        input: fileURLToPath(import.meta.resolve(entry)),
        preserveEntrySignatures: "strict",
      },
    },
  });
  assert.ok("output" in result);
  const files = result.output;
  assert.ok(files.some((file) => file.type === "chunk" && file.exports.includes("Layerstack")));
  return files.filter((file) => file.fileName.endsWith(".wasm"));
}

assert.equal((await wasmAssets("@forest-rs/layerstack")).length, 1);
assert.deepEqual(await wasmAssets("@forest-rs/layerstack/embedded"), []);

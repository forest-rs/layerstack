// Copyright 2027 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { defineConfig } from "vite";

export default defineConfig({
  base: "./",
  build: { license: { fileName: "licenses.md" } },
  // Keep each Wasm file next to its loader during development.
  optimizeDeps: { exclude: ["@forest-rs/layerstack", "@forest-rs/layerstack_stagehand"] },
});

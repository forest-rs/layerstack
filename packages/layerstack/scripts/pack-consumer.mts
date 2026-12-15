// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { Layerstack, loadLayerstack } from "@forest-rs/layerstack";
import { Layerstack as Embedded } from "@forest-rs/layerstack/embedded";
import type { NativeModule } from "@forest-rs/layerstack/native";

assert.equal(Embedded, Layerstack);
await import("@forest-rs/layerstack/native");
const load: (native?: NativeModule) => ReturnType<typeof loadLayerstack> = loadLayerstack;
const layerstack = await load();
{
  using market = layerstack.create("market.usda");
  using edit = market.edit();
  edit.defineXform("/Market").makeDefault();
  const roof = edit.defineMesh("/Market/East/Roof");
  roof.addReference("./canopy.usdc", "/Canopy");
  roof.translate(2.25, 0, 0);
  using receipt = edit.commit();
  assert.equal(receipt.unavailable[0]?.identifier, "canopy.usdc");
  assert.equal(market.prim(roof.path)?.typeName, "Mesh");
}
const bytes = new TextEncoder().encode('#usda 1.0\ndef Xform "World" {}\n');
using stage = layerstack.open({ identifier: "smoke.usda", bytes });
assert.equal(stage.prim("/World")?.typeName, "Xform");
// The MaterialX attribute table ships beside the module and is found there.
{
  using registry = layerstack.createShaderNodeRegistry();
  await registry.registerMaterialXStandardLibrary();
  assert.equal(registry.node("ND_image_color3", "mtlx")?.input("file")?.label, "Filename");
}

const main = import.meta.resolve("@forest-rs/layerstack");
for (const file of [
  "LICENSE-APACHE",
  "LICENSE-MIT",
  "LICENSE-TOST-1.0",
  "LICENSE-UNICODE",
  "LICENSE-ZLIB",
  "LICENSE-compiler-builtins",
  "LICENSE-libm",
  "NOTICE",
  "THIRD-PARTY-NOTICES",
]) {
  assert.ok(readFileSync(new URL(`../wasm/licenses/${file}`, main), "utf8").trim(), file);
}

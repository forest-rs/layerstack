// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/**
 * `@forest-rs/layerstack`: open, resolve, inspect and explain USD stages in
 * the browser or Node, over Layerstack compiled to WebAssembly.
 *
 * ```ts
 * const layerstack = await loadLayerstack();
 * using stage = layerstack.open({ identifier: "scene.usda", bytes });
 * await stage.resolve({ fetch: async (id) => new Uint8Array(await (await fetch(id)).arrayBuffer()) });
 * const size = stage.attribute("/World/Rock.size");
 * size?.get();     // { kind: "scalar", type: "double", value: 2 }
 * size?.explain(); // the opinions, strongest first, with layer, arc and role
 *
 * const receipt = stage.apply([
 *   { type: "setValue", path: "/World/Rock.size", value: { type: "double", value: 3 } },
 * ]);
 * receipt.undo(); // returns the receipt that redoes it
 *
 * const { written } = stage.save(); // [{ layer, identifier, bytes }]: persist them
 * const usdz = stage.exportPackage().bytes;
 * ```
 *
 * @module
 */

import { createBindings } from "../wasm/layerstack.js";
import { readFileUrl } from "./assets.js";
import { LayerstackError } from "./errors.js";
import { Layerstack } from "./stage.js";
import type { NativeModule } from "./stage.js";

export * from "./authoring.js";
export { ArrayCopy, ArrayHandle } from "./arrays.js";
export { LayerstackError } from "./errors.js";
export { decodeHalf, formatValue } from "./display-value.js";
export { ChangeIndex } from "./changes.js";
export type { ChangeImpact } from "./changes.js";
export { UndoHistory } from "./history.js";
export type { HistoryMark, HistoryStep, Recorded, UndoHistoryOptions } from "./history.js";
export { Material, Shader, ShaderPort } from "./schemas.js";
export type { PortOptions } from "./schemas.js";
export { ShaderNode, ShaderNodeRegistry } from "./sdr.js";
export type {
  DuplicateNode,
  ImplementationAsset,
  MaterialXDocumentNodes,
  MaterialXNodeIssue,
  MaterialXReadOptions,
  MetadataInput,
  NativeShaderNodeRegistry,
  NodeKey,
  NodeOrigin,
  RegistryUpdate,
  ShaderDefinitionIssue,
  ShaderDefinitionOptions,
  ShaderDefinitions,
  ShaderImplementation,
  ShaderNodeDefinition,
  ShaderNodeLookup,
  ShaderProperty,
  ShaderPropertyDefinition,
  ShaderPropertyOption,
  ShaderSourceRequest,
  SourceAssetKey,
  SourceAssetRequest,
  SourceCodeKey,
  SourceCodeRequest,
  SourceKey,
  UnresolvedInclude,
  VersionFilter,
} from "./sdr.js";
export { Primvar, Xformable } from "./geometry.js";
export { SkinningQuery } from "./skinning.js";
export { fixValidationProblem } from "./validation.js";
export type { ErrorCode, ErrorDetails, HostErrorCode } from "./errors.js";
export {
  ABI,
  Attribute,
  CompositionArc,
  EditReceipt,
  EditTarget,
  Layer,
  Layerstack,
  PACKAGE_VERSION,
  Prim,
  Relationship,
  Stage,
} from "./stage.js";
export type * from "./types.js";

type ModuleSource = URL | string | BufferSource | WebAssembly.Module;
let own: { source: ModuleSource | undefined; pending: Promise<Layerstack> } | undefined;

/**
 * Loads the native module and returns its {@link Layerstack}.
 *
 * - No argument: this package's module (`wasm/layerstack_bg.wasm` beside
 *   it), fetched in a browser and read from disk in Node.
 * - A `URL`, string, `BufferSource` or `WebAssembly.Module`: this package's
 *   glue over that module.
 * - A `NativeModule` (`@forest-rs/layerstack/native`): an initialized
 *   module built by another crate that links `layerstack_wasm`.
 *
 * Calls share this package's live instance. After it traps, the next call
 * starts a fresh instance with empty state and fresh linear memory. By
 * default it uses the same module source as before. Reopen stages on it.
 * A caller supplying a `NativeModule` owns its initialization and recovery.
 *
 * Throws `module.load` when the module cannot be read or instantiated,
 * `module.abi` when it speaks another ABI.
 */
export async function loadLayerstack(source?: ModuleSource | NativeModule): Promise<Layerstack> {
  if (isNativeModule(source)) return new Layerstack(source);

  const cached = own;
  if (cached !== undefined) {
    const instance = await cached.pending;
    if (!instance.trapped()) return instance;
    if (own === cached) own = undefined;
    return loadLayerstack(source ?? cached.source);
  }
  const pending = instantiate(source);
  const next = { source, pending };
  own = next;
  try {
    return await pending;
  } catch (error) {
    if (own === next) own = undefined;
    throw error;
  }
}

async function instantiate(source: ModuleSource | undefined): Promise<Layerstack> {
  const bindings = createBindings();
  let input = source ?? new URL("../wasm/layerstack_bg.wasm", import.meta.url);
  let memory: WebAssembly.Memory;
  try {
    if (input instanceof URL && input.protocol === "file:") {
      input = await readFileUrl(input);
    }
    const exports = await bindings.init({ module_or_path: input });
    memory = exports.memory;
    // TODO(next ABI break): The generated glue has methods even when the
    // supplied ABI 11 binary predates their exports. Match the capability
    // checks used for an externally supplied NativeModule.
    for (const name of ["anchorPackageAssetPath", "primPaths", "childPrims", "defaultPrim",
      "attributeConnections", "inspectWorldBounds", "statusWithMessages"]) {
      if (!Reflect.has(exports, "stage_" + name)) Reflect.deleteProperty(bindings.Stage.prototype, name);
    }
    if (!Reflect.has(exports, "stage_create")) Reflect.deleteProperty(bindings.Stage, "create");
    for (const name of ["setDefaultPrim", "setPrimvar", "setTranslateOp"]) {
      if (!Reflect.has(exports, "editbatch_" + name)) Reflect.deleteProperty(bindings.EditBatch.prototype, name);
    }
  } catch (error) {
    throw new LayerstackError("module.load", "loadLayerstack", `could not instantiate the module: ${String(error)}`, {
      cause: error,
    });
  }
  return new Layerstack({ ...bindings, memory });
}

function isNativeModule(source: unknown): source is NativeModule {
  return (
    typeof source === "object" &&
    source !== null &&
    typeof (source as NativeModule).nativeVersion === "function" &&
    typeof (source as NativeModule).Stage?.open === "function"
  );
}

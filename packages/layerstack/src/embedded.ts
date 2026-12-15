// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/**
 * Wrap an initialized module that links `layerstack_wasm` with
 * `new Layerstack({ ...bindings, memory })`. This entry point exports the
 * stage API without importing the standalone module or its loader.
 *
 * @module
 */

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

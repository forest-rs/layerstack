// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { ArrayCopy, ArrayHandle } from "./arrays.js";
import { readBytes } from "./assets.js";
import type { PortOptions } from "./schemas.js";
import type { NativeArrayHandle } from "./arrays.js";
import { EditSession } from "./authoring.js";
import { lowerEdits } from "./edits.js";
import type { NativeEditBatch } from "./edits.js";
import { LayerstackError } from "./errors.js";
import type { ErrorCode, HostErrorCode } from "./errors.js";
import {
  Material,
  Shader,
  ShaderPort,
  decodeBinding,
  decodeCoordSys,
  decodeMaterialSubsets,
  decodeProblems,
  decodeSubsets,
  readConnectionSourceInfo,
  readPort,
  readPorts,
} from "./schemas.js";
import { ShaderNodeRegistry, decodeMaterialXNodes, decodeShaderDefinitions, decodeSource, includeLists } from "./sdr.js";
import type {
  MaterialXDocumentNodes,
  MaterialXReadOptions,
  NativeShaderNodeRegistry,
  ShaderDefinitionOptions,
  ShaderDefinitions,
  ShaderSourceRequest,
} from "./sdr.js";
import { SkinningQuery } from "./skinning.js";
import { decodeReport, decodeValidators } from "./validation.js";
import {
  Primvar,
  Xformable,
  decodeBounds,
  decodeInstances,
  decodeLocalTransform,
  decodePurpose,
} from "./geometry.js";
import type {
  ValidateOptions,
  ValidationReport,
  ValidatorInfo,
  ArcKind,
  ArrayData,
  BoundingBoxes,
  BoundsCacheStats,
  BoundsOptions,
  BoundsReport,
  InstanceOptions,
  Camera,
  CameraOptions,
  ClipDemand,
  ClipPreparation,
  ClipQueryOptions,
  LocalTransform,
  PointInstances,
  Prototype,
  PurposeInfo,
  RelationshipTargets,
  TargetError,
  TargetErrorCode,
  TransformCacheStats,
  Visibility,
  EditTargetKind,
  AssetFailure,
  AssetSource,
  AssetUse,
  ChangeListener,
  Changes,
  ConnectionSourceInfo,
  CoordSysBinding,
  CoordSysMode,
  BracketingSamples,
  TimeInterval,
  Edit,
  Explanation,
  FlattenResult,
  GeomSubset,
  Issue,
  AuthoredReference,
  LayerFormat,
  LayerSpec,
  ListOp,
  LoadResult,
  PseudoRootSpec,
  LoadOutcome,
  LoadPolicy,
  LoadRule,
  LoadRules,
  ImportDiagnostic,
  LayerRead,
  Composition,
  MaterialBinding,
  CollectionMembership,
  MaterialSubsets,
  MeshTopology,
  MeshTopologyProblemCode,
  OpenOptions,
  Opinion,
  PropertyFieldChange,
  PackageResult,
  UnpackagedKind,
  ReleasedLayers,
  ReloadOptions,
  ReloadResult,
  LayerReloadOptions,
  ResolveClipQueryOptions,
  ResolveClipQueryResult,
  ResolveOptions,
  ResolveResult,
  SaveResult,
  SkinInput,
  SkinningCacheStats,
  Scalar,
  SkippedLayer,
  StageStatus,
  Sublayer,
  ExternalAssetDependency,
  SubsetElementType,
  SubsetProblem,
  Transfer,
  UnavailableAsset,
  UnrepairedField,
  UnrepairedPath,
  UnresolvedAsset,
  Value,
  ValueSource,
  VariantSet,
  Version,
  SchemaInfo,
  ValueRole,
  ValueTypeInfo,
  MaterialXDefault,
  MaterialXNode,
} from "./types.js";

/** This package's version. */
export const PACKAGE_VERSION = "0.1.3";

/**
 * The ABI this package speaks: the version of the records it exchanges
 * with the native module (`layerstack_wasm::ABI`).
 */
export const ABI = 11;

function missingOperation(operation: string): never {
  throw new LayerstackError("module.abi", operation, "this operation requires a matching Layerstack Wasm build");
}

/** The record `loadSupplied` and `readSupplied` return: `[loaded, failures, reads, compositions, diagnostics]`. */
type DiagnosticRow = [string | null, string, ImportDiagnostic["severity"], string];

type LoadRecord = [
  bigint[],
  Row[],
  [bigint, string | null, number, number, number | null, number | null, number | null][],
  [number, number | null, number | null][],
  DiagnosticRow[],
];

/** The native stage the generated glue exports (`layerstack_wasm::Stage`). Borrowed only by same-module extensions. */
export interface NativeStage extends Disposable {
  free(): void;
  unavailable(): unknown;
  supply(identifier: string, bytes: Uint8Array): void;
  suppliedBytes(): bigint;
  releasedBytes(): bigint;
  isReleased(identifier: string): boolean;
  confirmAbsent(identifier: string): void;
  loadSupplied(): unknown;
  readSupplied(): unknown;
  importDiagnostics(): unknown;
  releaseUnusedLayers(keep: BigUint64Array): unknown;
  reload(discardDirty: boolean): unknown;
  reloadLayers(ids: BigUint64Array, discardDirty: boolean, force: boolean): unknown;
  supplyVersioned(identifier: string, bytes: Uint8Array, version: string): void;
  prepareClipQuery(path: string, time: number | null | undefined, maxLoads: number, maxDemands: number): unknown;
  layers(): unknown;
  layerDirty(id: bigint): boolean;
  layerSublayers(id: bigint): [string, number, number][];
  layerDependencies(id: bigint): [string | null, string, string | null, string | null][];
  layerSpec(id: bigint, path: string): unknown;
  setLayerMuted(id: bigint, muted: boolean): boolean;
  muteAndUnmuteLayers(
    muteIds: BigUint64Array,
    muteIdentifiers: string[],
    unmuteIds: BigUint64Array,
    unmuteIdentifiers: string[],
  ): boolean;
  isLayerMuted(identifier: string): boolean;
  mutedLayers(): unknown;
  loadRules(): unknown;
  setLoadRules(rules: string[]): boolean;
  loadAndUnload(load: string[], unload: string[], descendants: boolean): unknown;
  findLoadable(root: string): string[];
  loadSet(): string[];
  status(): unknown;
  statusWithMessages?(): unknown;
  prim(path: string): unknown;
  primPaths?(schema: string | undefined, includeAll: boolean, instanceProxies: boolean): string[];
  defaultPrim?(): string | undefined;
  childPrims?(path: string, includeAll: boolean, instanceProxies: boolean): unknown;
  attributeConnections?(path: string): string[];
  children(path: string): string[];
  attributeNames(path: string): string[];
  relationshipNames(path: string): string[];
  variantSets(path: string): unknown;
  attribute(path: string): unknown;
  get(path: string, time?: number | null): unknown;
  timeSamples(path: string): Float64Array;
  unionedTimeSamples(
    paths: string[],
    min: number | undefined,
    max: number | undefined,
    minClosed: boolean,
    maxClosed: boolean,
  ): Float64Array;
  bracketingSamples(paths: string[], time: number): Float64Array;
  valuesMightVary(paths: string[]): Uint8Array;
  valueSourcesMightVary(paths: string[]): Uint8Array;
  isA(path: string, schema: string): boolean;
  hasAPI(path: string, schema: string, instance?: string | null): boolean;
  appliedSchemas(path: string): string[];
  explain(path: string, time?: number | null): unknown;
  metadata(path: string, key: string): unknown;
  stageMetadata(key: string): unknown;
  schemas(): unknown;
  commonTransform(path: string, time: number | null): unknown;
  relationship(path: string): unknown;
  relationshipTargets(path: string, forwarded: boolean): unknown;
  apply(target: bigint, batch: NativeEditBatch): NativeReceipt;
  applyTarget(...args: [...NativeTarget, batch: NativeEditBatch]): NativeReceipt;
  undo(receipt: NativeReceipt): NativeReceipt;
  moveObject(target: bigint, from: string, to: string): NativeReceipt;
  deleteObject(target: bigint, path: string): NativeReceipt;
  editTargetForLayer(layer: bigint): unknown;
  hasLocalLayer(layer: bigint): boolean;
  variantEditTarget(path: string, set: string, variant: string, layer: bigint): unknown;
  compositionArcs(path: string): unknown;
  mapEditTarget(...args: [...NativeTarget, path: string]): string | undefined;
  editTargetComposed(...args: NativeTarget): boolean;
  takeChanges(render: boolean): unknown;
  save(layer?: bigint | null): unknown;
  exportLayer(layer: bigint, format: string): Uint8Array;
  exportFlattened(format: string): unknown;
  exportPackage(): unknown;
  packageMembers(layer: bigint): unknown;
  packageMember(identifier: string): Uint8Array | undefined;
  anchorPackageAssetPath?(asset: string, layer: bigint): string | undefined;
  boundMaterials(paths: string[], purpose: string): unknown;
  collectionMembership(path: string, name: string, paths: string[]): unknown;
  materialSubsets(path: string, purpose: string, time?: number | null): unknown;
  material(path: string): unknown;
  materialTerminal(path: string, terminal: string, contexts: string[]): unknown;
  shader(path: string): unknown;
  shaderDefinitions(definitionUri: string | undefined, discoveryType: string | undefined, anchor: boolean): unknown;
  shaderImplementation(path: string, shadingSystem: string): unknown;
  ports(path: string, kind: string): unknown;
  port(path: string): unknown;
  valueSources(path: string): unknown;
  connectionSourceInfo(path: string): unknown;
  geomSubsets(path: string, element?: string | null, family?: string | null, time?: number | null): unknown;
  subsetFamilyType(path: string, family: string): string;
  meshTopology(path: string, time?: number | null): unknown;
  validateSubsetFamily(path: string, element: string, family: string, time?: number | null): unknown;
  validators(): unknown;
  validate(
    validators: string[],
    keywords: string[],
    path: string | null | undefined,
    subtree: boolean,
    times: Float64Array | null | undefined,
  ): unknown;
  /**
   * `validate`, checking shaders against `shaderNodes` rather than a stock
   * install's nodes. Both return `[valid, problems]`, each problem
   * `[validator, code, identifier, severity, site, related, time, message,
   * fixers, shaderSource]`, a site `[prim, property, layer, spec]` and
   * `shaderSource` a source record (`decodeSource`) or `null`.
   */
  validateWithShaderNodes(
    shaderNodes: NativeShaderNodeRegistry,
    validators: string[],
    keywords: string[],
    path: string | null | undefined,
    subtree: boolean,
    times: Float64Array | null | undefined,
  ): unknown;
  /** `[[shader, sourceType, source], …]`, each source a source record (`decodeSource`), anchored. */
  shaderSourceRequests(): unknown;
  coordSysBindings(path: string, inherited: boolean, mode?: string | null): unknown;
  skinning(path: string): unknown;
  skinningInfluences(path: string, time: number | null | undefined, interleaved: boolean): unknown;
  skinningTransforms(path: string, time?: number | null): unknown;
  blendShapedPoints(path: string, time?: number | null): unknown;
  blendShapedNormals(path: string, time?: number | null): unknown;
  deformedPoints(path: string, time?: number | null): unknown;
  deformedNormals(path: string, time?: number | null): unknown;
  skinningCache(): unknown;
  transformCache(): unknown;
  boundsCache(): unknown;
  localTransform(path: string, time?: number | null): unknown;
  camera(path: string, time?: number | null, policy?: string | null, aspect?: number | null): unknown;
  worldTransforms(paths: string[], time: number | null | undefined, parent: boolean): Float64Array;
  worldTransformsMightVary(paths: string[], time: number | null | undefined): Uint8Array;
  xformable(path: string): unknown;
  visibilities(paths: string[], time?: number | null, purpose?: string | null): unknown;
  purposes(paths: string[]): unknown;
  primvars(path: string, inherited: boolean): unknown;
  primvar(path: string, name: string, inherited: boolean): unknown;
  primvarValue(path: string, name: string, time: number | null | undefined, flattened: boolean): unknown;
  primvarIndices(path: string, name: string, time?: number | null): unknown;
  bounds(
    paths: string[],
    time: number | null | undefined,
    purposes: string[],
    hints: boolean,
    ignoreVisibility: boolean,
    space: string,
  ): unknown;
  inspectWorldBounds?(
    paths: string[],
    time: number | null | undefined,
    purposes: string[],
    hints: boolean,
    ignoreVisibility: boolean,
  ): unknown;
  extentsHint(
    path: string,
    time: number | null | undefined,
    purposes: string[],
    hints: boolean,
    ignoreVisibility: boolean,
  ): Float64Array;
  pointInstanceBounds(
    path: string,
    instances: Uint32Array,
    time: number | null | undefined,
    purposes: string[],
    hints: boolean,
    ignoreVisibility: boolean,
    space: string,
    relativeTo: string | null | undefined,
  ): unknown;
  instanceTransforms(
    path: string,
    time: number | null | undefined,
    baseTime: number | null | undefined,
    includePrototypeTransform: boolean,
    applyMask: boolean,
  ): unknown;
  instanceMask(path: string, time?: number | null): Uint8Array;
  prototypes(): unknown;
}

/**
 * An edit target as the native module takes it back: the values of its
 * record, `[kind, layer, prim, site, arc, mapsOutside, offset, scale]`.
 */
export type NativeTarget = [
  kind: string,
  layer: bigint,
  prim: string | null,
  site: string | null,
  arc: string | null,
  mapsOutside: boolean,
  offset: number,
  scale: number,
];

/** The native receipt the generated glue exports (`layerstack_wasm::EditReceipt`). Not for app use. */
export interface NativeReceipt extends Disposable {
  free(): void;
  record(): unknown;
  readonly undoable: boolean;
  copy(): NativeReceipt;
  absorb(older: NativeReceipt): void;
}

/**
 * An initialized native module: the generated glue of `layerstack_wasm`,
 * or of a module that links it (such as a combined module of another
 * crate). Pass it to {@link loadLayerstack} to use that module.
 */
export interface NativeModule {
  readonly Stage: {
    create?(identifier: string): NativeStage;
    open(
      identifier: string,
      bytes: Uint8Array,
      recover: boolean,
      sessionLayer: boolean,
      primIndexNodes: number | undefined,
      nodesPerPrimIndex: number | undefined,
      composedDepth: number | undefined,
      provenance: boolean,
      sessionIdentifier: string | undefined,
      sessionBytes: Uint8Array | undefined,
      schemas: string[],
      loadRules: string[],
    ): NativeStage;
  };
  /** The batch of edits `Stage.apply` takes. */
  readonly EditBatch: new () => NativeEditBatch;
  readonly ShaderNodeRegistry: new () => NativeShaderNodeRegistry;
  nativeVersion(): unknown;
  /** The syntax class of an absolute scene path. */
  pathKind(path: string): number;
  /** The skinning functions over the caller's arrays ({@link Layerstack.skinPoints}). */
  skinPoints(
    method: string,
    geomBind: Float64Array,
    joints: Float64Array,
    indices: Int32Array | undefined,
    weights: Float32Array | undefined,
    interleaved: Float32Array | undefined,
    elementSize: number,
    constant: boolean,
    points: Float32Array,
  ): Float32Array;
  skinNormals(
    method: string,
    geomBind: Float64Array,
    joints: Float64Array,
    indices: Int32Array | undefined,
    weights: Float32Array | undefined,
    interleaved: Float32Array | undefined,
    elementSize: number,
    constant: boolean,
    normals: Float32Array,
  ): Float32Array;
  skinTransform(
    method: string,
    geomBind: Float64Array,
    joints: Float64Array,
    indices: Int32Array | undefined,
    weights: Float32Array | undefined,
    interleaved: Float32Array | undefined,
    elementSize: number,
  ): Float64Array;
  blackbodyTemperatureRgb(kelvin: number): Float32Array;
  /** The value types an attribute may declare ({@link Layerstack.valueTypes}). */
  valueTypes(): unknown;
  /** The MaterialX authoring signatures ({@link Layerstack.materialxAuthoringSignatures}). */
  materialxAuthoringSignatures(): unknown;
  /** A MaterialX document's shader nodes ({@link Layerstack.materialxDocumentShaderNodes}). */
  materialxDocumentShaderNodes(text: string, uri: string, hrefs: string[], includes: string[], primaryUvName: string | undefined): unknown;
  /**
   * Why the module trapped (`layerstack_wasm::TrapCause`): 1 a panic, 2
   * out of memory, 0 when the module cannot tell.
   * Read only after a call traps.
   */
  trapCause(): number;
  /** The module's memory, for {@link Layerstack.transfer}; optional. */
  readonly memory?: WebAssembly.Memory;
}

type Row = readonly unknown[];

const owners = new WeakMap<object, Stage>();
const layerFormats = new WeakMap<Layer, string>();
const receiptNatives = new WeakMap<EditReceipt, NativeReceipt>();

/**
 * One instance of the native module: opens stages and counts the bytes
 * that cross the boundary. Get one with {@link loadLayerstack}.
 */
export class Layerstack {
  /** This package's and the module's versions. */
  readonly version: Version;
  readonly #module: NativeModule;
  /** The error of the call that trapped, which every later call throws again as its cause. */
  #trapped: LayerstackError | undefined = undefined;
  #bytesIn = 0;
  #bytesOut = 0;
  #views = 0;
  #bytesViewed = 0;
  #valueTypes: readonly ValueTypeInfo[] | undefined = undefined;
  #materialxAuthoringSignatures: ReadonlyMap<string, MaterialXNode> | undefined = undefined;
  #materialxAttributes: Promise<Uint8Array> | undefined = undefined;

  /** Wraps an initialized module, refusing one of another ABI (`module.abi`). */
  constructor(module: NativeModule) {
    this.#module = module;
    const [crate, revision, abi] = this.call("loadLayerstack", () => module.nativeVersion()) as [string, string, number];
    if (abi !== ABI) {
      throw new LayerstackError(
        "module.abi",
        "loadLayerstack",
        `the module speaks ABI ${abi}, this package ABI ${ABI}; use a module built from a matching layerstack_wasm`,
      );
    }
    this.version = Object.freeze({ package: PACKAGE_VERSION, crate, revision, abi });
  }

  /**
   * Creates an empty host-backed stage with built-in schemas. The identifier
   * anchors relative assets. No file is fetched or written.
   */
  create(identifier: string): Stage {
    if (typeof identifier !== "string" || !identifier) {
      throw new LayerstackError("argument.invalid", "create", "expected a nonempty identifier");
    }
    const native = this.call("create", () => {
      if (!this.#module.Stage.create) {
        throw new LayerstackError("module.abi", "create", "create requires a matching Layerstack Wasm build");
      }
      return this.#module.Stage.create(identifier);
    });
    return new Stage(this, native, false);
  }

  /**
   * Classifies an absolute USD scene path without querying a stage.
   * Returns `null` for invalid, relative, variant or target path text.
   * The pseudo-root `/` is classified as a prim path.
   */
  pathKind(path: string): "prim" | "property" | null {
    if (typeof path !== "string") return null;
    const kind = this.call("pathKind", () => this.#module.pathKind(path));
    return kind === 1 ? "prim" : kind === 2 ? "property" : null;
  }

  /**
   * Opens a stage from the bytes of its root layer, copied once into the
   * module. Nothing is fetched: the stage composes what it has and wants
   * the rest ({@link Stage.unavailable}, {@link Stage.resolve}).
   *
   * Throws `io.rejected` for a root that does not parse.
   *
   * To edit a root that cannot be saved (a USDZ package), pass
   * `editLayer: "session"`: edits then go to an anonymous session layer in
   * front of it ({@link Stage.editLayer}). `sessionLayer` opens a session
   * layer from bytes instead.
   */
  open(root: { readonly identifier: string; readonly bytes: Uint8Array }, options: OpenOptions = {}): Stage {
    if (typeof root?.identifier !== "string" || !(root.bytes instanceof Uint8Array)) {
      throw new LayerstackError("argument.invalid", "open", "expected { identifier: string, bytes: Uint8Array }");
    }
    const sessionLayer = options.sessionLayer;
    if (
      sessionLayer !== undefined &&
      (typeof sessionLayer?.identifier !== "string" || !(sessionLayer.bytes instanceof Uint8Array))
    ) {
      throw new LayerstackError("argument.invalid", "open", "sessionLayer: expected { identifier: string, bytes: Uint8Array }");
    }
    const editLayer = options.editLayer ?? (sessionLayer ? "session" : "root");
    if (editLayer !== "root" && editLayer !== "session") {
      throw new LayerstackError("argument.invalid", "open", 'editLayer must be "root" or "session"');
    }
    if (sessionLayer && editLayer !== "session") {
      throw new LayerstackError("argument.invalid", "open", 'a sessionLayer takes the edits: editLayer must be "session"');
    }
    if (options.provenance !== undefined && typeof options.provenance !== "boolean") {
      throw new LayerstackError("argument.invalid", "open", "provenance must be a boolean");
    }
    const provenance = options.provenance ?? false;
    const schemas = options.schemas ?? [];
    if (
      !Array.isArray(schemas) ||
      !schemas.every((schema) => typeof schema?.name === "string" && typeof schema?.base === "string")
    ) {
      throw new LayerstackError("argument.invalid", "open", "schemas: expected [{ name: string, base: string }]");
    }
    const load = flatRules("open", options.load ?? "all");
    const recover = options.importPolicy === "recover";
    const session = editLayer === "session";
    const limits = options.limits;
    const nodes = limit(limits?.primIndexNodes, "primIndexNodes");
    const perIndex = limit(limits?.nodesPerPrimIndex, "nodesPerPrimIndex");
    const depth = limit(limits?.composedDepth, "composedDepth");
    const native = this.call("open", () =>
      this.#module.Stage.open(
        root.identifier,
        root.bytes,
        recover,
        session,
        nodes,
        perIndex,
        depth,
        provenance,
        sessionLayer?.identifier,
        sessionLayer?.bytes,
        schemas.flatMap((schema) => [schema.name, schema.base]),
        load,
      ),
    );
    this.#bytesIn += root.bytes.byteLength + (sessionLayer?.bytes.byteLength ?? 0);
    return new Stage(this, native, provenance);
  }

  /**
   * Skins `points` (3 floats each, in geometry space) with the caller's
   * own arrays, as OpenUSD's `UsdSkelSkinPoints` does with separate or
   * interleaved influences: the bind transform, then each influence's
   * joint transform, weighted. Returns the points in skeleton space, a new
   * `Float32Array`; weights are used as given, not normalized.
   *
   * Throws `skel.influences` when the influences do not fit (not one
   * block per point, not as many weights as indices, an odd number of
   * interleaved floats), `skel.deformation_index` for a joint index past
   * the palette, `skel.non_finite` for a weight that is not finite,
   * `argument.invalid` for arrays of the wrong shape.
   */
  skinPoints(input: SkinInput & { readonly points: Float32Array }): Float32Array {
    const [method, bind, joints, indices, weights, pairs, size, constant] = skinArguments(input, "skinPoints");
    const points = input.points;
    if (!(points instanceof Float32Array)) {
      throw new LayerstackError("argument.invalid", "skinPoints", "`points` must be a Float32Array");
    }
    this.#bytesIn += bind.byteLength + joints.byteLength + points.byteLength;
    const out = this.call("skinPoints", () =>
      this.#module.skinPoints(method, bind, joints, indices, weights, pairs, size, constant, points),
    );
    this.#bytesOut += out.byteLength;
    return out;
  }

  /** Skins vertex or varying `normals` as {@link Layerstack.skinPoints} skins points, normalized (`UsdSkelSkinNormals`). Throws as that does, and `skel.singular` for a transform whose linear part has no inverse. */
  skinNormals(input: SkinInput & { readonly normals: Float32Array }): Float32Array {
    const [method, bind, joints, indices, weights, pairs, size, constant] = skinArguments(input, "skinNormals");
    const normals = input.normals;
    if (!(normals instanceof Float32Array)) {
      throw new LayerstackError("argument.invalid", "skinNormals", "`normals` must be a Float32Array");
    }
    this.#bytesIn += bind.byteLength + joints.byteLength + normals.byteLength;
    const out = this.call("skinNormals", () =>
      this.#module.skinNormals(method, bind, joints, indices, weights, pairs, size, constant, normals),
    );
    this.#bytesOut += out.byteLength;
    return out;
  }

  /** The one transform constant influences move a rigid prim by, 16 numbers row by row, in skeleton space (`UsdSkelSkinTransform`). Throws as {@link Layerstack.skinPoints}, and `skel.influences` for influences that are not one block. */
  skinTransform(input: SkinInput): Float64Array {
    const [method, bind, joints, indices, weights, pairs, size] = skinArguments(input, "skinTransform");
    this.#bytesIn += bind.byteLength + joints.byteLength;
    return this.call("skinTransform", () =>
      this.#module.skinTransform(method, bind, joints, indices, weights, pairs, size),
    );
  }

  /**
   * The linear Rec. 709 color of a blackbody at `kelvin` (clamped to
   * 1000–10000 K), normalized to unit luminance, three numbers, as
   * OpenUSD's `UsdLuxBlackbodyTemperatureAsRgb`: what a light's
   * `inputs:colorTemperature` multiplies its color by when
   * `inputs:enableColorTemperature` is on.
   *
   * Throws `argument.invalid` for a temperature that is not finite.
   */
  blackbodyTemperatureRgb(kelvin: number): Float32Array {
    return this.call("blackbodyTemperatureRgb", () => this.#module.blackbodyTemperatureRgb(kelvin));
  }

  /**
   * Every value type name an attribute may declare, as the module's value
   * type registry has them (OpenUSD's `Sdf.ValueTypeNames`): each scalar
   * type followed by its array form, the types without a role first, then
   * those with one, the legacy types last. What an "add attribute" picker
   * offers: each `name` is a {@link CreateAttributeEdit} `typeName`. The
   * registry is the module's, the same for every stage.
   *
   * ```ts
   * layerstack.valueTypes().filter((type) => !type.legacy && type.role === "Color").map((type) => type.name);
   * // ["color3h", "color3h[]", "color3f", "color3f[]", ...]
   * ```
   */
  valueTypes(): readonly ValueTypeInfo[] {
    if (this.#valueTypes === undefined) {
      type ValueTypeRow = [string, boolean, string, string | null, ValueRole | null, string, number[], boolean];
      const rows = this.call("valueTypes", () => this.#module.valueTypes()) as ValueTypeRow[];
      this.#valueTypes = Object.freeze(
        rows.map(([name, isArray, scalarType, arrayType, role, storage, dimensions, legacy]) =>
          Object.freeze({ name, isArray, scalarType, arrayType, role, storage, dimensions: Object.freeze(dimensions), legacy }),
        ),
      );
    }
    return this.#valueTypes;
  }

  /**
   * The authoring signatures of the MaterialX node definitions the schemas
   * bind (MaterialX 1.39's standard library nodes, `STANDARD_NODES` in
   * `layerstack_schemas::materialx`), by `info:id`: each port's MaterialX
   * and USD names and types and its declared default as MaterialX spells
   * it (a literal, a geometric property, or the input an output passes
   * on), which authoring a shader of one of them needs. A node's full
   * interface as Sdr describes it (labels, pages, hints, conformed
   * defaults, every library node) is in a {@link ShaderNodeRegistry}
   * ({@link ShaderNodeRegistry.registerMaterialXStandardLibrary}). The
   * table is the module's, the same for every stage.
   *
   * ```ts
   * const surface = layerstack.materialxAuthoringSignatures().get("ND_open_pbr_surface_surfaceshader");
   * surface?.ports.find((port) => port.name === "base_color")?.default;
   * // { kind: "literal", value: "0.8, 0.8, 0.8" }
   * ```
   */
  materialxAuthoringSignatures(): ReadonlyMap<string, MaterialXNode> {
    if (this.#materialxAuthoringSignatures === undefined) {
      type DefaultRow = ["literal", string] | ["geomProp", string] | ["input", string, string | null] | null;
      type PortRow = [string, "input" | "output", string, string, string, DefaultRow];
      const rows = this.call("materialxAuthoringSignatures", () => this.#module.materialxAuthoringSignatures()) as [
        string,
        PortRow[],
      ][];
      const fallback = (row: DefaultRow): MaterialXDefault | null => {
        if (row === null) return null;
        if (row[0] === "literal") return Object.freeze({ kind: "literal", value: row[1] });
        if (row[0] === "geomProp") return Object.freeze({ kind: "geomProp", name: row[1] });
        return Object.freeze({ kind: "input", name: row[1], fallback: row[2] });
      };
      this.#materialxAuthoringSignatures = new Map(
        rows.map(([id, ports]) => [
          id,
          Object.freeze({
            id,
            ports: Object.freeze(
              ports.map(([name, kind, typeName, usdName, usdTypeName, row]) =>
                Object.freeze({ name, kind, typeName, usdName, usdTypeName, default: fallback(row) }),
              ),
            ),
          }),
        ]),
      );
    }
    return this.#materialxAuthoringSignatures;
  }

  /**
   * A new, empty {@link ShaderNodeRegistry} in this module instance, which
   * the caller owns and frees. Register OpenUSD's nodes
   * ({@link ShaderNodeRegistry.registerOpenUsd}), the MaterialX standard
   * library's, a stage's shader definitions or nodes of your own, then look
   * nodes up.
   */
  createShaderNodeRegistry(): ShaderNodeRegistry {
    return new ShaderNodeRegistry(this, this.call("createShaderNodeRegistry", () => new this.#module.ShaderNodeRegistry()));
  }

  /**
   * @internal What `use` makes of the MaterialX attribute table's bytes,
   * read once from `source`, else from `wasm/materialx_attributes.txt`
   * beside the module. A failure is not kept: neither bytes that cannot be
   * read (`data.load`) nor bytes `use` refuses (`data.invalid`).
   */
  async materialxAttributes<T>(source: URL | string | BufferSource | undefined, use: (bytes: Uint8Array) => T): Promise<T> {
    const pending = (this.#materialxAttributes ??= this.#readMaterialXAttributes(source).catch((error: unknown) => {
      this.#materialxAttributes = undefined;
      throw error;
    }));
    const bytes = await pending;
    try {
      return use(bytes);
    } catch (error) {
      if (error instanceof LayerstackError && error.code === "data.invalid" && this.#materialxAttributes === pending) {
        this.#materialxAttributes = undefined;
      }
      throw error;
    }
  }

  async #readMaterialXAttributes(source: URL | string | BufferSource | undefined): Promise<Uint8Array> {
    const from = source ?? new URL("../wasm/materialx_attributes.txt", import.meta.url);
    try {
      return await readBytes(from);
    } catch (error) {
      const where = from instanceof URL || typeof from === "string" ? String(from) : "the given bytes";
      throw new LayerstackError(
        "data.load",
        "registerMaterialXStandardLibrary",
        `could not read the MaterialX attribute table from ${where}: ${String(error)}`,
        { cause: error },
      );
    }
  }

  /**
   * The shader nodes of the node definitions the MaterialX document `text`
   * declares (custom nodes a shader's `info:mtlx:sourceAsset` names), read
   * from `uri`, which becomes their definition URI and origin
   * (`layerstack_mtlx::shader_nodes`). Its `<xi:include>`s are merged from
   * `options.includes`, which the host fetched; one not given, at any
   * depth, is listed in `unresolvedIncludes` with the document that
   * includes it, since a definition may inherit ports from it, and
   * `issues` say what the nodes lack. Register them with
   * {@link ShaderNodeRegistry.reloadMaterialXDocument}.
   *
   * Throws `argument.invalid` for text (or an include) that is not a
   * MaterialX document, or includes that form a cycle.
   */
  materialxDocumentShaderNodes(text: string, uri: string, options: MaterialXReadOptions = {}): MaterialXDocumentNodes {
    const [hrefs, includes] = includeLists("materialxDocumentShaderNodes", options);
    return decodeMaterialXNodes(
      this,
      this.call("materialxDocumentShaderNodes", () =>
        this.#module.materialxDocumentShaderNodes(text, uri, hrefs, includes, options.primaryUvName),
      ),
    );
  }

  /** @internal A new native batch of edits. */
  batch(): NativeEditBatch {
    return new this.#module.EditBatch();
  }

  /** The bytes that crossed the boundary through this instance so far. */
  transfer(): Transfer {
    return {
      bytesIn: this.#bytesIn,
      bytesOut: this.#bytesOut,
      views: this.#views,
      bytesViewed: this.#bytesViewed,
      memoryBytes: this.#module.memory?.buffer.byteLength ?? 0,
    };
  }

  /** @internal The module's memory, if it exposes it. */
  memory(): WebAssembly.Memory | undefined {
    return this.#module.memory;
  }

  /** Whether this instance has trapped and must be replaced. Call `loadLayerstack()` to recover. */
  trapped(): boolean {
    return this.#trapped !== undefined;
  }

  /** @internal Counts bytes copied in or out, or a view built over the module's memory. */
  count(direction: "in" | "out" | "view", bytes: number): void {
    if (direction === "in") this.#bytesIn += bytes;
    else if (direction === "out") this.#bytesOut += bytes;
    else {
      this.#views += 1;
      this.#bytesViewed += bytes;
    }
  }

  /**
   * @internal Runs a native call, turning its thrown record into a
   * {@link LayerstackError} and a trap into `module.trapped`.
   */
  call<T>(operation: string, f: () => T): T {
    if (this.#trapped !== undefined) {
      throw new LayerstackError(this.#trapped.code as "module.trapped" | "module.out_of_memory", operation, `the module trapped earlier (${this.#trapped.message}); load a new instance`, {
        cause: this.#trapped,
      });
    }
    try {
      return f();
    } catch (error) {
      throw this.#translate(operation, error);
    }
  }

  #translate(operation: string, error: unknown): unknown {
    if (Array.isArray(error) && typeof error[0] === "string" && typeof error[1] === "string") {
      const [code, message, identifier, path, edit] = error as [
        ErrorCode | HostErrorCode,
        string,
        string | null,
        string | null,
        number | null | undefined,
      ];
      return new LayerstackError(code, operation, message, {
        identifier: identifier ?? undefined,
        path: path ?? undefined,
        edit: edit ?? undefined,
      });
    }
    if (error instanceof WebAssembly.RuntimeError) {
      const memory = this.#module.memory?.buffer.byteLength;
      const held = memory === undefined ? "" : ` with ${(memory / 2 ** 20).toFixed(0)} MiB of memory`;
      this.#trapped =
        this.#module.trapCause() === 2
          ? new LayerstackError("module.out_of_memory", operation, `the module ran out of memory${held}; load a new instance`, { cause: error })
          : new LayerstackError("module.trapped", operation, `the module trapped${held}: ${error.message}; load a new instance`, { cause: error });
      return this.#trapped;
    }
    return error;
  }
}

/** A layer of a stage: its identity. Ask its stage about its state ({@link Stage.isDirty}). */
export class Layer {
  /**
   * The layer's id in its stage. Ids may exceed 2^53; they are never
   * needed for normal work.
   */
  readonly id: bigint;
  /** The identifier it was read from (`set/scene.usda`, `scene.usdz[root.usdc]` for a package member); `null` for an anonymous layer. */
  readonly identifier: string | null;
  /** The identifier's extension, or "" if it has none. */
  readonly extension: string;
  /** The layer's encoding, such as "usda" or "usdc", or "" for an anonymous layer. */
  get format(): string {
    return layerFormats.get(this) ?? "";
  }
  /** Whether it is read-only, as a package member is. */
  readonly readOnly: boolean;

  /** @internal */
  constructor(stage: Stage, id: bigint, identifier: string | null, extension: string, readOnly: boolean) {
    this.id = id;
    this.identifier = identifier;
    this.extension = extension;
    this.readOnly = readOnly;
    owners.set(this, stage);
    Object.freeze(this);
  }

  /** Whether it has no identifier. */
  get anonymous(): boolean {
    return this.identifier === null;
  }
}

/**
 * Where edits are written, and how their stage paths and times map there:
 * OpenUSD's `UsdEditTarget`. Minted by the stage, never constructed:
 * {@link Opinion.editTarget} (where an opinion lives),
 * {@link CompositionArc.editTarget} (any arc of a prim, opinion or not),
 * {@link Prim.variantEditTarget} (inside a variant) and
 * {@link Stage.editTargetForLayer} (a layer of the stage's own stack).
 * Pass one as the `target` of {@link Stage.apply}.
 *
 * Edits through a target still take stage paths and stage times: through
 * `/World/Robot`'s reference to `robot.usda`'s `/Robot`, a value set on
 * `/World/Robot.height` is written to `/Robot.height` in `robot.usda`, and
 * every prim that references the asset changes. A path the target does not
 * map is rejected (`edit.rejected.unmappable`).
 *
 * A target is a value, identified by its mapping as `UsdEditTarget` is:
 * targets with the same layer, prim, site, arc and offset are the same
 * object (`===`), whichever way they were minted. It survives edits and
 * unrelated recomposition: each use finds the arc again, and one no arc
 * maps any more (the reference was removed, the prim renamed) fails with
 * `target.stale`.
 */
export class EditTarget {
  /**
   * `"layer"` for a layer of the stage's layer stack, `"variant"` inside a
   * variant on its prim with no layer offset (OpenUSD's
   * `ForLocalDirectVariant`), `"arc"` through any other arc, a variant's
   * node in a sublayer with an offset included.
   */
  readonly kind: EditTargetKind;
  /** The layer written. A package member is read-only ({@link Layer.readOnly}): edits through it fail with `layer.read_only`. */
  readonly layer: Layer;
  /** The stage prim whose namespace is mapped (`/World/Robot`); `null` for a `"layer"` target, which maps every path to itself. */
  readonly prim: string | null;
  /** The spec path `prim` maps to in `layer` (`/Robot`, `/World/Robot{finish=painted}`); `null` for a `"layer"` target. */
  readonly site: string | null;
  /** The arc it goes through; `null` for a `"layer"` target. */
  readonly arc: ArcKind | null;
  /**
   * Whether paths outside `prim` map to themselves: true through variants,
   * inherits and specializes; false across a reference or payload, which
   * maps only the referenced prim's namespace.
   */
  readonly mapsOutsidePrim: boolean;
  /** The offset from `layer`'s times to stage times: a stage time `t` is written at layer time `(t - offset) / scale`. */
  readonly layerOffset: { readonly offset: number; readonly scale: number };
  readonly #native: NativeTarget;

  /** @internal Minted by the stage. */
  constructor(stage: Stage, layer: Layer, native: NativeTarget) {
    const [kind, , prim, site, arc, mapsOutside, offset, scale] = native;
    this.kind = kind as EditTargetKind;
    this.layer = layer;
    this.prim = prim;
    this.site = site;
    this.arc = arc as ArcKind | null;
    this.mapsOutsidePrim = mapsOutside;
    this.layerOffset = Object.freeze({ offset, scale });
    this.#native = native;
    owners.set(this, stage);
    Object.freeze(this);
  }

  /** The stage that minted it. */
  get stage(): Stage {
    return owners.get(this) as Stage;
  }

  /**
   * The spec path the stage prim or property path `path` is written at
   * in {@link EditTarget.layer} (`/Robot.height` for `/World/Robot.height`
   * through the robot's reference), or `null` when the target does not map
   * it. OpenUSD's `UsdEditTarget::MapToSpecPath`.
   *
   * Throws `path.invalid`, `layer.muted`, and `target.stale` when no arc
   * maps the target any more.
   */
  mapPath(path: string): string | null {
    if (typeof path !== "string") {
      throw new LayerstackError("argument.invalid", "mapPath", "expected a path string");
    }
    return this.stage.native("mapPath", (native) => native.mapEditTarget(...this.#native, path)) ?? null;
  }

  /** The time in {@link EditTarget.layer} a stage time code is written at: `(time - offset) / scale`. */
  mapTime(time: number): number {
    return (time - this.layerOffset.offset) / this.layerOffset.scale;
  }

  /**
   * Whether the stage composes what this target writes now: false for a
   * variant that is not selected, an arc that was removed, or a muted
   * layer. Edits through a target that is not composed are kept, and
   * change no composed value until it is.
   */
  composed(): boolean {
    return this.stage.native("composed", (native) => native.editTargetComposed(...this.#native));
  }

  /** @internal The values the native module takes it back as. */
  get nativeTarget(): NativeTarget {
    return this.#native;
  }
}

/**
 * One arc of a prim's composition, strongest first, as
 * {@link Prim.compositionArcs} lists them: OpenUSD's
 * `UsdPrimCompositionQueryArc`. Read when it was returned; take its
 * {@link CompositionArc.editTarget} to author through it.
 */
export class CompositionArc {
  /** The asset path as authored for an external reference or payload, or null. */
  readonly assetPath: string | null;
  /** The layer credited with the surviving reference or payload list item, or `null` when unknown. */
  readonly authoringLayer: Layer | null;
  /** The arc kind: `local` for the prim's own opinions, else the arc that reaches the node. */
  readonly arc: ArcKind;
  /** The spec path the arc reads in its layer stack (`/Robot`, `/World/Robot{finish=painted}`). */
  readonly site: string;
  /** The root layer of the layer stack the arc reads. */
  readonly layerStack: Layer;
  /** The layers of that stack, strongest first: the layers {@link CompositionArc.editTarget} can write. */
  readonly layers: readonly Layer[];
  /** The offset from the stack's root layer's times to stage times. */
  readonly layerOffset: { readonly offset: number; readonly scale: number };
  /** Whether the arc is implied: a class arc authored inside a reference, mapped to the referencing site. */
  readonly implied: boolean;
  /** The index, in the list it came in, of the arc it is authored beneath; `null` for the `local` arc. */
  readonly parent: number | null;
  readonly #prim: string;
  readonly #editable: boolean;
  readonly #mapsOutside: boolean;
  /** Per layer: the offset and the kind of a target through the arc in it. */
  readonly #targets: readonly (readonly [number, number, EditTargetKind])[];

  /** @internal Use {@link Prim.compositionArcs}. */
  constructor(stage: Stage, prim: string, row: Row) {
    const [arc, site, layerStack, layers, implied, parent, kind, mapsOutside, assetPath, authoringLayer] = row;
    this.assetPath = assetPath as string | null;
    // TODO(next ABI break): Require the authoring-layer field. Older ABI 11
    // modules can still return a row ending at assetPath.
    this.authoringLayer = typeof authoringLayer === "bigint" ? stage.layer(authoringLayer) : null;
    const entries = layers as [bigint, number, number, EditTargetKind | null][];
    this.arc = arc as ArcKind;
    this.site = site as string;
    this.layerStack = stage.layer(layerStack as bigint);
    this.layers = Object.freeze(entries.map(([id]) => stage.layer(id)));
    const [, offset, scale] = entries.find(([id]) => id === layerStack) ?? [0n, 0, 1];
    this.layerOffset = Object.freeze({ offset, scale });
    this.implied = implied as boolean;
    this.parent = parent as number | null;
    this.#prim = prim;
    this.#editable = kind !== null;
    this.#mapsOutside = mapsOutside as boolean;
    this.#targets = entries.map(([, offset, scale, layerKind]) => [offset, scale, layerKind ?? "arc"] as const);
    owners.set(this, stage);
    Object.freeze(this);
  }

  /**
   * The target that writes through this arc in `layer`, one of
   * {@link CompositionArc.layers} (the stack's root layer by default), as
   * OpenUSD's `UsdEditTarget(layer, node)`: whether or not the prim has an
   * opinion there yet. Times map through the offset `layer` is read at, a
   * sublayer's included; for the `local` arc this is
   * {@link Stage.editTargetForLayer}. A selected variant's arc in a layer
   * read with no offset gives the same target as
   * {@link Prim.variantEditTarget}; in a sublayer with an offset it gives
   * an `"arc"` target that maps times through it, where
   * `variantEditTarget` does not.
   *
   * Throws `target.not_in_arc` for a layer outside the arc's stack, and
   * `target.relocate_source` for a `relocates` arc, whose specs never
   * contribute: edit a relocated prim through its other arcs.
   */
  editTarget(layer: Layer = this.layerStack): EditTarget {
    const stage = owners.get(this) as Stage;
    if (!this.#editable) {
      throw new LayerstackError(
        "target.relocate_source",
        "editTarget",
        "a relocates arc reads the relocation source, whose specs never contribute: edit the prim through its other arcs",
        { path: this.#prim },
      );
    }
    const index = this.layers.indexOf(layer);
    const through = this.#targets[index];
    if (through === undefined) {
      throw new LayerstackError(
        "target.not_in_arc",
        "editTarget",
        `the layer is not in the arc's layer stack: pick one of arc.layers`,
        { path: this.#prim, identifier: layer instanceof Layer ? (layer.identifier ?? undefined) : undefined },
      );
    }
    const [offset, scale, kind] = through;
    const local = kind === "layer";
    return stage.mintTarget([
      kind,
      layer.id,
      local ? null : this.#prim,
      local ? null : this.site,
      local ? null : this.arc,
      this.#mapsOutside,
      offset,
      scale,
    ]);
  }
}

/**
 * An open stage. Reads are synchronous; only {@link Stage.resolve}, which
 * waits on the host's fetches, is asynchronous.
 *
 * Edits are plain data ({@link Edit}) applied atomically to one layer
 * ({@link Stage.apply}); each apply returns an {@link EditReceipt} that
 * undoes it. Listeners ({@link Stage.onChange}) hear every composed change
 * synchronously, after each call that changes the stage.
 *
 * Paths are text: prim paths (`/World/Rock`) and property paths
 * (`/World/Rock.size`). A stage owns native memory: dispose it with
 * {@link Stage.free} or `using`; every call after that fails with
 * `stage.disposed`.
 */
export class Stage implements Disposable {
  readonly #ls: Layerstack;
  #native: NativeStage | null;
  readonly #layers = new Map<bigint, Layer>();
  /** The targets minted, by their values, so equal targets are one object. */
  readonly #targets = new Map<string, WeakRef<EditTarget>>();
  readonly #forget = new FinalizationRegistry<string>((key) => {
    if (this.#targets.get(key)?.deref() === undefined) this.#targets.delete(key);
  });
  #root: Layer | null = null;
  #editLayer: Layer | null | undefined = undefined;
  readonly #provenance: boolean;
  readonly #listeners: ChangeListener[] = [];
  #dispatching = false;
  #schemas: readonly SchemaInfo[] | undefined = undefined;

  /** @internal Use {@link Layerstack.open}. */
  constructor(layerstack: Layerstack, native: NativeStage, provenance: boolean) {
    this.#ls = layerstack;
    this.#native = native;
    this.#provenance = provenance;
  }

  /** The instance that opened this stage. */
  get layerstack(): Layerstack {
    return this.#ls;
  }

  /** Whether the stage was opened with {@link OpenOptions.provenance}: whether its native resolved values name their sources. */
  get provenance(): boolean {
    return this.#provenance;
  }

  /** Whether the stage was disposed. */
  get disposed(): boolean {
    return this.#native === null;
  }

  /** The root layer. */
  get root(): Layer {
    if (this.#root === null) this.layers();
    return this.#root as Layer;
  }

  /**
   * The layer edits go to by default: the session layer when opened with
   * `editLayer: "session"`, else the root when it can be saved, else
   * `null` (a USDZ root opened without a session layer).
   */
  get editLayer(): Layer | null {
    if (this.#editLayer === undefined) this.layers();
    return this.#editLayer ?? null;
  }

  /** The assets the stage asks for that the host has not supplied yet: they may still arrive. */
  unavailable(): UnavailableAsset[] {
    const rows = this.#call("unavailable", (native) => native.unavailable()) as Row[];
    return rows.map((row) => this.#unavailable(row));
  }

  /**
   * Supplies the bytes of `identifier` (copied once into the module), or
   * `null` to confirm there is no such asset. An unavailable asset is read at the
   * next {@link Stage.loadSupplied}; a layer already read stays as it was
   * read.
   *
   * The module keeps the bytes only until the stage has read a layer from
   * them, unless the layer keeps views of them (a USDZ package does):
   * a text layer's bytes are freed once it is parsed. An asset wanted
   * again after that (another layer of the same file, under other format
   * arguments) is unavailable again and must be supplied again;
   * {@link Stage.resolve} does so.
   */
  supply(identifier: string, bytes: Uint8Array | null, version?: string): void {
    if (
      typeof identifier !== "string" ||
      !(bytes === null || bytes instanceof Uint8Array) ||
      !(version === undefined || typeof version === "string")
    ) {
      throw new LayerstackError(
        "argument.invalid",
        "supply",
        "expected (identifier: string, bytes: Uint8Array | null, version?: string)",
      );
    }
    if (bytes === null) {
      this.#call("supply", (native) => native.confirmAbsent(identifier));
    } else if (version === undefined) {
      this.#call("supply", (native) => native.supply(identifier, bytes));
      this.#ls.count("in", bytes.byteLength);
    } else {
      this.#call("supply", (native) => native.supplyVersioned(identifier, bytes, version));
      this.#ls.count("in", bytes.byteLength);
    }
  }

  /**
   * Reloads the layers the stage uses from their sources, as OpenUSD's
   * `UsdStage::Reload`: a layer is read again only when its source changed
   * since it was read, which supplying it again with other bytes (or
   * another `version`, {@link Stage.supply}) says, and each publishes only
   * what it changed, so listeners hear only that: a changed value
   * info-only on its property, a prim added or removed resynced, and `/`
   * info-only for a layer of the root layer stack read again (the prim
   * referencing a layer read again otherwise). An asset that was missing
   * and is supplied now resolves, resyncing the prims naming it. Nothing
   * changed, nothing is read and nothing is heard.
   *
   * A source the stage read and the module then released
   * ({@link Stage.supply}) is not read again unless supplied again.
   *
   * A layer that cannot be read again (its changed bytes are gone,
   * `io.unavailable`, or do not parse, `io.rejected`) keeps its content
   * and is among the result's `failures`, while the others reload, as in
   * OpenUSD, which raises the error afterwards.
   *
   * Throws `io.dirty_reload` when a layer it would read is dirty and
   * `discardDirty` is not set, with nothing changed.
   */
  reload(options: ReloadOptions = {}): ReloadResult {
    const discard = options.discardDirty ?? false;
    let record: [bigint[], ...LoadRecord];
    try {
      record = this.#call("reload", (native) => native.reload(discard)) as typeof record;
    } finally {
      this.#notify();
    }
    return this.#reloadResult(record, "reload");
  }

  /**
   * Reloads `layers` from their sources, as {@link Stage.reload} reloads
   * the used ones, as OpenUSD's `SdfLayer::Reload`: an unchanged layer is
   * not read unless `force`. A package member reloads its package.
   *
   * Throws `layer.affinity` for a layer of another stage, and what
   * {@link Stage.reload} throws.
   */
  reloadLayers(layers: Iterable<Layer>, options: LayerReloadOptions = {}): ReloadResult {
    const ids: bigint[] = [];
    for (const layer of layers) {
      this.#own("reloadLayers", layer);
      ids.push(layer.id);
    }
    const discard = options.discardDirty ?? false;
    const force = options.force ?? false;
    let record: [bigint[], ...LoadRecord];
    try {
      record = this.#call("reloadLayers", (native) =>
        native.reloadLayers(BigUint64Array.from(ids), discard, force),
      ) as typeof record;
    } finally {
      this.#notify();
    }
    return this.#reloadResult(record, "reloadLayers");
  }

  #reloadResult([reloaded, ...load]: [bigint[], ...LoadRecord], operation: string): ReloadResult {
    if (reloaded.length > 0) this.layers();
    return {
      reloaded: reloaded.map((id) => this.#layer(id, operation)),
      ...this.#loadResult(load),
    };
  }

  /**
   * Reads what was supplied for the unavailable assets. It reads no
   * layer already read, so it works whatever layers are dirty. A supplied
   * layer may ask for more: call {@link Stage.unavailable} again.
   *
   * A layer rejected by the import policy is listed in `failures`, with
   * its identifier when known. Other layers in the round are read.
   */
  loadSupplied(): LoadResult {
    const record = this.#call("loadSupplied", (native) => native.loadSupplied()) as LoadRecord;
    this.#notify();
    return this.#loadResult(record);
  }

  /**
   * Releases the layers the stage no longer uses, so their memory comes
   * back, and returns what it released and the unused dirty layers it
   * kept ({@link ReleasedLayers}). A layer is used when it is in the root
   * or session layer stack, in a layer stack composition reaches (a
   * loaded payload's included), a clip layer held for queries, or in
   * `keep`: what the host holds, such as the layer of an edit target it
   * will author to. Call it after unloading payloads or muting layers;
   * the stage composes nothing differently and listeners hear nothing.
   *
   * When the stage next asks for a released layer (the payload loaded
   * again, the layer unmuted, a sublayer or reference to it authored
   * again), its source is unavailable ({@link Stage.unavailable}) until
   * supplied again, and the stage reads it anew, as OpenUSD opens the
   * file again once it freed the layer. A layer with edits not saved is
   * never released: OpenUSD frees it and loses them, this keeps it and
   * lists it in {@link ReleasedLayers.keptDirty}.
   *
   * Throws `layer.affinity` for a layer of another stage in `keep`, with
   * nothing released.
   */
  releaseUnusedLayers(keep: Iterable<Layer> = []): ReleasedLayers {
    const ids: bigint[] = [];
    for (const layer of keep) {
      this.#own("releaseUnusedLayers", layer);
      ids.push(layer.id);
    }
    let record: [[bigint, string, bigint | null, boolean][], bigint[]];
    try {
      record = this.#call("releaseUnusedLayers", (native) =>
        native.releaseUnusedLayers(BigUint64Array.from(ids)),
      ) as typeof record;
    } finally {
      // Edits made through the module and not yet heard compose first.
      this.#notify();
    }
    const [released, kept] = record;
    const rows = released.map(([, identifier, bytes, muted]) => ({
      identifier,
      sourceBytes: bytes === null ? null : Number(bytes),
      muted,
    }));
    return {
      released: rows,
      keptDirty: kept.map((id) => this.#layer(id, "releaseUnusedLayers")),
      sourceBytes: rows.reduce((sum, row) => sum + (row.sourceBytes ?? 0), 0),
    };
  }

  /**
   * Reads what was supplied for the unavailable assets, as
   * {@link Stage.loadSupplied} does, without composing: the stage stays as
   * it last composed. The layers read list what they need themselves in
   * {@link Stage.unavailable}, with no `prims` yet, so a host can fetch the
   * next round at once; {@link Stage.loadSupplied} then composes every
   * round read, once. Composing after every round instead recomposes each
   * prim as often as a round reaches further into its arcs.
   *
   * A layer rejected by the import policy is listed in `failures`, with
   * its identifier when known. Other layers in the round are read.
   */
  readSupplied(): LoadResult {
    return this.#loadResult(this.#call("readSupplied", (native) => native.readSupplied()) as LoadRecord);
  }

  /** Recovery diagnostics recorded when the stage opened. Later reads
   * report their own diagnostics in {@link LoadResult}. */
  importDiagnostics(): ImportDiagnostic[] {
    const rows = this.#call("importDiagnostics", (native) => native.importDiagnostics()) as DiagnosticRow[];
    return rows.map(([identifier, member, severity, message]) => ({ identifier, member, severity, message }));
  }

  /** The {@link LoadResult} of a `loadSupplied` or `readSupplied` record. */
  #loadResult([loaded, failures, reads, compositions, diagnostics]: LoadRecord): LoadResult {
    const kept = new Set(loaded);
    return {
      loaded: loaded.map((id) => this.#layer(id)),
      failures: failures.map(([asset, anchor, code, message, identifier]) => this.#failure(asset, anchor, code, message, identifier)),
      diagnostics: diagnostics.map(([identifier, member, severity, message]) => ({ identifier, member, severity, message })),
      reads: reads.map(([id, identifier, bytes, prims, start, end, own]) => ({
        layer: kept.has(id) ? this.#layer(id) : null,
        identifier,
        bytes,
        prims,
        time: start === null || end === null || own === null ? null : { start, end, own },
      })),
      compositions: compositions.map(([layers, start, end]) => ({
        layers,
        time: start === null || end === null ? null : { start, end },
      })),
    };
  }

  /**
   * Runs the loop until no asset is unavailable: {@link Stage.unavailable},
   * fetch every unavailable identifier from `source` at once, {@link Stage.supply}
   * what arrived, {@link Stage.readSupplied}; once nothing is unavailable,
   * {@link Stage.loadSupplied} composes what the rounds read, which may
   * ask for more (an arc in a variant another layer selects).
   *
   * A fetch that throws fails the loop with `resolve.fetch` (naming the
   * identifier) after what the other fetches of its round returned is
   * loaded. `signal` aborts it with `resolve.aborted`. Either way the
   * stage composes what was read first. The error's `partialResult` keeps
   * the load report, including import failures from the same round. A byte
   * budget leaves remaining assets available to resolve later. Supply
   * `options.sizeOf` to fetch known-size assets together without starting one
   * that cannot fit.
   */
  async resolve(source: AssetSource, options: ResolveOptions = {}): Promise<ResolveResult> {
    const { signal, maxRounds = 100, maxBytes, sizeOf } = options;
    if (maxBytes !== undefined && (!Number.isSafeInteger(maxBytes) || maxBytes < 0)) {
      throw new LayerstackError("argument.invalid", "resolve", "maxBytes must be a nonnegative safe integer");
    }
    const loaded: Layer[] = [];
    const failures: AssetFailure[] = [];
    const diagnostics: ImportDiagnostic[] = [];
    const reads: LayerRead[] = [];
    const compositions: Composition[] = [];
    const supplied = new Set<string>();
    const fetched = new Set<string>();
    let budgetExhausted = false;
    let rounds = 0;
    let bytes = 0;
    // Whether layers were read since the stage last composed.
    let read = false;
    const record = (result: LoadResult): void => {
      loaded.push(...result.loaded);
      failures.push(...result.failures);
      diagnostics.push(...result.diagnostics);
      reads.push(...result.reads);
      compositions.push(...result.compositions);
    };
    const compose = (): void => {
      read = false;
      record(this.loadSupplied());
    };
    const supply = (identifier: string, data: Uint8Array | null): void => {
      this.supply(identifier, data);
      supplied.add(identifier);
      bytes += data?.byteLength ?? 0;
      read = true;
    };
    const fetch = async (identifier: string): Promise<Uint8Array | null> => {
      fetched.add(identifier);
      try {
        return await source.fetch(identifier, signal);
      } catch (error) {
        throw fetchError("resolve", identifier, error);
      }
    };
    const checkAbort = (): void => {
      if (signal?.aborted) {
        throw new LayerstackError("resolve.aborted", "resolve", "the signal aborted", { cause: signal.reason });
      }
    };
    const result = (): ResolveResult => ({
      loaded, failures, diagnostics, reads, compositions, rounds, fetched: fetched.size, bytes, budgetExhausted,
    });
    const fetchBatch = async (identifiers: readonly string[]): Promise<void> => {
      const settled = await Promise.allSettled(identifiers.map(fetch));
      checkAbort();
      let failed: unknown;
      for (const [index, outcome] of settled.entries()) {
        if (outcome.status === "rejected") {
          failed ??= outcome.reason;
        } else if (!budgetExhausted) {
          if (maxBytes !== undefined && (outcome.value?.byteLength ?? 0) > maxBytes - bytes) {
            budgetExhausted = true;
          } else {
            supply(identifiers[index]!, outcome.value);
          }
        }
      }
      if (failed !== undefined) throw failed;
    };
    const measure = async (identifier: string): Promise<number | null> => {
      let size: number | null;
      try {
        size = await (sizeOf?.(identifier, signal) ?? null);
      } catch (error) {
        throw fetchError("resolve", identifier, error, "read the asset size");
      }
      if (size !== null && (!Number.isSafeInteger(size) || size < 0)) {
        throw new LayerstackError("argument.invalid", "resolve", "asset size must be a nonnegative safe integer or null", { identifier });
      }
      return size;
    };
    try {
      for (;;) {
        const unavailable = [...new Set(this.unavailable().map((asset) => asset.identifier))];
        if (unavailable.length === 0) {
          if (!read) break;
          compose();
          continue;
        }
        // Supplied and still wanted is stuck, unless the stage read it and
        // its bytes were freed: another layer of it wants them again.
        const stuck = unavailable.find(
          (identifier) => supplied.has(identifier) && !this.#call("resolve", (native) => native.isReleased(identifier)),
        );
        if (stuck !== undefined) {
          throw new LayerstackError("resolve.stuck", "resolve", "an asset was supplied but is still unavailable", {
            identifier: stuck,
          });
        }
        if (rounds === maxRounds) {
          throw new LayerstackError("resolve.limit", "resolve", `assets still unavailable after ${maxRounds} rounds`);
        }
        checkAbort();
        if (maxBytes === bytes) {
          if (read) compose();
          budgetExhausted = this.unavailable().length > 0;
          break;
        }
        rounds += 1;
        if (maxBytes === undefined) {
          await fetchBatch(unavailable);
        } else {
          const sizes = sizeOf === undefined ? [] : await Promise.allSettled(unavailable.map(measure));
          checkAbort();
          let at = 0;
          while (at < unavailable.length && !budgetExhausted) {
            if (bytes === maxBytes) {
              budgetExhausted = true;
              break;
            }
            const size = sizes[at];
            if (size?.status === "rejected") throw size.reason;
            if (size?.value == null) {
              await fetchBatch([unavailable[at++]!]);
              continue;
            }

            // Reserve a contiguous batch in stage request order. Recheck
            // actual lengths before supplying any of its responses.
            const start = at;
            let remaining = maxBytes - bytes;
            while (at < sizes.length) {
              const hint = sizes[at]!;
              if (hint.status === "rejected" || hint.value === null || hint.value > remaining) break;
              remaining -= hint.value;
              at += 1;
            }
            if (at === start) {
              budgetExhausted = true;
            } else {
              await fetchBatch(unavailable.slice(start, at));
            }
          }
        }
        if (read) record(this.readSupplied());
        if (budgetExhausted) {
          if (read) compose();
          budgetExhausted = this.unavailable().length > 0;
          break;
        }
      }
    } catch (error) {
      // The stage composes what the rounds read before the loop fails; a
      // failure composing is the same failure again, reported once.
      if (read) {
        try {
          compose();
        } catch {
          // Reported as `error`.
        }
      }
      if (error instanceof LayerstackError) {
        Object.assign(error, { partialResult: result() });
      }
      throw error;
    }
    return result();
  }

  /**
   * Plans what value clips the attribute at `path` needs at
   * `options.time`, and reads those already supplied, replanning after
   * each read (a manifest can reveal more). Without a time it plans what
   * untimed introspection needs: the clip metadata, and a set's single
   * clip, that settle whether the attribute might vary with time
   * ({@link Stage.valueSourcesMightBeTimeVarying}, which answers `true`
   * until then). Supply what {@link ClipPreparation.unavailable} lists
   * ({@link Stage.supply}, `null` for an asset that does not exist) and
   * prepare again until it is complete, or let
   * {@link Stage.resolveClipQuery} do so.
   *
   * Clips are not stage dependencies ({@link Stage.unavailable} never
   * lists them): a stage reads only the clips a query needs.
   *
   * Spec: AOUSD Core §12.3, §12.5 (value clips). OpenUSD reads clip layers
   * as it resolves values (`Usd_ClipSet`).
   *
   * Throws `path.invalid` for a path that is not a property path.
   */
  prepareClipQuery(path: string, options: ClipQueryOptions = {}): ClipPreparation {
    const { time, maxLoads = 64, maxDemands = 256 } = options;
    const record = this.#call("prepareClipQuery", (native) =>
      native.prepareClipQuery(path, time, maxLoads, maxDemands),
    ) as [boolean, boolean, bigint, string | null, Row[], Row[], Row[], Row[]];
    this.#notify();
    const [complete, budgetExhausted, loadAttempts, error, demands, unavailable, failures, issues] = record;
    return Object.freeze({
      complete,
      demands: demands.map(
        ([assetPath, anchor, role, reason, status, owner, clipSet]) =>
          Object.freeze({ assetPath, anchor: this.#layer(anchor as bigint), role, reason, status, owner, clipSet }) as ClipDemand,
      ),
      unavailable: unavailable.map(([identifier, assetPath, anchor, role, owner, clipSet]) =>
        Object.freeze({
          identifier: identifier as string,
          assetPath: assetPath as string,
          anchor: this.#layer(anchor as bigint),
          role: role as ClipDemand["role"],
          owner: owner as string,
          clipSet: clipSet as string,
        }),
      ),
      failures: failures.map(([asset, anchor, code, message, identifier]) => this.#failure(asset, anchor, code, message, identifier)),
      issues: issues.map(([owner, clipSet, code]) =>
        Object.freeze({ owner: owner as string, clipSet: clipSet as string, code: code as string }),
      ),
      error,
      budgetExhausted,
      loadAttempts: Number(loadAttempts),
    });
  }

  /**
   * Runs {@link Stage.prepareClipQuery} until nothing it needs is
   * unavailable: prepare, fetch every unavailable identifier from `source`
   * at once, {@link Stage.supply} what arrived, prepare again. The result
   * is the last preparation; it is incomplete when a supplied clip failed
   * to read or a budget ran out.
   *
   * Fails as {@link Stage.resolve} does: `resolve.fetch`, `resolve.stuck`,
   * `resolve.limit` and `resolve.aborted`.
   */
  async resolveClipQuery(
    path: string,
    source: AssetSource,
    options: ResolveClipQueryOptions = {},
  ): Promise<ResolveClipQueryResult> {
    const { signal, maxRounds = 100 } = options;
    const supplied = new Set<string>();
    let rounds = 0;
    let bytes = 0;
    for (;;) {
      const prepared = this.prepareClipQuery(path, options);
      const unavailable = [...new Set(prepared.unavailable.map((asset) => asset.identifier))];
      if (unavailable.length === 0) {
        return Object.freeze({ ...prepared, rounds, fetched: supplied.size, bytes });
      }
      const stuck = unavailable.find(
        (identifier) =>
          supplied.has(identifier) && !this.#call("resolveClipQuery", (native) => native.isReleased(identifier)),
      );
      if (stuck !== undefined) {
        throw new LayerstackError("resolve.stuck", "resolveClipQuery", "an asset was supplied but is still unavailable", {
          identifier: stuck,
        });
      }
      if (rounds === maxRounds) {
        throw new LayerstackError("resolve.limit", "resolveClipQuery", `clips still unavailable after ${maxRounds} rounds`);
      }
      rounds += 1;
      if (signal?.aborted) {
        throw new LayerstackError("resolve.aborted", "resolveClipQuery", "the signal aborted", { cause: signal.reason });
      }
      const settled = await Promise.allSettled(unavailable.map(async (identifier) => source.fetch(identifier, signal)));
      if (signal?.aborted) {
        throw new LayerstackError("resolve.aborted", "resolveClipQuery", "the signal aborted", { cause: signal.reason });
      }
      let failed: LayerstackError | null = null;
      settled.forEach((outcome, index) => {
        const identifier = unavailable[index] as string;
        if (outcome.status === "rejected") {
          failed ??= fetchError("resolveClipQuery", identifier, outcome.reason);
          return;
        }
        this.supply(identifier, outcome.value);
        supplied.add(identifier);
        bytes += outcome.value?.byteLength ?? 0;
      });
      if (failed !== null) {
        // Read what the round's other fetches returned before failing.
        this.prepareClipQuery(path, options);
        throw failed;
      }
    }
  }

  /** Every layer the stage holds, read or anonymous, with the root first. */
  layers(): Layer[] {
    const [root, , rows, editLayer] = this.#call("layers", (native) => native.layers()) as [
      bigint,
      bigint | null,
      Row[],
      bigint | null,
    ];
    const layers = rows.map(([id, identifier, format, readOnly, , extension]) => {
      const layer = this.#remember(id as bigint, identifier as string | null, extension as string, readOnly as boolean);
      layerFormats.set(layer, format as string);
      return layer;
    });
    this.#root = this.#layers.get(root) ?? null;
    this.#editLayer = editLayer === null ? null : (this.#layers.get(editLayer) ?? null);
    return layers;
  }

  /**
   * The layer with `id`, the same `Layer` every time: for an id that native
   * code returns, such as the source layer of a resolved value on a stage
   * opened with {@link OpenOptions.provenance}. Any layer the stage holds
   * has one, a muted layer and a layer reached only through an arc
   * included ({@link Stage.layers}).
   *
   * A layer muted by identifier before the stage read it has an id but
   * no `Layer`: as OpenUSD never opens a muted layer (`SdfLayer::Find`
   * gives none, and `UsdStage::GetLayerStack` leaves it out), the stage
   * does not read it, and {@link Stage.mutedIdentifiers} lists it. Once
   * unmuted and read ({@link Stage.resolve}), its id names the `Layer`
   * read from it.
   *
   * Throws `argument.invalid` when `id` is not a `bigint`, and
   * `layer.unknown` when the stage holds no layer with it: an asset it
   * has not read yet has none, a layer muted before it was read
   * included.
   */
  layer(id: bigint): Layer {
    if (typeof id !== "bigint") {
      throw new LayerstackError("argument.invalid", "layer", "expected a bigint layer id");
    }
    this.#call("layer", () => undefined);
    return this.#layer(id, "layer");
  }

  /**
   * The sublayers `layer` authors, strongest first, as OpenUSD's
   * `SdfLayer::GetSubLayerPaths` and `GetSubLayerOffsets` read them: what
   * the sublayer edits change ({@link InsertSublayerEdit} and its
   * siblings), whose `index` is a place in this list. Throws
   * `layer.affinity` for another stage's layer.
   *
   * ```ts
   * stage.sublayers(stage.root); // [{ asset: "./shot.usda", layerOffset: { offset: 10, scale: 1 } }]
   * ```
   */
  sublayers(layer: Layer): Sublayer[] {
    this.#own("sublayers", layer);
    const rows = this.#call("sublayers", (native) => native.layerSublayers(layer.id));
    return rows.map(([asset, offset, scale]) => ({ asset, layerOffset: { offset, scale } }));
  }

  /**
   * The files the registered format reading `layer` asked for to build
   * it, besides its own source, in the order it asked for them, those it
   * could not read included: the `<xi:include>`s of a `.mtlx` document,
   * each looked for as MaterialX looks for a loose file. Empty for a USD
   * layer. A reload ({@link Stage.reload}) resolves each path again, and
   * reads the layer again when one finds another file or the host
   * supplies one anew. One the host has not supplied yet is wanted
   * ({@link Stage.unavailable}) under its own identifier, for the arc or
   * sublayer naming the layer (or as a `"dependency"` of a layer already
   * read, such as the root), and the layer is read again once it is
   * supplied. Throws `layer.affinity` for another stage's layer. OpenUSD:
   * `SdfLayer::GetExternalAssetDependencies`.
   *
   * ```ts
   * stage.externalAssetDependencies(look);
   * // [{ identifier: "looks/lib/defs.mtlx", assetPath: "lib/defs.mtlx", anchor: null, error: null }]
   * ```
   */
  externalAssetDependencies(layer: Layer): ExternalAssetDependency[] {
    this.#own("externalAssetDependencies", layer);
    const rows = this.#call("externalAssetDependencies", (native) => native.layerDependencies(layer.id));
    return rows.map(([identifier, assetPath, anchor, error]) => ({ identifier, assetPath, anchor, error }));
  }

  /**
   * What `layer` itself authors at `path`: the spec there, or `null` when
   * the layer holds none, as OpenUSD's `SdfLayer::GetPseudoRoot` (`/`),
   * `GetPrimAtPath` and `GetPropertyAtPath` find it. Where the stage's
   * reads say what composes ({@link Prim.compositionArcs},
   * {@link Stage.metadata}, {@link Prim.appliedSchemas}), this says which
   * layer holds an opinion: whether the layer edits go to authors the
   * `active` a Clear would remove, which layer's list holds a reference to
   * remove, where `upAxis` is authored. See {@link LayerSpec} for what each
   * kind of spec gives.
   *
   * `path` is in the layer's own namespace: the pseudo-root `/`, a prim
   * path, a property path, or a path inside variants, a selection written
   * after its prim (`/World/Robot{finish=painted}` is the variant spec,
   * `/World/Robot{finish=painted}Decal` a prim spec inside it,
   * `/World/Robot{finish=painted}.color` a property spec of the variant),
   * the spelling {@link EditTarget.mapPath}, {@link EditTarget.site} and
   * {@link Opinion.specPath} use. For a layer of the stage's own layer stack
   * a stage path is the layer's path; for any other layer, or inside a
   * variant, map the stage path through the edit target that writes there:
   * `stage.layerSpec(target.layer, target.mapPath(path))`, when `mapPath`
   * gives a path. A variant set spec (`/World/Robot{finish=}`) is not a
   * path here: its variants are in its prim spec's
   * {@link PrimSpec.variantSets}.
   *
   * The read looks the one spec up and reads its fields; it composes,
   * exports and walks nothing, and decodes no value, so a large or lazily
   * read value stays as it is. A muted layer's specs are read as they are.
   * The result is a snapshot: read again after an edit or an undo.
   *
   * Throws `layer.affinity` for another stage's layer, `argument.invalid`
   * when `path` is not a string, and `path.invalid` when it is not a spec
   * path.
   *
   * AOUSD Core §7.3 (specs and their paths), §7.6 (spec fields), §12.4
   * (list ops). OpenUSD: `SdfLayer::GetPseudoRoot`, `GetPrimAtPath`,
   * `GetPropertyAtPath`, `SdfSpec::ListFields`,
   * `SdfLayer::ListTimeSamplesForPath`.
   *
   * ```ts
   * const spec = stage.layerSpec(stage.editLayer!, "/World/Robot");
   * if (spec?.type === "prim" && spec.active !== null) {
   *   // the layer edits go to authors `active`: offer Clear
   * }
   * spec?.type === "prim" && spec.references?.prepended; // [{ asset: "./robot.usda", primPath: null, layerOffset: { offset: 0, scale: 1 }, customData: null }]
   * stage.layerSpec(stage.root, "/").fields; // ["defaultPrim", "upAxis"]
   * ```
   */
  layerSpec(layer: Layer, path: "/"): PseudoRootSpec;
  layerSpec(layer: Layer, path: string): LayerSpec | null;
  layerSpec(layer: Layer, path: string): LayerSpec | null {
    this.#own("layerSpec", layer);
    if (typeof path !== "string") {
      throw new LayerstackError("argument.invalid", "layerSpec", "expected a path string");
    }
    const record = this.#call("layerSpec", (native) => native.layerSpec(layer.id, path)) as Row | null;
    return record === null ? null : decodeLayerSpec(this.layerstack, record);
  }

  /**
   * Whether `layer` changed since it was read or last saved, or, an
   * anonymous layer never saved (the session layer), since it was
   * created: a new one is clean until its first edit. An edit undone
   * leaves it dirty, as OpenUSD's `SdfLayer::IsDirty` reports change
   * since the save, not a difference from it; {@link UndoHistory.isAt}
   * tells when undo brought the edits back to a save. Throws
   * `layer.affinity` for another stage's layer.
   */
  isDirty(layer: Layer): boolean {
    this.#own("isDirty", layer);
    return this.#call("isDirty", (native) => native.layerDirty(layer.id));
  }

  /**
   * The edit target of `layer`, a layer of the stage's own layer stack
   * (the session layer, the root and their sublayers), as OpenUSD's
   * `UsdStage::GetEditTargetForLocalLayer` makes it: every path maps to
   * itself, and stage times map through the offset the stack reads the
   * layer at, so a sample set at stage time 15 in a sublayer authored with
   * `(offset = 10)` lands at its time 5. A bare `Layer` passed as a target
   * means this target.
   *
   * Throws `layer.affinity`, `layer.muted`, and `layer.outside_stack` for
   * a layer the stage reaches only through an arc: edit that through an
   * {@link Opinion.editTarget} or a {@link CompositionArc.editTarget}.
   */
  editTargetForLayer(layer: Layer): EditTarget {
    this.#own("editTargetForLayer", layer);
    const record = this.#call("editTargetForLayer", (native) => native.editTargetForLayer(layer.id)) as NativeTarget;
    return this.mintTarget(record);
  }

  /**
   * Whether `layer` is in the stage's own layer stack, unmuted, as
   * OpenUSD's `UsdStage::HasLocalLayer` says: whether it can be passed as
   * a bare `target`. Throws `layer.affinity` for another stage's layer.
   */
  hasLocalLayer(layer: Layer): boolean {
    this.#own("hasLocalLayer", layer);
    return this.#call("hasLocalLayer", (native) => native.hasLocalLayer(layer.id));
  }

  /**
   * Mutes `layer`, as OpenUSD's `UsdStage::MuteLayer` does: the stage
   * recomposes without its opinions and its sublayers, wherever it reaches
   * it (a sublayer, the session layer, a reference's or payload's layer),
   * and change listeners hear it before this returns
   * ({@link Changes.mutedLayers}). Returns whether its muting changed:
   * `false` for a layer muted already.
   *
   * `layer` is a {@link Layer} of the stage, or an identifier, anchored to
   * the root layer as OpenUSD anchors a muted identifier: `./lamp.usda`,
   * `lamp.usda` and `parts/../lamp.usda` beside a root `set/scene.usda`
   * all name `set/lamp.usda`, the layer an arc authored on the root to
   * that path reads. An identifier may name a layer the stage has not
   * read: it is not read while muted, and an arc or sublayer to it, now or
   * added later, composes muted (`composition.muted_asset` for an arc)
   * instead of asking for it ({@link Stage.unavailable}). The empty
   * identifier names nothing.
   *
   * Muting is the stage's state, not an edit: it makes no receipt, and
   * undo neither undoes it nor is blocked by it. The layer keeps its
   * content and its unsaved edits, and composes again when unmuted.
   * While it is muted, edits that target it fail with `layer.muted` and
   * {@link Stage.save} without a layer skips it (`save(layer)` writes it).
   * {@link Stage.move} and {@link Stage.delete} neither read nor edit a
   * muted layer, as OpenUSD's `UsdNamespaceEditor` does: its specs stay at
   * the old path, and the paths it authors are not repaired. Muting a
   * layer the stage does not use is not an error, as in OpenUSD; it
   * changes no prim.
   *
   * Throws `layer.affinity` for another stage's layer, `mute.root_layer`
   * for the root ({@link Stage.root}, by any spelling), which cannot be
   * muted, `argument.invalid` for neither a layer nor a string, and the
   * `io.*` error of an identifier that cannot be anchored.
   */
  muteLayer(layer: Layer | string): boolean {
    return this.#mute("muteLayer", [layer], []);
  }

  /**
   * Unmutes `layer`, a {@link Layer} or an identifier as
   * {@link Stage.muteLayer} takes it, as OpenUSD's `UsdStage::UnmuteLayer`
   * does: the stage recomposes with it again, and listeners hear it
   * ({@link Changes.unmutedLayers}). Returns whether its muting changed:
   * `false` for a layer not muted, the root included. A layer muted before
   * the stage read it, and assets its content asks for that the stage has
   * not read, are unavailable afterwards: `await stage.resolve(source)`.
   *
   * Throws as {@link Stage.muteLayer} does.
   */
  unmuteLayer(layer: Layer | string): boolean {
    return this.#mute("unmuteLayer", [], [layer]);
  }

  /**
   * Mutes the layers of `mute`, then unmutes those of `unmute`, as one
   * request: one recomposition, heard as one change, as OpenUSD's
   * `UsdStage::MuteAndUnmuteLayers`. Each is a {@link Layer} or an
   * identifier, as {@link Stage.muteLayer} takes it. Returns whether the
   * muted layers changed.
   *
   * As in OpenUSD, an unmute spelled as a mute is dropped, so the layer
   * stays muted; a {@link Layer} is spelled by its identifier. A layer
   * named under two spellings (`b.usda` to mute, `./b.usda` to unmute) is
   * muted, then unmuted, and listeners hear no change of it. A request
   * naming the root among the layers to mute fails as a whole
   * (`mute.root_layer`) and changes nothing, where OpenUSD reports an
   * error and mutes the others.
   *
   * Throws as {@link Stage.muteLayer} does.
   */
  muteAndUnmuteLayers(mute: Iterable<Layer | string>, unmute: Iterable<Layer | string>): boolean {
    return this.#mute("muteAndUnmuteLayers", [...mute], [...unmute]);
  }

  /**
   * The validators the stage can run, in the order a run executes them:
   * OpenUSD's validators by their names
   * (`usdGeomValidators:StageMetadataChecker`), with their keywords,
   * schema types and fixers, Layerstack's own checks
   * (`layerstack:MeshTopology`), then OpenUSD's package validators
   * (`usdUtilsValidators:MissingReferenceValidator`), which check the
   * stage's files. OpenUSD: `UsdValidationRegistry`.
   */
  validators(): ValidatorInfo[] {
    return decodeValidators(this.native("validators", (native) => native.validators()));
  }

  /**
   * Validates the stage, as OpenUSD's `UsdValidationContext::Validate`
   * does: the validators `options` names and those with one of its
   * keywords (every validator with neither), on active, loaded, defined,
   * non-abstract prims and instance proxies, or only on `options.prim`
   * (and beneath it, with `subtree`). A run edits nothing: apply a fixer
   * with {@link fixValidationProblem}. A whole-stage run that selects a
   * package validator first reads the stage's dependencies in every
   * variant, and the directory of each package among them, through the
   * host's storage, releasing nothing; its problems are at layer sites. A
   * file the host has neither supplied nor confirmed absent leaves the
   * validators that need it in `failures`, not reporting it missing. A
   * prim run runs no package validator.
   *
   * Throws `validation.unknown_validator` for a name no validator has,
   * `prim.not_found` for `options.prim`, `argument.invalid` for no times
   * or a time that is not finite.
   */
  validate(options: ValidateOptions = {}): ValidationReport {
    const validators = [...(options.validators ?? [])];
    const keywords = [...(options.keywords ?? [])];
    const subtree = options.subtree ?? false;
    // The module reads NaN as the default time.
    const times = options.times === undefined ? undefined : Float64Array.from(options.times, (time) => time ?? Number.NaN);
    const shaderNodes = options.shaderNodes;
    const record =
      shaderNodes === undefined
        ? this.native("validate", (native) => native.validate(validators, keywords, options.prim, subtree, times))
        : shaderNodes.withStage("validate", this, (registry, native) =>
            native.validateWithShaderNodes(registry, validators, keywords, options.prim, subtree, times),
          );
    return decodeReport(record, (id) => this.#layer(id, "validate"));
  }

  /**
   * Every source asset or source code the stage's `Shader` prims name,
   * per shader and source type (`info:<type>:sourceAsset`,
   * `info:<type>:sourceCode`), on the prims {@link validate} visits, each
   * asset anchored as {@link ShaderNodeRegistry.nodeForShader} anchors it.
   * The registry never parses: register a node for each
   * ({@link ShaderNodeRegistry.registerShaderDefinitionFor},
   * {@link ShaderNodeRegistry.registerMaterialXNodeFor},
   * {@link ShaderNodeRegistry.registerSource}) and validate with that
   * registry (`shaderNodes`), which otherwise reports each as
   * `UnregisteredShaderSource`. Several shaders may name one source.
   */
  shaderSourceRequests(): ShaderSourceRequest[] {
    const rows = this.#call("shaderSourceRequests", (native) => native.shaderSourceRequests()) as Row[];
    return rows.map(([shader, sourceType, request]) =>
      Object.freeze({ shader: shader as string, sourceType: sourceType as string, request: decodeSource(request as Row) }),
    );
  }

  /**
   * The layers the stage mutes that it holds, by id ({@link Stage.layers}).
   * Never the root. A layer muted by identifier before the stage read it
   * has no {@link Layer}: {@link Stage.mutedIdentifiers} lists it.
   */
  mutedLayers(): Layer[] {
    return this.#mutedRows("mutedLayers")
      .filter(([, , held]) => held)
      .map(([id]) => this.#layer(id));
  }

  /**
   * The identifiers of the layers the stage mutes, sorted, as OpenUSD's
   * `UsdStage::GetMutedLayers` lists them: the layers it holds and those
   * muted by identifier before it read them. An anonymous layer, which
   * has no identifier, is listed only by {@link Stage.mutedLayers}.
   */
  mutedIdentifiers(): string[] {
    return this.#mutedRows("mutedIdentifiers")
      .flatMap(([, identifier]) => (identifier === null ? [] : [identifier]))
      .sort();
  }

  /**
   * Whether the stage mutes `layer`, a {@link Layer} or an identifier as
   * {@link Stage.muteLayer} takes it (OpenUSD's `UsdStage::IsLayerMuted`).
   * Throws `layer.affinity` for another stage's layer.
   */
  isMuted(layer: Layer | string): boolean {
    if (typeof layer === "string") {
      return this.#call("isMuted", (native) => native.isLayerMuted(layer));
    }
    this.#own("isMuted", layer);
    return this.#mutedRows("isMuted").some(([id]) => id === layer.id);
  }

  /**
   * The payload load rules, in namespace order: the literal rules, as
   * OpenUSD's `UsdStage::GetLoadRules().GetRules()` lists them, `[]` when
   * every payload is loaded ({@link LoadRule}). Rules are kept as the
   * calls leave them, not minimized: unloading `/World` after `/` adds
   * its own `none` rule.
   */
  loadRules(): LoadRule[] {
    const rows = this.#call("loadRules", (native) => native.loadRules()) as [string, LoadRule["rule"]][];
    return rows.map(([path, rule]) => ({ path, rule }));
  }

  /**
   * Replaces the payload load rules with `rules` (`"all"`, `"none"` or
   * literal rules, {@link LoadRules}) and recomposes, as OpenUSD's
   * `UsdStage::SetLoadRules` does: listeners hear the prims it resyncs
   * before this returns. Returns whether the rules changed.
   *
   * The rules are the stage's state, not an edit: they make no receipt,
   * and undo neither undoes them nor is blocked by them. The stage reads
   * what the host supplied of the assets the newly included payloads
   * name; the rest are unavailable until supplied
   * (`await stage.resolve(source)`). A payload unloaded keeps its layers.
   *
   * Throws `path.invalid` for a path that is not an absolute prim path and
   * `argument.invalid` for a rule that is not `all`, `only` or `none`,
   * with nothing changed.
   */
  setLoadRules(rules: LoadRules): boolean {
    const flat = flatRules("setLoadRules", rules);
    try {
      return this.#call("setLoadRules", (native) => native.setLoadRules(flat));
    } finally {
      this.#notify();
    }
  }

  /**
   * Loads the payloads at `path`, and with `"withDescendants"` (the
   * default) those beneath it ({@link LoadPolicy}), as OpenUSD's
   * `UsdStage::Load` does, with the payloads of the ancestors it needs:
   * {@link Stage.loadAndUnload} with `path` alone. `stage.prim(path)` is
   * the prim OpenUSD's `Load` returns. Load a path not on the stage yet
   * (inside a payload not loaded) and its rule waits for the prims
   * loading brings.
   *
   * The stage asks for the assets the newly included payloads name
   * ({@link Stage.unavailable}): `await stage.resolve(source)` reads
   * them, and their own payloads the rules include.
   */
  load(path: string, policy: LoadPolicy = "withDescendants"): LoadOutcome {
    return this.loadAndUnload([path], [], policy);
  }

  /**
   * Unloads the payloads at and beneath `path`, as OpenUSD's
   * `UsdStage::Unload` does: {@link Stage.loadAndUnload} with `path`
   * alone.
   */
  unload(path: string): LoadOutcome {
    return this.loadAndUnload([], [path]);
  }

  /**
   * Unloads the payloads at and beneath each of `unload`, then loads
   * those at each of `load` (and beneath it, with `"withDescendants"`),
   * as one request, as OpenUSD's `UsdStage::LoadAndUnload` does: one
   * recomposition, which listeners hear before this returns. Each path
   * gets its rule whether or not a prim is there.
   *
   * Returns what it did ({@link LoadOutcome}): whether the rules changed,
   * and the paths it left out, each with why. As OpenUSD does, it skips a
   * path to load whose nearest prim is inactive (`inactive`) or that has
   * no ancestor on the stage (`not_on_stage`), and a path in an instance
   * prototype (`prototype`), and applies the rest; and a request with
   * only loads that already hold, or only unloads that already hold,
   * changes and refuses nothing.
   *
   * Throws `path.invalid` for a path that is not an absolute prim path,
   * and `argument.invalid` for another policy, with nothing changed.
   */
  loadAndUnload(load: Iterable<string>, unload: Iterable<string>, policy: LoadPolicy = "withDescendants"): LoadOutcome {
    if (policy !== "withDescendants" && policy !== "withoutDescendants") {
      throw new LayerstackError("argument.invalid", "loadAndUnload", 'policy must be "withDescendants" or "withoutDescendants"');
    }
    const loads = [...load];
    const unloads = [...unload];
    try {
      const [changed, refused] = this.#call("loadAndUnload", (native) =>
        native.loadAndUnload(loads, unloads, policy === "withDescendants"),
      ) as [boolean, [string, LoadOutcome["refused"][number]["code"]][]];
      return { changed, refused: refused.map(([path, code]) => ({ path, code })) };
    } finally {
      this.#notify();
    }
  }

  /**
   * The paths of the prims at or beneath `root` (default `/`) whose own
   * composition has payloads, loaded or not, in namespace order, as
   * OpenUSD's `UsdStage::FindLoadable` lists them: active prims only, and
   * payloads beneath an unloaded one are found once it loads. Each is a
   * prim whose {@link Prim.hasAuthoredPayloads} holds. Throws
   * `path.invalid` for a path that is not an absolute prim path.
   */
  findLoadable(root = "/"): string[] {
    return this.#call("findLoadable", (native) => native.findLoadable(root));
  }

  /**
   * The paths of the prims whose payloads the stage includes, in
   * namespace order, as OpenUSD's `UsdStage::GetLoadSet` lists them
   * (inactive prims included).
   */
  loadSet(): string[] {
    return this.#call("loadSet", (native) => native.loadSet());
  }

  /**
   * The stage's metadata field `key` (`upAxis`, `metersPerUnit`,
   * `startTimeCode`, `endTimeCode`, `timeCodesPerSecond`), as OpenUSD's
   * `UsdStage::GetMetadata` reads it: the session layer's opinion over the
   * root layer's, else the field's fallback (`upAxis` reads `Y`,
   * `metersPerUnit` `0.01`); `null` for a field with neither. Sublayers'
   * metadata does not take part. `subLayers` lists the root layer's
   * authored sublayer paths. Use {@link Stage.sublayers} for offsets or
   * for a specific layer. Asset paths are as authored.
   *
   * ```ts
   * stage.metadata("upAxis"); // { kind: "scalar", type: "token", value: "Z" }
   * ```
   */
  metadata(key: string): Value | null {
    return decodeValue(this.layerstack, this.#call("metadata", (native) => native.stageMetadata(key)));
  }

  /**
   * The schemas the stage was composed with, sorted by name: OpenUSD's
   * and any passed to `open` ({@link OpenOptions.schemas}). A concrete
   * typed schema is what a prim's `typeName` may name (a `definePrim`
   * edit's `typeName`); an applied schema is what its `apiSchemas` may
   * list. Read once per stage: the registry is fixed when it opens.
   *
   * ```ts
   * stage.schemas().filter((schema) => schema.kind === "concreteTyped" && schema.bases.includes("Gprim"));
   * ```
   */
  schemas(): readonly SchemaInfo[] {
    if (this.#schemas === undefined) {
      const rows = this.#call("schemas", (native) => native.schemas()) as [string, SchemaInfo["kind"], string[], string[], string[]][];
      this.#schemas = Object.freeze(
        rows.map(([name, kind, bases, canOnlyApplyTo, allowedInstanceNames]) =>
          Object.freeze({
            name,
            kind,
            bases: Object.freeze(bases),
            canOnlyApplyTo: Object.freeze(canOnlyApplyTo),
            allowedInstanceNames: Object.freeze(allowedInstanceNames),
          }),
        ),
      );
    }
    return this.#schemas;
  }

  /** The stage's state now: prims, composition errors, unavailable and unresolved assets. */
  status(): Omit<StageStatus, "unresolved"> & { readonly unresolved: readonly Required<UnresolvedAsset>[] } {
    const [prims, errors, rows, confirmedAbsent] = this.#call("status", (native) =>
      native.statusWithMessages?.() ?? native.status(),
    ) as [number, Row[], Row[], string[]];
    const unavailable = this.unavailable();
    const unresolved: Required<UnresolvedAsset>[] = rows.map(([anchor, assetPath, usedBy, identifier, reason, prims, message]) => ({
      assetPath: assetPath as string,
      anchor: this.#layer(anchor as bigint),
      usedBy: usedBy as AssetUse,
      identifier: identifier as string | null,
      reason: reason as string | null,
      message: (message ?? null) as string | null,
      prims: prims as string[],
    }));
    return {
      prims,
      compositionErrors: errors.map(
        ([code, message, prim]): Issue => ({
          code: code as string,
          message: message as string,
          prim: prim as string | null,
        }),
      ),
      unavailable,
      unresolved,
      confirmedAbsent,
      complete: unavailable.length === 0 && unresolved.length === 0,
    };
  }

  /**
   * The skinning binding of the geometry at `path`
   * ({@link SkinningQuery}), or `null` when no skeleton with joint
   * influences binds it (`UsdSkelSkinningQuery`).
   *
   * Throws `prim.not_found`, a `skel.*` code for a binding that is partial
   * or malformed (`skel.input`: joint indices without weights),
   * `skel.method` for an unknown skinning method.
   */
  skinning(path: string): SkinningQuery | null {
    const row = this.#call("skinning", (native) => native.skinning(path)) as Row | null;
    return row === null ? null : new SkinningQuery(this, path, row);
  }

  /**
   * What the stage's skinning cache has done and holds: the evaluator
   * behind {@link SkinningQuery.deformedPoints},
   * {@link SkinningQuery.deformedNormals},
   * {@link SkinningQuery.blendShapedPoints},
   * {@link SkinningQuery.blendShapedNormals} and
   * {@link SkinningQuery.skinningTransforms}, which hears the stage's edits
   * before each read and invalidates only what they touch. Compare two
   * reads to see what a frame cost.
   */
  skinningCache(): SkinningCacheStats {
    const [
      hits,
      misses,
      skeletonBuilds,
      bindingBuilds,
      poseEvaluations,
      influenceResolutions,
      pointVertices,
      normalVectors,
      invalidations,
      resets,
      skeletons,
      bindings,
      usedBytes,
      capacityBytes,
      blendShapeHits,
      blendShapeMisses,
      blendShapedVectors,
      blendShapeBindings,
    ] = this.#call("skinningCache", (native) => native.skinningCache()) as number[];
    return {
      hits: hits as number,
      misses: misses as number,
      skeletonBuilds: skeletonBuilds as number,
      bindingBuilds: bindingBuilds as number,
      poseEvaluations: poseEvaluations as number,
      influenceResolutions: influenceResolutions as number,
      pointVertices: pointVertices as number,
      normalVectors: normalVectors as number,
      invalidations: invalidations as number,
      resets: resets as number,
      skeletons: skeletons as number,
      bindings: bindings as number,
      usedBytes: usedBytes as number,
      capacityBytes: capacityBytes as number,
      blendShapeHits: blendShapeHits as number,
      blendShapeMisses: blendShapeMisses as number,
      blendShapedVectors: blendShapedVectors as number,
      blendShapeBindings: blendShapeBindings as number,
    };
  }

  /**
   * What the stage's transform cache has done and holds: the cache behind
   * {@link Stage.worldTransforms}, {@link Stage.parentToWorldTransforms}
   * and {@link Stage.localTransform}, which hears the stage's edits before
   * each read and invalidates only what they touch. Compare two reads to
   * see what a frame cost.
   */
  transformCache(): TransformCacheStats {
    const [localComputed, worldComputed, hits, prims, changeBatches, resets] = this.#call("transformCache", (native) =>
      native.transformCache(),
    ) as number[];
    return {
      localComputed: localComputed as number,
      worldComputed: worldComputed as number,
      hits: hits as number,
      prims: prims as number,
      changeBatches: changeBatches as number,
      resets: resets as number,
    };
  }

  /** What the stage's bounds caches have done and hold: the caches behind {@link Stage.worldBounds} and its siblings, which hear the stage's edits as {@link Stage.transformCache} does. */
  boundsCache(): BoundsCacheStats {
    const [computed, hits, invalidated, prims, caches, resets] = this.#call("boundsCache", (native) =>
      native.boundsCache(),
    ) as number[];
    return {
      computed: computed as number,
      hits: hits as number,
      invalidated: invalidated as number,
      prims: prims as number,
      caches: caches as number,
      resets: resets as number,
    };
  }

  /**
   * The local-to-world transform of each prim of `paths` at `time`, in
   * order: 16 numbers per prim in one `Float64Array`, prim `i` at
   * `16 * i`. The pseudo-root's is the identity.
   *
   * Matrices are row by row in OpenUSD's row-vector convention
   * (`GfMatrix4d`): a point `p` transforms as `p * M`, the translation is
   * the last row (`M[12..14]`), and a prim's world transform is its local
   * transform times its parent's. The same 16 numbers, read as
   * column-major, are the column-vector matrix WebGL's `uniformMatrix4fv`
   * and most engines take: upload them as they are.
   *
   * The stage keeps a transform cache that hears its edits: each frame
   * recomputes only the transforms an edit touched or that vary with time
   * (`UsdGeomXformCache::GetLocalToWorldTransform`).
   *
   * Throws `prim.not_found` naming the first path no prim is at.
   */
  worldTransforms(paths: readonly string[], options: { readonly time?: number } = {}): Float64Array {
    return this.#call("worldTransforms", (native) => native.worldTransforms([...paths], options.time, false));
  }

  /**
   * Whether each prim's local-to-world transform ({@link Stage.worldTransforms})
   * might differ at another time, the default time included: an op of its
   * local transform, or of an ancestor's up to the nearest
   * `!resetXformStack!`, has time samples (even one), a spline or value
   * clips. `false` means every time reads the same matrix: a renderer can
   * skip the prim when the time changes. Read through the stage's
   * transform cache at `time`, as {@link Stage.worldTransforms} reads.
   *
   * Throws `prim.not_found` naming the first path no prim is at.
   */
  worldTransformsMightVary(paths: readonly string[], options: { readonly time?: number } = {}): boolean[] {
    const flags = this.#call("worldTransformsMightVary", (native) =>
      native.worldTransformsMightVary([...paths], options.time),
    );
    return Array.from(flags, (flag) => flag === 1);
  }

  /**
   * The sorted union of the composed time sample times of the attributes
   * at `paths` (`UsdAttribute::GetUnionedTimeSamples`), within `interval`
   * when given (`GetUnionedTimeSamplesInInterval`); a path no attribute is
   * at adds none. {@link Attribute.timeSamplesInInterval} reads one.
   *
   * Throws `path.invalid` for a path that is not a property path.
   */
  unionedTimeSamples(paths: readonly string[], interval: TimeInterval = {}): number[] {
    const times = this.#call("unionedTimeSamples", (native) =>
      native.unionedTimeSamples(
        [...paths],
        interval.min,
        interval.max,
        interval.minClosed ?? true,
        interval.maxClosed ?? true,
      ),
    );
    return Array.from(times);
  }

  /**
   * The composed samples bracketing stage time `time` of each attribute
   * at `paths`, for interpolating between them
   * (`UsdAttribute::GetBracketingTimeSamples`): layer offsets apply, and
   * value clips bracket with their activation and mapping times too. One
   * read for many attributes, as a renderer bracketing every animated
   * attribute of a frame wants; {@link Attribute.bracketingSamples} asks
   * for one. Each read composes the attribute's sample grid again.
   *
   * Throws `path.invalid` for a path that is not a property path.
   */
  bracketingSamples(paths: readonly string[], time: number): BracketingSamples[] {
    const triples = this.#call("bracketingSamples", (native) => native.bracketingSamples([...paths], time));
    const out: BracketingSamples[] = [];
    for (let i = 0; i < triples.length; i += 3) {
      const kind = triples[i];
      out.push(
        kind === 0
          ? { kind: "samples", lower: triples[i + 1] as number, upper: triples[i + 2] as number }
          : kind === 1
            ? { kind: "noSamples" }
            : { kind: "noValue" },
      );
    }
    return out;
  }

  /**
   * Whether each attribute's value might vary with time: several time
   * samples, a spline, or value clips that may supply several, directly
   * or under sparse edits (`UsdAttribute::ValueMightBeTimeVarying`). A
   * single time sample does not vary; {@link Stage.valueSourcesMightBeTimeVarying}
   * counts it. `true` too while the clip metadata, or a clip set's single
   * clip, that settles it is not loaded: load them with
   * {@link Stage.resolveClipQuery} without a time. `false` for a path no
   * attribute is at. One read for many attributes:
   * {@link Attribute.mightBeTimeVarying} asks for one.
   *
   * Throws `path.invalid` for a path that is not a property path.
   */
  valuesMightBeTimeVarying(paths: readonly string[]): boolean[] {
    const flags = this.#call("valuesMightBeTimeVarying", (native) => native.valuesMightVary([...paths]));
    return Array.from(flags, (flag) => flag === 1);
  }

  /**
   * Whether each attribute's value source might vary with time, the
   * default time included: time samples (even one), a spline or value
   * clips supply it, directly or under sparse edits
   * (`UsdAttributeQuery::ValueSourceMightBeTimeVarying`). `true` too
   * while the clip metadata that settles whether value clips supply it is
   * not loaded: unknown is answered conservatively. Load it with
   * {@link Stage.resolveClipQuery} (or {@link Stage.prepareClipQuery})
   * without a time. `false` for a path no
   * attribute is at; `false` means every time reads the same value. One read for many attributes: {@link Attribute.valueSourceMightBeTimeVarying}
   * asks for one.
   *
   * Throws `path.invalid` for a path that is not a property path.
   */
  valueSourcesMightBeTimeVarying(paths: readonly string[]): boolean[] {
    const flags = this.#call("valueSourcesMightBeTimeVarying", (native) => native.valueSourcesMightVary([...paths]));
    return Array.from(flags, (flag) => flag === 1);
  }

  /** The local-to-world transform of each prim's parent of `paths` at `time`, as {@link Stage.worldTransforms} lays them out (`UsdGeomXformCache::GetParentToWorldTransform`). */
  parentToWorldTransforms(paths: readonly string[], options: { readonly time?: number } = {}): Float64Array {
    return this.#call("parentToWorldTransforms", (native) =>
      native.worldTransforms([...paths], options.time, true),
    );
  }

  /**
   * The local transform of the prim at `path` at `time`: the product of
   * its ops, whether it resets the transform stack, and the ops that did
   * not contribute as written (`UsdGeomXformCache::GetLocalTransformation`).
   * The identity for a prim that is not `Xformable`.
   *
   * Throws `prim.not_found`.
   */
  localTransform(path: string, options: { readonly time?: number } = {}): LocalTransform {
    return decodeLocalTransform(
      this.#call("localTransform", (native) => native.localTransform(path, options.time)) as Row,
    );
  }

  /**
   * The camera at `path` at `time`, as a renderer reads it, or `null` when
   * the prim is not a `Camera` (`UsdGeomCamera::GetCamera`,
   * `GfCamera::GetFrustum`): view and projection matrices as `GfFrustum`
   * computes them, window, clipping range, lens and exposure. With
   * `conform`, its aperture is first fitted to the aspect ratio
   * `conform.aspect` (width over height) by `conform.policy`, as
   * `CameraUtilConformWindow` fits a `GfCamera`.
   *
   * Throws `prim.not_found`, `camera.invalid` when its parameters or
   * transform make no camera, `argument.invalid` for an unknown policy.
   */
  camera(path: string, options: CameraOptions = {}): Camera | null {
    const row = this.#call("camera", (native) =>
      native.camera(path, options.time, options.conform?.policy, options.conform?.aspect),
    ) as Row | null;
    return row === null ? null : decodeCamera(row);
  }

  /** The transform ops of the prim at `path` ({@link Xformable}), or `null` when it is not `Xformable`. Throws `prim.not_found`. */
  xformable(path: string): Xformable | null {
    const row = this.#call("xformable", (native) => native.xformable(path)) as Row | null;
    return row === null ? null : new Xformable(this, path, row);
  }

  /**
   * The computed visibility of each prim of `paths` at `time`, in order:
   * `invisible` when it or an ancestor is, else `inherited`
   * (`UsdGeomImageable::ComputeVisibility`). With a `purpose`, its
   * visibility for that purpose, `visible` among the answers
   * (`ComputeEffectiveVisibility`). `null` for a prim that is not
   * `Imageable`.
   *
   * Throws `prim.not_found` naming the first path no prim is at.
   */
  visibilities(
    paths: readonly string[],
    options: { readonly time?: number; readonly purpose?: string } = {},
  ): (Visibility | null)[] {
    return this.#call("visibilities", (native) =>
      native.visibilities([...paths], options.time, options.purpose ?? null),
    ) as (Visibility | null)[];
  }

  /**
   * The computed purpose of each prim of `paths`, in order: its own
   * authored `purpose`, else the nearest `Imageable` ancestor's, else its
   * fallback (`UsdGeomImageable::ComputePurposeInfo`); `null` for a prim
   * that is not `Imageable`.
   *
   * Throws `prim.not_found` naming the first path no prim is at.
   */
  purposeInfos(paths: readonly string[]): (PurposeInfo | null)[] {
    const rows = this.#call("purposeInfos", (native) => native.purposes([...paths])) as unknown[];
    return rows.map(decodePurpose);
  }

  /**
   * The primvars of the prim at `path`, sorted by name: its declared ones,
   * schema-defined included (`UsdGeomPrimvarsAPI::GetPrimvars`), or with
   * `inherited` those that produce a value, its own and the constant ones
   * its ancestors pass down (`FindPrimvarsWithInheritance`), each
   * {@link Primvar.prim} the prim it is on.
   *
   * Throws `prim.not_found`.
   */
  primvars(path: string, options: { readonly inherited?: boolean } = {}): Primvar[] {
    const rows = this.#call("primvars", (native) => native.primvars(path, options.inherited ?? false)) as Row[];
    return rows.map((row) => new Primvar(this, row));
  }

  /**
   * The primvar `name` (`displayColor` or `primvars:displayColor`) of the
   * prim at `path`, or `null` (`UsdGeomPrimvarsAPI::GetPrimvar`); with
   * `inherited`, its own when it authors a value, else the nearest
   * ancestor's constant one, else its own declaration
   * (`FindPrimvarWithInheritance`).
   *
   * Throws `prim.not_found`.
   */
  primvar(path: string, name: string, options: { readonly inherited?: boolean } = {}): Primvar | null {
    const row = this.#call("primvar", (native) => native.primvar(path, name, options.inherited ?? false)) as Row | null;
    return row === null ? null : new Primvar(this, row);
  }

  /**
   * The bound of each prim of `paths` in world space at `time`, for the
   * included purposes: its geometry's and its descendants', each oriented
   * box as a range and a matrix ({@link BoundingBoxes})
   * (`UsdGeomBBoxCache::ComputeWorldBound`). `alignedRanges` frames a
   * camera.
   *
   * The stage keeps a bounds cache for each set of options that hears its
   * edits, as the transform cache does: a model's authored `extentsHint`
   * stands for its subtree with `useExtentsHint`, a boundable's authored
   * `extent` for its own geometry, and geometry without one is bounded from
   * its points or shape.
   *
   * Throws `prim.not_found` naming the first path no prim is at, a
   * `bounds.*` code for geometry whose bound cannot be computed
   * (`bounds.extent`, `bounds.instancer`).
   */
  worldBounds(paths: readonly string[], options: BoundsOptions = {}): BoundingBoxes {
    return this.#bounds("worldBounds", paths, options, "world");
  }

  /**
   * Compute world bounds in one batch and report failures by input index.
   * An unavailable bound has an empty box plus a failure. A genuinely empty
   * bound has no failure. Invalid or missing paths still throw.
   * Use {@link Stage.worldBounds} to throw on the first bounds failure.
   */
  inspectWorldBounds(paths: readonly string[], options: BoundsOptions = {}): BoundsReport {
    const names = [...paths];
    const row = this.#call("inspectWorldBounds", (native) =>
      native.inspectWorldBounds ? native.inspectWorldBounds(
        names,
        options.time,
        [...(options.purposes ?? [])],
        options.useExtentsHint ?? false,
        options.ignoreVisibility ?? false,
      ) : missingOperation("inspectWorldBounds"),
    ) as Row;
    const failures = (row[3] as [number, string, string][]).map(([index, code, message]) => ({
      index, path: names[index]!, code, message,
    }));
    return Object.freeze({ ...decodeBounds(row), failures });
  }

  /** The bound of each prim of `paths` in its parent's space: {@link Stage.worldBounds} with only the prim's own local transform applied (`UsdGeomBBoxCache::ComputeLocalBound`). */
  localBounds(paths: readonly string[], options: BoundsOptions = {}): BoundingBoxes {
    return this.#bounds("localBounds", paths, options, "local");
  }

  /**
   * The bound of each prim of `paths` in its own space: its extent and its
   * descendants' bounds in it, without its own transform
   * (`UsdGeomBBoxCache::ComputeUntransformedBound`). A boundable's is its
   * extent; the aligned range is the extent of the subtree.
   */
  untransformedBounds(paths: readonly string[], options: BoundsOptions = {}): BoundingBoxes {
    return this.#bounds("untransformedBounds", paths, options, "untransformed");
  }

  /**
   * The bound of each instance of the point instancer at `path` that
   * `instances` names, in world space: its prototype's bound for the
   * included purposes, placed by the instance's transform at `time`
   * (`UsdGeomBBoxCache::ComputePointInstanceWorldBounds`). One box per
   * entry of `instances`, in order ({@link BoundingBoxes}).
   *
   * `instances` are positions in the instancer's arrays (the `indices` of
   * {@link Stage.pointInstances}), not authored `ids`; repeats are allowed.
   * Masked instances have bounds like any other, as in OpenUSD: apply
   * {@link Stage.instanceMask} to leave them out. Each prototype's bound
   * is computed once however many instances use it.
   *
   * Throws `prim.not_found`, `instancer.not_instancer`,
   * `instancer.instance_range` for a position past the instances,
   * `argument.invalid` for an entry that is not a position (a negative or
   * fractional number), `bounds.instancer` for invalid instance data, and
   * the `bounds.*` codes of the prototypes' bounds.
   */
  pointInstanceWorldBounds(path: string, instances: readonly number[], options: BoundsOptions = {}): BoundingBoxes {
    return this.#pointInstanceBounds("pointInstanceWorldBounds", path, instances, options, "world");
  }

  /** {@link Stage.pointInstanceWorldBounds} in the space of the instancer's parent: with only the instancer's local transform applied (`UsdGeomBBoxCache::ComputePointInstanceLocalBounds`). */
  pointInstanceLocalBounds(path: string, instances: readonly number[], options: BoundsOptions = {}): BoundingBoxes {
    return this.#pointInstanceBounds("pointInstanceLocalBounds", path, instances, options, "local");
  }

  /** {@link Stage.pointInstanceWorldBounds} in the instancer's own space: the instances' transforms alone (`UsdGeomBBoxCache::ComputePointInstanceUntransformedBounds`). */
  pointInstanceUntransformedBounds(path: string, instances: readonly number[], options: BoundsOptions = {}): BoundingBoxes {
    return this.#pointInstanceBounds("pointInstanceUntransformedBounds", path, instances, options, "untransformed");
  }

  /**
   * {@link Stage.pointInstanceWorldBounds} in the space of the prim at
   * `relativeTo`: the instances' world bounds with the inverse of its world
   * transform applied (`UsdGeomBBoxCache::ComputePointInstanceRelativeBounds`,
   * whose OpenUSD 26.11 inverse is on the wrong side, right only when the
   * two transforms commute).
   *
   * Throws as {@link Stage.pointInstanceWorldBounds}, and `prim.not_found`
   * or `bounds.singular` for `relativeTo`.
   */
  pointInstanceRelativeBounds(
    path: string,
    instances: readonly number[],
    relativeTo: string,
    options: BoundsOptions = {},
  ): BoundingBoxes {
    return this.#pointInstanceBounds("pointInstanceRelativeBounds", path, instances, options, "relative", relativeTo);
  }

  /**
   * The `extentsHint` OpenUSD computes for the model at `path`: one extent
   * per purpose in default, render, proxy, guide order, 6 numbers each
   * (`[minX, minY, minZ, maxX, maxY, maxZ]`), trailing empty ones dropped
   * but one kept (`UsdGeomModelAPI::ComputeExtentsHint`). A boundable
   * repeats its computed extent for every purpose.
   *
   * Throws as {@link Stage.worldBounds}.
   */
  extentsHint(path: string, options: BoundsOptions = {}): Float64Array {
    return this.#call("extentsHint", (native) =>
      native.extentsHint(
        path,
        options.time,
        [...(options.purposes ?? [])],
        options.useExtentsHint ?? false,
        options.ignoreVisibility ?? false,
      ),
    );
  }

  /**
   * The instances of the point instancer at `path` at `time`, in the
   * instancer's space: one matrix per instance in one `Float64Array`
   * (laid out as {@link Stage.worldTransforms}), with its prototype index,
   * id and authored position, and the `prototypes` the indices address
   * (`UsdGeomPointInstancer::ComputeInstanceTransformsAtTime`). By default
   * each prototype's own transform applies first and the mask leaves
   * inactive and invisible ids out. Multiply by the instancer's world
   * transform to place them.
   *
   * Throws `instancer.not_instancer` for a prim that is not a
   * `PointInstancer`, an `instancer.*` code for invalid instance data
   * (`instancer.length`, `instancer.prototype_index`).
   */
  pointInstances(path: string, options: InstanceOptions = {}): PointInstances {
    const row = this.#call("pointInstances", (native) =>
      native.instanceTransforms(
        path,
        options.time,
        options.baseTime,
        options.includePrototypeTransform ?? true,
        options.applyMask ?? true,
      ),
    ) as Row;
    return decodeInstances(row);
  }

  /**
   * The native instancing prototypes: for each, the instance roots that
   * share it (`instanceable` prims whose composition is the same), in
   * traversal order; prototypes in the order of their first instance. A
   * prototype's position names it in this snapshot only: an edit may
   * renumber them. Which instances share a prototype is OpenUSD's
   * (`UsdPrim::GetPrototype`, `UsdPrim::GetInstances`); OpenUSD orders its
   * `/__Prototype_N` prims otherwise.
   */
  prototypes(): Prototype[] {
    const rows = this.#call("prototypes", (native) => native.prototypes()) as string[][];
    return rows.map((instances) => ({ instances: Object.freeze([...instances]) }));
  }

  /**
   * The mask of the point instancer at `path` at `time`, one byte per
   * authored instance: 1 drawn, 0 inactive (`inactiveIds`) or invisible
   * (`invisibleIds`); empty when every instance is drawn
   * (`UsdGeomPointInstancer::ComputeMaskAtTime`).
   *
   * Throws `instancer.not_instancer`.
   */
  instanceMask(path: string, options: { readonly time?: number } = {}): Uint8Array {
    return this.#call("instanceMask", (native) => native.instanceMask(path, options.time));
  }

  #bounds(operation: string, paths: readonly string[], options: BoundsOptions, space: string): BoundingBoxes {
    const row = this.#call(operation, (native) =>
      native.bounds(
        [...paths],
        options.time,
        [...(options.purposes ?? [])],
        options.useExtentsHint ?? false,
        options.ignoreVisibility ?? false,
        space,
      ),
    ) as Row;
    return decodeBounds(row);
  }

  #pointInstanceBounds(
    operation: string,
    path: string,
    instances: readonly number[],
    options: BoundsOptions,
    space: string,
    relativeTo?: string,
  ): BoundingBoxes {
    for (const instance of instances) {
      if (!Number.isInteger(instance) || instance < 0 || instance > 0xffffffff) {
        throw new LayerstackError("argument.invalid", operation, `${instance} is not an instance position`);
      }
    }
    const row = this.#call(operation, (native) =>
      native.pointInstanceBounds(
        path,
        Uint32Array.from(instances),
        options.time,
        [...(options.purposes ?? [])],
        options.useExtentsHint ?? false,
        options.ignoreVisibility ?? false,
        space,
        relativeTo,
      ),
    ) as Row;
    return decodeBounds(row);
  }

  /** The root layer's default prim, or null if it does not resolve. */
  defaultPrim(): Prim | null {
    const path = this.#call("defaultPrim", (native) => {
      if (native.defaultPrim) return native.defaultPrim();
      const root = this.layerSpec(this.root, "/");
      if (root?.type !== "pseudoRoot" || !root.defaultPrim) return null;
      const name = root.defaultPrim;
      const path = name.startsWith("/") ? name : "/" + name;
      return this.layerstack.pathKind(path) === "prim" ? path : null;
    });
    return path == null ? null : this.prim(path);
  }

  /** The namespace root at `/`. */
  pseudoRoot(): Prim {
    return this.prim("/")!;
  }

  /** The composed prim at `path`, or `null`. Throws `path.invalid` for a path that is not an absolute prim path. */
  prim(path: string): Prim | null {
    const row = this.#call("prim", (native) => native.prim(path)) as Row | null;
    return row === null ? null : new Prim(this, path, row);
  }

  /**
   * Paths in default traversal order (active, loaded, defined, non-abstract).
   * Set `includeAll` to visit every populated prim or `instanceProxies` to
   * enter native instances. Filter with {@link Prim.isA} after traversal.
   * Pass the result straight to worldTransforms, worldBounds or boundMaterials.
   */
  primPaths(options: { readonly isA?: string; readonly includeAll?: boolean; readonly instanceProxies?: boolean } = {}): string[] {
    const { isA, includeAll = false, instanceProxies = false } = options;
    const paths = this.#call("primPaths", native => native.primPaths?.(isA, includeAll, instanceProxies));
    if (paths) return paths;
    // Earlier ABI 11 modules expose all direct children. Keep traversal
    // iterative and filter by schema only after deciding which prims to visit.
    if (instanceProxies) missingOperation("primPaths");
    const result: string[] = [];
    const stack = this.pseudoRoot().childPrims({ includeAll }).reverse();
    while (stack.length) {
      const prim = stack.pop()!;
      if (isA === undefined || prim.isA(isA)) result.push(prim.path);
      const children = prim.childPrims({ includeAll });
      for (let i = children.length - 1; i >= 0; --i) stack.push(children[i]!);
    }
    return result;
  }

  /** The paths of every composed child of the prim at `path`, in namespace order, inactive and abstract ones included. Throws `prim.not_found`. */
  children(path: string): string[] {
    return this.#call("children", (native) => native.children(path));
  }

  /** The attribute at the property path `path` (`/World/Rock.size`), or `null`. */
  attribute(path: string): Attribute | null {
    const row = this.#call("attribute", (native) => native.attribute(path)) as Row | null;
    return row === null ? null : new Attribute(this, path, row);
  }

  /** The relationship at the property path `path` (`/World.lookAt`), or `null`. */
  relationship(path: string): Relationship | null {
    const row = this.#call("relationship", (native) => native.relationship(path)) as Row | null;
    return row === null ? null : new Relationship(this, path, row);
  }

  /** The `Material` at `path` (or of a type derived from it), or `null` when no material is there. Throws `path.invalid`. */
  material(path: string): Material | null {
    const row = this.#call("material", (native) => native.material(path)) as Row | null;
    return row === null ? null : new Material(this, path, row);
  }

  /** The `Shader` at `path` (or of a type derived from it), or `null` when no shader is there. Throws `path.invalid`. */
  shader(path: string): Shader | null {
    const row = this.#call("shader", (native) => native.shader(path)) as Row | null;
    return row === null ? null : new Shader(this, path, row);
  }

  /**
   * The shader nodes this stage defines as shader-definition prims (a
   * `shaderDefs.usda` of custom nodes), as OpenUSD's shader-definition
   * parser reads them (`parse_shader_definitions`), with what kept any
   * from parsing. They are named by the root layer's identifier, whose
   * extension is their context, unless `options` names another file; their
   * source assets are anchored to the layers that author them unless
   * `options.anchorAssets` is `false`. Register them with
   * {@link ShaderNodeRegistry.reloadShaderDefinitions}.
   */
  shaderDefinitions(options: ShaderDefinitionOptions = {}): ShaderDefinitions {
    return decodeShaderDefinitions(
      this.layerstack,
      this.#call("shaderDefinitions", (native) =>
        native.shaderDefinitions(options.definitionUri, options.discoveryType, options.anchorAssets ?? true),
      ),
    );
  }

  /** The shading input or output at the property path `path` (`/Looks/Stone/Surface.inputs:roughness`), or `null`. */
  port(path: string): ShaderPort | null {
    return readPort(this, path);
  }

  /**
   * The connection source the path text `path` names
   * (`/Looks/Stone/Texture.outputs:rgb`), checked against the stage, as
   * OpenUSD's `UsdShadeConnectionSourceInfo(stage, sourcePath)` reads it.
   * Its `source` is what {@link Edit} `connectToSource` takes when it is
   * `valid`. Text that is not a property path gives an empty info rather
   * than throwing; see {@link ConnectionSourceInfo}.
   */
  connectionSourceInfo(path: string): ConnectionSourceInfo {
    return readConnectionSourceInfo(this, path);
  }

  /**
   * The bound material of each prim of `paths`, in order: what
   * {@link Prim.boundMaterial} reads, for many prims at once, sharing the
   * ancestors' bindings and the bound collections' membership as OpenUSD's
   * `UsdShadeMaterialBindingAPI::ComputeBoundMaterials` does. `purpose` is
   * a material purpose (`preview`, `full`); without one, all purposes.
   *
   * Throws `prim.not_found` naming the first path no prim is at.
   */
  boundMaterials(paths: readonly string[], options: { readonly purpose?: string } = {}): (MaterialBinding | null)[] {
    const records = this.#call("boundMaterials", (native) =>
      native.boundMaterials([...paths], options.purpose ?? ""),
    ) as unknown[];
    return records.map(decodeBinding);
  }

  /**
   * The membership of the collection `name` (`lightLink`) on the prim at
   * `path`, asked of each prim of `paths`: OpenUSD's
   * `UsdCollectionAPI::ComputeMembershipQuery` (the schema's `includeRoot`
   * fallback, `expansionRule`, excludes, included collections and
   * `membershipExpression`), then `IsPathIncluded`. Paths inside native
   * instances are their instance proxies'. Its `key` tells equal
   * memberships apart, so a caller evaluating many collections (a draw
   * list's light links) classifies each prim once per distinct one.
   *
   * Throws `path.invalid`, or `prim.not_found` naming `path` or the first
   * of `paths` no prim is at.
   */
  collectionMembership(path: string, name: string, paths: readonly string[]): CollectionMembership {
    const [key, everything, included, reads, readsAny] = this.#call("collectionMembership", (native) =>
      native.collectionMembership(path, name, [...paths]),
    ) as [string, boolean, Uint8Array, string[], boolean];
    return Object.freeze({
      key,
      everything,
      included: Object.freeze(Array.from(included, (byte) => byte !== 0)),
      reads: Object.freeze(reads),
      readsAny,
    });
  }

  /**
   * Collects edits on the same target as {@link Stage.apply}. Use `using`
   * to discard uncommitted operations. Only {@link EditSession.commit}
   * writes the layer.
   */
  edit(target?: Layer | EditTarget): EditSession {
    const through = this.#target("edit", target);
    const batch = this.#call("edit", () => this.#ls.batch());
    return new EditSession(this, batch, () => this.#applyBatch(through, batch));
  }

  /**
   * Applies `edits` through `target`, the {@link Stage.editLayer} by
   * default, atomically: every edit applies, or none does and this throws. Assets the edits ask for that the stage
   * has not read (a new reference, a variant's payload) are unavailable
   * afterwards: the receipt lists them, and {@link Stage.resolve} fetches
   * them. Change listeners run before this returns.
   *
   * `target` is a layer of the stage's own layer stack (its
   * {@link Stage.editTargetForLayer}) or an {@link EditTarget}: an
   * opinion's, to edit where it lives, such as inside a referenced asset,
   * or a variant's. The edits always name stage paths and stage times,
   * which the target maps into its layer.
   *
   * Throws `layer.affinity` (another stage's layer), `target.affinity`
   * (another stage's target), `layer.read_only` (a USDZ member, or no
   * `target` and no edit layer: open with `editLayer: "session"`),
   * `layer.muted`, `layer.outside_stack` (a layer reached only through an
   * arc: pass an opinion's {@link Opinion.editTarget} instead),
   * `target.stale` (no arc maps the target any more),
   * `argument.invalid` or `value.*` for a malformed edit, and `edit.*`
   * when the edits are rejected (`edit.rejected.type_mismatch`,
   * `edit.rejected.unmappable` for a path the target does not map, ...);
   * the error's `edit` is the index of the edit at fault.
   */
  apply(edits: readonly Edit[], target?: Layer | EditTarget): EditReceipt {
    const through = this.#target("apply", target);
    const batch = this.#ls.call("apply", () => this.#ls.batch());
    try {
      this.#ls.call("apply", () => lowerEdits(batch, edits, "apply", this.#ls));
      return this.#applyBatch(through, batch);
    } finally {
      if (!this.#ls.trapped()) {
        batch.free();
      }
    }
  }

  #applyBatch(through: NativeTarget | bigint, batch: NativeEditBatch): EditReceipt {
    const native = this.#call("apply", (stage) =>
      typeof through === "bigint" ? stage.apply(through, batch) : stage.applyTarget(...through, batch),
    );
    const receipt = this.#receipt(native);
    this.#notify();
    return receipt;
  }

  /**
   * Undoes `receipt`: applies its inverse, and returns the receipt of the
   * undo, whose own `undo()` redoes. `receipt` is spent (released).
   *
   * Given several receipts, in the order their edits were applied, undoes
   * them all as one atomic transaction, the newest first, and returns one
   * receipt that redoes them all. Either every receipt is undone and
   * spent, or none is. {@link UndoHistory} undoes its grouped steps so.
   *
   * Throws `receipt.affinity` for another stage's receipt (checked before
   * anything runs), `receipt.released` for a spent one,
   * `argument.invalid` for no receipts or one named twice, and
   * `edit.stale` when a slot the edits wrote changed since: nothing
   * changes, and every receipt stays undoable.
   */
  undo(receipt: EditReceipt | readonly EditReceipt[]): EditReceipt {
    const receipts: readonly EditReceipt[] = Array.isArray(receipt) ? receipt : [receipt];
    if (receipts.length === 0 || new Set(receipts).size !== receipts.length) {
      throw new LayerstackError("argument.invalid", "undo", "expected one or more distinct receipts");
    }
    const natives = receipts.map((each) => {
      if (!(each instanceof EditReceipt) || each.stage !== this) {
        throw new LayerstackError("receipt.affinity", "undo", "the receipt belongs to another stage");
      }
      const native = receiptNatives.get(each);
      if (native === undefined) {
        throw new LayerstackError("receipt.released", "undo", "the receipt was undone or released");
      }
      return native;
    });
    const newest = natives[natives.length - 1]!;
    // Several receipts undo through a combined copy, so a refused undo
    // leaves each of them as it was.
    const combined =
      natives.length === 1
        ? newest
        : this.#call("undo", () => {
            const copy = newest.copy();
            try {
              for (let index = natives.length - 2; index >= 0; index -= 1) copy.absorb(natives[index]!);
            } catch (error) {
              copy.free();
              throw error;
            }
            return copy;
          });
    let native: NativeReceipt;
    try {
      native = this.#call("undo", (stage) => stage.undo(combined));
    } finally {
      if (combined !== newest && !this.#ls.trapped()) combined.free();
    }
    for (const each of receipts) each.release();
    const redo = this.#receipt(native);
    this.#notify();
    return redo;
  }

  /**
   * Selects `variant` of the variant set `set` on `prim` (`null` clears
   * the selection), in `target` or the {@link Stage.editLayer}: a
   * `setVariantSelection` edit. A variant whose arcs need assets the stage
   * has not read leaves them unavailable: `await stage.resolve(source)` after.
   *
   * Throws as {@link Stage.apply}; `layer.read_only` when there is no
   * `target` and no edit layer.
   */
  setVariantSelection(prim: Prim | string, set: string, variant: string | null, target?: Layer | EditTarget): EditReceipt {
    const path = typeof prim === "string" ? prim : prim.path;
    return this.apply([{ type: "setVariantSelection", path, set, variant }], target);
  }

  /**
   * Moves the prim or property at `path` to `to`, as OpenUSD's
   * `UsdNamespaceEditor` moves it: a rename when only the last name
   * changes (`/World/Rock` to `/World/Boulder`), a reparent otherwise.
   * Every opinion of the layer stack that `target` (the
   * {@link Stage.editLayer} by default) is in moves together, the prim's
   * variant sets and the specs inside its variants with it, and the
   * paths that name the moved object (relationship targets, connections,
   * internal arcs, path expressions) are repaired; so one move may edit
   * several layers of the stack. Atomic, with change listeners run before
   * it returns; the receipt undoes it.
   *
   * Child and property orders (`reorder nameChildren`, `reorder
   * properties`) stay as authored, as OpenUSD leaves them: they keep the
   * old name and do not list the new one, so a renamed child the order
   * placed takes its place among the unordered ones, and moving it back
   * restores its place.
   *
   * As OpenUSD, it repairs only the paths of specs a composed prim uses:
   * those in a variant no prim selects keep naming the old path, and
   * {@link EditReceipt.unrepaired} lists them, so a variant switch that
   * would compose a dangling arc or target can be caught at the move.
   *
   * `target` must be a layer of the stage's layer stack (or its
   * `"layer"` {@link EditTarget}): as OpenUSD's `UsdNamespaceEditor`, a
   * move does not go through an arc or into a variant, and such a target
   * fails with `namespace.unmappable`.
   *
   * Throws `path.invalid`, the target errors of {@link Stage.apply}, and
   * `namespace.*` when the move cannot be made, nothing changed:
   * `namespace.collision` (the destination is occupied),
   * `namespace.missing_parent`, `namespace.not_found`,
   * `namespace.instance_proxy` (inside an instance),
   * `namespace.unmappable`, ... A move that would change a layer that
   * cannot be saved ({@link Layer.readOnly}), such as a package member
   * whose arc back into the stage it would repair, throws
   * `layer.read_only` naming that layer, nothing changed, where OpenUSD
   * edits the member in memory and its save fails.
   */
  move(path: string, to: string, target?: Layer | EditTarget): EditReceipt {
    if (typeof path !== "string" || typeof to !== "string") {
      throw new LayerstackError("argument.invalid", "move", "expected (path: string, to: string)");
    }
    const layer = this.#namespaceLayer("move", path, target);
    const native = this.#call("move", (stage) => stage.moveObject(layer, path, to));
    const receipt = this.#receipt(native);
    this.#notify();
    return receipt;
  }

  /**
   * Deletes the prim or property at `path` from the composed stage, as
   * OpenUSD's `UsdNamespaceEditor` deletes it: every opinion of the layer
   * stack `target` is in (the {@link Stage.editLayer} by default), and the
   * paths and arcs that name it where a composed prim depends on them;
   * {@link EditReceipt.unrepaired} lists those it leaves naming it.
   * A `removePrim` edit, by contrast, removes one spec from one layer.
   * Atomic; the receipt undoes it.
   *
   * Throws as {@link Stage.move}; `target` must be a layer of the stage's
   * layer stack, as for a move.
   */
  delete(path: string, target?: Layer | EditTarget): EditReceipt {
    if (typeof path !== "string") {
      throw new LayerstackError("argument.invalid", "delete", "expected (path: string)");
    }
    const layer = this.#namespaceLayer("delete", path, target);
    const native = this.#call("delete", (stage) => stage.deleteObject(layer, path));
    const receipt = this.#receipt(native);
    this.#notify();
    return receipt;
  }

  /**
   * Calls `listener` with each composed change, synchronously and in
   * order, after every call that changes the stage: {@link Stage.apply},
   * {@link Stage.undo}, {@link Stage.muteLayer}, {@link Stage.unmuteLayer},
   * {@link Stage.loadSupplied} (and so
   * {@link Stage.resolve}, once per round). A listener that throws does not
   * stop the others; its error is reported (`reportError`, else
   * `console.error`) as `listener.failed`. A listener may edit the stage;
   * those changes are heard after the current ones. Returns the function
   * that removes the listener.
   */
  onChange(listener: ChangeListener): () => void {
    if (typeof listener !== "function") {
      throw new LayerstackError("argument.invalid", "onChange", "expected a function");
    }
    this.#call("onChange", () => undefined);
    this.#listeners.push(listener);
    return () => {
      const index = this.#listeners.indexOf(listener);
      if (index >= 0) this.#listeners.splice(index, 1);
    };
  }

  /**
   * Saves the dirty layers the stage uses (OpenUSD's `UsdStage::Save`), or
   * only `layer`: each in its own format, to the identifier it was read
   * from. The module writes nothing anywhere: persist `written` yourself.
   * The saved bytes also become what the stage reads those identifiers
   * from, and the layers are clean afterwards.
   *
   * A save of the stage leaves the session layer and its sublayers alone,
   * as OpenUSD's does; `save(layer)` saves one. An anonymous session layer
   * has nowhere to go, so it is listed in `anonymous`; export it with
   * {@link Stage.exportLayer}. A session layer opened from bytes
   * (`sessionLayer`) is written to its identifier. A package member
   * fails with `io.read_only` and stays dirty. A layer edited through an
   * arc is saved like any other while the stage uses it; a dirty layer the
   * stage mutes or no longer composes is left dirty and listed in
   * `skipped`.
   *
   * Throws `layer.affinity` or `layer.unknown` for a `layer` not of this stage.
   */
  save(layer?: Layer): SaveResult {
    if (layer !== undefined) this.#own("save", layer);
    const [written, failures, anonymous, skipped] = this.#call("save", (native) => native.save(layer?.id ?? null)) as [
      Row[],
      Row[],
      bigint[],
      Row[],
    ];
    let bytes = 0;
    const saved = written.map(([id, identifier, data]) => {
      bytes += (data as Uint8Array).byteLength;
      return { layer: this.#layer(id as bigint), identifier: identifier as string, bytes: data as Uint8Array };
    });
    this.#ls.count("out", bytes);
    return {
      written: saved,
      failures: failures.map(([id, code, message]) => ({
        layer: this.#layer(id as bigint),
        code: code as string,
        message: message as string,
      })),
      anonymous: anonymous.map((id) => this.#layer(id)),
      skipped: skipped.map(([id, reason]) => ({ layer: this.#layer(id as bigint), reason: reason as SkippedLayer["reason"] })),
      bytes,
    };
  }

  /**
   * The bytes of `layer` as `format`: a copy, as OpenUSD's `SdfLayer::Export`
   * writes one. The layer keeps its identity and dirty state. Any layer
   * exports, the session layer and package members included.
   *
   * Throws `argument.invalid` for another format, `io.unsupported` for
   * content the format cannot hold, and `io.rejected` for a layer that
   * cannot be written as it stands (an attribute with no type, a list op
   * mixing an explicit list with edits, ...).
   */
  exportLayer(layer: Layer, format: LayerFormat): Uint8Array {
    this.#own("exportLayer", layer);
    const bytes = this.#call("exportLayer", (native) => native.exportLayer(layer.id, format));
    this.#ls.count("out", bytes.byteLength);
    return bytes;
  }

  /**
   * The sorted member paths in the USDZ package containing `layer`. Includes
   * textures and unopened layers. Nested archives appear as individual members.
   * Returns `null` when the layer is outside a resident package.
   */
  packageMembers(layer: Layer = this.root): string[] | null {
    this.#own("packageMembers", layer);
    return this.#call("packageMembers", (native) => native.packageMembers(layer.id)) as string[] | null;
  }

  /**
   * The bytes of the package member `identifier` names, as an asset path
   * authored inside a USDZ package is anchored (`set/model.usdz[textures/wood.png]`,
   * `@forest-rs/layerstack_stagehand`'s texture identifiers among them),
   * read from a package the stage holds: a texture packaged with the layers
   * that use it, which the host cannot read itself since it supplied the
   * package as one source. `null` when `identifier` names no package member
   * (read it from the host's storage), the stage holds no such package, or
   * the package has no such member (AOUSD Core §9.4, §16).
   *
   * Throws `io.rejected` for a malformed package path or a member that
   * cannot be read from its archive.
   */
  packageMember(identifier: string): Uint8Array | null {
    const bytes = this.#call("packageMember", (native) => native.packageMember(identifier)) ?? null;
    if (bytes !== null) this.#ls.count("out", bytes.byteLength);
    return bytes;
  }

  /**
   * The composed stage as one layer with no composition arcs, in `format`
   * (`usda` by default), as OpenUSD's `UsdStage::Flatten` writes it:
   * instances keep sharing prototypes, and each asset path is anchored to
   * the layer that authors it: `./albedo.png` in `set/rock.usda` is written
   * `./set/albedo.png`, the identifier it names marked relative to the
   * flattened layer (`set/albedo.png` would be a search path, which names
   * another asset), and a search path such as `textures/moss.png` is
   * anchored only when its asset was supplied beside that layer; absolute
   * paths and URLs are kept. Identifiers name assets from the host's root,
   * so the flattened layer resolves them as the stage did when it sits
   * there (as `flat.usda`, not `out/flat.usda`). Opening the bytes on
   * their own composes the same stage.
   * Content a layer cannot hold, such as a path relative to the anonymous
   * session layer, is written as authored and listed in `lost`, never
   * silently.
   */
  exportFlattened(format: LayerFormat = "usda"): FlattenResult {
    const [bytes, lossless, lost] = this.#call("exportFlattened", (native) => native.exportFlattened(format)) as [
      Uint8Array,
      boolean,
      Row[],
    ];
    this.#ls.count("out", bytes.byteLength);
    return {
      bytes,
      lossless,
      lost: lost.map(([path, message]) => ({ path: path as string, message: message as string })),
    };
  }

  /**
   * The root layer and everything it depends on as a USDZ package, as
   * OpenUSD's `UsdUtilsCreateNewUsdzPackage` makes it: layers with their
   * unsaved edits, and the other assets the host supplied. When a
   * dependency is not available (supply it, or confirm it absent) `bytes`
   * is `null` and `unresolved` lists why.
   *
   * The session layer is not part of the root's dependencies, so it is not
   * packaged (`omitted`): export it with {@link Stage.exportLayer}, or the
   * composed stage with {@link Stage.exportFlattened}.
   *
   * Throws `io.limit_exceeded` when the package exceeds a budget of its
   * preparation.
   */
  exportPackage(): PackageResult {
    const [bytes, layers, assets, unresolved, omitted] = this.#call("exportPackage", (native) =>
      native.exportPackage(),
    ) as [Uint8Array | null, number, number, Row[], bigint[]];
    this.#ls.count("out", bytes?.byteLength ?? 0);
    return {
      bytes,
      layers,
      assets,
      unresolved: unresolved.map(([layer, assetPath, kind, reason, identifier]) => ({
        layer: layer === null ? null : this.#layer(layer as bigint),
        identifier: (identifier ?? null) as string | null,
        assetPath: assetPath as string,
        kind: kind as UnpackagedKind,
        reason: reason as string,
      })),
      omitted: omitted.map((id) => this.#layer(id)),
    };
  }

  /** @internal Whether the receipt's underlying Wasm instance has trapped. */
  trapped(): boolean {
    return this.#ls.trapped();
  }

  /** Disposes the native stage. Idempotent. */
  free(): void {
    const native = this.#native;
    this.#native = null;
    if (!this.#ls.trapped()) {
      native?.free();
    }
  }

  /** Disposes the native stage, for `using`. */
  [Symbol.dispose](): void {
    this.free();
  }

  /**
   * Borrows this stage for a synchronous extension linked into the same native
   * module, such as a Rust export taking `&layerstack_wasm::Stage`. `operation`
   * names that extension in disposed-stage and native-error diagnostics: a
   * `layerstack_wasm::Error` it returns is thrown as a {@link LayerstackError}
   * with that operation and the error's own code ({@link HostErrorCode}). A
   * `LayerId` it returns is {@link Stage.layer}'s `id`.
   *
   * The callback must not retain, free or consume the borrowed native stage.
   * Return an extension result, never a promise or thenable. A returned
   * thenable is rejected with `argument.invalid`; this cannot cancel an async
   * continuation that the callback already started.
   *
   * Native changes use the ordinary synchronous {@link onChange} ordering;
   * extensions called by a listener queue their changes after the current
   * batch. Change dispatch can call the module again before returning: return
   * owned data or a handle, not a borrowed view into Wasm memory.
   *
   * Changes are drained even after a callback failure. The callback is not a
   * transaction: edits it committed before failing remain committed. A
   * callback failure remains the primary error if draining changes also fails.
   * Native traps poison the module as they do for ordinary stage calls.
   *
   * Native edits are heard once the live stage recomposes them: at once for
   * a transaction (`StageDocument::apply`) or a load, and for a queued control
   * (layer muting) or a direct store edit only after `StageDocument::synchronize`,
   * which the extension calls before returning; muting is heard with the
   * layers it muted and unmuted ({@link Changes.mutedLayers}). Edited
   * layers become dirty ({@link Stage.isDirty}, {@link Stage.save}). Native
   * edits make no {@link EditReceipt}: undo covers only what {@link Stage.apply},
   * {@link Stage.move} and {@link Stage.delete} did. A receipt whose inverse
   * covers a spec a native edit changed since (a value both set, or a prim
   * the receipt defined that native code then gave a child) fails with
   * `edit.stale` and changes nothing; it undoes once native code puts the
   * spec back as the receipt left it (removes that child, restores that
   * value). Content derived natively therefore belongs in a layer the user's
   * edits do not target, such as the session layer while they target the
   * root (`layerstack_wasm::Stage::document_mut`).
   */
  withNative<T>(operation: string, f: (native: NativeStage) => T): T {
    if (typeof operation !== "string" || operation.length === 0 || typeof f !== "function") {
      throw new LayerstackError("argument.invalid", "withNative", "expected an operation name and a synchronous callback");
    }
    let result: T;
    try {
      result = this.#call(operation, (native) => {
        const value = f(native);
        if (
          value !== null &&
          (typeof value === "object" || typeof value === "function") &&
          "then" in value &&
          typeof value.then === "function"
        ) {
          throw new LayerstackError("argument.invalid", operation, "native extensions must return synchronously, not a promise or thenable");
        }
        return value;
      });
    } catch (error) {
      try {
        this.#notify();
      } catch {
        // A callback failure is primary. In particular, a trap can prevent
        // draining, and its original operation/cause must remain intact.
      }
      throw error;
    }
    this.#notify();
    return result;
  }

  /** @internal */
  native<T>(operation: string, f: (native: NativeStage) => T): T {
    return this.#call(operation, f);
  }

  /** @internal The one {@link EditTarget} of a target record. */
  mintTarget(record: NativeTarget): EditTarget {
    const key = record.join("\u0000");
    const known = this.#targets.get(key)?.deref();
    if (known !== undefined) return known;
    const target = new EditTarget(this, this.#layer(record[1]), [...record]);
    this.#targets.set(key, new WeakRef(target));
    this.#forget.register(target, key);
    return target;
  }

  #mute(operation: string, mute: readonly unknown[], unmute: readonly unknown[]): boolean {
    const split = (layers: readonly unknown[]): [BigUint64Array, string[]] => {
      const ids: bigint[] = [];
      const identifiers: string[] = [];
      for (const layer of layers) {
        if (typeof layer === "string") {
          identifiers.push(layer);
        } else if (layer instanceof Layer) {
          this.#own(operation, layer);
          ids.push(layer.id);
        } else {
          throw new LayerstackError("argument.invalid", operation, "expected a Layer or an identifier string");
        }
      }
      return [BigUint64Array.from(ids), identifiers];
    };
    const [muteIds, muteIdentifiers] = split(mute);
    const [unmuteIds, unmuteIdentifiers] = split(unmute);
    try {
      return this.#call(operation, (native) =>
        native.muteAndUnmuteLayers(muteIds, muteIdentifiers, unmuteIds, unmuteIdentifiers),
      );
    } finally {
      this.#notify();
    }
  }

  /** The muted layers as the module lists them: `[id, identifier, held]`. */
  #mutedRows(operation: string): MutingRow[] {
    return this.#call(operation, (native) => native.mutedLayers()) as MutingRow[];
  }

  /** The changes a muting row names: its layer, if the stage holds it, and its identifier. */
  #muting(rows: readonly MutingRow[]): [Layer[], string[]] {
    return [
      rows.filter(([, , held]) => held).map(([id]) => this.#layer(id)),
      rows.flatMap(([, identifier]) => (identifier === null ? [] : [identifier])).sort(),
    ];
  }

  /** The target edits go through, as the native module takes it: `target`, else the edit layer. */
  #target(operation: string, target: Layer | EditTarget | undefined): NativeTarget | bigint {
    if (target instanceof EditTarget) {
      if (owners.get(target) !== this) {
        throw new LayerstackError("target.affinity", operation, "the edit target belongs to another stage");
      }
      return target.nativeTarget;
    }
    const layer = target ?? this.editLayer;
    if (layer === null) {
      throw new LayerstackError(
        "layer.read_only",
        operation,
        'the stage has no edit layer: its root cannot be saved; open it with editLayer: "session"',
      );
    }
    this.#own(operation, layer);
    return layer.id;
  }

  /** The layer a namespace edit goes to: a layer target, refusing one through an arc or a variant. */
  #namespaceLayer(operation: string, path: string, target: Layer | EditTarget | undefined): bigint {
    const through = this.#target(operation, target);
    if (typeof through === "bigint") return through;
    const [kind, layer] = through;
    if (kind !== "layer") {
      throw new LayerstackError(
        "namespace.unmappable",
        operation,
        "a move or delete edits the opinions of the stage's layer stack, so its target must be a layer of the stack, not an arc or a variant: pass a layer, or stage.editTargetForLayer(layer)",
        { path },
      );
    }
    this.#call(operation, (native) => native.mapEditTarget(...through, path));
    return layer;
  }

  #receipt(native: NativeReceipt): EditReceipt {
    const [target, changes, loaded, failures, unavailable, layers, unrepaired] = native.record() as [
      NativeTarget,
      Row,
      bigint[],
      Row[],
      Row[],
      bigint[],
      [bigint, string, UnrepairedField, string, string | null][],
    ];
    const receipt = new EditReceipt(
      this,
      this.mintTarget(target),
      layers.map((id) => this.#layer(id)),
      decodeChanges(changes),
      loaded.map((id) => this.#layer(id)),
      failures.map(([asset, anchor, code, message, identifier]) => this.#failure(asset, anchor, code, message, identifier)),
      unavailable.map((row) => this.#unavailable(row)),
      unrepaired.map(([layer, spec, field, path, metadata]) =>
        Object.freeze({ layer: this.#layer(layer), spec, field, metadata, path }),
      ),
    );
    receiptNatives.set(receipt, native);
    return receipt;
  }

  /** Drains the native change cursor and calls the listeners, in order. */
  #notify(): void {
    if (this.#dispatching || this.#native === null) return;
    this.#dispatching = true;
    try {
      for (;;) {
        const [record, muted, unmuted] = this.#call("onChange", (native) =>
          native.takeChanges(this.#listeners.length > 0),
        ) as [Row[] | null, MutingRow[], MutingRow[]];
        const batches = record === null ? [decodeChanges([[], [], ["/"], [], [], [], []])] : record.map(decodeChanges);
        if (muted.length > 0 || unmuted.length > 0) {
          const last = batches.pop() ?? decodeChanges([[], [], [], [], [], [], []]);
          const [mutedLayers, mutedIdentifiers] = this.#muting(muted);
          const [unmutedLayers, unmutedIdentifiers] = this.#muting(unmuted);
          batches.push({ ...last, mutedLayers, unmutedLayers, mutedIdentifiers, unmutedIdentifiers });
        }
        if (batches.length === 0 || this.#listeners.length === 0) return;
        for (const changes of batches) {
          for (const listener of [...this.#listeners]) {
            try {
              listener(changes);
            } catch (error) {
              report(new LayerstackError("listener.failed", "onChange", `a change listener threw: ${String(error)}`, { cause: error }));
            }
          }
        }
        if (this.#native === null) return;
      }
    } finally {
      this.#dispatching = false;
    }
  }

  #call<T>(operation: string, f: (native: NativeStage) => T): T {
    const native = this.#native;
    if (native === null) {
      throw new LayerstackError("stage.disposed", operation, "the stage was disposed");
    }
    return this.#ls.call(operation, () => f(native));
  }

  #own(operation: string, layer: Layer): void {
    if (!(layer instanceof Layer) || owners.get(layer) !== this) {
      throw new LayerstackError("layer.affinity", operation, "the layer belongs to another stage");
    }
  }

  #layer(id: bigint, operation = "layers"): Layer {
    const known = this.#layers.get(id);
    if (known !== undefined) return known;
    this.layers();
    const found = this.#layers.get(id);
    if (found === undefined) {
      throw new LayerstackError("layer.unknown", operation, `the stage has no layer ${id}`);
    }
    return found;
  }

  #remember(id: bigint, identifier: string | null, extension: string, readOnly: boolean): Layer {
    let layer = this.#layers.get(id);
    if (layer === undefined) {
      layer = new Layer(this, id, identifier, extension, readOnly);
      this.#layers.set(id, layer);
    }
    return layer;
  }

  #unavailable([identifier, assetPath, anchor, usedBy, prims]: Row): UnavailableAsset {
    return {
      identifier: identifier as string,
      assetPath: assetPath as string,
      anchor: this.#layer(anchor as bigint),
      usedBy: usedBy as AssetUse,
      prims: prims as string[],
    };
  }

  #failure(assetPath: unknown, anchor: unknown, code: unknown, message: unknown, identifier?: unknown): AssetFailure {
    return {
      assetPath: assetPath as string,
      identifier: (identifier ?? null) as string | null,
      anchor: anchor === null ? null : this.#layer(anchor as bigint),
      code: code as string,
      message: message as string,
    };
  }
}

/**
 * A composed prim, as read when it was returned: its fields do not
 * follow later changes, so read it again after one. Its methods query the
 * stage now.
 */
export class Prim {
  /** The stage it was read from. */
  readonly stage: Stage;
  /** Its path. */
  readonly path: string;
  /** Its name, the last element of its path (`""` for the pseudo-root). */
  readonly name: string;
  /** Its type name (`Sphere`), `null` when typeless. */
  readonly typeName: string | null;
  /**
   * The concrete typed schema it is typed by, as OpenUSD's
   * `UsdPrimTypeInfo::GetSchemaTypeName` answers: its type name when that
   * names one, else the schema the stage's `fallbackPrimTypes` puts in
   * its place (a `FutureMesh` read as a `Mesh`); `null` when it is
   * typeless, its type naming an abstract or unknown schema no fallback
   * maps included. {@link Prim.isA} answers for this type.
   */
  readonly schemaTypeName: string | null;
  /** Its composed specifier. */
  readonly specifier: "def" | "over" | "class";
  /** Whether it is active. */
  readonly active: boolean;
  /** Whether it and its ancestors are defined (`def` or `class`). */
  readonly defined: boolean;
  /** Whether it or an ancestor is a `class`. */
  readonly abstract: boolean;
  /** Whether it is an instance. */
  readonly instance: boolean;
  /** Whether it is a proxy for a prim inside an instance's prototype. */
  readonly instanceProxy: boolean;
  /**
   * Whether it is active and the stage includes every payload on it and
   * its ancestors, as OpenUSD's `UsdPrim::IsLoaded` answers
   * ({@link Stage.load}).
   */
  readonly loaded: boolean;
  /**
   * Whether its own composition has payloads, loaded or not, as OpenUSD's
   * `UsdPrim::HasAuthoredPayloads` answers: a prim a viewer offers to load
   * or unload ({@link Stage.findLoadable}).
   */
  readonly hasAuthoredPayloads: boolean;

  /** @internal */
  constructor(stage: Stage, path: string, row: Row) {
    const [typeName, specifier, active, defined, abstract, instance, instanceProxy, loaded, hasAuthoredPayloads, schemaTypeName] = row;
    this.stage = stage;
    this.path = path;
    this.name = path === "/" ? "" : path.slice(path.lastIndexOf("/") + 1);
    this.typeName = typeName as string | null;
    this.schemaTypeName = schemaTypeName as string | null;
    this.specifier = specifier as Prim["specifier"];
    this.active = active as boolean;
    this.defined = defined as boolean;
    this.abstract = abstract as boolean;
    this.instance = instance as boolean;
    this.instanceProxy = instanceProxy as boolean;
    this.loaded = loaded as boolean;
    this.hasAuthoredPayloads = hasAuthoredPayloads as boolean;
    Object.freeze(this);
  }

  /** The parent, including the pseudo-root for a top-level prim. */
  parent(): Prim | null {
    return this.path === "/" ? null : this.stage.prim(this.path.slice(0, this.path.lastIndexOf("/")) || "/");
  }

  /**
   * Direct children as typed prim handles in composed order. By default
   * returns active, loaded, defined and non-abstract children. Set
   * `includeAll` for inactive, undefined and abstract children as well.
   * Set `instanceProxies` to enter native instances.
   */
  childPrims(options: { readonly includeAll?: boolean; readonly instanceProxies?: boolean } = {}): Prim[] {
    const rows = this.stage.native("childPrims", (native) =>
      native.childPrims?.(this.path, options.includeAll ?? false, options.instanceProxies ?? false),
    ) as [string, Row][] | undefined;
    if (!rows) {
      if (options.instanceProxies) missingOperation("childPrims");
      return this.children().map(path => this.stage.prim(path)!).filter(child =>
        options.includeAll || (child.active && child.loaded && child.defined && !child.abstract));
    }
    return rows.map(([path, row]) => new Prim(this.stage, path, row));
  }

  /** The paths of its children ({@link Stage.children}). */
  children(): string[] {
    return this.stage.children(this.path);
  }

  /**
   * Whether it is of the typed schema `schema` (`Mesh`, `Gprim`) or of
   * one derived from it, OpenUSD's or registered at open
   * ({@link OpenOptions.schemas}), as `UsdPrim::IsA` answers: a reader
   * that draws meshes asks this rather than comparing {@link typeName}.
   */
  isA(schema: string): boolean {
    return this.stage.native("isA", (native) => native.isA(this.path, schema));
  }

  /**
   * Whether it has the API schema `schema` (`ShapingAPI`) applied, or the
   * instance `instance` of a multiple-apply one (`CollectionAPI`,
   * `lightLink`), its type's built-in schemas included, as `UsdPrim::HasAPI`
   * answers.
   */
  hasAPI(schema: string, instance?: string): boolean {
    return this.stage.native("hasAPI", (native) => native.hasAPI(this.path, schema, instance));
  }

  /**
   * Its applied API schemas by applied name, strongest first
   * (`MaterialBindingAPI`, `CollectionAPI:lightLink`): its type's built-ins
   * and auto-applies, then each one `apiSchemas` authors with its own, each
   * once, as `UsdPrim::GetAppliedSchemas` lists them. {@link hasAPI} asks
   * of one.
   */
  appliedSchemas(): string[] {
    return this.stage.native("appliedSchemas", (native) => native.appliedSchemas(this.path));
  }

  /** The names of its attributes, schema-defined and authored, in property order. */
  attributeNames(): string[] {
    return this.stage.native("attributeNames", (native) => native.attributeNames(this.path));
  }

  /** Its attribute `name` (`size`, `inputs:diffuseColor`), or `null`. */
  attribute(name: string): Attribute | null {
    return this.stage.attribute(`${this.path}.${name}`);
  }

  /** The names of its relationships, schema-defined and authored, in property order. */
  relationshipNames(): string[] {
    return this.stage.native("relationshipNames", (native) => native.relationshipNames(this.path));
  }

  /** Its relationship `name` (`lookAt`, `material:binding`), or `null`. */
  relationship(name: string): Relationship | null {
    return this.stage.relationship(`${this.path}.${name}`);
  }

  /** Its variant sets, their selections and variant names. Select one with {@link Stage.setVariantSelection}. */
  variantSets(): VariantSet[] {
    const rows = this.stage.native("variantSets", (native) => native.variantSets(this.path)) as Row[];
    return rows.map(([name, selection, variants]) => ({
      name: name as string,
      selection: selection as string | null,
      variants: variants as string[],
    }));
  }

  /** Its composed metadata field `key` (`kind`, `documentation`, `apiSchemas`), or `null` when nothing authors it. */
  metadata(key: string): Value | null {
    return readMetadata(this.stage, this.path, key);
  }

  /**
   * The material it is bound to for `purpose` (`preview`, `full`; all
   * purposes without one), with the binding that decides it: its own or
   * an ancestor's, direct or through a collection, as OpenUSD's
   * `UsdShadeMaterialBindingAPI::ComputeBoundMaterial` resolves it;
   * `null` when nothing binds it. A binding to a path where no material is
   * has a `null` {@link MaterialBinding.material}. For many prims, use
   * {@link Stage.boundMaterials}.
   *
   * Throws `prim.not_found` when the prim is gone.
   */
  boundMaterial(options: { readonly purpose?: string } = {}): MaterialBinding | null {
    return this.stage.boundMaterials([this.path], options)[0] ?? null;
  }

  /**
   * Its `materialBind` face subsets at `time` and the material each is
   * bound to, with the faces in no subset bound as the mesh is, and the
   * family's validation: what a renderer draws a mesh with
   * ({@link MaterialSubsets}). Release the subsets' `indices` when done.
   *
   * Throws `subset.geometry` when the prim is not a mesh or tetrahedral
   * mesh, `value.decode` for indices or topology that fail to decode.
   */
  materialSubsets(options: { readonly purpose?: string; readonly time?: number } = {}): MaterialSubsets {
    const record = this.stage.native("materialSubsets", (native) =>
      native.materialSubsets(this.path, options.purpose ?? "", options.time),
    );
    return decodeMaterialSubsets(this.stage.layerstack, record);
  }

  /**
   * Its geometry subsets: its active, defined `GeomSubset` children in
   * namespace order, of `elementType` and in `familyName` when given,
   * with their indices at `time` (OpenUSD's `UsdGeomSubset::GetGeomSubsets`).
   *
   * Throws `argument.invalid` for an unknown element type.
   */
  geomSubsets(
    options: { readonly elementType?: SubsetElementType; readonly familyName?: string; readonly time?: number } = {},
  ): GeomSubset[] {
    const rows = this.stage.native("geomSubsets", (native) =>
      native.geomSubsets(this.path, options.elementType ?? null, options.familyName ?? null, options.time),
    );
    return decodeSubsets(this.stage.layerstack, rows);
  }

  /**
   * Its topology at `time` ({@link MeshTopology}): face counts, face
   * indices and hole indices, orientation, subdivision scheme and point
   * count, and whether they are valid (`UsdGeomMesh::ValidateTopology`);
   * `null` when the prim is not a `Mesh`.
   *
   * Throws `prim.not_found` when the prim is gone.
   */
  meshTopology(options: { readonly time?: number } = {}): MeshTopology | null {
    const record = this.stage.native("meshTopology", (native) => native.meshTopology(this.path, options.time));
    if (record === null) return null;
    const [counts, indices, holes, orientation, scheme, points, problem] = record as Row;
    const [code, reason] = (problem ?? []) as [MeshTopologyProblemCode?, string?];
    return {
      faceVertexCounts: counts as Int32Array,
      faceVertexIndices: indices as Int32Array,
      holeIndices: holes as Int32Array,
      orientation: orientation as string,
      subdivisionScheme: scheme as string,
      pointCount: points as number,
      valid: problem === null,
      problem: code === undefined ? null : { code, reason: reason! },
    };
  }

  /** The type of its subset family `familyName`, `unrestricted` when unauthored (`UsdGeomSubset::GetFamilyType`). */
  subsetFamilyType(familyName: string): string {
    return this.stage.native("subsetFamilyType", (native) => native.subsetFamilyType(this.path, familyName));
  }

  /**
   * Validates its subset family `familyName` of `elementType` subsets
   * against its topology, at `time` or, without one, at the default time
   * and every sample of the members' indices: the problems, none for a
   * valid family (`UsdGeomSubset::ValidateFamily`).
   *
   * Throws `subset.geometry` when the prim is not geometry,
   * `argument.invalid` for an unknown element type.
   */
  validateSubsetFamily(
    familyName: string,
    elementType: SubsetElementType,
    options: { readonly time?: number } = {},
  ): SubsetProblem[] {
    const rows = this.stage.native("validateSubsetFamily", (native) =>
      native.validateSubsetFamily(this.path, elementType, familyName, options.time),
    );
    return decodeProblems(rows);
  }

  /**
   * Its coordinate-system bindings: with `inherited` (the default), every
   * system bound on it or an ancestor, the nearest binding of each, as
   * OpenUSD's `UsdShadeCoordSysAPI::FindBindingsWithInheritance` finds
   * them; else only those it authors itself (`GetLocalBindings`). `mode`
   * chooses the forms read ({@link CoordSysMode}, default `fallback`, as
   * OpenUSD's is); each binding's `form` says which bound it.
   */
  coordSysBindings(
    options: { readonly inherited?: boolean; readonly mode?: CoordSysMode } = {},
  ): CoordSysBinding[] {
    const rows = this.stage.native("coordSysBindings", (native) =>
      native.coordSysBindings(this.path, options.inherited ?? true, options.mode),
    );
    return decodeCoordSys(rows);
  }

  /** Its local transform at `time` ({@link Stage.localTransform}). */
  localTransform(options: { readonly time?: number } = {}): LocalTransform {
    return this.stage.localTransform(this.path, options);
  }

  /** Its local-to-world transform at `time`, 16 numbers row by row ({@link Stage.worldTransforms}). */
  worldTransform(options: { readonly time?: number } = {}): Float64Array {
    return this.stage.worldTransforms([this.path], options);
  }

  /** Its transform ops ({@link Stage.xformable}), or `null` when it is not `Xformable`. */
  xformable(): Xformable | null {
    return this.stage.xformable(this.path);
  }

  /** Its computed visibility at `time`, for `purpose` when given ({@link Stage.visibilities}); `null` when it is not `Imageable`. */
  visibility(options: { readonly time?: number; readonly purpose?: string } = {}): Visibility | null {
    return this.stage.visibilities([this.path], options)[0] ?? null;
  }

  /** Its computed purpose ({@link Stage.purposeInfos}); `null` when it is not `Imageable`. */
  purposeInfo(): PurposeInfo | null {
    return this.stage.purposeInfos([this.path])[0] ?? null;
  }

  /** Its primvars ({@link Stage.primvars}). */
  primvars(options: { readonly inherited?: boolean } = {}): Primvar[] {
    return this.stage.primvars(this.path, options);
  }

  /** Its primvar `name` ({@link Stage.primvar}), or `null`. */
  primvar(name: string, options: { readonly inherited?: boolean } = {}): Primvar | null {
    return this.stage.primvar(this.path, name, options);
  }

  /** Its skinning binding ({@link Stage.skinning}), or `null` when nothing skins it. */
  skinning(): SkinningQuery | null {
    return this.stage.skinning(this.path);
  }

  /** Its shading inputs (`inputs:*`), schema-defined and authored, in property order: a shader's parameters, a material's or node graph's interface. */
  inputs(options: PortOptions = {}): ShaderPort[] {
    return readPorts(this.stage, this.path, "input", options);
  }

  /** Its shading outputs (`outputs:*`), in property order. */
  outputs(options: PortOptions = {}): ShaderPort[] {
    return readPorts(this.stage, this.path, "output", options);
  }

  /**
   * The arcs of its composition, strongest first: its own (`local`)
   * opinions, then each variant, inherit, reference, payload and
   * specialize that reaches it, as OpenUSD's `UsdPrimCompositionQuery`
   * lists them. Author through one with {@link CompositionArc.editTarget},
   * whether or not the prim has an opinion there yet.
   *
   * Throws `prim.not_found` when the prim is gone.
   */
  compositionArcs(): CompositionArc[] {
    const rows = this.stage.native("compositionArcs", (native) => native.compositionArcs(this.path)) as Row[];
    return rows.map((row) => new CompositionArc(this.stage, this.path, row));
  }

  /**
   * The target inside the variant `variant` of its variant set `set`, in
   * `layer` (the {@link Stage.editLayer} by default), a layer of the
   * stage's layer stack: edits of this prim and its descendants are
   * written inside the branch (`/World/Robot{finish=painted}.color`), and
   * of any other path outside it, as OpenUSD's
   * `UsdEditTarget::ForLocalDirectVariant` writes them. The variant does
   * not have to be selected, or to exist yet: edits through the target
   * create it, and {@link EditTarget.composed} says whether it is
   * selected.
   *
   * As `ForLocalDirectVariant`, the target has no layer offset: times are
   * written as given, not mapped through the offset the stack reads
   * `layer` at. In the root layer that changes nothing; in a sublayer
   * authored with `(offset = 10)`, a sample set at stage time 15 is written
   * at its time 15 and read at stage time 25. To edit the selected
   * variant in stage time, use the variant's arc instead
   * (`prim.compositionArcs()`, `arc.editTarget(layer)`, or the
   * `editTarget` of an opinion inside it), which maps times through the
   * sublayer's offset; an unselected variant has no arc.
   *
   * Throws `path.invalid` for names that are not a variant set and a
   * variant, and the layer errors of {@link Stage.editTargetForLayer}.
   */
  variantEditTarget(set: string, variant: string, layer: Layer | null = this.stage.editLayer): EditTarget {
    if (typeof set !== "string" || typeof variant !== "string") {
      throw new LayerstackError("argument.invalid", "variantEditTarget", "expected (set: string, variant: string)");
    }
    if (layer === null) {
      throw new LayerstackError(
        "layer.read_only",
        "variantEditTarget",
        'the stage has no edit layer: its root cannot be saved; open it with editLayer: "session"',
      );
    }
    if (!(layer instanceof Layer) || owners.get(layer) !== this.stage) {
      throw new LayerstackError("layer.affinity", "variantEditTarget", "the layer belongs to another stage");
    }
    const record = this.stage.native("variantEditTarget", (native) =>
      native.variantEditTarget(this.path, set, variant, layer.id),
    ) as NativeTarget;
    return this.stage.mintTarget(record);
  }
}

/**
 * A composed attribute, as read when it was returned; {@link Attribute.get}
 * and {@link Attribute.explain} query the stage now.
 *
 * `time` is a time code, interpolated linearly between samples; without
 * one, queries read the default time.
 */
export class Attribute {
  /** The stage it was read from. */
  readonly stage: Stage;
  /** Its property path (`/World/Rock.size`). */
  readonly path: string;
  /** Its name (`size`). */
  readonly name: string;
  /** Its value type name (`double`, `point3f[]`); `null` when nothing declares one. */
  readonly typeName: string | null;
  /** Whether its value may vary over time. */
  readonly variability: "varying" | "uniform";
  /** Whether no schema defines it. */
  readonly custom: boolean;
  /** Whether any layer authors an opinion for it. */
  readonly authored: boolean;

  /** @internal */
  constructor(stage: Stage, path: string, row: Row) {
    const [typeName, variability, custom, authored] = row;
    this.stage = stage;
    this.path = path;
    this.name = path.slice(path.lastIndexOf(".") + 1);
    this.typeName = typeName as string | null;
    this.variability = variability as Attribute["variability"];
    this.custom = custom as boolean;
    this.authored = authored as boolean;
    Object.freeze(this);
  }

  /** Composed connection paths in list order. */
  connections(): string[] {
    return this.stage.native("attributeConnections", (native) =>
      native.attributeConnections?.(this.path) ?? missingOperation("attributeConnections"));
  }

  /**
   * Its composed value at `time`, or `null` when it resolves none. A
   * numeric array is an {@link ArrayHandle} on the stage's buffer, not a
   * copy; release it when done.
   */
  get(time?: number): Value | null {
    const record = this.stage.native("get", (native) => native.get(this.path, time));
    return decodeValue(this.stage.layerstack, record);
  }

  /** Its value as array data (an {@link ArrayHandle} for numbers), or `null` when it is not an array. */
  array(time?: number): ArrayData | null {
    const value = this.get(time);
    return value?.kind === "array" ? value.array : null;
  }

  /** Why it has its value at `time`, or `null` when it does not exist on the prim. */
  explain(time?: number): Required<Explanation> | null {
    const record = this.stage.native("explain", (native) => native.explain(this.path, time)) as Row | null;
    if (record === null) return null;
    const [value, source, lower, upper, opinions, seededByFallback] = record;
    return {
      value: decodeValue(this.stage.layerstack, value),
      source: source as ValueSource,
      samples: lower === null ? null : { lower: lower as number, upper: upper as number },
      // TODO(next ABI break): Require the seed flag. Earlier ABI 11 records omit it.
      seededByFallback: typeof seededByFallback === "boolean" ? seededByFallback : null,
      opinions: (opinions as Row[]).map(
        ([layer, specPath, arc, role, detail, offset, scale, target]): Opinion => ({
          editTarget: target === null ? null : this.stage.mintTarget(target as NativeTarget),
          layer: this.stage.layer(layer as bigint),
          specPath: specPath as string,
          arc: arc as ArcKind | null,
          role: role as Opinion["role"],
          contribution: role === "contributed" ? (detail as Opinion["contribution"]) : null,
          cause: role === "ignored" ? (detail as Opinion["cause"]) : null,
          layerOffset: { offset: offset as number, scale: scale as number },
        }),
      ),
    };
  }

  /** Its composed time sample times, ascending (`UsdAttribute::GetTimeSamples`). */
  timeSamples(): number[] {
    return Array.from(this.stage.native("timeSamples", (native) => native.timeSamples(this.path)));
  }

  /** How many composed time samples it has (`UsdAttribute::GetNumTimeSamples`). */
  sampleCount(): number {
    return this.stage.native("timeSamples", (native) => native.timeSamples(this.path)).length;
  }

  /** Its composed time sample times within `interval`, ascending (`UsdAttribute::GetTimeSamplesInInterval`). */
  timeSamplesInInterval(interval: TimeInterval): number[] {
    return this.stage.unionedTimeSamples([this.path], interval);
  }

  /** The composed samples bracketing stage time `time`, as {@link Stage.bracketingSamples} reads them. */
  bracketingSamples(time: number): BracketingSamples {
    return this.stage.bracketingSamples([this.path], time)[0] ?? { kind: "noValue" };
  }

  /** Whether its value source might vary with time, the default time included (`UsdAttributeQuery::ValueSourceMightBeTimeVarying`); see {@link Stage.valueSourcesMightBeTimeVarying}. */
  valueSourceMightBeTimeVarying(): boolean {
    return this.stage.valueSourcesMightBeTimeVarying([this.path])[0] === true;
  }

  /** Whether its value might vary with time, as {@link Stage.valuesMightBeTimeVarying} answers. */
  mightBeTimeVarying(): boolean {
    return this.stage.valuesMightBeTimeVarying([this.path])[0] === true;
  }

  /** Its composed metadata field `key` (`hidden`, `documentation`), or `null` when nothing authors it. */
  metadata(key: string): Value | null {
    return readMetadata(this.stage, this.path, key);
  }
}

/** A composed relationship, as read when it was returned; {@link Relationship.targets} queries the stage now. */
export class Relationship {
  /** The stage it was read from. */
  readonly stage: Stage;
  /** Its property path (`/World.lookAt`). */
  readonly path: string;
  /** Its name (`lookAt`). */
  readonly name: string;
  /** Whether an opinion declares it `custom`: one no schema of its prim is expected to define. */
  readonly custom: boolean;

  /** @internal */
  constructor(stage: Stage, path: string, row: Row) {
    this.stage = stage;
    this.path = path;
    this.name = path.slice(path.lastIndexOf(".") + 1);
    this.custom = row[0] as boolean;
    Object.freeze(this);
  }

  /**
   * Its composed targets, in order: prim and property paths, whatever
   * target path errors composition met dropping others
   * (`UsdRelationship::GetTargets`'s list; {@link Relationship.resolveTargets}
   * tells which errors).
   */
  targets(): string[] {
    const row = this.stage.native("relationship", (native) => native.relationship(this.path)) as Row | null;
    return row === null ? [] : [...(row[1] as string[])];
  }

  /**
   * Its terminal targets, each relationship it targets replaced by that
   * relationship's own, depth first (`UsdRelationship::GetForwardedTargets`'s
   * list), whatever errors were met.
   */
  forwardedTargets(): string[] {
    return [...this.resolveForwardedTargets().targets];
  }

  /** Its targets with whether they are authored and the errors met (`UsdRelationship::GetTargets`). */
  resolveTargets(): RelationshipTargets {
    return this.#resolve(false);
  }

  /**
   * Its forwarded targets with whether they are authored and the errors
   * met in every relationship forwarded through
   * (`UsdRelationship::GetForwardedTargets`).
   */
  resolveForwardedTargets(): RelationshipTargets {
    return this.#resolve(true);
  }

  #resolve(forwarded: boolean): RelationshipTargets {
    const row = this.stage.native("relationshipTargets", (native) =>
      native.relationshipTargets(this.path, forwarded),
    ) as Row | null;
    if (row === null) return { targets: [], authored: false, ok: false, errors: [], missingTargets: [] };
    const [targets, authored, rows, missingTargets] = row as [string[], boolean, Row[], string[]];
    const errors = rows.map(
      ([relationship, code, message]): TargetError => ({
        relationship: relationship as string,
        code: code as TargetErrorCode,
        message: message as string,
      }),
    );
    return { targets: [...targets], authored, ok: authored && errors.length === 0, errors, missingTargets };
  }

  /** Its composed metadata field `key`, or `null`. */
  metadata(key: string): Value | null {
    return readMetadata(this.stage, this.path, key);
  }
}

/**
 * What {@link Stage.apply} (or {@link Stage.undo}) did, holding the
 * native inverse that undoes it. The app keeps the receipts it wants to
 * undo; the stage keeps no history.
 *
 * Owns native memory: {@link EditReceipt.release} it (or declare it with
 * `using`) when it will not be undone. Undoing releases it.
 */
export class EditReceipt implements Disposable {
  /** The stage it belongs to. */
  readonly stage: Stage;
  /** The edit target the edits went through; its {@link EditTarget.layer} is the layer they were written to. */
  readonly target: EditTarget;
  /** Every layer the edits wrote: the target's, and, for a move, each layer of the stack whose opinions moved. */
  readonly layers: readonly Layer[];
  /** The composed changes of the edits themselves (loading the assets they ask for is heard separately). */
  readonly changes: Changes;
  /** The layers read for the edits: assets the host had supplied already. */
  readonly loaded: readonly Layer[];
  /** The assets that failed to read for the edits. */
  readonly failures: readonly AssetFailure[];
  /** The assets the edits ask for that the host has not supplied: run {@link Stage.resolve}. */
  readonly unavailable: readonly UnavailableAsset[];
  /**
   * For a {@link Stage.move} or {@link Stage.delete}, the authored paths
   * it leaves naming the old location, in specs no composed prim uses
   * (a variant no prim selects): what a later variant switch would find
   * dangling. Sorted by layer, spec, field and path; empty when every
   * path naming the object was repaired, and for other edits.
   */
  readonly unrepaired: readonly UnrepairedPath[];

  /** @internal Use {@link Stage.apply}. */
  constructor(
    stage: Stage,
    target: EditTarget,
    layers: readonly Layer[],
    changes: Changes,
    loaded: readonly Layer[],
    failures: readonly AssetFailure[],
    unavailable: readonly UnavailableAsset[],
    unrepaired: readonly UnrepairedPath[] = [],
  ) {
    this.stage = stage;
    this.target = target;
    this.layers = layers;
    this.changes = changes;
    this.loaded = loaded;
    this.failures = failures;
    this.unavailable = unavailable;
    this.unrepaired = unrepaired;
  }

  /** Whether it was undone or released: it can no longer undo. */
  get released(): boolean {
    return !receiptNatives.has(this);
  }

  /** Undoes the edits ({@link Stage.undo}) and returns the receipt that redoes them. */
  undo(): EditReceipt {
    return this.stage.undo(this);
  }

  /** Releases the native inverse; it can no longer undo. Idempotent. */
  release(): void {
    const native = receiptNatives.get(this);
    receiptNatives.delete(this);
    if (!this.stage.trapped()) {
      native?.free();
    }
  }

  /** Releases it, for `using`. */
  [Symbol.dispose](): void {
    this.release();
  }
}

/**
 * @internal Moves `receipt`'s native inverse into a new receipt with the
 * same report, which the caller owns: `receipt` reads as released, and
 * releasing it no longer frees the inverse. For {@link UndoHistory}, which
 * takes the receipts it records.
 */
export function takeReceipt(receipt: EditReceipt, operation: string): EditReceipt {
  if (!(receipt instanceof EditReceipt)) {
    throw new LayerstackError("argument.invalid", operation, "expected an EditReceipt");
  }
  const native = receiptNatives.get(receipt);
  if (native === undefined) {
    throw new LayerstackError("receipt.released", operation, "the receipt was undone or released");
  }
  const taken = new EditReceipt(
    receipt.stage,
    receipt.target,
    receipt.layers,
    receipt.changes,
    receipt.loaded,
    receipt.failures,
    receipt.unavailable,
    receipt.unrepaired,
  );
  receiptNatives.delete(receipt);
  receiptNatives.set(taken, native);
  return taken;
}

function readMetadata(stage: Stage, path: string, key: string): Value | null {
  const record = stage.native("metadata", (native) => native.metadata(path, key));
  return decodeValue(stage.layerstack, record);
}

function decodeChanges(row: unknown): Changes {
  const [created, removed, resynced, resyncedProperties, changedInfoOnly, primFields, changedProperties] = row as [
    string[],
    string[],
    string[],
    string[],
    string[],
    [string, string][],
    [string, PropertyFieldChange["field"], string | null][],
  ];
  return {
    created,
    removed,
    resynced,
    resyncedProperties,
    changedInfoOnly,
    primFields: primFields.map(([prim, field]) => ({ prim, field })),
    changedProperties: changedProperties.map(([property, field, metadata]) => ({ property, field, metadata })),
    mutedLayers: [],
    unmutedLayers: [],
    mutedIdentifiers: [],
    unmutedIdentifiers: [],
  };
}

/** A muted or unmuted layer as the module lists it: `[id, identifier, held]`. */
type MutingRow = [bigint, string | null, boolean];

/** Reports an error that must not interrupt the caller, as the host reports uncaught errors. */
/** A limit of `OpenOptions.limits` as the module takes it: `undefined` for its default, `Infinity` for none. */
/** `rules` as the module takes them: `[path, rule, path, rule, ...]`. */
function flatRules(operation: string, rules: LoadRules): string[] {
  if (rules === "all") return [];
  if (rules === "none") return ["/", "none"];
  if (!Array.isArray(rules)) {
    throw new LayerstackError("argument.invalid", operation, 'load rules: expected "all", "none" or [{ path, rule }]');
  }
  return rules.flatMap((entry: LoadRule) => {
    if (typeof entry?.path !== "string" || typeof entry?.rule !== "string") {
      throw new LayerstackError("argument.invalid", operation, "load rules: expected [{ path: string, rule: string }]");
    }
    return [entry.path, entry.rule];
  });
}

function limit(value: number | null | undefined, name: string): number | undefined {
  if (value === undefined) return undefined;
  if (value === null) return Infinity;
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new LayerstackError("argument.invalid", "open", `limits.${name} must be a non-negative integer or null`);
  }
  return value;
}

function report(error: LayerstackError): void {
  const host = globalThis as { reportError?: (error: unknown) => void };
  if (typeof host.reportError === "function") host.reportError(error);
  else console.error(error);
}

/** A list op record: `[explicit, prepended, appended, deleted, added, ordered]`. */
type ListOpRow<T> = [T[] | null, T[], T[], T[], T[], T[]];

/** The list op a record (`layer_spec.rs`) holds, its items decoded by `item`; `null` for none. */
function decodeListOp<R, T>(row: ListOpRow<R> | null, item: (row: R) => T): ListOp<T> | null {
  if (row === null) return null;
  const [explicit, prepended, appended, deleted, added, ordered] = row;
  return {
    explicit: explicit === null ? null : explicit.map(item),
    prepended: prepended.map(item),
    appended: appended.map(item),
    deleted: deleted.map(item),
    added: added.map(item),
    ordered: ordered.map(item),
  };
}

function same<T>(value: T): T {
  return value;
}

/** A reference or payload item of a list op record: `[asset, primPath, offset, scale, customData]`. */
type ReferenceRow = [string | null, string | null, number, number, unknown];

function decodeReference(layerstack: Layerstack, [asset, primPath, offset, scale, data]: ReferenceRow): AuthoredReference {
  const customData = decodeValue(layerstack, data);
  if (customData !== null && customData.kind !== "dictionary") {
    throw new LayerstackError("value.decode", "layerSpec", "a reference's custom data did not decode as a dictionary");
  }
  return { asset, primPath, layerOffset: { offset, scale }, customData };
}

/** The spec a `layerSpec` record describes (`layer_spec.rs`). */
function decodeLayerSpec(layerstack: Layerstack, record: Row): LayerSpec {
  const [type, path, fields] = record as [LayerSpec["type"], string, string[]];
  const rest = record.slice(3);
  switch (type) {
    case "pseudoRoot": {
      const [defaultPrim, documentation, sublayers, primChildren] = rest as [string | null, string | null, [string, number, number][], string[]];
      return {
        type,
        path,
        fields,
        defaultPrim,
        documentation,
        sublayers: sublayers.map(([asset, offset, scale]) => ({ asset, layerOffset: { offset, scale } })),
        primChildren,
      };
    }
    case "prim":
    case "variant": {
      type References = ListOpRow<ReferenceRow> | null;
      const reference = (row: ReferenceRow): AuthoredReference => decodeReference(layerstack, row);
      const [
        specifier,
        typeName,
        kind,
        active,
        instanceable,
        documentation,
        references,
        payloads,
        inherits,
        specializes,
        apiSchemas,
        variantSetNames,
        selections,
        variantSets,
        primChildren,
        properties,
      ] = rest as [
        "def" | "over" | "class" | null,
        string | null,
        string | null,
        boolean | null,
        boolean | null,
        string | null,
        References,
        References,
        ListOpRow<string> | null,
        ListOpRow<string> | null,
        ListOpRow<string> | null,
        ListOpRow<string> | null,
        [string, string][] | null,
        [string, string[]][],
        string[],
        string[],
      ];
      return {
        type,
        path,
        fields,
        specifier,
        typeName,
        kind,
        active,
        instanceable,
        documentation,
        references: decodeListOp(references, reference),
        payloads: decodeListOp(payloads, reference),
        inherits: decodeListOp(inherits, same),
        specializes: decodeListOp(specializes, same),
        apiSchemas: decodeListOp(apiSchemas, same),
        variantSetNames: decodeListOp(variantSetNames, same),
        variantSelections: selections === null ? null : new Map(selections),
        variantSets: variantSets.map(([name, variants]) => ({ name, variants })),
        primChildren,
        properties,
      };
    }
    case "attribute": {
      const [typeName, custom, variability, defaultValue, times, connections] = rest as [
        string | null,
        boolean,
        "varying" | "uniform",
        "value" | "block" | "animationBlock" | null,
        Float64Array | null,
        ListOpRow<string> | null,
      ];
      return {
        type,
        path,
        fields,
        typeName,
        custom,
        variability,
        default: defaultValue,
        timeSamples: times === null ? null : Array.from(times),
        connections: decodeListOp(connections, same),
      };
    }
    case "relationship": {
      const [custom, targets] = rest as [boolean, ListOpRow<string> | null];
      return { type, path, fields, custom, targets: decodeListOp(targets, same) };
    }
  }
}

/** @internal A value record. */
export function decodeValue(layerstack: Layerstack, record: unknown): Value | null {
  if (record === null || record === undefined) return null;
  const [type, tag, ...rest] = record as [string, string, ...unknown[]];
  switch (tag) {
    case "s":
      return { kind: "scalar", type, value: rest[0] as boolean | number | bigint | string };
    case "t":
      return { kind: "tuple", type, value: rest[0] as number[] };
    case "a": {
      const [scalar, components, length, elements] = rest as [Scalar, number, number, string[] | NativeArrayHandle];
      if (Array.isArray(elements)) {
        const array = new ArrayCopy(type, scalar, components, length, elements);
        layerstack.count("out", array.byteLength);
        return { kind: "array", type, array };
      }
      return { kind: "array", type, array: new ArrayHandle(layerstack, elements) };
    }
    case "d":
      return {
        kind: "dictionary",
        type,
        value: new Map((rest[0] as [string, unknown][]).map(([key, value]) => [key, decodeValue(layerstack, value)])),
      };
    case "l":
      return { kind: "list", type, value: (rest[0] as unknown[]).map((item) => decodeValue(layerstack, item)) };
    default:
      return { kind: "opaque", type };
  }
}

function fetchError(operation: string, identifier: string, cause: unknown, action = "fetch"): LayerstackError {
  const detail = cause instanceof Error ? cause.message : String(cause);
  return new LayerstackError("resolve.fetch", operation, `the asset source failed to ${action}: ${detail}`, {
    identifier,
    cause,
  });
}

type SkinArguments = [
  method: string,
  geomBind: Float64Array,
  joints: Float64Array,
  indices: Int32Array | undefined,
  weights: Float32Array | undefined,
  interleaved: Float32Array | undefined,
  elementSize: number,
  constant: boolean,
];

/** The arguments of the native skinning functions, shapes checked. */
function skinArguments(input: SkinInput, operation: string): SkinArguments {
  const fail = (message: string): never => {
    throw new LayerstackError("argument.invalid", operation, message);
  };
  if (typeof input !== "object" || input === null) fail("expected { geomBindTransform, jointTransforms, influences, ... }");
  const method = input.method ?? "classicLinear";
  const numbers = (value: unknown, field: string): Float64Array => {
    if (value instanceof Float64Array) return value;
    if (Array.isArray(value) && value.every((item) => typeof item === "number")) return Float64Array.from(value);
    return fail(`\`${field}\` must be a Float64Array or an array of numbers`);
  };
  const influences = input.influences;
  if (typeof influences !== "object" || influences === null) fail("`influences` must be { indices, weights } or { interleaved }");
  const size = influences.elementSize;
  if (!Number.isInteger(size) || size < 1) fail("`influences.elementSize` must be a positive integer");
  const constant = influences.constant ?? false;
  if ("interleaved" in influences) {
    if (!(influences.interleaved instanceof Float32Array)) fail("`influences.interleaved` must be a Float32Array");
    return [
      method,
      numbers(input.geomBindTransform, "geomBindTransform"),
      numbers(input.jointTransforms, "jointTransforms"),
      undefined,
      undefined,
      influences.interleaved,
      size,
      constant,
    ];
  }
  if (!(influences.indices instanceof Int32Array) || !(influences.weights instanceof Float32Array)) {
    fail("`influences.indices` must be an Int32Array and `influences.weights` a Float32Array");
  }
  return [
    method,
    numbers(input.geomBindTransform, "geomBindTransform"),
    numbers(input.jointTransforms, "jointTransforms"),
    influences.indices,
    influences.weights,
    undefined,
    size,
    constant,
  ];
}

function decodeCamera(row: Row): Camera {
  const [view, projection, exposure] = [row[2], row[3], row[13]] as Float64Array[];
  return Object.freeze({
    projection: row[0] as Camera["projection"],
    cameraToWorld: row[1] as Float64Array,
    view: view!,
    projectionMatrix: projection!,
    window: row[4] as Float64Array,
    clippingRange: row[5] as Float64Array,
    aperture: row[6] as Float64Array,
    apertureOffset: row[7] as Float64Array,
    focalLength: row[8] as number,
    fStop: row[9] as number,
    focusDistance: row[10] as number,
    clippingPlanes: row[11] as Float64Array,
    shutter: row[12] as Float64Array,
    exposure: Object.freeze({
      exposure: exposure![0]!,
      fStop: exposure![1]!,
      iso: exposure![2]!,
      responsivity: exposure![3]!,
      time: exposure![4]!,
    }),
    linearExposureScale: row[14] as number,
  });
}

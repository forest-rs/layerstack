// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Shader node definitions (`layerstack_schemas::sdr`): the caller-owned
// registry, a handle to the module's Rust registry, and the immutable
// snapshots of the nodes it returns.
import { ArrayCopy, ArrayHandle } from "./arrays.js";
import { lowerValue } from "./edits.js";
import type { NativeEditBatch } from "./edits.js";
import { LayerstackError } from "./errors.js";
import type { Shader } from "./schemas.js";
import type { Layerstack, NativeStage, Stage } from "./stage.js";
import { decodeValue } from "./stage.js";
import type { Value, ValueInput } from "./types.js";

type Row = readonly unknown[];

/** Which versions of a node a lookup by name or function sees (`SdrVersionFilter`): only each name's default version, or all. */
export type VersionFilter = "defaultOnly" | "allVersions";

/** What a registry holds one node under: its identifier and shading system. */
export interface NodeKey {
  readonly identifier: string;
  readonly shadingSystem: string;
}

/**
 * Where a node's definition comes from, for diagnostics: not a location
 * to load, and not what a reload replaces (that is its provider,
 * {@link ShaderNodeRegistry.reload}).
 */
export type NodeOrigin =
  | { readonly kind: "unrecorded" }
  /** Read from the definition file or document `uri`, as its reader named it. */
  | { readonly kind: "file"; readonly uri: string }
  /** Bundled with the module: made from the file `relativePath` of `library` at `version` (`libraries/stdlib/stdlib_defs.mtlx` of `MaterialX` `1.39.5`). */
  | { readonly kind: "bundled"; readonly library: string; readonly version: string; readonly relativePath: string };

/**
 * The source asset that implements a node, as its definition names it:
 * the authored path, the layer that authors it, and the identifier the
 * stage's document anchored it to (`null` when not anchored). The
 * identifier says where to look, not that the asset exists.
 */
export interface ImplementationAsset {
  readonly assetPath: string;
  readonly authoringLayer: string | null;
  readonly anchoredIdentifier: string | null;
}

/** An option of a property's value (`SdrOption`): `value` empty for a plain option, else `name` is its label. */
export interface ShaderPropertyOption {
  readonly name: string;
  readonly value: string;
}

/**
 * An input or output of a {@link ShaderNode} (`SdrShaderProperty`), with
 * the values OpenUSD derives from its metadata.
 */
export interface ShaderProperty {
  /** Its name, without `inputs:` or `outputs:`. */
  readonly name: string;
  /** Its Sdr type (`float`, `color`, `string`, `terminal`, …). */
  readonly type: string;
  readonly isOutput: boolean;
  /** Its fixed array size; 0 when not a fixed-size array. */
  readonly arraySize: number;
  readonly isDynamicArray: boolean;
  /** Its tuple size (`tupleSize` metadata), 0 when none. */
  readonly tupleSize: number;
  /** The USD value type an attribute for it declares (`GetTypeAsSdfType`: `color3f`, `float[]`, `token`). */
  readonly sdfTypeName: string;
  /** Whether {@link sdfTypeName} maps its Sdr type, rather than standing in as `token` for a type with no mapping (`SdrSdfTypeIndicator::HasSdfType`). */
  readonly hasSdfType: boolean;
  /**
   * Its default as {@link sdfTypeName} (`GetDefaultValueAsSdfType`);
   * `null` when it has none. OpenUSD keeps a default it cannot conform
   * (a `bool[]` input's `int2`): check its `type` before authoring it.
   * An array is a JS-owned copy ({@link ArrayCopy}), like the rest of the
   * snapshot.
   */
  readonly sdfDefault: Value | null;
  /** Its default in its Sdr type, as its definition gives it (`GetDefaultValue`), a token as a `string`, an array a copy as {@link sdfDefault}'s; `null` when it has none. */
  readonly sdrDefault: Value | null;
  /** Its label, help and page; empty when unset. */
  readonly label: string;
  readonly help: string;
  readonly page: string;
  /** Its widget; `default` when unset. */
  readonly widget: string;
  readonly isConnectable: boolean;
  /** The types it accepts connections from, when it limits them. */
  readonly validConnectionTypes: readonly string[];
  /** Whether it names an asset (a texture file). */
  readonly isAssetIdentifier: boolean;
  /** Whether it is its node's default input, the one a pass-through reads. */
  readonly isDefaultInput: boolean;
  /** The name its implementation knows it by (`__SDR__implementationName`, else its name). */
  readonly implementationName: string;
  /** All its metadata, as Sdr normalizes it. */
  readonly metadata: ReadonlyMap<string, string>;
  /** Its UI hints (`uimin`, `uisoftmax`, …). */
  readonly hints: ReadonlyMap<string, string>;
  /** The values it may take, for a menu. */
  readonly options: readonly ShaderPropertyOption[];
}

/**
 * The key of a node parsed from a source asset or source code a `Shader`
 * names ({@link ShaderNodeRegistry.registerSource}): everything OpenUSD
 * derives that node's identity from. A {@link SourceAssetRequest} or
 * {@link SourceCodeRequest} is its own key.
 */
export type SourceKey = SourceAssetKey | SourceCodeKey;

/**
 * A source asset's key: the asset, the node it names, the shading system
 * asked for and the shader's `sdrMetadata`. The asset is named by
 * `anchoredIdentifier` when it was anchored, as OpenUSD names it by its
 * resolved path, so two layers in one directory authoring the same
 * relative path share a key; a key from the registry then has no
 * `assetPath` or `authoringLayer`. Not anchored, it is named by
 * `assetPath` and `authoringLayer`.
 */
export interface SourceAssetKey {
  readonly kind: "sourceAsset";
  readonly anchoredIdentifier: string | null;
  readonly assetPath: string | null;
  readonly authoringLayer: string | null;
  readonly subIdentifier: string | null;
  readonly shadingSystem: string;
  readonly sdrMetadata: ReadonlyMap<string, string>;
}

/** Source code's key: the code, the shading system asked for and the shader's `sdrMetadata`. */
export interface SourceCodeKey {
  readonly kind: "sourceCode";
  readonly sourceCode: string;
  readonly shadingSystem: string;
  readonly sdrMetadata: ReadonlyMap<string, string>;
}

/**
 * A source asset a `Shader` names for a shading system, with what a
 * parser needs: the asset as authored, and the identifier the stage's
 * document anchors it to (`null` when it cannot), where to fetch it. It is
 * its own {@link SourceKey}.
 */
export interface SourceAssetRequest extends SourceAssetKey {
  readonly assetPath: string;
}

/** Source code a `Shader` names for a shading system. It is its own {@link SourceKey}. */
export type SourceCodeRequest = SourceCodeKey;

/**
 * What a `Shader` prim's implementation names for a shading system
 * ({@link Shader.implementation}): an identifier to look up, or a source
 * asset or source code to parse.
 */
export type ShaderImplementation =
  | { readonly kind: "identifier"; readonly identifier: string }
  | SourceAssetRequest
  | SourceCodeRequest;

/**
 * A source a `Shader` prim names for one of its source types
 * ({@link Stage.shaderSourceRequests}): what a host parses and registers
 * before it looks the shader up or validates it.
 */
export interface ShaderSourceRequest {
  /** The `Shader` prim's path. */
  readonly shader: string;
  /** The source type it names the source for: the `<type>` of `info:<type>:sourceAsset` or `info:<type>:sourceCode`. */
  readonly sourceType: string;
  /** The source asset (anchored) or source code, which is the key to register its node under. */
  readonly request: SourceAssetRequest | SourceCodeRequest;
}

/**
 * A shader node definition (`SdrShaderNode`): what a `Shader` prim that
 * names it may author, with types, defaults and UI metadata. An immutable
 * snapshot of the registry's node, read when it was returned.
 */
export class ShaderNode {
  /** Its identifier, the `info:id` a shader authors (`UsdPreviewSurface`). */
  readonly identifier: string;
  /** Its version (`2.1`); `null` when it has none. */
  readonly version: string | null;
  /** Whether it is its name's default version, the one a lookup by name picks (`SdrVersion::IsDefault`). */
  readonly isDefaultVersion: boolean;
  /**
   * Its name, which its versions share: the identifier without its version
   * suffix (`HwUvTexture_1` is `HwUvTexture`, `UsdPrimvarReader_float`
   * keeps its suffix); a MaterialX node's is the shortest along `inherit`.
   */
  readonly name: string;
  /** Its function, the identifier's first `_`-separated part (MaterialX: the `node` it defines). */
  readonly function: string;
  /** The shading system its implementation is for (`glslfx`, `mtlx`, `USD`). */
  readonly shadingSystem: string;
  /** Its context (`pattern`, `surface`, `light`, `usda`). */
  readonly context: string;
  /** Where it was defined: the URI its definitions were read from; empty for a bundled node. */
  readonly definitionUri: string;
  /** Where its implementation is: the anchored source asset, or the authored path when not anchored; empty when it has none. */
  readonly implementationUri: string;
  /** Its implementation's source code; empty when it is not source code. */
  readonly sourceCode: string;
  /** Where its definition comes from. */
  readonly origin: NodeOrigin;
  /** The source asset that implements it, as its definition names it; `null` when its parser read none. */
  readonly implementationAsset: ImplementationAsset | null;
  /** Its metadata as Sdr normalizes it (`label`, `help`, `role`, `primvars`, …). */
  readonly metadata: ReadonlyMap<string, string>;
  /** Its label, category and help (`metadata` items); empty when unset. */
  readonly label: string;
  readonly category: string;
  readonly help: string;
  /** Its role (`texture`, `field`, …); its name when unset (`GetRole`). */
  readonly role: string;
  readonly departments: readonly string[];
  /** The distinct pages of its properties, in order. */
  readonly pages: readonly string[];
  /** The pages to show open. */
  readonly openPages: readonly string[];
  /** For each page, the expression under which it shows. */
  readonly pagesShownIf: ReadonlyMap<string, string>;
  /** The groups of nodes it belongs to across categories. */
  readonly collections: readonly string[];
  /** The primvars it reads (its `primvars` metadata, without `$` items). */
  readonly primvars: readonly string[];
  /** The string inputs whose values name primvars it reads (`$input` items). */
  readonly additionalPrimvarProperties: readonly string[];
  /** The name its implementation knows it by (`__SDR__implementationName`, else its name). */
  readonly implementationName: string;
  /** Its inputs, in definition order. */
  readonly inputs: readonly ShaderProperty[];
  /** Its outputs, in definition order. */
  readonly outputs: readonly ShaderProperty[];
  /** The source key it is registered under, when it was found by one ({@link ShaderNodeRegistry.registerSource}); `null` otherwise. */
  readonly sourceKey: SourceKey | null;

  /** @internal Decodes a node record. */
  constructor(layerstack: Layerstack, row: Row) {
    const text = (at: number) => row[at] as string;
    const list = (at: number) => Object.freeze([...(row[at] as string[])]);
    this.identifier = text(0);
    this.version = row[1] as string | null;
    this.isDefaultVersion = row[2] as boolean;
    this.name = text(3);
    this.function = text(4);
    this.shadingSystem = text(5);
    this.context = text(6);
    this.definitionUri = text(7);
    this.implementationUri = text(8);
    this.sourceCode = text(9);
    this.origin = decodeOrigin(row[10] as string[] | null);
    const asset = row[11] as [string, string | null, string | null] | null;
    this.implementationAsset =
      asset === null ? null : Object.freeze({ assetPath: asset[0], authoringLayer: asset[1], anchoredIdentifier: asset[2] });
    this.metadata = pairs(row[12]);
    this.label = this.metadata.get("label") ?? "";
    this.category = this.metadata.get("category") ?? "";
    this.help = this.metadata.get("help") ?? "";
    this.collections = list(13);
    this.pagesShownIf = pairs(row[14]);
    this.role = text(15);
    this.departments = list(16);
    this.pages = list(17);
    this.openPages = list(18);
    this.primvars = list(19);
    this.additionalPrimvarProperties = list(20);
    this.implementationName = text(21);
    const properties = (row[22] as Row[]).map((property) => decodeProperty(layerstack, property));
    this.inputs = Object.freeze(properties.filter((property) => !property.isOutput));
    this.outputs = Object.freeze(properties.filter((property) => property.isOutput));
    this.sourceKey = row[23] === null ? null : decodeSource(row[23] as Row);
    Object.freeze(this);
  }

  /** Its input `name`, or `null`. */
  input(name: string): ShaderProperty | null {
    return this.inputs.find((input) => input.name === name) ?? null;
  }

  /** Its output `name`, or `null`. */
  output(name: string): ShaderProperty | null {
    return this.outputs.find((output) => output.name === name) ?? null;
  }

  /** Its {@link NodeKey}. */
  get key(): NodeKey {
    return { identifier: this.identifier, shadingSystem: this.shadingSystem };
  }
}

/**
 * What {@link ShaderNodeRegistry.nodeForShader} finds for a `Shader` and
 * a shading system, as OpenUSD's `GetShaderNodeForShadingSystem` looks:
 *
 * - `found`: the registry's node for its `info:id` and the system, or the
 *   node registered for its source;
 * - `unknownIdentifier`: its `info:id` names no node of any system;
 * - `unavailableInSystem`: its `info:id` names nodes of
 *   `availableSystems` but not of `requested`
 *   ({@link ShaderNodeRegistry.nodesByIdentifier} has them);
 * - `unregisteredAsset`, `unregisteredCode`: no node is registered for its
 *   source; parse it ({@link ShaderNodeRegistry.registerShaderDefinitionFor},
 *   {@link ShaderNodeRegistry.registerMaterialXNodeFor}) or register one
 *   ({@link ShaderNodeRegistry.registerSource}), and the next lookup finds
 *   it;
 * - `noImplementation`: it names nothing for the system;
 * - `missingPrim`, `notShader`: the prim is gone, or is no longer a
 *   `Shader` (a stale selection).
 */
export type ShaderNodeLookup =
  | { readonly kind: "found"; readonly node: ShaderNode }
  | { readonly kind: "unknownIdentifier"; readonly identifier: string }
  | {
      readonly kind: "unavailableInSystem";
      readonly identifier: string;
      readonly requested: string;
      readonly availableSystems: readonly string[];
    }
  | { readonly kind: "unregisteredAsset"; readonly request: SourceAssetRequest }
  | { readonly kind: "unregisteredCode"; readonly request: SourceCodeRequest }
  | { readonly kind: "noImplementation" }
  | { readonly kind: "missingPrim" }
  | { readonly kind: "notShader" };

/** A node a bulk registration did not register: the registry holds `registered` under its key. */
export interface DuplicateNode {
  readonly key: NodeKey;
  readonly registered: ShaderNode;
  readonly rejected: ShaderNode;
  /** The conflict in words, naming both nodes' origins. */
  readonly message: string;
}

/** What a bulk change did to a registry, key by key: refresh the shaders that name a changed key. */
export interface RegistryUpdate {
  /** Keys that had no registered node and now have one. */
  readonly added: readonly NodeKey[];
  /** Keys whose registered node was replaced by a different one. */
  readonly replaced: readonly NodeKey[];
  /** Keys whose registered node was removed. */
  readonly removed: readonly NodeKey[];
  /** Keys given a node equal to the one registered, which is kept. */
  readonly unchanged: readonly NodeKey[];
  /**
   * The keys of `added`, `replaced` and `removed` an override holds
   * ({@link ShaderNodeRegistry.replace}): lookups still find the
   * override, and find the change once it is removed
   * ({@link ShaderNodeRegistry.removeOverride}).
   */
  readonly overridden: readonly NodeKey[];
  /** Nodes not registered, because their key is held by another provider's node, one registered without a provider, or an earlier one of the same call. */
  readonly conflicts: readonly DuplicateNode[];
  /** Whether a registered node was added, replaced or removed, overridden or not. */
  readonly changed: boolean;
}

/** Why a shader definition defines no node, or a node with a suspect property; `message` says it in words. */
export type ShaderDefinitionIssue =
  /** A root `Shader` is not implemented by `sourceAsset`, or has no usable `info:<system>:sourceAsset`. */
  | { readonly kind: "noNodes"; readonly message: string; readonly primPath: string }
  /** The prim's name does not split into function, name and version. */
  | { readonly kind: "invalidIdentifier"; readonly message: string; readonly primPath: string }
  /** A source asset the document cannot anchor; no node is defined for its shading system. */
  | {
      readonly kind: "unresolvedSourceAsset";
      readonly message: string;
      readonly propertyPath: string;
      readonly assetPath: string;
      readonly error: string;
    }
  /** A port's type has no Sdr type; its property is declared `unknown`. */
  | { readonly kind: "unsupportedType"; readonly message: string; readonly propertyPath: string }
  /** An input tagged `primvarProperty` that is not string-valued. */
  | { readonly kind: "primvarPropertyNotString"; readonly message: string; readonly propertyPath: string }
  /** The definition a request's sub-identifier names is not a root prim (`name` `null`: the request names none). */
  | { readonly kind: "missingDefinition"; readonly message: string; readonly name: string | null };

/** What a MaterialX document's nodes may lack, or why there is none; `message` says it in words. */
export type MaterialXNodeIssue =
  /** `nodeDef` inherits from `inherit`, which the document (with its includes) does not declare: its node lacks the inherited ports. */
  | { readonly kind: "unknownInherit"; readonly message: string; readonly nodeDef: string; readonly inherit: string }
  /** `nodeDef`'s `inherit` chain comes back on itself. */
  | { readonly kind: "cyclicInherit"; readonly message: string; readonly nodeDef: string }
  /** The document declares no `<nodedef>` the request's sub-identifier names (`name` `null`: the request names none). */
  | { readonly kind: "missingDefinition"; readonly message: string; readonly name: string | null }
  /** The document is MaterialX `version`, older than 1.39, read as written: OpenUSD upgrades it first, so its nodes may lack ports the upgrade adds. */
  | { readonly kind: "olderVersion"; readonly message: string; readonly version: string };

/** The shader definitions of a stage ({@link Stage.shaderDefinitions}). */
export interface ShaderDefinitions {
  readonly nodes: readonly ShaderNode[];
  readonly issues: readonly ShaderDefinitionIssue[];
}

/**
 * An `<xi:include>` whose document was not given in `includes`
 * (`layerstack_mtlx::sdr::UnresolvedInclude`).
 */
export interface UnresolvedInclude {
  /** The document that includes it: the `uri` read, or the `href` of the include that brought it in. */
  readonly document: string;
  /** Its `href`, as `document` authors it. */
  readonly href: string;
}

/** The nodes a MaterialX document declares ({@link Layerstack.materialxDocumentShaderNodes}). */
export interface MaterialXDocumentNodes {
  readonly nodes: readonly ShaderNode[];
  /**
   * Each `<xi:include>` not given in `includes`, at any depth, in
   * document order: a definition may inherit ports from one, so fetch it
   * and read again.
   */
  readonly unresolvedIncludes: readonly UnresolvedInclude[];
  readonly issues: readonly MaterialXNodeIssue[];
}

/** How a stage's shader definitions are read ({@link Stage.shaderDefinitions}). */
export interface ShaderDefinitionOptions {
  /** The file the definitions were read from: each node's definition URI and origin. Default: the root layer's identifier. */
  readonly definitionUri?: string;
  /** The format they were read in (`usda`), each node's context. Default: the definition URI's extension. */
  readonly discoveryType?: string;
  /**
   * Whether to anchor each source asset to the layer that authors it, as
   * the stage's document locates its layers (OpenUSD defines a node only
   * for an asset it resolves; one that cannot be anchored defines none,
   * `unresolvedSourceAsset`). Default `true`; `false` keeps assets as
   * authored, for an editable interface in a document with no location.
   */
  readonly anchorAssets?: boolean;
}

/** How a MaterialX document's nodes are read. */
export interface MaterialXReadOptions {
  /**
   * The text of documents it includes, by `href` as the including
   * document authors it, fetched by the host. An include not given is
   * reported in `unresolvedIncludes`.
   */
  readonly includes?: ReadonlyMap<string, string> | Readonly<Record<string, string>>;
  /** The primary UV set's name, which nodes reading `UV0` list among their primvars. Default `st`. */
  readonly primaryUvName?: string;
}

/** Text metadata, as a map or a plain object. */
export type MetadataInput = ReadonlyMap<string, string> | Readonly<Record<string, string>>;

/**
 * A node a caller describes ({@link ShaderNodeRegistry.register}): Rust
 * derives the rest (pages, primvars, USD types, conformed defaults) as
 * `SdrShaderNode`'s constructor does.
 */
export interface ShaderNodeDefinition {
  readonly identifier: string;
  readonly shadingSystem: string;
  /** Default: the identifier. */
  readonly name?: string;
  /** Default: empty. */
  readonly function?: string;
  /** Its version (`2.1`); default none. */
  readonly version?: string;
  /** Whether that version is its name's default. */
  readonly isDefaultVersion?: boolean;
  /** The file that defines it (`GetResolvedDefinitionURI`); default empty. It does not set {@link origin}. */
  readonly definitionUri?: string;
  /** The file that implements it (`GetResolvedImplementationURI`); default empty. */
  readonly implementationUri?: string;
  readonly sourceCode?: string;
  /** Where its definition comes from, for diagnostics; default `unrecorded`. */
  readonly origin?: NodeOrigin;
  readonly implementationAsset?: ImplementationAsset;
  /** Its metadata in legacy text form (`role`, `label`, `primvars`, …). */
  readonly metadata?: MetadataInput;
  readonly collections?: readonly string[];
  readonly pagesShownIf?: MetadataInput;
  /** Its inputs and outputs, in order. */
  readonly properties: readonly ShaderPropertyDefinition[];
}

/** A property of a {@link ShaderNodeDefinition}. */
export interface ShaderPropertyDefinition {
  readonly name: string;
  /** Its Sdr type (`float`, `color`, `string`, …). */
  readonly type: string;
  /** Default `false`: an input. */
  readonly isOutput?: boolean;
  /** Its fixed array size; default 0. */
  readonly arraySize?: number;
  /** Its default in its Sdr type: a value of the USD type the Sdr type maps to (`color3f` for `color`), a `string` for a `string`. */
  readonly default?: ValueInput;
  /** Its metadata in legacy text form (`label`, `page`, `isDynamicArray`, …). */
  readonly metadata?: MetadataInput;
  readonly hints?: MetadataInput;
  readonly options?: readonly ShaderPropertyOption[];
}

/** The native registry the generated glue exports (`layerstack_wasm::ShaderNodeRegistry`). Not for app use. */
export interface NativeShaderNodeRegistry {
  free(): void;
  readonly size: number;
  registerOpenUsd(): unknown;
  registerMaterialXStandardLibrary(attributes: Uint8Array, primaryUvName: string | undefined): unknown;
  define(operation: string, batch: NativeEditBatch, texts: string[], numbers: Float64Array): unknown;
  reloadShaderDefinitions(stage: NativeStage, uri: string | undefined, discoveryType: string | undefined, anchor: boolean): unknown;
  reloadMaterialXDocument(text: string, uri: string, hrefs: string[], includes: string[], primaryUvName: string | undefined): unknown;
  registerShaderDefinitionFor(
    texts: string[],
    numbers: Float64Array,
    stage: NativeStage,
    uri: string | undefined,
    discoveryType: string | undefined,
    anchor: boolean,
  ): unknown;
  registerMaterialXNodeFor(
    texts: string[],
    numbers: Float64Array,
    text: string,
    uri: string,
    hrefs: string[],
    includes: string[],
    primaryUvName: string | undefined,
  ): unknown;
  remove(identifier: string, shadingSystem: string, overrideOnly: boolean): unknown;
  source(remove: boolean, texts: string[], numbers: Float64Array): unknown;
  sources(): unknown;
  find(query: string, text: string | undefined, systems: string[], allVersions: boolean): unknown;
  list(query: string, fn: string | undefined, allVersions: boolean): string[];
  nodeForShader(stage: NativeStage, path: string, shadingSystem: string): unknown;
  canConnect(texts: string[], numbers: Float64Array): boolean;
}

const pairs = (row: unknown): ReadonlyMap<string, string> => {
  const items = row as string[];
  const map = new Map<string, string>();
  for (let at = 0; at < items.length; at += 2) map.set(items[at]!, items[at + 1]!);
  return map;
};

function decodeOrigin(row: readonly string[] | null): NodeOrigin {
  if (row === null) return Object.freeze({ kind: "unrecorded" });
  if (row.length === 1) return Object.freeze({ kind: "file", uri: row[0]! });
  return Object.freeze({ kind: "bundled", library: row[0]!, version: row[1]!, relativePath: row[2]! });
}

/** `record` decoded, an array copied out of the module: a snapshot owns its values. */
function ownedValue(layerstack: Layerstack, record: unknown): Value | null {
  const value = decodeValue(layerstack, record);
  if (value?.kind !== "array" || !(value.array instanceof ArrayHandle)) return value;
  const handle = value.array;
  try {
    const { type, scalar, components, length } = handle;
    return { kind: "array", type: value.type, array: new ArrayCopy(type, scalar, components, length, handle.copy()) };
  } finally {
    handle.release();
  }
}

function decodeProperty(layerstack: Layerstack, row: Row): ShaderProperty {
  const [name, type, isOutput, arraySize, isDynamicArray, tupleSize, sdfTypeName, hasSdfType, sdfDefault, sdrDefault] = row;
  const [label, help, page, widget, isConnectable, validConnectionTypes, isAssetIdentifier, isDefaultInput, implementationName] =
    row.slice(10);
  const options = row[21] as string[];
  const menu: ShaderPropertyOption[] = [];
  for (let at = 0; at < options.length; at += 2) menu.push(Object.freeze({ name: options[at]!, value: options[at + 1]! }));
  return Object.freeze({
    name: name as string,
    type: type as string,
    isOutput: isOutput as boolean,
    arraySize: arraySize as number,
    isDynamicArray: isDynamicArray as boolean,
    tupleSize: tupleSize as number,
    sdfTypeName: sdfTypeName as string,
    hasSdfType: hasSdfType as boolean,
    sdfDefault: ownedValue(layerstack, sdfDefault),
    sdrDefault: ownedValue(layerstack, sdrDefault),
    label: label as string,
    help: help as string,
    page: page as string,
    widget: widget as string,
    isConnectable: isConnectable as boolean,
    validConnectionTypes: Object.freeze([...(validConnectionTypes as string[])]),
    isAssetIdentifier: isAssetIdentifier as boolean,
    isDefaultInput: isDefaultInput as boolean,
    implementationName: implementationName as string,
    metadata: pairs(row[19]),
    hints: pairs(row[20]),
    options: Object.freeze(menu),
  });
}

/** @internal A source key, source request or implementation record. */
export function decodeSource(row: Row): SourceAssetRequest | SourceCodeRequest {
  if (row[0] === "sourceCode") {
    return Object.freeze({ kind: "sourceCode", sourceCode: row[1] as string, shadingSystem: row[2] as string, sdrMetadata: pairs(row[3]) });
  }
  return Object.freeze({
    kind: "sourceAsset",
    anchoredIdentifier: row[6] as string | null,
    assetPath: row[1] as string,
    authoringLayer: row[2] as string | null,
    subIdentifier: row[3] as string | null,
    shadingSystem: row[4] as string,
    sdrMetadata: pairs(row[5]),
  });
}

/** @internal An implementation record ({@link Shader.implementation}), `null` for none or a missing or non-`Shader` prim. */
export function decodeImplementation(row: Row | null): ShaderImplementation | null {
  if (row === null || row[0] === "missingPrim" || row[0] === "notShader") return null;
  if (row[0] === "identifier") return Object.freeze({ kind: "identifier", identifier: row[1] as string });
  return decodeSource(row);
}

function decodeNodes(layerstack: Layerstack, rows: unknown): readonly ShaderNode[] {
  return Object.freeze((rows as Row[]).map((row) => new ShaderNode(layerstack, row)));
}

function decodeKeys(row: unknown): readonly NodeKey[] {
  const items = row as string[];
  const keys: NodeKey[] = [];
  for (let at = 0; at < items.length; at += 2) keys.push(Object.freeze({ identifier: items[at]!, shadingSystem: items[at + 1]! }));
  return Object.freeze(keys);
}

function decodeUpdate(layerstack: Layerstack, record: unknown): RegistryUpdate {
  const [added, replaced, removed, unchanged, overridden, conflicts] = record as [unknown, unknown, unknown, unknown, unknown, [Row, Row, string][]];
  const update = {
    added: decodeKeys(added),
    replaced: decodeKeys(replaced),
    removed: decodeKeys(removed),
    unchanged: decodeKeys(unchanged),
    overridden: decodeKeys(overridden),
    conflicts: Object.freeze(
      conflicts.map(([registered, rejected, message]) => {
        const node = new ShaderNode(layerstack, registered);
        return Object.freeze({ key: node.key, registered: node, rejected: new ShaderNode(layerstack, rejected), message });
      }),
    ),
  };
  return Object.freeze({ ...update, changed: update.added.length + update.replaced.length + update.removed.length > 0 });
}

const FIELDS: Record<string, readonly string[]> = {
  noNodes: ["primPath"],
  invalidIdentifier: ["primPath"],
  unresolvedSourceAsset: ["propertyPath", "assetPath", "error"],
  unsupportedType: ["propertyPath"],
  primvarPropertyNotString: ["propertyPath"],
  missingDefinition: ["name"],
  unknownInherit: ["nodeDef", "inherit"],
  cyclicInherit: ["nodeDef"],
  olderVersion: ["version"],
};

/** @internal Issue records `[kind, message, …fields]`. */
function decodeIssues<T>(rows: unknown): readonly T[] {
  return Object.freeze(
    (rows as Row[]).map(([kind, message, ...fields]) => {
      const issue: Record<string, unknown> = { kind, message };
      (FIELDS[kind as string] ?? []).forEach((field, at) => (issue[field] = fields[at]));
      return Object.freeze(issue) as T;
    }),
  );
}

/** @internal The record `stage.shaderDefinitions` returns. */
export function decodeShaderDefinitions(layerstack: Layerstack, record: unknown): ShaderDefinitions {
  const [nodes, issues] = record as [unknown, unknown];
  return Object.freeze({ nodes: decodeNodes(layerstack, nodes), issues: decodeIssues<ShaderDefinitionIssue>(issues) });
}

/** @internal Unresolved includes `[document, href, …]`. */
function decodeUnresolved(row: unknown): readonly UnresolvedInclude[] {
  const items = row as string[];
  const includes: UnresolvedInclude[] = [];
  for (let at = 0; at < items.length; at += 2) includes.push(Object.freeze({ document: items[at]!, href: items[at + 1]! }));
  return Object.freeze(includes);
}

/** @internal The record of a MaterialX document's nodes. */
export function decodeMaterialXNodes(layerstack: Layerstack, record: unknown): MaterialXDocumentNodes {
  const [nodes, unresolved, issues] = record as [unknown, unknown, unknown];
  return Object.freeze({
    nodes: decodeNodes(layerstack, nodes),
    unresolvedIncludes: decodeUnresolved(unresolved),
    issues: decodeIssues<MaterialXNodeIssue>(issues),
  });
}

/** @internal A MaterialX read's `includes` as `[hrefs, texts]`. */
export function includeLists(operation: string, options: MaterialXReadOptions): [string[], string[]] {
  const includes = options.includes ?? {};
  const entries = includes instanceof Map ? [...includes.entries()] : Object.entries(includes);
  if (!entries.every(([href, text]) => typeof href === "string" && typeof text === "string")) {
    throw new LayerstackError("argument.invalid", operation, "includes maps each href to the included document's text");
  }
  return [entries.map(([href]) => href), entries.map(([, text]) => text as string)];
}

/** A structured argument for the module: texts and numbers, in the order it reads them. */
class Args {
  readonly texts: string[] = [];
  readonly numbers: number[] = [];
  readonly #operation: string;

  constructor(operation: string) {
    this.#operation = operation;
  }

  /** The numbers, as the module takes them. */
  floats(): Float64Array {
    return Float64Array.from(this.numbers);
  }

  fail(message: string): never {
    throw new LayerstackError("argument.invalid", this.#operation, message);
  }

  text(value: unknown, what: string): void {
    if (typeof value !== "string") this.fail(`${what} must be a string`);
    this.texts.push(value);
  }

  number(value: number): void {
    this.numbers.push(value);
  }

  count(value: unknown, what: string): void {
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0) this.fail(`${what} must be a whole number`);
    this.numbers.push(value);
  }

  flag(value: unknown, what: string): void {
    if (typeof value !== "boolean") this.fail(`${what} must be a boolean`);
    this.numbers.push(value ? 1 : 0);
  }

  optional(value: unknown, what: string): void {
    this.numbers.push(value === null || value === undefined ? 0 : 1);
    if (value !== null && value !== undefined) this.text(value, what);
  }

  names(values: unknown, what: string): void {
    if (!Array.isArray(values)) this.fail(`${what} must be an array of strings`);
    this.numbers.push(values.length);
    for (const value of values) this.text(value, what);
  }

  metadata(value: MetadataInput | undefined, what: string): void {
    const entries = value === undefined ? [] : value instanceof Map ? [...value.entries()] : Object.entries(value);
    this.numbers.push(entries.length);
    for (const [key, item] of entries) {
      this.text(key, what);
      this.text(item, `${what} \`${String(key)}\``);
    }
  }

  origin(origin: NodeOrigin | undefined): void {
    switch (origin?.kind ?? "unrecorded") {
      case "unrecorded":
        this.number(0);
        return;
      case "file":
        this.number(1);
        this.text((origin as { uri: unknown }).uri, "origin.uri");
        return;
      case "bundled": {
        const { library, version, relativePath } = origin as { library: unknown; version: unknown; relativePath: unknown };
        this.number(2);
        this.text(library, "origin.library");
        this.text(version, "origin.version");
        this.text(relativePath, "origin.relativePath");
        return;
      }
      default:
        this.fail('origin.kind must be "unrecorded", "file" or "bundled"');
    }
  }

  /** A source-asset request or key: `assetPath, authoringLayer?, anchoredIdentifier?, subIdentifier?, shadingSystem, sdrMetadata`. */
  assetRequest(key: SourceAssetKey): void {
    if (key?.kind !== "sourceAsset") this.fail('expected a source-asset request (kind "sourceAsset")');
    this.text(key.assetPath ?? "", "assetPath");
    this.optional(key.authoringLayer, "authoringLayer");
    this.optional(key.anchoredIdentifier, "anchoredIdentifier");
    this.optional(key.subIdentifier, "subIdentifier");
    this.text(key.shadingSystem, "shadingSystem");
    this.metadata(key.sdrMetadata, "sdrMetadata");
  }

  sourceKey(key: SourceKey): void {
    if (key?.kind === "sourceCode") {
      this.number(1);
      this.text(key.sourceCode, "sourceCode");
      this.text(key.shadingSystem, "shadingSystem");
      this.metadata(key.sdrMetadata, "sdrMetadata");
    } else {
      this.number(0);
      this.assetRequest(key);
    }
  }

  /** A registry node: by its source key, or by its identifier and shading system. */
  node(node: ShaderNode): void {
    if (!(node instanceof ShaderNode)) this.fail("expected a ShaderNode");
    if (node.sourceKey !== null) {
      this.number(1);
      this.sourceKey(node.sourceKey);
    } else {
      this.number(0);
      this.text(node.identifier, "identifier");
      this.text(node.shadingSystem, "shadingSystem");
    }
  }

  definition(batch: NativeEditBatch, layerstack: Layerstack, definition: ShaderNodeDefinition): void {
    if (typeof definition !== "object" || definition === null) this.fail("a node definition is an object");
    const what = `node ${String(definition.identifier)}`;
    this.text(definition.identifier, "identifier");
    this.text(definition.shadingSystem, `${what}: shadingSystem`);
    this.optional(definition.name, `${what}: name`);
    this.text(definition.function ?? "", `${what}: function`);
    this.optional(definition.version, `${what}: version`);
    this.flag(definition.isDefaultVersion ?? false, `${what}: isDefaultVersion`);
    this.text(definition.definitionUri ?? "", `${what}: definitionUri`);
    this.text(definition.implementationUri ?? "", `${what}: implementationUri`);
    this.text(definition.sourceCode ?? "", `${what}: sourceCode`);
    this.origin(definition.origin);
    const asset = definition.implementationAsset;
    this.number(asset === undefined ? 0 : 1);
    if (asset !== undefined) {
      this.text(asset.assetPath, `${what}: implementationAsset.assetPath`);
      this.optional(asset.authoringLayer, `${what}: implementationAsset.authoringLayer`);
      this.optional(asset.anchoredIdentifier, `${what}: implementationAsset.anchoredIdentifier`);
    }
    this.metadata(definition.metadata, `${what}: metadata`);
    this.names(definition.collections ?? [], `${what}: collections`);
    this.metadata(definition.pagesShownIf, `${what}: pagesShownIf`);
    if (!Array.isArray(definition.properties)) this.fail(`${what}: properties must be an array`);
    this.number(definition.properties.length);
    for (const property of definition.properties) {
      const at = `${what}: property ${String(property?.name)}`;
      this.text(property?.name, `${what}: property name`);
      this.text(property.type, `${at}: type`);
      this.flag(property.isOutput ?? false, `${at}: isOutput`);
      this.count(property.arraySize ?? 0, `${at}: arraySize`);
      this.number(
        property.default === undefined ? -1 : lowerValue(batch, property.default, this.#operation, `${at}: default`, layerstack),
      );
      this.metadata(property.metadata, `${at}: metadata`);
      this.metadata(property.hints, `${at}: hints`);
      const options = property.options ?? [];
      this.number(options.length);
      for (const option of options) {
        this.text(option?.name, `${at}: option name`);
        this.text(option.value, `${at}: option value`);
      }
    }
  }
}

/**
 * Shader nodes by identifier, shading system, name, function and source
 * (`SdrRegistry`, owned by the caller rather than the process): a handle
 * to a Rust `ShaderNodeRegistry` in the module, so a Rust check linked
 * into the module reads the same nodes, overrides included. Make one with
 * {@link Layerstack.createShaderNodeRegistry}, and free it when done
 * (`using`, or {@link free}).
 *
 * Nodes enter it in bulk and natively: OpenUSD's built-in nodes
 * ({@link registerOpenUsd}), the MaterialX standard library
 * ({@link registerMaterialXStandardLibrary}), a stage's shader
 * definitions ({@link reloadShaderDefinitions}), a MaterialX document's
 * ({@link reloadMaterialXDocument}), the node a source asset defines for a
 * shader's request ({@link registerShaderDefinitionFor},
 * {@link registerMaterialXNodeFor}), or nodes you describe
 * ({@link register}). Registration is explicit about who owns a key:
 * {@link register} refuses a taken key; a provider (a definition file or
 * document, by its URI) owns what it registers and reloading it makes
 * that exactly what it now defines ({@link reload},
 * {@link reloadShaderDefinitions}, {@link reloadMaterialXDocument}); and
 * {@link replace} overrides a key in a layer lookups consult first, which
 * reloads update underneath ({@link removeOverride}). Bulk calls report
 * conflicts. Lookups return immutable snapshots of only the nodes they
 * find.
 *
 * ```ts
 * using registry = layerstack.createShaderNodeRegistry();
 * registry.registerOpenUsd();
 * const lookup = registry.nodeForShader(stage.shader("/Looks/Stone/Surface")!, "glslfx");
 * if (lookup.kind === "found") lookup.node.input("roughness")?.sdrDefault;
 * ```
 *
 * OpenUSD: `SdrRegistry`, `UsdShadeNodeDefAPI::GetShaderNodeForShadingSystem`.
 */
export class ShaderNodeRegistry implements Disposable {
  /** The module instance it lives in. */
  readonly layerstack: Layerstack;
  #native: NativeShaderNodeRegistry | null;

  /** @internal Use {@link Layerstack.createShaderNodeRegistry}. */
  constructor(layerstack: Layerstack, native: NativeShaderNodeRegistry) {
    this.layerstack = layerstack;
    this.#native = native;
  }

  #call<T>(operation: string, f: (native: NativeShaderNodeRegistry) => T): T {
    return this.layerstack.call(operation, () => {
      if (this.#native === null) throw new LayerstackError("registry.disposed", operation, "the shader node registry was freed");
      return f(this.#native);
    });
  }

  #stage<T>(operation: string, stage: Stage, f: (native: NativeShaderNodeRegistry, stage: NativeStage) => T): T {
    if (stage.layerstack !== this.layerstack) {
      throw new LayerstackError("argument.invalid", operation, "the stage belongs to another module instance");
    }
    return stage.native(operation, (nativeStage) => this.#call(operation, (native) => f(native, nativeStage)));
  }

  /**
   * @internal Runs `f` with its native registry and `stage`'s native
   * stage, so a stage call reads this registry's nodes.
   */
  withStage<T>(operation: string, stage: Stage, f: (native: NativeShaderNodeRegistry, stage: NativeStage) => T): T {
    return this.#stage(operation, stage, f);
  }

  #define(operation: string, write: (args: Args, batch: NativeEditBatch) => void): unknown {
    const args = new Args(operation);
    const batch = this.layerstack.batch();
    try {
      write(args, batch);
      return this.#call(operation, (native) => native.define(operation, batch, args.texts, args.floats()));
    } finally {
      if (!this.layerstack.trapped()) batch.free();
    }
  }

  #node(record: unknown): ShaderNode | null {
    return record === null ? null : new ShaderNode(this.layerstack, record as Row);
  }

  #find(operation: string, query: string, text: string | null, systems: readonly string[], filter: VersionFilter): ShaderNode[] {
    if (!Array.isArray(systems) || !systems.every((system) => typeof system === "string")) {
      throw new LayerstackError("argument.invalid", operation, "a shading-system priority is an array of strings");
    }
    if (filter !== "defaultOnly" && filter !== "allVersions") {
      throw new LayerstackError("argument.invalid", operation, 'the version filter is "defaultOnly" or "allVersions"');
    }
    const rows = this.#call(operation, (native) => native.find(query, text ?? undefined, [...systems], filter === "allVersions"));
    return (rows as Row[]).map((row) => new ShaderNode(this.layerstack, row));
  }

  /** Whether it was freed. */
  get disposed(): boolean {
    return this.#native === null;
  }

  /** The number of nodes registered by key (not those registered by source). */
  get size(): number {
    return this.#call("size", (native) => native.size);
  }

  /**
   * Registers the nodes a stock OpenUSD 26.11 install registers
   * (`ShaderNodeRegistry::openusd`): the `usdShaders` preview surface
   * family (`UsdPreviewSurface`, `UsdUVTexture`, …, for `glslfx`), the
   * deprecated `usdHydra` nodes (`HwUvTexture_1`, …, for `glslfx`) and a
   * node per light type (`SphereLight`, …, for `USD`).
   */
  registerOpenUsd(): RegistryUpdate {
    return decodeUpdate(this.layerstack, this.#call("registerOpenUsd", (native) => native.registerOpenUsd()));
  }

  /**
   * Registers the shader nodes of every MaterialX 1.39.5 standard-library
   * node definition (`ND_image_color3`, `ND_open_pbr_surface_surfaceshader`,
   * …, for `mtlx`), as a build of OpenUSD with MaterialX registers them
   * (`layerstack_mtlx::standard_shader_nodes`): each input's type, default,
   * label, page, hints and options from the library's `uiname`,
   * `uifolder`, `uimin`, `enum` and the like, and the primvars of the
   * library's node graphs. A USD-only host never calls it.
   *
   * Those attributes are not in the module: they ship beside it, in
   * `wasm/materialx_attributes.txt` (about 63 KB, 19 KB gzipped), which
   * the module instance fetches once (reads from disk in Node), or reads
   * from `source` (a URL or the file's bytes) when the file is served
   * from elsewhere. `primaryUvName` (default `st`) is the UV set nodes
   * reading `UV0` list among their primvars.
   *
   * Rejects with `data.load` when the file cannot be fetched or read,
   * `data.invalid` when it is not this module's (another release's, or
   * damaged), after which a later call tries again, and
   * `registry.disposed` when the registry is freed first.
   */
  async registerMaterialXStandardLibrary(
    options: { readonly source?: URL | string | BufferSource; readonly primaryUvName?: string } = {},
  ): Promise<RegistryUpdate> {
    // A freed registry reads nothing; one freed while the file is read
    // fails in `#call`.
    if (this.#native === null) {
      throw new LayerstackError("registry.disposed", "registerMaterialXStandardLibrary", "the shader node registry was freed");
    }
    return this.layerstack.materialxAttributes(options.source, (attributes) =>
      decodeUpdate(
        this.layerstack,
        this.#call("registerMaterialXStandardLibrary", (native) =>
          native.registerMaterialXStandardLibrary(attributes, options.primaryUvName),
        ),
      ),
    );
  }

  /**
   * Registers the node `definition` describes. Throws
   * `shader_node.duplicate` when the registry holds a node with its
   * identifier and shading system, naming where each comes from: use
   * {@link replace} to override it deliberately.
   */
  register(definition: ShaderNodeDefinition): void {
    this.#define("register", (args, batch) => args.definition(batch, this.layerstack, definition));
  }

  /**
   * Overrides the node with `definition`'s identifier and shading system:
   * lookups find the node it describes until {@link removeOverride},
   * whatever is registered underneath or later. A deliberate override,
   * such as a studio's own `UsdPreviewSurface`. Returns the override it
   * replaces, or `null`; the registered node stays.
   */
  replace(definition: ShaderNodeDefinition): ShaderNode | null {
    return this.#node(this.#define("replace", (args, batch) => args.definition(batch, this.layerstack, definition)));
  }

  /** Registers each node `definitions` describe as {@link register} does, reporting the ones whose key is taken as conflicts. */
  registerAll(definitions: readonly ShaderNodeDefinition[]): RegistryUpdate {
    return decodeUpdate(
      this.layerstack,
      this.#define("registerAll", (args, batch) => {
        if (!Array.isArray(definitions)) args.fail("expected an array of node definitions");
        args.number(definitions.length);
        for (const definition of definitions) args.definition(batch, this.layerstack, definition);
      }),
    );
  }

  /**
   * Makes the nodes `definitions` describe the registered nodes of
   * `provider`, the file they were read from (its URI), as when it is read
   * again: each replaces the provider's node with its key, or is added;
   * each node of the provider they no longer have is removed, whatever
   * file each came from. A key registered by another provider, or without
   * one, is a conflict. Overrides stay (`overridden`).
   */
  reload(provider: string, definitions: readonly ShaderNodeDefinition[]): RegistryUpdate {
    return decodeUpdate(
      this.layerstack,
      this.#define("reload", (args, batch) => {
        if (typeof provider !== "string" || provider === "") args.fail("reloading needs a provider: the URI the definitions were read from");
        args.text(provider, "provider");
        if (!Array.isArray(definitions)) args.fail("expected an array of node definitions");
        args.number(definitions.length);
        for (const definition of definitions) args.definition(batch, this.layerstack, definition);
      }),
    );
  }

  /** Removes the node `identifier` of `shadingSystem`, its override and the registered node, returning the one lookups found, or `null`. */
  remove(identifier: string, shadingSystem: string): ShaderNode | null {
    return this.#node(this.#call("remove", (native) => native.remove(identifier, shadingSystem, false)));
  }

  /**
   * Removes the override of the node `identifier` of `shadingSystem`
   * ({@link replace}), returning it, or `null`: lookups find the
   * registered node again, as the latest reload left it.
   */
  removeOverride(identifier: string, shadingSystem: string): ShaderNode | null {
    return this.#node(this.#call("removeOverride", (native) => native.remove(identifier, shadingSystem, true)));
  }

  /**
   * Reads the shader definitions of `stage` (a `shaderDefs.usda` of custom
   * nodes) as {@link Stage.shaderDefinitions} does, and makes them the
   * registered nodes of their definition file, the provider
   * ({@link reload}): read it again after an edit, and the update says
   * which keys changed, a file that now defines no node losing the ones it
   * had. Throws `argument.invalid` when the definitions have no definition
   * URI (an anonymous root and no `definitionUri`).
   */
  reloadShaderDefinitions(
    stage: Stage,
    options: ShaderDefinitionOptions = {},
  ): { readonly update: RegistryUpdate; readonly issues: readonly ShaderDefinitionIssue[] } {
    const record = this.#stage("reloadShaderDefinitions", stage, (native, nativeStage) =>
      native.reloadShaderDefinitions(nativeStage, options.definitionUri, options.discoveryType, options.anchorAssets ?? true),
    ) as [unknown, unknown];
    return Object.freeze({ update: decodeUpdate(this.layerstack, record[0]), issues: decodeIssues<ShaderDefinitionIssue>(record[1]) });
  }

  /**
   * Reads the node definitions of the MaterialX document `text`, read from
   * `uri`, as {@link Layerstack.materialxDocumentShaderNodes} does, and
   * makes them the registered nodes of `uri`, the provider, as
   * {@link reload} does: its includes' definitions are its own, so one
   * that moves between them stays, and one in an include it no longer has
   * goes. Throws `argument.invalid` for an empty `uri`.
   */
  reloadMaterialXDocument(
    text: string,
    uri: string,
    options: MaterialXReadOptions = {},
  ): { readonly update: RegistryUpdate; readonly unresolvedIncludes: readonly UnresolvedInclude[]; readonly issues: readonly MaterialXNodeIssue[] } {
    const [hrefs, includes] = includeLists("reloadMaterialXDocument", options);
    const [update, unresolved, issues] = this.#call("reloadMaterialXDocument", (native) =>
      native.reloadMaterialXDocument(text, uri, hrefs, includes, options.primaryUvName),
    ) as [unknown, unknown, unknown];
    return Object.freeze({
      update: decodeUpdate(this.layerstack, update),
      unresolvedIncludes: decodeUnresolved(unresolved),
      issues: decodeIssues<MaterialXNodeIssue>(issues),
    });
  }

  /**
   * Registers the node `definition` describes as the node parsed for
   * `key`, a source asset or source code a shader names (a
   * {@link SourceAssetRequest} is its own key), replacing and returning
   * any registered for it: the next {@link nodeForShader} for that shader
   * finds it.
   */
  registerSource(key: SourceKey, definition: ShaderNodeDefinition): ShaderNode | null {
    return this.#node(
      this.#define("registerSource", (args, batch) => {
        args.sourceKey(key);
        args.definition(batch, this.layerstack, definition);
      }),
    );
  }

  /**
   * Parses the node `request` names from `assetStage`, the stage of the USD
   * shader definitions its asset holds (`parse_shader_definition_for`: the
   * root `Shader` its `subIdentifier` names), and registers it for the
   * request ({@link registerSource}); `node` is `null`, and `issues` say
   * why, when there is none.
   */
  registerShaderDefinitionFor(
    request: SourceAssetRequest,
    assetStage: Stage,
    options: ShaderDefinitionOptions = {},
  ): { readonly node: ShaderNode | null; readonly issues: readonly ShaderDefinitionIssue[] } {
    const args = new Args("registerShaderDefinitionFor");
    args.assetRequest(request);
    const [node, issues] = this.#stage("registerShaderDefinitionFor", assetStage, (native, nativeStage) =>
      native.registerShaderDefinitionFor(
        args.texts,
        args.floats(),
        nativeStage,
        options.definitionUri,
        options.discoveryType,
        options.anchorAssets ?? true,
      ),
    ) as [unknown, unknown];
    return Object.freeze({ node: this.#node(node), issues: decodeIssues<ShaderDefinitionIssue>(issues) });
  }

  /**
   * Parses the node `request` names from the MaterialX document `text`,
   * its asset, read from `uri` (`layerstack_mtlx::shader_node_for`: the
   * `<nodedef>` its `subIdentifier` names), and registers it for the
   * request ({@link registerSource}); `node` is `null`, and `issues` say
   * why, when there is none.
   */
  registerMaterialXNodeFor(
    request: SourceAssetRequest,
    text: string,
    uri: string,
    options: MaterialXReadOptions = {},
  ): { readonly node: ShaderNode | null; readonly unresolvedIncludes: readonly UnresolvedInclude[]; readonly issues: readonly MaterialXNodeIssue[] } {
    const args = new Args("registerMaterialXNodeFor");
    args.assetRequest(request);
    const [hrefs, includes] = includeLists("registerMaterialXNodeFor", options);
    const [node, unresolved, issues] = this.#call("registerMaterialXNodeFor", (native) =>
      native.registerMaterialXNodeFor(args.texts, args.floats(), text, uri, hrefs, includes, options.primaryUvName),
    ) as [unknown, unknown, unknown];
    return Object.freeze({
      node: this.#node(node),
      unresolvedIncludes: decodeUnresolved(unresolved),
      issues: decodeIssues<MaterialXNodeIssue>(issues),
    });
  }

  #source(operation: string, remove: boolean, key: SourceKey): ShaderNode | null {
    const args = new Args(operation);
    args.sourceKey(key);
    return this.#node(this.#call(operation, (native) => native.source(remove, args.texts, args.floats())));
  }

  /** The node registered for `key`, or `null`. */
  nodeBySource(key: SourceKey): ShaderNode | null {
    return this.#source("nodeBySource", false, key);
  }

  /** Removes the node registered for `key`, returning it, or `null`. */
  removeSource(key: SourceKey): ShaderNode | null {
    return this.#source("removeSource", true, key);
  }

  /** Every node registered by source, each with its {@link ShaderNode.sourceKey}, in registration order. */
  sources(): ShaderNode[] {
    return (this.#call("sources", (native) => native.sources()) as Row[]).map((row) => new ShaderNode(this.layerstack, row));
  }

  /** The node `identifier` of `shadingSystem` (`GetShaderNodeByIdentifierAndSystem`), or `null`. */
  node(identifier: string, shadingSystem: string): ShaderNode | null {
    return this.#find("node", "identifier", identifier, [shadingSystem], "allVersions")[0] ?? null;
  }

  /**
   * The node `identifier` of the first shading system in `priority` that
   * defines it; with no priority, of the first registered
   * (`GetShaderNodeByIdentifier`).
   */
  nodeByIdentifier(identifier: string, priority: readonly string[] = []): ShaderNode | null {
    return this.#find("nodeByIdentifier", "identifier", identifier, priority, "allVersions")[0] ?? null;
  }

  /** Every node `identifier`, one per shading system, in registration order (`GetShaderNodesByIdentifier`). */
  nodesByIdentifier(identifier: string): ShaderNode[] {
    return this.#find("nodesByIdentifier", "identifierAll", identifier, [], "allVersions");
  }

  /**
   * The node named `name` that `filter` admits, of the first shading
   * system in `priority` that has one; with no priority, of any
   * (`GetShaderNodeByName`).
   */
  nodeByName(name: string, priority: readonly string[] = [], filter: VersionFilter = "defaultOnly"): ShaderNode | null {
    return this.#find("nodeByName", "name", name, priority, filter)[0] ?? null;
  }

  /** The node named `name` of `shadingSystem` that `filter` admits (`GetShaderNodeByNameAndSystem`), or `null`. */
  nodeByNameAndSystem(name: string, shadingSystem: string, filter: VersionFilter = "defaultOnly"): ShaderNode | null {
    return this.#find("nodeByNameAndSystem", "name", name, [shadingSystem], filter)[0] ?? null;
  }

  /** Every node named `name` that `filter` admits (`GetShaderNodesByName`). */
  nodesByName(name: string, filter: VersionFilter = "defaultOnly"): ShaderNode[] {
    return this.#find("nodesByName", "nameAll", name, [], filter);
  }

  /** Every node of `fn` (any function when `null` or empty) that `filter` admits, in registration order (`GetShaderNodesByFunction`). */
  nodesByFunction(fn: string | null, filter: VersionFilter = "defaultOnly"): ShaderNode[] {
    return this.#find("nodesByFunction", "function", fn, [], filter);
  }

  /**
   * Every node lookups find, in registration order (`GetAllShaderNodes`).
   * It decodes the whole registry into snapshots, every node and property
   * (the standard library's thousands once
   * {@link registerMaterialXStandardLibrary} ran); the lookups by key,
   * identifier, name or function decode only the nodes they find.
   */
  nodes(): ShaderNode[] {
    return this.#find("nodes", "all", null, [], "allVersions");
  }

  /** The distinct identifiers of the nodes of `fn` (any when `null` or empty) that `filter` admits, sorted (`GetShaderNodeIdentifiers`). */
  identifiers(fn: string | null = null, filter: VersionFilter = "defaultOnly"): string[] {
    return this.#call("identifiers", (native) => native.list("identifiers", fn ?? undefined, filter === "allVersions"));
  }

  /** The distinct names of the nodes of `fn` (any when `null` or empty), sorted (`GetShaderNodeNames`). */
  names(fn: string | null = null): string[] {
    return this.#call("names", (native) => native.list("names", fn ?? undefined, true));
  }

  /** The distinct shading systems of the nodes, sorted (`GetAllShaderNodeShadingSystems`). */
  shadingSystems(): string[] {
    return this.#call("shadingSystems", (native) => native.list("shadingSystems", undefined, true));
  }

  /**
   * The node `shader` names for `shadingSystem`, as OpenUSD's
   * `GetShaderNodeForShadingSystem` finds it ({@link ShaderNodeLookup}),
   * reading the stage now. The registry never parses: a source no node is
   * registered for comes back as its request, its asset anchored as the
   * stage's document locates its layers, which is how its key names it.
   */
  nodeForShader(shader: Shader, shadingSystem: string): ShaderNodeLookup {
    const row = this.#stage("nodeForShader", shader.stage, (native, stage) =>
      native.nodeForShader(stage, shader.path, shadingSystem),
    ) as Row;
    switch (row[0]) {
      case "found":
        return Object.freeze({ kind: "found", node: new ShaderNode(this.layerstack, row[1] as Row) });
      case "unknownIdentifier":
        return Object.freeze({ kind: "unknownIdentifier", identifier: row[1] as string });
      case "unavailableInSystem":
        return Object.freeze({
          kind: "unavailableInSystem",
          identifier: row[1] as string,
          requested: row[2] as string,
          availableSystems: Object.freeze([...(row[3] as string[])]),
        });
      case "unregisteredAsset":
        return Object.freeze({ kind: "unregisteredAsset", request: decodeSource(row[1] as Row) as SourceAssetRequest });
      case "unregisteredCode":
        return Object.freeze({ kind: "unregisteredCode", request: decodeSource(row[1] as Row) as SourceCodeRequest });
      default:
        return Object.freeze({ kind: row[0] as "noImplementation" | "missingPrim" | "notShader" });
    }
  }

  /**
   * Whether `outputNode`'s output `output` can connect to `inputNode`'s
   * input `input`, comparing their types as OpenUSD does
   * (`SdrShaderProperty::CanConnectTo`, with the input's USD encoding):
   * the same type and array size, a dynamic array input from a scalar
   * output, three-float or four-float types, or a float input from a
   * virtual struct. Whether the input accepts connections
   * ({@link ShaderProperty.isConnectable}) is the caller's to check.
   *
   * It is a registry method because Rust compares the properties it
   * holds, not the snapshots: the nodes are found by their key (or
   * {@link ShaderNode.sourceKey}) as lookups find them now, an override
   * included. Throws `argument.invalid` when the registry holds no such
   * node or property.
   */
  canConnect(outputNode: ShaderNode, output: string, inputNode: ShaderNode, input: string): boolean {
    const args = new Args("canConnect");
    args.node(outputNode);
    args.text(output, "output");
    args.node(inputNode);
    args.text(input, "input");
    return this.#call("canConnect", (native) => native.canConnect(args.texts, args.floats()));
  }

  /** Frees the native registry. Idempotent. */
  free(): void {
    const native = this.#native;
    this.#native = null;
    if (!this.layerstack.trapped()) native?.free();
  }

  /** Frees it, for `using`. */
  [Symbol.dispose](): void {
    this.free();
  }
}

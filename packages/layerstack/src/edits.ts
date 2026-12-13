// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Lowering `Edit[]` into the native batch: shapes are checked here, with
// the edit's index; everything else (paths, types, values) natively.
import { nativeOf } from "./arrays.js";
import type { ArrayHost, NativeArrayHandle } from "./arrays.js";
import { LayerstackError } from "./errors.js";
import type { ErrorCode } from "./errors.js";
import type { AddArcEdit, Edit, LayerOffsetInput, ListPosition, RemoveArcEdit, RotationOrder, ValueInput } from "./types.js";

/** The native batch the generated glue exports (`layerstack_wasm::EditBatch`). Not for app use. */
export interface NativeEditBatch extends Disposable {
  free(): void;
  readonly length: number;
  valueNumbers(type: string, data: ArrayLike<number>): number;
  valueFloats(type: string, data: Float32Array): number;
  valueInt64(type: string, data: ArrayLike<bigint>): number;
  valueUInt64(type: string, data: ArrayLike<bigint>): number;
  valueHalfBits(type: string, data: Uint16Array): number;
  valueText(type: string, data: string[]): number;
  valueArray(type: string, handle: NativeArrayHandle): number;
  valueDictionary(type: string, keys: string[], slots: Uint32Array): number;
  definePrim(path: string, specifier: string, typeName?: string | null): void;
  removePrim(path: string): void;
  removeProperty(path: string): void;
  createAttribute(path: string, typeName: string, uniform: boolean, custom: boolean, value?: number | null): void;
  setValue(path: string, time: number | null | undefined, value: number): void;
  clearValue(path: string, time?: number | null): void;
  clearAttribute(path: string): void;
  blockValue(path: string): void;
  blockAnimation(path: string): void;
  setTargets(path: string, targets: string[]): void;
  addTarget(connection: boolean, path: string, target: string, position: string): void;
  removeTarget(connection: boolean, path: string, target: string): void;
  clearTargets(connection: boolean, path: string): void;
  copySpec(path: string, to: string): void;
  insertSublayer(asset: string, index: number | null, offset: number, scale: number): void;
  removeSublayer(index: number): void;
  setSublayerOffset(index: number, offset: number, scale: number): void;
  setSublayers(assets: string[], offsets: Float64Array, scales: Float64Array): void;
  applyApi(path: string, schema: string, instance: string | null): void;
  fixValidationProblem(path: string, spec: string | null | undefined, validator: string, code: string, fixer: string): void;
  removeApi(path: string, schema: string, instance: string | null): void;
  addArc(
    payload: boolean,
    path: string,
    asset: string | null | undefined,
    primPath: string | null | undefined,
    position: string,
    offset: number,
    scale: number,
    customData: number | null | undefined,
  ): void;
  removeArc(
    payload: boolean,
    path: string,
    asset: string | null | undefined,
    primPath: string | null | undefined,
    offset: number,
    scale: number,
    customData: number | null | undefined,
  ): void;
  setDefaultPrim?(path: string): void;
  setVariantSelection(path: string, set: string, variant?: string | null): void;
  setActive(path: string, active: boolean): void;
  clearActive(path: string): void;
  setInstanceable(path: string, instanceable: boolean): void;
  clearInstanceable(path: string): void;
  addClassArc(specialize: boolean, path: string, primPath: string, position: string): void;
  removeClassArc(specialize: boolean, path: string, primPath: string): void;
  addVariantSet(path: string, set: string, position: string): void;
  removeVariantSet(path: string, set: string): void;
  addVariant(path: string, set: string, variant: string, position: string): void;
  setSpecifier(path: string, specifier: string): void;
  setTypeName(path: string, typeName: string | null): void;
  setChildrenReorder(path: string, order: string[] | null): void;
  setPropertyOrder(path: string, order: string[] | null): void;
  setRelocates(sources: string[], targets: string[]): void;
  clearRelocates(): void;
  setKind(path: string, kind: string): void;
  setMetadata(path: string, key: string, value: number): void;
  clearMetadata(path: string, key: string): void;
  setLayerMetadata(key: string, value: number): void;
  clearLayerMetadata(key: string): void;
  bindMaterial(
    path: string,
    material: string,
    purpose: string,
    strength: string | null,
    collection: string | null,
    bindingName: string | null,
  ): void;
  unbindMaterial(path: string, purpose: string, bindingName: string | null): void;
  setPrimvar?(path: string, name: string, value: number, interpolation: string, elementSize: number, indices?: Int32Array): void;
  setShaderInput(path: string, time: number | null, value: number): void;
  connectToSource(path: string, source: string, typeName: string | null, position: string): void;
  disconnectSource(path: string, source: string | null): void;
  setBaseMaterial(path: string, base: string | null): void;
  createGeomSubset(
    path: string,
    name: string,
    element: string,
    indices: Int32Array,
    family: string,
    familyType: string | null,
    materialBind: boolean,
  ): void;
  setSubsetFamilyType(path: string, family: string, familyType: string): void;
  bindCoordSys(path: string, name: string, target: string): void;
  blockCoordSys(path: string, name: string): void;
  clearCoordSys(path: string, name: string, removeSpec: boolean): void;
  setSdrMetadata(path: string, key: string, value: string | null): void;
  setTranslateOp?(path: string, time: number | null, value: Float64Array): void;
  setCommonTransform(
    path: string,
    time: number | null,
    translate: Float64Array | null,
    rotate: Float64Array | null,
    order: string | null,
    scale: Float64Array | null,
    pivot: Float64Array | null,
  ): void;
}

const I64_MIN = -(2n ** 63n);
const U64_MAX = 2n ** 64n - 1n;
/** Value type names whose scalars are half floats: a `Uint16Array` is their raw bits. */
const HALF = /^(half[234]?|quath|(point|vector|normal|color|texCoord)[234]h)(\[\])?$/;

class EditFailure {
  readonly code: ErrorCode;
  readonly message: string;

  constructor(code: ErrorCode, message: string) {
    this.code = code;
    this.message = message;
  }
}

/** Pushes `edits` into `batch`, throwing `argument.invalid` (or a `value.*` code) naming the first malformed edit. */
export function lowerEdits(batch: NativeEditBatch, edits: readonly Edit[], operation: string, host: ArrayHost): void {
  if (!Array.isArray(edits)) {
    throw new LayerstackError("argument.invalid", operation, "expected an array of edits");
  }
  const first = batch.length;
  edits.forEach((edit, offset) => {
    const index = first + offset;
    try {
      lowerEdit(batch, edit, host);
    } catch (error) {
      if (!(error instanceof EditFailure)) throw error;
      const path = typeof edit === "object" && edit !== null && "path" in edit && typeof edit.path === "string" ? edit.path : undefined;
      throw new LayerstackError(error.code, operation, `edit ${index}: ${error.message}`, { edit: index, path });
    }
  });
}

function lowerEdit(batch: NativeEditBatch, edit: Edit, host: ArrayHost): void {
  if (typeof edit !== "object" || edit === null) fail("an edit is an object with a `type`");
  if (edit.type === "setLayerMetadata") {
    batch.setLayerMetadata(text(edit.key, "key"), encodeValue(batch, edit.value, host));
    return;
  }
  if (edit.type === "clearLayerMetadata") {
    batch.clearLayerMetadata(text(edit.key, "key"));
    return;
  }
  switch (edit.type) {
    case "insertSublayer": {
      const [offset, scale] = layerOffset(edit.layerOffset);
      batch.insertSublayer(
        text(edit.asset, "asset"),
        edit.index === undefined ? null : index(edit.index),
        offset,
        scale,
      );
      return;
    }
    case "removeSublayer":
      batch.removeSublayer(index(edit.index));
      return;
    case "setSublayerOffset": {
      if (edit.layerOffset === undefined) fail("`layerOffset` must be { offset?, scale? }");
      const [offset, scale] = layerOffset(edit.layerOffset);
      batch.setSublayerOffset(index(edit.index), offset, scale);
      return;
    }
    case "setSublayers": {
      if (!Array.isArray(edit.sublayers)) fail("`sublayers` must be an array of { asset, layerOffset? }");
      const assets: string[] = [];
      const offsets = new Float64Array(edit.sublayers.length);
      const scales = new Float64Array(edit.sublayers.length);
      edit.sublayers.forEach((sublayer, at) => {
        if (typeof sublayer !== "object" || sublayer === null) fail("`sublayers` must be an array of { asset, layerOffset? }");
        assets.push(text(sublayer.asset, "asset"));
        [offsets[at], scales[at]] = layerOffset(sublayer.layerOffset);
      });
      batch.setSublayers(assets, offsets, scales);
      return;
    }
    case "setRelocates": {
      if (edit.relocates === null) {
        batch.clearRelocates();
        return;
      }
      if (!Array.isArray(edit.relocates)) fail("`relocates` must be an array of { source, target }, or null to clear them");
      const sources: string[] = [];
      const targets: string[] = [];
      for (const relocate of edit.relocates) {
        if (typeof relocate !== "object" || relocate === null) fail("`relocates` must be an array of { source, target }");
        sources.push(text(relocate.source, "source"));
        // The module reads an empty target as `<>`; an empty path is no path.
        targets.push(relocate.target === null ? "" : nonEmpty(relocate.target, "target"));
      }
      batch.setRelocates(sources, targets);
      return;
    }
  }
  const path = text(edit.path, "path");
  switch (edit.type) {
    case "definePrim":
      batch.definePrim(
        path,
        oneOf(edit.specifier ?? "def", "specifier", ["def", "over", "class"]),
        optionalText(edit.typeName, "typeName"),
      );
      return;
    case "removePrim":
      batch.removePrim(path);
      return;
    case "removeProperty":
      batch.removeProperty(path);
      return;
    case "createAttribute": {
      const typeName = text(edit.typeName, "typeName");
      const variability = oneOf(edit.variability ?? "varying", "variability", ["varying", "uniform"]);
      const value = edit.value === undefined ? null : encodeValue(batch, edit.value, host);
      batch.createAttribute(path, typeName, variability === "uniform", flag(edit.custom ?? true, "custom"), value);
      return;
    }
    case "setValue":
      batch.setValue(path, time(edit.time), encodeValue(batch, edit.value, host));
      return;
    case "clearValue":
      batch.clearValue(path, time(edit.time));
      return;
    case "clearAttribute":
      batch.clearAttribute(path);
      return;
    case "blockValue":
      batch.blockValue(path);
      return;
    case "blockAnimation":
      batch.blockAnimation(path);
      return;
    case "setTargets": {
      if (!Array.isArray(edit.targets)) fail("`targets` must be an array of paths");
      batch.setTargets(
        path,
        edit.targets.map((target) => text(target, "targets")),
      );
      return;
    }
    case "addTarget":
      batch.addTarget(false, path, text(edit.target, "target"), listPosition(edit.position));
      return;
    case "removeTarget":
      batch.removeTarget(false, path, text(edit.target, "target"));
      return;
    case "clearTargets":
      batch.clearTargets(false, path);
      return;
    case "addConnection":
      batch.addTarget(true, path, text(edit.source, "source"), listPosition(edit.position));
      return;
    case "removeConnection":
      batch.removeTarget(true, path, text(edit.source, "source"));
      return;
    case "clearConnections":
      batch.clearTargets(true, path);
      return;
    case "copySpec":
      batch.copySpec(path, text(edit.to, "to"));
      return;
    case "applyAPI":
      batch.applyApi(path, text(edit.schema, "schema"), optionalText(edit.instance, "instance"));
      return;
    case "fixValidationProblem":
      batch.fixValidationProblem(
        path,
        optionalText(edit.spec, "spec"),
        text(edit.validator, "validator"),
        text(edit.code, "code"),
        text(edit.fixer, "fixer"),
      );
      return;
    case "removeAPI":
      batch.removeApi(path, text(edit.schema, "schema"), optionalText(edit.instance, "instance"));
      return;
    case "addReference":
    case "addPayload": {
      const [offset, scale] = layerOffset(edit.layerOffset);
      batch.addArc(
        edit.type === "addPayload",
        path,
        optionalText(edit.asset, "asset"),
        optionalText(edit.primPath, "primPath"),
        listPosition(edit.position),
        offset,
        scale,
        referenceCustomData(batch, edit, host),
      );
      return;
    }
    case "removeReference":
    case "removePayload": {
      const [offset, scale] = layerOffset(edit.layerOffset);
      batch.removeArc(
        edit.type === "removePayload",
        path,
        optionalText(edit.asset, "asset"),
        optionalText(edit.primPath, "primPath"),
        offset,
        scale,
        referenceCustomData(batch, edit, host),
      );
      return;
    }
    case "setDefaultPrim":
      if (!batch.setDefaultPrim) throw new EditFailure("module.abi", "setDefaultPrim requires a matching Layerstack Wasm build");
      batch.setDefaultPrim(path);
      return;
    case "setVariantSelection":
      batch.setVariantSelection(
        path,
        text(edit.set, "set"),
        edit.variant === null ? null : text(edit.variant, "variant"),
      );
      return;
    case "addInherit":
    case "addSpecialize":
      batch.addClassArc(edit.type === "addSpecialize", path, text(edit.primPath, "primPath"), listPosition(edit.position));
      return;
    case "removeInherit":
    case "removeSpecialize":
      batch.removeClassArc(edit.type === "removeSpecialize", path, text(edit.primPath, "primPath"));
      return;
    case "addVariantSet":
      batch.addVariantSet(path, text(edit.set, "set"), listPosition(edit.position));
      return;
    case "addVariant":
      batch.addVariant(path, text(edit.set, "set"), text(edit.variant, "variant"), listPosition(edit.position));
      return;
    case "removeVariantSet":
      batch.removeVariantSet(path, text(edit.set, "set"));
      return;
    case "setActive":
      if (edit.active === null) batch.clearActive(path);
      else batch.setActive(path, flag(edit.active, "active"));
      return;
    case "setInstanceable":
      if (edit.instanceable === null) batch.clearInstanceable(path);
      else batch.setInstanceable(path, flag(edit.instanceable, "instanceable"));
      return;
    case "setSpecifier":
      batch.setSpecifier(path, oneOf(edit.specifier, "specifier", ["def", "over", "class"]));
      return;
    case "setChildrenReorder":
      batch.setChildrenReorder(path, order(edit.order));
      return;
    case "setPropertyOrder":
      batch.setPropertyOrder(path, order(edit.order));
      return;
    case "setTypeName":
      if (edit.typeName === undefined) fail("`typeName` must be a type name, or null to clear it");
      batch.setTypeName(path, optionalText(edit.typeName, "typeName"));
      return;
    case "setKind":
      batch.setKind(path, text(edit.kind, "kind"));
      return;
    case "setMetadata":
      batch.setMetadata(path, text(edit.key, "key"), encodeValue(batch, edit.value, host));
      return;
    case "clearMetadata":
      batch.clearMetadata(path, text(edit.key, "key"));
      return;
    case "bindMaterial":
      batch.bindMaterial(
        path,
        text(edit.material, "material"),
        optionalText(edit.purpose, "purpose") ?? "",
        edit.strength === undefined
          ? null
          : oneOf(edit.strength, "strength", ["weakerThanDescendants", "strongerThanDescendants"]),
        optionalText(edit.collection, "collection"),
        optionalText(edit.bindingName, "bindingName"),
      );
      return;
    case "unbindMaterial":
      batch.unbindMaterial(
        path,
        optionalText(edit.purpose, "purpose") ?? "",
        optionalText(edit.bindingName, "bindingName"),
      );
      return;
    case "setPrimvar": {
      if (!batch.setPrimvar) throw new EditFailure("module.abi", "setPrimvar requires a matching Layerstack Wasm build");
      const size = edit.elementSize === undefined ? 1 : edit.elementSize;
      if (!Number.isInteger(size) || size <= 0 || size >= 2 ** 31) fail("`elementSize` must be a positive 32-bit integer");
      batch.setPrimvar(
        path,
        text(edit.name, "name"),
        encodeValue(batch, edit.value, host),
        text(edit.interpolation, "interpolation"),
        size,
        edit.indices === undefined ? undefined : indices(edit.indices),
      );
      return;
    }
    case "setShaderInput":
      batch.setShaderInput(path, time(edit.time), encodeValue(batch, edit.value, host));
      return;
    case "connectToSource":
      batch.connectToSource(
        path,
        text(edit.source, "source"),
        optionalText(edit.typeName, "typeName"),
        oneOf(edit.position ?? "replace", "position", ["replace", "prepend", "append"]),
      );
      return;
    case "disconnectSource":
      batch.disconnectSource(path, optionalText(edit.source, "source"));
      return;
    case "setBaseMaterial":
      if (edit.base === undefined) fail("`base` must be a material path, or null to clear it");
      batch.setBaseMaterial(path, optionalText(edit.base, "base"));
      return;
    case "createGeomSubset":
      batch.createGeomSubset(
        path,
        text(edit.name, "name"),
        text(edit.elementType, "elementType"),
        indices(edit.indices),
        optionalText(edit.familyName, "familyName") ?? "",
        edit.familyType === undefined
          ? null
          : oneOf(edit.familyType, "familyType", ["unrestricted", "nonOverlapping", "partition"]),
        false,
      );
      return;
    case "createMaterialSubset":
      batch.createGeomSubset(
        path,
        text(edit.name, "name"),
        text(edit.elementType ?? "face", "elementType"),
        indices(edit.indices),
        "materialBind",
        null,
        true,
      );
      return;
    case "setSubsetFamilyType":
      batch.setSubsetFamilyType(
        path,
        text(edit.familyName, "familyName"),
        oneOf(edit.familyType, "familyType", ["unrestricted", "nonOverlapping", "partition"]),
      );
      return;
    case "bindCoordSys":
      batch.bindCoordSys(path, text(edit.name, "name"), text(edit.target, "target"));
      return;
    case "blockCoordSys":
      batch.blockCoordSys(path, text(edit.name, "name"));
      return;
    case "clearCoordSys":
      batch.clearCoordSys(path, text(edit.name, "name"), flag(edit.removeSpec ?? false, "removeSpec"));
      return;
    case "setSdrMetadata":
      if (edit.value !== null && typeof edit.value !== "string") fail("`value` must be a string, or null to clear the key");
      batch.setSdrMetadata(path, text(edit.key, "key"), edit.value);
      return;
    case "setCommonTransform":
      batch.setCommonTransform(
        path,
        time(edit.time),
        vector3(edit.translate, "translate"),
        vector3(edit.rotate, "rotate"),
        rotationOrder(edit.rotationOrder),
        vector3(edit.scale, "scale"),
        vector3(edit.pivot, "pivot"),
      );
      return;
    case "setTranslateOp":
      if (!batch.setTranslateOp) throw new EditFailure("module.abi", "setTranslateOp requires a matching Layerstack Wasm build");
      batch.setTranslateOp(path, time(edit.time), vector3(edit.value, "value"));
      return;
    case "setTranslate":
      batch.setCommonTransform(path, time(edit.time), vector3(edit.value, "value"), null, null, null, null);
      return;
    case "setRotate":
      batch.setCommonTransform(path, time(edit.time), null, vector3(edit.value, "value"), rotationOrder(edit.rotationOrder), null, null);
      return;
    case "setScale":
      batch.setCommonTransform(path, time(edit.time), null, null, null, vector3(edit.value, "value"), null);
      return;
    case "setPivot":
      batch.setCommonTransform(path, time(edit.time), null, null, null, null, vector3(edit.value, "value"));
      return;
    default:
      fail(`unknown edit type \`${String((edit as { type?: unknown }).type)}\``);
  }
}

/**
 * The value slot of the custom data of the reference `edit` authors or
 * names; `undefined` for none. A reference alone has custom data
 * (OpenUSD's `SdfReference`; an `SdfPayload` is an asset path, a prim
 * path and a layer offset), so a payload edit with one is refused.
 */
function referenceCustomData(batch: NativeEditBatch, edit: AddArcEdit | RemoveArcEdit, host: ArrayHost): number | undefined {
  const customData: unknown = edit.customData;
  if (customData === undefined || customData === null) return undefined;
  if (edit.type === "addPayload" || edit.type === "removePayload") {
    fail("a payload has no custom data: only a reference carries `customData`");
  }
  if (typeof customData !== "object" || (customData as { type?: unknown }).type !== "dictionary") {
    throw new EditFailure("value.kind", "a reference's `customData` is a dictionary: { type: \"dictionary\", value: { ... } }");
  }
  return encodeDictionary(batch, (customData as { value?: unknown }).value, host, 0);
}

/**
 * @internal Puts `input` into a value slot of `batch` and returns the
 * slot, throwing a {@link LayerstackError} of `operation` (`argument.invalid`
 * or a `value.*` code) whose message begins with `what` when it is
 * malformed: a value that is not an edit's, such as a shader property's
 * default.
 */
export function lowerValue(batch: NativeEditBatch, input: ValueInput, operation: string, what: string, host: ArrayHost): number {
  try {
    return encodeValue(batch, input, host);
  } catch (error) {
    if (!(error instanceof EditFailure)) throw error;
    throw new LayerstackError(error.code, operation, `${what}: ${error.message}`);
  }
}

/** How deep dictionaries may nest in one value, as the module allows. */
const DICTIONARY_DEPTH = 32;

/** Puts `input` into a value slot of `batch` and returns the slot. */
function encodeValue(batch: NativeEditBatch, input: ValueInput, host: ArrayHost, depth = 0): number {
  if (typeof input !== "object" || input === null || typeof input.type !== "string") {
    fail("a value is { type, value }, such as { type: \"double\", value: 2 }");
  }
  const type = input.type;
  if (type === "dictionary") return encodeDictionary(batch, (input as { value?: unknown }).value, host, depth);
  if ("kind" in input) {
    switch (input.kind) {
      case "scalar":
      case "tuple":
        return encodeData(batch, type, input.value);
      case "array": {
        const native = nativeOf(input.array, host);
        if (native !== undefined) return batch.valueArray(type, native);
        return encodeData(batch, type, input.array.copy());
      }
      default:
        throw new EditFailure("value.unsupported", `a ${input.kind} value cannot be authored yet`);
    }
  }
  return encodeData(batch, type, input.value);
}

/**
 * A dictionary's entries, each a value of its own type, into slots before
 * the dictionary's own: a `Map` or a plain object of {@link ValueInput}s,
 * or the `value` of a dictionary read from a stage.
 */
function encodeDictionary(batch: NativeEditBatch, entries: unknown, host: ArrayHost, depth: number): number {
  if (depth === DICTIONARY_DEPTH) {
    throw new EditFailure("value.shape", `dictionaries nest deeper than ${DICTIONARY_DEPTH}`);
  }
  let pairs: [string, unknown][];
  if (entries instanceof Map) pairs = [...entries.entries()];
  else if (typeof entries === "object" && entries !== null && !Array.isArray(entries) && !ArrayBuffer.isView(entries)) {
    pairs = Object.entries(entries);
  } else {
    throw new EditFailure("value.kind", "a `dictionary` value is a Map or an object of { type, value } entries");
  }
  const keys: string[] = [];
  const slots = new Uint32Array(pairs.length);
  pairs.forEach(([key, value], index) => {
    if (typeof key !== "string") fail("dictionary keys are strings");
    if (value === null || value === undefined) {
      throw new EditFailure("value.kind", `dictionary key \`${key}\` has no value to author`);
    }
    keys.push(key);
    slots[index] = encodeValue(batch, value as ValueInput, host, depth + 1);
  });
  return batch.valueDictionary("dictionary", keys, slots);
}

function encodeData(batch: NativeEditBatch, type: string, data: unknown): number {
  if (data instanceof Float32Array) return batch.valueFloats(type, data);
  if (data instanceof Uint16Array && HALF.test(type)) return batch.valueHalfBits(type, data);
  if (data instanceof BigInt64Array || data instanceof BigUint64Array) return encodeBigints(batch, type, data);
  if (ArrayBuffer.isView(data) && !(data instanceof DataView)) {
    return batch.valueNumbers(type, data as unknown as ArrayLike<number>);
  }
  const items: unknown[] = Array.isArray(data) ? data.flat() : [data];
  if (items.every((item) => typeof item === "string")) return batch.valueText(type, items as string[]);
  if (items.every((item) => typeof item === "number" || typeof item === "boolean")) {
    return batch.valueNumbers(
      type,
      items.map((item) => (item === true ? 1 : item === false ? 0 : (item as number))),
    );
  }
  if (items.every((item) => typeof item === "bigint")) return encodeBigints(batch, type, items as bigint[]);
  throw new EditFailure(
    "value.kind",
    `the scalars of a \`${type}\` must all be numbers (or booleans), all bigints or all strings`,
  );
}

/** Bigints in the buffer that holds them without wrapping; the module checks the type's range. */
function encodeBigints(batch: NativeEditBatch, type: string, items: ArrayLike<bigint>): number {
  let negative = false;
  let large = false;
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i] as bigint;
    if (item < I64_MIN || item > U64_MAX) {
      throw new EditFailure("value.range", `${item} is outside the 64-bit integers`);
    }
    negative ||= item < 0n;
    large ||= item > 2n ** 63n - 1n;
  }
  if (negative && large) {
    throw new EditFailure("value.range", `the scalars of a \`${type}\` span no one 64-bit integer type`);
  }
  return large ? batch.valueUInt64(type, items) : batch.valueInt64(type, items);
}

function fail(message: string): never {
  throw new EditFailure("argument.invalid", message);
}

function text(value: unknown, field: string): string {
  if (typeof value !== "string") fail(`\`${field}\` must be a string`);
  return value;
}

function optionalText(value: unknown, field: string): string | null {
  return value === undefined || value === null ? null : text(value, field);
}

function flag(value: unknown, field: string): boolean {
  if (typeof value !== "boolean") fail(`\`${field}\` must be a boolean`);
  return value;
}

/** Subset or primvar indices as the module takes them: 32-bit integers. */
function indices(value: unknown): Int32Array {
  if (value instanceof Int32Array) return value;
  if (!Array.isArray(value) || !value.every((index) => Number.isInteger(index) && index >= -(2 ** 31) && index < 2 ** 31)) {
    fail("`indices` must be an Int32Array or an array of 32-bit integers");
  }
  return Int32Array.from(value as number[]);
}

/** A child or property order: names, or `null` to clear it. */
function order(value: unknown): string[] | null {
  if (value === null) return null;
  if (!Array.isArray(value)) fail("`order` must be an array of names, or null to clear it");
  return value.map((name) => text(name, "order"));
}

function nonEmpty(value: unknown, field: string): string {
  const found = text(value, field);
  if (found === "") fail(`\`${field}\` must be a path, or null`);
  return found;
}

/** A list position, `backOfPrepend` by default, as OpenUSD's `UsdListPosition` default. */
function listPosition(value: unknown): ListPosition {
  return oneOf(value ?? "backOfPrepend", "position", ["frontOfPrepend", "backOfPrepend", "frontOfAppend", "backOfAppend"]);
}

/** A layer offset's offset and scale, identity by default; the module checks they are finite and the scale positive. */
function layerOffset(value: LayerOffsetInput | undefined): [number, number] {
  const offset = value?.offset ?? 0;
  const scale = value?.scale ?? 1;
  if (typeof offset !== "number" || typeof scale !== "number") fail("`layerOffset` holds numbers");
  return [offset, scale];
}

/** A place in a list: a non-negative 32-bit integer. */
function index(value: unknown): number {
  if (!Number.isInteger(value) || (value as number) < 0 || (value as number) >= 2 ** 32) {
    fail("`index` must be a non-negative integer");
  }
  return value as number;
}

function time(value: unknown): number | null {
  if (value === undefined || value === null) return null;
  if (typeof value !== "number" || !Number.isFinite(value)) fail("`time` must be a finite time code");
  return value;
}

/** Three finite numbers, as a common transform's vectors are. */
function vector3(value: unknown, field: string): Float64Array {
  const items = value as ArrayLike<unknown>;
  if (value === null || typeof value !== "object" || items.length !== 3 || !Array.from(items).every((x) => typeof x === "number" && Number.isFinite(x))) {
    fail(`\`${field}\` must be three finite numbers`);
  }
  return Float64Array.from(items as ArrayLike<number>);
}

function rotationOrder(value: unknown): RotationOrder | null {
  return value === undefined || value === null ? null : oneOf(value, "rotationOrder", ["XYZ", "XZY", "YXZ", "YZX", "ZXY", "ZYX"]);
}

function oneOf<const T extends string>(value: unknown, field: string, allowed: readonly T[]): T {
  if (!allowed.includes(value as T)) fail(`\`${field}\` must be one of ${allowed.join(", ")}`);
  return value as T;
}

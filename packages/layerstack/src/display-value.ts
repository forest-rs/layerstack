// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { LayerstackError } from "./errors.js";
import type { ArrayData, Value } from "./types.js";

/** Decode the unsigned 16-bit IEEE 754 binary16 bits of an `f16` array scalar. */
export function decodeHalf(bits: number): number {
  if (!Number.isInteger(bits) || bits < 0 || bits > 0xffff) {
    throw new LayerstackError("argument.invalid", "decodeHalf", "expected an unsigned 16-bit integer");
  }
  const sign = (bits & 0x8000) === 0 ? 1 : -1;
  const exponent = (bits >>> 10) & 0x1f;
  const fraction = bits & 0x3ff;
  if (exponent === 0) return sign * fraction * 2 ** -24;
  if (exponent === 31) return fraction === 0 ? sign * Infinity : NaN;
  return sign * (1 + fraction / 1024) * 2 ** (exponent - 15);
}

/** A short decimal that rounds back to the same IEEE binary32 value. */
function formatFloat(value: number): string {
  const float = Math.fround(value);
  if (!Number.isFinite(float) || float === 0) return Object.is(float, -0) ? "-0" : String(float);
  for (let digits = 1; digits <= 9; digits++) {
    const candidate = Number(float.toPrecision(digits));
    if (Math.fround(candidate) === float) return String(candidate);
  }
  return String(float);
}

function scalar(value: boolean | number | bigint | string, asset = false, f32 = false): string {
  if (typeof value === "string") {
    // AOUSD Core §16.2, USDA asset literals. A path with @ uses triple delimiters.
    if (asset) return value.includes("@") ? `@@@${value.replaceAll("@@@", "\\@@@")}@@@` : `@${value}@`;
    return JSON.stringify(value);
  }
  if (f32 && typeof value === "number") return formatFloat(value);
  return Object.is(value, -0) ? "-0" : String(value);
}

/** USDA writes the real component first. The value and array APIs store it last. */
function componentIndex(type: string, components: number, index: number): number {
  return components === 4 && /^quat[dhf](?:\[\])?$/.test(type) ? (index + 3) % 4 : index;
}

function sequence<T>(values: Iterable<T>, length: number, limit: number, format: (value: T) => string): string {
  const entries: string[] = [];
  if (limit > 0) {
    for (const value of values) {
      entries.push(format(value));
      if (entries.length === limit) break;
    }
  }
  if (entries.length < length) entries.push(`… (${length - entries.length} more)`);
  return entries.join(", ");
}

function arrayValue(array: ArrayData, limit: number): string {
  const entries: string[] = [];
  const length = Math.min(array.length, limit);
  if (length > 0) {
    const values = array.view();
    for (let i = 0; i < length; i++) {
      const parts: string[] = [];
      for (let component = 0; component < array.components; component++) {
        const offset = componentIndex(array.type, array.components, component);
        const value = values[i * array.components + offset]!;
        parts.push(scalar(
          array.scalar === "f16" ? decodeHalf(value as number) : array.scalar === "bool" ? value !== 0 : value,
          array.type === "asset[]",
          array.scalar === "f32",
        ));
      }
      entries.push(array.components === 1 ? parts[0]! : `(${parts.join(", ")})`);
    }
  }
  if (length < array.length) entries.push(`… (${array.length - length} more)`);
  return `[${entries.join(", ")}]`;
}

/**
 * Format a composed value for display. Each array, list and dictionary
 * shows up to `maxElements` entries (default 16). Vector and matrix
 * components stay together as one element. Numeric arrays are read
 * through a view and remain owned by the caller.
 */
export function formatValue(value: Value | null, maxElements = 16): string {
  if (!Number.isSafeInteger(maxElements) || maxElements < 0) {
    throw new LayerstackError("argument.invalid", "formatValue", "maxElements must be a nonnegative safe integer");
  }
  const format = (current: Value | null): string => {
    if (current === null) return "None";
    switch (current.kind) {
      case "scalar": return scalar(current.value, current.type === "asset", current.type === "float");
      case "tuple": {
        const parts = current.value;
        const f32 = /^(?:float[234]|quatf|[a-zA-Z]+[234]f)$/.test(current.type);
        return `(${parts.map((_, index) => scalar(parts[componentIndex(current.type, parts.length, index)]!, false, f32)).join(", ")})`;
      }
      case "array": return arrayValue(current.array, maxElements);
      case "list": return `[${sequence(current.value, current.value.length, maxElements, format)}]`;
      case "dictionary": return `{${sequence(current.value, current.value.size, maxElements,
        ([key, entry]) => `${JSON.stringify(key)}: ${format(entry)}`)}}`;
      case "opaque": return `<${current.type}>`;
    }
  };
  return format(value);
}

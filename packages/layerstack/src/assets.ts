// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Reading the files this package ships beside its module.

/**
 * @internal Reads a `file:` URL from disk, in Node, where `fetch` does not
 * take them. The built-in is reached through `process.getBuiltinModule`,
 * not an `import`, so a bundler building for the browser has nothing to
 * resolve.
 */
export async function readFileUrl(url: URL): Promise<Uint8Array> {
  const fs = globalThis.process?.getBuiltinModule?.("fs/promises");
  if (fs === undefined) throw new Error(`cannot read ${url.href}: no filesystem in this runtime`);
  return fs.readFile(url);
}

/**
 * @internal The bytes of `source`: a buffer as given, a `file:` URL read
 * from disk, anything else fetched. Throws what reading or fetching threw,
 * or an `Error` for an unsuccessful HTTP status.
 */
export async function readBytes(source: URL | string | BufferSource): Promise<Uint8Array> {
  if (ArrayBuffer.isView(source)) return new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
  if (source instanceof ArrayBuffer) return new Uint8Array(source);
  const url = source instanceof URL ? source : new URL(source, globalThis.location?.href);
  if (url.protocol === "file:") return readFileUrl(url);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url.href}: HTTP ${response.status} ${response.statusText}`);
  return new Uint8Array(await response.arrayBuffer());
}

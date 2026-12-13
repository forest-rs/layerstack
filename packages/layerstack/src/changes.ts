// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import type { Changes } from "./types.js";

/** What a single change notice means for one cached stage path. */
export interface ChangeImpact {
  /** This path or an enclosing prim was resynced. */
  readonly resynced: boolean;
  /** This exact path changed without a resync. May have no named fields. */
  readonly infoOnly: boolean;
  /** This object or a property directly on this prim changed. */
  readonly affected: boolean;
  /** Also includes any descendant of this prim. */
  readonly subtreeAffected: boolean;
  /** Fields at this exact path, with property metadata spelled `metadata:key`. */
  readonly fields: readonly string[];
}

function parent(path: string): string {
  if (path.length <= 1) return "";
  return path.slice(0, Math.max(1, path.lastIndexOf("/"), path.lastIndexOf(".")));
}

/**
 * Index an edit receipt's changes or one Stage.onChange notice for repeated
 * lookups. The index keeps no stage or Wasm handles. Construction visits the
 * changed paths and their ancestors. Queries walk the requested path's ancestors.
 *
 * Like UsdNotice::ObjectsChanged, this describes changes to scene objects.
 * Recompute inherited or connected values using their dependencies.
 */
export class ChangeIndex {
  readonly #resynced: Set<string>;
  readonly #info = new Map<string, string[]>();
  readonly #affected = new Set<string>();
  readonly #subtrees = new Set<string>();

  constructor(changes: Changes) {
    this.#resynced = new Set(changes.resynced);
    for (const path of changes.resyncedProperties) this.#resynced.add(path);
    for (const prim of changes.changedInfoOnly) this.#info.set(prim, []);
    const add = (path: string, field: string) => {
      const fields = this.#info.get(path);
      if (fields) fields.push(field);
      else this.#info.set(path, [field]);
    };
    for (const { prim, field } of changes.primFields) add(prim, field);
    for (const { property, field, metadata } of changes.changedProperties) {
      add(property, metadata === null ? field : `metadata:${metadata}`);
    }
    for (const fields of this.#info.values()) Object.freeze(fields);

    // Resync roots already cover all created and removed prims.
    for (const paths of [this.#resynced, this.#info.keys()]) {
      for (const path of paths) {
        const prim = path.includes(".") ? parent(path) : path;
        this.#affected.add(prim);
        for (let at = prim; at && !this.#subtrees.has(at); at = parent(at)) this.#subtrees.add(at);
      }
    }
  }

  /** Query an absolute prim or property path, including a path that disappeared. */
  impact(path: string): ChangeImpact {
    if (!path.startsWith("/")) throw new TypeError("expected an absolute stage path");
    let resynced = false;
    for (let at = path; at; at = parent(at)) {
      if (this.#resynced.has(at)) {
        resynced = true;
        break;
      }
    }
    const fields = this.#info.get(path);
    const affected = resynced || !!fields || this.#affected.has(path);
    return {
      resynced,
      infoOnly: !!fields,
      affected,
      subtreeAffected: affected || this.#subtrees.has(path),
      fields: fields ?? [],
    };
  }
}

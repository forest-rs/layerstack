// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { LayerstackError, type Changes, type Primvar, type Stage, type Value } from "@forest-rs/layerstack";
import { Dependencies, split, under } from "./dependencies.js";
import { StagehandError } from "./native.js";

/** Invalidation of requested paths, including newly absent or invalid values. */
export interface PrimvarUpdate {
  /** Sorted, once per request, even for simultaneous value and index edits. */
  readonly dirtied: readonly string[];
  /** Namespace and reader edges visited while routing changes. */
  readonly dependencyVisits: number;
}

interface Watch {
  readonly path: string;
  readonly prim: string;
  readonly name: string;
  source: Primvar | null;
}

/**
 * Selected fields independent of the preview. Holds descriptors, never
 * array handles. Feed changes in order, or refresh after a gap. The stage
 * must stay live. No listener is installed.
 */
export class PrimvarIndex {
  readonly #stage: Stage;
  readonly #readings = new Map<string, Watch>();
  readonly #trees = new Map<string, Dependencies<Watch>>();
  readonly #varying = new Set<Watch>();
  #time: number | undefined;

  /** Start at numeric or default time. */
  constructor(stage: Stage, time?: number) {
    this.#stage = stage;
    this.#time = time;
  }

  /** Watch a base name or a full primvar name. Returns the requested
   * property path, even for missing and inherited fields. Idempotent. */
  watch(prim: string, name: string): string {
    const base = name.replace(/^primvars:/, "");
    const path = `${prim}.primvars:${base}`;
    if (this.#readings.has(path)) return path;
    if (this.#stage.layerstack.pathKind(path) !== "property" ||
        base === "indices" || base.endsWith(":indices")) {
      throw new StagehandError("argument.invalid", "watch", `invalid primvar path ${path}`);
    }
    const watch: Watch = { path, prim, name: base, source: null };
    this.#read(watch);
    this.#readings.set(path, watch);
    let tree = this.#trees.get(base);
    if (tree === undefined) this.#trees.set(base, tree = new Dependencies<Watch>());
    tree.add(prim, watch);
    return path;
  }

  /** Stop following a requested path. Prune links with no remaining readers. */
  unwatch(path: string): boolean {
    const watch = this.#readings.get(path);
    if (!watch) return false;
    const tree = this.#trees.get(watch.name)!;
    tree.remove(watch.prim, watch);
    if (!tree.edges) this.#trees.delete(watch.name);
    this.#varying.delete(watch);
    return this.#readings.delete(path);
  }

  /** Current source descriptor, including its declaring prim and interpolation. */
  source(path: string): Primvar | null {
    return this.#readings.get(path)?.source ?? null;
  }

  /** Read the resolved value, expanded through indices. Release numeric
   * arrays when done. Invalid indices throw as for Primvar.flattened. */
  sample(path: string): Value | null {
    return this.source(path)?.flattened(this.#time) ?? null;
  }

  /** Retained namespace links and subscriptions, summed across names. */
  get dependencyEdges(): number {
    let edges = 0;
    for (const tree of this.#trees.values()) edges += tree.edges;
    return edges;
  }

  /** Route resyncs, field edits and changes to indices. */
  applyChanges(changes: Changes): PrimvarUpdate {
    const pending = new Set<Watch>();
    let visits = 0;
    for (const root of changes.resynced) {
      for (const tree of this.#trees.values()) visits += tree.visit(root, (watch) => pending.add(watch));
    }
    const route = (property: string) => {
      const [prim, name] = split(property);
      if (!name.startsWith("primvars:")) return;
      const tree = this.#trees.get(name.slice(9).replace(/:indices$/, ""));
      if (!tree) return;
      visits += tree.visit(prim, (watch) => {
        const source = watch.source?.prim;
        if (source !== undefined && source !== prim && under(source, prim)) return;
        pending.add(watch);
      });
    };
    for (const change of changes.changedProperties) route(change.property);
    for (const property of changes.resyncedProperties) route(property);
    return this.#update(pending, visits);
  }

  /** Resolve all subscriptions again after missing change records. */
  refresh(): PrimvarUpdate {
    return this.#update(this.#readings.values(), 0);
  }

  /** Numeric time changes reach only varying sources. Crossing default
   * time also invalidates single samples. */
  setTime(time: number | undefined): PrimvarUpdate {
    if (time === this.#time) return { dirtied: [], dependencyVisits: 0 };
    const all = time === undefined || this.#time === undefined;
    this.#time = time;
    return all ? this.refresh() : this.#update([...this.#varying], 0);
  }

  #update(pending: Iterable<Watch>, dependencyVisits: number): PrimvarUpdate {
    const dirtied: string[] = [];
    for (const watch of pending) {
      this.#read(watch);
      dirtied.push(watch.path);
    }
    return { dirtied: dirtied.sort(), dependencyVisits };
  }

  #read(watch: Watch): void {
    // UsdGeomPrimvarsAPI::FindPrimvarWithInheritance. Let the schema
    // reader resolve shadowing and blocks, including absent ancestors.
    try {
      watch.source = this.#stage.primvar(watch.prim, watch.name, { inherited: true });
    } catch (error) {
      if (!(error instanceof LayerstackError && error.code === "prim.not_found")) throw error;
      watch.source = null;
    }
    if (watch.source?.mightBeTimeVarying) this.#varying.add(watch);
    else this.#varying.delete(watch);
  }
}

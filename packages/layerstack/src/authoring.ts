// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { lowerEdits } from "./edits.js";
import type { NativeEditBatch } from "./edits.js";
import { LayerstackError } from "./errors.js";
import type { EditReceipt, Stage } from "./stage.js";
import type { Edit, ValueInput } from "./types.js";

/** A single transaction from {@link Stage.edit}. Each append retains its
 * inputs immediately. Dispose without committing to discard the batch. */
export class EditSession implements Disposable {
  readonly #stage: Stage;
  readonly #batch: NativeEditBatch;
  readonly #apply: () => EditReceipt;
  #closed = false;
  #appending = false;

  /** @internal */
  constructor(stage: Stage, batch: NativeEditBatch, apply: () => EditReceipt) {
    this.#stage = stage;
    this.#batch = batch;
    this.#apply = apply;
  }

  #check(): void {
    if (this.#closed) throw new LayerstackError("edit.closed", "edit", "the edit session is closed");
    if (this.#appending) throw new LayerstackError("argument.invalid", "edit", "cannot reenter an append");
  }

  /** Append any plain-data edit accepted by {@link Stage.apply}. */
  add(edit: Edit): void {
    this.#check();
    const ls = this.#stage.layerstack;
    this.#appending = true;
    try {
      ls.call("edit", () => lowerEdits(this.#batch, [edit], "edit", ls));
    } finally {
      this.#appending = false;
    }
  }

  /** Address an existing or pending prim in this session. */
  prim(path: string): PrimEdit {
    this.#check();
    return new PrimEdit(this, path);
  }

  /** Define a prim and any missing ancestors, optionally with a typed schema. */
  definePrim(path: string, typeName?: string): PrimEdit {
    this.add(typeName === undefined ? { type: "definePrim", path } : { type: "definePrim", path, typeName });
    return this.prim(path);
  }

  /** Define a Mesh. */
  defineMesh(path: string): PrimEdit {
    return this.definePrim(path, "Mesh");
  }

  /** Define an Xform. */
  defineXform(path: string): PrimEdit {
    return this.definePrim(path, "Xform");
  }

  /** Set the up axis of the target layer. */
  setUpAxis(axis: "Y" | "Z"): void {
    if (axis !== "Y" && axis !== "Z") throw new LayerstackError("argument.invalid", "edit", "expected Y or Z");
    this.add({ type: "setLayerMetadata", key: "upAxis", value: { type: "token", value: axis } });
  }

  /** Set the positive, finite length of one scene unit in metres. */
  setMetersPerUnit(meters: number): void {
    if (!Number.isFinite(meters) || meters <= 0) {
      throw new LayerstackError("argument.invalid", "edit", "metersPerUnit must be finite and positive");
    }
    this.add({ type: "setLayerMetadata", key: "metersPerUnit", value: { type: "double", value: meters } });
  }

  /** Apply once, closing the session even if the transaction is rejected. */
  commit(): EditReceipt {
    this.#check();
    this.#closed = true;
    try {
      return this.#apply();
    } finally {
      this.#free();
    }
  }

  #free(): void {
    if (!this.#stage.layerstack.trapped()) this.#batch.free();
  }

  /** Discard the pending batch. Safe after commit. */
  release(): void {
    if (this.#closed) return;
    this.#check();
    this.#closed = true;
    this.#free();
  }

  /** Discard on scope exit. */
  [Symbol.dispose](): void {
    this.release();
  }
}

/** A prim path bound to one open {@link EditSession}. */
export class PrimEdit {
  readonly #session: EditSession;
  /** Absolute prim path in stage space. */
  readonly path: string;

  /** @internal */
  constructor(session: EditSession, path: string) {
    this.#session = session;
    this.path = path;
  }

  /** Set this top-level prim as the default prim. */
  makeDefault(): void {
    this.#session.add({ type: "setDefaultPrim", path: this.path });
  }

  /** Add an external reference. Omit the target to follow the asset's default prim. */
  addReference(asset: string, target?: string): void {
    this.#arc("addReference", asset, target);
  }

  /** Add an external payload, subject to the stage's load rules. */
  addPayload(asset: string, target?: string): void {
    this.#arc("addPayload", asset, target);
  }

  #arc(type: "addReference" | "addPayload", asset: string, target?: string): void {
    if (!asset) throw new LayerstackError("argument.invalid", "edit", "expected an external asset");
    this.#session.add({ type, path: this.path, asset, ...(target ? { primPath: target } : {}) });
  }

  /** Select a variant. Pass null to clear the selection on this layer. */
  setVariantSelection(set: string, variant: string | null): void {
    this.#session.add({ type: "setVariantSelection", path: this.path, set, variant });
  }

  /** Set the unsuffixed translate op while retaining the surrounding stack. */
  translate(x: number, y: number, z: number, time?: number): void {
    this.#session.add({ type: "setTranslateOp", path: this.path, value: [x, y, z], ...(time === undefined ? {} : { time }) });
  }

  /** Write a declared attribute by name, optionally at a stage time code. */
  set(name: string, value: ValueInput, time?: number): void {
    this.#session.add({ type: "setValue", path: `${this.path}.${name}`, value, ...(time === undefined ? {} : { time }) });
  }

  /** Apply a registered API schema, with an instance for multiple-apply schemas. */
  applyAPI(schema: string, instance?: string): void {
    this.#session.add({ type: "applyAPI", path: this.path, schema, ...(instance === undefined ? {} : { instance }) });
  }

  /** Replace the explicit targets of a relationship. */
  setTargets(name: string, ...targets: string[]): void {
    this.#session.add({ type: "setTargets", path: `${this.path}.${name}`, targets });
  }
}

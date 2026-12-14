// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { createBindings } from "../wasm/layerstack_stagehand.js";

/** A failure with a stable `code`. Its message names the operation. */
export class StagehandError extends Error {
  /** A load, ABI, trap, argument, plan or disposed-handle error. */
  readonly code:
    | "module.load"
    | "module.abi"
    | "module.trapped"
    | "module.out_of_memory"
    | "argument.invalid"
    | "plan.mismatch"
    | "draw_list.disposed"
    | "mesh.disposed";

  /** @internal */
  constructor(code: StagehandError["code"], operation: string, message: string, options?: ErrorOptions) {
    super(`${operation}: ${message}`, options);
    this.name = "StagehandError";
    this.code = code;
  }
}

type TrapCause = "outOfMemory" | "panic" | "unknown";
type Trap = { error: WebAssembly.RuntimeError; cause: TrapCause };
function trapError(operation: string, failure: Trap): StagehandError {
  const outOfMemory = failure.cause === "outOfMemory";
  const code = outOfMemory ? "module.out_of_memory" : "module.trapped";
  const reason = outOfMemory ? "ran out of memory" : failure.cause === "panic" ? "panicked" : "trapped";
  return new StagehandError(code, operation, `the Stagehand module ${reason}. Call loadStagehand() for a fresh instance`, {
    cause: failure.error,
  });
}

/** A module and its handles share one failure state for their entire lifetime. */
export class Runtime {
  readonly bindings = createBindings();
  #trap: Trap | null = null;

  trapped(): boolean {
    return this.#trap !== null;
  }

  trapCause(): TrapCause {
    return this.#trap?.cause ?? "unknown";
  }

  /** Runs an operation against the module and translates native failures. */
  call<T>(code: "argument.invalid" | "plan.mismatch", operation: string, body: () => T): T {
    if (this.#trap !== null) throw trapError(operation, this.#trap);
    try {
      return body();
    } catch (error) {
      if (error instanceof WebAssembly.RuntimeError) {
        const cause = this.bindings.trapCause();
        this.#trap = { error, cause: cause === 2 ? "outOfMemory" : cause === 1 ? "panic" : "unknown" };
        throw trapError(operation, this.#trap);
      }
      if (typeof error === "string") {
        const text = error.startsWith(`${operation}: `) ? error.slice(operation.length + 2) : error;
        throw new StagehandError(code, operation, text);
      }
      throw error;
    }
  }

  /** Drops the native resource while its module can still run. */
  free(native: { free(): void } | null): void {
    if (native !== null && this.#trap === null) this.call("argument.invalid", "dispose", () => native.free());
  }
}

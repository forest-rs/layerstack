// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import { ABI, Layerstack, LayerstackError, PACKAGE_VERSION } from "../dist/embedded.js";
import { loadLayerstack } from "../dist/index.js";
import type { Changes, ErrorCode, Explanation, HostErrorCode, Stage, TerminalSource, UnresolvedAsset } from "../dist/index.js";
import { createBindings } from "../wasm/layerstack.js";
import type { EditBatch, Stage as GeneratedStage } from "../wasm/layerstack.js";
import { bytes } from "./fixtures.ts";

const glue = createBindings();
const { memory } = await glue.init({ module_or_path: readFileSync(new URL("../wasm/layerstack_bg.wasm", import.meta.url)) });
const nativeModule = { ...glue, memory };
const layerstack = new Layerstack(nativeModule);

function openScene(): Stage {
  return layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
}

// A same-module native consumer. Passing the callback's inferred NativeStage
// here also checks the published declarations against the actual generated
// class, without an assertion or access to the wrapper's internal methods.
function publish(native: GeneratedStage, layer: bigint, path: string): void {
  using batch = new nativeModule.EditBatch();
  batch.definePrim(path, "def", "Xform");
  using receipt = native.apply(layer, batch);
}

// A native transaction the extension makes, with no receipt kept.
function commit(native: GeneratedStage, layer: bigint, fill: (batch: EditBatch) => void): void {
  using batch = new nativeModule.EditBatch();
  fill(batch);
  using receipt = native.apply(layer, batch);
}

function setSize(native: GeneratedStage, layer: bigint, size: number): void {
  commit(native, layer, (batch) => batch.setValue("/Ball.size", null, batch.valueNumbers("double", new Float64Array([size]))));
}

function size(stage: Stage): unknown {
  const value = stage.attribute("/Ball.size")?.get();
  return value?.kind === "scalar" ? value.value : value;
}

describe("same-module native extensions", () => {
  it("accepts a matching release without a recorded source revision", () => {
    const sdk = new Layerstack({ ...nativeModule, nativeVersion: () => [PACKAGE_VERSION, "unknown", ABI] });
    assert.equal(sdk.version.crate, PACKAGE_VERSION);
    assert.equal(sdk.version.abi, ABI);
    assert.equal(sdk.version.revision, "unknown");
  });

  it("accepts 0.1.1 records while returning the richer query types", () => {
    const explanation: Explanation = { value: null, source: "default", samples: null, opinions: [] };
    const terminal: TerminalSource = { shader: null, context: null, sources: [] };
    using stage = layerstack.open({
      identifier: "shading.usda",
      bytes: readFileSync(new URL("../../../bindings/tests/shading.usda", import.meta.url)),
    });
    const seed: boolean | null = stage.attribute("/Glaze/Graph/Surface.inputs:roughness")!.explain()!.seededByFallback;
    const issues = stage.material("/Glaze")!.surface().issues;
    assert.equal(typeof seed, "boolean");
    assert.equal(issues.length, 0);
    assert.equal(explanation.source, "default");
    assert.deepEqual(terminal.sources, []);
  });

  it("links the clock imports of the published ABI 11 binaries", async () => {
    // Exercise the real import table without checking in older Wasm binaries.
    const wasm = readFileSync(new URL("../wasm/layerstack_bg.wasm", import.meta.url));
    const clock = WebAssembly.Module.imports(new WebAssembly.Module(wasm))
      .find(({ name }) => name.startsWith("__wbg_now_"))!;
    const offset = wasm.indexOf(clock.name);
    assert.ok(offset >= 0);
    for (const name of [
      "__wbg_now_14184127c75610f1",
      "__wbg_now_cbffcb85309a0312",
      "__wbg_now_879efc111eb5d039",
    ]) {
      assert.equal(name.length, clock.name.length);
      wasm.write(name, offset);
      const bindings = createBindings();
      const { memory } = await bindings.init({ module_or_path: wasm });
      const sdk = await loadLayerstack({ ...bindings, memory });
      using stage = sdk.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
      assert.ok(stage.prim("/Ball"));
    }
  });

  it("navigates an older ABI 11 module and diagnoses missing capabilities", async () => {
    const legacy = createBindings();
    const { memory } = await legacy.init({ module_or_path: readFileSync(new URL("../wasm/layerstack_bg.wasm", import.meta.url)) });
    const prototype = legacy.Stage.prototype;
    for (const key of ["defaultPrim", "primPaths", "childPrims", "attributeConnections", "inspectWorldBounds", "statusWithMessages"]) {
      Reflect.deleteProperty(prototype, key);
    }
    Reflect.deleteProperty(legacy.EditBatch.prototype, "setPrimvar");
    const { primvar, primvars } = prototype;
    prototype.primvar = function (...args) { return primvar.apply(this, args)?.slice(0, 8) ?? null; };
    prototype.primvars = function (...args) {
      return primvars.apply(this, args).map((row: unknown[]) => row.slice(0, 8));
    };
    const sdk = await loadLayerstack({ ...legacy, memory });
    using stage = sdk.open({
      identifier: "navigation.usda",
      bytes: readFileSync(new URL("../../../bindings/tests/navigation.usda", import.meta.url)),
    });
    using missing = sdk.open({
      identifier: "root.usda",
      bytes: new TextEncoder().encode('#usda 1.0\ndef "P" (references = @missing.usda@) {}\n'),
    });
    await missing.resolve({ fetch: async () => null });
    const { anchor, assetPath, usedBy, identifier, reason, prims } = missing.status().unresolved[0]!;
    const old: UnresolvedAsset = { anchor, assetPath, usedBy, identifier, reason, prims };
    const message: string | null = missing.status().unresolved[0]!.message;
    assert.equal(old.reason, "io.not_found");
    assert.equal(message, null);
    const rows = missing.withNative("legacy.status", (native) => native.status());
    assert.ok(Array.isArray(rows));
    assert.equal(rows[2][0].length, 6);
    const set = stage.defaultPrim()!;
    assert.equal(set.path, "/Set");
    assert.deepEqual(set.childPrims().map(child => child.name), ["Animated", "Plate"]);
    assert.deepEqual(stage.primPaths(), ["/Set", "/Set/Animated", "/Set/Plate"]);
    assert.deepEqual(stage.primPaths({ includeAll: true }), ["/Set", ...set.children()]);
    assert.deepEqual(stage.primPaths({ isA: "Mesh" }), ["/Set/Plate"]);
    assert.throws(() => stage.primPaths({ instanceProxies: true }), { code: "module.abi" });
    assert.throws(() => set.childPrims({ instanceProxies: true }), { code: "module.abi" });
    assert.throws(() => set.attribute("signal")!.connections(), { code: "module.abi" });
    assert.throws(() => stage.inspectWorldBounds(["/Set"]), { code: "module.abi" });
    assert.throws(() => stage.apply([{
      type: "setPrimvar", path: "/Set/Plate", name: "mass", interpolation: "constant",
      value: { type: "float", value: 2 },
    }]), { code: "module.abi", edit: 0 });
    using mesh = sdk.open({ identifier: "mesh.usda",
      bytes: readFileSync(new URL("../../../layerstack_conformance/fixtures/primvar_behavior.usda", import.meta.url)),
    });
    assert.equal(mesh.defaultPrim(), null);
    const path = "/Root/Group/Mesh";
    assert.equal(mesh.primvar(path, "packed")!.unauthoredValuesIndex, 1);
    assert.equal(mesh.primvars(path).find(p => p.name === "scalar")!.unauthoredValuesIndex, -1);
  });

  it("reads earlier ABI 11 terminal and explanation records", async () => {
    const legacy = createBindings();
    const { memory } = await legacy.init({ module_or_path: readFileSync(new URL("../wasm/layerstack_bg.wasm", import.meta.url)) });
    const prototype = legacy.Stage.prototype;
    const { materialTerminal, explain } = prototype;
    prototype.materialTerminal = function (...args) {
      return materialTerminal.apply(this, args).slice(0, 3);
    };
    prototype.explain = function (...args) {
      return explain.apply(this, args)?.slice(0, 5) ?? null;
    };
    const sdk = await loadLayerstack({ ...legacy, memory });
    using stage = sdk.open({
      identifier: "legacy.usda",
      bytes: readFileSync(new URL("../../../bindings/tests/shading.usda", import.meta.url)),
    });
    const surface = stage.material("/Glaze")!.surface();
    assert.equal(surface.shader, "/Glaze/Graph/Surface");
    assert.deepEqual(surface.issues, []);
    const why = stage.attribute("/Glaze/Graph/Surface.inputs:roughness")!.explain()!;
    assert.equal(why.source, "default");
    assert.equal(why.seededByFallback, null);
  });

  it("opens with explicit native provenance and validates JavaScript callers", () => {
    const forwarded: boolean[] = [];
    const module = new Layerstack({
      ...nativeModule,
      Stage: {
        open(...args: Parameters<typeof nativeModule.Stage.open>) {
          forwarded.push(args[7]);
          return nativeModule.Stage.open(...args);
        },
      },
    });
    for (const provenance of [undefined, false, true]) {
      using stage = module.open(
        { identifier: "scene.usda", bytes: bytes("scene.usda") },
        provenance === undefined ? {} : { provenance },
      );
      assert.ok(stage.attribute("/Ball.size")?.explain());
    }
    assert.deepEqual(forwarded, [false, false, true]);
    for (const provenance of [false, true]) {
      using stage = module.open({ identifier: "scene.usda", bytes: bytes("scene.usda") }, { provenance });
      assert.equal(stage.provenance, provenance);
    }
    using plain = openScene();
    assert.equal(plain.provenance, false);
    for (const provenance of [null, 0, 1, "true", {}]) {
      assert.throws(
        () => Reflect.apply(layerstack.open, layerstack, [
          { identifier: "scene.usda", bytes: bytes("scene.usda") }, { provenance },
        ]),
        (error: unknown) => error instanceof LayerstackError &&
          error.code === "argument.invalid" && error.operation === "open",
      );
    }
  });

  it("borrows the real stage and returns an extension result", () => {
    using stage = openScene();
    assert.deepEqual(
      stage.withNative("extension.inspect", (native) => native.children("/Garden")),
      stage.children("/Garden"),
    );
    assert.equal(stage.withNative("extension.scalar", () => 17), 17);
    assert.deepEqual(stage.withNative("extension.data", () => ({ then: "ordinary data" })), {
      then: "ordinary data",
    });
  });

  it("delivers a native edit before returning and leaves read-only calls quiet", () => {
    using stage = openScene();
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    stage.withNative("extension.publish", (native) => publish(native, stage.root.id, "/Extension"));
    assert.equal(stage.prim("/Extension")?.typeName, "Xform");
    assert.deepEqual(heard.map((changes) => changes.created), [["/Extension"]]);
    stage.withNative("extension.inspect", (native) => native.prim("/Extension"));
    assert.equal(heard.length, 1);
  });

  it("flushes committed edits on failure and preserves the callback error", () => {
    using stage = openScene();
    const heard: Changes[] = [];
    const reported: unknown[] = [];
    const host = globalThis as { reportError?: ((error: unknown) => void) | undefined };
    const saved = host.reportError;
    host.reportError = (error) => reported.push(error);
    const original = new Error("extension failed after publishing");
    try {
      stage.onChange(() => {
        throw new Error("listener failed too");
      });
      stage.onChange((changes) => heard.push(changes));
      assert.throws(
        () => stage.withNative("extension.publish", (native) => {
          publish(native, stage.root.id, "/Committed");
          throw original;
        }),
        (error) => error === original,
      );
      assert.equal(stage.prim("/Committed")?.typeName, "Xform");
      assert.deepEqual(heard.map((changes) => changes.created), [["/Committed"]]);
      assert.equal(reported.length, 1);
      assert.ok(reported[0] instanceof LayerstackError);
      assert.equal(reported[0].code, "listener.failed");
    } finally {
      host.reportError = saved;
    }
  });

  it("dispatches a listener's own native extension after the current changes", () => {
    using stage = openScene();
    const heard: (readonly string[])[] = [];
    stage.onChange((changes) => {
      heard.push(changes.created);
      if (changes.created.includes("/Outer")) {
        stage.withNative("extension.inner", (native) => publish(native, stage.root.id, "/Inner"));
      }
    });
    stage.withNative("extension.outer", (native) => publish(native, stage.root.id, "/Outer"));
    assert.deepEqual(heard, [["/Outer"], ["/Inner"]]);
  });

  it("keeps the callback failure primary when change reporting also throws", () => {
    using stage = openScene();
    const host = globalThis as { reportError?: ((error: unknown) => void) | undefined };
    const saved = host.reportError;
    const original = new Error("extension failed after its edit");
    host.reportError = () => { throw new Error("reporting failed too"); };
    try {
      stage.onChange(() => { throw new Error("listener failed"); });
      assert.throws(
        () => stage.withNative("extension.publish", (native) => {
          publish(native, stage.root.id, "/StillCommitted");
          throw original;
        }),
        (error) => error === original,
      );
      assert.equal(stage.prim("/StillCommitted")?.typeName, "Xform");
    } finally {
      host.reportError = saved;
    }
  });

  it("refuses async results while retaining and reporting edits already committed", () => {
    using stage = openScene();
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    assert.throws(
      () => stage.withNative("extension.async", async (native) => {
        publish(native, stage.root.id, "/BeforePromise");
      }),
      (error) => error instanceof LayerstackError && error.code === "argument.invalid" && error.operation === "extension.async",
    );
    assert.deepEqual(heard.map((changes) => changes.created), [["/BeforePromise"]]);
    assert.equal(stage.prim("/BeforePromise")?.typeName, "Xform");
    assert.throws(
      () => stage.withNative("extension.thenable", () => ({ then() {} })),
      (error) => error instanceof LayerstackError && error.code === "argument.invalid",
    );
  });

  it("checks disposed stages before invoking the extension", () => {
    const stage = openScene();
    stage.free();
    assert.throws(
      () => stage.withNative("extension.closed", () => assert.fail("must not run")),
      (error) => error instanceof LayerstackError && error.code === "stage.disposed" && error.operation === "extension.closed",
    );
  });

  it("retains the extension operation and path on native refusals", () => {
    using stage = openScene();
    assert.throws(
      () => stage.withNative("extension.inspect", (native) => native.children("not-absolute")),
      (error) => error instanceof LayerstackError && error.code === "path.invalid" && error.operation === "extension.inspect" && error.path === "not-absolute",
    );
    assert.equal(stage.prim("/Ball")?.typeName, "Sphere", "a refusal does not poison the module");
  });

  it("requires an operation name and a callback", () => {
    using stage = openScene();
    for (const arguments_ of [["", () => undefined], ["extension.invalid", null]]) {
      assert.throws(
        () => Reflect.apply(stage.withNative, stage, arguments_),
        (error) => error instanceof LayerstackError && error.code === "argument.invalid" && error.operation === "withNative",
      );
    }
  });

  it("preserves the extension operation when a trap prevents change draining", () => {
    // This separate wrapper shares the real module but isolates the wrapper's
    // poisoned state. The synthetic trap exercises translation without trapping
    // the native instance used by the rest of this package's tests; the module
    // says it was a panic, as a real one would.
    const module = new Layerstack({ ...nativeModule, trapCause: () => 1 });
    using stage = module.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
    const trap = new WebAssembly.RuntimeError("extension trapped");
    assert.throws(
      () => stage.withNative("extension.trap", () => { throw trap; }),
      (error) => error instanceof LayerstackError && error.code === "module.trapped" && error.operation === "extension.trap" && error.cause === trap,
    );
    assert.throws(
      () => stage.status(),
      (error) => error instanceof LayerstackError && error.code === "module.trapped",
    );
  });

  it("reports a trap the module says an allocation caused as out of memory, then on every call", () => {
    // The module's own `trapCause` reads 0 until it really traps; this one
    // says the allocator failed.
    const module = new Layerstack({ ...nativeModule, trapCause: () => 2 });
    using stage = module.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
    const trap = new WebAssembly.RuntimeError("unreachable");
    assert.throws(
      () => stage.withNative("extension.grow", () => { throw trap; }),
      (error) =>
        error instanceof LayerstackError &&
        error.code === "module.out_of_memory" &&
        error.operation === "extension.grow" &&
        error.cause === trap &&
        /ran out of memory/.test(error.message),
    );
    assert.throws(
      () => stage.status(),
      (error) => error instanceof LayerstackError && error.code === "module.out_of_memory" && error.operation === "status",
    );
  });
});

describe("undo across native transactions", () => {
  it("undoes a user edit around native content elsewhere, and redoes it", () => {
    using stage = openScene();
    const receipt = stage.apply([{ type: "setValue", path: "/Ball.size", value: { type: "double", value: 3 } }]);
    stage.withNative("extension.publish", (native) => publish(native, stage.root.id, "/Derived"));
    using redo = receipt.undo();
    assert.equal(size(stage), 2);
    using again = redo.undo();
    assert.equal(size(stage), 3);
    assert.equal(stage.prim("/Derived")?.typeName, "Xform", "undo leaves native content alone");
  });

  it("refuses an undo over a spec native code changed, until it is put back", () => {
    using stage = openScene();
    const define = stage.apply([{ type: "definePrim", path: "/Thing", typeName: "Xform" }]);
    stage.withNative("extension.publish", (native) => publish(native, stage.root.id, "/Thing/Derived"));
    assert.throws(
      () => define.undo(),
      (error) => error instanceof LayerstackError && error.code === "edit.stale" && error.operation === "undo",
    );
    assert.equal(stage.prim("/Thing/Derived")?.typeName, "Xform", "a refused undo changes nothing");
    stage.withNative("extension.unpublish", (native) =>
      commit(native, stage.root.id, (batch) => batch.removePrim("/Thing/Derived")),
    );
    using redo = define.undo();
    assert.equal(stage.prim("/Thing"), null);

    const set = stage.apply([{ type: "setValue", path: "/Ball.size", value: { type: "double", value: 3 } }]);
    stage.withNative("extension.set", (native) => setSize(native, stage.root.id, 7));
    assert.throws(() => set.undo(), (error) => error instanceof LayerstackError && error.code === "edit.stale");
    assert.equal(size(stage), 7);
    stage.withNative("extension.set", (native) => setSize(native, stage.root.id, 3));
    using back = set.undo();
    assert.equal(size(stage), 2);
  });

  it("keeps undo free of native content in another layer", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") }, { editLayer: "session" });
    const session = stage.editLayer;
    assert.ok(session !== null && session !== stage.root);
    const define = stage.apply([{ type: "definePrim", path: "/Thing", typeName: "Xform" }], stage.root);
    stage.withNative("extension.publish", (native) => publish(native, session.id, "/Thing/Derived"));
    using redo = define.undo();
    assert.equal(stage.prim("/Thing")?.defined, false, "only the session's derived opinion is left");
    using again = redo.undo();
    assert.equal(stage.prim("/Thing")?.typeName, "Xform");
    assert.equal(stage.prim("/Thing/Derived")?.typeName, "Xform");
    assert.equal(stage.isDirty(session), true);
    assert.deepEqual(
      stage.save().written.map((layer) => layer.identifier),
      ["scene.usda"],
      "saving never writes the derived layer",
    );
    assert.equal(stage.isDirty(session), true);
  });

  it("throws a native error with the host's own code", () => {
    using stage = openScene();
    // The record a `layerstack_wasm::Error` the host's Rust returns is thrown as.
    const record = ["domain.failed", "the inspection failed", null, "/Ball", null];
    assert.throws(
      () =>
        stage.withNative("domain.inspect", () => {
          throw record;
        }),
      (error: unknown) => {
        assert.ok(error instanceof LayerstackError);
        const code: ErrorCode | HostErrorCode = error.code;
        assert.equal(code, "domain.failed");
        assert.equal(error.operation, "domain.inspect");
        assert.equal(error.path, "/Ball");
        return true;
      },
    );
  });
});

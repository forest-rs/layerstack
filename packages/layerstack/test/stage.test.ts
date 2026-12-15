// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import { ABI, ArrayHandle, LayerstackError, loadLayerstack } from "../dist/index.js";
import type { Layerstack, Stage } from "../dist/index.js";
import type { NativeModule } from "../dist/native.js";
import { bytes, mockSource, scene, usdz } from "./fixtures.ts";

const layerstack: Layerstack = await loadLayerstack();

function openScene(): Stage {
  return layerstack.open({ identifier: "scene.usda", bytes: bytes("scene.usda") });
}

/** Runs `f` and returns the `LayerstackError` it throws. */
async function failure(f: () => unknown): Promise<LayerstackError> {
  try {
    await f();
  } catch (error) {
    assert.ok(error instanceof LayerstackError, `expected a LayerstackError, got ${String(error)}`);
    return error;
  }
  assert.fail("expected a LayerstackError");
}

describe("loading the module", () => {
  it("reports its versions and is one instance", async () => {
    assert.equal(layerstack.version.abi, ABI);
    const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")) as { version: string };
    assert.equal(layerstack.version.package, version);
    assert.equal(layerstack.version.crate, version, "the package and the crate are released together");
    assert.equal(await loadLayerstack(), layerstack);
  });

  it("imports no Node built-in, so a browser bundle resolves nothing extra", () => {
    for (const file of ["index.js", "embedded.js", "assets.js", "stage.js", "arrays.js", "edits.js", "errors.js", "schemas.js", "skinning.js"]) {
      const source = readFileSync(new URL(`../dist/${file}`, import.meta.url), "utf8");
      assert.doesNotMatch(source, /\bimport\s*\(|from\s+["']node:/, file);
    }
  });

  it("refuses a module of another ABI", async () => {
    const foreign: NativeModule = {
      Stage: { open: () => assert.fail("never opened") },
      EditBatch: class {} as unknown as NativeModule["EditBatch"],
      ShaderNodeRegistry: class {} as unknown as NativeModule["ShaderNodeRegistry"],
      nativeVersion: () => ["9.9.9", "other", ABI + 1],
      pathKind: () => assert.fail("never classified"),
      skinPoints: () => assert.fail("never skinned"),
      skinNormals: () => assert.fail("never skinned"),
      skinTransform: () => assert.fail("never skinned"),
      blackbodyTemperatureRgb: () => assert.fail("never asked"),
      trapCause: () => assert.fail("never trapped"),
      valueTypes: () => assert.fail("never asked"),
      materialxAuthoringSignatures: () => assert.fail("never asked"),
      materialxDocumentShaderNodes: () => assert.fail("never asked"),
    };
    const error = await failure(() => loadLayerstack(foreign));
    assert.equal(error.code, "module.abi");
    assert.equal(error.operation, "loadLayerstack");
  });
});

describe("scene navigation", () => {
  it("distinguishes default and all children, forwarding and connected attributes", () => {
    using stage = layerstack.open({
      identifier: "navigation.usda",
      bytes: readFileSync(new URL("../../../bindings/tests/navigation.usda", import.meta.url)),
    });
    const root = stage.pseudoRoot();
    assert.equal(root.parent(), null);
    const set = stage.defaultPrim()!;
    assert.equal(set.parent()!.path, root.path);
    const children = set.childPrims();
    assert.deepEqual(children.map(p => p.name), ["Animated", "Plate"]);
    assert.deepEqual(set.childPrims({ includeAll: true }).map(p => p.name),
      ["Animated", "Base", "Undeclared", "Off", "Plate"]);
    assert.ok(children[0]!.isA("Cube"));
    assert.deepEqual(children[0]!.attribute("size")!.timeSamples(), [-0.5, 1.5]);
    assert.deepEqual(set.attribute("signal")!.connections(), ["/Set.source"]);
    assert.deepEqual(set.relationship("focus")!.forwardedTargets(), ["/Set/Animated"]);
    using empty = layerstack.create("empty.usda");
    assert.equal(empty.defaultPrim(), null);
  });
});

describe("opening with only the root", () => {
  it("composes what it has and lists the rest as unavailable", () => {
    using stage = openScene();
    const unavailable = stage.unavailable();
    assert.deepEqual(
      unavailable.map((need) => [need.identifier, need.assetPath, need.usedBy, need.prims]),
      [
        ["parts/ball.usda", "./parts/ball.usda", "reference", ["/Ball"]],
        ["sub.usda", "./sub.usda", "sublayer", ["/"]],
      ],
    );
    assert.ok(unavailable.every((need) => need.anchor === stage.root));
    assert.equal(stage.root.identifier, "scene.usda");
    assert.equal(stage.root.format, "usda");
    const ball = stage.prim("/Ball");
    assert.equal(ball?.typeName, "Sphere");
    assert.equal(ball?.specifier, "def");
    const status = stage.status();
    assert.equal(status.complete, false);
    assert.equal(status.unavailable.length, 2);
    assert.deepEqual(status.compositionErrors, []);
  });

  it("reads prims, children and attributes", () => {
    using stage = openScene();
    assert.deepEqual(stage.children("/"), ["/Base", "/Ball", "/Garden"]);
    assert.deepEqual(stage.children("/Garden"), ["/Garden/Moss", "/Garden/Fern"]);
    assert.equal(stage.prim("/Garden/Fern")?.active, false);
    assert.equal(stage.prim("/Base")?.abstract, true);
    assert.equal(stage.prim("/Nothing"), null);
    const ball = stage.prim("/Ball");
    assert.ok(ball?.attributeNames().includes("size"));
    // A schema fallback answers before anything authors the radius.
    const radius = ball?.attribute("radius");
    assert.equal(radius?.custom, false);
    assert.deepEqual(radius?.get(), { kind: "scalar", type: "double", value: 1 });
    assert.equal(radius?.explain()?.source, "fallback");
  });
});

describe("the resolve loop", () => {
  it("fetches in rounds until nothing is unavailable", async () => {
    using stage = openScene();
    const source = mockSource(scene);
    const result = await stage.resolve(source);
    assert.equal(result.rounds, 2, "the referenced layer wants its own reference");
    assert.deepEqual(source.asked, ["parts/ball.usda", "sub.usda", "parts/trim.usda"]);
    assert.equal(result.fetched, 3);
    assert.deepEqual(
      result.loaded.map((layer) => layer.identifier),
      ["parts/ball.usda", "sub.usda", "parts/trim.usda"],
    );
    assert.deepEqual(result.failures, []);
    assert.equal(stage.status().complete, true);
    assert.deepEqual(stage.attribute("/Ball.tag")?.get(), { kind: "scalar", type: "token", value: "trim" });
    assert.deepEqual(stage.attribute("/Ball.radius")?.get(), { kind: "scalar", type: "double", value: 0.5 });
  });

  it("reads every layer of a source the round wants from one supply", async () => {
    const root =
      '#usda 1.0\ndef "Low" (\n    prepend references = @./part.usda@</Part>\n) {\n}\n' +
      'def "High" (\n    prepend references = @./part.usda:SDF_FORMAT_ARGS:lod=high@</Part>\n) {\n}\n';
    using stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(root) });
    const source = mockSource({ "part.usda": '#usda 1.0\ndef "Part" {\n    double size = 3\n}\n' });
    const result = await stage.resolve(source);
    // The bytes are freed once the round's reads are done, not between
    // the two layers.
    assert.deepEqual(source.asked, ["part.usda"]);
    assert.equal(result.fetched, 1);
    assert.equal(stage.status().complete, true);
    assert.deepEqual(stage.attribute("/High.size")?.get(), { kind: "scalar", type: "double", value: 3 });
    assert.deepEqual(stage.attribute("/Low.size")?.get(), { kind: "scalar", type: "double", value: 3 });
  });

  it("can be driven by hand: unavailable, supply, loadSupplied", () => {
    using stage = openScene();
    for (const need of stage.unavailable()) stage.supply(need.identifier, bytes(need.identifier));
    const first = stage.loadSupplied();
    assert.deepEqual(
      first.loaded.map((layer) => layer.identifier),
      ["parts/ball.usda", "sub.usda"],
    );
    assert.deepEqual(
      stage.unavailable().map((need) => need.identifier),
      ["parts/trim.usda"],
    );
    assert.ok(layerstack.transfer().bytesIn > 0);
  });

  it("reports each layer it read and the composition after, on performance.now()'s timeline", () => {
    using stage = openScene();
    for (const need of stage.unavailable()) stage.supply(need.identifier, bytes(need.identifier));
    const before = performance.now();
    const { loaded, reads, compositions } = stage.loadSupplied();
    const after = performance.now();
    // One read per layer kept (`loaded` is in id order), with its bytes
    // and prims.
    const byIdentifier = (a: readonly unknown[], b: readonly unknown[]) => String(a[0]).localeCompare(String(b[0]));
    assert.deepEqual(
      reads.map((read) => [read.identifier, read.layer, read.bytes, read.prims > 0]).sort(byIdentifier),
      loaded.map((layer) => [layer.identifier, layer, bytes(layer.identifier!).byteLength, true]).sort(byIdentifier),
    );
    // In the order the reads began, each inside the call, its own time
    // within its span; then the composition after the last read.
    let previous = before;
    for (const read of reads) {
      const time = read.time;
      assert.ok(time !== null, "the module times its reads");
      assert.ok(previous <= time.start && time.start <= time.end && time.end <= after);
      assert.ok(time.own >= 0 && time.own <= time.end - time.start + 1e-6);
      previous = time.start;
    }
    assert.ok(compositions.length >= 1);
    assert.equal(compositions[0]!.layers, loaded.length);
    const composed = compositions[0]!.time!;
    assert.ok(Math.max(...reads.map((read) => read.time!.end)) <= composed.start && composed.end <= after);
  });

  it("reads round after round without composing, and composes once", () => {
    using stage = openScene();
    let compositions = 0;
    stage.onChange(() => {
      compositions += 1;
    });
    for (const need of stage.unavailable()) stage.supply(need.identifier, bytes(need.identifier));
    const first = stage.readSupplied();
    assert.deepEqual(
      first.loaded.map((layer) => layer.identifier),
      ["parts/ball.usda", "sub.usda"],
    );
    assert.equal(first.reads.length, 2);
    assert.deepEqual(first.compositions, [], "reading composes nothing");
    // The layer read asks for its own reference before the stage composes it.
    const [trim, ...rest] = stage.unavailable();
    assert.deepEqual(rest, []);
    assert.equal(trim?.identifier, "parts/trim.usda");
    assert.equal(trim?.usedBy, "reference");
    assert.deepEqual(trim?.prims, []);
    assert.equal(stage.attribute("/Ball.radius")?.authored, false, "the stage is as the open composed it");
    stage.supply("parts/trim.usda", bytes("parts/trim.usda"));
    assert.deepEqual(
      stage.readSupplied().loaded.map((layer) => layer.identifier),
      ["parts/trim.usda"],
    );
    assert.deepEqual(stage.unavailable(), []);
    assert.equal(compositions, 0);
    const composed = stage.loadSupplied();
    assert.deepEqual(composed.loaded, []);
    assert.deepEqual(composed.reads, []);
    assert.deepEqual(
      composed.compositions.map((composition) => composition.layers),
      [3],
      "one composition, of the three layers read",
    );
    assert.equal(compositions, 1);
    assert.deepEqual(stage.attribute("/Ball.radius")?.get(), { kind: "scalar", type: "double", value: 0.5 });
    assert.equal(stage.status().complete, true);
  });

  it("resolves in rounds that compose once", async () => {
    using stage = openScene();
    let compositions = 0;
    stage.onChange(() => {
      compositions += 1;
    });
    const result = await stage.resolve(mockSource(scene));
    assert.equal(result.rounds, 2);
    assert.equal(compositions, 1);
    assert.deepEqual(
      result.reads.map((read) => read.identifier).sort(),
      result.loaded.map((layer) => layer.identifier).sort(),
    );
    assert.deepEqual(
      result.compositions.map((composition) => composition.layers),
      [result.loaded.length],
    );
    assert.equal(stage.status().complete, true);
  });

  it("keeps a confirmed-absent asset unresolved, with composition codes", async () => {
    using stage = openScene();
    const result = await stage.resolve(mockSource({ ...scene, "sub.usda": null, "parts/ball.usda": null }));
    assert.deepEqual(
      result.failures.map((failure) => [failure.assetPath, failure.code]).sort(),
      [
        ["./parts/ball.usda", "io.not_found"],
        ["./sub.usda", "io.not_found"],
      ],
    );
    const status = stage.status();
    assert.deepEqual(status.unavailable, []);
    assert.deepEqual(
      status.unresolved.map((asset) => [asset.assetPath, asset.usedBy, asset.identifier, asset.reason]).sort(),
      [
        ["./parts/ball.usda", "reference", "parts/ball.usda", "io.not_found"],
        ["./sub.usda", "sublayer", "sub.usda", "io.not_found"],
      ],
    );
    const codes = status.compositionErrors.map((issue) => issue.code).sort();
    assert.deepEqual(codes, ["composition.unresolved_asset", "composition.unresolved_sublayer"]);
    assert.equal(status.compositionErrors.find((issue) => issue.code === "composition.unresolved_asset")?.prim, "/Ball");
    assert.equal(status.complete, false);
  });

  it("fails with resolve.fetch naming the identifier, keeping what arrived", async () => {
    using stage = openScene();
    const files: Record<string, string> = { ...scene };
    delete files["sub.usda"];
    const error = await failure(() => stage.resolve(mockSource(files)));
    assert.equal(error.code, "resolve.fetch");
    assert.equal(error.identifier, "sub.usda");
    assert.ok(error.cause instanceof Error && error.message.includes(error.cause.message));
    assert.ok(error.cause instanceof Error);
    assert.ok(stage.layers().some((layer) => layer.identifier === "parts/ball.usda"));
    assert.deepEqual(stage.unavailable().map((need) => need.identifier).sort(), ["parts/trim.usda", "sub.usda"]);
  });

  it("stops with resolve.aborted", async () => {
    using stage = openScene();
    const controller = new AbortController();
    controller.abort(new Error("the user left"));
    const error = await failure(() => stage.resolve(mockSource(scene), { signal: controller.signal }));
    assert.equal(error.code, "resolve.aborted");
  });
});

it("reports the layer encoding independently of its identifier, across reloads", () => {
  const bytes = new TextEncoder().encode('#usda 1.0\ndef "Model" {}\n');
  using stage = layerstack.open({ identifier: "scene.usd", bytes });
  const layer = stage.root;
  assert.equal(layer.extension, "usd");
  assert.equal(layer.format, "usda");
  stage.supply("scene.usd", stage.exportLayer(layer, "usdc"));
  assert.deepEqual(stage.reloadLayers([layer]).reloaded, [layer]);
  assert.equal(layer.format, "usdc");
});

describe("a USDZ package", () => {
  it("opens as one buffer and wants only what is outside it", async () => {
    // A search-relative path (`outside.usda`) looks inside the package
    // first, then beside it; an anchored one (`./`, `../`) stays inside.
    const pack = usdz([
      [
        "root.usda",
        `#usda 1.0
(
    subLayers = [@./inner.usda@]
)
def "Model" (
    prepend references = @outside.usda@</Part>
) {
}
`,
      ],
      ["inner.usda", `#usda 1.0\nover "Model" {\n    float height = 3\n}\n`],
    ]);
    using stage = layerstack.open({ identifier: "set/model.usdz", bytes: pack });
    assert.deepEqual(
      stage.unavailable().map((need) => need.identifier),
      ["set/outside.usda"],
    );
    assert.deepEqual(stage.attribute("/Model.height")?.get(), { kind: "scalar", type: "float", value: 3 });
    assert.equal(stage.layers()[0], stage.root);
    const packaged = stage.layers().filter((layer) => layer.identifier?.startsWith("set/model.usdz"));
    assert.deepEqual(packaged.map((layer) => [layer.identifier, layer.format]).sort(), [
      ["set/model.usdz", "usda"],
      ["set/model.usdz[inner.usda]", "usda"],
    ]);
    assert.ok(packaged.every((layer) => layer.readOnly), "a package's layers are read-only");
    assert.equal(stage.root.identifier, "set/model.usdz");
    assert.equal(stage.root.extension, "usdz");
    await stage.resolve(mockSource({ "set/outside.usda": `#usda 1.0\ndef "Part" {\n    int count = 4\n}\n` }));
    assert.deepEqual(stage.attribute("/Model.count")?.get(), { kind: "scalar", type: "int", value: 4 });
  });

  it("reads a member that is not a layer from the package it holds", () => {
    // A texture travels inside the package: the host supplied the archive
    // as one source, so only the stage can read the member.
    const pack = usdz([
      ["root.usda", `#usda 1.0\ndef "Model" {\n    asset file = @./tex/wood.png@\n}\n`],
      ["tex/wood.png", "not really a png"],
      ["unopened.usda", "#usda 1.0\n"],
    ]);
    using stage = layerstack.open({ identifier: "set/model.usdz", bytes: pack });
    assert.deepEqual(stage.packageMembers(), ["root.usda", "tex/wood.png", "unopened.usda"]);
    assert.equal(stage.layers().some((layer) => layer.identifier?.includes("unopened.usda")), false);
    const member = stage.packageMember("set/model.usdz[tex/wood.png]");
    assert.equal(member === null ? null : new TextDecoder().decode(member), "not really a png");
    assert.equal(stage.packageMember("./set/model.usdz[tex/wood.png]")?.byteLength, 16, "marked relative to the host's root");
    assert.equal(stage.packageMember("set/model.usdz[tex/oak.png]"), null, "no such member");
    assert.equal(stage.packageMember("set/other.usdz[tex/wood.png]"), null, "no such package");
    assert.equal(stage.packageMember("set/tex/wood.png"), null, "not a package member: the host reads it");
  });
});

describe("values and explanations", () => {
  it("explains an inherited value, then the stronger sublayer opinion", async () => {
    using stage = openScene();
    const size = stage.attribute("/Ball.size");
    const inherited = size?.explain();
    assert.equal(inherited?.source, "default");
    assert.deepEqual(inherited?.value, { kind: "scalar", type: "double", value: 2 });
    const [first] = inherited?.opinions ?? [];
    assert.equal(first?.arc, "inherits");
    assert.equal(first?.specPath, "/Base.size");
    assert.equal(first?.layer, stage.root);
    assert.equal(first?.role, "contributed");
    assert.equal(first?.contribution, "value");

    await stage.resolve(mockSource(scene));
    const local = stage.attribute("/Ball.size")?.explain();
    assert.deepEqual(local?.value, { kind: "scalar", type: "double", value: 5 });
    assert.equal(local?.seededByFallback, false);
    const [strongest, weaker] = local?.opinions ?? [];
    assert.equal(strongest?.layer.identifier, "sub.usda");
    assert.equal(strongest?.arc, "local");
    assert.equal(weaker?.arc, "inherits");
    assert.equal(weaker?.role, "ignored");
    assert.equal(weaker?.cause, "shadowed");
  });

  it("hands numeric arrays over as a handle, copied only on request", async () => {
    using stage = openScene();
    await stage.resolve(mockSource(scene));
    const before = layerstack.transfer().bytesOut;
    using points = stage.attribute("/Ball.points")?.array();
    assert.ok(points instanceof ArrayHandle);
    assert.equal(points.type, "point3f[]");
    assert.equal(points.scalar, "f32");
    assert.equal(points.components, 3);
    assert.equal(points.length, 2);
    assert.equal(points.byteLength, 24);
    assert.equal(layerstack.transfer().bytesOut - before, 0, "reading copies nothing");
    const copy = points.copy();
    assert.ok(copy instanceof Float32Array);
    assert.deepEqual(Array.from(copy), [0, 0, 0, 1, 2, 3]);
    copy[0] = 42;
    assert.equal((points.copy() as Float32Array)[0], 0, "each copy is the module's value");
    assert.equal(layerstack.transfer().bytesOut - before, 48, "each copy counts");
  });

  it("keeps 64-bit integers exact as bigint", async () => {
    using stage = openScene();
    await stage.resolve(mockSource(scene));
    assert.deepEqual(stage.attribute("/Ball.serial")?.get(), {
      kind: "scalar",
      type: "int64",
      value: 9007199254740993n,
    });
    assert.equal(typeof stage.root.id, "bigint");
  });
});

describe("metadata, relationships and variant sets", () => {
  it("read what the layers author", () => {
    using stage = layerstack.open({
      identifier: "meta.usda",
      bytes: new TextEncoder().encode(`#usda 1.0
def "World" (
    kind = "assembly"
    variants = {
        string shade = "light"
    }
    prepend variantSets = "shade"
) {
    custom rel lookAt = [</World/Rock>, </World.size>]
    double size = 2 (
        hidden = true
    )

    def "Rock" {
    }

    variantSet "shade" = {
        "light" {
        }
        "dark" {
        }
    }
}
`),
    });
    const world = stage.prim("/World");
    assert.deepEqual(world?.metadata("kind"), { kind: "scalar", type: "token", value: "assembly" });
    assert.equal(world?.metadata("documentation"), null);
    assert.deepEqual(stage.attribute("/World.size")?.metadata("hidden"), { kind: "scalar", type: "bool", value: true });
    assert.deepEqual(world?.variantSets(), [{ name: "shade", selection: "light", variants: ["dark", "light"] }]);
    const lookAt = stage.relationship("/World.lookAt");
    assert.equal(lookAt?.name, "lookAt");
    assert.equal(lookAt?.custom, true);
    assert.deepEqual(lookAt?.targets(), ["/World/Rock", "/World.size"]);
    assert.equal(stage.relationship("/World.missing"), null);
    assert.deepEqual(world?.relationshipNames(), ["lookAt"]);
    assert.ok(!world?.relationshipNames().includes("size"), "attributes are not relationships");
    assert.deepEqual(world?.relationship("lookAt")?.targets(), ["/World/Rock", "/World.size"]);
    // A schema's relationships are listed before anything authors them.
    stage.apply([{ type: "definePrim", path: "/World/Rock/Cam", typeName: "Camera" }], stage.root);
    assert.ok(stage.prim("/World/Rock/Cam")?.relationshipNames().includes("proxyPrim"));
  });

  it("reads a relationship's targets with the errors composition met", async () => {
    const text = new TextEncoder();
    using stage = layerstack.open({
      identifier: "scene.usda",
      bytes: text.encode(`#usda 1.0
def "World" (
    references = @./kit.usda@</Kit>
) {
    rel hop = </World.out>
}
`),
    });
    await stage.resolve(
      mockSource({
        "kit.usda": `#usda 1.0
def "Kit" {
    rel out = [</Kit/Part>, </Away>]
    rel clean = </Kit/Part>
    def "Part" {
    }
}
`,
      }),
    );
    const hop = stage.relationship("/World.hop");
    assert.deepEqual(hop?.targets(), ["/World.out"]);
    assert.deepEqual(hop?.resolveTargets(), { targets: ["/World.out"], authored: true, ok: true, errors: [], missingTargets: [] });
    // Forwarded through `out`, the read meets the path the reference cannot map.
    assert.deepEqual(hop?.forwardedTargets(), ["/World/Part"]);
    const forwarded = hop?.resolveForwardedTargets();
    assert.deepEqual(forwarded?.targets, ["/World/Part"]);
    assert.equal(forwarded?.authored, true);
    assert.equal(forwarded?.ok, false);
    assert.equal(forwarded?.errors.length, 1);
    assert.equal(forwarded?.errors[0]?.relationship, "/World.out");
    assert.equal(forwarded?.errors[0]?.code, "composition.invalid_external_target_path");
    assert.match(forwarded?.errors[0]?.message ?? "", /\/Away/);
    assert.equal(stage.relationship("/World.clean")?.resolveForwardedTargets().ok, true);
  });
});

describe("errors", () => {
  it("carry stable codes and what they are about", async () => {
    const rejected = await failure(() =>
      layerstack.open({ identifier: "bad.usda", bytes: new TextEncoder().encode("#usda 1.0\ndef {") }),
    );
    assert.equal(rejected.code, "io.rejected");
    assert.equal(rejected.operation, "open");
    assert.equal(rejected.identifier, "bad.usda");
    // It says why: the first diagnostic, with its phase and place.
    assert.match(rejected.message, /rejected .*: USDA parse error at bytes \d+\.\.\d+: /);

    using stage = openScene();
    const invalid = await failure(() => stage.prim("Ball"));
    assert.equal(invalid.code, "path.invalid");
    assert.equal(invalid.path, "Ball");
    assert.equal((await failure(() => stage.attribute("/Ball"))).code, "path.invalid");
    const missing = await failure(() => stage.children("/Nothing"));
    assert.equal(missing.code, "prim.not_found");
    assert.equal(missing.path, "/Nothing");
    const argument = await failure(() => stage.supply("x.usda", "text" as unknown as Uint8Array));
    assert.equal(argument.code, "argument.invalid");
  });

  it("refuse a layer of another stage", async () => {
    using first = openScene();
    using second = openScene();
    assert.equal(first.isDirty(first.root), false);
    const error = await failure(() => second.isDirty(first.root));
    assert.equal(error.code, "layer.affinity");
    assert.equal(error.operation, "isDirty");
  });
});

describe("disposal", () => {
  it("frees the native stage, after which every call fails", async () => {
    const stage = openScene();
    const ball = stage.prim("/Ball");
    stage.free();
    assert.equal(stage.disposed, true);
    stage.free();
    assert.equal((await failure(() => stage.prim("/Ball"))).code, "stage.disposed");
    assert.equal((await failure(() => ball?.children())).code, "stage.disposed");
    assert.equal((await failure(() => stage.resolve(mockSource(scene)))).code, "stage.disposed");
  });

  it("works with using", () => {
    let escaped: Stage | undefined;
    {
      using stage = openScene();
      escaped = stage;
      assert.equal(stage.disposed, false);
    }
    assert.equal(escaped.disposed, true);
  });
});

describe("composition limits", () => {
  // A prim that specializes a class specializing its parent: `/Leaf/Leaf/...`
  // without end, through no arc cycle.
  const chain = new TextEncoder().encode(`#usda 1.0
def "Leaf" (prepend specializes = </_LeafClass>) {}
class "_LeafClass" (specializes = </Branch>) {}
class "Branch" {
    def "Leaf" (prepend specializes = </_LeafClass>) {}
}
`);
  const reached = (stage: Stage) =>
    stage
      .status()
      .compositionErrors.filter((issue) => issue.code === "composition.limit_exceeded")
      .map((issue) => issue.prim);

  it("stops an endless namespace at the browser default", () => {
    using stage = layerstack.open({ identifier: "chain.usda", bytes: chain });
    assert.deepEqual(reached(stage), ["/Leaf".repeat(66)]);
  });

  it("takes the limits from the open options", () => {
    using stage = layerstack.open({ identifier: "chain.usda", bytes: chain }, { limits: { composedDepth: 8 } });
    // `/Leaf/Leaf` reads `/Branch/Leaf`, two levels deep, and each prim below it
    // is a level further below it.
    assert.deepEqual(reached(stage), ["/Leaf".repeat(10)]);
    using unlimited = layerstack.open(
      { identifier: "chain.usda", bytes: chain },
      { limits: { primIndexNodes: 5000, composedDepth: null } },
    );
    assert.equal(reached(unlimited).length, 1);
  });

  it("refuses a limit that is not a non-negative integer", async () => {
    const error = await failure(() =>
      layerstack.open({ identifier: "chain.usda", bytes: chain }, { limits: { primIndexNodes: -1 } }),
    );
    assert.equal(error.code, "argument.invalid");
  });
});

describe("fallback prim types", () => {
  it("type a prim by the schema the stage maps its unknown type to", () => {
    const bytes = new TextEncoder().encode(`#usda 1.0
(
    fallbackPrimTypes = {
        token[] FutureMesh = ["Mesh"]
    }
)
def FutureMesh "Mapped" {
}
def FutureCube "Unmapped" {
}
def Sphere "Known" {
}
`);
    using stage = layerstack.open({ identifier: "future.usda", bytes });
    const mapped = stage.prim("/Mapped")!;
    assert.equal(mapped.typeName, "FutureMesh");
    assert.equal(mapped.schemaTypeName, "Mesh");
    assert.equal(mapped.isA("Mesh"), true);
    assert.deepEqual(stage.primPaths(), ["/Mapped", "/Unmapped", "/Known"]);
    assert.deepEqual(stage.primPaths({ isA: "Mesh" }), ["/Mapped"]);
    assert.deepEqual(stage.primPaths({ isA: "Gprim" }), ["/Mapped", "/Known"]);
    assert.equal(stage.prim("/Unmapped")!.schemaTypeName, null);
    assert.equal(stage.prim("/Known")!.schemaTypeName, "Sphere");
    assert.equal(stage.prim("/")!.schemaTypeName, null);
  });
});

describe("typed schemas registered at open", () => {
  const bytes = new TextEncoder().encode(`#usda 1.0
def RockMesh "Rock" {
}
def Boulder "Boulder" {
}
def Mesh "Plain" {
}
`);

  it("are their base to isA, with its properties", () => {
    using stage = layerstack.open(
      { identifier: "rocks.usda", bytes },
      {
        schemas: [
          { name: "RockMesh", base: "Mesh" },
          { name: "Boulder", base: "RockMesh" },
        ],
      },
    );
    for (const path of ["/Rock", "/Boulder", "/Plain"]) {
      const prim = stage.prim(path)!;
      assert.equal(prim.isA("Mesh"), true, path);
      assert.equal(prim.isA("Gprim"), true, path);
      assert.equal(prim.isA("Sphere"), false, path);
    }
    assert.equal(stage.prim("/Rock")!.typeName, "RockMesh");
    assert.equal(stage.prim("/Boulder")!.isA("RockMesh"), true);
    assert.equal(stage.prim("/Rock")!.isA("Boulder"), false);
    assert.ok(stage.prim("/Rock")!.attributeNames().includes("faceVertexCounts"), "Mesh's properties");
    using plain = layerstack.open({ identifier: "rocks.usda", bytes });
    assert.equal(plain.prim("/Rock")!.isA("Mesh"), false, "unregistered, the type is unknown");
  });

  it("refuse a name that is taken or not an identifier, and a base that is not a typed schema", async () => {
    for (const schemas of [
      [{ name: "Mesh", base: "Gprim" }],
      [{ name: "1Rock", base: "Mesh" }],
      [{ name: "Rock", base: "CollectionAPI" }],
      [{ name: "Rock", base: "Missing" }],
      [
        { name: "Rock", base: "Mesh" },
        { name: "Rock", base: "Sphere" },
      ],
      [{ name: "Rock" }],
    ]) {
      const error = await failure(() =>
        layerstack.open({ identifier: "rocks.usda", bytes }, { schemas: schemas as { name: string; base: string }[] }),
      );
      assert.equal(error.code, "argument.invalid", JSON.stringify(schemas));
    }
  });
});

describe("stage metadata", () => {
  const encoder = new TextEncoder();
  const root = `#usda 1.0
(
    upAxis = "Z"
    startTimeCode = 101
    endTimeCode = 129
    subLayers = [@weak.usda@]
)
`;

  it("reads the root layer's opinion, the session's over it, else the field's fallback", () => {
    using stage = layerstack.open(
      { identifier: "root.usda", bytes: encoder.encode(root) },
      { sessionLayer: { identifier: "session.usda", bytes: encoder.encode('#usda 1.0\n(\n    endTimeCode = 140\n)\n') } },
    );
    assert.deepEqual(stage.metadata("upAxis"), { kind: "scalar", type: "token", value: "Z" });
    assert.deepEqual(stage.metadata("startTimeCode"), { kind: "scalar", type: "double", value: 101 });
    assert.deepEqual(stage.metadata("endTimeCode"), { kind: "scalar", type: "double", value: 140 });
    // Unauthored: the fallback OpenUSD's `UsdStage::GetMetadata` reads.
    assert.deepEqual(stage.metadata("metersPerUnit"), { kind: "scalar", type: "double", value: 0.01 });
    assert.equal(stage.metadata("noSuchField"), null);
  });

  it("leaves a sublayer's metadata out", async () => {
    using stage = layerstack.open({ identifier: "root.usda", bytes: encoder.encode(root) });
    await stage.resolve(mockSource({ "weak.usda": '#usda 1.0\n(\n    metersPerUnit = 1\n    upAxis = "Y"\n)\n' }));
    assert.deepEqual(stage.metadata("upAxis"), { kind: "scalar", type: "token", value: "Z" });
    assert.deepEqual(stage.metadata("metersPerUnit"), { kind: "scalar", type: "double", value: 0.01 });
  });
});

describe("schemas", () => {
  it("lists the registry sorted by name, with kinds, bases and restrictions", () => {
    using stage = openScene();
    const schemas = stage.schemas();
    assert.deepEqual(
      schemas.map((schema) => schema.name),
      [...schemas.map((schema) => schema.name)].sort(),
    );
    // As usd-core 26.11's `TfType::GetAllAncestorTypes` names them.
    assert.deepEqual(stage.schemas().find((schema) => schema.name === "Sphere"), {
      name: "Sphere",
      kind: "concreteTyped",
      bases: ["Gprim", "Boundable", "Xformable", "Imageable", "Typed"],
      canOnlyApplyTo: [],
      allowedInstanceNames: [],
    });
    assert.equal(schemas.find((schema) => schema.name === "CollectionAPI")?.kind, "multipleApplyApi");
    assert.equal(schemas.find((schema) => schema.name === "Imageable")?.kind, "abstractTyped");
    assert.equal(stage.schemas(), schemas, "read once");
  });
});


it("keeps good supplied layers when strict import rejects a sibling", async () => {
  const text = new TextEncoder();
  const root = text.encode(`#usda 1.0
def "Bad" (prepend references = @./bad.usdc@</Part>) {}
def "Good" (prepend references = @./good.usda@</Part>) {}
`);
  using stage = layerstack.open({ identifier: "set/root.usda", bytes: root });
  const report = await stage.resolve({
    async fetch(identifier) {
      return identifier === "set/bad.usdc"
        ? text.encode("PXR-USDC")
        : text.encode('#usda 1.0\ndef "Part" {\n    int count = 2\n}\n');
    },
  });
  assert.deepEqual(report.loaded.map((layer) => layer.identifier), ["set/good.usda"]);
  assert.deepEqual(report.failures.map(({ identifier, code }) => [identifier, code]), [
    ["set/bad.usdc", "io.rejected"],
  ]);
  assert.ok(stage.attribute("/Good.count"));
  assert.deepEqual(stage.status().unresolved.map(({ prims }) => prims), [["/Bad"]]);
  const arc = stage.prim("/Good")?.compositionArcs().find(({ arc }) => arc === "references");
  assert.equal(arc?.assetPath, "./good.usda");
  assert.equal(arc?.layerStack.identifier, "set/good.usda");
  assert.equal(stage.attribute("/Bad.count"), null);
});


it("reports recovery diagnostics for the root and for later reads", async () => {
  const text = new TextEncoder();
  const invalid = text.encode("not a USD layer");
  using recovered = layerstack.open(
    { identifier: "garbage.usda", bytes: invalid },
    { importPolicy: "recover" },
  );
  assert.ok(recovered.importDiagnostics().some(
    ({ identifier, severity }) => identifier === "garbage.usda" && severity === "error",
  ));
  using stage = layerstack.open({
    identifier: "root.usda",
    bytes: text.encode('#usda 1.0\ndef "Model" (prepend references = @./bad.usda@</Part>) {}\n'),
  }, { importPolicy: "recover" });
  const report = await stage.resolve({ async fetch() { return invalid; } });
  assert.ok(report.diagnostics.some(
    ({ identifier, severity }) => identifier === "bad.usda" && severity === "error",
  ));
});


it("names missing archive members in unresolved asset status", () => {
  const pack = usdz([["root.usda", '#usda 1.0\ndef "Main" (prepend references = @./missing.usda@</Part>) {}\n']]);
  using stage = layerstack.open({ identifier: "set/model.usdz", bytes: pack });
  const [missing] = stage.status().unresolved;
  assert.equal(missing?.identifier, "set/model.usdz[missing.usda]");
  assert.equal(missing?.reason, "io.not_found");
  assert.deepEqual(missing?.prims, ["/Main"]);
});


it("reads root sublayer paths as stage metadata", () => {
  using stage = openScene();
  const paths = stage.metadata("subLayers");
  assert.ok(paths?.kind === "array");
  using array = paths.array;
  assert.equal(paths.type, "asset[]");
  assert.deepEqual(array.view(), ["./sub.usda"]);
});


it("keeps the typed layout of empty schema-fallback arrays", () => {
  using stage = layerstack.open({
    identifier: "empty.usda",
    bytes: new TextEncoder().encode('#usda 1.0\ndef Mesh "M" (prepend apiSchemas = ["SemanticsLabelsAPI:tags"]) {}\n'),
  });
  using holes = stage.attribute("/M.holeIndices")?.array();
  assert.equal(holes?.scalar, "i32");
  assert.ok(holes?.view() instanceof Int32Array);
  assert.equal(holes.length, 0);
  using ops = stage.attribute("/M.semantics:labels:tags")?.array();
  assert.ok(ops);
  assert.equal(ops.type, "token[]");
  assert.equal(ops.scalar, "string", "token elements use JS string storage");
  assert.deepEqual(ops.view(), []);
});


it("classifies concrete absolute scene paths without an open stage", () => {
  assert.equal(layerstack.pathKind("/"), "prim");
  assert.equal(layerstack.pathKind("/Root/Child"), "prim");
  assert.equal(layerstack.pathKind("/Root/Child.inputs:color"), "property");
  for (const path of ["Root", "/Root//Child", "/Root.", "/Root.inputs:", "/Root{v=x}", "/Root.r[/Target]"]) {
    assert.equal(layerstack.pathKind(path), null, path);
  }
});


it("reports the host's absent answers after the last arc is removed", async () => {
  const bytes = new TextEncoder().encode('#usda 1.0\ndef "M" (prepend references = @./gone.usda@</P>) {}\n');
  using stage = layerstack.open({ identifier: "root.usda", bytes });
  await stage.resolve({ async fetch() { return null; } });
  assert.deepEqual(stage.status().confirmedAbsent, ["gone.usda"]);
  assert.equal(stage.status().unresolved.length, 1);
  using edit = stage.apply([{ type: "removePrim", path: "/M" }]);
  assert.deepEqual(stage.status().confirmedAbsent, ["gone.usda"]);
  assert.deepEqual(stage.status().unresolved, []);
  assert.equal(stage.status().complete, true);
  stage.supply("gone.usda", new TextEncoder().encode("#usda 1.0\n"));
  assert.deepEqual(stage.status().confirmedAbsent, []);
});


it("distinguishes a resolved relationship target list from missing objects", () => {
  using stage = layerstack.open({
    identifier: "targets.usda",
    bytes: new TextEncoder().encode(`#usda 1.0
def "P" {
    rel link = [</P>, </Gone>, </P.missing>]
}
`),
  });
  const result = stage.relationship("/P.link")?.resolveTargets();
  assert.deepEqual(result?.targets, ["/P", "/Gone", "/P.missing"]);
  assert.equal(result?.ok, true, "like GetTargets, the list resolved");
  assert.deepEqual(result?.missingTargets, ["/Gone", "/P.missing"]);
});


it("stops resolve at its byte budget, composes partial results, and resumes", async () => {
  const text = new TextEncoder();
  const part = text.encode('#usda 1.0\ndef "Part" {}\n');
  using stage = layerstack.open({
    identifier: "root.usda",
    bytes: text.encode(`#usda 1.0
def "A" (prepend references = @./a.usda@</Part>) {}
def "B" (prepend references = @./b.usda@</Part>) {}
`),
  });
  const fetched: string[] = [];
  const source = { async fetch(identifier: string) { fetched.push(identifier); return part; } };
  const empty = await stage.resolve(source, { maxBytes: 0 });
  assert.equal(empty.budgetExhausted, true);
  assert.deepEqual(fetched, []);
  const partial = await stage.resolve(source, { maxBytes: part.byteLength });
  assert.equal(partial.budgetExhausted, true);
  assert.equal(partial.bytes, part.byteLength);
  assert.equal(fetched.length, 1);
  assert.equal(stage.status().unavailable.length, 1);
  const oversized = await stage.resolve(source, { maxBytes: part.byteLength - 1 });
  assert.equal(oversized.budgetExhausted, true);
  assert.equal(oversized.bytes, 0);
  assert.equal(stage.status().unavailable.length, 1);
  const last = await stage.resolve(source);
  assert.equal(last.budgetExhausted, false);
  assert.equal(last.bytes, part.byteLength);
  assert.equal(stage.status().complete, true);
});

it("names rejected paths that escape an archive without asking the host for them", () => {
  const pack = usdz([["root.usda", `#usda 1.0
def "Main" (prepend references = @../outside.usda@</Part>) {}
def "Other" (prepend references = @sub/../../up.usda@</Part>) {}
def "Missing" (prepend references = @sub/../in.usda@</Part>) {}
`]]);
  using stage = layerstack.open({ identifier: "set/model.usdz", bytes: pack });
  assert.deepEqual(stage.unavailable(), []);
  assert.deepEqual(stage.status().unresolved.map(({ identifier, reason }) => [identifier, reason]).sort(), [
    ["set/model.usdz[../outside.usda]", "io.package_escape"],
    ["set/model.usdz[in.usda]", "io.not_found"],
    ["set/model.usdz[sub/../../up.usda]", "io.package_escape"],
  ]);
  for (const failure of stage.status().unresolved) {
    assert.match(failure.message ?? "", failure.reason === "io.package_escape" ? /escapes/ : /member/);
  }
});

it("keeps import failures on a rejected resolve", async () => {
  const text = new TextEncoder();
  const bytes = text.encode(`#usda 1.0
def "Bad" (prepend references = @./bad.usdc@</Part>) {}
def "Offline" (prepend references = @./offline.usda@</Part>) {}
`);
  using stage = layerstack.open({ identifier: "root.usda", bytes });
  const offline = new Error("connection closed");
  await assert.rejects(
    stage.resolve({
      async fetch(identifier) {
        if (identifier === "offline.usda") throw offline;
        return text.encode("PXR-USDC");
      },
    }),
    (error: unknown) => {
      assert.ok(error instanceof LayerstackError);
      assert.equal(error.code, "resolve.fetch");
      assert.equal(error.identifier, "offline.usda");
      assert.equal(error.cause, offline);
      assert.equal(error.partialResult?.fetched, 2);
      const [failed] = error.partialResult?.failures ?? [];
      assert.equal(failed?.identifier, "bad.usdc");
      assert.equal(failed?.code, "io.rejected");
      assert.match(failed?.message ?? "", /USDC|crate/i);
      return true;
    },
  );
  assert.deepEqual(stage.status().unresolved.map((asset) => asset.assetPath), ["./bad.usdc"]);
});

it("names the authoring layer of surviving arcs with identical authored asset paths", async () => {
  const text = new TextEncoder();
  const root = (deleteArc: boolean) => text.encode(`#usda 1.0
(
    subLayers = [@./a/site.usda@, @./b/site.usda@]
)
over "P" ${deleteArc ? "(delete references = @./a/part.usda@</Part>) " : ""}{}
def "Resident" (prepend references = @./a/part.usda@</Part>) {}
`);
  const source = {
    async fetch(identifier: string) {
      return text.encode(identifier.endsWith("/site.usda")
        ? '#usda 1.0\ndef "P" (prepend references = @./part.usda@</Part>) {}\n'
        : '#usda 1.0\ndef "Part" {}\n');
    },
  };
  using both = layerstack.open({ identifier: "root.usda", bytes: root(false) });
  using onlyB = layerstack.open({ identifier: "root.usda", bytes: root(true) });
  const arcs = (stage: Stage) => stage.prim("/P")!.compositionArcs()
    .filter((arc) => arc.arc === "references")
    .map((arc) => [arc.assetPath, arc.authoringLayer?.identifier, arc.layerStack.identifier]);
  await both.resolve(source);
  await onlyB.resolve(source);
  assert.deepEqual(arcs(both), [
    ["./part.usda", "a/site.usda", "a/part.usda"],
    ["./part.usda", "b/site.usda", "b/part.usda"],
  ]);
  assert.ok(onlyB.layers().some((layer) => layer.identifier === "a/part.usda"), "still used by /Resident");
  assert.deepEqual(arcs(onlyB), [["./part.usda", "b/site.usda", "b/part.usda"]]);
  assert.equal(onlyB.prim("/P")!.compositionArcs()[0]!.authoringLayer, null);
});

it("reserves known asset sizes for parallel fetches and skips files that cannot fit", async () => {
  const text = new TextEncoder();
  const part = text.encode('#usda 1.0\ndef "Part" {}\n');
  using stage = layerstack.open({
    identifier: "root.usda",
    bytes: text.encode(`#usda 1.0
def "A" (prepend references = @./a.usda@</Part>) {}
def "B" (prepend references = @./b.usda@</Part>) {}
def "C" (prepend references = @./c.usda@</Part>) {}
`),
  });
  const order = stage.unavailable().map((asset) => asset.identifier);
  const sized: string[] = [];
  const fetched: string[] = [];
  let active = 0;
  let peak = 0;
  const source = {
    async fetch(identifier: string) {
      fetched.push(identifier);
      peak = Math.max(peak, ++active);
      await new Promise<void>((resolve) => setImmediate(resolve));
      active -= 1;
      return part;
    },
  };
  const result = await stage.resolve(source, {
    maxBytes: part.byteLength * 2,
    async sizeOf(identifier) {
      sized.push(identifier);
      return identifier === order[2] ? part.byteLength * 2 : part.byteLength;
    },
  });
  assert.equal(result.bytes, part.byteLength * 2);
  assert.equal(result.budgetExhausted, true);
  assert.equal(peak, 2);
  assert.deepEqual(sized, order);
  assert.deepEqual(fetched, order.slice(0, 2));
  assert.deepEqual(stage.unavailable().map((asset) => asset.identifier), order.slice(2));
});

it("enforces the byte budget when known sizes underestimate the fetched bodies", async () => {
  const text = new TextEncoder();
  const part = text.encode('#usda 1.0\ndef "Part" {}\n');
  using stage = layerstack.open({
    identifier: "root.usda",
    bytes: text.encode(`#usda 1.0
def "A" (prepend references = @./a.usda@</Part>) {}
def "B" (prepend references = @./b.usda@</Part>) {}
`),
  });
  const order = stage.unavailable().map((asset) => asset.identifier);
  const result = await stage.resolve({ fetch: async () => part }, {
    maxBytes: part.byteLength,
    sizeOf: () => Math.floor(part.byteLength / 2),
  });
  assert.equal(result.bytes, part.byteLength);
  assert.equal(result.fetched, 2);
  assert.equal(result.budgetExhausted, true);
  assert.deepEqual(stage.unavailable().map((asset) => asset.identifier), order.slice(1));
});

it("allows a Map-backed asset source with a numeric size and no size hints", async () => {
  const text = new TextEncoder();
  const part = text.encode('#usda 1.0\ndef "Part" {}\n');
  class Cache extends Map<string, Uint8Array> {
    async fetch(identifier: string): Promise<Uint8Array | null> {
      return this.get(identifier) ?? null;
    }
  }
  using stage = layerstack.open({
    identifier: "root.usda",
    bytes: text.encode('#usda 1.0\ndef "A" (prepend references = @./a.usda@</Part>) {}\n'),
  });
  const result = await stage.resolve(new Cache([["a.usda", part]]), { maxBytes: part.byteLength });
  assert.equal(result.bytes, part.byteLength);
  assert.deepEqual(stage.unavailable(), []);
});

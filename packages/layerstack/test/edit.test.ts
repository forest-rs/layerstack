// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { ChangeIndex, EditReceipt, LayerstackError, UndoHistory, loadLayerstack } from "../dist/index.js";
import type { AuthoredReference, Changes, Edit, Layerstack, Stage, Value } from "../dist/index.js";
import { mockSource, usdz } from "./fixtures.ts";

const layerstack: Layerstack = await loadLayerstack();
const text = new TextEncoder();

/** A layered scene: a variant set whose `dark` variant references an asset fetched on demand, and a referenced part. */
const files: Record<string, string> = {
  "scene.usda": `#usda 1.0
(
    defaultPrim = "World"
)
def Xform "World" (
    variants = {
        string shade = "light"
    }
    prepend variantSets = "shade"
) {
    double size = 2
    double spin.timeSamples = {
        1: 10,
        2: 20,
    }
    rel lookAt = </World/Rock>

    def Sphere "Rock" {
    }

    variantSet "shade" = {
        "dark" (
            prepend references = @./dark.usda@</Dark>
        ) {
        }
        "light" {
            color3f tint = (1, 1, 1)
        }
    }
}

def "Spare" (
    doc = "a spare part"
    prepend references = @./spare.usda@</Part>
) {
}
`,
  "spare.usda": `#usda 1.0\ndef "Part" {\n    int count = 3\n}\n`,
  "dark.usda": `#usda 1.0\ndef "Dark" {\n    color3f tint = (0.25, 0.25, 0.25)\n}\n`,
};

async function openScene(): Promise<Stage> {
  const stage = layerstack.open({ identifier: "scene.usda", bytes: text.encode(files["scene.usda"]) });
  await stage.resolve(mockSource({ "spare.usda": files["spare.usda"] as string }));
  return stage;
}

/** Runs `f` and returns the `LayerstackError` it throws. */
function failure(f: () => unknown): LayerstackError {
  try {
    f();
  } catch (error) {
    assert.ok(error instanceof LayerstackError, `expected a LayerstackError, got ${String(error)}`);
    return error;
  }
  assert.fail("expected a LayerstackError");
}

/** Every composed prim with its fields, values, samples, targets, variant sets and kind, as text. */
function snapshot(stage: Stage): string {
  const lines: string[] = [];
  const visit = (path: string): void => {
    const prim = stage.prim(path);
    lines.push(`${path} ${JSON.stringify(prim, plain)}`);
    if (path !== "/" && prim !== null) {
      lines.push(`  variants ${JSON.stringify(prim.variantSets())} kind ${JSON.stringify(prim.metadata("kind"), plain)}`);
      for (const name of prim.attributeNames()) {
        const attribute = prim.attribute(name);
        lines.push(
          `  .${name} ${JSON.stringify(attribute, plain)} ${JSON.stringify(attribute?.get(), plain)} ${attribute?.timeSamples()}`,
        );
      }
      lines.push(`  doc ${JSON.stringify(prim.metadata("documentation"))}`);
      for (const name of ["lookAt", "aim"]) {
        lines.push(`  ${name} ${JSON.stringify(stage.relationship(`${path}.${name}`)?.targets())}`);
      }
    }
    for (const child of stage.children(path)) visit(child);
  };
  visit("/");
  return lines.join("\n");
}

function plain(key: string, value: unknown): unknown {
  if (key === "stage") return undefined;
  if (typeof value === "bigint") return `${value}n`;
  if (value !== null && typeof value === "object" && "copy" in value) {
    return Array.from((value as { copy(): ArrayLike<unknown> }).copy() as ArrayLike<number>);
  }
  return value;
}

/**
 * Applies `edits` to the root, checks `effect`, undoes and checks the
 * composed stage and the root layer's text are exactly as before, then
 * redoes and checks `effect` again.
 */
async function roundTrip(edits: Edit[], effect: (stage: Stage) => void): Promise<Stage> {
  const stage = await openScene();
  const state = () => `${snapshot(stage)}\n${usda(stage)}`;
  const before = state();
  const receipt = stage.apply(edits, stage.root);
  assert.notEqual(state(), before, "the edits change something");
  effect(stage);
  const redo = receipt.undo();
  assert.equal(receipt.released, true, "undoing spends the receipt");
  assert.equal(state(), before, "undo restores the composed stage and the layer");
  redo.undo();
  effect(stage);
  return stage;
}

const double = (value: number): Value => ({ kind: "scalar", type: "double", value });

describe("edit kinds", () => {
  it("definePrim defines the prim and its ancestors", async () => {
    using stage = await roundTrip([{ type: "definePrim", path: "/Garden/Moss", typeName: "Cube" }], (stage) => {
      assert.equal(stage.prim("/Garden/Moss")?.typeName, "Cube");
      assert.equal(stage.prim("/Garden")?.specifier, "def");
    });
    using over = await roundTrip([{ type: "definePrim", path: "/Elsewhere", specifier: "over" }], (stage) => {
      assert.equal(stage.prim("/Elsewhere")?.specifier, "over");
    });
  });

  it("definePrim's over and class leave a defined prim's def, as OverridePrim and CreateClassPrim do", async () => {
    // `OverridePrim` then `SetTypeName`: the `def` spec stays a `def`.
    using stage = await roundTrip(
      [{ type: "definePrim", path: "/World/Rock", specifier: "over", typeName: "Cube" }],
      (stage) => {
        assert.equal(stage.prim("/World/Rock")?.specifier, "def");
        assert.equal(stage.prim("/World/Rock")?.typeName, "Cube");
      },
    );
    using classes = await roundTrip(
      [
        { type: "definePrim", path: "/Base", specifier: "class" },
        { type: "definePrim", path: "/Base/Inner", specifier: "over" },
        { type: "definePrim", path: "/Base/Inner", specifier: "class" },
      ],
      (stage) => {
        assert.equal(stage.prim("/Base")?.specifier, "class");
        assert.equal(stage.prim("/Base/Inner")?.specifier, "over", "already in a class");
      },
    );
    const refused = failure(() =>
      stage.apply([{ type: "definePrim", path: "/World/Rock", specifier: "class" }], stage.root),
    );
    assert.equal(refused.code, "prim.not_class");
    assert.equal(refused.edit, 0);
    assert.equal(stage.prim("/World/Rock")?.specifier, "def", "nothing is authored");
  });

  it("definePrim gives later edits of the same apply its type's attributes", async () => {
    using stage = await roundTrip(
      [
        { type: "definePrim", path: "/Garden/Ball", typeName: "Sphere" },
        { type: "setValue", path: "/Garden/Ball.radius", value: { type: "double", value: 2 } },
        { type: "definePrim", path: "/World/Rock", typeName: "Cube" },
        { type: "setValue", path: "/World/Rock.size", value: { type: "double", value: 3 } },
      ],
      (stage) => {
        const radius = stage.attribute("/Garden/Ball.radius");
        assert.equal(radius?.typeName, "double");
        assert.equal(radius?.custom, false);
        assert.deepEqual(radius?.get(), double(2));
        assert.equal(stage.prim("/World/Rock")?.typeName, "Cube");
        assert.deepEqual(stage.attribute("/World/Rock.size")?.get(), double(3));
      },
    );
    const cases: [Edit, string, string][] = [
      [
        { type: "setValue", path: "/Pebble.bogus", value: { type: "double", value: 1 } },
        "edit.rejected.undeclared_type",
        "apply: edit 1 rejected: /Pebble.bogus declares no type; create it with a type first",
      ],
      [
        { type: "setValue", path: "/Pebble.radius", value: { type: "float", value: 1 } },
        "edit.rejected.type_mismatch",
        "apply: edit 1 rejected: the value is a `float`, but /Pebble.radius is a `double`",
      ],
    ];
    for (const [edit, code, message] of cases) {
      const define: Edit = { type: "definePrim", path: "/Pebble", typeName: "Sphere" };
      const error = failure(() => stage.apply([define, edit], stage.root));
      assert.equal(error.code, code, JSON.stringify(edit));
      assert.equal(error.message, message, "the message names paths, not ids, and the edit sent");
      assert.equal(error.edit, 1, "the error names the edit");
      assert.equal(stage.prim("/Pebble"), null, "nothing applied");
    }
  });

  it("removePrim and removeProperty remove the target layer's specs", async () => {
    using stage = await roundTrip([{ type: "removePrim", path: "/World/Rock" }], (stage) => {
      assert.equal(stage.prim("/World/Rock"), null);
    });
    using again = await roundTrip([{ type: "removeProperty", path: "/World.size" }], (stage) => {
      assert.equal(stage.attribute("/World.size"), null);
    });
  });

  it("createAttribute declares type, variability, custom and a default", async () => {
    using stage = await roundTrip(
      [
        {
          type: "createAttribute",
          path: "/World/Rock.glow",
          typeName: "color3f",
          variability: "uniform",
          custom: false,
          value: { type: "color3f", value: [0.5, 0.25, 1] },
        },
      ],
      (stage) => {
        const glow = stage.attribute("/World/Rock.glow");
        assert.equal(glow?.typeName, "color3f");
        assert.equal(glow?.variability, "uniform");
        assert.equal(glow?.custom, false);
        assert.deepEqual(glow?.get(), { kind: "tuple", type: "color3f", value: [0.5, 0.25, 1] });
      },
    );
  });

  it("createAttribute takes every value type the module lists", async () => {
    const types = layerstack.valueTypes();
    assert.equal(layerstack.valueTypes(), types, "read once");
    assert.ok(Object.isFrozen(types) && Object.isFrozen(types[0]));
    assert.equal(types.length, 120, "61 scalar types, all but opaque and group with an array form");
    const named = (name: string) => types.find((type) => type.name === name);
    assert.deepEqual(named("color3f[]"), {
      name: "color3f[]",
      isArray: true,
      scalarType: "color3f",
      arrayType: "color3f[]",
      role: "Color",
      storage: "float3[]",
      dimensions: [3],
      legacy: false,
    });
    assert.deepEqual(named("frame4d"), {
      name: "frame4d",
      isArray: false,
      scalarType: "frame4d",
      arrayType: "frame4d[]",
      role: "Frame",
      storage: "matrix4d",
      dimensions: [4, 4],
      legacy: false,
    });
    assert.deepEqual(
      [named("group")?.arrayType, named("opaque")?.arrayType, named("token")?.dimensions],
      [null, null, []],
    );
    assert.deepEqual(
      types.filter((type) => type.legacy).map((type) => type.name),
      ["Transform", "Transform[]", "PointIndex", "PointIndex[]", "EdgeIndex", "EdgeIndex[]", "FaceIndex", "FaceIndex[]"],
    );
    assert.deepEqual(
      types.slice(0, 4).map((type) => type.name),
      ["bool", "bool[]", "uchar", "uchar[]"],
      "each scalar type, then its array",
    );

    using stage = await openScene();
    stage.apply(
      types.map((type, index): Edit => ({ type: "createAttribute", path: `/World/Rock.t${index}`, typeName: type.name })),
      stage.root,
    );
    for (const [index, type] of types.entries()) {
      assert.equal(stage.attribute(`/World/Rock.t${index}`)?.typeName, type.name);
    }
    for (const format of ["usda", "usdc"] as const) {
      using reopened = layerstack.open({ identifier: `scene.${format}`, bytes: stage.exportLayer(stage.root, format) });
      for (const [index, type] of types.entries()) {
        assert.equal(reopened.attribute(`/World/Rock.t${index}`)?.typeName, type.name, `${format} ${type.name}`);
      }
    }
  });

  it("setValue authors the default and time samples", async () => {
    using stage = await roundTrip(
      [
        { type: "setValue", path: "/World.size", value: { type: "double", value: 3 } },
        { type: "setValue", path: "/World.spin", time: 5, value: { type: "double", value: 50 } },
      ],
      (stage) => {
        assert.deepEqual(stage.attribute("/World.size")?.get(), double(3));
        assert.deepEqual(stage.attribute("/World.spin")?.timeSamples(), [1, 2, 5]);
        assert.deepEqual(stage.attribute("/World.spin")?.get(5), double(50));
      },
    );
  });

  it("clearValue and blockValue", async () => {
    using stage = await roundTrip(
      [
        { type: "clearValue", path: "/World.size" },
        { type: "clearValue", path: "/World.spin", time: 1 },
      ],
      (stage) => {
        assert.equal(stage.attribute("/World.size")?.get(), null);
        assert.deepEqual(stage.attribute("/World.spin")?.timeSamples(), [2]);
      },
    );
    using blocked = await roundTrip([{ type: "blockValue", path: "/World.spin" }], (stage) => {
      assert.deepEqual(stage.attribute("/World.spin")?.timeSamples(), []);
      assert.equal(stage.attribute("/World.spin")?.get(1), null);
    });
  });

  it("clearAttribute reveals weaker values and blockAnimation hides only weaker animation", async () => {
    using stage = layerstack.open({
      identifier: "scene.usda",
      bytes: text.encode(`#usda 1.0
(
    subLayers = [@./under.usda@]
)
def "World" {
    double spin = 3
    double spin.timeSamples = {
        1: 10,
        2: 20,
    }
}
`),
    });
    await stage.resolve(mockSource({
      "under.usda": `#usda 1.0
def "World" {
    double spin = 7
    double spin.timeSamples = {
        1: 70,
        4: 100,
    }
}
`,
    }));

    const path = "/World.spin";
    const authored = usda(stage);
    const cleared = stage.apply([{ type: "clearAttribute", path }], stage.root);
    assert.deepEqual(stage.attribute(path)?.get(), double(7));
    assert.deepEqual(stage.attribute(path)?.timeSamples(), [1, 4]);
    assert.deepEqual(stage.attribute(path)?.get(1), double(70));
    cleared.undo().release();
    assert.equal(usda(stage), authored);

    const blocked = stage.apply([{ type: "blockAnimation", path }], stage.root);
    assert.deepEqual(stage.attribute(path)?.get(), double(7));
    assert.deepEqual(stage.attribute(path)?.timeSamples(), []);
    assert.deepEqual(stage.attribute(path)?.get(1), double(7));
    const redo = blocked.undo();
    assert.equal(usda(stage), authored);
    redo.undo().release();
    assert.deepEqual(stage.attribute(path)?.get(1), double(7));
  });

  it("setTargets sets a relationship's targets", async () => {
    using stage = await roundTrip(
      [{ type: "setTargets", path: "/World.lookAt", targets: ["/Spare", "/World.size"] }],
      (stage) => {
        assert.deepEqual(stage.relationship("/World.lookAt")?.targets(), ["/Spare", "/World.size"]);
      },
    );
    using created = await roundTrip([{ type: "setTargets", path: "/Spare.aim", targets: ["/World"] }], (stage) => {
      assert.equal(stage.relationship("/Spare.aim")?.custom, true);
    });
  });

  it("adds and removes references and payloads", async () => {
    using stage = await roundTrip(
      [
        {
          type: "addReference",
          path: "/World/Rock",
          asset: "./spare.usda",
          primPath: "/Part",
          position: "frontOfPrepend",
        },
      ],
      (stage) => {
        assert.deepEqual(stage.attribute("/World/Rock.count")?.get(), { kind: "scalar", type: "int", value: 3 });
      },
    );
    using internal = await roundTrip(
      [{ type: "addPayload", path: "/World/Rock", primPath: "/Spare", position: "backOfAppend" }],
      (stage) => {
        assert.deepEqual(stage.attribute("/World/Rock.count")?.get(), { kind: "scalar", type: "int", value: 3 });
      },
    );
    using removed = await roundTrip(
      [{ type: "removeReference", path: "/Spare", asset: "./spare.usda", primPath: "/Part" }],
      (stage) => {
        assert.equal(stage.attribute("/Spare.count")?.get() ?? null, null);
      },
    );
  });

  // OpenUSD's `SdfReference::operator==` and `SdfPayload::operator==`
  // compare the layer offset: two arcs to one asset and prim at different
  // offsets are two items, and `RemoveReference` takes the one given.
  it("removes the reference or payload at the layer offset named, not another to the same asset and prim", async () => {
    const identity = { offset: 0, scale: 1 };
    for (const kind of ["Reference", "Payload"] as const) {
      const field = kind === "Reference" ? "references" : "payloads";
      for (const other of [{ offset: 24, scale: 1 }, { offset: 0, scale: 2 }]) {
        for (const removed of [other, identity]) {
          using stage = await openScene();
          const arcs = () => {
            const spec = stage.layerSpec(stage.root, "/World/Rock");
            assert.ok(spec !== null && spec.type === "prim");
            const list = spec[field];
            return { prepended: list?.prepended.map((arc) => arc.layerOffset), deleted: list?.deleted.map((arc) => arc.layerOffset) };
          };
          const arc = { path: "/World/Rock", asset: "./spare.usda", primPath: "/Part" };
          stage.apply([{ type: `add${kind}`, ...arc }, { type: `add${kind}`, ...arc, layerOffset: other }]).release();
          const both = { prepended: [identity, other], deleted: [] };
          assert.deepEqual(arcs(), both);
          const receipt = stage.apply([{ type: `remove${kind}`, ...arc, ...(removed === identity ? {} : { layerOffset: removed }) }]);
          const kept = removed === identity ? other : identity;
          assert.deepEqual(arcs(), { prepended: [kept], deleted: [removed] }, `${kind}: removing ${JSON.stringify(removed)} keeps ${JSON.stringify(kept)}`);
          const redo = receipt.undo();
          assert.deepEqual(arcs(), both, "undo brings both back in order");
          redo.undo().release();
          assert.deepEqual(arcs(), { prepended: [kept], deleted: [removed] }, "redo");
        }
      }
    }
  });

  it("a removal at an offset no list holds deletes that arc and leaves the one authored", async () => {
    using stage = await openScene();
    const arc = { path: "/World/Rock", asset: "./spare.usda", primPath: "/Part" };
    stage.apply([{ type: "addReference", ...arc, layerOffset: { offset: 24 } }]).release();
    stage.apply([{ type: "removeReference", ...arc }]).release();
    const spec = stage.layerSpec(stage.root, "/World/Rock");
    assert.ok(spec !== null && spec.type === "prim");
    assert.deepEqual(spec.references?.prepended.map((each) => each.layerOffset), [{ offset: 24, scale: 1 }]);
    assert.deepEqual(spec.references?.deleted.map((each) => each.layerOffset), [{ offset: 0, scale: 1 }]);
    assert.deepEqual(stage.attribute("/World/Rock.count")?.get(), { kind: "scalar", type: "int", value: 3 }, "the reference at offset 24 still composes");
  });

  /** A layer whose two references to one asset, prim and offset differ by their custom data alone. */
  const pair = `#usda 1.0
def "Robot" (
    references = [@./a.usda@</A> (customData = {int v = 1}), @./a.usda@</A> (customData = {int v = 2})]
) {
}
`;

  /** The `v` of the custom data of each explicit and each deleted reference of `/Robot` (`null` without custom data). */
  function robotReferences(stage: Stage): { explicit: unknown[] | undefined; deleted: unknown[] | undefined } {
    const spec = stage.layerSpec(stage.root, "/Robot");
    assert.ok(spec !== null && spec.type === "prim");
    const v = (arc: { customData: { value: ReadonlyMap<string, Value | null> } | null }): unknown => {
      if (arc.customData === null) return null;
      assert.deepEqual([...arc.customData.value.keys()], ["v"]);
      const value = arc.customData.value.get("v");
      assert.ok(value?.kind === "scalar" && value.type === "int");
      return value.value;
    };
    return { explicit: spec.references?.explicit?.map(v), deleted: spec.references?.deleted.map(v) };
  }

  it("removeReference takes the reference with the custom data named, of two that differ by it alone", async () => {
    // OpenUSD 26.11: `SdfReference::operator==` compares the custom data,
    // and `RemoveReference` of `{v = 2}` leaves `[{v = 1}]`.
    for (const [gone, kept] of [
      [1, 0],
      [0, 1],
    ] as const) {
      using stage = layerstack.open({ identifier: "pair.usda", bytes: text.encode(pair) });
      const spec = stage.layerSpec(stage.root, "/Robot");
      assert.ok(spec !== null && spec.type === "prim");
      const authored = spec.references?.explicit;
      assert.ok(authored !== null && authored !== undefined);
      assert.deepEqual(
        authored.map((arc) => ({ ...arc, customData: arc.customData === null ? null : [...arc.customData.value] })),
        [1, 2].map((v) => ({
          asset: "./a.usda",
          primPath: "/A",
          layerOffset: { offset: 0, scale: 1 },
          customData: [["v", { kind: "scalar", type: "int", value: v }]],
        })),
        "each reads with its own custom data",
      );
      const both = { explicit: [1, 2], deleted: [] };
      assert.deepEqual(robotReferences(stage), both);
      const named = authored[gone]!;
      // The reference as it was read names itself.
      const receipt = stage.apply([
        { type: "removeReference", path: "/Robot", asset: named.asset!, primPath: named.primPath!, layerOffset: named.layerOffset, customData: named.customData },
      ]);
      const after = { explicit: [kept + 1], deleted: [] };
      assert.deepEqual(robotReferences(stage), after, `removing {v = ${gone + 1}} keeps {v = ${kept + 1}} with its custom data`);
      const redo = receipt.undo();
      assert.deepEqual(robotReferences(stage), both, "undo brings both back in order");
      redo.undo().release();
      assert.deepEqual(robotReferences(stage), after, "redo");
    }
  });

  it("removeReference with custom data no reference has leaves those authored", () => {
    // OpenUSD 26.11's `RemoveReference` of `{v = 3}`, and of a reference
    // without custom data, beside prepended `{v = 1}` and `{v = 2}`: both
    // stay, and the one named is deleted with its custom data.
    const prepended = pair.replace("references =", "prepend references =");
    const arc = { path: "/Robot", asset: "./a.usda", primPath: "/A" };
    const read = (stage: Stage): unknown => {
      const spec = stage.layerSpec(stage.root, "/Robot");
      assert.ok(spec !== null && spec.type === "prim");
      const v = (each: { customData: { value: ReadonlyMap<string, Value | null> } | null }): unknown => {
        const value = each.customData?.value.get("v");
        return value?.kind === "scalar" ? value.value : null;
      };
      return { prepended: spec.references?.prepended.map(v), deleted: spec.references?.deleted.map(v) };
    };
    for (const [customData, deleted] of [
      [{ type: "dictionary", value: { v: { type: "int", value: 3 } } }, 3],
      [undefined, null],
      [null, null],
      [{ type: "dictionary", value: {} }, null],
    ] as const) {
      using stage = layerstack.open({ identifier: "pair.usda", bytes: text.encode(prepended) });
      stage.apply([{ type: "removeReference", ...arc, ...(customData === undefined ? {} : { customData }) }]).release();
      assert.deepEqual(read(stage), { prepended: [1, 2], deleted: [deleted] }, JSON.stringify(customData));
    }
  });

  it("addReference authors custom data, and a payload takes none", async () => {
    using stage = await openScene();
    const arc = { path: "/World/Rock", asset: "./spare.usda", primPath: "/Part" };
    const note = { type: "dictionary", value: { note: { type: "string", value: "left" }, v: { type: "int", value: 1 } } } as const;
    stage.apply([
      { type: "addReference", ...arc, customData: note },
      { type: "addReference", ...arc, customData: { type: "dictionary", value: { v: { type: "int", value: 2 } } } },
      { type: "addReference", ...arc },
    ]).release();
    const spec = stage.layerSpec(stage.root, "/World/Rock");
    assert.ok(spec !== null && spec.type === "prim");
    assert.deepEqual(
      spec.references?.prepended.map((each) => (each.customData === null ? null : [...each.customData.value])),
      [
        [
          ["note", { kind: "scalar", type: "string", value: "left" }],
          ["v", { kind: "scalar", type: "int", value: 1 }],
        ],
        [["v", { kind: "scalar", type: "int", value: 2 }]],
        null,
      ],
      "three items: custom data is part of what a reference is",
    );
    assert.deepEqual(stage.attribute("/World/Rock.count")?.get(), { kind: "scalar", type: "int", value: 3 });
    // What was read is what an add authors: the first again adds nothing,
    // and moves that item to the back of the prepended ones, where the add
    // puts it (OpenUSD 26.11's `AddReference` of `{v = 1}` to prepended
    // `{v = 1}`, `{v = 2}` leaves `{v = 2}`, `{v = 1}`).
    stage.apply([{ type: "addReference", ...arc, customData: spec.references!.prepended[0]!.customData }]).release();
    const again = stage.layerSpec(stage.root, "/World/Rock");
    assert.ok(again !== null && again.type === "prim");
    assert.deepEqual(
      again.references?.prepended.map((each) => (each.customData === null ? null : [...each.customData.value.keys()])),
      [["v"], null, ["note", "v"]],
    );

    const before = stage.exportLayer(stage.root, "usda");
    const payload = { path: "/World/Rock", asset: "./spare.usda", primPath: "/Part", customData: note };
    assert.equal(failure(() => stage.apply([{ type: "addPayload", ...payload }])).code, "argument.invalid");
    assert.equal(failure(() => stage.apply([{ type: "removePayload", ...payload }])).code, "argument.invalid");
    assert.equal(failure(() => stage.apply([{ type: "addReference", ...arc, customData: { type: "int", value: 1 } } as unknown as Edit])).code, "value.kind");
    assert.deepEqual(stage.exportLayer(stage.root, "usda"), before, "a refused edit changes nothing");
    // `null` is no custom data, which a payload edit may say.
    stage.apply([{ type: "addPayload", ...payload, customData: null }]).release();
    const withPayload = stage.layerSpec(stage.root, "/World/Rock");
    assert.ok(withPayload !== null && withPayload.type === "prim");
    assert.deepEqual(withPayload.payloads?.prepended, [{ asset: "./spare.usda", primPath: "/Part", layerOffset: { offset: 0, scale: 1 }, customData: null }]);
  });

  it("removeReference with the custom data layerSpec read removes that reference, whatever the custom data holds, from USDA and from USDC", () => {
    // Each line is a reference of its own to OpenUSD 26.11 (its text
    // parser refuses equal items in one list): an `int` 1 is not a
    // `double` 1, a `string` not a `token` or an `asset`, and a
    // dictionary differs by an entry however deep.
    const entries = [
      "int i = 1",
      "double i = 1",
      "float i = 1",
      "half i = 1",
      "int64 i = 1",
      "uint i = 1",
      "uchar i = 1",
      "bool i = 1",
      "timecode i = 1",
      "double i = nan",
      "double i = inf",
      "float i = 0.1",
      "uint64 i = 18446744073709551615",
      'string i = "a \\"quoted\\" one"',
      'token i = "a \\"quoted\\" one"',
      "asset i = @./x.usda@",
      'string i = "./x.usda"',
      "dictionary i = {}",
      "dictionary i = {int z = 1; int a = 2; dictionary m = {int q = 1; int b = 2}}",
      "dictionary i = {int z = 1; int a = 2; dictionary m = {int q = 1; int b = 3}}",
      "int[] i = [1, 2, 3]",
      "double[] i = [1, 2, 3]",
      "float[] i = [1, 2, 3]",
      'string[] i = ["a", "b"]',
      'token[] i = ["a", "b"]',
      "asset[] i = [@a@, @b@]",
      "asset[] i = [@a@, @c@]",
      "double3 i = (1, 2, 3)",
      "float3 i = (1, 2, 3)",
      "int3 i = (1, 2, 3)",
      "half3 i = (1, 2, 3)",
      "matrix4d i = ((1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1))",
      "quatf i = (1, 0, 0, 0)",
      "quatd i = (1, 0, 0, 0)",
      "double3[] i = [(1, 2, 3), (4, 5, 6)]",
      "float3[] i = [(1, 2, 3), (4, 5, 6)]",
      "int z = 1; int a = 2",
    ];
    const items = [...entries.map((entry) => `@./a.usda@</A> (customData = {${entry}})`), "@./a.usda@</A>"];
    const usda = text.encode(`#usda 1.0\ndef "Robot" (\n    prepend references = [\n        ${items.join(",\n        ")}\n    ]\n) {\n}\n`);
    let usdc: Uint8Array;
    {
      using stage = layerstack.open({ identifier: "types.usda", bytes: usda });
      usdc = stage.exportLayer(stage.root, "usdc") as Uint8Array;
    }
    /** A value as text that tells any two of the values above apart; a dictionary's entries by key, as they have no order. */
    const show = (value: Value | null): string => {
      if (value === null) return "null";
      switch (value.kind) {
        case "scalar":
          return `${value.type} ${String(value.value)}`;
        case "tuple":
          return `${value.type} (${value.value.join(", ")})`;
        case "array":
          return `${value.type} [${[...(value.array.copy() as Iterable<unknown>)].join(", ")}]`;
        case "dictionary":
          return `{${[...value.value]
            .sort(([a], [b]) => (a < b ? -1 : 1))
            .map(([key, entry]) => `${key}: ${show(entry)}`)
            .join("; ")}}`;
        default:
          return `${value.kind} ${value.type}`;
      }
    };
    const read = (stage: Stage): { prepended: readonly AuthoredReference[]; deleted: readonly AuthoredReference[] } => {
      const spec = stage.layerSpec(stage.root, "/Robot");
      assert.ok(spec !== null && spec.type === "prim" && spec.references !== null);
      return spec.references;
    };
    for (const [identifier, bytes] of [
      ["types.usda", usda],
      ["types.usdc", usdc],
    ] as const) {
      for (let index = 0; index < items.length; index += 1) {
        using stage = layerstack.open({ identifier, bytes });
        const before = read(stage).prepended;
        assert.equal(before.length, items.length, `${identifier}: each is an item of its own`);
        const named = before[index]!;
        const what = `${identifier}: ${items[index]}`;
        stage
          .apply([{ type: "removeReference", path: "/Robot", asset: named.asset!, primPath: named.primPath!, layerOffset: named.layerOffset, customData: named.customData }])
          .release();
        const after = read(stage);
        assert.deepEqual(
          after.prepended.map((each) => show(each.customData)),
          before.filter((_, at) => at !== index).map((each) => show(each.customData)),
          `${what}: the others stay, in order`,
        );
        assert.deepEqual(after.deleted.map((each) => show(each.customData)), [show(named.customData)], `${what}: it is the one deleted`);
      }
    }
  });

  it("setVariantSelection, setActive, setInstanceable and setKind", async () => {
    using variant = await roundTrip(
      [{ type: "setVariantSelection", path: "/World", set: "shade", variant: null }],
      (stage) => {
        assert.equal(stage.prim("/World")?.variantSets()[0]?.selection, null);
      },
    );
    using active = await roundTrip([{ type: "setActive", path: "/World/Rock", active: false }], (stage) => {
      assert.equal(stage.prim("/World/Rock")?.active, false);
    });
    using instance = await roundTrip([{ type: "setInstanceable", path: "/Spare", instanceable: true }], (stage) => {
      assert.equal(stage.prim("/Spare")?.instance, true);
    });
    using kind = await roundTrip([{ type: "setKind", path: "/World", kind: "assembly" }], (stage) => {
      assert.deepEqual(stage.prim("/World")?.metadata("kind"), { kind: "scalar", type: "token", value: "assembly" });
    });
  });

  it("setMetadata and clearMetadata on prims and properties", async () => {
    using stage = await roundTrip(
      [
        { type: "setMetadata", path: "/World", key: "documentation", value: { type: "string", value: "the main one" } },
        { type: "setMetadata", path: "/World.size", key: "hidden", value: { type: "bool", value: true } },
      ],
      (stage) => {
        assert.deepEqual(stage.prim("/World")?.metadata("documentation"), {
          kind: "scalar",
          type: "string",
          value: "the main one",
        });
        assert.deepEqual(stage.attribute("/World.size")?.metadata("hidden"), { kind: "scalar", type: "bool", value: true });
      },
    );
    using cleared = await roundTrip([{ type: "clearMetadata", path: "/Spare", key: "documentation" }], (stage) => {
      assert.equal(stage.prim("/Spare")?.metadata("documentation"), null);
    });
  });

  it("setLayerMetadata and clearLayerMetadata author the target layer's metadata", async () => {
    using stage = await openScene();
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    const text = () => new TextDecoder().decode(stage.exportLayer(stage.root, "usda"));
    const receipt = stage.apply(
      [
        { type: "setLayerMetadata", key: "documentation", value: { type: "string", value: "moss on every rock" } },
        { type: "setLayerMetadata", key: "metersPerUnit", value: { type: "double", value: 0.01 } },
      ],
      stage.root,
    );
    assert.match(text(), /\(\n    defaultPrim = "World"\n    doc = "moss on every rock"\n/);
    assert.match(text(), /metersPerUnit = 0\.01/);
    // Stage metadata composes nothing: `/` changes info-only.
    assert.deepEqual([heard[0]?.resynced, heard[0]?.changedInfoOnly], [[], ["/"]]);
    assert.deepEqual(heard[0]?.primFields, [
      { prim: "/", field: "documentation" },
      { prim: "/", field: "metersPerUnit" },
    ]);
    receipt.undo().release();
    assert.doesNotMatch(text(), /moss on every rock|metersPerUnit/);
    stage.apply([{ type: "setLayerMetadata", key: "documentation", value: { type: "string", value: "kept" } }], stage.root).release();
    stage.apply([{ type: "clearLayerMetadata", key: "documentation" }], stage.root).release();
    assert.doesNotMatch(text(), /kept/);
  });
});

/** The root layer's USDA text. */
function usda(stage: Stage): string {
  return new TextDecoder().decode(stage.exportLayer(stage.root, "usda"));
}

describe("list, schema, copy and sublayer edits", () => {
  it("addTarget, removeTarget and clearTargets edit the target layer's list op", async () => {
    using added = await roundTrip(
      [{ type: "addTarget", path: "/World.lookAt", target: "/Spare", position: "backOfAppend" }],
      (stage) => {
        assert.deepEqual(stage.relationship("/World.lookAt")?.targets(), ["/World/Rock", "/Spare"]);
      },
    );
    using removed = await roundTrip([{ type: "removeTarget", path: "/World.lookAt", target: "/World/Rock" }], (stage) => {
      assert.deepEqual(stage.relationship("/World.lookAt")?.targets(), []);
    });
    using created = await roundTrip([{ type: "addTarget", path: "/Spare.aim", target: "/World" }], (stage) => {
      assert.equal(stage.relationship("/Spare.aim")?.custom, true, "created custom, as setTargets creates it");
      assert.deepEqual(stage.relationship("/Spare.aim")?.targets(), ["/World"]);
    });
    using cleared = await roundTrip([{ type: "clearTargets", path: "/World.lookAt" }], (stage) => {
      assert.deepEqual(stage.relationship("/World.lookAt")?.targets(), []);
      assert.match(usda(stage), /rel lookAt\n/, "the spec stays");
    });
  });

  it("addConnection, removeConnection and clearConnections need an attribute", async () => {
    using added = await roundTrip(
      [
        { type: "addConnection", path: "/World.size", source: "/Spare.count" },
        { type: "removeConnection", path: "/World.spin", source: "/Spare.count" },
      ],
      (stage) => {
        assert.match(usda(stage), /prepend double size\.connect = <\/Spare\.count>/);
        assert.match(usda(stage), /delete double spin\.connect = <\/Spare\.count>/);
      },
    );
    const receipt = added.apply([{ type: "clearConnections", path: "/World.size" }], added.root);
    assert.doesNotMatch(usda(added), /size\.connect/);
    receipt.undo().release();
    assert.match(usda(added), /size\.connect/);
    // Created in the same edits, the attribute has a type to connect.
    added
      .apply(
        [
          { type: "createAttribute", path: "/World.gain", typeName: "float" },
          { type: "addConnection", path: "/World.gain", source: "/Spare.count", position: "frontOfAppend" },
        ],
        added.root,
      )
      .release();
    assert.match(usda(added), /append float gain\.connect = <\/Spare\.count>/);
    const relationship = failure(() =>
      added.apply([{ type: "addConnection", path: "/World.lookAt", source: "/Spare.count" }], added.root),
    );
    assert.deepEqual([relationship.code, relationship.edit], ["edit.rejected.not_an_attribute", 0]);
    const undeclared = failure(() =>
      added.apply([{ type: "removeConnection", path: "/World.missing", source: "/Spare.count" }], added.root),
    );
    assert.equal(undeclared.code, "edit.rejected.undeclared_type");
  });

  it("applyAPI and removeAPI author apiSchemas, through any edit target", async () => {
    using stage = await roundTrip(
      [
        { type: "applyAPI", path: "/World/Rock", schema: "MaterialBindingAPI" },
        { type: "applyAPI", path: "/World/Rock", schema: "CollectionAPI", instance: "shiny" },
        // The schema just applied defines the attribute.
        {
          type: "setValue",
          path: "/World/Rock.collection:shiny:expansionRule",
          value: { type: "token", value: "expandPrims" },
        },
      ],
      (stage) => {
        const rock = stage.prim("/World/Rock");
        assert.deepEqual(rock?.appliedSchemas(), ["MaterialBindingAPI", "CollectionAPI:shiny"]);
        assert.equal(rock?.hasAPI("CollectionAPI", "shiny"), true);
      },
    );
    const removed = stage.apply([{ type: "removeAPI", path: "/World/Rock", schema: "MaterialBindingAPI" }], stage.root);
    assert.deepEqual(stage.prim("/World/Rock")?.appliedSchemas(), ["CollectionAPI:shiny"]);
    removed.undo().release();
    assert.deepEqual(stage.prim("/World/Rock")?.appliedSchemas(), ["MaterialBindingAPI", "CollectionAPI:shiny"]);

    // Inside the selected variant, the prim has it while the variant is selected.
    const light = stage.prim("/World")!.variantEditTarget("shade", "light");
    const inVariant = stage.apply([{ type: "applyAPI", path: "/World", schema: "MaterialBindingAPI" }], light);
    assert.match(usda(stage), /"light" \(\n\s+prepend apiSchemas = \["MaterialBindingAPI"\]/);
    assert.equal(stage.prim("/World")?.hasAPI("MaterialBindingAPI"), true);
    inVariant.undo().release();
    assert.equal(stage.prim("/World")?.hasAPI("MaterialBindingAPI"), false);

    const refused = [
      [{ type: "applyAPI", path: "/World", schema: "NoSuchAPI" }, "schema.cannot_apply"],
      [{ type: "applyAPI", path: "/World", schema: "CollectionAPI" }, "schema.cannot_apply"],
      [{ type: "applyAPI", path: "/Nowhere", schema: "MaterialBindingAPI" }, "prim.not_found"],
      [{ type: "removeAPI", path: "/Nowhere", schema: "MaterialBindingAPI" }, "prim.not_found"],
      [{ type: "applyAPI", path: "/World", schema: 3 }, "argument.invalid"],
    ] as const;
    for (const [edit, code] of refused) {
      assert.equal(failure(() => stage.apply([edit as unknown as Edit], stage.root)).code, code, JSON.stringify(edit));
    }
  });

  it("addInherit, addSpecialize and their removals edit the class arcs", async () => {
    using inherited = await roundTrip([{ type: "addInherit", path: "/Spare", primPath: "/World/Rock" }], (stage) => {
      assert.equal(stage.prim("/Spare")?.typeName, "Sphere", "the inherited class's type");
      assert.ok(stage.prim("/Spare")?.compositionArcs().some((arc) => arc.arc === "inherits"));
    });
    using specialized = await roundTrip(
      [{ type: "addSpecialize", path: "/Spare", primPath: "/World/Rock", position: "frontOfAppend" }],
      (stage) => {
        assert.match(usda(stage), /append specializes = <\/World\/Rock>/);
      },
    );
    using removed = await roundTrip(
      [
        { type: "removeInherit", path: "/Spare", primPath: "/World/Rock" },
        { type: "removeSpecialize", path: "/Spare", primPath: "/World/Rock" },
      ],
      (stage) => {
        assert.match(usda(stage), /delete inherits = <\/World\/Rock>/);
        assert.match(usda(stage), /delete specializes = <\/World\/Rock>/);
      },
    );
    const error = failure(() => removed.apply([{ type: "addInherit", path: "/Spare", primPath: "/World.size" }], removed.root));
    assert.deepEqual([error.code, error.edit], ["path.invalid", 0]);
  });

  it("addVariantSet, addVariant and removeVariantSet author variant sets", async () => {
    using stage = await roundTrip(
      [
        { type: "addVariant", path: "/World/Rock", set: "look", variant: "rough" },
        { type: "addVariant", path: "/World/Rock", set: "look", variant: "smooth" },
        { type: "addVariantSet", path: "/World/Rock", set: "size", position: "backOfAppend" },
      ],
      (stage) => {
        assert.deepEqual(stage.prim("/World/Rock")?.variantSets(), [
          { name: "look", selection: null, variants: ["rough", "smooth"] },
          { name: "size", selection: null, variants: [] },
        ]);
      },
    );
    // Author inside the new variant, then select it.
    const rough = stage.prim("/World/Rock")!.variantEditTarget("look", "rough");
    stage.apply([{ type: "createAttribute", path: "/World/Rock.grit", typeName: "double", value: { type: "double", value: 3 } }], rough).release();
    stage.setVariantSelection("/World/Rock", "look", "rough").release();
    assert.deepEqual(stage.attribute("/World/Rock.grit")?.get(), double(3));

    using removed = await roundTrip([{ type: "removeVariantSet", path: "/World", set: "shade" }], (stage) => {
      assert.equal(stage.attribute("/World.tint")?.get() ?? null, null, "the selected variant's opinions are gone");
      assert.match(usda(stage), /prepend variantSets = "shade"/, "the name stays listed, as OpenUSD leaves it");
    });
    const refused = [
      [{ type: "addVariant", path: "/World", set: "shade", variant: "two words" }, "path.invalid"],
      [{ type: "addVariantSet", path: "/World", set: "two words" }, "edit.rejected.invalid_variant_set_name"],
      [{ type: "addVariantSet", path: "/World", set: "look", position: "middle" }, "argument.invalid"],
    ] as const;
    for (const [edit, code] of refused) {
      const error = failure(() => removed.apply([edit as unknown as Edit], removed.root));
      assert.deepEqual([error.code, error.edit], [code, 0], JSON.stringify(edit));
    }
  });

  it("setSpecifier, setTypeName, and null to clear active and instanceable", async () => {
    using specifier = await roundTrip([{ type: "setSpecifier", path: "/World/Rock", specifier: "class" }], (stage) => {
      assert.equal(stage.prim("/World/Rock")?.specifier, "class");
      assert.equal(stage.prim("/World/Rock")?.abstract, true);
    });
    using typed = await roundTrip([{ type: "setTypeName", path: "/World/Rock", typeName: "Cube" }], (stage) => {
      assert.equal(stage.prim("/World/Rock")?.typeName, "Cube");
    });
    using untyped = await roundTrip([{ type: "setTypeName", path: "/World/Rock", typeName: null }], (stage) => {
      assert.equal(stage.prim("/World/Rock")?.typeName, null);
    });
    const authored = untyped.apply(
      [
        { type: "setActive", path: "/World/Rock", active: false },
        { type: "setInstanceable", path: "/Spare", instanceable: true },
      ],
      untyped.root,
    );
    const authoredText = usda(untyped);
    const cleared = untyped.apply(
      [
        { type: "setActive", path: "/World/Rock", active: null },
        { type: "setInstanceable", path: "/Spare", instanceable: null },
      ],
      untyped.root,
    );
    assert.equal(untyped.prim("/World/Rock")?.active, true, "the fallback again");
    assert.equal(untyped.prim("/Spare")?.instance, false);
    assert.doesNotMatch(usda(untyped), /active|instanceable/);
    const redo = cleared.undo();
    assert.equal(usda(untyped), authoredText);
    redo.undo().release();
    assert.doesNotMatch(usda(untyped), /active|instanceable/);
    authored.release();
    const refused = [
      [{ type: "setSpecifier", path: "/World", specifier: "maybe" }, "argument.invalid"],
      [{ type: "setTypeName", path: "/World" }, "argument.invalid"],
      [{ type: "setActive", path: "/World", active: "no" }, "argument.invalid"],
    ] as const;
    for (const [edit, code] of refused) {
      const error = failure(() => untyped.apply([edit as unknown as Edit], untyped.root));
      assert.deepEqual([error.code, error.edit], [code, 0], JSON.stringify(edit));
    }
  });

  it("setChildrenReorder and setPropertyOrder order children and properties, and null clears them", async () => {
    using stage = await roundTrip([{ type: "setChildrenReorder", path: "/", order: ["Spare", "World"] }], (stage) => {
      assert.deepEqual(stage.children("/"), ["/Spare", "/World"]);
    });
    using properties = await roundTrip(
      [{ type: "setPropertyOrder", path: "/World", order: ["spin", "size"] }],
      (stage) => {
        assert.match(usda(stage), /reorder properties = \["spin", "size"\]/);
      },
    );
    const before = usda(stage);
    const ordered = stage.apply([{ type: "setChildrenReorder", path: "/", order: null }], stage.root);
    assert.deepEqual(stage.children("/"), ["/World", "/Spare"]);
    ordered.undo().release();
    assert.equal(usda(stage), before);
    const refused = [
      [{ type: "setChildrenReorder", path: "/World", order: "Rock" }, "argument.invalid"],
      [{ type: "setPropertyOrder", path: "/World", order: [1] }, "argument.invalid"],
      [{ type: "setPropertyOrder", path: "/World.size", order: [] }, "path.invalid"],
    ] as const;
    for (const [edit, code] of refused) {
      const error = failure(() => stage.apply([edit as unknown as Edit], stage.root));
      assert.deepEqual([error.code, error.edit], [code, 0], JSON.stringify(edit));
    }
  });

  it("copySpec duplicates a prim or a property in the target layer", async () => {
    using stage = await roundTrip(
      [
        { type: "copySpec", path: "/World/Rock", to: "/World/Pebble" },
        { type: "copySpec", path: "/World.size", to: "/World.width" },
      ],
      (stage) => {
        assert.equal(stage.prim("/World/Pebble")?.typeName, "Sphere");
        assert.deepEqual(stage.attribute("/World.width")?.get(), double(2));
      },
    );
    const refused = [
      [{ type: "copySpec", path: "/World/Rock", to: "/World.rock" }, "edit.rejected.copy_between_kinds"],
      [{ type: "copySpec", path: "/World", to: "/World/Inner" }, "edit.rejected.copy_into_source"],
      [{ type: "copySpec", path: "/Part", to: "/Copy" }, "edit.rejected.no_such_spec"],
      [{ type: "copySpec", path: "/World", to: "World2" }, "path.invalid"],
    ] as const;
    for (const [edit, code] of refused) {
      const error = failure(() => stage.apply([edit], stage.root));
      assert.deepEqual([error.code, error.edit], [code, 0], JSON.stringify(edit));
    }
  });

  it("insertSublayer asks for its asset, and sublayers reorder, offset and go, with undo and redo", async () => {
    using stage = await openScene();
    const before = snapshot(stage);
    const history = new UndoHistory(stage);
    const extra = `#usda 1.0\ndef "Extra" {\n    int count = 5\n    double spin.timeSamples = {\n        0: 1,\n    }\n}\n`;
    const more = `#usda 1.0\ndef "Extra" {\n    int count = 6\n}\n`;
    const inserted = stage.apply(
      [
        { type: "insertSublayer", asset: "./extra.usda" },
        { type: "insertSublayer", asset: "./more.usda", index: 1, layerOffset: { offset: 10 } },
      ],
      stage.root,
    );
    history.record("add sublayers", inserted);
    assert.deepEqual(
      inserted.unavailable.map((need) => [need.identifier, need.usedBy]),
      [
        ["extra.usda", "sublayer"],
        ["more.usda", "sublayer"],
      ],
      "an inserted sublayer is asked for, as an added reference is",
    );
    assert.deepEqual(stage.sublayers(stage.root), [
      { asset: "./extra.usda", layerOffset: { offset: 0, scale: 1 } },
      { asset: "./more.usda", layerOffset: { offset: 10, scale: 1 } },
    ]);
    assert.equal(stage.prim("/Extra"), null, "not read yet");
    const source = mockSource({ "extra.usda": extra, "more.usda": more });
    await stage.resolve(source);
    assert.deepEqual(source.asked.sort(), ["extra.usda", "more.usda"]);
    assert.deepEqual(stage.attribute("/Extra.count")?.get(), { kind: "scalar", type: "int", value: 5 });

    history.record(
      "reorder",
      stage.apply(
        [
          {
            type: "setSublayers",
            sublayers: [{ asset: "./more.usda" }, { asset: "./extra.usda", layerOffset: { offset: 2, scale: 2 } }],
          },
        ],
        stage.root,
      ),
    );
    assert.deepEqual(stage.attribute("/Extra.count")?.get(), { kind: "scalar", type: "int", value: 6 });
    history.record(
      "offset",
      stage.apply([{ type: "setSublayerOffset", index: 1, layerOffset: { offset: 4 } }], stage.root),
    );
    assert.deepEqual(stage.attribute("/Extra.spin")?.timeSamples(), [4]);
    history.record("remove", stage.apply([{ type: "removeSublayer", index: 0 }], stage.root));
    assert.deepEqual(stage.attribute("/Extra.count")?.get(), { kind: "scalar", type: "int", value: 5 });

    for (let step = 0; step < 4; step += 1) history.undo();
    assert.deepEqual(stage.sublayers(stage.root), []);
    assert.equal(snapshot(stage), before, "undo restores the composed stage");
    for (let step = 0; step < 4; step += 1) history.redo();
    assert.deepEqual(stage.sublayers(stage.root), [
      { asset: "./extra.usda", layerOffset: { offset: 4, scale: 1 } },
    ]);
    assert.deepEqual(stage.attribute("/Extra.count")?.get(), { kind: "scalar", type: "int", value: 5 });

    const refused = [
      [{ type: "removeSublayer", index: 3 }, "edit.rejected.no_such_sublayer"],
      [{ type: "insertSublayer", asset: "./extra.usda" }, "edit.rejected.duplicate_sublayer"],
      [{ type: "insertSublayer", asset: "" }, "edit.rejected.empty_sublayer_asset"],
      [{ type: "insertSublayer", asset: "./x.usda", index: -1 }, "argument.invalid"],
      [{ type: "insertSublayer", asset: "./x.usda", layerOffset: { scale: 0 } }, "argument.invalid"],
      [{ type: "setSublayerOffset", index: 0 }, "argument.invalid"],
    ] as const;
    for (const [edit, code] of refused) {
      const error = failure(() => stage.apply([edit as unknown as Edit], stage.root));
      assert.deepEqual([error.code, error.edit], [code, 0], JSON.stringify(edit));
    }
    assert.equal(failure(() => stage.sublayers({} as never)).code, "layer.affinity");
  });
});

describe("values", () => {
  it("take typed arrays, nested arrays, bigints and values read back", async () => {
    using stage = await openScene();
    const receipt = stage.apply([
      { type: "createAttribute", path: "/World.points", typeName: "point3f[]" },
      { type: "setValue", path: "/World.points", value: { type: "point3f[]", value: new Float32Array([0, 1, 2, 3, 4, 5]) } },
      { type: "createAttribute", path: "/World.ids", typeName: "int64[]", value: { type: "int64[]", value: [9007199254740993n, -1n] } },
      { type: "createAttribute", path: "/World.big", typeName: "uint64", value: { type: "uint64", value: 18446744073709551615n } },
      { type: "createAttribute", path: "/World.uvs", typeName: "texCoord2f[]", value: { type: "texCoord2f[]", value: [[0, 1], [1, 0]] } },
      { type: "createAttribute", path: "/World.tags", typeName: "token[]", value: { type: "token[]", value: ["a", "b"] } },
      { type: "createAttribute", path: "/World.halves", typeName: "half[]", value: { type: "half[]", value: new Uint16Array([0x3c00]) } },
    ], stage.root);
    assert.deepEqual(Array.from(stage.attribute("/World.points")?.array()?.copy() as Float32Array), [0, 1, 2, 3, 4, 5]);
    assert.deepEqual(Array.from(stage.attribute("/World.ids")?.array()?.copy() as BigInt64Array), [9007199254740993n, -1n]);
    assert.deepEqual(stage.attribute("/World.big")?.get(), { kind: "scalar", type: "uint64", value: 18446744073709551615n });
    assert.deepEqual(Array.from(stage.attribute("/World.uvs")?.array()?.copy() as Float32Array), [0, 1, 1, 0]);
    assert.deepEqual(stage.attribute("/World.tags")?.array()?.copy(), ["a", "b"]);
    assert.deepEqual(Array.from(stage.attribute("/World.halves")?.array()?.copy() as Uint16Array), [0x3c00]);
    // A value read is sent back as it is.
    const points = stage.attribute("/World.points")?.get();
    assert.ok(points);
    stage.apply([{ type: "createAttribute", path: "/Spare.points", typeName: "point3f[]", value: points }], stage.root);
    assert.deepEqual(Array.from(stage.attribute("/Spare.points")?.array()?.copy() as Float32Array), [0, 1, 2, 3, 4, 5]);
    receipt.release();
  });

  it("fail with value codes naming the edit", async () => {
    using stage = await openScene();
    const cases: [Edit, string][] = [
      [{ type: "setValue", path: "/World.size", value: { type: "dubble", value: 1 } }, "value.unknown_type"],
      [{ type: "setValue", path: "/World.size", value: { type: "double3", value: [1, 2] } }, "value.shape"],
      [{ type: "setValue", path: "/World.size", value: { type: "int", value: 1.5 } }, "value.range"],
      [{ type: "setValue", path: "/World.size", value: { type: "int64", value: 2 ** 53 + 2 } }, "value.range"],
      [{ type: "setValue", path: "/World.size", value: { type: "double", value: "two" } }, "value.kind"],
      [{ type: "setValue", path: "/World.size", value: { type: "double", value: [1, "x"] } }, "value.kind"],
      [{ type: "setValue", path: "/World.size", value: { type: "float", value: 2 } }, "edit.rejected.type_mismatch"],
    ];
    for (const [edit, code] of cases) {
      const error = failure(() => stage.apply([{ type: "setActive", path: "/World", active: true }, edit], stage.root));
      assert.equal(error.code, code, JSON.stringify(edit));
      assert.equal(error.edit, 1, "the error names the edit");
      assert.equal(error.path, "/World.size");
      assert.equal(error.operation, "apply");
    }
    assert.equal(stage.prim("/World")?.active, true);
    assert.deepEqual(stage.attribute("/World.size")?.get(), double(2), "nothing applied");
  });
});

describe("applying", () => {
  it("checks edit shapes, layers and paths with codes", async () => {
    using stage = await openScene();
    using other = await openScene();
    const bad = [
      [{ type: "explode", path: "/World" }, "argument.invalid"],
      [{ type: "setActive", path: "/World", active: "yes" }, "argument.invalid"],
      [{ type: "definePrim", path: "/A", specifier: "maybe" }, "argument.invalid"],
      [{ type: "removePrim", path: "World" }, "path.invalid"],
      [{ type: "removePrim", path: "/World.size" }, "path.invalid"],
    ] as const;
    for (const [edit, code] of bad) {
      const error = failure(() => stage.apply([edit as unknown as Edit], stage.root));
      assert.equal(error.code, code, JSON.stringify(edit));
      assert.equal(error.edit, 0);
    }
    assert.equal(failure(() => stage.apply([], other.root)).code, "layer.affinity");
    const spare = stage.layers().find((layer) => layer.identifier === "spare.usda");
    assert.ok(spare);
    const outside = failure(() => stage.apply([{ type: "setActive", path: "/Part", active: false }], spare));
    assert.equal(outside.code, "layer.outside_stack");
    assert.match(outside.message, /editTarget/, "the error says how to edit it through its arc");
  });

  it("indexes change notices by namespace and exact field after undo", async () => {
    using stage = await openScene();
    const edit = stage.apply([
      { type: "setValue", path: "/World.size", value: { type: "double", value: 4 } },
      { type: "definePrim", path: "/World/Rocky", typeName: "Cube" },
    ]);
    const index = new ChangeIndex(edit.changes);
    edit.undo().release();
    assert.deepEqual(index.impact("/World.size"), {
      resynced: false, infoOnly: true, affected: true, subtreeAffected: true, fields: ["default"],
    });
    assert.equal(index.impact("/World").affected, true);
    assert.equal(index.impact("/World").infoOnly, false);
    assert.equal(index.impact("/").affected, false);
    assert.equal(index.impact("/").subtreeAffected, true);
    assert.equal(index.impact("/World/Rock").subtreeAffected, false);
    assert.equal(index.impact("/World/Rocky/Child.size").resynced, true);
    assert.throws(() => index.impact("relative"), TypeError);
    using override = stage.apply([{ type: "setValue", path: "/World/Rock.radius", value: { type: "double", value: 3 } }]);
    const property = new ChangeIndex(override.changes);
    assert.equal(property.impact("/World/Rock.radius").resynced, true);
    assert.equal(property.impact("/World/Rock").resynced, false);
    assert.equal(property.impact("/World/Rock").affected, true);
    assert.equal(property.impact("/World/Rock.visibility").affected, false);
  });

  it("undoes once, refuses another stage's receipt and a stale undo", async () => {
    using stage = await openScene();
    using other = await openScene();
    const first = stage.apply([{ type: "setValue", path: "/World.size", value: { type: "double", value: 3 } }], stage.root);
    assert.ok(first instanceof EditReceipt);
    assert.equal(first.target.layer, stage.root);
    assert.equal(first.target, stage.editTargetForLayer(stage.root), "the receipt names the target, interned");
    assert.deepEqual(first.layers, [stage.root]);
    assert.deepEqual(first.changes.changedInfoOnly, [], "nothing of the prim's own");
    assert.deepEqual(
      first.changes.changedProperties,
      [{ property: "/World.size", field: "default", metadata: null }],
      "the property field that changed",
    );
    assert.equal(failure(() => other.undo(first)).code, "receipt.affinity");
    using later = stage.apply([{ type: "setValue", path: "/World.size", value: { type: "double", value: 4 } }], stage.root);
    const stale = failure(() => first.undo());
    assert.equal(stale.code, "edit.stale");
    assert.equal(first.released, false, "a stale receipt stays undoable");
    assert.deepEqual(stage.attribute("/World.size")?.get(), double(4));
    later.undo().release();
    first.undo().release();
    assert.deepEqual(stage.attribute("/World.size")?.get(), double(2));
    assert.equal(failure(() => first.undo()).code, "receipt.released");
  });

  it("undoes several receipts as one atomic transaction", async () => {
    using stage = await openScene();
    const usda = () => new TextDecoder().decode(stage.exportLayer(stage.root, "usda"));
    const set = (path: string, value: number) =>
      stage.apply([{ type: "setValue", path, value: { type: "double", value } }], stage.root);
    const start = usda();
    const size = set("/World.size", 3);
    const spin = set("/World.spin", 3);
    assert.equal(failure(() => stage.undo([])).code, "argument.invalid");
    assert.equal(failure(() => stage.undo([size, size])).code, "argument.invalid");
    const outside = set("/World.size", 4);
    const after = usda();
    assert.equal(failure(() => stage.undo([size, spin])).code, "edit.stale");
    assert.equal(usda(), after, "the newer receipt was not undone either");
    assert.equal(size.released || spin.released, false, "a refused undo spends neither");
    outside.undo().release();
    const redo = stage.undo([size, spin]);
    assert.equal(usda(), start);
    assert.equal(size.released && spin.released, true);
    redo.undo().release();
    assert.deepEqual(stage.attribute("/World.spin")?.get(), double(3));
  });

  it("switches a variant and fetches the assets it needs", async () => {
    using stage = await openScene();
    const world = stage.prim("/World");
    assert.ok(world);
    assert.deepEqual(world.variantSets(), [{ name: "shade", selection: "light", variants: ["dark", "light"] }]);
    const receipt = stage.setVariantSelection(world, "shade", "dark");
    assert.deepEqual(
      receipt.unavailable.map((need) => [need.identifier, need.usedBy]),
      [["dark.usda", "reference"]],
    );
    assert.equal(stage.attribute("/World.tint")?.get() ?? null, null, "the variant's asset is not read yet");
    const source = mockSource(files);
    await stage.resolve(source);
    assert.deepEqual(source.asked, ["dark.usda"]);
    assert.deepEqual(stage.attribute("/World.tint")?.get(), { kind: "tuple", type: "color3f", value: [0.25, 0.25, 0.25] });
    receipt.undo().release();
    assert.deepEqual(stage.attribute("/World.tint")?.get(), { kind: "tuple", type: "color3f", value: [1, 1, 1] });
  });
});

describe("change listeners", () => {
  it("hear every change in order, after each call", async () => {
    using stage = await openScene();
    const heard: Changes[] = [];
    const stop = stage.onChange((changes) => heard.push(changes));
    const receipt = stage.apply([{ type: "definePrim", path: "/Garden" }], stage.root);
    assert.equal(heard.length, 1, "one recomposition");
    assert.deepEqual(heard[0]?.created, ["/Garden"]);
    assert.deepEqual(heard[0]?.removed, []);
    assert.deepEqual(heard[0]?.resynced, ["/Garden"]);
    receipt.undo().release();
    assert.deepEqual(heard[1]?.removed, ["/Garden"]);
    stage.setVariantSelection("/World", "shade", "dark").release();
    const before = heard.length;
    await stage.resolve(mockSource(files));
    assert.ok(heard.length > before, "loading the variant's asset is heard");
    stop();
    stage.apply([{ type: "setActive", path: "/Spare", active: false }], stage.root).release();
    assert.equal(heard.length, before + 1, "a removed listener hears nothing");
  });

  it("hear a new property spec as a resync of the property, not its prim", async () => {
    using stage = await openScene();
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    const receipt = stage.apply(
      [{ type: "createAttribute", path: "/World.weight", typeName: "double", value: { type: "double", value: 1 } }],
      stage.root,
    );
    assert.deepEqual(receipt.changes.resynced, []);
    assert.deepEqual(receipt.changes.changedInfoOnly, []);
    assert.deepEqual(receipt.changes.resyncedProperties, ["/World.weight"]);
    assert.deepEqual(heard.at(-1)?.resyncedProperties, ["/World.weight"]);
    receipt.undo().release();
    assert.deepEqual(heard.at(-1)?.resyncedProperties, ["/World.weight"], "removing the spec resyncs it too");
    stage.apply([{ type: "setValue", path: "/World.size", value: { type: "double", value: 3 } }], stage.root).release();
    assert.deepEqual(heard.at(-1)?.resyncedProperties, [], "a value of an existing spec is info-only");
  });

  it("keep going when one throws, and report it", async () => {
    using stage = await openScene();
    const reported: unknown[] = [];
    const host = globalThis as { reportError?: ((error: unknown) => void) | undefined };
    const saved = host.reportError;
    host.reportError = (error) => reported.push(error);
    try {
      const order: string[] = [];
      stage.onChange(() => {
        order.push("first");
        throw new Error("listener bug");
      });
      stage.onChange(() => order.push("second"));
      stage.apply([{ type: "setActive", path: "/Spare", active: false }], stage.root).release();
      assert.deepEqual(order, ["first", "second"]);
      assert.equal(reported.length, 1);
      const error = reported[0];
      assert.ok(error instanceof LayerstackError);
      assert.equal(error.code, "listener.failed");
      assert.ok(error.cause instanceof Error);
    } finally {
      host.reportError = saved;
    }
  });

  it("hear a listener's own edits after the current changes", async () => {
    using stage = await openScene();
    const heard: (readonly string[])[] = [];
    stage.onChange((changes) => {
      heard.push(changes.created);
      if (changes.created.includes("/Garden")) {
        stage.apply([{ type: "definePrim", path: "/Garden/Moss" }], stage.root).release();
      }
    });
    stage.apply([{ type: "definePrim", path: "/Garden" }], stage.root).release();
    assert.deepEqual(heard, [["/Garden"], ["/Garden/Moss"]]);
  });
});

describe("read-only roots", () => {
  const pack = (): Uint8Array =>
    usdz([
      ["root.usda", `#usda 1.0\ndef "Model" {\n    float height = 3\n}\n`],
    ]);

  it("refuse edits without a session layer", () => {
    using stage = layerstack.open({ identifier: "model.usdz", bytes: pack() });
    assert.equal(stage.editLayer, null);
    const error = failure(() => stage.apply([{ type: "setActive", path: "/Model", active: false }], stage.root));
    assert.equal(error.code, "layer.read_only");
    assert.equal(error.identifier, "model.usdz");
    assert.equal(failure(() => stage.setVariantSelection("/Model", "look", "a")).code, "layer.read_only");
  });

  it("take edits in an explicit session layer in front", () => {
    using stage = layerstack.open({ identifier: "model.usdz", bytes: pack() }, { editLayer: "session" });
    const session = stage.editLayer;
    assert.ok(session);
    assert.notEqual(session, stage.root);
    assert.equal(session.anonymous, true);
    assert.equal(session.readOnly, false);
    assert.equal(stage.isDirty(session), false, "a new session layer is clean, as SdfLayer::CreateAnonymous makes one");
    const receipt = stage.apply([{ type: "setValue", path: "/Model.height", value: { type: "float", value: 5 } }], session);
    assert.deepEqual(stage.attribute("/Model.height")?.get(), { kind: "scalar", type: "float", value: 5 });
    assert.equal(stage.isDirty(session), true);
    assert.equal(stage.isDirty(stage.root), false, "the package stays as it was read");
    const strongest = stage.attribute("/Model.height")?.explain()?.opinions[0];
    assert.equal(strongest?.layer, session);
    receipt.undo().release();
    assert.deepEqual(stage.attribute("/Model.height")?.get(), { kind: "scalar", type: "float", value: 3 });
    assert.equal(stage.isDirty(session), true, "undone, but changed since it was created, as in OpenUSD");
  });
});

describe("dictionary values", () => {
  it("author a nested dictionary whole, read it back and undo it", async () => {
    using stage = await openScene();
    const receipt = stage.apply([
      {
        type: "setMetadata",
        path: "/World",
        key: "customData",
        value: {
          type: "dictionary",
          value: {
            note: { type: "string", value: "moss" },
            inner: { type: "dictionary", value: new Map([["scale", { type: "double3", value: [1, 2, 3] }]]) },
          },
        },
      },
    ], stage.root);
    const read = stage.prim("/World")?.metadata("customData");
    assert.ok(read?.kind === "dictionary");
    assert.deepEqual([...read.value.keys()], ["inner", "note"], "ordered by key");
    assert.deepEqual(read.value.get("note"), { kind: "scalar", type: "string", value: "moss" });
    const inner = read.value.get("inner");
    assert.ok(inner?.kind === "dictionary");
    assert.deepEqual(inner.value.get("scale"), { kind: "tuple", type: "double3", value: [1, 2, 3] });
    receipt.undo().release();
    assert.equal(stage.prim("/World")?.metadata("customData"), null);
  });

  it("send a dictionary read from a stage back as it is", async () => {
    using stage = await openScene();
    stage
      .apply([
        {
          type: "setMetadata",
          path: "/World",
          key: "assetInfo",
          value: { type: "dictionary", value: { name: { type: "string", value: "rock" }, version: { type: "int", value: 2 } } },
        },
      ], stage.root)
      .release();
    const info = stage.prim("/World")?.metadata("assetInfo");
    assert.ok(info);
    stage.apply([{ type: "setMetadata", path: "/Spare", key: "assetInfo", value: info }], stage.root).release();
    assert.deepEqual(stage.prim("/Spare")?.metadata("assetInfo"), info);
    const saved = stage.save().written[0];
    assert.ok(saved);
    assert.match(new TextDecoder().decode(saved.bytes), /string name = "rock"/);
  });

  it("fail naming the entry and the edit", async () => {
    using stage = await openScene();
    const bad = await failure(() =>
      stage.apply([
        { type: "setKind", path: "/World", kind: "group" },
        {
          type: "setMetadata",
          path: "/World",
          key: "customData",
          value: { type: "dictionary", value: { count: { type: "int", value: 1.5 } } },
        },
      ], stage.root),
    );
    assert.equal(bad.code, "value.range");
    assert.equal(bad.edit, 1);
    assert.match(bad.message, /`count`/);
    const notMap = await failure(() =>
      stage.apply([
        { type: "setMetadata", path: "/World", key: "customData", value: { type: "dictionary", value: [1, 2] } as never },
      ], stage.root),
    );
    assert.equal(notMap.code, "value.kind");
    const cycle: { type: "dictionary"; value: Record<string, unknown> } = { type: "dictionary", value: {} };
    cycle.value.self = cycle;
    const deep = await failure(() =>
      stage.apply([{ type: "setMetadata", path: "/World", key: "customData", value: cycle as never }], stage.root),
    );
    assert.equal(deep.code, "value.shape");
    assert.equal(stage.prim("/World")?.metadata("customData"), null, "nothing was authored");
  });
});

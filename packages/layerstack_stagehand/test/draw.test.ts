// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// The draw list over a stage read through `@forest-rs/layerstack`: the same
// items, diffs and work counts as `layerstack_stagehand::DrawList`'s tests.
import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { loadLayerstack } from "@forest-rs/layerstack";
import type { Changes, Edit, Stage } from "@forest-rs/layerstack";
import { attributeValues, isMirrored, loadStagehand, vertexPositions } from "../dist/index.js";
import type { DrawDiff, DrawList, DrawScope } from "../dist/index.js";

const layerstack = await loadLayerstack();
const stagehand = await loadStagehand();

const SCENE = `#usda 1.0
def Xform "World" {
    def Xform "Rocks" {
        def Mesh "Rock" {
            int[] faceVertexCounts = [4]
            int[] faceVertexIndices = [0, 1, 2, 3]
            point3f[] points.timeSamples = {
                1: [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)],
                2: [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)],
            }
        }
        def Sphere "Pebble" {
            float primvars:heat = 1
            double radius = 0.5
        }
        def Sphere "Stone" {
            double radius = 0.5
        }
    }
    def Xform "Beacons" {
        def Xform "North" (
            instanceable = true
            prepend references = </Beacon>
        ) {
            double3 xformOp:translate = (1, 0, 0)
            uniform token[] xformOpOrder = ["xformOp:translate"]
        }
        def Xform "South" (
            instanceable = true
            prepend references = </Beacon>
        ) {
            double3 xformOp:translate = (-1, 0, 0)
            uniform token[] xformOpOrder = ["xformOp:translate"]
        }
    }
    def PointInstancer "Stones" {
        rel prototypes = </World/Stones/Prototypes/Stone>
        int[] protoIndices = [0, 0, 0]
        point3f[] positions = [(0, 0, 0), (1, 0, 0), (2, 0, 0)]
        def Scope "Prototypes" {
            def Cube "Stone" {
                double size = 0.25
            }
        }
    }
}
class Xform "Beacon" {
    def Cube "Post" {
        double size = 0.5
    }
    def Sphere "Bulb" {
        double radius = 0.25
    }
}
`;

/** A stage, its draw list after a refresh, and the diff of each edit. */
function fixture(scope?: DrawScope): { stage: Stage; list: DrawList; first: DrawDiff; edit(edits: Edit[]): DrawDiff } {
  const stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(SCENE) });
  const heard: Changes[] = [];
  stage.onChange((changes) => heard.push(changes));
  const list = stagehand.drawList(stage, { time: 1, ...(scope === undefined ? {} : { scope }) });
  const first = list.refresh();
  return {
    stage,
    list,
    first,
    edit(edits) {
      stage.apply(edits, stage.root);
      const diffs = heard.splice(0).map((changes) => list.applyChanges(changes));
      assert.equal(diffs.length, 1);
      return diffs[0]!;
    },
  };
}

function itemOf(list: DrawList, prim: string): number {
  const item = list.items().find((item) => item.prim === prim);
  assert.ok(item !== undefined, `no item draws ${prim}`);
  return item.id;
}

describe("draw lists", () => {
  it("excludes geometry per view and restores nested paths without stage edits", () => {
    const { stage, list } = fixture();
    const root = "/World/Rocks";
    const pebble = root + "/Pebble";
    const id = itemOf(list, pebble);
    const key = list.item(id)!.buffer;
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    try {
      assert.throws(() => list.setHidden([root, pebble + ".radius"], true), /invalid prim path/);
      assert.deepEqual(list.hiddenRoots(), []);
      const hide = list.setHidden([root, pebble, root], true);
      assert.equal(hide.work.itemsRead, 3);
      assert.equal(hide.visibility.length, 3);
      assert.deepEqual(hide.freed, []);
      assert.equal(list.hiddenBy(pebble), pebble);
      assert.equal(list.setHidden([root], true).work.itemsRead, 0);
      list.refresh();
      assert.equal(list.setHidden([root], false).visibility.length, 2);
      assert.equal(list.item(id)!.hidden, true);
      using other = stagehand.drawList(stage, { time: 1 });
      other.refresh();
      assert.equal(other.item(itemOf(other, pebble))!.hidden, false);
      assert.deepEqual(list.setHidden([pebble], false).visibility, [id]);
      assert.equal(list.item(id)!.buffer, key);
      assert.deepEqual(heard, []);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("selects one native proxy and an entire point instancer", () => {
    const { stage, list } = fixture();
    const north = "/World/Beacons/North/Post";
    const south = "/World/Beacons/South/Post";
    const roots = [north, "/World/Stones"];
    const id = itemOf(list, north);
    try {
      const hide = list.setHidden(roots, true);
      assert.equal(hide.work.itemsRead, 2);
      assert.equal(hide.instancesRemoved.length, 3);
      assert.deepEqual(list.item(id)!.instances, [south]);
      assert.equal(list.item(id)!.matrices[12], -1);
      assert.equal(list.setHidden(roots, false).instancesAdded.length, 3);
      assert.deepEqual(list.item(id)!.instances, [north, south]);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("routes only requested fields and keeps one subscription across repeated edits", () => {
    const { stage, list, first, edit } = fixture();
    try {
      for (const value of [2, 3]) {
        const ignored = edit([{ type: "setValue", path: "/World/Rocks/Pebble.primvars:heat", value: { type: "float", value } }]);
        assert.equal(ignored.work.channelLookups, 1);
        assert.equal(ignored.work.dependencyVisits, 0);
        assert.equal(ignored.work.itemsRead, 0);
        const radius = edit([{ type: "setValue", path: "/World/Rocks/Pebble.radius", value: { type: "double", value } }]);
        assert.equal(radius.work.dependencyVisits, 1);
        assert.equal(radius.work.dependencyEdges, first.work.dependencyEdges);
      }
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("group native instances and share equal shapes", () => {
    const { stage, list, first } = fixture();
    try {
      assert.equal(list.items().length, 6);
      assert.equal(first.added.length, 6);
      assert.equal(first.work.triangulations, 1);
      assert.equal(first.work.tessellations, 4);
      const post = list.item(itemOf(list, "/World/Beacons/North/Post"))!;
      assert.deepEqual(post.source, { kind: "prototype", prim: "/World/Beacons/North/Post", material: null });
      assert.deepEqual(post.instances, ["/World/Beacons/North/Post", "/World/Beacons/South/Post"]);
      // Row-vector matrices: the translation is the last row.
      assert.deepEqual([...post.matrices.subarray(12, 15)], [1, 0, 0]);
      assert.deepEqual([...post.matrices.subarray(28, 31)], [-1, 0, 0]);
      const pebble = list.item(itemOf(list, "/World/Rocks/Pebble"))!;
      assert.equal(pebble.buffer, list.item(itemOf(list, "/World/Rocks/Stone"))!.buffer);
      const stones = list.item(itemOf(list, "/World/Stones/Prototypes/Stone"))!;
      assert.deepEqual([...stones.ids!], [0n, 1n, 2n]);
      assert.equal(list.buffers(pebble.buffer)!.shape?.kind, "Sphere");
      const again = list.refresh();
      assert.deepEqual([again.added, again.removed, again.matrices, again.refilled, again.rebuilt], [[], [], [], [], []]);
      assert.equal(again.work.buffersReused, 6);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("read nothing for the stage's metadata", () => {
    const { stage, list, edit } = fixture();
    try {
      for (const [key, value] of [
        ["documentation", { type: "string", value: "rocks and beacons" }],
        ["metersPerUnit", { type: "double", value: 0.01 }],
        ["upAxis", { type: "token", value: "Z" }],
        ["startTimeCode", { type: "double", value: 1 }],
      ] as const) {
        const diff = edit([{ type: "setLayerMetadata", key, value }]);
        assert.deepEqual([diff.added, diff.removed, diff.matrices, diff.refilled, diff.rebuilt], [[], [], [], [], []], key);
        assert.equal(diff.work.itemsRead, 0, key);
        assert.equal(diff.work.itemsUntouched, 6, key);
        assert.equal(diff.work.primsTraversed, 0, key);
        assert.equal(diff.work.lightsRead + diff.work.camerasRead + diff.work.materialsRead, 0, key);
      }
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("draw a prim as the schema fallbackPrimTypes maps its type to, after the mapping changes", () => {
    const bytes = new TextEncoder().encode(`#usda 1.0
(
    fallbackPrimTypes = {
        token[] Future = ["Scope"]
    }
)
def Future "P" {
}
`);
    const stage = layerstack.open({ identifier: "future.usda", bytes });
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    const list = stagehand.drawList(stage, {});
    try {
      list.refresh();
      assert.deepEqual(list.items(), []);
      const mapping = (to: string) =>
        ({ type: "dictionary", value: { Future: { type: "token[]", value: [to] } } }) as const;
      stage.apply([{ type: "setLayerMetadata", key: "fallbackPrimTypes", value: mapping("Sphere") }], stage.root);
      for (const changes of heard.splice(0)) list.applyChanges(changes);
      const fresh = stagehand.drawList(stage, {});
      try {
        fresh.refresh();
        assert.deepEqual(
          list.items().map((item) => item.prim),
          fresh.items().map((item) => item.prim),
        );
        assert.deepEqual(
          list.items().map((item) => item.prim),
          ["/P"],
        );
      } finally {
        fresh.dispose();
      }
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("read nothing for a prim's own metadata", () => {
    const { stage, list, edit } = fixture();
    try {
      for (const path of ["/World/Rocks", "/World/Rocks/Rock"]) {
        const diff = edit([{ type: "setMetadata", path, key: "documentation", value: { type: "string", value: "granite" } }]);
        assert.deepEqual([diff.added, diff.removed, diff.matrices, diff.refilled, diff.rebuilt], [[], [], [], [], []], path);
        assert.equal(diff.work.itemsRead, 0, path);
        assert.equal(diff.work.primsTraversed, 0, path);
      }
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("touch only the item a property edit reaches", () => {
    const { stage, list, edit } = fixture();
    try {
      const pebble = itemOf(list, "/World/Rocks/Pebble");
      const diff = edit([{ type: "setValue", path: "/World/Rocks/Pebble.radius", value: { type: "double", value: 0.75 } }]);
      assert.deepEqual(diff.rebound, [pebble]);
      assert.equal(diff.buffersAdded.length, 1);
      assert.deepEqual(diff.freed, []);
      assert.equal(diff.work.dependencyVisits, 1);
      assert.equal(diff.work.itemsRead, 1);
      assert.equal(diff.work.itemsUntouched, 5);
      assert.equal(diff.work.tessellations, 1);
      assert.equal(diff.work.triangulations, 0);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("free a static mesh's plan once built, and build it again when an edit changes it", () => {
    const stage = layerstack.open({
      identifier: "static.usda",
      bytes: new TextEncoder().encode(`#usda 1.0
def Mesh "Tile" {
    int[] faceVertexCounts = [4]
    int[] faceVertexIndices = [0, 1, 2, 3]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
}
`),
    });
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    const list = stagehand.drawList(stage);
    try {
      const first = list.refresh();
      assert.equal(first.work.triangulations, 1);
      assert.equal(first.work.plansFreed, 1, "nothing the mesh reads can vary");
      const tile = list.item(itemOf(list, "/Tile"))!;
      // The buffers stay, copied out of the module and encoded.
      assert.equal(vertexPositions(list.buffers(tile.buffer)!.vertices).length, 12);
      // The same points again: the input's fingerprint matches, nothing is built.
      stage.apply(
        [{ type: "setValue", path: "/Tile.points", value: { type: "point3f[]", value: [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]] } }],
        stage.root,
      );
      const same = list.applyChanges(heard.splice(0)[0]!);
      assert.equal(same.work.buffersReused, 1);
      assert.equal(same.work.triangulations, 0);
      assert.deepEqual(same.rebuilt, []);
      stage.apply(
        [{ type: "setValue", path: "/Tile.points", value: { type: "point3f[]", value: [[0, 0, 2], [1, 0, 2], [1, 1, 2], [0, 1, 2]] } }],
        stage.root,
      );
      const diff = list.applyChanges(heard.splice(0)[0]!);
      // No plan to refill: built again, and freed again.
      assert.equal(diff.work.refills, 0);
      assert.equal(diff.work.triangulations, 1);
      assert.equal(diff.work.plansFreed, 1);
      assert.deepEqual(diff.rebuilt, [tile.buffer]);
      assert.equal(vertexPositions(list.buffers(tile.buffer)!.vertices)[2], 2);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("keep an animated mesh's plan", () => {
    const { stage, list, first } = fixture();
    try {
      // The rock's points are sampled over time; nothing else is a mesh.
      assert.equal(first.work.plansFreed, 0);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("refill an animated mesh at a new time without triangulating", () => {
    const { stage, list } = fixture();
    try {
      const rock = list.item(itemOf(list, "/World/Rocks/Rock"))!;
      const diff = list.setTime(2);
      assert.deepEqual(diff.refilled, [rock.buffer]);
      assert.deepEqual(diff.matrices, []);
      assert.equal(diff.work.refills, 1);
      assert.equal(diff.work.triangulations, 0);
      // Nothing the other items read is animated: none was read.
      assert.equal(diff.work.itemsRead, 1);
      assert.equal(diff.work.itemsUntouched, 5);
      assert.equal(diff.work.itemsTimeInvariant, 5);
      assert.equal(diff.work.buffersReused, 0);
      const buffers = list.buffers(rock.buffer)!;
      assert.equal(buffers.revision, 1);
      assert.ok([...vertexPositions(buffers.vertices)].every((p, i) => i % 3 !== 2 || p === 1));
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("read at a new time the items an edit animated, and no longer once it is undone", () => {
    const { stage, list, edit } = fixture();
    try {
      const [rock, pebble, stone] = ["Rock", "Pebble", "Stone"].map((name) => itemOf(list, `/World/Rocks/${name}`));
      const readAt = (time: number) => {
        const diff = list.setTime(time);
        assert.equal(diff.work.itemsRead + diff.work.itemsTimeInvariant, 6, "every item read or skipped");
        return diff;
      };
      // A single sample holds at every numeric time: the pebble is larger already.
      const sampled = edit([
        { type: "setValue", path: "/World/Rocks/Pebble.radius", value: { type: "double", value: 2 }, time: 3 },
      ]);
      assert.equal(sampled.work.itemsRead, 1);
      assert.deepEqual(sampled.rebound, [pebble]);
      assert.equal(readAt(3).work.itemsRead, 2, "the rock and the pebble");
      const cleared = edit([{ type: "clearValue", path: "/World/Rocks/Pebble.radius", time: 3 }]);
      assert.deepEqual(cleared.rebound, [pebble], "back to the radius at default");
      assert.equal(readAt(4).work.itemsRead, 1, "the rock alone");

      const moving = edit([
        { type: "setValue", path: "/World/Rocks.xformOpOrder", value: { type: "token[]", value: ["xformOp:translate"] } },
        { type: "createAttribute", path: "/World/Rocks.xformOp:translate", typeName: "double3", custom: false },
        { type: "setValue", path: "/World/Rocks.xformOp:translate", value: { type: "double3", value: [0, 5, 0] }, time: 5 },
        { type: "setValue", path: "/World/Rocks.xformOp:translate", value: { type: "double3", value: [0, 7, 0] }, time: 7 },
      ]);
      assert.equal(moving.work.itemsRead, 3, "the items beneath the rocks");
      const moved = readAt(7);
      assert.equal(moved.work.itemsRead, 3);
      assert.deepEqual(moved.matrices, [rock!, pebble!, stone!].sort((a, b) => a - b));

      edit([
        { type: "setValue", path: "/World/Beacons/North.visibility", value: { type: "token", value: "invisible" }, time: 6 },
      ]);
      const blinking = readAt(8);
      // The rocks (moving) and the beacon's post and bulb (blinking).
      assert.equal(blinking.work.itemsRead, 5);
      assert.equal(blinking.work.itemsTimeInvariant, 1, "the stones");
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("draw prims of schemas derived from Mesh or a shape, as Rust's IsA does", () => {
    const bytes = new TextEncoder().encode(`#usda 1.0
def Xform "Lab" {
    def RockMesh "Rock" {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    }
    def Boulder "Boulder" {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0)]
    }
    def Lamp "Lamp" {
        double radius = 0.25
    }
    def Robot "Robot" {
    }
}
`);
    const schemas = [
      { name: "RockMesh", base: "Mesh" },
      { name: "Boulder", base: "RockMesh" },
      { name: "Lamp", base: "Sphere" },
      { name: "Robot", base: "Xform" },
    ];
    const stage = layerstack.open({ identifier: "lab.usda", bytes }, { schemas });
    const list = stagehand.drawList(stage);
    try {
      const diff = list.refresh();
      assert.deepEqual(
        list.items().map((item) => item.prim),
        ["/Lab/Rock", "/Lab/Boulder", "/Lab/Lamp"],
        "the meshes and the sphere; the robot is an Xform",
      );
      assert.equal(diff.work.triangulations, 2);
      assert.equal(diff.work.tessellations, 1);
      const lamp = list.item(itemOf(list, "/Lab/Lamp"))!;
      assert.deepEqual(list.buffers(lamp.buffer)!.shape, { kind: "Sphere", radius: 0.25 });
      const boulder = list.item(itemOf(list, "/Lab/Boulder"))!;
      assert.equal(list.buffers(boulder.buffer)!.vertices.indices.length, 3);
    } finally {
      list.dispose();
      stage.free();
    }
    // Unregistered, the types are unknown and nothing is drawn.
    const plain = layerstack.open({ identifier: "lab.usda", bytes });
    const none = stagehand.drawList(plain);
    try {
      none.refresh();
      assert.deepEqual(none.items(), []);
    } finally {
      none.dispose();
      plain.free();
    }
  });

  it("change only matrices for an instancer edit", () => {
    const { stage, list, edit } = fixture();
    try {
      const stones = itemOf(list, "/World/Stones/Prototypes/Stone");
      const diff = edit([
        {
          type: "setValue",
          path: "/World/Stones.positions",
          value: { type: "point3f[]", value: new Float32Array([0, 0, 0, 0, 1, 0, 0, 2, 0]) },
        },
      ]);
      assert.deepEqual(diff.matrices, [stones]);
      assert.deepEqual([diff.added, diff.removed, diff.rebound, diff.buffersAdded, diff.refilled], [[], [], [], [], []]);
      assert.equal(diff.work.triangulations + diff.work.tessellations, 0);
      assert.equal(diff.work.itemsRead, 1);
      assert.equal(diff.work.matricesComputed, 3);
      assert.deepEqual([...list.item(stones)!.matrices.subarray(44, 47)], [0, 2, 0]);
      const hidden = edit([
        { type: "setValue", path: "/World/Stones.invisibleIds", value: { type: "int64[]", value: [1n] } },
      ]);
      assert.deepEqual(hidden.matrices, [stones]);
      assert.deepEqual([hidden.instancesAdded, hidden.instancesRemoved], [[], [{ item: stones, id: 1n }]]);
      assert.deepEqual([...list.item(stones)!.ids!], [0n, 2n]);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  // As `layerstack_stagehand`'s
  // `only_an_instancer_whose_instances_might_differ_is_derived_again`.
  it("derive again only an instancer whose instances might differ", () => {
    const text = `#usda 1.0
def PointInstancer "Turning" {
    rel prototypes = [</Turning/Protos/Lamp>]
    int[] protoIndices = [0, 0]
    point3f[] positions = [(0, 0, 0), (2, 0, 0)]
    quath[] orientations.timeSamples = {
        0: [(1, 0, 0, 0), (1, 0, 0, 0)],
        10: [(0, 0, 1, 0), (0, 0, 1, 0)],
    }
    def Scope "Protos" {
        def Xform "Lamp" {
            def Cube "Base" {
                double size = 0.5
                double3 xformOp:translate = (1, 0, 0)
                uniform token[] xformOpOrder = ["xformOp:translate"]
            }
            def SphereLight "Bulb" {
                double3 xformOp:translate = (0, 1, 0)
                uniform token[] xformOpOrder = ["xformOp:translate"]
            }
        }
    }
}
def PointInstancer "Hopping" {
    rel prototypes = [</Hopping/Protos/Rock>]
    int[] protoIndices = [0, 0]
    int64[] ids.timeSamples = {
        0: [1, 2],
        10: [2, 3],
    }
    point3f[] positions = [(0, 0, 4), (1, 0, 4)]
    def Scope "Protos" {
        def Sphere "Rock" {
            double radius = 0.1
        }
    }
}
`;
    const stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(text) });
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    const list = stagehand.drawList(stage, { time: 0 });
    try {
      assert.equal(list.refresh().work.instancersRederived, 2, "both discovered");
      const base = itemOf(list, "/Turning/Protos/Lamp/Base");
      const rock = itemOf(list, "/Hopping/Protos/Rock");
      const lights = list.lights().length;
      const diff = list.setTime(10);
      assert.equal(diff.work.instancersRederived, 1, "the hopping one alone");
      assert.deepEqual(diff.matrices, [base, rock].sort((a, b) => a - b));
      assert.deepEqual(diff.instancesAdded, [{ item: rock, id: 3n }]);
      assert.deepEqual(diff.instancesRemoved, [{ item: rock, id: 1n }]);
      assert.deepEqual([diff.lightsAdded, diff.lightsRemoved], [[], []]);
      assert.equal(diff.lightsChanged.length, lights, "every bulb turned");
      assert.deepEqual([...list.item(rock)!.ids!], [2n, 3n]);
      // A half turn about Y: the base, one along X, ends at -1.
      const turned = list.item(base)!.matrices[12]!;
      assert.ok(Math.abs(turned + 1) < 1e-12, `${turned}`);
      // Sampling the turning one's `protoIndices`: derived from then on.
      stage.apply([{ type: "setValue", path: "/Turning.protoIndices", value: { type: "int[]", value: new Int32Array([0]) }, time: 0 }], stage.root);
      for (const changes of heard.splice(0)) list.applyChanges(changes);
      assert.equal(list.setTime(0).work.instancersRederived, 2);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("recompute a moved instance's groups' matrices alone", () => {
    const { stage, list, edit } = fixture();
    try {
      const groups = [itemOf(list, "/World/Beacons/North/Post"), itemOf(list, "/World/Beacons/North/Bulb")].sort((a, b) => a - b);
      const diff = edit([
        { type: "setValue", path: "/World/Beacons/North.xformOp:translate", value: { type: "double3", value: [5, 0, 0] } },
      ]);
      assert.deepEqual(diff.matrices, groups);
      assert.equal(diff.work.itemsRead, 2);
      assert.equal(diff.work.localTransforms, 1);
      assert.equal(diff.work.triangulations + diff.work.tessellations, 0);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("read doubleSided again on its own, as a change of the item's material", () => {
    const { stage, list, edit } = fixture();
    try {
      const pebble = () => list.items().find((item) => item.prim === "/World/Rocks/Pebble")!;
      assert.equal(pebble().doubleSided, false, "unauthored: one-sided");
      const diff = edit([{ type: "setValue", path: "/World/Rocks/Pebble.doubleSided", value: { type: "bool", value: true } }]);
      assert.equal(pebble().doubleSided, true);
      assert.deepEqual(diff.materials, [pebble().id]);
      assert.deepEqual(diff.rebound, []);
      assert.equal(diff.work.triangulations + diff.work.tessellations, 0);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("hide items without dropping their buffers, and rebuild only a resynced subtree", () => {
    const { stage, list, edit } = fixture();
    try {
      const hidden = edit([
        { type: "setValue", path: "/World/Rocks.visibility", value: { type: "token", value: "invisible" } },
      ]);
      assert.equal(hidden.visibility.length, 3);
      assert.deepEqual(hidden.freed, []);
      assert.equal(hidden.work.itemsUntouched, 3);
      const off = edit([{ type: "setActive", path: "/World/Rocks", active: false }]);
      assert.equal(off.removed.length, 3);
      assert.equal(off.freed.length, 2);
      assert.equal(off.work.itemsUntouched, 3);
      const on = edit([{ type: "setActive", path: "/World/Rocks", active: true }]);
      assert.equal(on.added.length, 3);
      assert.equal(on.work.triangulations, 1);
      assert.equal(on.work.tessellations, 1);
      assert.equal(on.work.itemsUntouched, 3);
    } finally {
      list.dispose();
      stage.free();
    }
  });
});

describe("draw costs", () => {
  it("measure each buffer once and each instance, as the estimate reads them from counts", () => {
    const { stage, list } = fixture();
    try {
      const cost = list.cost();
      assert.equal(cost.basis, "measured");
      // A mesh and four shapes (the pebble and the stone share a sphere).
      assert.equal(cost.total.items, 6);
      assert.equal(cost.total.buffers, 5);
      // The rock, the pebble, the stone, two beacons' post and bulb, three stones.
      assert.equal(cost.total.instances, 10);
      assert.equal(cost.total.instanceBytes, 640);
      const rock = cost.items.find((item) => item.prim === "/World/Rocks/Rock")!;
      // One quad: two triangles over four vertices; in the compact format
      // snorm16 positions (8 bytes), snorm8 normals (4) and u16 indices
      // uploaded, vertex points held besides.
      assert.deepEqual(rock.geometry, { triangles: 2, vertices: 4, cpuBytes: 76, gpuBytes: 60 });
      const stones = cost.items.find((item) => item.prim === "/World/Stones/Prototypes/Stone")!;
      assert.equal(stones.instances, 3);
      assert.equal(stones.trianglesDrawn, 3 * stones.geometry.triangles);
      // Sorted by bytes uploaded, most first.
      const bytes = cost.items.map((item) => item.geometry.gpuBytes + item.instanceBytes);
      assert.deepEqual(bytes, [...bytes].sort((a, b) => b - a));
      // The estimate builds nothing and agrees for faces without holes.
      const estimate = list.estimate();
      assert.equal(estimate.basis, "estimated");
      assert.deepEqual(estimate.total, cost.total);
      assert.equal(list.estimate({ roots: ["/World/Rocks"] }).total.items, 3);
      assert.equal(list.items().length, 6);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("estimate face-varying primvars as split at every corner", () => {
    const stage = layerstack.open({
      identifier: "split.usda",
      bytes: new TextEncoder().encode(`#usda 1.0
def Mesh "Strip" {
    int[] faceVertexCounts = [4, 3]
    int[] faceVertexIndices = [0, 1, 2, 3, 1, 4, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (2, 0, 0)]
    texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 1), (0, 0), (1, 0), (1, 1)] (
        interpolation = "faceVarying"
    )
}
`),
    });
    const list = stagehand.drawList(stage);
    try {
      const estimate = list.estimate().items[0]!.geometry;
      assert.equal(estimate.triangles, 3);
      assert.equal(estimate.vertices, 7);
      list.refresh();
      const measured = list.cost().items[0]!.geometry;
      assert.equal(measured.triangles, 3);
      // Splitting merges equal corners: the estimate is a ceiling.
      assert.ok(measured.vertices <= estimate.vertices);
      assert.ok(measured.gpuBytes <= estimate.gpuBytes);
    } finally {
      list.dispose();
      stage.free();
    }
  });
});

describe("curve costs", () => {
  it("estimate swept curves' tubes, and lines without triangles", () => {
    const stage = layerstack.open({
      identifier: "curves.usda",
      bytes: new TextEncoder().encode(`#usda 1.0
def BasisCurves "Hair" {
    uniform token type = "cubic"
    uniform token basis = "bspline"
    int[] curveVertexCounts = [6]
    point3f[] points = [(0, 0, 0), (0, 1, 0), (0, 2, 0), (0, 3, 0), (0, 4, 0), (0, 5, 0)]
    float[] widths = [0.5] (interpolation = "constant")
}
`),
    });
    try {
      for (const style of ["lines", "swept"] as const) {
        const list = stagehand.drawList(stage, { curves: { style, samples: 8, sides: 6 } });
        try {
          const estimate = list.estimate().total;
          list.refresh();
          const measured = list.cost().total;
          assert.equal(estimate.triangles > 0, style === "swept", style);
          // Rough, but of the measurement's order.
          assert.ok(estimate.gpuBytes < 4 * measured.gpuBytes && measured.gpuBytes < 4 * estimate.gpuBytes, style);
        } finally {
          list.dispose();
        }
      }
    } finally {
      stage.free();
    }
  });
});

describe("draw scopes", () => {
  it("draw only beneath the roots, and ignore changes outside them", () => {
    const { stage, list, first, edit } = fixture({ roots: ["/World/Rocks"] });
    try {
      assert.equal(first.added.length, 3);
      assert.deepEqual(list.items().map((item) => item.prim).sort(), ["/World/Rocks/Pebble", "/World/Rocks/Rock", "/World/Rocks/Stone"]);
      const outside = edit([{ type: "setValue", path: "/World/Beacons/North.xformOp:translate", value: { type: "double3", value: [3, 0, 0] } }]);
      assert.deepEqual([outside.added, outside.removed, outside.matrices], [[], [], []]);
      assert.equal(outside.work.itemsRead, 0);
      const resynced = edit([{ type: "setActive", path: "/World/Beacons", active: false }]);
      assert.equal(resynced.work.primsTraversed, 0);
      const inside = edit([{ type: "setValue", path: "/World/Rocks/Pebble.radius", value: { type: "double", value: 0.75 } }]);
      assert.deepEqual(inside.rebound, [itemOf(list, "/World/Rocks/Pebble")]);
      // An ancestor's transform reaches the items beneath the root.
      const above = edit([
        { type: "setValue", path: "/World.xformOpOrder", value: { type: "token[]", value: ["xformOp:translate"] } },
        { type: "createAttribute", path: "/World.xformOp:translate", typeName: "double3", custom: false },
        { type: "setValue", path: "/World.xformOp:translate", value: { type: "double3", value: [0, 5, 0] } },
      ]);
      assert.equal(above.matrices.length, 3);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("keep a native prototype's instances in scope, and change scope incrementally", () => {
    const { stage, list } = fixture({ roots: ["/World/Beacons/South"] });
    try {
      const post = list.item(itemOf(list, "/World/Beacons/North/Post"))!;
      assert.deepEqual(post.instances, ["/World/Beacons/South/Post"]);
      const moved = list.setScope({ roots: ["/World/Stones", "/World/Rocks/Pebble"] });
      assert.equal(moved.removed.length, 2);
      assert.equal(moved.added.length, 2);
      assert.equal(list.item(itemOf(list, "/World/Stones/Prototypes/Stone"))!.ids!.length, 3);
      assert.deepEqual(list.scope, { roots: ["/World/Rocks/Pebble", "/World/Stones"], space: null });
      const nothing = list.setScope({ roots: [] });
      assert.equal(nothing.removed.length, 2);
      assert.equal(nothing.freed.length, 2);
      assert.equal(list.items().length, 0);
      const all = list.setScope({ roots: ["/"] });
      assert.equal(all.added.length, 6);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("draw a root inside a point instancer's prototype once, as it is", () => {
    const { stage, list, first, edit } = fixture({ roots: ["/World/Stones/Prototypes/Stone"], space: "/World/Stones/Prototypes/Stone" });
    try {
      assert.equal(first.added.length, 1);
      const stone = list.item(first.added[0]!)!;
      assert.deepEqual(stone.source, { kind: "gprim", path: "/World/Stones/Prototypes/Stone" });
      assert.equal(stone.matrices.length, 16);
      const resized = edit([{ type: "setValue", path: "/World/Stones/Prototypes/Stone.size", value: { type: "double", value: 0.5 } }]);
      assert.deepEqual(resized.rebound, [stone.id]);
      const placed = edit([{ type: "setValue", path: "/World/Stones.protoIndices", value: { type: "int[]", value: [0] } }]);
      assert.deepEqual([placed.added, placed.removed, placed.matrices], [[], [], []]);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  it("give matrices in the space of a prim, which then sits at the origin", () => {
    const { stage, list, edit } = fixture({ roots: ["/World/Beacons/South"], space: "/World/Beacons/South" });
    try {
      const post = list.item(itemOf(list, "/World/Beacons/North/Post"))!;
      assert.deepEqual([...post.matrices.subarray(12, 15)], [0, 0, 0]);
      const moved = edit([{ type: "setValue", path: "/World/Beacons/South.xformOp:translate", value: { type: "double3", value: [-4, 0, 0] } }]);
      assert.deepEqual(moved.matrices, []);
      assert.equal(list.cameras().length + list.lights().length, 0);
    } finally {
      list.dispose();
      stage.free();
    }
  });
});

describe("texture coordinate sets", () => {
  // A quad authoring `st` and `st1`, whose material reads `st1`, as
  // `layerstack_stagehand`'s `a_material_reading_another_uv_set_gets_its_channel`.
  const SCENE = `#usda 1.0
def Mesh "Plate" (
    prepend apiSchemas = ["MaterialBindingAPI"]
) {
    int[] faceVertexCounts = [3, 3]
    int[] faceVertexIndices = [0, 1, 2, 0, 2, 3]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 1)] (
        interpolation = "vertex"
    )
    texCoord2f[] primvars:st1 = [(0, 0), (2, 0), (2, 2), (0, 2), (5, 5), (5, 5)] (
        interpolation = "faceVarying"
    )
    rel material:binding = </Looks/Tiled>
}
def Scope "Looks" {
    def Material "Tiled" {
        token outputs:surface.connect = </Looks/Tiled/Surface.outputs:surface>
        token inputs:coordinates = "st1"
        def Shader "Surface" {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </Looks/Tiled/Texture.outputs:rgb>
            token outputs:surface
        }
        def Shader "Texture" {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @tile.png@
            float2 inputs:st.connect = </Looks/Tiled/Reader.outputs:result>
            float3 outputs:rgb
        }
        def Shader "Reader" {
            uniform token info:id = "UsdPrimvarReader_float2"
            string inputs:varname.connect = </Looks/Tiled.inputs:coordinates>
            float2 outputs:result
        }
    }
}
`;

  it("estimates additional texture coordinates and their vertex splits before refresh", () => {
    using stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(SCENE) });
    using list = stagehand.drawList(stage, { vertexFormat: "float32" });
    const estimated = list.estimate().total;
    assert.equal(list.items().length, 0);
    const first = list.refresh();
    assert.equal(first.work.materialsRead, 1);
    assert.deepEqual(estimated, list.cost().total);
    using edit = stage.apply([{ type: "setValue", path: "/Looks/Tiled.inputs:coordinates", value: { type: "token", value: "st" } }]);
    const next = list.estimate().total;
    list.refresh();
    assert.equal(next.vertices, 4);
    assert.deepEqual(next, list.cost().total);
  });

  it("give a mesh the sets its materials read, planned once", () => {
    const stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(SCENE) });
    const heard: Changes[] = [];
    stage.onChange((changes) => heard.push(changes));
    const list = stagehand.drawList(stage);
    try {
      const first = list.refresh();
      assert.equal(first.work.triangulations, 1);
      assert.equal(first.work.materialsRead, 1);
      const item = list.items()[0]!;
      const mesh = list.buffers(item.buffer)!.mesh;
      assert.deepEqual(
        mesh.uvSets.map((set) => set.name),
        ["st1"],
      );
      assert.equal(list.buffers(item.buffer)!.vertices.count, 6, "split where st1 differs");
      assert.deepEqual(mesh.report?.uvSets, [{ name: "st1", channel: { state: "used", interpolation: "faceVarying", indexed: false } }]);
      stage.apply([{ type: "setValue", path: "/Looks/Tiled.inputs:coordinates", value: { type: "token", value: "st" } }], stage.root);
      const diff = list.applyChanges(heard.at(-1)!);
      assert.deepEqual(diff.materialsChanged, ["/Looks/Tiled"]);
      assert.deepEqual(diff.rebuilt, [item.buffer]);
      assert.equal(diff.work.triangulations, 1);
      assert.deepEqual(list.buffers(item.buffer)!.mesh.uvSets, []);
      assert.equal(list.buffers(item.buffer)!.vertices.count, 4);
    } finally {
      list.dispose();
      stage.free();
    }
  });

  for (const hadChannel of [true, false]) {
    it(hadChannel ? "rebuilds when a UV edit splits a shared vertex" : "rebuilds when a requested UV set appears", () => {
      const authored = `    texCoord2f[] primvars:st1 = [(0, 0), (2, 0), (2, 2), (0, 2), (5, 5), (5, 5)] (
        interpolation = "faceVarying"
    )
`;
      const welded = authored.replace(
        "[(0, 0), (2, 0), (2, 2), (0, 2), (5, 5), (5, 5)]",
        "[(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)]",
      );
      // Time-varying geometry keeps the plan alive for the warm edit.
      const text = SCENE.replace(authored, hadChannel ? welded : "")
        .replace(
          "    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]",
          `    point3f[] points.timeSamples = {
        0: [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)],
        1: [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
    }`,
        ).replace(
          "    rel material:binding = </Looks/Tiled>",
          "    int[] primvars:st:indices = [0, 1, 2, 3]\n    rel material:binding = </Looks/Tiled>",
        );
      using stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(text) });
      using warm = stagehand.drawList(stage, { time: 0, vertexFormat: "float32" });
      warm.refresh();
      const key = warm.items()[0]!.buffer;
      assert.equal(warm.buffers(key)!.vertices.count, 4);
      const path = "/Plate.primvars:st1";
      const values = { type: "texCoord2f[]", value: [[0, 0], [1, 0], [1, 1], [0, 0], [2, 1], [0, 1]] } as const;
      const edits: Edit[] = hadChannel
        ? [{ type: "setValue", path, value: values }]
        : [
          { type: "createAttribute", path, typeName: "texCoord2f[]", custom: false, value: values },
          { type: "setMetadata", path, key: "interpolation", value: { type: "token", value: "faceVarying" } },
        ];
      const changes: Changes[] = [];
      const unsubscribe = stage.onChange((change) => changes.push(change));
      try {
        stage.apply(edits, stage.root).release();
      } finally {
        unsubscribe();
      }
      const diff = warm.applyChanges(changes[0]!);
      using fresh = stagehand.drawList(stage, { time: 0, vertexFormat: "float32" });
      fresh.refresh();
      const perCorner = (list: DrawList) => {
        const mesh = list.buffers(list.items()[0]!.buffer)!.mesh;
        const uv = mesh.uvSets.find((set) => set.name === "st1")?.values;
        return [...mesh.indices].map((vertex, corner) => ({
          face: mesh.triangleFaces[Math.floor(corner / 3)],
          point: mesh.vertexPoints?.[vertex],
          st: [...mesh.st!.subarray(2 * vertex, 2 * vertex + 2)],
          uv: uv === undefined ? null : [...uv.subarray(2 * vertex, 2 * vertex + 2)],
        }));
      };
      const corners = perCorner(warm);
      assert.deepEqual(corners, perCorner(fresh));
      assert.deepEqual(corners.filter((corner) => corner.point === 2), [
        { face: 0, point: 2, st: [1, 1], uv: [1, 1] },
        { face: 1, point: 2, st: [1, 1], uv: [2, 1] },
      ]);
      assert.equal(warm.buffers(key)!.vertices.count, 5);
      assert.deepEqual(diff.rebuilt, [key]);
      assert.equal(diff.work.refills, 0);
    });
  }

  /** A material reading the primvar `coordinates` names through a texture. */
  const reading = (name: string, coordinates: string) => `
    def Material "${name}" {
        token outputs:surface.connect = </Looks/${name}/Surface.outputs:surface>
        ${coordinates}
        def Shader "Surface" {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </Looks/${name}/Texture.outputs:rgb>
            token outputs:surface
        }
        def Shader "Texture" {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @tile.png@
            float2 inputs:st.connect = </Looks/${name}/Reader.outputs:result>
            float3 outputs:rgb
        }
        def Shader "Reader" {
            uniform token info:id = "UsdPrimvarReader_float2"
            string inputs:varname.connect = </Looks/${name}.inputs:coordinates>
            float2 outputs:result
        }
    }`;

  // As `a_prototypes_groups_plan_their_mesh_once_with_every_set`: two
  // instances of one card bound to materials reading different sets, two
  // groups drawing one buffer, planned once with both.
  it("plan a prototype's mesh once for every group's sets", () => {
    const text = `#usda 1.0
def Xform "World" {
    def Xform "North" (
        instanceable = true
        prepend references = </Card>
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {
        rel material:binding = </Looks/Near>
    }
    def Xform "South" (
        instanceable = true
        prepend references = </Card>
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {
        rel material:binding = </Looks/Far>
    }
}
class Xform "Card" {
    def Mesh "Face" {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
        texCoord2f[] primvars:st1 = [(0, 0), (2, 0), (2, 2), (0, 2)] (
            interpolation = "vertex"
        )
        texCoord2f[] primvars:st2 = [(0, 0), (3, 0), (3, 3), (0, 3)] (
            interpolation = "vertex"
        )
    }
}
def Scope "Looks" {${reading("Near", 'token inputs:coordinates = "st1"')}${reading("Far", 'token inputs:coordinates = "st2"')}
}
`;
    const stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(text) });
    const list = stagehand.drawList(stage);
    try {
      const first = list.refresh();
      assert.equal(first.added.length, 2, "one group per material");
      assert.equal(first.work.triangulations, 1, "planned once");
      assert.deepEqual(first.rebuilt, []);
      const [a, b] = list.items();
      assert.equal(a!.buffer, b!.buffer);
      assert.deepEqual(
        list.buffers(a!.buffer)!.mesh.uvSets.map((set) => set.name),
        ["st1", "st2"],
      );
    } finally {
      list.dispose();
      stage.free();
    }
  });

  // As `set_time_follows_a_varname_that_varies`: `setTime` plans the mesh
  // again with the set a varying `varname` names, and that set's samples
  // then refill it.
  it("follow a varname that varies over time", () => {
    const text = `#usda 1.0
def Mesh "Plate" (
    prepend apiSchemas = ["MaterialBindingAPI"]
) {
    int[] faceVertexCounts = [4]
    int[] faceVertexIndices = [0, 1, 2, 3]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    texCoord2f[] primvars:st1 (
        interpolation = "vertex"
    )
    texCoord2f[] primvars:st1.timeSamples = {
        0: [(0, 0), (2, 0), (2, 2), (0, 2)],
        20: [(0, 0), (4, 0), (4, 4), (0, 4)],
    }
    rel material:binding = </Looks/Shifting>
}
def Scope "Looks" {${reading("Shifting", 'token inputs:coordinates.timeSamples = {0: "st", 10: "st1"}')}
}
`;
    const stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(text) });
    const list = stagehand.drawList(stage, { time: 0 });
    try {
      list.refresh();
      const key = list.items()[0]!.buffer;
      assert.deepEqual(list.buffers(key)!.mesh.uvSets, []);
      let diff = list.setTime(10);
      assert.deepEqual(diff.materialsChanged, ["/Looks/Shifting"]);
      assert.deepEqual(diff.rebuilt, [key]);
      assert.equal(diff.work.triangulations, 1);
      let [set] = list.buffers(key)!.vertices.uvSets;
      assert.equal(set!.name, "st1");
      // Beyond half floats' limit: kept f32.
      assert.equal(set!.attribute.type, "float32");
      assert.deepEqual([...attributeValues(set!.attribute).subarray(4, 6)], [3, 3], "st1 between samples");
      // `st1` is drawn now, and its samples make the mesh read again.
      diff = list.setTime(20);
      assert.deepEqual(diff.refilled, [key]);
      assert.equal(diff.work.triangulations, 0);
      [set] = list.buffers(key)!.vertices.uvSets;
      assert.deepEqual([...attributeValues(set!.attribute).subarray(4, 6)], [4, 4]);
      // And back: planned again without it.
      diff = list.setTime(0);
      assert.deepEqual(diff.rebuilt, [key]);
      assert.deepEqual(list.buffers(key)!.mesh.uvSets, []);
    } finally {
      list.dispose();
      stage.free();
    }
  });
});

it("a disposed list cannot acquire plans again, even after its stage is freed", () => {
  const { list, stage } = fixture();
  list.dispose();
  list.dispose();
  assert.deepEqual(list.items(), []);
  assert.throws(() => list.refresh(), { code: "draw_list.disposed" });
  stage.free();
  assert.throws(() => list.refresh(), { code: "draw_list.disposed" });
  assert.throws(() => list.setTime(1), { code: "draw_list.disposed" });
  assert.throws(() => list.estimate(), { code: "draw_list.disposed" });
});

it("reports winding per drawn instance, including paired reflections", () => {
  const scene = SCENE.replace("int[] protoIndices", "float3[] scales = [(1, 1, 1), (-1, 1, 1), (1, -1, -1)]\n        int[] protoIndices");
  using stage = layerstack.open({ identifier: "scene.usda", bytes: new TextEncoder().encode(scene) });
  using list = stagehand.drawList(stage);
  list.refresh();
  const item = list.items().find((item) => item.source.kind === "pointInstancer")!;
  assert.deepEqual([0, 1, 2].map((index) => isMirrored(item, index)), [false, true, false]);
  for (const index of [-1, 0.5, 3]) assert.throws(() => isMirrored(item, index), { code: "argument.invalid" });
});

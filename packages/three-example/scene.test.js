// Copyright 2027 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { openBoat } from "./scene.js";

test("change a USD variant and a point sample, then undo both in Three.js", async t => {
  const bytes = await readFile(new URL("./boat.usda", import.meta.url));
  const work = [];
  const boat = await openBoat(bytes, counters => work.push(counters));
  t.after(() => boat.dispose());
  const { geometry } = boat;
  const colors = () => geometry.getAttribute("color").array.slice();
  const original = colors();
  assert.equal(boat.finish, "coral");
  assert.equal(geometry.boundingBox.max.y, 3.25);
  boat.changeFinish();
  assert.equal(boat.finish, "lagoon");
  assert.notDeepEqual(colors(), original);
  const index = geometry.index;
  boat.changeSails();
  assert.equal(geometry.boundingBox.max.y, 2.25);
  assert.equal(work.at(-1).triangulations, 0);
  assert.equal(work.at(-1).refills, 1);
  assert.equal(geometry.index, index);
  boat.undo();
  assert.equal(geometry.boundingBox.max.y, 3.25);
  boat.undo();
  assert.deepEqual(colors(), original);
  assert.equal(boat.canUndo, false);
});

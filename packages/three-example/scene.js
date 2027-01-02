// Copyright 2027 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import { loadLayerstack, UndoHistory } from "@forest-rs/layerstack";
import { loadStagehand, readPoints } from "@forest-rs/layerstack_stagehand";
import { BufferAttribute, BufferGeometry } from "three";

// One mesh at the origin, no external assets. Stagehand packs the face colors
// into vertices. Three owns the attributes, which survive Stagehand refills.
export async function openBoat(bytes, onUpdate) {
  const [usd, stagehand] = await Promise.all([loadLayerstack(), loadStagehand()]);
  const stage = usd.open({ identifier: "boat.usda", bytes });
  const list = stagehand.drawList(stage, { time: 0, vertexFormat: "float32" });
  const geometry = new BufferGeometry();
  const history = new UndoHistory(stage, { limit: 50 });

  function update(diff) {
    const [item] = list.items();
    const key = item.buffer;
    const { mesh } = list.buffers(key);
    if (diff.buffersAdded.includes(key) || diff.rebuilt.includes(key)) {
      if (geometry.index) geometry.dispose();
      geometry.setIndex(new BufferAttribute(mesh.indices.slice(), 1));
      geometry.setAttribute("position", new BufferAttribute(mesh.positions.slice(), 3));
      geometry.setAttribute("color", new BufferAttribute(mesh.colors.slice(), 3));
    } else if (diff.refilled.includes(key)) {
      for (const [name, values] of [["position", mesh.positions], ["color", mesh.colors]]) {
        const attribute = geometry.getAttribute(name);
        attribute.array.set(values);
        attribute.needsUpdate = true;
      }
    }
    geometry.computeBoundingBox();
    geometry.computeBoundingSphere();
    onUpdate(diff.work);
  }

  update(list.refresh());
  const stop = stage.onChange(changes => update(list.applyChanges(changes)));
  // The two authored time samples supply the tall and short sail shapes.
  const shapes = [0, 1].map(time => readPoints(stage, "/Boat", { time }));
  return {
    geometry,
    get finish() { return stage.prim("/Boat").variantSets()[0].selection; },
    get tall() { return geometry.boundingBox.max.y === 3.25; },
    get canUndo() { return history.canUndo; },
    changeFinish() {
      const next = this.finish === "coral" ? "lagoon" : "coral";
      history.record("Change finish", stage.setVariantSelection("/Boat", "finish", next));
    },
    changeSails() {
      const points = this.tall ? shapes[1] : shapes[0];
      history.record("Change sail height", stage.apply([{
        type: "setValue", path: "/Boat.points", time: 0,
        value: { type: "point3f[]", value: points },
      }]));
    },
    undo() { history.undo().release(); },
    dispose() {
      stop();
      history.release();
      geometry.dispose();
      list.dispose();
      stage.free();
    },
  };
}

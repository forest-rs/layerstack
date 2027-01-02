# A live USD mesh in Three.js

[**Launch the paper boat**](https://forest-rs.github.io/layerstack/three-example/) · [All live examples](https://forest-rs.github.io/layerstack/)

Change the paper boat's color, lower its sails and undo both edits.
The buttons edit a USD stage. Three.js renders the result using WebGL 2.
The example installs published npm packages with their Wasm files. You
only need Node.js 22.18 or later and npm.

[![The paper boat with the coral finish selected](boat.png)](https://forest-rs.github.io/layerstack/three-example/)

From the repository root, run

```sh
cd packages/three-example
npm ci
npm run dev
```

Open the local URL Vite prints. Drag to orbit. Choose **Use lagoon** to
switch the `finish` variant, then **Lower sails** to author a point sample.
Watch the work counters. The point edit refills one buffer and triangulates
zero meshes. Choose **Undo** twice to restore the original scene.

## Follow the data

1. [boat.usda](boat.usda) contains one mesh in world space. Each finish
   authors a uniform `displayColor` per face. Two point samples describe
   the sail heights.
2. [scene.js](scene.js) opens the stage and asks Stagehand for a retained
   draw list at time zero. It requests `float32` vertices so Three.js can
   use ordinary position and color attributes. Lowering the sails copies
   the second sample into the first. Undo restores the previous opinion.
3. The stage's change listener calls `list.applyChanges`. A refill preserves
   the index buffer. Copy the new arrays into the existing attributes, mark
   them for upload and update bounds. A rebuild can change vertex sharing
   and replaces the attributes and index.
4. [main.js](main.js) draws the boat and adds water and orbit controls.
   [scene.test.js](scene.test.js) checks the same geometry without a GPU.
   Run `npm test` for that test or `npm run build` for a static site.

This example assumes one persistent mesh with no transforms or external
assets. The [scene editor](../editor/) handles multiple items, transforms,
materials, texture loading and instances. Its viewport requires WebGPU.

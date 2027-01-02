# Layerstack demo

[**Run the walkthrough**](https://forest-rs.github.io/layerstack/demo/) · [All live examples](https://forest-rs.github.io/layerstack/)

A browser demo of [`@forest-rs/layerstack`](../layerstack): a walkthrough
of its API in plain DOM, with no 3D and no UI framework, so what it shows
is the stage itself: composition, explanations, edits and what crosses
the boundary. The scene editor, with a three.js viewport drawn through
`@forest-rs/layerstack_stagehand`, is [`packages/editor`](../editor).

To run locally, install the [web build tools](../../docs/web.md#build-the-workspace-examples)
and follow the [commands below](#run-the-walkthrough). Select **Run step 2**
to inspect the inherited radius, then **Run the rest** to see all the edits.
For a smaller example with just npm, try the [Three.js boat](../three-example/).

It opens the layered sample in `public/scene/`: a root layer; a sublayer
with a class the rock inherits and a lamp (a sphere light) whose `aim`
names the robot and whose `flicker` is sampled, then blocked at time 24; a
robot referenced from its own file, which binds it a material with a
preview surface shader reading its finish's `displayColor`, with a variant
set whose `chrome` variant references an asset fetched only when it is
selected; two instances of a beacon, which share one prototype; a ground;
and a spot (a disk light) light-linked to the robot alone: its
`collection:lightLink` includes `/World/Robot` with `includeRoot = false`.

Panels: the prim tree (instances, instance proxies and composition errors
badged), the
attribute inspector (the variant dropdowns, the time to read at, the
relationships and their targets, the bound material with the binding that
decides it and its surface shader's inputs, the prim's collections (a
light's `lightLink` and `shadowLink`) with the prims of the tree each
includes, by `Stage.collectionMembership`, an edit field, and rename and
delete), the
explanation (every opinion with its layer, arc and role, the value's source,
and an "Edit here" button that points the edit field at where the opinion
lives, through the arc that reaches it, and the prim's composition errors),
the layers (dirty, edit layer, a mute toggle, save and reopen), the undo
and redo steps of the editor's `UndoHistory` (each step's label and the
layers it writes), the asset loop (want, fetch, supply, load), the change
log (with the layers each change muted or unmuted), and the transfer
counters in the header. The layers panel shows which layers are muted from
the changes the stage reports (`Changes.mutedIdentifiers` and
`unmutedIdentifiers`), not by asking the stage again.

The script runs fifteen steps, one button each:

1. Open the sample: the stage wants its sublayer, the robot's reference and
   the beacon's (once, for both instances), and `resolve` fetches them.
2. Select the rock: its radius is inherited from `/Shape` in the sublayer.
3. Override the radius in the edit layer (`scene.usda`): the local opinion
   contributes, the inherited one is shadowed.
4. Switch the robot to `chrome`: the variant wants `assets/chrome.usda`,
   which the editor fetches, supplies and loads step by step. The
   inspector shows the robot's material: its asset binds
   `/World/Robot/Looks/Paint`, whose surface shader's `diffuseColor`
   connects to a reader of the `displayColor` primvar the finish authors.
5. Undo both, then redo the override.
6. Define `/World/Pebble` as a `Sphere` and set its `radius` in one edit:
   the attribute is typed by the schema of a prim the same edit defines.
7. Retype the pebble as a `Cube` and set its `size` in one edit: the new
   type's attribute; the radius it authored stays.
8. Edit the robot asset through its reference: the robot's `height` comes
   from `assets/robot.usda`, and that opinion's `editTarget` writes
   `/Robot.height` in the asset (`stage.apply(edits, opinion.editTarget)`),
   with the stage path `/World/Robot.height`. The asset is dirty, not
   `scene.usda`, and every prim referencing it reads 1.5.
9. Rename the robot to `Rover` (`Stage.move`): the variant set and the
   specs inside its variants move with it, so the painted color now comes
   from `/World/Rover{finish=painted}`, and the lamp's `aim` in the
   sublayer is repaired, so one rename edits two layers. It is one entry
   on the undo stack, which shows the path the rename leaves naming
   `/World/Robot` (`EditReceipt.unrepaired`): the unselected chrome
   finish's `mirrors`, which OpenUSD does not repair either. The
   reference's edit target from step 8 is stale now (`target.stale`): no
   arc of `/World/Robot` maps it.
10. Read the lamp's `flicker` at time 30: the explanation names the time
    samples as the source, held from 24, where a block is authored, so
    there is no value. At time 6 it reads 0.5, between the samples at 0
    and 12.
11. Explain `/World/Beacons/North/Bulb`, an instance proxy: its radius
    comes from `assets/beacon.usda` through North's reference.
12. Save: the three dirty layers are downloaded, and the root is opened again
    from the downloaded bytes, the rest fetched; every edit is there (the
    asset's height included), and
    the reopened stage explains the instance proxy as the edited live
    stage did.
13. Mute the robot asset (`Stage.muteLayer`): the rover's color keeps only
    the painted variant's opinion, its height and its `Body` and `Head`
    are gone, and the rover reports its reference to the muted asset
    (`composition.muted_asset`), in the explanation and as a tree badge.
    The stage still holds the layer. Its Unmute in the layers panel
    brings every opinion back in one change and fetches nothing. Muting
    is not an edit: the undo stack is empty.
14. Document the stage: the root layer's `documentation`, stage metadata
    that composes nothing. The change record lists `/` info-only and
    resyncs nothing.
15. Light the ground with the spot too: one edit adds `/World/Ground` to
    the spot's `collection:lightLink:includes` (the robot's target, the
    rover since the rename, is kept). The inspector asks the collection's
    membership of every prim of the tree (`Stage.collectionMembership`):
    the rover, which has no children while its asset is muted, and the
    ground. Its `shadowLink`, and the lamp's links, include every prim by
    their `includeRoot = true` fallback.

`scripts/acceptance.ts` runs the same steps headless in Node, reading the
sample from disk, and checks the values and explanations, the receipts,
the change records and the saved layers' bytes after each one, and that
the transfer counters grow by exactly the layers' bytes: the sources the
host supplied in, the saved layers out. Then it unmutes the robot asset as
the layers panel's toggle does, deletes the pebble as the inspector's
Delete does, and undoes the delete; CI runs it.

## Run the walkthrough

From the `packages/demo` directory, run

```sh
(cd ../layerstack && npm ci && npm run build:wasm && npm run build)
npm ci
npm run dev          # the demo at http://localhost:5173
npm run build        # type-check, then vite build into dist/
npm run acceptance   # the steps, headless
```

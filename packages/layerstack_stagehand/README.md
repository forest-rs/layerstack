# @forest-rs/layerstack_stagehand

Render-ready mesh buffers from a [Layerstack](https://github.com/forest-rs/layerstack)
stage, in the browser or Node: triangles as Hydra fans them (concave faces
ear-clipped), vertices split for face-varying normals, `st`,
`displayColor` and the other texture coordinate sets the materials read
(`uvSets`: `st1`, `uv`, each a channel of its own), authored or smooth normals, one draw range per
`materialBind` subset, a report to check it all by, and tessellated implicit
shapes (the `_1` cylinder and capsule included), and a draw list kept up
to date from the stage's change records.

[Try the Three.js boat](https://forest-rs.github.io/layerstack/three-example/) or
[read its source](https://github.com/forest-rs/layerstack/tree/main/packages/three-example)
for a complete example using published packages. The
[web guide](https://github.com/forest-rs/layerstack/blob/main/docs/web.md)
covers asset loading, buffer ownership and workers.

```sh
npm install @forest-rs/layerstack @forest-rs/layerstack_stagehand
```

```ts
import { loadLayerstack } from "@forest-rs/layerstack";
import { loadStagehand, readMesh } from "@forest-rs/layerstack_stagehand";

const layerstack = await loadLayerstack();
const stagehand = await loadStagehand();
const bytes = new TextEncoder().encode(`#usda 1.0
def Mesh "Triangle" {
    uniform token subdivisionScheme = "none"
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
}
`);
const stage = layerstack.open({ identifier: "scene.usda", bytes });
try {
  const input = readMesh(stage, "/Triangle");
  if (input === null) throw new Error("No mesh at /Triangle");
  const mesh = stagehand.buildMesh(input);
  try {
    console.log(mesh.positions, mesh.indices, mesh.report?.triangles);
  } finally {
    mesh.dispose();
  }
} finally {
  stage.free();
}
```

For animated points with stable topology, use `readPoints` and
`mesh.refill` to update the buffers without triangulating again.

## Draw lists

A `DrawList` is what a renderer draws, retained: instanced draws
(`items()`: a gprim drawn once, a native instancing prototype's gprim at
every instance, a point instancer's prototype at every unmasked
instance) over buffers the list owns (`buffers(key)`), kept up to date
from the stage's change records. Prims are classified by schema
(`prim.isA`), as the Rust list classifies them: a prim of a schema derived
from `Mesh` or from a shape (registered with the stage's `schemas` open
option) is drawn as one, and `readShape` reads it (`shapeSchema`).

```ts
const list = stagehand.drawList(stage, { time, purposes: ["default", "proxy"] });
const unsubscribe = stage.onChange((changes) => upload(list.applyChanges(changes)));
try {
  upload(list.refresh()); // every item and buffer added
  upload(list.setTime(next)); // animated items read, meshes refilled, nothing triangulated again
} finally {
  unsubscribe();
  list.dispose(); // frees every retained mesh and curve plan
}
```

**Unreleased on main.** For a local hide command, pass the selected prim paths together to
`upload(list.setHidden(selection, true))`. Use `false` to remove those
exclusions. `list.hiddenBy(path)` returns the nearest excluded ancestor
or the path itself, and `list.hiddenRoots()` lists all exclusions.
This affects geometry in this view only. Hiding individual native
proxies and entire point instancers works across time and scope changes.
Nested exclusions survive restoring a parent. A budget can admit other
items in the space released by hidden geometry.

Unsubscribe from stage changes, dispose the draw lists, then free the
stage. The list owns its retained plans. Dispose any standalone mesh and
curve plans yourself. Disposal is idempotent. To draw again after disposal,
create a new list.

Each `DrawDiff` lists the items `added`, `removed`, moved (`matrices`),
shown or hidden (`visibility`), rebound to `materials` or another buffer
(`rebound`), the instances a point instancer's items gain and lose
(`instancesAdded`, `instancesRemoved`, by item and id), and the buffers
added, `refilled` (same indices, new positions, normals, `st` or colors),
`rebuilt` or `freed`; its `work`
counts the items read and left untouched (and, for `setTime`, the items
left untouched because nothing they read is animated), the matrices
computed, the local transforms the stage recomputed, and the buffers
reused, refilled, triangulated and tessellated. `setTime` reads only the
items with time samples, splines or value clips on their geometry,
visibility or transform chain, and derives again only the point
instancers whose `protoIndices`, `ids`, `positions` or `invisibleIds` might
vary (`work.instancersRederived`): their instances, and the lights they
place, follow the time. Matrices are 16 numbers per instance, row by
row, as OpenUSD's.

A list draws a scope (`scope` in its options, `setScope` to change it):
the subtrees under `roots` (`["/"]`, the default, for the whole stage;
`[]` for nothing), optionally with matrices in a prim's `space` instead
of the world's, so that prim sits at the origin, as an asset view shows
one model alone. Changes outside the roots are ignored without reading
anything; `setScope` removes what the new scope leaves out and discovers
what it adds, reusing unchanged buffers.

```ts
const list = stagehand.drawList(stage, { scope: { roots: [] } }); // opens drawing nothing
upload(list.setScope({ roots: [selected], space: selected })); // the selection alone, framed at the origin
```

Each buffer's `vertices` are its mesh's vertices and indices ready to
upload, in the list's `vertexFormat`, described attribute by attribute
(`MeshVertices`: each `VertexAttribute`'s array, component `type`,
`size`, `stride` and whether it reads `normalized`). `compact`, the
default, is 16 bytes per vertex with a position, a normal and `st`,
where `float32` is 32:

| Attribute | `compact` | `float32` |
| --- | --- | --- |
| positions | `snorm16` ×4 (one padding), relative to the mesh's bounds | `f32` ×3 |
| normals | `snorm8` ×4 (one padding) | `f32` ×3 |
| `st`, texture coordinate sets | `float16` ×2, or `f32` ×2 where a coordinate reaches `HALF_ST_LIMIT` (2) | `f32` ×2 |
| colors | `f32` ×3 | `f32` ×3 |
| indices | `u16` below 65535 vertices, else `u32` | `u32` |

A position decodes to its point by `decode` (`point = value * scale +
offset`): one uniform scale, half the bounds' largest extent, so the
decode folds into the model matrix and normals transform as before (a
uniform scale only changes their length). Each point is within half a
step, the largest extent / 65534 / 2, on every axis; a cluster split
later of the same mesh decodes alike, so neighbors cannot crack. Normals
are within 0.5 / 127 per component; `st` below 1 within 2^-12 (below
2, 2^-11): under a texel of a 2048 texture. Stock materials read
normalized and half-float attributes as they are. A refilled mesh
(animated points) is encoded again against its new bounds, with a new
`decode`; a renderer places it again. The module plans and fills in
`f32`; the encoding is done here as the buffers are copied out (about
40 ms per million vertices), so the module carries none of it, and in
`compact` the list then releases the mesh's own `f32` arrays
(`StagehandMesh.release`): a buffer is held once. `vertexPositions`
decodes positions back for a consumer that needs points (skinning on
the CPU, say).

```ts
const { vertices } = list.buffers(item.buffer)!;
upload(vertices.position.array, vertices.position.type, vertices.position.stride); // Int16Array, "snorm16", 4
model = multiply(item.matrices, decodeMatrix(vertices.decode)); // translate(offset) * scale(scale)
```

Check `isMirrored(item, index)` by matrix index when culling back faces.
For a batch with mixed winding, group instances by that flag and reverse
the front face for the mirrored group. The flag is computed on demand.

Once a renderer has uploaded a static buffer it can drop the list's
copies: `release(key, revision)` empties its arrays in place
(`vertices.released`; counts, types and decode stay) and refuses curves,
points, stand-ins and meshes whose geometry might vary (they refill).
A renderer that loses its uploads (a lost WebGL context) calls
`restore()`, which fills every released buffer again (a mesh read and
planned anew, a shape tessellated) and lists them as `rebuilt`;
`restore(keys)` fills only those, for a renderer that needs one
buffer's vertices on the CPU again (the editor, when a skeleton comes to
deform a mesh it released).

```ts
geometry.index.onUpload(() => list.release(key, buffers.revision)); // and drop three.js's arrays
canvas.addEventListener("webglcontextrestored", () => upload(list.restore()));
```

`cost()` measures what the items hold and draw: per item its buffer's
triangles, vertices, JavaScript bytes (released arrays count nothing)
and the bytes a renderer uploads (its `vertices` as encoded, counted
from counts and types, so released buffers still count), and its
instances (64 bytes each on the GPU); totals count each shared buffer
once. `estimate(scope)`
answers in the same units before anything is built: it discovers the
items as a refresh would and uses mesh array lengths. For meshes with
additional texture coordinates it checks which sets the materials read.
Estimates can differ from uploads, for example when compact UVs require
full precision or triangulation merges equal corners. Check `cost()` after
refresh for the encoded sizes.

```ts
const planned = list.estimate({ roots: ["/"] }).total; // { trianglesDrawn, gpuBytes, cpuBytes, instances, ... }
if (planned.gpuBytes < budget) upload(list.setScope({ roots: ["/"] }));
list.cost().items; // what each drawn item holds, most bytes first
```

A list can draw under a budget (`budget: { gpuBytes, triangles,
instances }` in its options, every limit optional; `setBudget` to change
it, `null` for none, which is the default). Each item is weighed from
counts before it is built, as `estimate` reads them, and given a rung:
`full`, its geometry; `standin`, a `bounds` box of its extent at each
instance (one box over a point instancer's instances), drawn as a draw
mode stand-in; or `skipped`, not listed. Admission is deterministic:
those `promote(paths)` names come first, `default` and `render` purposes
before `proxy`, then most worth per share of the budget (world bound
diagonal times instances, over the largest of its bytes, triangles and
instances as fractions of their limits: greedy by value density), ties
by path. Every item gets its box first, then items are refined to full
geometry in that order while the budget holds, as 3D Tiles keeps coarser
tiles and stops refining; so a scene a little over budget boxes a few of
its costliest items, not everything after its largest. Triangles count
instanced draws in full, except for meshes the host draws from a resident
level-of-detail set (`setResidentCosts(new Map([[prim, cost]]))`, a GPU
cut through a cluster DAG, say): those cost their set's bytes and
triangles (every level) once, however many instances draw them, and the
triangles a frame draws are the host's to report. An item drawing no instance (invisible, or of a
purpose not drawn) is not listed and costs nothing until it draws one.

`budgetReport()` lists every degraded item: its rung, what its full
geometry would cost and what it was granted, and the limits it would
have passed; each diff's `budget` gives the totals and the items whose
rung changed. A change re-weighs only the items it reaches (their
instances, visibility or geometry) and re-admits in one pass over the
cached order; only items whose rung changed are built, rebound or
removed (`work.itemsWeighed`, `work.itemsRegranted`). On a large public
scene of 862 items asking for 7.7 GiB in the `compact` vertex format
(13 GiB in `float32`) and 1.1 trillion instanced triangles, under 1 GiB
and 50 million triangles, the first refresh weighs and admits every
item in 0.35 s and draws 175 in full and 687 as boxes (608 MiB
uploaded, measured), holding 12.5 million distinct triangles where
`float32` held 7.6 million in 170; admitting again with nothing to move
takes 2 ms. The triangle limit binds there; under 1 GiB alone the
compact list holds 17.9 million triangles to `float32`'s 9.5 million,
and under 256 MiB 3.5 million to 1.3 million.

```ts
const list = stagehand.drawList(stage, { budget: { gpuBytes: 2 ** 30, triangles: 50e6 } });
upload(list.refresh());
list.budgetReport()!.degraded; // [{ prim, rung: "standin", over: ["triangles"], requested, granted, ... }]
upload(list.promote([selected])); // the selection drawn in full first
upload(list.setBudget(null)); // everything, in full
```

The list also holds the stage's cameras and lights, by path:
`list.cameras()` (`CameraItem`: the `Camera` `stage.camera` computes, view
and projection matrices as `GfFrustum` computes them; conform it to a
viewport with `conformCamera(camera, policy, aspect)`, as
`CameraUtilConformWindow` fits it) and
`list.lights()` (`LightItem`: world `matrix`, `position` and `direction`,
`emission` with `radiance = color * blackbody * intensity * 2^exposure /
sizeFactor` in nits as `UsdLux` defines it, `geometry`, `shaping`,
`shadow` and the `lightLink` and `shadowLink` collections with their
`category`), a
`Mesh` with `MeshLightAPI` applied (`kind: "mesh"`, normalized by its
faces' world-space area) and a `GeometryLight` (its target as data).
Lights and cameras inside a native instance are listed once per instance,
by their instance proxies' paths; a light inside a point instancer's
prototype once per unmasked instance, with `instance` (the instancer and
the instance's authored `ids` entry, `id`, or its position, `index`, when
the instancer authors no `ids`) and the key `${path}@${instancer}#${id}`
or `${path}@${instancer}[${index}]` (`lightKey`); `list.light(key)` finds
it. Keyed by id, reordering or compacting an instancer's arrays changes
its lights' matrices instead of removing and adding them. A diff
lists `camerasAdded`, `camerasRemoved`, `camerasChanged` and the same for
lights (by key), and `work.camerasRead` and `work.lightsRead`: an edit reads only
the lights and cameras it reaches, and `setTime` only those whose inputs
or transform might vary. A light input connected to a node graph or
another prim's input reads what the connection leads to.

Light linking is evaluated as Hydra does it, by light-link category:
each light's `lightLink` and `shadowLink` is a membership query
(`stage.collectionMembership`: `includeRoot` with the `UsdLux` fallback,
`expansionRule`, excludes, included collections, `membershipExpression`);
equal queries share one category (`list.linkSets()`, `list.linkSet(n)`),
and the fallback, `/` with `expandPrims` alone, has none
(`lightLink.category === null`) and links everything. Each item's
`linkPaths` are what is matched (a gprim's path, each instance proxy of a
prototype's item, a point instancer's path for its instances):
`list.isLinked(lightKey, "light" | "shadow", { item, path })` answers, and
`list.linkCategories(target)` gives a target its categories. A diff lists
`linksChanged` (per light and kind, the targets linked newly or no
longer, for lights and items it neither adds nor removes) and counts
`work.linksEvaluated` (queries computed: a new light's, an edited
`collection:lightLink:*` or `collection:shadowLink:*`, or one including or
referencing an edited collection) and `work.linksClassified`: a new
target is classified once against each category, a new category against
each target. Membership has no time.

It also holds every material its items bind, by path: `list.materials()`
(`MaterialItem`: the `UsdPreviewSurface` the surface output resolves to
through `renderContexts`, then the universal context; each input a
`constant`, a `primvar` or a `texture` lookup, with the spec's fallbacks;
`textures` with their `file` anchored to the layer authoring it (`udim`
sets list their tiles with `udimTiles(file, exists)`), `wrapS`/`wrapT`,
`fallback`, `scale`, `bias`, `colorSpace` and `coordinates` (the
`UsdPrimvarReader_float2` primvar and the `UsdTransform2d`s chained between
it and the texture, in the order they apply); the `alpha` mode
the opacity inputs come to, and `notes` for what could not be
represented). A diff lists `materialsAdded`, `materialsRemoved` and
`materialsChanged`, and `work.materialsRead`: a material is read again
only when a shading property of it or of a prim its network reads
changes, or an item comes to bind it, and `setTime` reads only those with
an input that might vary.

## Draw modes

A model drawn by its draw mode (`UsdGeomModelAPI`'s `model:drawMode`) is
one item in place of everything beneath it, as OpenUSD 26.11's Hydra
draws it: `source.kind === "drawMode"`, its buffer's `standin` holding the
`lines` of `origin` (unit axes) or `bounds` (the box's twelve edges, two
endpoints each), or the `cards` of `cards` (four `corners` and `uvs` each,
counter-clockwise from the side it faces, drawn one-sided, and the face
whose `texture` it shows), with `color` (`model:drawModeColor`) and the
six `textures` anchored like a material's. A prim is drawn so when it has
`GeomModelAPI` applied, its draw mode (its own, or the nearest one above
from a prim with the API) is one of those, and it applies it:
`model:applyDrawMode = true`, or none authored and kind `component`. The
box is its `extent`, else the union of its `extentsHint` for `default`,
`render` and `proxy`. A draw mode, `model:applyDrawMode`, `kind` or
`apiSchemas` edit discovers only that prim's subtree again
(`work.drawModeRoots`); a card setting, texture, color or extent edit
reads only the stand-ins it reaches (`work.standinsRead`).
`stagehand.drawModeStandin(input)` builds the geometry alone. `fromTexture`
cards, placed by image metadata, are not drawn.

```ts
const standin = list.buffers(item.buffer)?.standin;
if (standin?.mode === "cards") for (const card of standin.cards) draw(card.corners, card.uvs, card.texture);
```

## A second layout over the same triangles

**Unreleased on main.** This section uses `PrimvarIndex` and `retainSurface`.

For an inspector, editor or renderer, subscribe independently of any
draw list. The index follows the requested path through removal, recreation
and inheritance. It retains the source descriptor. Numeric arrays belong
to the caller only when sampled.

```ts
const fields = new PrimvarIndex(stage);
const key = fields.watch("/World/Plate", "heat");
function readHeat() {
  const value = fields.sample(key);
  if (value?.kind !== "array") return null;
  try {
    return value.array.copy();
  } finally {
    value.array.release();
  }
}
let heat = readHeat();
const stop = stage.onChange(changes => {
  if (fields.applyChanges(changes).dirtied.includes(key)) heat = readHeat();
});
// When finished, call stop() and fields.unwatch(key).
```

Use `fields.source(key)` for interpolation, the declaring prim or access
to unexpanded values. Advance with `fields.setTime(time)`, and call
`fields.refresh()` if you skipped any stage changes.

Request `mesh: { retainSurface: true }` when creating the list, or
`retainSurface: true` on `buildMesh`. A separate overlay can split a
point the preview welds. For a flattened face-varying float array
`heat` with one value per authored corner, use

```ts
const surface = buffers.mesh.surface!;
const { vertices, indices } = surface.packBy((_point, _face, corner) => heat[corner]);
const values = Float32Array.from(vertices, i => heat[surface.corners[i]]);
const sourcePoints = Uint32Array.from(vertices, i => surface.points[i]);
```

Use `indices` to draw the overlay with positions gathered by `sourcePoints`.
Keys use JavaScript Map equality. Use a scalar or stable ID for shared keys.
The surface survives upload and release. Fetch it again on a buffer rebuild.
It adds 28 JS bytes per triangle in compact format, 24 in float32 where
face IDs are shared, and no additional preview upload. Both the measured
and estimated costs include it.

## Per-point data and skinning

`mesh.vertexPoints` says which of the input's points each vertex came
from (a vertex split for a face-varying normal, `st` or color still names
one point; `null` for a shape), so data per point that the buffers do not
carry can be gathered into vertex order. `gatherInfluences(query,
mesh.vertexPoints, { slots: 4, time })` does it for a `SkinningQuery`
(`stage.skinning(path)`): each vertex's joints and weights, `slots` per
vertex, for GPU linear-blend skinning with the palette
`query.skinningTransforms(time)` gives each frame (per joint, the rest
position through the bind transform, then the joint's skinning transform;
the normal through each one's inverse transpose, as
`UsdSkelSkinNormals`). The result is in the skeleton's space: draw it with
the skeleton's world transform, not the mesh's. A rigid binding's one
block is copied to every vertex. A point weighting more joints than
`slots` keeps its largest weights, scaled to the block's sum, and is
counted (`reducedBlocks`, `droppedWeight`): skinning is then approximate
there, and exact everywhere else. Blend shapes come before the palette:
build the rest buffer from `query.blendShapedPoints(time)` instead of the
authored points. Dual-quaternion skinning is not in the palette: draw it
with `query.deformedPoints`.

The Rust crate gives the same map as `MeshPlan::vertex_points` and
`DrawBuffers::vertex_points`.

## Curves and points

`readCurves(stage, path, { time })` reads a `BasisCurves`, `NurbsCurves` or
`HermiteCurves` into typed arrays, and `stagehand.buildCurves(input,
{ style, samples, sides })` lays it out by OpenUSD's segment rules (`vstep`,
wrap, pinned ends through the schema's phantom points) in the module:
`positions`, `widths`, `colors`, `opacities` per sample, `lines` (two
sample indices per segment), `curves` (each curve's samples), and with
`style: "swept"` tubes of `sides` sides, or ribbons where normals are
authored, as `swept` triangles. A NURBS curve that jumps at an interior
knot of full multiplicity is sampled on both sides of the jump, and no line
segment or sweep crosses it. `report` gives segments per curve, the
evaluation and any token drawn as linear (`fallbacks`), samples, each
primvar's fate, widths below zero drawn as 0 (`clampedWidths`), notes (a
NURBS curve not drawn says why by its `code`) and the
`UsdGeomCurves::ComputeExtent` extent.
`basisSegmentCounts`, `basisDataSizes` and `interpolationForSize` answer as
`UsdGeomBasisCurves` does. `readPointSet` and `fillPoints` give a `Points`'
per-point positions, widths, colors and `ids`; `stagehand.pointShape` the
unit sphere or disc to instance at each point.

In a draw list (`curves` and `points` options), curves and points are
items with buffers (`buffers.curves`, `buffers.points`; `buffers.mesh` is
their swept triangles or instanced shape): new points, widths or colors
refill (`work.curvesRefilled`, `work.pointsRefilled`), a new
`curveVertexCounts`, `type`, `basis` or `wrap`, or a NURBS curve's `order`,
`knots`, `ranges` or `pointWeights`, lays curves out again
(`work.curvesLaidOut`), and a new point count reads points anew
(`work.pointsRebuilt`).

## Two modules, typed arrays between them

This package's WebAssembly module is its own (`layerstack_stagehand_wasm`)
and does not link Layerstack; `@forest-rs/layerstack` is a peer dependency
whose module stays as it is. WebAssembly modules cannot share Rust objects,
so data crosses as typed arrays: `readMesh` reads the topology
(`prim.meshTopology`), points, primvars and subsets into JS-owned typed
arrays, and `buildMesh` copies them into this module, plans the mesh, and
copies the buffers out. A native engine calls the Rust crate
(`layerstack_stagehand`) with a `Stage` directly.

Subdivision surfaces are drawn as their control cage (`report.refined` is
false; `report.subdivisionScheme` says what was not applied). Shaders other
than `UsdPreviewSurface` and its texture, primvar and transform nodes
are not covered yet, nor
cameras inside a point instancer's prototypes.

Errors are `StagehandError`s with a stable `code` (`argument.invalid`,
`plan.mismatch`, `mesh.disposed`, `draw_list.disposed`, `module.load`, `module.abi`,
`module.trapped`, `module.out_of_memory`) and a message that names the
operation. After a Wasm trap, `stagehand.trapped()` returns true and
`stagehand.trapCause()` reports `"panic"`,
`"outOfMemory"` or `"unknown"`. Call `await loadStagehand()` again to get a
fresh instance and rebuild its draw lists, meshes and curves. Old handles
retain the original failure and can be disposed safely. Data already copied
out of the module remains usable.

## Building

`npm run build:wasm` builds the module (`wasm-bindgen` at the version
`Cargo.lock` holds, and `wasm-opt`), `npm run size` checks it against
`size-budget.json`, `npm run build` the wrapper, `npm test` the tests
(after building `../layerstack`). Run `npm run test:pack` to install the
archive in a clean project against the published Layerstack peer on public npm.

Run both build steps before running `npm pack` or `npm publish`, which
refuse to pack without them. The archive includes the WASM and its license
texts and notices in `wasm/licenses/`.

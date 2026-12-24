# layerstack_stagehand

Render-ready buffers from a composed Layerstack stage: the layer between
Layerstack and a renderer, for a 3D engine, procedural generation or the
browser.

- **Meshes** (`UsdGeomMesh`): faces triangulated as Hydra fans them, with
  concave faces ear-clipped instead (or everything fanned, for parity);
  vertices split for face-varying and indexed normals, `st`,
  `displayColor` and the other texture coordinate sets the materials read
  (`st1`, `uv`), each a channel of its own; authored or smooth computed normals (Hydra's, or turned
  to the face at a concave face's reflex corners on request); one draw range per
  `materialBind` face subset; a retained plan that refills positions and
  normals for new points without triangulating again.
- **Source triangles** (no stage required): use `SurfacePlan::new` to
  pick faces or export a mesh without building preview vertices. Read
  `plan.surface().corners()` for the face, point and face-vertex offset of
  each triangle corner. Use `MeshPlan::with_surface` if you also need
  preview buffers. Both paths use the same triangulation and subset order.
- **Implicit shapes**: `Cube`, `Sphere`, `Cylinder`, `Cone`, `Capsule` and
  `Plane`, and the `Cylinder_1` and `Capsule_1` revisions with a radius per
  end, tessellated at explicit segment counts.
- **Reports**: counts of faces, triangles and vertices, the faces skipped
  and why, concave faces and fallbacks, dropped primvars and subset
  overlaps.

- **Draw lists** (with `stage`): a retained `DrawList` of instanced
  draws (gprims, native instancing prototypes, point instancer
  prototypes) over buffers it owns, kept up to date from `Changes` and
  time changes by `DrawDiff`s that list what changed and count what was
  reused, refilled or rebuilt.

- **Independent consumers** (with `stage`): `PrimvarIndex` watches arbitrary
  primvars by name, including inherited, missing and indexed values. A
  viewer and a heat map can share the same `DrawBuffers::surface()`. Each
  consumer chooses its own weld key with `MeshSurface::pack_by`. The
  [overlay example](../layerstack_examples/examples/stagehand_overlay.rs)
  edits a single corner through the index array.

- **Native instances** (with `stage`) share a draw buffer across materials
  when they read the same display sources. A constant color inherited
  from a different ancestor can change independently, so it gets its own
  buffer. Points and curves also follow inherited opacity. For custom
  fields, watch the proxy paths in `DrawItem::instances` with `PrimvarIndex`
  in matrix order, or use `link_paths` to include hidden proxies.

- **Material bindings** (with `stage`): watch paths with
  `BindingIndex::new(MaterialPurpose::Preview, BindingOptions::default())`.
  `sample(path)` preserves the winning relationship, its strength and its
  target even when the material is missing. Feed each change batch in
  order. The update reports changed answers and counts reads, including
  conservative work for collections and forwarded relationships.

- **Visibility and purpose** (with `stage`): an inspector can call
  `VisibilityIndex::watch(&scene, [a, b])` without allocating any draw
  buffers. Read `sample.invisible_at` and `sample.purpose.authored_on`
  to explain inherited opinions. `sample.shown(&purposes)` tests what
  the preview draws. `sample.effective(&purpose)` answers the separate
  USD question about visibility for a given purpose, including VisibilityAPI.
  Apply each change batch and advance time explicitly. The update lists
  changed paths and counts local evaluations, including shared ancestors.

- **Local visibility** (with `stage`): `list.set_hidden(&scene, [root], true)`
  excludes a subtree from this view. Use `false` to remove that exclusion.
  The returned diff updates placements and preserves geometry. Other
  lists see the same stage as before. Nested exclusions remain independent.
  `list.hidden_by(&scene, path)` identifies the nearest local exclusion.

- **Cameras and lights** (with `stage`): the draw list also lists
  `UsdGeomCamera`s (view and projection matrices as `GfCamera` and
  `GfFrustum` compute them, fitted to a viewport by `conform_window`) and
  the built-in `UsdLux` lights with renderer-ready values (world placement
  and direction, emission with exposure, blackbody color and `normalize`,
  shape, shaping, shadow and link collections; inputs read through their
  connections), mesh lights and geometry lights, with diffs and
  time-variability like draw items. Lights and cameras inside native
  instances are listed once per instance; lights inside a point
  instancer's prototypes once per unmasked instance.

- **Light linking** (with `stage`): each light's `lightLink` and
  `shadowLink` collections evaluated over the draw items as Hydra does:
  equal membership queries share one light-link category, the
  `includeRoot` fallback links everything without one, and each item's
  link paths (a gprim, each instance proxy, a point instancer for its
  instances) are classified once against each category. Diffs list the
  targets each light links newly or no longer, and count the queries
  computed and the targets classified.

- **Materials** (with `stage`): each material the items bind as a
  renderer-ready `UsdPreviewSurface` record: every input a constant, a
  primvar or a `UsdUVTexture` lookup (file anchored to its layer, UDIM
  tiles, wrap, scale and bias, color space, `UsdPrimvarReader_float2`
  coordinates and `UsdTransform2d`), connections followed through node
  graphs and interface inputs, spec fallbacks, the alpha mode, and notes
  for what cannot be represented; diffed, and read again only when
  something it reads changes.

- **Curves and points**: `BasisCurves` (every type, basis and wrap, laid
  out by OpenUSD's segment rules, pinned ends through the schema's phantom
  points), `NurbsCurves` (de Boor) and `HermiteCurves`, sampled at an
  explicit count per segment into line segments with per-sample widths,
  colors and opacities, or swept into tubes and ribbons; `Points` as
  sprites with their `ids`, or instanced spheres and discs. The curve
  geometry is `exedra_curves`'. In a draw list, value edits refill and
  topology edits lay curves out again.
- **Draw modes**: a model whose `model:drawMode` is `origin`, `bounds` or
  `cards` (its own, or inherited through prims with `GeomModelAPI`) and
  that applies it is one stand-in item in place of its subtree, built as
  OpenUSD 26.11's Hydra builds it (`draw_mode_standin`): unit axes, the
  edges of its `extent` or `extentsHint`, or cards on or through that box
  with their textures and `model:drawModeColor`. A draw mode edit
  rediscovers only its prim's subtree; a card setting edit reads only the
  stand-ins it reaches.

Subdivision surfaces are drawn as their control cage. Other shaders are
not covered yet.

```rust
use layerstack_stagehand::{MeshInput, MeshOptions, MeshPlan, MeshTopology};

let points = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
let input = MeshInput {
    topology: MeshTopology {
        face_vertex_counts: &[4],
        face_vertex_indices: &[0, 1, 2, 3],
        ..MeshTopology::default()
    },
    points: &points,
    ..MeshInput::default()
};
let plan = MeshPlan::new(&input, &MeshOptions::default());
let buffers = plan.buffers(&input).expect("the input the plan was built from");
assert_eq!(buffers.indices, [0, 1, 2, 0, 2, 3]);
```

With the `stage` feature (default), `StageMesh::read` and `read_shape` read
from a `layerstack_schemas::Scene`. Without it, the crate depends on neither
`layerstack` nor its schemas.

Requires Rust **1.89** or later. `no_std + alloc`.

The TypeScript package `@forest-rs/layerstack_stagehand` (`packages/layerstack_stagehand`)
wraps this crate's WebAssembly module (`layerstack_stagehand_wasm`).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

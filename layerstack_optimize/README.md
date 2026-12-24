# Layerstack Optimize

Prepare geometry edits against a composed USD stage. The crate supports
`no_std` with allocation and keeps file I/O with the host.

## Editing topology

Use `prepare_weld` to merge points in one static polygon mesh. The tolerance
is an inclusive distance in local mesh units. Zero merges exact duplicates.
Conflicting point values become face-varying, preserving UV seams and hard
normals. A weld that repeats a point in a face fails with its source face index.

Use `prepare_split_components` to separate faces connected by shared edges.
Pass `None` for original topology, or `Some(radius)` to match nearby points
for connectivity only. The first component keeps the original path. Supply
a function returning a fresh sibling name for each later component. Siblings
append in first-face order and copy local transforms and material bindings.
References to the source still target the first mesh. Use `source_faces()`
to map each output to its original faces.

Both operations require a single local leaf spec in the writable target layer.
They preserve indexed tables, recompute authored extents and copy static custom
string labels and lists of names as opaque mesh data. They reject animation,
subdivision, holes, creases, child subsets, skeletal influences and unsupported
properties. Inspect `source()` and `outputs()`, then use `transaction_for` on
the same stage and store. An empty transaction means no change. Apply each
edit before preparing the next one.

## Normals and bounds

`prepare_normals` takes a live stage, its store, explicit mesh paths, a writable
local layer and smoothing options. It returns one guarded transaction and
per-mesh evidence. The host can inspect the generated arrays, apply the
transaction through its stage or document, then verify the composed result
with `MeshNormals::matches`. The optional monotonic clock reports read,
geometry conversion and normal generation times separately.

The operation generates object-space `primvars:normals` in USD face-vertex
order with `faceVarying` interpolation. It blocks weaker indices and honors USD
winding. This primvar takes precedence over built-in `normals` on
`UsdGeomMesh`. Smoothing follows shared topology and stops at hard edges,
including dihedral thresholds, positive creases, edges touching positive
corner sharpness and hole perimeters.

Select static polygonal meshes with `subdivisionScheme = "none"`. Animated
geometry and normals, subdivision surfaces, instance proxies and topology
Exedra cannot represent return errors. Apply prepared edits to the same
synchronized stage and store. For a file-backed workflow, use
`layerstack optimize normals`.

`prepare_extents` computes local bounds from composed points on static leaf
meshes and authors `extent` in a writable local layer. `count_vertices`
reports control-point counts for composed mesh occurrences at a requested time.

A host can apply normals and extent edits to the same local layer, including
a writable root layer. Prepare and apply each edit in turn so its guards
observe the current stage revision, then save the layer once. The CLI
provides separate `compute-extents` and `count-vertices` commands alongside
`normals`.

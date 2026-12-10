# Layerstack Optimize

Prepare geometry edits against a composed USD stage. The crate supports
`no_std` with allocation and keeps file I/O with the host.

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

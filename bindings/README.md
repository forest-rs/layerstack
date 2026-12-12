# Using Layerstack from another language

The [native guide](../layerstack_ffi/) covers building the C library and running
C#, Python and C programs. The [TypeScript package](../packages/layerstack/)
runs on Wasm. Start with the [market walkthrough](examples/) to create and
inspect a scene.

## Scene navigation

These operations read a composed stage. OpenUSD names apply to its C++ and
Python APIs. The Layerstack examples use `stage`, `prim`, `attr` and `rel` for a
stage, prim, attribute and relationship.

| OpenUSD | Layerstack Rust | C# | Python | TypeScript |
| --- | --- | --- | --- | --- |
| `GetPseudoRoot` | `view.pseudo_root()` | `stage.GetPseudoRoot()` | `stage.pseudo_root()` | `stage.pseudoRoot()` |
| `GetDefaultPrim` | `view.default_prim()` | `stage.GetDefaultPrim()` | `stage.default_prim()` | `stage.defaultPrim()` |
| `Traverse` then `IsA` | `view.traverse()` and `scene.is_a` | `stage.Traverse("Mesh")` | `stage.traverse(is_a="Mesh")` | `stage.primPaths({isA: "Mesh"})` |
| `GetParent` | `prim.parent()` | `prim.GetParent()` | `prim.parent()` | `prim.parent()` |
| `GetChildren` | `prim.filtered_children(PrimPredicate::DEFAULT)` | `prim.GetChildren()` | `prim.children()` | `prim.childPrims()` |
| `GetAllChildren` | `prim.filtered_children(PrimPredicate::ALL)` | `prim.GetChildren(true)` | `prim.children(include_all=True)` | `prim.childPrims({includeAll: true})` |
| `GetAttribute` | `prim.attribute(name)` | `prim.GetAttribute(name)` | `prim.attribute(name)` | `prim.attribute(name)` |
| `GetTimeSamples` | `attr.sample_times()` | `attr.GetTimeSamples()` | `attr.time_samples()` | `attr.timeSamples()` |
| `GetConnections` | `attr.connections()` | `attr.GetConnections()` | `attr.connections()` | `attr.connections()` |
| `GetRelationship` | `prim.relationship(name)` | `prim.GetRelationship(name)` | `prim.relationship(name)` | `prim.relationship(name)` |
| `GetForwardedTargets` | `rel.forwarded_targets()` | `rel.GetTargets(true)` | `rel.targets(forwarded=True)` | `rel.forwardedTargets()` |

The [C header](../layerstack_ffi/include/layerstack.h) uses absolute paths and
owned lists for navigation. Release sample times with `ls_numeric_free` and
lists with `ls_list_free`. Their contents survive subsequent stage edits.

Default children are active, loaded, defined and non-abstract. Both typed
child queries stop at native instances. Rust's `all_children()` and
TypeScript's `children()` expose the populated namespace, including proxies.
The latter returns strings. Use `childPrims()` for TypeScript prim objects.

The [navigation scene](tests/navigation.usda) exercises the two child filters,
a connection, a forwarded target and an animated size. On OpenUSD 26.11 the
default children are `Animated` and `Plate`. The full list also contains
`Base`, `Undeclared` and `Off`. The two sample times are −0.5 and 1.5.

## Mesh picking and materials

A renderer picks a triangle, while USD stores polygon faces. Read the buffers
with the **same time and UV set names** used to draw. A UV seam can split a
point into several packed vertices, and material subsets can reorder faces.

| Task | Rust | C# | Python | TypeScript (Stagehand) |
| --- | --- | --- | --- | --- |
| Request extra coordinates | `StageMesh::read_with_uv_sets` | `mesh.Read(uvSets: ["st1"])` | `mesh.read(uv_sets=["st1"])` | `readMesh(stage, path, {uvSets: ["st1"]})` |
| Pack once | `plan.into_buffers(&input)` | Included in `Read` | Included in `read` | `stagehand.buildMesh(input)` |
| Triangle to face | `buffers.triangle_faces[t]` | `data.TriangleFaces[t]` | `data.triangle_faces[t]` | `data.triangleFaces[t]` |
| Vertex to point | `plan.vertex_points()[v]` or returned map | `data.VertexPoints[v]` | `data.vertex_points[v]` | `data.vertexPoints![v]` |
| Material subset | `mesh.subset_paths()[i]` | `range.SubsetPath` | `group.subset_path` | `input.subsets![i].path` |

C callers can read the additional channels with `ls_mesh_channels`,
`ls_mesh_uv_set` and `ls_mesh_range`. Each range spans `count` **indices**
starting at `first`. The final range covers faces in no subset. Look up the
material on the subset prim when present, otherwise on the mesh.

In OpenUSD 26.11, `UsdGeomPrimvar::ComputeFlattened` on the
[plate](tests/geometry.usda) yields four vertex coordinates for `st` and six
face-varying coordinates for `st1`. `UsdGeomSubset::GetGeomSubsets` with
`face` and `materialBind` finds `/Plate/Paint` on face 1. Stagehand packs five
vertices with both sets and draws that face first. These are local-space
triangles of the control mesh. No subdivision surface evaluation is implied.

Existing mesh reads keep their defaults. If constructing a `MeshBuffers`
record directly in C# or Python, supply the four additional fields in order
after the face map (point map, optional colors, extra UV sets and ranges).
Rebuild the native library alongside the wrappers. The C base view is unchanged.

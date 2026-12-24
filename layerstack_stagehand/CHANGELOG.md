# Changelog

## Unreleased

- Native instances now follow their own inherited display colors and,
  for curves and points, opacities. `ItemSource::Prototype::prim` identifies
  the first proxy per display source group. Use `DrawItem::instances`
  for the paths paired with the drawn matrices.

- Watch resolved materials and their winning relationships with `BindingIndex`.
  Direct bindings follow unresolved targets, and indirect bindings react to
  collection and forwarding edits. Draw lists reuse these answers and
  report `DrawWork::binding_evaluations`. Include this field or use
  `..Default::default()` when constructing work records.

- Hide and restore subtrees locally with `DrawList::set_hidden`. Count
  shared ancestor work with `DrawWork::visibility_reads`. Include this
  field or use `..Default::default()` when constructing work records.

- Inspect visibility, purpose and the ancestor responsible for hiding a path
  with `VisibilityIndex`. Batch subscriptions share ancestor reads.

- Watch named, inherited primvars with `PrimvarIndex`. Read their original
  indexed data independently of preview materials.

- `SurfacePlan` triangulates without choosing a vertex layout.

- `MeshPlan::with_surface` retains source corners. Draw lists expose them
  through `DrawBuffers::surface` and retain the source mesh. Channel edits
  that change vertex sharing reuse those triangles and increment
  `DrawWork::repacks`. Use `DrawDiff::rebuilt` to replace a layout whether
  or not the triangulation changed.

- Route sparse edits through retained path dependencies and named UV requests.
  Time changes visit the animated items. `DrawWork` now reports dependency
  edges, visits and channel lookups. Use `..Default::default()` when constructing
  work records and `..` when destructuring them.

- Add `MeshPlan::into_buffers` to move the index, face, subset range and point
  arrays into a one-shot snapshot. Existing refill workflows are unchanged.
- Reduce temporary and retained memory when planning meshes. Reuse vertices
  directly by point when possible and gather only the source maps needed by
  the mesh's primvars.

# Changelog

## Unreleased

- Route sparse edits through retained path dependencies and named UV requests.
  Time changes visit the animated items. `DrawWork` now reports dependency
  edges, visits and channel lookups. Use `..Default::default()` when constructing
  work records and `..` when destructuring them.

- Add `MeshPlan::into_buffers` to move the index, face, subset range and point
  arrays into a one-shot snapshot. Existing refill workflows are unchanged.
- Reduce temporary and retained memory when planning meshes. Reuse vertices
  directly by point when possible and gather only the source maps needed by
  the mesh's primvars.

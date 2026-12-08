# Changelog

## Unreleased

Initial release.

- WebAssembly bindings for `@forest-rs/layerstack`: open a stage from the bytes
  of its root layer, with the host supplying each asset the stage asks for.
- Prim, attribute, relationship, metadata and value queries, value
  explanations, and composed numeric arrays viewed in place in the module's
  memory. Relationship targets read directly or forwarded, with whether
  they are authored and the target path errors met.
- Layer muting, which is stage state and not an undoable edit, heard in the
  change records with the layers muted and unmuted: by layer or by
  identifier, before the stage reads a layer, and several layers in one
  request.
- Material binding resolution (direct, collection, inherited, by purpose),
  material face subsets with their family's validation, material terminal
  sources, shader inputs and outputs with their connections, value sources
  and `sdrMetadata`, geometry subsets and coordinate-system bindings.
- Schema-shaped edits: bind and unbind materials, set shader inputs,
  connect and disconnect them, set a base material, create geometry and
  material subsets and set a family's type, bind, block and clear
  coordinate systems, and set `sdrMetadata`, in the same atomic batch as
  the generic edits.
- Skinning: a geometry's skinning binding, its joint influences (separate
  or interleaved) and joint palette as typed arrays, its deformed points
  and normals from a retained cache that hears the stage's edits, and
  `skinPoints`, `skinNormals` and `skinTransform` over the caller's arrays.
- Geometry for renderers: local, world and parent-to-world transforms
  (batched, from a retained transform cache that hears the stage's edits),
  transform ops, computed visibility and purpose, primvars with inheritance,
  their indices and flattened values, world, local and untransformed bounds
  and extents hints from retained bounds caches, and point instance
  transforms and masks.
- Atomic edits with undo and change records, saves of dirty layers, and
  exports of a layer, the flattened stage or a USDZ package.
- An `rlib` for crates that link the bindings into a module of their own.

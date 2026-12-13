<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_schemas` are for [0.1.0](#010-2026-12-10).

## [Unreleased]

### Added

- `PortError::code()` and `MaterialBindingError::code()` identify authoring failures across the bindings.

- `ShadingIssue::diagnostic()` reports a stable code and the path affected by a failed connection.

- `PointInstancerError::code()` exposes the same diagnostic in native and Wasm queries.
- `PrimEdit::create_indexed_primvar_shared` retains the original index buffer.
- `PrimvarError::code()` identifies the same read failure in Rust, native and Wasm.
- `BoundsError::code()` identifies the same failure across Rust, native and Wasm queries.
- `XformableEdit::get_or_add_translate_op` preserves the authored stack and precision.
- Borrow the original composed scene with `SchemaEdit::scene()`. Existing
  pending-edit queries are unchanged and need no migration.
- Query the pending attribute type and parse prim or property targets through
  `SchemaEdit` while building an ordered transaction.

### Fixed

- Mesh topology findings identify the offending property and, when unique,
  the opinion that supplied its value. Use the site's prim for the mesh
  and its property for the array. Related sites identify the other array
  in a size or index mismatch.

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Register static definitions for all 17 OpenUSD 26.11 schema domains. Generated
  views expose fallback values, allowed tokens and typed edit handles.
- Define prims, overrides and classes from absolute text paths or interned
  paths. Collect schema and generic edits in one `SchemaEdit` transaction,
  including edits routed through a reference or variant.
- Inspect transforms, bounds, primvars, instances, skinning, material bindings
  and shading sources. Retained caches track the stage changes they consume.
- Build authored records with `LayerBatch` and publish validated generated
  meshes through an explicit edit target. Shared numeric buffers and
  producer-owned property manifests support repeated updates.
- Evaluate application-provided `UsdProc` recipes with tracked composed inputs,
  retained outputs and guarded publication. Applications control scheduling and
  output lifecycle.
- Use the MaterialX 1.39.5 NodeDef signatures and generated bindings when
  registering and authoring shading nodes.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

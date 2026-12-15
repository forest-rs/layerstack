<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_schemas` are for [0.1.1](#011-2026-12-14).

## [Unreleased]

### Added

- With `usd-geom`, spec readers can replace local string literals with
  `primvar::{PRIMVARS_NAMESPACE, INDICES_SUFFIX, INTERPOLATION, ELEMENT_SIZE}`.
  The namespace and suffix include their separating colons.

- In a `LayerBatch`, call generated setters on the declaring schema,
  such as `Cube::set_size(prim, 2.0)?`. Regenerate downstream modules to
  use these setters. Existing edit handles keep their transaction API.
- Use `handle.as_prim()` to pass a generated edit handle to another
  schema's `from_prim` without spelling out the base types.
- `ValidationProblem::composed_property()` identifies each affected
  property in a stage-wide `AttributeTypes` run. The original OpenUSD
  site still identifies the exact authored spec through `site.source`.
- Use `transform_change_paths(&scene, &changes)` to select potentially
  affected transform subtrees without maintaining a property filter.

## [0.1.1][] (2026-12-14)

### Added

- Query pending attribute types and parse prim or property targets in
  `SchemaEdit`. Borrow the original composed scene with `SchemaEdit::scene()`.
  ([#592][] and [#595][] by [@waywardmonkeys][])
- Use `XformableEdit::get_or_add_translate_op` to preserve the authored
  transform stack and precision. ([#595][] by [@waywardmonkeys][])
- Retain the original index buffer with
  `PrimEdit::create_indexed_primvar_shared`. ([#602][] by [@waywardmonkeys][])
- Report consistent bounds, primvar and point instancer failures through
  `BoundsError::code()`, `PrimvarError::code()` and
  `PointInstancerError::code()`.
  ([#599][], [#602][] and [#603][] by [@waywardmonkeys][])
- Locate failed shader connections with `ShadingIssue::diagnostic()` and
  identify authoring errors with `PortError::code()` and
  `MaterialBindingError::code()`. ([#604][] and [#605][] by [@waywardmonkeys][])
- Register application-defined typed schemas with `TypedSchema` and
  `openusd_with_schemas`. Identify skeleton evaluation failures with
  `SkelError::diagnostic_code()`. ([#619][] by [@waywardmonkeys][])

### Fixed

- Mesh topology findings identify the offending property and, when unique, the
  opinion that supplied its value. Related sites identify the other array in a
  size or index mismatch. ([#611][] by [@waywardmonkeys][])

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

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...HEAD
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#592]: https://github.com/forest-rs/layerstack/pull/592
[#595]: https://github.com/forest-rs/layerstack/pull/595
[#599]: https://github.com/forest-rs/layerstack/pull/599
[#602]: https://github.com/forest-rs/layerstack/pull/602
[#603]: https://github.com/forest-rs/layerstack/pull/603
[#604]: https://github.com/forest-rs/layerstack/pull/604
[#605]: https://github.com/forest-rs/layerstack/pull/605
[#611]: https://github.com/forest-rs/layerstack/pull/611
[#619]: https://github.com/forest-rs/layerstack/pull/619
[@waywardmonkeys]: https://github.com/waywardmonkeys

<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_mesh_export` are for [0.1.0](#010-2026-12-10).

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Write meshes to USDA, USDC and generic or ARKit-profile USDZ packages.
  Configure scene units, up axis, default prim and transforms.
- Validate topology, primvars and instance buffers before writing. Preserve
  indexed face-varying seams, normals and UVs using the shared schema
  interpolation type.
- Author Preview Surface materials, per-face bindings, references to shared
  geometry and static point instancers.
- Author polygon geometry into a caller-owned `LayerBatch`. Export methods
  return text or bytes and work with `no_std` and allocation.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

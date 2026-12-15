<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_optimize` are for [0.1.0](#010-2026-12-10).

## [Unreleased]

### Added

- Prepare guarded point welds for static polygon meshes with an object-space
  tolerance. Preserve per-corner seams and reject collapsed faces.
- Split a mesh into edge-connected siblings with source face correspondence.
  Optionally match nearby positions for connectivity while keeping the
  original points and attribute seams distinct.

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Generate object-space face-varying normals for static polygonal meshes with
  Exedra. Smoothing follows shared topology and observes hard edges, creases,
  corner sharpness, hole boundaries and USD winding.
- Bake local extents for static leaf meshes and count composed mesh vertices at
  a chosen time.
- Prepare guarded transactions for a caller-selected writable layer with
  per-mesh results. Apply successive passes to the same layer and save it once.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

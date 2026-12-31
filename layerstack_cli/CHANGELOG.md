<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_cli` are for [0.1.0](#010-2026-12-10).

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Install the `layerstack` executable from `layerstack_cli`. Compare authored
  layers or composed stages with `diff`, inspect prims with `paths`, explain
  property opinions and trace material sources.
- Print and convert layers with `cat`, browse composed hierarchies with `tree`,
  summarize them with `stats`, and list or localize USDZ packages with `zip`.
- Inventory anchored dependencies with `deps` and combine layers or author clip
  metadata with `stitch` and `stitch-clips`.
- Discover and run stage, prim and package validators with `check`. Inspect
  source-linked findings as text or JSON and preview or save an applicable
  fixer.
- Generate mesh normals, bake extents and count vertices with `optimize`. The
  file-writing commands author into a separate override layer.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

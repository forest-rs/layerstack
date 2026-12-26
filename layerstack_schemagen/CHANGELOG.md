<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_schemagen` are for [0.1.1](#011-2026-12-15).

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.1.1][] (2026-12-15)

### Added

- Generate typed `LayerBatch` setters alongside edit handles. When
  regenerating modules, use `layerstack_schemas` 0.1.2 or later
  for `BatchPrim::tokens` and `BatchApi::tokens`.
  The table format is unchanged. ([#625][] by [@waywardmonkeys][])

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Generate static tables, typed views and edit handles from the matching OpenUSD
  schema release. Use `--check` in CI to verify regenerated files.
- Compile a custom `schema.usda` library into `generatedSchema.usda` and
  `plugInfo.json`, with optional Rust tables, typed views, edit handles and
  token enums.
- Generate Rust bindings for USD shader definitions and selected MaterialX
  nodes, a MaterialX NodeDef signature table, and kind-plugin data.
- Use the library from a downstream build script or install the
  `layerstack_schemagen` command. Generated definition methods accept absolute
  prim path text and interned paths.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.3...HEAD
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.3
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#625]: https://github.com/forest-rs/layerstack/pull/625
[@waywardmonkeys]: https://github.com/waywardmonkeys

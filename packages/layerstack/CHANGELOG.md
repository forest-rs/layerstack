<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `@forest-rs/layerstack` are for [0.1.0](#010-2026-12-10).

## [Unreleased]

## [0.1.0][] (2026-12-10)

The Node.js minimum is **22.18**.

This is the initial release.

### Added

- Open USDA, USDC and USDZ in a browser or in Node.js 22.18 and later with the
  bundled WebAssembly module.
- Supply dependencies through a host asset source. Inspect requested and
  unresolved assets, cap bytes accepted by `resolve`, and read per-source
  diagnostics and package member lists.
- Inspect composed prims, properties, relationships, value contributors, shader
  ports and layer encodings. Use `formatValue` and `decodeHalf` for display and
  half-float values.
- Apply atomic plain-data edits, choose layer, variant or authored-opinion
  targets, and use undo receipts and change listeners. Save authored layers or
  export flattened or packaged scenes.
- Use typed rendering and inspection queries for transforms, bounds, primvars,
  materials, point instances and skinning. Link native extensions through
  `@forest-rs/layerstack/native`.
- Detect an invalidated Wasm instance with `trapped()` and acquire a fresh
  instance with `loadLayerstack()`.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

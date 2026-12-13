<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_wasm` are for [0.1.1](#011-2026-12-11).

## [Unreleased]

### Added

- Attribute explanations include the schema fallback seed flag.

- Material terminal records retain connection issues across render context fallback.

- Select all populated prims and traverse native instance proxies independently in `primPaths` and `childPrims`.
- Author primvar defaults with interpolation, element size and optional indices in one edit.
- Include the unauthored values index in primvar metadata.
- Navigate from the default prim and read typed children and attribute
  connections. Existing child path reads stay unchanged.
- Use `inspectWorldBounds` to report unavailable bounds by input position.
  Existing `worldBounds` queries still throw on the first bounds error.
- Create an empty stage and author the default prim and an individual
  translate op. Existing ABI 11 records are unchanged.

### Changed

- Share host storage, numeric array views and property change names with the
  native bindings. The existing `HostStorage` and `Released` imports still work.

### Fixed

- Keep newer navigation and bounds methods optional for TypeScript consumers
  linking an earlier ABI 11 module.
- Reject invalid variant selections during editing before they can prevent USDA export.

## [0.1.1][] (2026-12-11)

### Added

- Carry the authoring layer in composition arc records, alongside the
  authored asset path. The Wasm ABI remains 11. ([#590][] by [@waywardmonkeys][])
- Expose package-aware texture path lookup to the Stagehand adapter.
  ([#590][] by [@waywardmonkeys][])

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Expose the native WebAssembly ABI for `@forest-rs/layerstack`. Build the
  standalone module or link the `rlib` into a host extension that shares the
  stage.
- Open USDA, USDC and USDZ from supplied bytes. Report missing assets, import
  diagnostics, authored asset paths and package members while the host supplies
  dependencies.
- Inspect composed values and provenance, material bindings, shader ports,
  transforms, primvars, bounds, point instances and skinning. Numeric array
  views can share module memory.
- Apply atomic generic and schema-shaped edits, including layer, variant and
  reference targets. Preserve the exact time mapping of repeated layer
  occurrences and reject stale targets.
- Return change records and undo receipts. Save dirty layers and export a layer,
  a flattened stage or a localized USDZ package.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...HEAD
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.1
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#590]: https://github.com/forest-rs/layerstack/pull/590
[@waywardmonkeys]: https://github.com/waywardmonkeys

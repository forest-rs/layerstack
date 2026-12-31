<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_wasm` are for [0.1.3](#013-2026-12-15).

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.1.3][] (2026-12-15)

### Fixed

- Use `statusWithMessages()` for unresolved asset rows with failure details.
  The ABI 11 `status()` rows keep their original six fields.
  ([#623][] by [@waywardmonkeys][])

## [0.1.2][] (2026-12-14)

### Added

- Create an empty stage, set its default prim and edit a translate op on an
  arbitrary transform stack. ([#595][] by [@waywardmonkeys][])
- Collect prim paths by schema, resolve the default prim and read typed children
  and attribute connections. Select all populated prims and instance proxies
  independently. ([#596][], [#600][] and [#603][] by [@waywardmonkeys][])
- Report unavailable bounds by input position with `inspectWorldBounds`.
  Existing `worldBounds` queries still throw on the first bounds error.
  ([#599][] by [@waywardmonkeys][])
- Read the unauthored primvar index and author a primvar default, interpolation,
  element size and optional indices in one edit.
  ([#602][] by [@waywardmonkeys][])
- Retain failed connections across material render contexts and report when a
  schema fallback seeded an attribute value.
  ([#604][] and [#606][] by [@waywardmonkeys][])

### Changed

- Share host storage, numeric views, typed schema registration and diagnostics
  with native bindings. Existing `HostStorage`, `Released` and `TypedSchema`
  imports still work. ([#592][] and [#619][] by [@waywardmonkeys][])

### Fixed

- Reject invalid variant selections during editing before they can prevent USDA
  export. ([#595][] by [@waywardmonkeys][])
- Keep newer navigation and bounds methods optional for TypeScript consumers
  linking an earlier ABI 11 module. ([#621][] by [@waywardmonkeys][])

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

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.3...HEAD
[0.1.3]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...layerstack-0.1.3
[0.1.2]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.1
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#590]: https://github.com/forest-rs/layerstack/pull/590
[#592]: https://github.com/forest-rs/layerstack/pull/592
[#595]: https://github.com/forest-rs/layerstack/pull/595
[#596]: https://github.com/forest-rs/layerstack/pull/596
[#599]: https://github.com/forest-rs/layerstack/pull/599
[#600]: https://github.com/forest-rs/layerstack/pull/600
[#602]: https://github.com/forest-rs/layerstack/pull/602
[#603]: https://github.com/forest-rs/layerstack/pull/603
[#604]: https://github.com/forest-rs/layerstack/pull/604
[#606]: https://github.com/forest-rs/layerstack/pull/606
[#619]: https://github.com/forest-rs/layerstack/pull/619
[#621]: https://github.com/forest-rs/layerstack/pull/621
[#623]: https://github.com/forest-rs/layerstack/pull/623
[@waywardmonkeys]: https://github.com/waywardmonkeys

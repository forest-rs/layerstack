<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `@forest-rs/layerstack` are for [0.1.1](#011-2026-12-11).

## [Unreleased]

### Added

- `new ChangeIndex(changes).impact(path)` checks resyncs, fields and affected subtrees on a receipt or change notice.
- `Explanation.seededByFallback` identifies sparse array and dictionary values composed over schema defaults.
- `TerminalSource.issues` includes failed connections even when a later render context succeeds.
- Select all populated prims and traverse native instance proxies independently in `primPaths` and `childPrims`.
- `setPrimvar` writes a default and its interpolation, element size and optional indices in one edit.
- `Primvar.unauthoredValuesIndex` exposes the placeholder index, or −1 when absent.
- Navigate from the default prim and read typed children and attribute
  connections. Existing child path reads stay unchanged.
- Use `stage.inspectWorldBounds` to report unavailable bounds by input position.
  Existing `worldBounds` queries still throw on the first bounds error.
- Start an empty scene with `layerstack.create`. Collect ordered edits with
  `stage.edit()` and prim handles. Existing `stage.apply` calls remain valid.
- Set a top-level default prim with `setDefaultPrim`. Use `setTranslateOp`
  to update a single op on an arbitrary stack. `setTranslate` keeps its
  common-transform checks. These additions need the matching Wasm build.

### Fixed

- Accept caller-built `Explanation` and `TerminalSource` records from 0.1.1.
  Query results still include the fallback flag and terminal diagnostics.
- Navigate ordinary prims and read primvar placeholder indices on older ABI 11
  modules. Report `module.abi` for operations that need newer exports.
- Material terminals and attribute explanations accept earlier ABI 11 modules that omit diagnostics or fallback seed information.
- Reject invalid variant selections during editing before they can prevent USDA export.

## [0.1.1][] (2026-12-11)

### Added

- Inspect the authoring layer of a reference or payload through
  `CompositionArc.authoringLayer`. ([#590][] by [@waywardmonkeys][])
- Supply optional `ResolveOptions.sizeOf` hints so known-size assets can
  fetch concurrently within the byte budget. ([#590][] by [@waywardmonkeys][])

### Fixed

- Keep completed work and import failures in `LayerstackError.partialResult`
  when a resolve rejects. ([#590][] by [@waywardmonkeys][])
- Include a diagnostic identifier and reason for paths that escape a
  USDZ. ([#590][] by [@waywardmonkeys][])
- Display round-trippable float32 decimals, real-first quaternions, and
  USD asset delimiters in `formatValue`. ([#590][] by [@waywardmonkeys][])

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

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...HEAD
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.1
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[#590]: https://github.com/forest-rs/layerstack/pull/590
[@waywardmonkeys]: https://github.com/waywardmonkeys

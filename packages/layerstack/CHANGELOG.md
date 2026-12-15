<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `@forest-rs/layerstack` are for [0.1.3](#013-2026-12-15).

## [Unreleased]

## [0.1.3][] (2026-12-15)

### Added

- Import `Layerstack` from `@forest-rs/layerstack/embedded` to wrap an
  initialized native module without bundling the standalone Wasm loader.
  ([#649][] by [@waywardmonkeys][])

### Fixed

- Keep package-relative paths in the archive even when a directory precedes
  `..`. Read `stage.status().unresolved` for the new `message` field and
  check `reason === "io.package_escape"` for paths outside the archive.
  ([#623][] by [@waywardmonkeys][])

## [0.1.2][] (2026-12-14)

### Added

- Create an empty scene with `layerstack.create`. Collect edits with
  `stage.edit()` and commit them as one undoable transaction. `setDefaultPrim`
  sets a top-level default prim. `setTranslateOp` updates a single op on an
  arbitrary stack. ([#595][] by [@waywardmonkeys][])
- Use generated editors such as `edit.defineCamera(path)` and `edit.mesh(path)`
  for 61 concrete prim types. Apply single and named API schemas and set typed
  properties directly. ([#620][] by [@waywardmonkeys][])
- Collect `primPaths` by schema, navigate from the default prim, and read
  `childPrims` and attribute connections. Choose whether to include all
  populated prims or enter instances.
  ([#596][], [#600][] and [#603][] by [@waywardmonkeys][])
- Report unavailable bounds by input position with `stage.inspectWorldBounds`.
  `worldBounds` still throws on the first bounds error.
  ([#599][] by [@waywardmonkeys][])
- Author primvar defaults, interpolation, element size and indices together with
  `setPrimvar`. Read the placeholder index with `Primvar.unauthoredValuesIndex`.
  ([#602][] by [@waywardmonkeys][])
- Inspect failed connections across render contexts with `TerminalSource.issues`
  and identify sparse values composed over defaults with
  `Explanation.seededByFallback`. ([#604][] and [#606][] by [@waywardmonkeys][])
- Query resyncs, changed fields and affected subtrees repeatedly with `new
  ChangeIndex(changes).impact(path)`. ([#611][] by [@waywardmonkeys][])

### Fixed

- Reject invalid variant selections during editing before they can prevent USDA
  export. ([#595][] by [@waywardmonkeys][])
- Accept 0.1.1 records and keep the new fields on query results. Earlier ABI 11
  modules support ordinary navigation and primvar index reads. Operations
  requiring newer exports report `module.abi`.
  ([#606][] and [#621][] by [@waywardmonkeys][])
- Load raw 0.1.0 and 0.1.1 Wasm binaries with the 0.1.2 wrapper by recognizing
  their clock imports. ([#622][] by [@waywardmonkeys][])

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

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.3...HEAD
[0.1.3]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...layerstack-0.1.3
[0.1.2]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.1
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[#590]: https://github.com/forest-rs/layerstack/pull/590
[#595]: https://github.com/forest-rs/layerstack/pull/595
[#596]: https://github.com/forest-rs/layerstack/pull/596
[#599]: https://github.com/forest-rs/layerstack/pull/599
[#600]: https://github.com/forest-rs/layerstack/pull/600
[#602]: https://github.com/forest-rs/layerstack/pull/602
[#603]: https://github.com/forest-rs/layerstack/pull/603
[#604]: https://github.com/forest-rs/layerstack/pull/604
[#606]: https://github.com/forest-rs/layerstack/pull/606
[#611]: https://github.com/forest-rs/layerstack/pull/611
[#620]: https://github.com/forest-rs/layerstack/pull/620
[#621]: https://github.com/forest-rs/layerstack/pull/621
[#622]: https://github.com/forest-rs/layerstack/pull/622
[#623]: https://github.com/forest-rs/layerstack/pull/623
[#649]: https://github.com/forest-rs/layerstack/pull/649
[@waywardmonkeys]: https://github.com/waywardmonkeys

<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `@forest-rs/layerstack_stagehand` are for [0.1.2](#012-2026-12-14).

## [Unreleased]

### Added

- Check `isMirrored(item, index)` to select front-face winding per instance.
- Check `stagehand.trapped()` after an error. Call `await loadStagehand()`
  again to recover in the same realm and rebuild native plans.

### Fixed

- Include additional texture coordinates and their vertex splits in mesh
  estimates when a material reads them.
- Update draw items when a binding's target gains or loses its Material type.
- Keep compact position decoding finite when a point contains NaN or infinity.
- Disposing a draw list is final. Create a new list instead of refreshing
  a disposed one, which now throws `draw_list.disposed`.
- Reject invalid tessellation and curve counts with `argument.invalid` before
  WebAssembly can reinterpret negative values as large unsigned integers.

## [0.1.2][] (2026-12-14)

### Changed

- Use less temporary and retained memory when planning meshes. Reuse vertices
  directly by point where possible and keep only the source maps needed by the
  mesh's primvars. ([#597][] by [@waywardmonkeys][])

## [0.1.1][] (2026-12-11)

### Fixed

- Anchor bare and file-relative texture paths to their authoring USDZ,
  including nested packages and sparse UDIM sets. ([#590][] by [@waywardmonkeys][])
- Accept Layerstack 0.1.x as a peer. On 0.1.0, report a missing texture
  when the archive directory cannot identify the root layer safely.
  ([#590][] by [@waywardmonkeys][])

## [0.1.0][] (2026-12-11)

This is the initial release.

### Added

- Read composed Layerstack meshes, curves, points and implicit shapes. Build
  renderer-ready buffers with per-material draw ranges and topology diagnostics.
- Keep draw lists, vertex buffers, cameras, lights and materials current from
  stage changes and time. Inspect buffer costs, work counts and draw budgets.
- Install the bundled Wasm module in browsers or Node.js 22.18 and later with
  `@forest-rs/layerstack@0.1.0` as a peer.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...HEAD
[0.1.2]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2
[0.1.1]: https://github.com/forest-rs/layerstack/compare/88209cdf4e86853b1242f580f828ccad264b7fa2...layerstack-0.1.1
[0.1.0]: https://www.npmjs.com/package/@forest-rs/layerstack_stagehand/v/0.1.0

[#590]: https://github.com/forest-rs/layerstack/pull/590
[#597]: https://github.com/forest-rs/layerstack/pull/597
[@waywardmonkeys]: https://github.com/waywardmonkeys

<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack` are for [0.1.2](#012-2026-12-14).

## [Unreleased]

### Added

- Transfer prim specs between maps and layers without reallocating each spec
  using `LayerPrims::into_boxed_iter` and `Layer::insert_prims`.

### Changed

- Scan the source namespace once when a transaction copies the same leaf
  prim to consecutive destinations.

### Fixed

- Keep the original asset path on unresolved arc diagnostics so hosts can
  match them to the failed read.

## [0.1.2][] (2026-12-14)

### Changed

- Avoid temporary heap storage for common textual prim and property lookups.
  ([#594][] by [@waywardmonkeys][])
- Compare matching property and child layouts in linear time during reload.
  Preserve equivalent bound references, payloads and sublayers without cloning a
  layer. ([#594][] by [@waywardmonkeys][])

## [0.1.1][] (2026-12-11)

### Added

- Inspect the layer that authored a surviving reference or payload through
  `PrimNode::authoring_layer`. ([#590][] by [@waywardmonkeys][])

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Compose USD layer stacks, references, payloads, inherits, specializes,
  variants, relocates and native instances. The host controls the store, asset
  resolution and loading.
- Query prims, properties and relationship targets through `StageView`. Inspect
  authored opinions, composition arcs, time mappings and value contributors.
- Resolve defaults, time samples, splines, value clips and sparse array edits.
  Retained queries reuse results while their composition evidence is current.
- Select local layers, direct variants and exact authored sources with
  store-bound handles. Transactions verify the chosen namespace and time mapping
  before writing, return changed layer handles and produce guarded inverses.
- Prepare namespace moves and deletes with path repairs and an affected-layer
  preview. Inspect authored and composed change notices with bounded history.
- Flatten the composed stage or consolidate its local layer stack. The core
  supports `no_std` with allocation.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...HEAD
[0.1.2]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.1
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#590]: https://github.com/forest-rs/layerstack/pull/590
[#594]: https://github.com/forest-rs/layerstack/pull/594
[@waywardmonkeys]: https://github.com/waywardmonkeys

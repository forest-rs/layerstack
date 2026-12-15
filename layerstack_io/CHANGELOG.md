<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_io` are for [0.1.2](#012-2026-12-14).

## [Unreleased]

### Added

- Use `StageDocument::loaded_layer_id` for an exact identifier lookup
  without enumerating the store or resolving a relative path.

### Fixed

- Honor stronger reference deletes when the host supplies a sublayer and
  its targets after opening the stage.
- Keep paths containing directory navigation inside the authoring package.
  Check `UnresolvedAsset::message` for the failure detail and match
  `IoErrorKind::PackageEscape` for a path above the package root.

## [0.1.2][] (2026-12-14)

### Added

- Supply host-owned asset bytes with `HostStorage`. Use
  `StageDocument::apply_with_failures` to retain per-asset failures when an edit
  triggers a load. ([#592][] by [@waywardmonkeys][])
- Check variant selections with `usda::writer::is_variant_selection` before
  authoring them. ([#595][] by [@waywardmonkeys][])
- Select scene and package validators by name or keyword with
  `validation::ValidatorSelection`. Only whole-stage contexts gather package
  evidence. ([#611][] by [@waywardmonkeys][])

### Fixed

- Reload host-backed stages without re-anchoring a relative root identifier or
  requesting released bytes just to rebind a missing dependency.
  ([#592][] by [@waywardmonkeys][])

## [0.1.1][] (2026-12-11)

### Added

- Qualify an asset path inside its authoring USDZ without reading payloads or
  consulting host storage. This includes bare UDIM patterns with packaged
  tiles. ([#590][] by [@waywardmonkeys][])

### Fixed

- Report an attempted package-qualified identifier and a rejection reason
  for asset paths that escape a USDZ. ([#590][] by [@waywardmonkeys][])

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Read and write USDA, USDC and USDZ. USDC readers cover crate versions 0.4
  through 0.16 and can retain encoded arrays for lazy decoding with `std`.
- Open a retained `StageDocument` with filesystem, memory or
  application-provided storage. Inspect requested assets, anchored identifiers,
  format dependencies and import diagnostics.
- Save dirty source layers or session layers, export a chosen layer by handle,
  and save exactly the layers listed in an apply report. Prepare reloads for
  inspection before committing and choose a policy for unsaved edits.
- List USDZ members, read selected package byte ranges, access assets in nested
  packages and prepare localized USDZ outputs.
- Register application file formats and dynamic payload readers and use
  validation hooks for composed stages and packages.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...HEAD
[0.1.2]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.1
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#590]: https://github.com/forest-rs/layerstack/pull/590
[#592]: https://github.com/forest-rs/layerstack/pull/592
[#595]: https://github.com/forest-rs/layerstack/pull/595
[#611]: https://github.com/forest-rs/layerstack/pull/611
[@waywardmonkeys]: https://github.com/waywardmonkeys

<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_io` are for [0.1.0](#010-2026-12-10).

## [Unreleased]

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

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

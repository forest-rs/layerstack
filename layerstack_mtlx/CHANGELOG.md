<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_mtlx` are for [0.1.1](#011-2026-12-15).

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.1.1][] (2026-12-15)

### Added

- Build just the requested standard nodes with `standard_shader_nodes_for`.
  Duplicate identifiers select one node. `UnknownNodeDef` identifies the
  first missing definition. ([#625][] by [@waywardmonkeys][])

## [0.1.0][] (2026-12-10)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Read bounded MaterialX XML documents and upgrade 1.38 content to 1.39 before
  translation. Report diagnostics for undeclared namespace prefixes.
- Translate materials, shader graphs, look assignments, collections and variants
  to USD using OpenUSD `usdMtlx` conventions. Resolve NodeDefs by namespace,
  type, inputs and version, using the MaterialX 1.39.5 standard library.
- Read includes through host storage, track authored and resolved include and
  texture dependencies, and preserve includes when saving a supported edit.
- Register standard and document-defined shader definitions for shading
  validation. Enable `MtlxFileFormat` through the `io` feature to open or
  reference `.mtlx` directly from `StageDocument`.

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.3...HEAD
[0.1.1]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.0...layerstack-0.1.3
[0.1.0]: https://github.com/forest-rs/layerstack/releases/tag/layerstack-0.1.0

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#625]: https://github.com/forest-rs/layerstack/pull/625
[@waywardmonkeys]: https://github.com/waywardmonkeys

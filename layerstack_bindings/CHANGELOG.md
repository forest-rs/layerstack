<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

The latest release notes for `layerstack_bindings` are for [0.1.0](#010-2026-12-14).

## [Unreleased]

### Changed

- Raise the minimum supported Rust version to 1.91.

## [0.1.0][] (2026-12-14)

This release has an [MSRV][] of 1.89.

This is the initial release.

### Added

- Borrow numeric storage and construct checked values while preserving USD
  roles, tuple shapes and empty arrays. ([#592][] by [@waywardmonkeys][])
- Match authored references and payloads by identity, classify paths, read
  attribute connections and select the same traversal policy for children and
  whole stages. ([#595][], [#600][] and [#603][] by [@waywardmonkeys][])
- Share the names of composition arcs, opinion roles, property changes and value
  clip diagnostics across language adapters.
  ([#606][], [#611][] and [#619][] by [@waywardmonkeys][])

[Unreleased]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.2...HEAD
[0.1.0]: https://github.com/forest-rs/layerstack/compare/layerstack-0.1.1...layerstack-0.1.2

[MSRV]: https://github.com/forest-rs/layerstack#release-verification

[#592]: https://github.com/forest-rs/layerstack/pull/592
[#595]: https://github.com/forest-rs/layerstack/pull/595
[#600]: https://github.com/forest-rs/layerstack/pull/600
[#603]: https://github.com/forest-rs/layerstack/pull/603
[#606]: https://github.com/forest-rs/layerstack/pull/606
[#611]: https://github.com/forest-rs/layerstack/pull/611
[#619]: https://github.com/forest-rs/layerstack/pull/619
[@waywardmonkeys]: https://github.com/waywardmonkeys

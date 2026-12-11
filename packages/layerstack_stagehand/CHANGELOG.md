<!-- Instructions

This changelog follows the patterns described here: <https://keepachangelog.com/en/>.

Subheadings to categorize changes are `added, changed, deprecated, removed, fixed, security`.

-->

# Changelog

## [Unreleased]

### Added

- Read composed Layerstack meshes, curves, points and implicit shapes. Build
  renderer-ready buffers with per-material draw ranges and topology diagnostics.
- Keep draw lists, vertex buffers, cameras, lights and materials current from
  stage changes and time. Inspect buffer costs, work counts and draw budgets.
- Install the bundled Wasm module in browsers or Node.js 22.18 and later with
  `@forest-rs/layerstack@0.1.0` as a peer.

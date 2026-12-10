# Changelog

## Unreleased

Initial release.

- USDA, USDC and USDZ readers and writers, in the `usda`, `usdc` and `usdz`
  modules.
- Host-owned storage and retained stage documents for loading USDA, USDC and USDZ.
- Layer selection for `StageDocument::save_layers` and `export_layer` takes
  store-bound `LayerHandle`s. Select the root with `document.view().root_layer()`
  or look up another resident layer with `document.view().layer(id)`.
  The raw document accessor is `root_layer_id()`.
- Explicit source tracking, dirty-layer saves, session-layer saves, exports and
  reload policies that protect unsaved edits.
- Filesystem transport with caller-selected roots and search paths behind the
  default `std` feature; custom storage works with `no_std` + `alloc`.

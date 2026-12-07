# Changelog

## 0.1.0 — Unreleased

- Initial MaterialX (`.mtlx`) XML parser, `UsdShade` layer translator,
  `ExternalDependencies` extractor, and `layerstack_io::FileFormat` integration
  (`MtlxFileFormat`).
- Input `unit` and `unittype` attributes are left untranslated, as OpenUSD's
  `usdMtlx` leaves them.
- Local custom nodes author `info:implementationSource = "sourceAsset"`,
  `info:mtlx:sourceAsset` and its sub-identifier, as OpenUSD's `usdMtlx`
  does (`MtlxDocument::source_uri`, `NodeDef::source_uri`).

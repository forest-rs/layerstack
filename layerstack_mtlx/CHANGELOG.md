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
- Shader `info:id`s are chosen among the document's and the MaterialX
  standard library's `<nodedef>`s by type, input types and version, as
  OpenUSD's `usdMtlx` does; unmatched nodes get no id or outputs, unless
  the document has unmerged includes or predates 1.39. `write_mtlx` names a
  standard definition with `nodedef` where its node has several of its type.
  `IncludeDirective::merged` records what `resolve_includes_with` merged,
  which now keeps included documents in include order.

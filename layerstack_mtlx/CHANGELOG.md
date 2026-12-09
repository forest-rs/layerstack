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
- Inputs and outputs carry the UI attributes OpenUSD's `usdMtlx`
  translates (`helptext`, `enum`, `uifolder`, `uiname`, `doc`) where it
  translates them (`PortInput::help_text`, `PortOutput::doc`); a
  material's inputs no longer take `uiname`, and a functional graph's
  interface includes its base definitions' inputs.
- A 1.38 document is upgraded to 1.39 as it is read, as MaterialX
  1.39.5's reader upgrades it before OpenUSD translates it
  (`MtlxDocument::upgraded_from`); a material always records
  `config:mtlx:version`, `"1.39"` for a document without a version.
  `parse_mtlx_with_includes` reads a document's includes before it, so
  that its upgrade sees what they bring in.
- A document's own `<output>`s are read as such
  (`MtlxDocument::outputs`), not as nodes, and translated as the outputs
  of the implicit node graph its top-level nodes make, which a material's
  shader input naming one by `output` alone reads, as in OpenUSD's
  `usdMtlx`.
- A namespace prefix used without a declaration no longer fails parsing:
  its elements and attributes keep their written names, as MaterialX
  reads them, with a warning per prefix (`MtlxDocument::diagnostics`).
  Definitions are indexed by their qualified node and nodes looked up in
  their namespace first, as `Node::getNodeDef` does (`NodeDef::namespace`,
  `ShaderNode::namespace`).
- `<implementation>` elements are modelled (`MtlxDocument::implementations`,
  `Implementation`), and a definition's implementation and a graph's
  definition are found as `MaterialX`'s `NodeDef::getImplementation` and
  `NodeGraph::getNodeDef` find them, `<implementation nodegraph>` links
  included. Translation uses both: a graph linked to its definition is
  translated as one with a `nodedef`, a definition implemented first by
  source code is no local custom node, and a graph naming a definition the
  document does not declare is named after itself.

# layerstack_mtlx

Pure-Rust, `no_std + alloc`, zero-`unsafe` MaterialX (`.mtlx`) reader and
`UsdShade` layer translator for [`layerstack`](../layerstack/).

## What it does

- Parses MaterialX 1.38/1.39 XML documents directly over `roxmltree` (zero
  transitive dependencies, DTD disabled, explicit byte/depth/element/array limits).
  A namespace prefix used without a declaration is read as part of the
  name, as MaterialX reads it (`<npr_test:toon_shade>` is a node of category
  `npr_test:toon_shade`), with a warning (`MtlxDocument::diagnostics`), and
  definitions are found by qualified node, as MaterialX finds them
  (`NodeDef::namespace`, `ShaderNode::namespace`).
- Translates `<surfacematerial>`, `<volumematerial>`, `<nodegraph>`, shader
  nodes (`standard_surface`, `open_pbr_surface`, `gltf_pbr`, `UsdPreviewSurface`,
  `image`, `tiledimage`, `geompropvalue`, math/color/channel nodes, and arbitrary
  custom `<nodedef>`s), `<look>` material assignments, `<collection>`s, and
  `<variantset>`s into a `layerstack::Layer` matching OpenUSD `usdMtlx`
  conventions (`/MaterialX`, `MaterialXConfigAPI`, `Materials`, `NodeGraphs`,
  `Shader` `info:id`, `outputs:mtlx:*`, `colorSpace` metadata, and `fileprefix`
  asset paths).
- Chooses each shader's `info:id` as OpenUSD's `usdMtlx` does: the
  document's own `<nodedef>`s first, then the MaterialX 1.39.5 standard
  library (`layerstack_schemas::materialx::standard_library`), matching the
  node's category, type, input types and version. A node no definition
  matches gets no `info:id` and no outputs (a material's shader is not
  translated) and is reported as a diagnostic. Local custom nodes, defined
  and implemented by a `<nodegraph>` in the document (its `nodedef`, or an
  `<implementation nodegraph>` linking the two), name the document as
  their `info:mtlx:sourceAsset`.
- Carries the UI attributes OpenUSD's `usdMtlx` translates: inputs of
  nodes in node graphs and node graph interface inputs (a functional
  graph's from its definition, base definitions first) take `helptext`
  and `doc` as their documentation, `enum` as `allowedTokens`, `uifolder`
  as `displayGroup` (`/` becoming `:`) and `uiname` as `displayName`; a
  material's inputs and every output take `doc` alone, and variants copy
  values only. `enumvalues`, the `ui*` ranges and units stay untranslated.
- Upgrades a 1.38 document to 1.39 as it reads it, as MaterialX 1.39.5's
  reader does before OpenUSD translates it (`Document::upgradeVersion`):
  `channels` attributes become `swizzle` nodes, and `swizzle`, thin-film
  `layer`, `subsurface_bsdf`, `switch`, `atan2` and `normalmap` nodes take
  their 1.39 forms; materials then record `config:mtlx:version = "1.39"`
  and `MtlxDocument::upgraded_from` the version as written. Older
  documents are read as written, and each included document is upgraded
  by its own version. `parse_mtlx_with_includes` reads the includes
  first, as MaterialX does, so that the upgrade sees the types and names
  they bring in; unlike MaterialX's, it does not rewrite them.
- `MtlxFileFormat` reads a document's `<xi:include>`d files into its one
  layer, as `parse_mtlx_with_includes` and OpenUSD's `usdMtlx` read them,
  through the stage document's storage (`FormatSource::read_asset`): each
  found as MaterialX finds a loose file (beside the top-level include it
  came through, then beside the document), the first element of a name
  winning, recorded as a dependency of the layer that a reload checks,
  and asked for like any other source when a host has not supplied it
  yet. Saving the layer writes the includes back, not their content, and
  refuses a change to what they brought in. A node of a document read without its
  includes, whose definition only an included file may declare, and an
  unmatched node of a document still older than 1.39, is kept without an
  `info:id`, with an `out` of the node's type, and reported.
- Extracts explicit external dependencies (`<xi:include>` documents and
  `filename` texture assets) for host packaging, reload, and USDZ workflows.
- Describes the standard library's and a document's `<nodedef>`s as shader
  nodes (`standard_shader_nodes`, `shader_nodes`), as OpenUSD's `usdMtlx`
  Sdr plugins do, and the node a `Shader` prim's `mtlx` source asset names
  (`shader_node_for`), for a host to register under the request's key.
  With `materialx-attributes`, pass the layer's `info:id` strings to
  `standard_shader_nodes_for` to build only its standard nodes. It reports
  the first unknown identifier before anything is registered. Register
  the result with `ShaderNodeRegistry::register_all` and check `conflicts`.
  This also works without `std`.
  `sdr::ShaderNodeOptions` names the primary UV set (`st` by default, as
  OpenUSD's `USDMTLX_PRIMARY_UV_NAME` setting does). A document's result
  lists the includes it has not merged and the inherited definitions it
  cannot see. The standard library's attributes (labels, help, ranges,
  options) come from its attribute table, which the default
  `materialx-attributes` feature embeds; without it,
  `standard_shader_nodes_with` takes a copy read at run time
  (`layerstack_schemas::materialx::MaterialXAttributes::parse`), as the
  WebAssembly package does. Translation never needs the table.
- Provides `MtlxFileFormat` (under the default `io` feature) implementing
  `layerstack_io::FileFormat`, so `StageDocument` can open `.mtlx` files
  directly or compose `.mtlx` layers referenced from `.usda`, `.usdc`, or
  `.usdz` stages.

## Quickstart

```rust
use layerstack::{InMemoryStore, LayerId, Stage, StageOptions, Time};
use layerstack_mtlx::{MtlxOptions, read_mtlx};

let xml = r#"<?xml version="1.0"?>
<materialx version="1.39" colorspace="lin_rec709">
  <standard_surface name="SR_paint" type="surfaceshader">
    <input name="base_color" type="color3" value="0.8, 0.2, 0.1" />
    <input name="specular_roughness" type="float" value="0.35" />
  </standard_surface>
  <surfacematerial name="M_paint" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_paint" />
  </surfacematerial>
</materialx>"#;

let mut store = InMemoryStore::default();
let read = read_mtlx(xml, LayerId(1), store.tokens(), store.paths(), &MtlxOptions::default())?;
store.insert_layer(read.layer);

let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
let view = stage.view(&store);
assert_eq!(
    view.attribute("/MaterialX/Materials/M_paint.inputs:specular_roughness")
        .and_then(|a| a.value::<f32>(Time::Default)),
    Some(0.35)
);
# Ok::<(), layerstack_mtlx::MtlxError>(())
```

Register `.mtlx` with `layerstack_io::StageDocument`:

```rust
# #[cfg(feature = "io")]
# fn run() -> Result<(), Box<dyn std::error::Error>> {
use std::sync::Arc;
use layerstack_io::{FileFormats, MemoryStorage, OpenOptions, StageDocument};
use layerstack_mtlx::MtlxFileFormat;

let mut storage = MemoryStorage::new();
storage.insert("look.mtlx", br#"<materialx version="1.39">
  <open_pbr_surface name="SR_metal" type="surfaceshader">
    <input name="base_metalness" type="float" value="1.0" />
  </open_pbr_surface>
  <surfacematerial name="M_metal" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_metal" />
  </surfacematerial>
</materialx>"#.to_vec())?;

let mut open = OpenOptions::default();
open.loading.formats = FileFormats::default().with(Arc::new(MtlxFileFormat::new()))?;
let doc = StageDocument::open(storage, "look.mtlx", open)?;
assert!(doc.view().prim("/MaterialX/Materials/M_metal").is_some());
# Ok(()) }
# #[cfg(feature = "io")]
# run().unwrap();
```

Requires Rust **1.89** or later. Licensed under Apache-2.0 OR MIT.

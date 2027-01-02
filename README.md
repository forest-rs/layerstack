# Layerstack

Layerstack is a pure Rust implementation of OpenUSD with JavaScript,
TypeScript, C#, Python and C bindings. Keep a live stage to trace a value
back to its source layer, switch a variant or undo an edit. Your application
controls asset loading and rendering.

[**Try Layerstack in your browser**](https://forest-rs.github.io/layerstack/) · [Web guide](docs/web.md) · [Bindings](bindings/) · [Rust](#rust) · [CLI](layerstack_cli/) · [Conformance](COMPLIANCE.md)

[![Open the interactive paper boat to change its USD variant and edit sail geometry](packages/three-example/boat.png)](https://forest-rs.github.io/layerstack/three-example/)

## Try it in Three.js

[Launch the paper boat](https://forest-rs.github.io/layerstack/three-example/) in a WebGL 2 browser.
Switch the boat's color, lower its sails and undo both edits. The counters
show when Stagehand can refill a mesh without triangulating it again.

To run the [example source](packages/three-example/) locally, use Node.js
22.18 or later and npm from a checkout.

```sh
cd packages/three-example
npm ci
npm run dev
```

Open the URL Vite prints. The published npm packages include their Wasm
modules, so this example needs no Rust build.

## Choose a starting point

| I want to… | Start here |
| --- | --- |
| Open and edit a stage in JavaScript or TypeScript | [Install `@forest-rs/layerstack` and try an edit](packages/layerstack/) in Node or the browser |
| Connect an existing renderer | [Web integration guide](docs/web.md) and [`@forest-rs/layerstack_stagehand`](packages/layerstack_stagehand/) for typed buffers and draw changes |
| See which layer supplied a value | [Browser walkthrough](https://forest-rs.github.io/layerstack/demo/) ([source](packages/demo/)) with a layered scene, references, variants and undo |
| Explore a scene in 3D | [Three.js editor](https://forest-rs.github.io/layerstack/editor/) ([source](packages/editor/)) with a WebGPU viewport, schema inspector, animation and USDZ export |
| Author with C#, Python or C | [Compare bindings](bindings/), [build the native library](layerstack_ffi/) or run the [market example](bindings/examples/) |
| Inspect a file from the terminal | [CLI commands](layerstack_cli/) for diffs, validation, dependencies and explanations |

## Getting started

### Rust

With Rust 1.89 or later, open a local USD stage (`.usd`, `.usda`, `.usdc`, or `.usdz`) with OpenUSD
schema fallbacks. Enable the `schemas` feature on `layerstack_io`.

```rust,no_run
use layerstack::Time;
use layerstack_io::StageDocument;

let doc = StageDocument::open_file_with_schemas("scene.usd", layerstack_schemas::openusd)?;
let size: Option<f64> = doc
    .view()
    .attribute("/World/Cube.size")
    .and_then(|a| a.value(Time::Default));
```

For custom search paths, in-memory/network transports, session layers, or load
rules, start with [layerstack_io](layerstack_io/README.md). For pure in-memory
composition without filesystem I/O, start with [Layerstack's guide](layerstack/README.md).
For settings, document overrides, or non-USD typed data, start with
[opinionated's guide](opinionated/README.md). Applications own rendering and
execution policy.

### Command line

To compare the opinions authored in two layers, run
`cargo run -p layerstack_cli --bin layerstack -- diff before.usda after.usdc`.
The [diff command](layerstack_cli/README.md#compare-authored-layers) accepts
text and binary USD and can emit JSON for CI. Add `--composed` to compare
the resolved stages, including changes in their dependencies. To trace a changed property to
the contributing layer and spec, run `layerstack explain scene.usda /Model.weight`.
See [explaining a composed property](layerstack_cli/README.md#explain-a-composed-property).

## Workspace

- **Composition** passes **146 / 146** upstream AOUSD
  supplemental `pcp.txt` fixtures with **0 known mismatches** (full LIVERPS,
  implied classes, specializes, variants, relocates, native instancing,
  expression variables, value clips, splines, and sparse array edits).
- **File support** includes reading and writing USDA, USDC **0.4–0.16**
  and USDZ. Layerstack ships **17** static OpenUSD **26.11** schema
  domains and a schema generator for custom libraries.
- **The core crates** use `no_std + alloc` and deny unsafe code. The
  [architecture guide](docs/architecture-and-authoring.md) covers the
  opinion resolution kernel, authoring transactions and undo.

See the **[Compliance Matrix](COMPLIANCE.md)** for the full section-by-section
mapping against AOUSD Core v1.0.1 and OpenUSD 26.11, including pinned
divergences and CI differential evidence.

| Crate | Responsibility |
| --- | --- |
| [`opinionated`](opinionated/) | `no_std + alloc` resolution of ordered opinions, list edits, recursive dictionaries, and typed sparse array edits |
| [`layerstack`](layerstack/) | USD layer stacks, composed prims, references, payloads, inherits, specializes, variants, relocates, atomic authoring, flattening, value queries, and provenance |
| [`layerstack_schemas`](layerstack_schemas/) | Generated OpenUSD 26.11 schema definitions and typed views, authoring, transforms, bounds, collections, bindings, shading sources, skinning, physics, and retained queries |
| [`layerstack_io`](layerstack_io/) | USDA, USDC (0.4–0.16) and USDZ reading and writing; host-owned storage, dependency loading, dynamic file formats, retained stage documents, explicit saves, exports and reload policies |
| [`layerstack_mtlx`](layerstack_mtlx/) | `no_std + alloc` MaterialX (`.mtlx`) reader, OpenUSD 26.11 `usdMtlx`-aligned `UsdShade` layer translator, external dependency inventory, and `layerstack_io::FileFormat` plugin |
| [`layerstack_cli`](layerstack_cli/) | Command-line tool (`layerstack`) for authored/composed diffs, property explanations, inspection, dependency inventory, material tracing and stage checks |
| [`layerstack_mesh_export`](layerstack_mesh_export/) | Meshes, Preview Surface materials, and static point instancers exported to USD and ARKit-compatible USDZ |
| [`layerstack_optimize`](layerstack_optimize/) | Mesh normal generation, extent baking, and vertex counts on composed USD stages |
| [`layerstack_bindings`](layerstack_bindings/) | Shared numeric layouts and change names for language adapters |
| [`layerstack_wasm`](layerstack_wasm/) | WebAssembly bindings: the native side of the TypeScript package |
| [`layerstack_ffi`](layerstack_ffi/) | Native C ABI, C# and Python adapters with [runnable examples](bindings/examples/) for stage authoring and mesh inspection |
| [`@forest-rs/layerstack`](packages/layerstack/) | TypeScript package: open, resolve, inspect, explain, edit and save stages in the browser or Node |
| [`layerstack_stagehand`](layerstack_stagehand/) | Render-ready buffers from a stage: triangulated meshes, face-varying primvars, normals, subset draw ranges and tessellated implicit shapes, with reports |
| [`layerstack_stagehand_wasm`](layerstack_stagehand_wasm/) | WebAssembly module of the stagehand TypeScript package |
| [`@forest-rs/layerstack_stagehand`](packages/layerstack_stagehand/) | TypeScript package: mesh and shape buffers from a stage read through `@forest-rs/layerstack` |
| [`layerstack_clusters`](layerstack_clusters/) | Experimental cluster level-of-detail DAGs for triangle meshes: locked-border simplification, monotonic errors and screen-space cuts |
| [`layerstack_schemagen`](layerstack_schemagen/) | Generates the OpenUSD schema tables and views, and compiles a custom `schema.usda` library into `generatedSchema.usda`, `plugInfo.json` and Rust views (`cargo install layerstack_schemagen`) |

## Conformance and verification

Layerstack is continuously verified against both the
[AOUSD Core specification](https://openusd.org/release/spec_usdcore.html) and
live OpenUSD **26.11** (`usd-core`) in CI:

- **[Compliance Matrix](COMPLIANCE.md)**: section-by-section coverage of AOUSD
  Core v1.0.1 and OpenUSD 26.11, explicit scope limits, and pinned divergences.
- **[Strict composition harness](layerstack_conformance/tests/conformance/composition_strict.rs)**:
  exact ordered prim stacks, property stacks, and values across all 146 upstream
  `pcp.txt` fixtures (0 known mismatches).
- **Differential & robustness suites**: 247 conformance modules covering USDA,
  USDC (0.4–0.16), USDZ, authoring, undo, namespace edits, time queries,
  splines, value clips, schemas, and mesh export, plus 6 libFuzzer targets.
- **[Compatibility and validation](docs/compatibility-and-validation.md)**:
  how support claims, versioned oracles, and failure/recovery bounds are
  maintained.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo run -p layerstack_examples --example minimal
cargo run -p layerstack_examples --example light_rig_slots
```

- [`layerstack_examples`](layerstack_examples/) contains runnable examples.
- [`layerstack_conformance`](layerstack_conformance/) contains fixture and interoperability tests.
- [`layerstack_schemagen`](layerstack_schemagen/) regenerates schema tables and views, and
  compiles custom schema libraries.
- [`layerstack_custom_schemas`](layerstack_custom_schemas/) is a schema library of its own,
  built as a downstream crate builds one with `layerstack_schemagen compile --rust`.
- [`wind_tunnel`](wind_tunnel/) contains benchmarks.
- [Architecture and authoring](docs/architecture-and-authoring.md) describes ownership,
  mapped edits, undo and publication contracts.
- [Compatibility and validation](docs/compatibility-and-validation.md) explains support
  claims, versioned oracles and failure/recovery evidence.
- [Measurement protocol](wind_tunnel/MEASUREMENT.md) defines reproducible workloads
  and the scope of timing and memory claims.
- `core-spec-supplemental-release_dec2025/` contains upstream test materials;
  `specs/` contains reference specifications. These are not part of the library packages.

## Release verification

The Rust crates require Rust 1.89 and are versioned individually. Check each
crate's manifest and changelog for its version. The two npm packages carry
their own versions and bundle their Wasm modules. The native C ABI, C# and
Python adapters and the Rust Stagehand crates are built from this repository.

Verify the actual library archives, including their registry dependency versions
and license files, before publishing. The archive checker requires Python 3.11
or later:

```sh
cargo package -p opinionated -p layerstack -p layerstack_schemas -p layerstack_io \
  -p layerstack_mtlx -p layerstack_cli -p layerstack_mesh_export -p layerstack_wasm \
  -p layerstack_bindings -p layerstack_optimize -p layerstack_schemagen --locked --all-features
python3 .github/check_packages.py "${CARGO_TARGET_DIR:-target}/package"
```

For a workspace release, publish `opinionated` first if the required version
is missing from crates.io. Then publish `layerstack`, `layerstack_schemas`
and `layerstack_io` in that order. Next publish `layerstack_bindings`,
`layerstack_mtlx`, `layerstack_mesh_export`, `layerstack_optimize` and
`layerstack_schemagen`. Finish with `layerstack_cli` and `layerstack_wasm`.
The CLI crate installs the `layerstack` command.

CI verifies all the workspace archives together. Registry publishing requires
each dependency to be available before its dependents are uploaded.

## License

Hand-written Rust code is licensed under either [Apache-2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option. Generated OpenUSD schema tables and views
also carry the [Tomorrow Open Source Technology License 1.0](layerstack_schemas/LICENSE-TOST-1.0)
and [notice](layerstack_schemas/NOTICE). Crate packages include their license
files; vendored upstream materials retain their own notices.

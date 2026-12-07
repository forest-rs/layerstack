# Layerstack and opinionated

Rust libraries for authored data composition. The workspace separates a generic
opinion-resolution kernel from USD scene composition and file formats.

| Crate | Responsibility |
| --- | --- |
| [`opinionated`](opinionated/) | `no_std + alloc` resolution of ordered opinions, list edits, recursive dictionaries, and typed sparse array edits |
| [`layerstack`](layerstack/) | USD layer stacks, composed prims, references, payloads, inherits, specializes, variants, relocates, atomic authoring, flattening, value queries, and provenance |
| [`layerstack_schemas`](layerstack_schemas/) | Generated OpenUSD schema definitions and typed views, authoring, transforms, bounds, collections, bindings, shading sources, and retained queries |
| [`layerstack_io`](layerstack_io/) | USDA, USDC and USDZ reading and writing; host-owned storage, dependency loading, retained stage documents, explicit saves, exports and reload policies |
| [`layerstack_cli`](layerstack_cli/) | Command-line tool (`layerstack`) for authored/composed diffs, property explanations, inspection, dependency inventory, material tracing and stage checks |
| [`layerstack_mesh_export`](layerstack_mesh_export/) | Meshes, Preview Surface materials, and static point instancers exported to USD |
| [`layerstack_wasm`](layerstack_wasm/) | WebAssembly bindings: the native side of the TypeScript package |
| [`@forest-rs/layerstack`](packages/layerstack/) | TypeScript package: open, resolve, inspect, explain, edit and save stages in the browser or Node |
| [`layerstack_stagehand`](layerstack_stagehand/) | Render-ready buffers from a stage: triangulated meshes, face-varying primvars, normals, subset draw ranges and tessellated implicit shapes, with reports |
| [`layerstack_stagehand_wasm`](layerstack_stagehand_wasm/) | WebAssembly module of the stagehand TypeScript package |
| [`@forest-rs/layerstack_stagehand`](packages/layerstack_stagehand/) | TypeScript package: mesh and shape buffers from a stage read through `@forest-rs/layerstack` |
| [`layerstack_clusters`](layerstack_clusters/) | Experimental cluster level-of-detail DAGs for triangle meshes: locked-border simplification, monotonic errors and screen-space cuts |
| [`layerstack_schemagen`](layerstack_schemagen/) | Generates the OpenUSD schema tables and views, and compiles a custom `schema.usda` library into `generatedSchema.usda`, `plugInfo.json` and Rust views (`cargo install layerstack_schemagen`) |

## Getting started

For settings, document overrides, or another host's typed data, start with
[opinionated's guide](opinionated/README.md). For USD composition over an
in-memory or custom layer store, start with [Layerstack's guide](layerstack/README.md).
For filesystem or custom-transport loading and saving, start with
[layerstack_io](layerstack_io/README.md). Its `usda`, `usdc` and `usdz` modules
also work directly on caller-owned bytes. Applications own rendering and execution policy.

To compare the opinions authored in two layers, run
`cargo run -p layerstack_cli --bin layerstack -- diff before.usda after.usdc`.
The [diff command](layerstack_cli/README.md#compare-authored-layers) accepts
text and binary USD and can emit JSON for CI. Add `--composed` to compare
the resolved stages, including changes in their dependencies. To trace a changed property to
the contributing layer and spec, run `layerstack explain scene.usda /Model.weight`.
See [explaining a composed property](layerstack_cli/README.md#explain-a-composed-property).

All library crates require Rust **1.89** or later and use `alloc`.
`layerstack_stagehand` (and its WebAssembly module) is not published yet: its
triangulation and curve dependencies are Git dependencies. See each crate's
documentation for features and supported operations.

## Status and conformance

Layerstack implements a growing subset of USD composition, guided by the
[AOUSD Core specification](https://openusd.org/release/spec_usdcore.html) and
OpenUSD behavior. It is not a fully conformant replacement for OpenUSD.
The upstream ordered composition fixtures are covered by the strict harness,
including implied classes, specializes, repeated arc occurrences, ancestral
arcs, variants, and relocates. Runtime value clips use host-loaded source layers;
asset requests and evaluation issues remain explicit. Stage controls include
session layers, layer muting, population masks, payload load rules and atomic
namespace edits. Format writers and schema queries have additional limits
documented by their crates.

The [strict composition harness](layerstack_conformance/tests/conformance/composition_strict.rs)
compares ordered prim/property stacks and values to upstream `pcp.txt` oracles
and records known mismatches explicitly. Separate differential tests cover
file formats, authoring, time queries, and mesh export. Passing these fixtures
is evidence for the tested subset, not a claim of complete USD support.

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

The published crates and the TypeScript package share version `0.1.0`,
except `opinionated`, which is versioned on its own (`0.2.0`); the crates need
Rust 1.89. The conformance harness, examples, the schema generator's downstream
fixture crate and benchmarks are repository tools marked `publish = false`.

Verify the actual library archives, including their registry dependency versions
and license files, before publishing. The archive checker requires Python 3.11
or later:

```sh
cargo package -p opinionated -p layerstack -p layerstack_schemas -p layerstack_io \
  -p layerstack_cli -p layerstack_mesh_export -p layerstack_wasm -p layerstack_schemagen \
  --locked --all-features
python3 .github/check_packages.py "${CARGO_TARGET_DIR:-target}/package"
```

A dependency-compatible publication order is `opinionated`, `layerstack`,
`layerstack_schemas`, `layerstack_io`, `layerstack_mesh_export`, `layerstack_wasm`,
`layerstack_cli` (which installs the `layerstack` command), then `layerstack_schemagen`. Packaging verifies the local
release set together; registry publication still requires those dependencies
and appropriate crate ownership. CI runs the same archive verification.

## License

Hand-written Rust code is licensed under either [Apache-2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option. Generated OpenUSD schema tables and views
also carry the [Tomorrow Open Source Technology License 1.0](layerstack_schemas/LICENSE-TOST-1.0)
and [notice](layerstack_schemas/NOTICE). Crate packages include their license
files; vendored upstream materials retain their own notices.

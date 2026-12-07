# Layerstack Compliance Matrix

This document maps **Layerstack** against the **AOUSD Core Specification v1.0.1** (`specs/aousd_core_spec_1.0.1_2025-12-12.pdf`) and **OpenUSD 26.11** (`layerstack_schemas::OPENUSD_VERSION`), with direct links to the implementing crates and automated conformance evidence.

For our policy on how support claims are validated and how regressions are pinned, see [Compatibility and validation](docs/compatibility-and-validation.md).

## Verification Summary

| Verification Surface | Evidence in Repository | CI Enforcement |
| --- | --- | --- |
| Strict AOUSD composition (`pcp.txt`) | **146 / 146** upstream supplemental fixtures pass with exact ordered prim stacks, property stacks, and resolved values (**0 known mismatches** in [`composition_strict.rs`](layerstack_conformance/tests/conformance/composition_strict.rs)) | Every PR & merge |
| Differential & behavioral conformance | **247** conformance test modules under [`layerstack_conformance/tests/conformance/`](layerstack_conformance/tests/conformance/) plus malformed-input & allocation-bound checks in [`usdc_robustness.rs`](layerstack_conformance/tests/usdc_robustness.rs) | Every PR & merge |
| Live OpenUSD 26.11 differential tests | CI installs `usd-core==26.11` and verifies schema tables (`layerstack_schemagen --check`), schema compiler output, OpenUSD oracles, dynamic file format fixtures, live `pxr` differential tests, and tutorial outputs ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) | Every PR & merge |
| Continuous fuzzing | **7** libFuzzer targets (`mtlx`, `stage`, `text`, `usda`, `usda_round_trip`, `usdc`, `usdz`) under [`fuzz/fuzz_targets/`](fuzz/fuzz_targets/) | Scheduled & manual ([`.github/workflows/fuzz.yml`](.github/workflows/fuzz.yml)) |
| Platform & safety guarantees | Workspace `#![deny(unsafe_code)]`, `no_std + alloc` core crates (`x86_64-unknown-none`), `wasm32-unknown-unknown`, `wasm32-wasip1`, Rust **1.89** MSRV, `Send + Sync` stage/store types | Every PR & merge |

Status legend used in the tables below:
- **Supported** — Implemented and verified by automated conformance / differential tests.
- **Partial** — Implemented for a defined scope with explicit limits noted in the table.
- **Out of scope** — Intentionally left to the host application or not implemented.

---

## AOUSD Core Specification v1.0.1

| Area | Spec Reference | Status | Implementation | Conformance Evidence |
| --- | --- | --- | --- | --- |
| **Scene Data Model & Value Types** | | | | |
| Scalar, tuple, matrix, array, token, string, asset, opaque, timecode, duration values | Core §4–§5, OpenUSD 26.11 (`GfDuration`) | **Supported** | [`layerstack`](layerstack/) | [`value_types.rs`](layerstack_conformance/tests/conformance/value_types.rs), [`value_matrix.rs`](layerstack_conformance/tests/conformance/value_matrix.rs), [`durations.rs`](layerstack_conformance/tests/conformance/durations.rs) |
| List ops (`SdfListOp`: explicit, prepended, appended, deleted, ordered) | Core §8 | **Supported** | [`opinionated`](opinionated/), [`layerstack`](layerstack/) | [`listop_combine_chain.rs`](layerstack_conformance/tests/conformance/listop_combine_chain.rs), [`target_list_edits.rs`](layerstack_conformance/tests/conformance/target_list_edits.rs) |
| Recursive dictionaries (`VtDictionary`) & custom metadata | Core §5, §7 | **Supported** | [`opinionated`](opinionated/), [`layerstack`](layerstack/) | [`dictionary_writing.rs`](layerstack_conformance/tests/conformance/dictionary_writing.rs), [`metadata.rs`](layerstack_conformance/tests/conformance/metadata.rs), [`metadata_by_key.rs`](layerstack_conformance/tests/conformance/metadata_by_key.rs) |
| Sparse array edits (`VtArrayEdit` compose & evaluate) | OpenUSD 26.11 / sparse-array-edits | **Supported** | [`opinionated`](opinionated/), [`layerstack`](layerstack/) | [`temporal_sparse.rs`](layerstack_conformance/tests/conformance/temporal_sparse.rs), [`usdc_versions.rs`](layerstack_conformance/tests/conformance/usdc_versions.rs) |
| **Paths & Scene Specs** | | | | |
| Prim, property, target, mapper, and variant selection paths (`SdfPath`) | Core §6 | **Supported** | [`layerstack`](layerstack/) | [`absolute_paths.rs`](layerstack_conformance/tests/conformance/absolute_paths.rs), [`variant_specs.rs`](layerstack_conformance/tests/conformance/variant_specs.rs), [`path_expression.rs`](layerstack_conformance/tests/conformance/path_expression.rs) |
| Pseudo-root, prim (`def`/`over`/`class`), attribute, relationship, variant specs | Core §7 | **Supported** | [`layerstack`](layerstack/) | [`define_prim.rs`](layerstack_conformance/tests/conformance/define_prim.rs), [`pseudo_root_edits.rs`](layerstack_conformance/tests/conformance/pseudo_root_edits.rs), [`property_fidelity.rs`](layerstack_conformance/tests/conformance/property_fidelity.rs) |
| **Composition Engine (LIVERPS)** | | | | |
| Layer stacks, sublayers, duplicate sublayers, sublayer cycles, layer offsets | Core §9–§10 | **Supported** | [`layerstack`](layerstack/) | [`composition_strict.rs`](layerstack_conformance/tests/conformance/composition_strict.rs), [`authored_sublayers.rs`](layerstack_conformance/tests/conformance/authored_sublayers.rs), [`layer_offsets.rs`](layerstack_conformance/tests/conformance/layer_offsets.rs), [`sublayer_offset_counts.rs`](layerstack_conformance/tests/conformance/sublayer_offset_counts.rs) |
| Local opinions, Inherits (incl. implied classes), VariantSets (incl. nested & fallbacks) | Core §10 | **Supported** | [`layerstack`](layerstack/) | [`composition_strict.rs`](layerstack_conformance/tests/conformance/composition_strict.rs), [`implied_classes.rs`](layerstack_conformance/tests/conformance/implied_classes.rs), [`variant_selection.rs`](layerstack_conformance/tests/conformance/variant_selection.rs), [`variant_branch_fields.rs`](layerstack_conformance/tests/conformance/variant_branch_fields.rs) |
| References & Payloads (external, internal, defaultPrim, subroot, list-edited, ancestral) | Core §10 | **Supported** | [`layerstack`](layerstack/) | [`composition_strict.rs`](layerstack_conformance/tests/conformance/composition_strict.rs), [`ancestral_arcs.rs`](layerstack_conformance/tests/conformance/ancestral_arcs.rs), [`internal_arcs.rs`](layerstack_conformance/tests/conformance/internal_arcs.rs), [`default_prim.rs`](layerstack_conformance/tests/conformance/default_prim.rs) |
| Specializes (root propagation, implied specializes, placement ordering) | Core §10 | **Supported** | [`layerstack`](layerstack/) | [`composition_strict.rs`](layerstack_conformance/tests/conformance/composition_strict.rs), [`specializes_placement.rs`](layerstack_conformance/tests/conformance/specializes_placement.rs), [`specializes_propagation.rs`](layerstack_conformance/tests/conformance/specializes_propagation.rs) |
| Relocates (layer-level & referenced-stack relocates, source prohibition, cycle/conflict diagnostics) | Core §10 | **Supported** | [`layerstack`](layerstack/) | [`composition_strict.rs`](layerstack_conformance/tests/conformance/composition_strict.rs), [`relocates.rs`](layerstack_conformance/tests/conformance/relocates.rs), [`prim_relocates.rs`](layerstack_conformance/tests/conformance/prim_relocates.rs) |
| Repeated arc occurrences, cycle detection, bounded recursion depth, composition error ordering | Core §10 | **Supported** | [`layerstack`](layerstack/) | [`arc_cycles.rs`](layerstack_conformance/tests/conformance/arc_cycles.rs), [`nested_arc_depth.rs`](layerstack_conformance/tests/conformance/nested_arc_depth.rs), [`composition_errors.rs`](layerstack_conformance/tests/conformance/composition_errors.rs), [`composition_limits.rs`](layerstack_conformance/tests/conformance/composition_limits.rs) |
| Native instancing, runtime prototypes, instance proxies | Core §10 | **Supported** | [`layerstack`](layerstack/) | [`instanceability.rs`](layerstack_conformance/tests/conformance/instanceability.rs), [`instance_proxies.rs`](layerstack_conformance/tests/conformance/instance_proxies.rs), [`runtime_prototypes.rs`](layerstack_conformance/tests/conformance/runtime_prototypes.rs), [`prototype_order.rs`](layerstack_conformance/tests/conformance/prototype_order.rs) |
| Expression variables (`expressionVariables` in asset paths & variant selections) | Core §10, §13 | **Supported** | [`layerstack`](layerstack/) | [`expression_variables.rs`](layerstack_conformance/tests/conformance/expression_variables.rs), [`asset_expressions.rs`](layerstack_conformance/tests/conformance/asset_expressions.rs) |
| **Value Resolution & Temporal Evaluation** | | | | |
| Default values, time samples, held & linear interpolation, bracketing, value blocks, animation blocks | Core §12 | **Supported** | [`layerstack`](layerstack/) | [`time_values.rs`](layerstack_conformance/tests/conformance/time_values.rs), [`time_varying.rs`](layerstack_conformance/tests/conformance/time_varying.rs), [`sample_brackets.rs`](layerstack_conformance/tests/conformance/sample_brackets.rs), [`temporal_sparse.rs`](layerstack_conformance/tests/conformance/temporal_sparse.rs) |
| Splines (`TsSpline`: held, linear, Bezier, Hermite, tangent algorithms, loops, `GfTimeCode`/`GfDuration`) | Core §12, OpenUSD 26.11 | **Supported** | [`layerstack`](layerstack/), [`layerstack_io`](layerstack_io/) | [`authored_animation.rs`](layerstack_conformance/tests/conformance/authored_animation.rs), [`usdc_versions.rs`](layerstack_conformance/tests/conformance/usdc_versions.rs) |
| Value clips (template & explicit clip sets, offsets, schedules, sparse & authoring) | Core §12 | **Supported** | [`layerstack`](layerstack/), [`layerstack_io`](layerstack_io/) | [`value_clips.rs`](layerstack_conformance/tests/conformance/value_clips.rs), [`clip_offsets.rs`](layerstack_conformance/tests/conformance/clip_offsets.rs), [`clip_schedules.rs`](layerstack_conformance/tests/conformance/clip_schedules.rs), [`clip_sparse.rs`](layerstack_conformance/tests/conformance/clip_sparse.rs), [`clip_authoring.rs`](layerstack_conformance/tests/conformance/clip_authoring.rs) |
| Provenance & value explanations (`explain()` invariant: matches `resolve()` on every query) | Core §12 (diagnostic) | **Supported** | [`layerstack`](layerstack/) | [`explain_consistency.rs`](layerstack_conformance/tests/conformance/explain_consistency.rs), [`target_explanations.rs`](layerstack_conformance/tests/conformance/target_explanations.rs) |
| **Stage Controls & Asset Resolution** | | | | |
| Session layers, layer muting, population masks, payload load rules, flattening | Core §13–§14 | **Supported** | [`layerstack`](layerstack/) | [`session_layers.rs`](layerstack_conformance/tests/conformance/session_layers.rs), [`layer_muting.rs`](layerstack_conformance/tests/conformance/layer_muting.rs), [`load_rules.rs`](layerstack_conformance/tests/conformance/load_rules.rs), [`payload_loading.rs`](layerstack_conformance/tests/conformance/payload_loading.rs), [`flatten.rs`](layerstack_conformance/tests/conformance/flatten.rs), [`layer_stack_flatten.rs`](layerstack_conformance/tests/conformance/layer_stack_flatten.rs) |
| Asset resolution, search paths, UDIM tile discovery, package-relative identifiers | Core §13 | **Supported** | [`layerstack`](layerstack/), [`layerstack_io`](layerstack_io/) | [`asset_capture.rs`](layerstack_conformance/tests/conformance/asset_capture.rs), [`missing_assets.rs`](layerstack_conformance/tests/conformance/missing_assets.rs), [`udim_tiles.rs`](layerstack_conformance/tests/conformance/udim_tiles.rs), [`package_external.rs`](layerstack_conformance/tests/conformance/package_external.rs) |
| **File Formats** | | | | |
| USDA text reader & writer (BOMs, CST recovery, streaming, field ordering, round-trip) | Core §16.2 | **Supported** | [`layerstack_io`](layerstack_io/) | [`usda_corpus.rs`](layerstack_conformance/tests/conformance/usda_corpus.rs), [`usda_parity.rs`](layerstack_conformance/tests/conformance/usda_parity.rs), [`usda_openusd_text.rs`](layerstack_conformance/tests/conformance/usda_openusd_text.rs), [`usda_field_order.rs`](layerstack_conformance/tests/conformance/usda_field_order.rs), [`usda_streaming.rs`](layerstack_conformance/tests/conformance/usda_streaming.rs) |
| USDC binary Crate reader (**0.4 – 0.16**) & writer (default 0.8, auto-bumping to 0.16 as needed) | Core §16.3, OpenUSD 26.11 | **Supported** (0.4–0.16; pre-0.4 rejected) | [`layerstack_io`](layerstack_io/) | [`usdc_versions.rs`](layerstack_conformance/tests/conformance/usdc_versions.rs), [`usdc_corpus.rs`](layerstack_conformance/tests/conformance/usdc_corpus.rs), [`usdc_encodings.rs`](layerstack_conformance/tests/conformance/usdc_encodings.rs), [`lazy_usdc.rs`](layerstack_conformance/tests/conformance/lazy_usdc.rs), [`threaded_usdc_read.rs`](layerstack_conformance/tests/conformance/threaded_usdc_read.rs), [`usdc_robustness.rs`](layerstack_conformance/tests/usdc_robustness.rs) |
| USDZ package reader & writer (64-byte alignment, nested packages, dependency packaging, ARKit profile) | Core §16.4 | **Supported** | [`layerstack_io`](layerstack_io/), [`layerstack_mesh_export`](layerstack_mesh_export/) | [`usdz_package.rs`](layerstack_conformance/tests/conformance/usdz_package.rs), [`usdz_packages.rs`](layerstack_conformance/tests/conformance/usdz_packages.rs), [`export_interop.rs`](layerstack_conformance/tests/conformance/export_interop.rs) |
| MaterialX (`.mtlx`) reader & `UsdShade` layer translation (`usdMtlx`: `MaterialXConfigAPI`, internal shader/`NodeGraph` references, `fileprefix`, `colorSpace`, `<xi:include>`) | MaterialX 1.39, OpenUSD 26.11 `usdMtlx` | **Supported** (read-only) | [`layerstack_mtlx`](layerstack_mtlx/) | [`layerstack_mtlx/tests/integration.rs`](layerstack_mtlx/tests/integration.rs), [`layerstack_examples/examples/materialx.rs`](layerstack_examples/examples/materialx.rs) |

---

## OpenUSD 26.11 Ecosystem & Runtime Capabilities

| Capability | Status | Implementation | Conformance Evidence |
| --- | --- | --- | --- |
| **Built-in OpenUSD 26.11 Schema Domains (17)** | | | |
| `Usd`, `UsdGeom`, `UsdShade`, `UsdLux`, `UsdSkel`, `UsdPhysics`, `UsdVol`, `UsdRender`, `UsdLod`, `UsdUI`, `UsdRi`, `UsdHydra`, `UsdMedia`, `UsdProc`, `UsdSemantics`, `UsdProfiles`, `UsdMtlx` (static tables + typed views, zero runtime parsing) | **Supported** | [`layerstack_schemas`](layerstack_schemas/) | [`openusd_schemas.rs`](layerstack_conformance/tests/conformance/openusd_schemas.rs), [`schemas.rs`](layerstack_conformance/tests/conformance/schemas.rs), [`schema_views.rs`](layerstack_conformance/tests/conformance/schema_views.rs), CI `layerstack_schemagen --check` against `usd-core==26.11` |
| Custom schema compiler (`schema.usda` → `generatedSchema.usda`, `plugInfo.json`, Rust views) | **Supported** | [`layerstack_schemagen`](layerstack_schemagen/) | [`schema_compiler.rs`](layerstack_conformance/tests/conformance/schema_compiler.rs), [`codeless_api.rs`](layerstack_conformance/tests/conformance/codeless_api.rs), [`layerstack_custom_schemas`](layerstack_custom_schemas/) |
| **Domain Evaluators & Queries** | | | |
| Xform stacks, motion blur sampling, affine transforms, frustum & camera queries | **Supported** | [`layerstack_schemas`](layerstack_schemas/) | [`xform.rs`](layerstack_conformance/tests/conformance/xform.rs), [`xform_ops.rs`](layerstack_conformance/tests/conformance/xform_ops.rs), [`transform_queries.rs`](layerstack_conformance/tests/conformance/transform_queries.rs), [`camera.rs`](layerstack_conformance/tests/conformance/camera.rs), [`motion.rs`](layerstack_conformance/tests/conformance/motion.rs) |
| Bounds & extents (meshes, curves, points, implicit shapes, point instancers, extentsHint) | **Supported** | [`layerstack_schemas`](layerstack_schemas/) | [`bounds.rs`](layerstack_conformance/tests/conformance/bounds.rs), [`intrinsic_bounds.rs`](layerstack_conformance/tests/conformance/intrinsic_bounds.rs), [`geometry_extent_coverage.rs`](layerstack_conformance/tests/conformance/geometry_extent_coverage.rs), [`point_curve_bounds.rs`](layerstack_conformance/tests/conformance/point_curve_bounds.rs) |
| `UsdShade` material bindings, collections, subsets, shading graphs, shader NodeDefs, MaterialX standard library descriptors | **Supported** (graph inspection & binding resolution; shader execution is host-owned) | [`layerstack_schemas`](layerstack_schemas/) | [`binding.rs`](layerstack_conformance/tests/conformance/binding.rs), [`shading.rs`](layerstack_conformance/tests/conformance/shading.rs), [`shade_connections.rs`](layerstack_conformance/tests/conformance/shade_connections.rs), [`materialx.rs`](layerstack_conformance/tests/conformance/materialx.rs), [`membership_index.rs`](layerstack_conformance/tests/conformance/membership_index.rs) |
| `UsdSkel` skinning (LBS + dual-quaternion), blend shapes, pose & animation sampling, bounds | **Supported** | [`layerstack_schemas`](layerstack_schemas/) | [`skel_skinning.rs`](layerstack_conformance/tests/conformance/skel_skinning.rs), [`skel_dual_quaternion.rs`](layerstack_conformance/tests/conformance/skel_dual_quaternion.rs), [`skel_blend_shapes.rs`](layerstack_conformance/tests/conformance/skel_blend_shapes.rs), [`skel_bake.rs`](layerstack_conformance/tests/conformance/skel_bake.rs) |
| `UsdLux` lights, `UsdPhysics` bodies/joints/mass/collision groups, `UsdVol` fields, `UsdGeomPointInstancer`, `UsdRender` specs | **Supported** | [`layerstack_schemas`](layerstack_schemas/) | [`lights.rs`](layerstack_conformance/tests/conformance/lights.rs), [`physics_parse.rs`](layerstack_conformance/tests/conformance/physics_parse.rs), [`mass.rs`](layerstack_conformance/tests/conformance/mass.rs), [`volume.rs`](layerstack_conformance/tests/conformance/volume.rs), [`point_instancer.rs`](layerstack_conformance/tests/conformance/point_instancer.rs), [`render_spec.rs`](layerstack_conformance/tests/conformance/render_spec.rs) |
| **Authoring, Incremental Updates & Extensibility** | | | |
| Mapped edit targets, transactional authoring with undo/redo, incremental recomposition, stage notices | **Supported** | [`layerstack`](layerstack/), [`layerstack_io`](layerstack_io/) | [`authoring.rs`](layerstack_conformance/tests/conformance/authoring.rs), [`edit_targets.rs`](layerstack_conformance/tests/conformance/edit_targets.rs), [`stage_notices.rs`](layerstack_conformance/tests/conformance/stage_notices.rs), [`prim_resync.rs`](layerstack_conformance/tests/conformance/prim_resync.rs), [`incremental_edge_cases.rs`](layerstack_conformance/tests/conformance/incremental_edge_cases.rs) |
| Atomic namespace edits (rename, reparent, delete, target repair across layer stacks) | **Supported** | [`layerstack`](layerstack/) | [`namespace_edits.rs`](layerstack_conformance/tests/conformance/namespace_edits.rs), [`namespace_coordinated.rs`](layerstack_conformance/tests/conformance/namespace_coordinated.rs), [`namespace_deletes.rs`](layerstack_conformance/tests/conformance/namespace_deletes.rs), [`namespace_variants.rs`](layerstack_conformance/tests/conformance/namespace_variants.rs) |
| Dynamic file formats (`FileFormat` trait, dynamic payloads & dependency tracking) | **Supported** | [`layerstack_io`](layerstack_io/) | CI `test dynamic payloads against OpenUSD's fixtures` (`layerstack_io::format`) |
| Render-ready geometry extraction (triangulation, face-varying primvars, normals, subsets, implicit shapes) | **Supported** | [`layerstack_stagehand`](layerstack_stagehand/) | [`layerstack_stagehand`](layerstack_stagehand/) unit tests + WASM/TS suite |
| Mesh, Preview Surface & PointInstancer USD/USDZ export (generic + ARKit profile) | **Supported** | [`layerstack_mesh_export`](layerstack_mesh_export/) | [`mesh_export.rs`](layerstack_conformance/tests/conformance/mesh_export.rs), [`export_interop.rs`](layerstack_conformance/tests/conformance/export_interop.rs), [`instanced_references.rs`](layerstack_conformance/tests/conformance/instanced_references.rs) |
| WebAssembly & TypeScript bindings (browser + Node) | **Supported** | [`layerstack_wasm`](layerstack_wasm/), [`@forest-rs/layerstack`](packages/layerstack/) | CI `typescript` job (`vitest` + `tsc`) |
| Hydra render delegates, Storm/Embree/OSL/MaterialX shader execution, C++ `ArResolver` plugin loading | **Out of scope** | Host application responsibility | Layerstack is a pure-Rust scene/composition/IO stack; applications own rendering and runtime plugin execution |

---

## Intentional & Pinned Divergences from OpenUSD 26.11

Where AOUSD Core v1.0.1 and OpenUSD 26.11 disagree, or where OpenUSD's byte-string representation would silently corrupt UTF-8 data, Layerstack pins the exact divergence in conformance tests so any future upstream change is detected immediately.

### 1. AOUSD Core vs. OpenUSD 26.11 Temporal & Sparse Array Resolution

Pinned in [`temporal_sparse.rs`](layerstack_conformance/tests/conformance/temporal_sparse.rs) and documented in [`docs/generic-sparse-composition.md`](docs/generic-sparse-composition.md):

| Named Divergence | Layerstack Behavior (AOUSD Core) | OpenUSD 26.11 Behavior |
| --- | --- | --- |
| `nan-before-first-sample` | Holds the first composed sample before its time (Core §12.5.1) | Returns `NaN` in affected sparse/interpolated cases |
| `override-early-stop` | Continues composing weaker series after the query moves to the upper sample | Stops early on override |
| `transparent-sampled-block` | A held sampled block terminates the fold (Core §12.3.6) | Falls through sampled block |
| `sampled-block-drops-fallback` | Held sampled block resolves schema fallback; edits compose over fallback (Core §12.3.6, §16.2.16.3) | Drops schema fallback |
| `default-time-block-hides-fallback` | Default block resolves schema fallback at `Time::Default` (Core §12.3.6, §16.2.16.2) | Hides fallback at default time |
| `default-time-edits-over-block` | Sparse edits over a default block compose over the empty array at default time (Core §12.3.6) | Diverges at default time |
| `default-time-edits-over-other-type` | A value of another type terminates the fold at default time; edits compose over empty array | Diverges at default time |

Related ignored oracle check in [`usdc_versions.rs`](layerstack_conformance/tests/conformance/usdc_versions.rs): `EditOverBlockedDefault` records the same OpenUSD 26.11 behavior where a sparse default over a blocked default resolves to no value in OpenUSD while Layerstack composes over the empty array.

### 2. String & Byte-Safety Fidelity in USDA

Pinned in [`usda_parity.rs`](layerstack_conformance/tests/conformance/usda_parity.rs):

| Named Case | Layerstack Behavior | OpenUSD 26.11 Behavior |
| --- | --- | --- |
| `read_string_byte_escapes` | Rejects escapes producing non-UTF-8 byte sequences (e.g., `\xff`) rather than mutating them | Keeps arbitrary bytes in `std::string` and re-escapes them |
| `write_string_nul` | Refuses strings containing embedded NUL (`WriteError::NulInString`) rather than silently truncating | Reads `"a\x00b"` whole, then silently truncates to `"a"` on write |

### 3. Explicit Format & Scope Limits

- **USDC versions `< 0.4.0`**: Rejected with `UsdcError::UnsupportedVersion`. All versions from `0.4.0` through `0.16.x` (compressed sections, 64-bit array sizes, payload offsets, timecodes, path expressions, layer relocates, splines formats 1–4, `VtArrayEdit`, `GfDuration`) are supported.
- **Shader execution & Hydra delegates**: Layerstack resolves shading networks, material bindings, and render-ready geometry buffers (`layerstack_stagehand`), leaving GPU rendering and shader execution to the host engine.

---

## Reproducing the Evidence

Run the workspace verification suite from the repository root:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

Run the optional live OpenUSD 26.11 differential checks (requires Python with `usd-core==26.11`):

```sh
LAYERSTACK_USD_PYTHON=/path/to/python cargo test -p layerstack_conformance --all-features
```

Verify `no_std` and WebAssembly compilation for the core crates:

```sh
cargo check -p opinionated -p layerstack -p layerstack_schemas -p layerstack_io \
  --no-default-features --target x86_64-unknown-none
cargo check -p layerstack -p layerstack_io --target wasm32-unknown-unknown
```

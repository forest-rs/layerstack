# Layerstack native bindings

`layerstack_ffi` exposes a versioned C ABI over the Rust stage, authoring,
and Stagehand APIs. The ABI owns the foreign handles and error records.
`StageDocument` owns the layer store, composition, and authoring semantics.

| Caller | Entry point |
| --- | --- |
| C or C++ | [layerstack.h](include/layerstack.h) |
| .NET 8 or newer | [Layerstack.csproj](../bindings/csharp/Layerstack/Layerstack.csproj) |
| Python 3.10 or newer | [layerstack.py](../bindings/python/layerstack.py) |

Run the [market examples](../bindings/examples/) with
`python3 bindings/run.py examples`. C# builds an asset from scratch, Python
places it twice and overrides one use, and C draws a comparison from the exported files.

Build the native library with `cargo build --locked -p layerstack_ffi`.
It produces `liblayerstack_ffi.so` on Linux, `liblayerstack_ffi.dylib` on
macOS, and `layerstack_ffi.dll` on Windows. Set
`LAYERSTACK_NATIVE_LIBRARY` to its absolute path for C# and Python.
C callers include the header and link to the library.

ABI 1.0 includes every function in the header. `ls_abi_version()` returns
`0x00010000` with the major version in the high 16 bits. C# and Python
check the major version before using the library. When updating a
development build, rebuild the library and adapters together.

- **Animation and rigs.** Set playback timing, inspect splines, and read
  deformed geometry, joint transforms, influences and shape weights.
  [AnimateFin](../bindings/examples/AnimateFin/Program.cs) builds a rig in C#.
  [Bake fin](../bindings/examples/bake_fin.py) saves each pose as a mesh sample.
- **Open and inspect.** Open USDA, USDC, or USDZ from a file or supplied
  bytes. Enumerate prims in default USD traversal order. Read scalar
  booleans, integers, float32 and float64 values, time codes, durations,
  strings, tokens, and asset paths. Attribute snapshots carry their USD
  type names.
- **Supply dependencies.** For a stage opened from bytes, fetch the
  listed identifiers, supply bytes or confirm absence, and load the
  batch. Inspect the returned report for failed assets and completed work,
  then repeat until the request list is empty. A USDZ is supplied as
  one source. The host can fetch asynchronously between native calls.
- **Author and export.** Apply scalar or numeric defaults and time
  samples through a store-bound local layer handle. Export that layer as
  USDA or USDC bytes for the host to persist.
- **Read packed meshes.** A snapshot holds positions, normals, optional
  `st` and display colors, extra UV sets, triangle indices, source points,
  source faces and material subset ranges. The [picking example](../bindings/examples/pick_triangle.py)
  maps triangle selections to USD. C views remain valid until their owner
  is freed, including after edits and stage disposal. C# and Python copy the
  packed buffers into their own arrays.

The [C header](include/layerstack.h) documents pointer and handle
ownership. Dispose C# stages, layers, numeric values and receipts with `using` or manage their
lifetimes with Python's `with`.

## Creating a stage

Use `Stage.Create("roof.usdc")`, `Stage.create("roof.usdc")` or
`ls_stage_create` to start from an empty root layer. Its identifier anchors
relative assets. Creation never reads or overwrites the file. Choose the
encoding explicitly when exporting the layer and write the returned bytes
in the host application.

## Load reports

`Stage.LoadSupplied()` in C# and `stage.load_supplied()` in Python return a
`LoadReport` for that call. C uses `ls_stage_load_supplied`, then
`ls_load_report_view` and the indexed accessors, and releases the snapshot
with `ls_load_report_free`. Its strings and records remain valid across
later loads and stage disposal; C# and Python copy them into owned records.

The report matches the information exposed by Wasm:

| Field | Meaning |
| --- | --- |
| `Loaded` / `loaded` | Newly materialized layer IDs, local to the originating stage |
| `Failures` / `failures` | Authored asset path, optional authoring layer ID, stable I/O code, message, and optional attempted storage identifier |
| `Reads` / `reads` | Layer IDs and optional identifiers, decoded bytes, prim counts, and optional timings, including rejected reads |
| `Compositions` / `compositions` | Layers added by each composition and optional timings |
| `Diagnostics` / `diagnostics` | Source/member identity, severity, and formatted import diagnostics with span/path detail |

A malformed dependency appears as `io.rejected`; confirmed absence appears
as `io.not_found`. Accepted dependencies still compose. Unanswered assets
remain pending and do not appear as failures. The import policy still
rejects malformed layers; collecting their failures does not enable recovery.
`LS_OK` means the report was produced, so inspect `has_errors` (C),
`HasErrors` (C#), or `has_errors` (Python) before treating a batch as successful.
A later call reports only its own work, not failures from previous calls.

Caller errors and operation-level failures still use the status/error channel
(or throw in C# and Python); no report is returned on that path. This is not
an atomic-load or unconditional partial-result guarantee. Native stages do
not currently configure a timing clock: work counts remain available, while
times are absent, not measured zeros. Available times use milliseconds on
the host's clock, as in Wasm.

```python
report = stage.load_supplied()
for failure in report.failures:
    print(failure.asset_path, failure.identifier, failure.code, failure.message)
# Successfully loaded layers are already composed, even when report.has_errors.
```

Use `OpenReport()` / `open_report()` for the original import, including
dependencies missing when opening a file. `AssetStatus()` / `asset_status()`
gives the current pending and unresolved dependencies with their anchor
layer, authored path, attempted identifier, affected prims and any failure
code. A drained pending queue can still leave unresolved dependencies.

For a missing or rejected dependency, supply corrected bytes to the requested
identifier and call `Reload()` / `reload()`. Reload revisits unresolved arcs
and refuses to overwrite dirty layers. The opening report remains unchanged.
Native byte stages and Wasm share `layerstack_io::HostStorage`. Relative
identifiers resolve beside their author, so `left/model.usda` and
`right/model.usda` can each reference a different `part.usda`.

## Schema discovery

The registry and composed prim definitions are available at runtime.
`Schemas` lists registered typed and applied schemas, and
`SchemaDefinition` reads a definition, including multiple-apply
templates. `InspectSchema` reads a concrete prim's effective type,
typed ancestry, applied API instances, and property declarations.
The authored type is also available when `fallbackPrimTypes` maps it
to a different schema. Relationship targets are read in composed
list order.

A property may have an authored declaration and read its value from
a schema fallback. The flags report the authored declaration and the
availability of a fallback. `GetValueSource` reports what supplied the
value at the query time. Inspection snapshots have their own lifetimes.

Typed language wrappers can be generated from the compiled schema
model in [layerstack_schemagen](../layerstack_schemagen/). That model
retains naming information such as `apiName` for generation. The
generated classes can use the same runtime calls for type checks,
reads, and edits. A host loader for custom schema libraries can use
Layerstack's existing generated-schema reader when constructing the
stage's store-bound registry.

## Navigating a stage

Start at `stage.GetDefaultPrim()` or `stage.default_prim()` for the root
layer's designated entry point. A stage without one returns null or None.
The pseudo-root always addresses the namespace root. Default traversal
accepts a schema filter, including inherited and fallback types.

```csharp
using var stage = Stage.Open("navigation.usda");
foreach (var prim in stage.Traverse("Gprim"))
    foreach (var attr in prim.GetAttributes(authoredOnly: true))
        foreach (var time in attr.GetTimeSamples())
            Console.WriteLine($"{attr.Path} at {time}");
```

```python
with Stage.open("navigation.usda") as stage:
    group = stage.default_prim()
    if group and (focus := group.relationship("focus")):
        print(focus.targets(forwarded=True))
```

Property lookup returns null or None for an absent or wrong-kind property.
Attribute and relationship handles retain the stage and path. Read them
again after an edit to see the current value, connections or targets.
A list of sample times is a copy in stage time. See the [navigation
comparison](../bindings/) for equivalent OpenUSD and TypeScript queries.
These additions require a matching native build. Existing calls are unchanged.

## Inspecting a composed scene

Use a live prim to read one piece of data at a time, or inspect many prims
at one revision. Lookups of missing prims raise a Layerstack error.

```csharp
using var stage = Stage.Open("market.usda");
var roof = stage.GetPrim("/Market/East/Roof");
var triangles = roof.AsMesh()?.Read();
var material = roof.BoundMaterial("preview");
var rows = stage.Inspect();
```

```python
with Stage.open("market.usda") as stage:
    roof = stage.prim("/Market/East/Roof")
    bounds = roof.world_bounds(time=1)
    binding = roof.material_binding("preview")
    rows = stage.inspect([roof.path], time=1, purpose="preview")
```

`Traverse()` and `traverse()` capture default traversal order. Their prim
handles read through the stage on each call, so later edits are visible.
Closing the stage invalidates live reads. Mesh checks honor schema fallback.
A winning binding retains its target and relationship even if the target
is missing or has the wrong type. Only a resolved target yields a material prim.

`Inspect()` and `inspect()` copy their results. Supplying paths preserves
order and duplicates, including an empty selection. Omitting paths visits
the default traversal. Matrices use row vectors with translation at indices
12 through 14. Bounds are aligned world ranges in stage units, empty for
prims with no contributing geometry. Purpose selects the material binding.
The examples in [the market walkthrough](../bindings/examples/) show how
to inventory an entire scene.

By default, an unavailable bound fails the whole batch. For a partial report,
use `stage.Inspect(reportBoundsErrors: true)` or
`stage.inspect(report_bounds_errors=True)`. Each affected row keeps its
transform and material, with a null bound and a `BoundsError` or
`bounds_error` carrying a code and message. A valid empty range has neither
a bound nor an error. An unavailable child can also prevent its parent's
aggregate bound from being computed. Missing prim paths still fail the batch.

In C, combine `LS_INSPECT_REPORT_BOUNDS_ERRORS` with `LS_INSPECT_BOUNDS`,
then call `ls_inspection_bounds_error(snapshot, index)` for a null bound.
The returned strings borrow the snapshot. An empty code means no failure.

Combine the `LS_INSPECT_*` flags to select the work performed under
one stage lock. Release the owned `ls_inspection_t` with `ls_inspection_free`
after using its borrowed views. Geometry caches are allocated on first
use and updated from stage changes. Material binding results are cached
within each batch.

## Authoring a scene

Start a session with `stage.Edit()` in C# or `stage.edit()` in Python.
It writes to the root by default. Pass a local layer to edit that layer
instead. Keep the stage and any explicit layer open through commit.

```csharp
using var stage = Stage.Create("market.usda");
using var edit = stage.Edit();
edit.SetUpAxis("Y");
edit.SetMetersPerUnit(1);
edit.DefineXform("/Market").MakeDefault();
var roof = edit.DefineMesh("/Market/East/Roof");
roof.AddReference("./canopy.usdc", "/Canopy");
roof.Translate(2.25, 0, 0);
using var receipt = edit.Commit();
```

A prim handle is a path in this session. Use `edit.Prim(path)` for a prim
that already exists. Each append retains its inputs immediately, so a
numeric value can be disposed after `roof.Set("points", points)`. Commit
checks the ordered operations, writes them together and returns one undo
receipt. It closes the session even on rejection. Disposing a session
without committing discards it. Leaving a Python `with` block never commits.

External references use the asset's default prim if you omit the target.
The edit adds the arc at the back of the prepend list. Host-backed stages
expose new requests after commit. Supply the asset before reading its
properties, as in the [Python example](../bindings/examples/raise_roof.py).
Translation sets the unsuffixed `xformOp:translate` at default or stage
time, preserving existing op order and precision. A new op uses double
precision. Default prim, up axis and metres per unit require a root-layer
session.

Add an external payload with `roof.AddPayload("./detail.usdc")` or
`roof.add_payload("./detail.usdc")`. Select a variant with
`roof.SetVariantSelection("finish", "oak")` or
`roof.set_variant_selection("finish", "oak")`. Pass `null` or `None` to
clear the local selection and let a weaker opinion show through. The C
equivalent uses an empty variant name.

Use `edit.Add(operation)` or `edit.add(operation)` to mix the operations
below into the same session.

## Relationship targets and attribute connections

Use `ls_edit_set_targets` or `ls_edit_set_connections` for an explicit list.
Use `ls_edit_add_target`, `ls_edit_remove_target`, `ls_edit_add_connection`
or `ls_edit_remove_connection` to edit paths individually. A zero count
in a set call authors an empty list. To reveal weaker opinions, use
`ls_edit_clear_targets` or `ls_edit_clear_connections` instead.

All paths are in stage coordinates. A target edit can create a custom
relationship. A connection edit requires an attribute declared in the
stage, its schemas or an earlier operation in the batch. Clearing a missing
list is a no-op. The existing set-targets call is unchanged. See the
[managed examples](../bindings/#editing-relationship-targets-and-attribute-connections).

## Clearing and blocking values

`ls_edit_clear_value` takes a full attribute path and a time selector.
A default selector removes only the default. A time code removes only
that stage-time sample. `ls_edit_clear_attribute`, `ls_edit_block_value`
and `ls_edit_block_animation` replace all value opinions on the target
attribute while preserving its declaration, metadata and connections.
See [clearing and blocking](../bindings/#clearing-and-blocking-attribute-values)
for examples and the effect on weaker layers. Existing calls are unchanged.

## Prim and property metadata

Use `ls_stage_metadata` with an empty key path for the complete field or a
colon-separated path such as `production:take` for a nested dictionary entry.
A missing value returns `LS_OK` with a null output. A non-null result is an
owned snapshot. Use `ls_value_type` to distinguish `dictionary` from a scalar.
Each `ls_value_entry` borrows the key and child until the parent snapshot is
freed. Release only the owner with `ls_value_free`.

Construct typed leaves with `ls_value_scalar` and combine them with
`ls_value_dictionary`. Each constructor copies its inputs. Pass an owned
or borrowed value to `ls_edit_metadata` to copy it into the batch. Pass
null to clear the local opinion. See the [managed examples](../bindings/#editing-typed-metadata)
for composition behavior and supported values.

Existing scalar calls keep their signatures. Rebuild the native library
alongside the wrappers to make the new metadata entry points available.

## Schema authoring

An ordered edit batch can define a prim, apply a registered API schema,
and write attributes supplied by either schema. The API schema name and
multiple-apply instance are separate fields. Each operation sees the
definitions and API applications earlier in the batch. A rejected
operation leaves the authored layers unchanged. The caller selects the
local destination layer for the whole batch.

```csharp
using var receipt = stage.ApplyEdits(layer,
    new DefinePrimEdit("/World/Plate", "Mesh"),
    new ApplySchemaEdit("/World/Plate", "CollectionAPI", "draw"),
    new CreateAttributeEdit("/World/Plate.score", "int"),
    new ValueEdit("/World/Plate.score", new Scalar.Signed(7)),
    new SetTargetsEdit("/World/Plate.link", "/World"),
    new ValueEdit("/World/Plate.collection:draw:includeRoot", new Scalar.Boolean(true)));
```

Python accepts the same operations with `stage.apply_edits`. In C, create a
batch with `ls_edit_batch_create`, append with the typed `ls_edit_*` functions
and commit with `ls_stage_apply`. Each append copies or retains its inputs.
A failed append leaves the earlier operations in the batch. Free the batch
when done. A rejected operation reports its zero-based index when available.

`LocalLayers()` / `local_layers()` lists identifiers in strength order.
Use the selected layer's ID to match the receipt's target and written layers.
A receipt also owns change records and the load report for dependencies
read after committing. Its C views, including that report, borrow from the
receipt. Release the receipt with `ls_receipt_free`.

Undo applies the inverse once on the originating stage. Conflicting edits
reject the inverse without spending it. Undoing the result redoes the
original edit. The C calls are `ls_stage_undo` and `ls_receipt_view`.

```python
with stage.apply_edits(layer, DefinePrimEdit("/New", "Mesh")) as receipt:
    print(receipt.written_layers, receipt.changes, receipt.load.failures)
    with stage.undo(receipt) as inverse, stage.undo(inverse) as redo:
        print(redo.changes)
```

## Numeric values

Numeric values carry their declared USD type, scalar storage, and shape.
For example, `point3f[]` and `float3[]` both store three `float` components
per element, and they retain distinct type names. An empty array keeps
its declared type. Half precision is available as raw binary16 bits.
Matrices use row-major order and quaternion components are stored in
imaginary-first order (x, y, z, real).

C callers can borrow a buffer from a numeric snapshot until they free
the snapshot. Managed callers can copy components into a language-owned
array. All callers can author a snapshot directly, including one read
from another stage. A batch accepts defaults and finite stage time codes
together. Each numeric value must match the destination's declared USD
type. When replacing components, `WithComponents` / `with_components` keeps
the original USD type and component storage. This creates a separate snapshot.
An array can change length while retaining its element type.

## C#

Add a project reference to [Layerstack.csproj](../bindings/csharp/Layerstack/Layerstack.csproj).

```csharp
using Layerstack;

using var stage = Stage.Open("stage.usda");
using var layer = stage.RootLayer();
using var defaults = stage.ApplyDefaults(layer, new DefaultEdit("/World.weight", new Scalar.Real(3.0)));
File.WriteAllBytes("edited.usdc", stage.ExportLayer(layer, LayerFormat.Usdc));
var mesh = stage.ReadMesh("/World/Plate");
var definition = stage.InspectSchema("/World/Plate");
Console.WriteLine(definition.IsA("Mesh"));
Console.WriteLine(stage.GetValueSource("/World/Plate.visibility").Kind);

using var points = stage.ReadNumeric("/World/Plate.points");
var xyz = points.Copy<float>();
xyz[2] += 1;
using var lifted = points.WithComponents(xyz);
using var samples = stage.ApplyValues(layer, new ValueEdit("/World/Plate.points", lifted, time: 12));
```

## Python

Put [bindings/python](../bindings/python/) on `PYTHONPATH`.

```python
from pathlib import Path
from layerstack import DefaultEdit, Scalar, ScalarKind, Stage, ValueEdit

with Stage.open("stage.usda") as stage, stage.root_layer() as layer:
    with stage.apply_defaults(layer, DefaultEdit("/World.weight", Scalar(ScalarKind.REAL, 3.0))) as edit:
        print(edit.changes)
    Path("edited.usda").write_bytes(stage.export_layer(layer))
    mesh = stage.read_mesh("/World/Plate")
    assert stage.inspect_schema("/World/Plate").is_a("Mesh")
    with stage.read_numeric("/World/Plate.points") as points:
        xyz = points.copy()
        xyz[2] += 1
        with points.with_components(xyz) as lifted:
            with stage.apply_values(layer, ValueEdit("/World/Plate.points", lifted, time=12)) as edit:
                print(edit.load.failures)
```

## Verification

Run `python3 bindings/run.py test` from the workspace root. It
builds the native library, verifies the market outputs, and tests traversal, editing, serialization,
mesh buffers, and host-supplied assets through the bindings. The C test
also checks atomic failure and snapshot lifetime. Mixed load batches exercise
successful composition, malformed and missing dependencies, pending assets,
per-call work counts, and reports retained after later loads and stage disposal. Windows runs the C#
and Python tests against the DLL. Linux and macOS also build the C
harness with `CC` or `cc`.

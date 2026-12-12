# Layerstack native bindings

`layerstack_ffi` exposes a versioned C ABI over the Rust stage, authoring,
and Stagehand APIs. The ABI owns the foreign handles and error records.
`StageDocument` owns the layer store, composition, and authoring semantics.

| Caller | Entry point |
| --- | --- |
| C or C++ | [layerstack.h](include/layerstack.h) |
| .NET 8 or newer | [Layerstack.csproj](../bindings/csharp/Layerstack/Layerstack.csproj) |
| Python 3.10 or newer | [layerstack.py](../bindings/python/layerstack.py) |

Build the native library with `cargo build --locked -p layerstack_ffi`.
It produces `liblayerstack_ffi.so` on Linux, `liblayerstack_ffi.dylib` on
macOS, and `layerstack_ffi.dll` on Windows. Set
`LAYERSTACK_NATIVE_LIBRARY` to its absolute path for C# and Python.
C callers include the header and link to the library.

- **Open and inspect.** Open USDA, USDC, or USDZ from a file or supplied
  bytes. Enumerate prims in default USD traversal order. Read scalar
  booleans, integers, float32 and float64 values, time codes, durations,
  strings, tokens, and asset paths. Attribute snapshots carry their USD
  type names.
- **Supply dependencies.** For a stage opened from bytes, fetch the
  listed identifiers, supply bytes or confirm absence, and load the
  batch. Repeat until the request list is empty. A USDZ is supplied as
  one source. The host can fetch asynchronously between native calls.
- **Author and export.** Apply scalar or numeric defaults and time
  samples through a store-bound local layer handle. Export that layer as
  USDA or USDC bytes for the host to persist.
- **Read packed meshes.** A snapshot holds positions, normals, optional
  `st`, triangle indices, and source face numbers. The C views remain
  valid until their owner is freed, including after edits and stage
  disposal. C# and Python copy the packed buffers into their own arrays.

The [C header](include/layerstack.h) documents pointer and handle
ownership. Dispose C# stages and layers with `using` or manage their
lifetimes with Python's `with`.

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

## Schema authoring

An ordered edit batch can define a prim, apply a registered API schema,
and write attributes supplied by either schema. The API schema name and
multiple-apply instance are separate fields. Each operation sees the
definitions and API applications earlier in the batch. A rejected
operation leaves the authored layers unchanged. The caller selects the
local destination layer for the whole batch.

```csharp
stage.ApplyEdits(layer,
    new DefinePrimEdit("/World/Plate", "Mesh"),
    new ApplySchemaEdit("/World/Plate", "CollectionAPI", "draw"),
    new ValueEdit("/World/Plate.collection:draw:includeRoot", new Scalar.Boolean(true)));
```

Python uses the same operations with `stage.apply_edits`,
`DefinePrimEdit`, `ApplySchemaEdit`, and `ValueEdit`. C uses
`ls_stage_apply_edits` with an array of `ls_stage_edit_t` records.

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
type.

## C#

Add a project reference to [Layerstack.csproj](../bindings/csharp/Layerstack/Layerstack.csproj).

```csharp
using Layerstack;

using var stage = Stage.Open("stage.usda");
using var layer = stage.RootLayer();
stage.ApplyDefaults(layer, new DefaultEdit("/World.weight", new Scalar.Real(3.0)));
File.WriteAllBytes("edited.usdc", stage.ExportLayer(layer, LayerFormat.Usdc));
var mesh = stage.ReadMesh("/World/Plate");
var definition = stage.InspectSchema("/World/Plate");
Console.WriteLine(definition.IsA("Mesh"));
Console.WriteLine(stage.GetValueSource("/World/Plate.visibility").Kind);

using var points = stage.ReadNumeric("/World/Plate.points");
var xyz = points.Copy<float>();
xyz[2] += 1;
using var lifted = NumericValue.Create("point3f[]", xyz);
stage.ApplyValues(layer, new ValueEdit("/World/Plate.points", lifted, time: 12));
```

## Python

Put [bindings/python](../bindings/python/) on `PYTHONPATH`.

```python
from pathlib import Path
from layerstack import DefaultEdit, NumericKind, NumericValue, Scalar, ScalarKind, Stage, ValueEdit

with Stage.open("stage.usda") as stage, stage.root_layer() as layer:
    stage.apply_defaults(layer, DefaultEdit("/World.weight", Scalar(ScalarKind.REAL, 3.0)))
    Path("edited.usda").write_bytes(stage.export_layer(layer))
    mesh = stage.read_mesh("/World/Plate")
    assert stage.inspect_schema("/World/Plate").is_a("Mesh")
    with stage.read_numeric("/World/Plate.points") as points:
        xyz = points.copy()
        xyz[2] += 1
    with NumericValue.create("point3f[]", NumericKind.F32, xyz) as lifted:
        stage.apply_values(layer, ValueEdit("/World/Plate.points", lifted, time=12))
```

## Verification

Run `python3 bindings/tests/run_smoke.py` from the workspace root. It
builds the native library and exercises traversal, editing, serialization,
mesh buffers, and host-supplied assets through the bindings. The C test
also checks atomic failure and snapshot lifetime. Windows runs the C#
and Python tests against the DLL. Linux and macOS also build the C
harness with `CC` or `cc`.

# Two roofs, one asset

Build a reusable canopy in C#, place it twice in Python and draw the result
in C. All three programs use the same native library. Their only shared
state is the USD files on disk.

![Two striped canopies with the same width. The west peak is 3.5 metres high and the east peak is 4.5 metres high.](roofs.svg)

From the repository root, with Rust 1.89+, Python 3.10+ and the .NET 8 SDK
installed, run

```sh
python3 bindings/run.py examples
```

Linux and macOS also need a C11 compiler (`CC` or `cc`). On Windows the
runner builds the two USD files and skips the C preview. The runner sets
the library and Python paths, so there is no Python package to install.

Open `target/market/roofs.svg` in a browser or `target/market/market.usda`
in a USD viewer. Keep `canopy.usdc` beside the scene. Repeating the command
replaces the example outputs. A custom `CARGO_TARGET_DIR` replaces `target`.

## 1. Build the shared asset in C#

[Canopy/Program.cs](Canopy/Program.cs) starts with an empty host-backed
stage. Each station along a parabola contributes a pair of points.
Connecting neighboring stations makes twelve quad panels. The Mesh schema
defines the properties, so the program can define the prim and write all
of its geometry in one transaction. The canopy also carries an indexed
`displayColor` primvar. Two linear RGB values form the palette. One index
per panel (`uniform` interpolation) selects a stripe color. The same edit
sets Y up, metres as the unit and `/Canopy` as the default prim. The
program exports a USDC layer.

Try changing the even panel count from 12 to 24 and rerun the examples.
The curve becomes smoother and both roofs pick up the additional panels.
The midpoint is a vertex for an even panel count, which makes the computed
peak match the authored extent.

## 2. Change only the east roof in Python

[raise_roof.py](raise_roof.py) builds the layout from an empty stage.
Each stall has its own translation and a child that references the shared
asset. The reference omits the prim path so it follows the asset's default
prim. The first commit makes both references visible to the host.

```python
with stage.edit() as edit:
    edit.set_up_axis("Y")
    edit.set_meters_per_unit(1)
    market = edit.define_xform("/Market")
    market.make_default()
    fabric = edit.define_material("/Market/Fabric")
    surface = edit.define_shader(f"{fabric.path}/Surface", "UsdPreviewSurface")
    surface.set_shader_input("roughness", Scalar(ScalarKind.REAL, 0.75), type_name="float")
    reader = edit.define_shader(f"{fabric.path}/Stripes", "UsdPrimvarReader_float3")
    reader.set_shader_input("varname", Scalar(ScalarKind.STRING, "displayColor"), type_name="string")
    surface.connect_to_source("inputs:diffuseColor", reader.create_output("result", "float3"),
                              type_name="color3f")
    fabric.connect_to_source("outputs:surface", surface.create_output("surface", "token"))
    market.bind_material(fabric.path)
    for side, x in (("West", -2.25), ("East", 2.25)):
        stall = edit.define_xform(f"/Market/{side}")
        stall.translate(x, 0, 0)
        edit.define_prim(f"{stall.path}/Roof").add_reference("./canopy.usdc")
    with edit.commit() as layout:
        print(stage.pending_assets())
```

Python supplies the shared file once. A second edit doubles the rise above
the eaves on the east roof and updates its extent. `points.with_components(xyz)`
preserves the `point3f[]` role. The extent remains a `float3[]`.

Inspect the exported `market.usda`. Only the east prim has local points
and an extent. Both roofs still get topology from the shared asset. If you
later change its point count, regenerate the override too.

To explore failure reporting, run the Python program with an empty
directory. It prints the missing identifier and both affected prim paths.
The host supplies bytes explicitly, so the same pattern works with an
application cache or a fetch completed outside the stage call.

### Preview an edit to both roofs

[recolor_canopy.py](recolor_canopy.py) follows the east roof's reference
and swaps the two colors in the shared asset. The edit maps
`/Market/East/Roof.primvars:displayColor` to `/Canopy.primvars:displayColor`.
Both roofs pick up the new stripes while keeping their own heights. The
program checks both palettes and undoes the change in memory before the
preview is drawn.

## 3. Draw the composed result in C

[preview.c](preview.c) reads two mesh snapshots from the exported scene,
closes the stage, and draws the borrowed buffers while keeping their owners
alive. It uses triangle indices to find the packed positions and linear
display colors, then converts the colors to sRGB for the SVG. Change the
palette in C# to repaint both roofs without touching the preview. The comparison uses
local coordinates at the same scale. The scene's parent transforms do not
enter this projection.

## 4. Arrange an aisle in TypeScript (optional)

[arrange_market.mts](arrange_market.mts) uses the Wasm package to place
three copies of the Python layout. Each uses a different translation.
The host reads just two files, `market.usda` and `canopy.usdc`. The example
checks the points on all six roofs before exporting `aisle.usda`.

With the [Wasm build tools](../../packages/layerstack/) and Node 24+
installed, run these commands after generating the market. Substitute
your output directory for `target/market` when using a custom target.

```sh
npm --prefix packages/layerstack ci
npm --prefix packages/layerstack run build:wasm
npm --prefix packages/layerstack run build
node bindings/examples/arrange_market.mts target/market
```

## 5. Inspect a scene in C#, Python or TypeScript

[Inspect](Inspect/Program.cs), [inspect_scene.py](inspect_scene.py) and
[inspect_scene.mts](inspect_scene.mts) each print a JSON inventory for
a scene supplied on the command line. Each mesh has a composed path,
a row-major world matrix, aligned world bounds in stage units and the
winning material target. A missing binding has a null target and a null
resolution flag. A dangling binding keeps its target with `resolved: false`.

The inspectors request per-row bounds diagnostics. Run any of them on
[`../tests/inspection.usda`](../tests/inspection.usda) to see all three cases.
The triangle has world bounds, the empty mesh has null bounds and no
`boundsError`, and the mesh missing points reports `bounds.extent` with
its path. The latter still has its transform and inherited material.

The native runner compares `csharp.json` and `python.json` for the market.
Both roofs inherit the Fabric binding. Their world-space X ranges are
−4.25 to −0.25 and 0.25 to 4.25. Try inspecting the aisle after step 4.
The six roofs should inherit three different Fabric paths.

```sh
# Use the native library path from the next section.
dotnet run --project bindings/examples/Inspect -- target/market/aisle.usda
PYTHONPATH=bindings/python python3 bindings/examples/inspect_scene.py target/market/aisle.usda
node bindings/examples/inspect_scene.mts target/market/aisle.usda
```

The TypeScript program resolves local files beneath the input directory.
It filters paths by schema in Wasm, then reads three batches in path order.
The native programs use one inspection snapshot. All three reject incomplete
loads to avoid reporting a partial inventory.

## 6. Bake a camera move in C#

[CameraMove/Program.cs](CameraMove/Program.cs) reads the composed bounds of
the two roofs. It places a camera in front of each center at time codes 1
and 25 and animates the lens from 35 to 45 mm. A light, a collection of
subjects and a custom point array holding the marks belong to the same
transaction. The program undoes and redoes the edit, validates the market
and saves `shot.usdc` beside the shared canopy. Scrub to time code 13 for
the midpoint at 40 mm. Set the viewer's playback range to 1–25 if needed.

The example also records the move name as a token and the take as an
integer under `/Shot`'s `customData.production`. The Python test reads
the exported USDC and [changes the take](../README.md#editing-typed-metadata)
while keeping the C# move name.

`NumericValue.Create("point3f[]", marks)` accepts a
`System.Numerics.Vector3[]`. For part of an existing buffer, pass
`NumericValue.Create<Vector3>("point3f[]", marks.AsSpan(start, count))`.
Read a new array with `Copy<Vector3>()` or reuse a destination with
`CopyTo(buffer.AsSpan())`. Each call copies between managed and native
storage. The vector overloads require three float components per element.

## 7. Preview a fixed lens in Python

[preview_lens.py](preview_lens.py) composes the C# shot beneath an in-memory
layer. It updates the take number and blocks animation on just the focal
length, leaving the camera translation animated. This reveals the shot's
35 mm default. Undo restores the zoom and original take number together.

```sh
PYTHONPATH=bindings/python python3 bindings/examples/preview_lens.py target/market
```

## Review animation and links

[review_animation.py](review_animation.py) takes any local scene and prints
the time range and sample count of each sampled attribute, plus attribute
connections and relationship targets. It visits authored properties on the
default traversal. It reports sample times, so a spline without authored
samples does not appear as a track.

With the environment variables below set, run
`python3 bindings/examples/review_animation.py bindings/tests/navigation.usda`.
The output shows the two samples of `/Set/Animated.size` and follows
`/Set.focus` through `/Set.proxy` to `/Set/Animated`.

## Run the programs separately

After the first build, the equivalent commands on macOS or Linux with the
default target directory are

```sh
export PYTHONPATH="$PWD/bindings/python"
export LAYERSTACK_NATIVE_LIBRARY="$PWD/target/debug/liblayerstack_ffi.so"
# On macOS use liblayerstack_ffi.dylib instead.
mkdir -p target/market
dotnet run --project bindings/examples/Canopy -- target/market/canopy.usdc
python3 bindings/examples/raise_roof.py target/market
python3 bindings/examples/recolor_canopy.py target/market/market.usda
dotnet run --project bindings/examples/CameraMove -- target/market
cc -std=c11 -Ilayerstack_ffi/include bindings/examples/preview.c \
    "$LAYERSTACK_NATIVE_LIBRARY" -Wl,-rpath,"$PWD/target/debug" -o target/market/preview
target/market/preview target/market/market.usda > target/market/roofs.svg
```

See the [binding guide](../../layerstack_ffi/) for handle lifetimes,
load reports, schema queries and undo.

To review animation inside instances, run

```sh
python3 bindings/examples/review_animation.py bindings/tests/instances.usda --instance-proxies
```

The report lists three animated bulb radii. South and North share a
prototype, while Loose uses a plain reference. Leave off the flag to see
only the track under Loose.

## Trace a triangle back to the scene

With the same Python environment and native library, run

```sh
python3 bindings/examples/pick_triangle.py bindings/tests/geometry.usda /Plate 0 --uv st1
```

[The picker](pick_triangle.py) takes a zero-based triangle number in the
packed mesh. Triangle 0 belongs to face 1 in the authored mesh. Its subset
`/Plate/Paint` binds `/Blue`. Pick triangle 1 and compare the two corners
that name point 2. The default `st` stays at (1, 1) while `st1` changes
from (2, 1) to (1, 1). Pass `--time` for a numeric sample and repeat `--uv`
for each additional coordinate set your renderer requested.

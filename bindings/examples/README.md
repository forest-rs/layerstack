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
of its geometry in one transaction. The same edit sets Y up, metres as the
unit and `/Canopy` as the default prim. The program exports a USDC layer.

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
    edit.define_xform("/Market").make_default()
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

## 3. Draw the composed result in C

[preview.c](preview.c) reads two mesh snapshots from the exported scene,
closes the stage, and draws the borrowed buffers while keeping their owners
alive. It uses triangle indices to find positions and source face numbers to
color each panel consistently across both triangles. The comparison uses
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
cc -std=c11 -Ilayerstack_ffi/include bindings/examples/preview.c \
    "$LAYERSTACK_NATIVE_LIBRARY" -Wl,-rpath,"$PWD/target/debug" -o target/market/preview
target/market/preview target/market/market.usda > target/market/roofs.svg
```

See the [binding guide](../../layerstack_ffi/) for handle lifetimes,
load reports, schema queries and undo.

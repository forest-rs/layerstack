# Use Layerstack with a web renderer

Use the [live examples](https://forest-rs.github.io/layerstack/) without installing anything.
For local builds, choose the smallest example that exercises the part you need.

| Example | What to try | What you need |
| --- | --- | --- |
| [Three.js paper boat](../packages/three-example/) | Switch a USD variant, edit points, watch geometry updates and undo | Node.js 22.18+, npm, WebGL 2 |
| [Browser walkthrough](../packages/demo/) | Trace an inherited value, load a referenced asset, save and reopen layers | Workspace build, browser with no 3D requirement |
| [Scene editor](../packages/editor/) | Inspect a hierarchy, choose an edit target, animate a scene and export USDZ | Workspace build, WebGPU over HTTPS or localhost |

[![Layerstack editor showing /World/Rock.radius inherited from /Shape in library.usda](editor.png)](../packages/editor/)

## Start from npm

Install the stage package on its own for inspection, composition, editing
or export. Add Stagehand to turn stage data into renderer inputs.

```sh
npm install @forest-rs/layerstack @forest-rs/layerstack_stagehand
```

Both packages include TypeScript declarations and their own Wasm modules.
Neither requires Three.js or a particular graphics API. The
[Node quick start](../packages/layerstack/) works without a bundler.
For a Three.js app, follow [scene.js](../packages/three-example/scene.js)
for USD and [main.js](../packages/three-example/main.js) for rendering.

## Load a stage

1. Call `await loadLayerstack()` and open the root with an identifier
   and a `Uint8Array` of its bytes. Relative identifiers anchor dependencies.
   Keep the loader's JavaScript and Wasm from the same package version.
2. Call `await stage.resolve(source)` for external references and sublayers.
   The application sets the access policy. Restrict origins and paths,
   pass through the abort signal, return `null` for an absent asset and
   throw for failed requests. See the [HTTP example](../packages/layerstack/README.md#resolve-dependencies).
   For packaged textures, try `stage.packageMember(identifier)` before a network request.
3. Check `stage.status()` for unresolved dependencies and composition
   errors. A variant switch or payload load can introduce new requests.
   Resolve again. The `maxBytes` option bounds bytes supplied to Wasm.
   To bound downloads too, enforce a limit when fetching. A `sizeOf`
   callback on the options can help schedule known-size assets.

Serve the production build with the generated assets intact. Wasm files
should have the MIME type `application/wasm`. For Vite development, exclude
the packages from dependency prebundling so each loader can find its
module relative to `import.meta.url`. See [vite.config.js](../packages/three-example/vite.config.js).

## Keep renderer state in sync

Create a draw list once with `stagehand.drawList(stage, { vertexFormat: "float32" })`.
Call `list.refresh()` at open. Feed `stage.onChange` records to
`list.applyChanges(changes)` in order, and call `list.setTime(time)`
when scrubbing. All three return a draw diff.

| Diff | Renderer work |
| --- | --- |
| `buffersAdded`, `rebuilt` | Install the current attributes and indices. A new split at a UV seam can change vertex count. |
| `refilled` | Keep the indices. Copy changed arrays into your attributes, mark them for upload and refresh bounds. |
| `added`, `removed`, `matrices`, `visibility`, `rebound` | Update objects, transforms, visibility and buffer bindings. Multiple items can share a buffer. |
| `freed` | Dispose the corresponding renderer buffers. |

Check `diff.work` for actual reads, refills and triangulations. Stagehand
can release plans for static meshes to save memory, so even a point edit
can require rebuilding one. The boat uses animated points and keeps its
plan. Its geometry is in world space. For transformed and instanced
scenes, follow the editor's [draw model](../packages/editor/src/model/draws.ts)
and [viewport](../packages/editor/src/viewport/viewport3d.ts).

The default compact format packs attributes for GPU upload. Use
`buffers.vertices` for that layout. The boat explicitly requests
`float32` so it can read `buffers.mesh.positions` and `colors`.
A refill can replace the JavaScript arrays. Retaining the previous
`BufferAttribute` alone will leave old values on screen.

## Own the lifetime and memory

- The stage and Stagehand have separate Wasm memories. Mesh data crosses
  through typed arrays. Include those copies and GPU allocations in a
  memory budget. See [buffer layouts and limitations](../packages/layerstack_stagehand/README.md#two-modules-typed-arrays-between-them)
  for details, including control cages for subdivision surfaces and
  the supported Preview Surface shading subset.
- A numeric stage array's `view()` borrows Wasm memory until the next
  module call. Use `copy()` for longer ownership and release the handle.
- For a worker, initialize the modules and keep the stage and draw list
  in the same worker. Send plain edit commands in and transfer owned
  buffer copies out. Transferring an ArrayBuffer detaches it on the
  sender, so avoid transferring storage the list or renderer still uses.
- On shutdown, unsubscribe listeners, release histories or outstanding
  receipts, dispose draw lists and free the stage. The renderer owns its
  GPU resources. After a Wasm trap, reload the affected module and recreate
  its objects from saved state.

## Build the workspace examples

The walkthrough and editor link local packages to exercise the code on
the current branch. The paper boat uses the npm releases independently.

For local builds use Bash, Node.js 22.18 or later, npm, a current stable Rust
toolchain with the Wasm target, the `wasm-bindgen` CLI matching
[Cargo.lock](../Cargo.lock) and Binaryen's `wasm-opt` (CI uses version 133).
From the repository root, install the Rust tools with

```sh
rustup target add wasm32-unknown-unknown
version=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)
cargo install wasm-bindgen-cli --version "=$version" --locked
```

Put `wasm-opt` on PATH or set `WASM_OPT` to its absolute path.
`WASM_BINDGEN` can also point to an existing matching CLI.
Follow the [walkthrough commands](../packages/demo/README.md#run-the-walkthrough)
or [editor commands](../packages/editor/README.md#run-the-editor).

### Preview the static site

Build the three examples with `npm run build` in each app directory after
installing the dependencies above. From the repository root, run

```sh
site=$(mktemp -d)
bash packages/site/assemble.sh "$site/layerstack"
python3 -m http.server 8080 --bind 127.0.0.1 --directory "$site"
```

Visit `http://127.0.0.1:8080/layerstack/`. CI assembles the same files for
each PR. A push to main publishes the tested web build to GitHub Pages.
Only the deployment job gets Pages write permission.

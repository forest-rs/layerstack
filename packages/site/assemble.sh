#!/usr/bin/env bash
# Copyright 2027 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

# Assemble only production output, screenshots and notices. Never serve the
# development server's local scenes, caches or checkout on Pages.
set -euo pipefail
out=${1:?supply a new output directory}
mkdir "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cp site/index.html site/demo.png three-example/boat.png ../docs/editor.png "$out/"
for app in three-example editor demo; do
  test -s "$app/dist/index.html"
  cp -R "$app/dist" "$out/$app"
done
cat three-example/dist/licenses.md editor/dist/licenses.md > "$out/licenses.txt"

# Vite sees the JS bundles. Include the font and both sets of Wasm
# dependencies, since the standalone boat uses npm releases.
for file in editor/node_modules/@fontsource-variable/inter/LICENSE \
  layerstack{,_stagehand}/wasm/licenses/* \
  three-example/node_modules/@forest-rs/layerstack{,_stagehand}/wasm/licenses/*; do
  printf '\n\n%s\n\n' "$file" >> "$out/licenses.txt"
  cat "$file" >> "$out/licenses.txt"
done

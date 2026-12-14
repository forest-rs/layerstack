#!/usr/bin/env bash
# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Builds the stagehand module into wasm/: `layerstack_stagehand_wasm` for
# wasm32-unknown-unknown with the size-tuned `wasm` profile, without `std`
# and with the `standalone` feature (its own allocator and a panic handler
# that traps), the glue with the wasm-bindgen CLI (which must be the version
# Cargo.lock holds), then `wasm-opt -Oz`. Set WASM_BINDGEN and WASM_OPT to
# use binaries off PATH. As `packages/layerstack/scripts/build-wasm.sh`,
# without its function ordering: this module is small.
set -euo pipefail
package=$(cd "$(dirname "$0")/.." && pwd)
workspace=$(cd "$package/../.." && pwd)
wasm_bindgen=${WASM_BINDGEN:-wasm-bindgen}
wasm_opt=${WASM_OPT:-wasm-opt}
locked=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$workspace/Cargo.lock")
cli=$("$wasm_bindgen" --version | awk '{ print $2 }')
if [ "$cli" != "$locked" ]; then
  echo "wasm-bindgen CLI $cli does not match the locked crate $locked" >&2
  exit 1
fi
target=${CARGO_TARGET_DIR:-$workspace/target}

# Remap file!() locations as well as debug paths. Panic classification still
# sees the alloc/src suffix in the standard library's virtual source paths.
# Cargo's encoded flags preserve spaces in checkout and toolchain paths.
cargo_home_path=${CARGO_HOME:-$HOME/.cargo}
rust_sysroot=$(rustc --print sysroot)
if [[ ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
  encoded_flags=$CARGO_ENCODED_RUSTFLAGS
elif [[ -n ${RUSTFLAGS:-} ]]; then
  read -r -a user_flags <<< "${RUSTFLAGS:-}"
  encoded_flags=$(printf '%s\x1f' "${user_flags[@]}")
  encoded_flags=${encoded_flags%$'\x1f'}
else
  encoded_flags=''
fi
for remap in "$workspace=/layerstack" "$cargo_home_path=/cargo" "$rust_sysroot=/rust"; do
  encoded_flags="${encoded_flags:+$encoded_flags$'\x1f'}--remap-path-prefix=$remap"
done
CARGO_ENCODED_RUSTFLAGS=$encoded_flags \
cargo build --manifest-path "$workspace/Cargo.toml" --locked -p layerstack_stagehand_wasm \
  --no-default-features --features standalone --profile wasm --target wasm32-unknown-unknown
# The `wasm` profile keeps function names, and with them the
# `target_features` section, which would switch wasm-bindgen to its
# reference-types glue; take that section out.
module="$target/wasm32-unknown-unknown/wasm/layerstack_stagehand_wasm.wasm"
node "$workspace/packages/layerstack/scripts/strip-sections.mjs" "$module" "${module%.wasm}.bindgen-input.wasm" target_features
rm -rf "$package/wasm"
"$wasm_bindgen" --target web --out-dir "$package/wasm" --out-name layerstack_stagehand \
  "${module%.wasm}.bindgen-input.wasm"
# Old handles must keep their original module after a replacement loads.
node "$workspace/packages/layerstack/scripts/instance-bindings.mjs" \
  "$package/wasm/layerstack_stagehand.js" "$package/wasm/layerstack_stagehand.d.ts"
# `check-size.mjs` reports this copy as `raw`: the module before `wasm-opt`.
node "$workspace/packages/layerstack/scripts/strip-sections.mjs" "$package/wasm/layerstack_stagehand_bg.wasm" \
  "$package/wasm/layerstack_stagehand_bg.unoptimized.wasm" name
# The features rustc enables by default for wasm32-unknown-unknown.
features="--enable-bulk-memory --enable-mutable-globals --enable-nontrapping-float-to-int \
  --enable-sign-ext --enable-reference-types --enable-multivalue"
# shellcheck disable=SC2086 # `features` is a list of flags.
"$wasm_opt" -Oz --converge $features "$package/wasm/layerstack_stagehand_bg.wasm" \
  -o "$package/wasm/layerstack_stagehand_bg.wasm"

node "$workspace/packages/layerstack/scripts/check-build-paths.mjs" "$package/wasm/layerstack_stagehand_bg.wasm" \
  "$workspace" "$cargo_home_path" "$rust_sysroot"

# Package the workspace and upstream license material with the finished
# module: the license texts the main package ships, for the crates this
# module links (see scripts/licenses/THIRD-PARTY-NOTICES).
licenses="$package/wasm/licenses"
mkdir -p "$licenses"
cp "$workspace/LICENSE-APACHE" "$workspace/LICENSE-MIT" \
  "$workspace/packages/layerstack/scripts/licenses/LICENSE-compiler-builtins" \
  "$workspace/packages/layerstack/scripts/licenses/LICENSE-libm" \
  "$workspace/packages/layerstack/scripts/licenses/LICENSE-ZLIB" \
  "$workspace/packages/layerstack/scripts/licenses/LICENSE-UNICODE" \
  "$package/scripts/licenses/THIRD-PARTY-NOTICES" "$licenses/"

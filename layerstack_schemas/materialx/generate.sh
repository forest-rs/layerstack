#!/bin/bash
# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

set -euo pipefail

if [[ $# -gt 1 ]] || [[ $# -eq 1 && $1 != --check ]]; then
    echo "Usage: bash $0 [--check]" >&2
    exit 2
fi

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
bindings=layerstack_schemas/src/materialx/standard.rs
library=layerstack_schemas/src/materialx/library.rs
# The attributes usdMtlx reads, apart from the signatures: the
# `materialx-attributes` feature embeds the table, and the WebAssembly
# package ships it beside its module.
attributes=layerstack_schemas/src/materialx/attributes.txt
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

definitions=layerstack_schemas/materialx/standard.mtlx
# The node graphs that implement those NodeDefs, reduced to the nodes
# usdMtlx reads for a node's primvars.
graphs=layerstack_schemas/materialx/graphs.mtlx
# The NodeDefs with typed bindings; every NodeDef in the file has a
# signature in the library table.
names=(
    ND_image_float ND_image_color3 ND_image_color4 ND_image_vector3
    ND_tiledimage_float ND_tiledimage_color3 ND_tiledimage_vector3
    ND_texcoord_vector2 ND_bump_vector3
    ND_add_float ND_add_color3 ND_multiply_float ND_multiply_color3
    ND_multiply_color3FA ND_invert_float ND_clamp_float ND_normalmap_float
    ND_place2d_vector2 ND_remap_float ND_luminance_color3
    ND_colorcorrect_color3 ND_mix_float ND_mix_color3 ND_combine3_color3
    ND_extract_color3 ND_extract_color4 ND_extract_vector3
    ND_separate3_vector3 ND_open_pbr_surface_surfaceshader
    ND_standard_surface_surfaceshader ND_gltf_pbr_surfaceshader
)
nodes=()
for name in "${names[@]}"; do
    nodes+=(--node "$name")
done

cargo run --locked -p layerstack_schemagen -- \
    --materialx "$definitions" \
    "${nodes[@]}" \
    --out "$tmp/bindings.rs"
cargo run --locked -p layerstack_schemagen -- \
    --materialx-library "$definitions" \
    --materialx-graphs "$graphs" \
    --out "$tmp/library.rs" \
    --attributes-out "$tmp/attributes.txt"

for file in bindings library; do
    {
        cat <<'HEADER'
// Copyright Contributors to the MaterialX Project
// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0

HEADER
        cat "$tmp/$file.rs"
    } > "$tmp/$file.out.rs"
done

if [[ "${1:-}" == --check ]]; then
    diff -u "$bindings" "$tmp/bindings.out.rs"
    diff -u "$library" "$tmp/library.out.rs"
    cmp "$attributes" "$tmp/attributes.txt"
else
    cp "$tmp/bindings.out.rs" "$bindings"
    cp "$tmp/library.out.rs" "$library"
    cp "$tmp/attributes.txt" "$attributes"
fi

/* Copyright 2026 the LayerStack Authors
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */

#include "layerstack.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

#define TEXT(literal) ((ls_string_t){(const uint8_t *)(literal), sizeof(literal) - 1})

static int same(ls_string_t value, const char *expected)
{
    return value.length == strlen(expected) && memcmp(value.data, expected, value.length) == 0;
}

static void check(ls_status_t status, ls_error_t **error)
{
    if (status != LS_OK) {
        ls_string_t code = ls_error_code(*error);
        ls_string_t message = ls_error_message(*error);
        fprintf(stderr, "%.*s: %.*s\n", (int)code.length, code.data,
                (int)message.length, message.data);
    }
    ls_error_free(*error);
    *error = NULL;
    assert(status == LS_OK);
}

static double weight(ls_stage_t *stage)
{
    ls_value_t *value = NULL;
    ls_error_t *error = NULL;
    check(ls_stage_read_scalar(stage, TEXT("/World.weight"), (ls_time_t){0},
                               &value, &error), &error);
    assert(same(ls_value_type(value), "double"));
    ls_scalar_t scalar;
    assert(ls_value_get(value, &scalar) == LS_OK);
    assert(scalar.kind == LS_REAL);
    ls_value_free(value);
    return scalar.real_value;
}

int main(int argc, char **argv)
{
    assert(argc == 2);
    assert(ls_abi_version() == LS_ABI_VERSION);
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_string_t path = {(const uint8_t *)argv[1], strlen(argv[1])};
    check(ls_stage_open_file(path, &stage, &error), &error);
    assert(weight(stage) == 2.5);

    ls_list_t *prims = NULL;
    check(ls_stage_prims(stage, &prims, &error), &error);
    assert(ls_list_count(prims) == 2);
    ls_list_entry_t prim;
    assert(ls_list_get(prims, 1, &prim) == LS_OK);
    assert(same(prim.name, "/World/Plate"));
    assert(same(prim.detail, "FutureMesh"));

    ls_schema_t *schema = NULL;
    check(ls_stage_inspect_schema(stage, TEXT("/World/Plate"), &schema, &error), &error);
    ls_schema_view_t schema_view;
    assert(ls_schema_view(schema, &schema_view) == LS_OK);
    assert(same(schema_view.type_name, "FutureMesh") && same(schema_view.schema_type, "Mesh"));
    ls_value_source_t source;
    check(ls_stage_value_source(stage, TEXT("/World/Plate.visibility"), (ls_time_t){0},
                                &source, &error), &error);
    assert(source.kind == LS_SOURCE_FALLBACK && source.has_value);

    ls_mesh_t *mesh = NULL;
    check(ls_stage_read_mesh(stage, TEXT("/World/Plate"), (ls_time_t){0},
                             &mesh, &error), &error);
    ls_mesh_view_t view;
    assert(ls_mesh_view(mesh, &view) == LS_OK);
    assert(view.vertex_count == 4);
    assert(view.index_count == 6);
    assert(view.st && view.st[2] == 1);
    assert(view.triangle_faces[0] == 0 && view.triangle_faces[1] == 0);

    ls_layer_t *root = NULL;
    check(ls_stage_root_layer(stage, &root, &error), &error);
    ls_default_edit_t edits[] = {
        {TEXT("/World.weight"), {.kind = LS_REAL, .real_value = 9.5}},
        {TEXT("/World.counter"), {.kind = LS_SIGNED, .signed_value = INT64_MAX}},
    };
    assert(ls_stage_apply_defaults(stage, root, edits, 2, &error) == LS_INVALID_ARGUMENT);
    assert(same(ls_error_code(error), "value.type"));
    ls_error_free(error);
    error = NULL;
    assert(weight(stage) == 2.5);

    edits[1].value.signed_value = 6;
    check(ls_stage_apply_defaults(stage, root, edits, 2, &error), &error);
    assert(weight(stage) == 9.5);

    ls_numeric_t *snapshot = NULL;
    check(ls_stage_read_numeric(stage, TEXT("/World/Plate.points"), (ls_time_t){0},
                                 &snapshot, &error), &error);
    ls_numeric_view_t original;
    assert(ls_numeric_view(snapshot, &original) == LS_OK);
    assert(original.scalar_kind == LS_NUMERIC_F32 && original.is_array);
    assert(same(original.type_name, "point3f[]"));
    assert(original.element_count == 4 && original.dimension0 == 3);
    assert(((const float *)original.data)[2] == 0.0f);

    const float lifted[] = {0, 0, 1, 1, 0, 1, 1, 1, 1, 0, 1, 1};
    ls_numeric_t *points = NULL;
    assert(ls_numeric_create(TEXT("point3f[]"), LS_NUMERIC_F32, lifted, 11,
                            &points, &error) == LS_INVALID_ARGUMENT);
    assert(points == NULL && same(ls_error_code(error), "value.shape"));
    ls_error_free(error);
    error = NULL;
    check(ls_numeric_create(TEXT("point3f[]"), LS_NUMERIC_F32, lifted, 12,
                             &points, &error), &error);
    ls_value_edit_t values[] = {
        {.path = TEXT("/World/Plate.points"), .kind = LS_EDIT_NUMERIC, .numeric = points},
        {.path = TEXT("/World.weight"), .time = {.value = 10, .kind = LS_TIME_CODE},
         .kind = LS_EDIT_SCALAR, .scalar = {.kind = LS_REAL, .real_value = 20}},
    };
    check(ls_stage_apply_values(stage, root, values, 2, &error), &error);
    ls_stage_edit_t schema_edits[] = {
        {.kind = LS_STAGE_EDIT_DEFINE_PRIM, .path = TEXT("/New/Plate"), .schema = TEXT("Mesh")},
        {.kind = LS_STAGE_EDIT_APPLY_SCHEMA, .path = TEXT("/New/Plate"),
         .schema = TEXT("CollectionAPI"), .instance = TEXT("draw")},
        {.kind = LS_STAGE_EDIT_SCALAR, .path = TEXT("/New/Plate.collection:draw:includeRoot"),
         .scalar = {.kind = LS_BOOL, .unsigned_value = 1}},
        {.kind = LS_STAGE_EDIT_NUMERIC, .path = TEXT("/New/Plate.points"), .numeric = points},
    };
    check(ls_stage_apply_edits(stage, root, schema_edits, 4, &error), &error);
    ls_numeric_free(points);
    ls_mesh_t *updated_mesh = NULL;
    check(ls_stage_read_mesh(stage, TEXT("/World/Plate"), (ls_time_t){0},
                             &updated_mesh, &error), &error);
    ls_mesh_view_t updated_view;
    assert(ls_mesh_view(updated_mesh, &updated_view) == LS_OK);
    assert(updated_view.positions[2] == 1.0f && view.positions[2] == 0.0f);
    ls_mesh_free(updated_mesh);

    ls_bytes_t *exported = NULL;
    check(ls_stage_export_layer(stage, root, LS_USDC, &exported, &error), &error);
    ls_string_t bytes = ls_bytes_view(exported);
    assert(bytes.length > 8 && memcmp(bytes.data, "PXR-USDC", 8) == 0);
    ls_stage_t *second = NULL;
    check(ls_stage_open_bytes(TEXT("roundtrip.usdc"), bytes.data, bytes.length,
                             &second, &error), &error);
    assert(weight(second) == 9.5);
    ls_value_t *include_root = NULL;
    check(ls_stage_read_scalar(second, TEXT("/New/Plate.collection:draw:includeRoot"),
                               (ls_time_t){0}, &include_root, &error), &error);
    ls_scalar_t boolean;
    assert(ls_value_get(include_root, &boolean) == LS_OK);
    assert(boolean.kind == LS_BOOL && boolean.unsigned_value == 1);
    ls_value_free(include_root);

    assert(ls_stage_apply_defaults(second, root, edits, 1, &error) == LS_INVALID_ARGUMENT);
    assert(same(ls_error_code(error), "layer.outside_stack"));
    ls_error_free(error);
    error = NULL;
    ls_layer_free(root);
    ls_stage_free(second);
    ls_stage_free(stage);

    /* Output owners continue to hold the data after both stages close. */
    assert(memcmp(bytes.data, "PXR-USDC", 8) == 0);
    assert(view.indices[5] == 3 && view.positions[3] == 1);
    assert(((const float *)original.data)[2] == 0.0f);
    ls_numeric_free(snapshot);
    assert(same(prim.name, "/World/Plate"));
    assert(same(schema_view.schema_type, "Mesh"));
    ls_schema_free(schema);
    ls_mesh_free(mesh);
    ls_bytes_free(exported);
    ls_list_free(prims);

    /* Nonempty null spans and non-UTF-8 text are rejected at the boundary. */
    assert(ls_stage_open_file((ls_string_t){NULL, 1}, &stage, &error) == LS_INVALID_ARGUMENT);
    assert(stage == NULL);
    ls_error_free(error);
    error = NULL;
    const uint8_t invalid[] = {0xff};
    assert(ls_stage_open_file((ls_string_t){invalid, 1}, &stage, &error) == LS_INVALID_ARGUMENT);
    assert(stage == NULL);
    ls_error_free(error);

    puts("C: traverse, atomic authoring, USDC round trip and retained mesh snapshot passed");
    return 0;
}

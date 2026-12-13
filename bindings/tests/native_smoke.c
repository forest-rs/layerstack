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

static void session_stack(void)
{
    ls_stage_t *stage = NULL;
    ls_layer_t *session = NULL;
    ls_error_t *error = NULL;
    ls_string_t schemas[] = {TEXT("Panel"), TEXT("Mesh")};
    ls_open_options_t options = {schemas, 1, LS_SESSION};
    check(ls_stage_open_with_options(LS_CREATE, TEXT("root.usda"), NULL, 0, options,
                                     &stage, &error), &error);
    check(ls_stage_session_layer(stage, &session, &error), &error);
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    check(ls_edit_batch_create(&batch, &error), &error);
    ls_sublayer_t entry = {TEXT("base.usda"), 5, 2};
    check(ls_edit_set_sublayers(batch, &entry, 1, &error), &error);
    check(ls_stage_apply(stage, session, batch, &receipt, &error), &error);
    ls_sublayers_t *rows = NULL;
    check(ls_stage_sublayers(stage, session, &rows, &error), &error);
    ls_receipt_free(receipt);
    ls_edit_batch_free(batch);
    ls_layer_free(session);
    ls_stage_free(stage);
    assert(ls_sublayers_count(rows) == 1);
    ls_sublayer_t row;
    assert(ls_sublayers_get(rows, 0, &row) == LS_OK);
    assert(same(row.asset, "base.usda") && row.offset == 5 && row.scale == 2);
    ls_sublayers_free(rows);
}

static void load_report(void)
{
    const char root[] = "#usda 1.0\n"
        "def \"Good\" (references = @./good.usda@</Part>) {}\n"
        "def \"Bad\" (references = @./bad.usda@</Part>) {}\n"
        "def \"Missing\" (references = @./missing.usda@</Part>) {}\n"
        "def \"Later\" (references = @./later.usda@</Part>) {}\n";
    const char good[] = "#usda 1.0\ndef \"Part\" {\n custom int answer = 42\n}\n";
    const char bad[] = "#usda 1.0\ndef \"Part\" {\n float[] size = [1,\n}\n";
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    check(ls_stage_open_bytes(TEXT("set/root.usda"), (const uint8_t *)root, sizeof(root) - 1,
                              &stage, &error), &error);
    check(ls_stage_supply_asset(stage, TEXT("set/good.usda"), (const uint8_t *)good,
                               sizeof(good) - 1, 1, &error), &error);
    check(ls_stage_supply_asset(stage, TEXT("set/bad.usda"), (const uint8_t *)bad,
                               sizeof(bad) - 1, 1, &error), &error);
    check(ls_stage_supply_asset(stage, TEXT("set/missing.usda"), NULL, 0, 0, &error), &error);

    assert(ls_stage_load_supplied(stage, NULL, &error) == LS_INVALID_ARGUMENT);
    ls_error_free(error);
    error = NULL;

    ls_load_report_t *report = NULL;
    check(ls_stage_load_supplied(stage, &report, &error), &error);
    ls_load_report_view_t view;
    assert(ls_load_report_view(report, &view) == LS_OK);
    assert(view.loaded_count == 1 && view.failure_count == 2 && view.has_errors);
    assert(view.read_count == 2 && view.composition_count == 1 && view.diagnostic_count > 0);
    uint64_t loaded = 0;
    assert(ls_load_report_loaded(report, 0, &loaded) == LS_OK);
    uint64_t unchanged = loaded;
    assert(ls_load_report_loaded(report, view.loaded_count, &unchanged) == LS_NOT_FOUND);
    assert(unchanged == loaded);
    assert(ls_load_report_loaded(report, 0, NULL) == LS_INVALID_ARGUMENT);
    assert(ls_load_report_view(NULL, &view) == LS_INVALID_ARGUMENT);

    ls_asset_failure_t rejected = {0}, missing = {0};
    for (size_t i = 0; i < view.failure_count; i++) {
        ls_asset_failure_t failure;
        assert(ls_load_report_failure(report, i, &failure) == LS_OK);
        if (same(failure.code, "io.rejected")) rejected = failure;
        if (same(failure.code, "io.not_found")) missing = failure;
    }
    assert(same(rejected.asset_path, "./bad.usda") && same(rejected.identifier, "set/bad.usda"));
    assert(same(missing.asset_path, "./missing.usda") && same(missing.identifier, "set/missing.usda"));
    assert(rejected.has_anchor && missing.has_anchor && rejected.anchor == missing.anchor);
    assert(rejected.message.length && missing.message.length);
    assert(ls_load_report_failure(report, view.failure_count, &missing) == LS_NOT_FOUND);
    for (size_t i = 0; i < view.read_count; i++) {
        ls_layer_read_t read;
        assert(ls_load_report_read(report, i, &read) == LS_OK);
        assert(!read.has_time);
        if (same(read.identifier, "set/good.usda")) {
            assert(read.layer == loaded && read.bytes == sizeof(good) - 1 && read.prims == 1);
        } else {
            assert(same(read.identifier, "set/bad.usda"));
            assert(read.layer != loaded && read.bytes == sizeof(bad) - 1 && read.prims == 0);
        }
    }
    ls_composition_t composition;
    assert(ls_load_report_composition(report, 0, &composition) == LS_OK);
    assert(composition.layers == 1 && !composition.has_time);
    ls_import_diagnostic_t diagnostic;
    assert(ls_load_report_diagnostic(report, 0, &diagnostic) == LS_OK);
    assert(diagnostic.is_error && diagnostic.message.length);
    assert(same(diagnostic.identifier, "set/bad.usda") && same(diagnostic.member, "set/bad.usda"));

    ls_list_t *pending = NULL;
    check(ls_stage_pending_assets(stage, &pending, &error), &error);
    ls_list_entry_t request;
    assert(ls_list_count(pending) == 1 && ls_list_get(pending, 0, &request) == LS_OK);
    assert(same(request.name, "set/later.usda"));
    ls_list_free(pending);
    check(ls_stage_supply_asset(stage, TEXT("set/later.usda"), (const uint8_t *)good,
                               sizeof(good) - 1, 1, &error), &error);
    ls_load_report_t *later = NULL;
    check(ls_stage_load_supplied(stage, &later, &error), &error);
    assert(ls_load_report_view(later, &view) == LS_OK);
    assert(view.loaded_count == 1 && !view.has_errors && !view.failure_count);
    ls_load_report_free(later);
    ls_stage_free(stage);

    /* Borrowed views and getters remain valid after later calls and disposal. */
    assert(same(rejected.identifier, "set/bad.usda"));
    assert(same(diagnostic.member, "set/bad.usda"));
    assert(ls_load_report_view(report, &view) == LS_OK && view.failure_count == 2);
    assert(ls_load_report_failure(report, 0, &rejected) == LS_OK && rejected.message.length);
    ls_load_report_free(report);
    ls_load_report_free(NULL);

    report = (ls_load_report_t *)&view;
    assert(ls_stage_load_supplied(NULL, &report, &error) == LS_INVALID_ARGUMENT);
    assert(report == NULL && same(ls_error_code(error), "argument.invalid"));
    ls_error_free(error);
}

static void property_lists(void)
{
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_layer_t *root = NULL;
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    check(ls_stage_create(TEXT("camera.usda"), &stage, &error), &error);
    check(ls_stage_root_layer(stage, &root, &error), &error);
    check(ls_edit_batch_create(&batch, &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/Lens"), TEXT("Camera"), &error), &error);
    ls_string_t rel = TEXT("/Lens.subjects");
    assert(ls_edit_add_target(batch, rel, TEXT("/Lens"), 99, &error) == LS_INVALID_ARGUMENT);
    assert(ls_error_edit_index(error) == 1);
    ls_error_free(error);
    error = NULL;
    check(ls_edit_add_target(batch, rel, TEXT("/Lens"), LS_BACK_OF_PREPEND, &error), &error);
    ls_string_t attr = TEXT("/Lens.focalLength");
    check(ls_edit_add_connection(batch, attr, TEXT("/Driver.out"), LS_FRONT_OF_APPEND, &error), &error);
    check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
    ls_edit_batch_free(batch);

    ls_list_t *list = NULL;
    ls_list_entry_t entry;
    check(ls_stage_relationship_targets(stage, rel, &list, &error), &error);
    assert(ls_list_count(list) == 1 && ls_list_get(list, 0, &entry) == LS_OK);
    assert(same(entry.name, "/Lens"));
    ls_list_free(list);
    check(ls_stage_attribute_connections(stage, attr, &list, &error), &error);
    assert(ls_list_count(list) == 1 && ls_list_get(list, 0, &entry) == LS_OK);
    assert(same(entry.name, "/Driver.out"));
    ls_list_free(list);
    ls_receipt_free(receipt);
    ls_layer_free(root);
    ls_stage_free(stage);
}

static void typed_metadata(void)
{
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_layer_t *root = NULL;
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    ls_value_t *leaf = NULL, *dict = NULL, *snapshot = NULL;
    ls_scalar_t scalar = { .kind = LS_TOKEN, .text = TEXT("oak") };
    check(ls_stage_create(TEXT("model.usda"), &stage, &error), &error);
    check(ls_stage_root_layer(stage, &root, &error), &error);
    check(ls_edit_batch_create(&batch, &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/Model"), TEXT("Xform"), &error), &error);
    assert(ls_value_scalar(TEXT("int"), scalar, &leaf, &error) == LS_INVALID_ARGUMENT);
    ls_error_free(error);
    error = NULL;
    check(ls_value_scalar(TEXT("token"), scalar, &leaf, &error), &error);
    ls_dictionary_entry_t entries[] = {{TEXT("wood"), leaf}, {TEXT("wood"), leaf}};
    assert(ls_value_dictionary(entries, 2, &dict, &error) == LS_INVALID_ARGUMENT);
    assert(dict == NULL);
    ls_error_free(error);
    error = NULL;
    check(ls_value_dictionary(entries, 1, &dict, &error), &error);
    ls_value_free(leaf);
    /* The enclosing key path counts toward the same limit as the value. */
    const ls_string_t path32 = TEXT("a:b:c:d:e:f:g:h:a:b:c:d:e:f:g:h:a:b:c:d:e:f:g:h:a:b:c:d:e:f:g:h");
    assert(ls_edit_metadata(batch, TEXT("/Model"), TEXT("customData"), path32, dict,
                            &error) == LS_INVALID_ARGUMENT);
    assert(ls_error_edit_index(error) == 1);
    ls_error_free(error);
    error = NULL;
    check(ls_edit_metadata(batch, TEXT("/Model"), TEXT("customData"), TEXT("supplier"),
                           dict, &error), &error);
    ls_value_free(dict);
    check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
    ls_edit_batch_free(batch);
    ls_receipt_free(receipt);
    check(ls_stage_metadata(stage, TEXT("/Model"), TEXT("customData"), TEXT("absent"),
                            &snapshot, &error), &error);
    assert(snapshot == NULL);
    check(ls_stage_metadata(stage, TEXT("/Model"), TEXT("customData"), TEXT("supplier"),
                            &snapshot, &error), &error);
    ls_layer_free(root);
    ls_stage_free(stage);

    assert(same(ls_value_type(snapshot), "dictionary"));
    assert(ls_value_get(snapshot, &scalar) == LS_UNSUPPORTED);
    assert(ls_value_entry_count(snapshot) == 1);
    ls_dictionary_entry_t entry;
    assert(ls_value_entry(snapshot, 1, &entry) == LS_NOT_FOUND);
    assert(ls_value_entry(snapshot, 0, &entry) == LS_OK);
    assert(same(entry.key, "wood") && same(ls_value_type(entry.value), "token"));
    assert(ls_value_get(entry.value, &scalar) == LS_OK);
    assert(scalar.kind == LS_TOKEN && same(scalar.text, "oak"));
    ls_value_free(snapshot);
}

static void scene_authoring(void)
{
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_layer_t *root = NULL;
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    check(ls_stage_create(TEXT("set/world.usda"), &stage, &error), &error);
    check(ls_stage_root_layer(stage, &root, &error), &error);
    check(ls_edit_batch_create(&batch, &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/Model"), TEXT("Xform"), &error), &error);
    check(ls_edit_set_default_prim(batch, TEXT("/Model"), &error), &error);
    assert(ls_edit_set_up_axis(batch, TEXT("X"), &error) == LS_INVALID_ARGUMENT);
    ls_error_free(error);
    error = NULL;
    check(ls_edit_set_up_axis(batch, TEXT("Z"), &error), &error);
    check(ls_edit_set_meters_per_unit(batch, 0.01, &error), &error);
    check(ls_edit_add_reference(batch, TEXT("/Model"), TEXT("./part.usda"), TEXT(""), &error), &error);
    check(ls_edit_add_payload(batch, TEXT("/Model"), TEXT("./detail.usda"), TEXT("/Detail"), &error), &error);
    check(ls_edit_set_variant_selection(batch, TEXT("/Model"), TEXT("style"), TEXT("oak"), &error), &error);
    check(ls_edit_translate(batch, TEXT("/Model"), (ls_time_t){0}, 1, 2, 3, &error), &error);
    check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
    ls_edit_batch_free(batch);
    ls_receipt_free(receipt);
    ls_list_t *pending = NULL;
    check(ls_stage_pending_assets(stage, &pending, &error), &error);
    ls_list_entry_t request;
    assert(ls_list_count(pending) == 2);
    int part = 0, detail = 0;
    for (size_t i = 0; i < ls_list_count(pending); ++i) {
        assert(ls_list_get(pending, i, &request) == LS_OK);
        part += same(request.name, "set/part.usda");
        detail += same(request.name, "set/detail.usda");
    }
    assert(part == 1 && detail == 1);
    ls_list_free(pending);
    ls_layer_free(root);
    ls_stage_free(stage);
}

static void validation(void)
{
    const char text[] = "#usda 1.0\ndef Mesh \"M\" {\n int[] faceVertexCounts = [1]\n"
                        " int[] faceVertexIndices = [9]\n}\n";
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_validation_t *report = NULL;
    check(ls_stage_open_bytes(TEXT("plate.usda"), (const uint8_t *)text, sizeof(text) - 1,
                              &stage, &error), &error);
    ls_string_t name = TEXT("MeshTopology");
    ls_validation_options_t options = {.names = &name, .name_count = 1};
    check(ls_stage_validate(stage, options, &report, &error), &error);
    ls_stage_free(stage);

    ls_validation_view_t view;
    assert(ls_validation_view(report, &view) == LS_OK);
    assert(!view.valid && view.problem_count == 1 && !view.failure_count);
    assert(view.mesh_time_evaluations == 1 && ls_list_count(view.rules) == 1);
    ls_validation_problem_t problem;
    assert(ls_validation_problem(report, 0, &problem) == LS_OK);
    assert(same(problem.code, "InvalidMeshTopology") && problem.site.has_layer);
    assert(same(problem.site.path, "/M.faceVertexIndices"));
    assert(same(problem.site.spec, "/M.faceVertexIndices"));
    ls_validation_site_t related;
    assert(ls_validation_related(report, 0, 0, &related) == LS_OK);
    assert(same(related.path, "/M.points") && !related.has_layer);
    assert(ls_validation_related(report, 0, 1, &related) == LS_NOT_FOUND);
    ls_validation_free(report);
}

static void navigation(void)
{
    const char text[] = "#usda 1.0\n(defaultPrim = \"World\")\ndef Xform \"World\" {\n"
                        "def Cube \"Box\" {\n double size.timeSamples = {-0.5: 2, 1.5: 6}\n}\n"
                        "over \"Other\" {}\n}\n";
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_list_t *list = NULL;
    ls_list_entry_t entry;
    ls_numeric_t *times = NULL;
    check(ls_stage_open_bytes(TEXT("nav.usda"), (const uint8_t *)text, sizeof(text) - 1,
                              &stage, &error), &error);
    check(ls_stage_default_prim(stage, &list, &error), &error);
    assert(ls_list_count(list) == 1 && ls_list_get(list, 0, &entry) == LS_OK);
    assert(same(entry.name, "/World"));
    ls_list_free(list);
    check(ls_stage_children(stage, TEXT("/World"), 0, &list, &error), &error);
    assert(ls_list_count(list) == 1);
    ls_list_free(list);
    check(ls_stage_children(stage, TEXT("/World"), 1, &list, &error), &error);
    assert(ls_list_count(list) == 2);
    ls_list_free(list);
    assert(ls_stage_children(stage, TEXT("/World"), 4, &list, NULL) == LS_INVALID_ARGUMENT);
    assert(!list);
    uint32_t kind = 0;
    check(ls_stage_property_kind(stage, TEXT("/World/Box.size"), &kind, &error), &error);
    assert(kind == LS_PROPERTY_ATTRIBUTE);
    check(ls_stage_time_samples(stage, TEXT("/World/Box.size"), &times, &error), &error);
    ls_opinions_t *stack = NULL, *why = NULL;
    check(ls_stage_spec_stack(stage, TEXT("/World/Box.size"), &stack, &error), &error);
    check(ls_stage_explain_attribute(stage, TEXT("/World/Box.size"), (ls_time_t){0.5, LS_TIME_CODE},
        &why, &error), &error);
    ls_stage_free(stage);
    ls_resolution_t resolution;
    ls_opinion_view_t opinion;
    assert(ls_opinions_resolution(stack, &resolution) == LS_NOT_FOUND);
    assert(ls_opinions_count(stack) == 1 && ls_opinions_get(stack, 0, &opinion) == LS_OK);
    assert(same(opinion.spec_path, "/World/Box.size") && !opinion.role.length);
    ls_opinions_free(stack);
    assert(ls_opinions_resolution(why, &resolution) == LS_OK);
    assert(resolution.source.kind == LS_SOURCE_SAMPLES && resolution.lower == -0.5 && resolution.upper == 1.5);
    assert(ls_opinions_get(why, 1, &opinion) == LS_NOT_FOUND);
    assert(ls_opinions_get(why, 0, &opinion) == LS_OK);
    assert(same(opinion.identifier, "nav.usda") && same(opinion.role, "contributed"));
    ls_opinions_free(why);
    ls_numeric_view_t view;
    assert(ls_numeric_view(times, &view) == LS_OK && view.scalar_kind == LS_NUMERIC_F64);
    assert(view.element_count == 2 && ((const double *)view.data)[0] == -0.5);
    ls_numeric_free(times);
}

static void inspect_bounds_failures(void)
{
    const char scene[] = "#usda 1.0\ndef Mesh \"Broken\" {}\ndef Cube \"Box\" {}\n";
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    check(ls_stage_open_bytes(TEXT("mixed.usda"), (const uint8_t *)scene, sizeof(scene) - 1,
                              &stage, &error), &error);
    ls_inspection_t *snapshot = NULL;
    uint32_t flags = LS_INSPECT_TRAVERSE | LS_INSPECT_REPORT_BOUNDS_ERRORS;
    assert(ls_stage_inspect(stage, NULL, 0, flags, (ls_time_t){0}, TEXT(""),
                            &snapshot, NULL) == LS_INVALID_ARGUMENT);
    check(ls_stage_inspect(stage, NULL, 0, flags | LS_INSPECT_BOUNDS, (ls_time_t){0},
                           TEXT(""), &snapshot, &error), &error);
    ls_stage_free(stage);

    ls_prim_view_t row;
    assert(ls_inspection_get(snapshot, 0, &row) == LS_OK && !row.world_bounds);
    ls_bounds_error_view_t failure = ls_inspection_bounds_error(snapshot, 0);
    assert(same(failure.code, "bounds.extent") && failure.message.length);
    assert(ls_inspection_get(snapshot, 1, &row) == LS_OK && row.world_bounds);
    assert(!ls_inspection_bounds_error(snapshot, 1).code.length);
    assert(!ls_inspection_bounds_error(snapshot, 2).code.length);
    assert(!ls_inspection_bounds_error(NULL, 0).code.length);
    ls_inspection_free(snapshot);
}

static void author_shading(void)
{
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_layer_t *root = NULL;
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    check(ls_stage_create(TEXT("clay.usda"), &stage, &error), &error);
    check(ls_stage_root_layer(stage, &root, &error), &error);
    check(ls_edit_batch_create(&batch, &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/Plate"), TEXT("Mesh"), &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/Clay"), TEXT("Material"), &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/Clay/Surface"), TEXT("Shader"), &error), &error);
    ls_scalar_t roughness = {.kind = LS_REAL, .real_value = 0.25};
    check(ls_edit_set_shader_input(batch, TEXT("/Clay/Surface.inputs:roughness"),
        TEXT("float"), (ls_time_t){0}, roughness, &error), &error);
    assert(ls_edit_connect_to_source(batch, TEXT("/Clay.outputs:surface"),
        TEXT("/Clay/Surface.outputs:surface"), TEXT("token"), TEXT("typo"), &error) == LS_INVALID_ARGUMENT);
    ls_error_free(error);
    error = NULL;
    check(ls_edit_connect_to_source(batch, TEXT("/Clay.outputs:surface"),
        TEXT("/Clay/Surface.outputs:surface"), TEXT("token"), TEXT("replace"), &error), &error);
    check(ls_edit_bind_material(batch, TEXT("/Plate"), TEXT("/Clay"), TEXT(""), TEXT(""), &error), &error);
    check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
    ls_edit_batch_free(batch);
    ls_receipt_free(receipt);
    ls_layer_free(root);
    ls_shading_trace_t *trace = NULL;
    check(ls_stage_material_terminal(stage, TEXT("/Clay"), TEXT("surface"), NULL, 0, &trace, &error), &error);
    ls_shading_trace_view_t view;
    assert(ls_shading_trace_view(trace, &view) == LS_OK && same(view.shader, "/Clay/Surface"));
    ls_shading_trace_free(trace);
    ls_stage_free(stage);
}

static void composition(const char *filename)
{
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_string_t file = {(const uint8_t *)filename, strlen(filename)};
    check(ls_stage_open_file(file, &stage, &error), &error);
    ls_arcs_t *arcs = NULL;
    ls_variants_t *variants = NULL;
    check(ls_stage_composition_arcs(stage, TEXT("/Placed"), &arcs, &error), &error);
    check(ls_stage_variant_sets(stage, TEXT("/Placed"), &variants, &error), &error);

    ls_arc_view_t branch;
    ls_arc_layer_t site;
    ls_edit_target_t *target = NULL;
    assert(ls_arcs_get(arcs, 2, &branch) == LS_OK && ls_arcs_layer(arcs, 2, 0, &site) == LS_OK);
    ls_arc_target_t key = {branch.kind, branch.site, site.layer.id, site.offset, site.scale};
    check(ls_stage_arc_edit_target(stage, TEXT("/Placed"), key, &target, &error), &error);
    ls_layer_t *layer = NULL;
    check(ls_edit_target_layer(target, &layer, &error), &error);
    assert(ls_layer_id(layer) == site.layer.id);
    ls_bytes_t *mapped = NULL;
    check(ls_stage_map_to_spec_path(stage, target, TEXT("/Placed/Shape.size"), &mapped, &error), &error);
    ls_stage_t *other = NULL;
    check(ls_stage_open_file(file, &other, &error), &error);
    ls_edit_batch_t *batch = NULL;
    check(ls_edit_batch_create(&batch, &error), &error);
    ls_receipt_t *receipt = NULL;
    assert(ls_stage_apply_target(other, target, batch, &receipt, &error) == LS_INVALID_ARGUMENT);
    assert(!receipt && error);
    ls_error_free(error);
    ls_edit_batch_free(batch);
    ls_stage_free(other);
    ls_edit_target_free(target);
    ls_layer_free(layer);
    ls_stage_free(stage);
    assert(same(ls_bytes_view(mapped), "/Asset{style=plain}Shape.size"));
    ls_bytes_free(mapped);

    ls_arc_view_t arc;
    ls_arc_layer_t occurrence;
    assert(ls_arcs_count(arcs) == 3 && ls_arcs_get(arcs, 3, &arc) == LS_NOT_FOUND);
    assert(ls_arcs_get(arcs, 0, &arc) == LS_OK && arc.parent == SIZE_MAX);
    assert(ls_arcs_get(arcs, 1, &arc) == LS_OK && !arc.has_asset && arc.has_author);
    assert(ls_arcs_get(arcs, 2, &arc) == LS_OK && arc.parent == 1 && same(arc.kind, "variants"));
    assert(ls_arcs_layer(arcs, 2, 1, &occurrence) == LS_NOT_FOUND);
    assert(ls_arcs_layer(arcs, 2, 0, &occurrence) == LS_OK);
    assert(occurrence.offset == 10 && occurrence.scale == 2 && occurrence.layer.id == arc.stack.id);
    ls_arcs_free(arcs);

    ls_variant_set_view_t set;
    ls_list_entry_t choice;
    assert(ls_variants_count(variants) == 2 && ls_variants_get(variants, 0, &set) == LS_OK);
    assert(same(set.name, "style") && set.selected && same(set.selection, "plain"));
    assert(ls_list_get(set.choices, 1, &choice) == LS_OK && same(choice.name, "round"));
    assert(ls_variants_get(variants, 1, &set) == LS_OK && !set.selected);
    ls_variants_free(variants);
}

static void shading(const char *filename)
{
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_string_t file = {(const uint8_t *)filename, strlen(filename)};
    check(ls_stage_open_file(file, &stage, &error), &error);
    ls_shading_t *ports = NULL;
    ls_shading_trace_t *trace = NULL;
    ls_string_t preview = TEXT("preview");
    assert(ls_stage_material_terminal(stage, TEXT("/Glaze"), TEXT("surface"),
        NULL, 1, &trace, &error) == LS_INVALID_ARGUMENT);
    assert(!trace);
    ls_error_free(error);
    error = NULL;
    check(ls_stage_material_terminal(stage, TEXT("/Glaze"), TEXT("surface"),
        &preview, 1, &trace, &error), &error);
    ls_shading_trace_view_t result;
    assert(ls_shading_trace_view(trace, &result) == LS_OK);
    check(ls_stage_shading(stage, result.shader, 1, &ports, &error), &error);
    ls_stage_free(stage);

    assert(result.has_context && !result.context.length && result.count == 1);
    ls_list_entry_t row;
    assert(ls_list_get(result.issues, 0, &row) == LS_OK);
    assert(same(row.name, "invalidTarget") && same(row.detail, "/Glaze/Missing.outputs:surface"));
    ls_shading_source_t source;
    assert(ls_shading_trace_source(trace, 1, &source) == LS_NOT_FOUND);
    assert(ls_shading_trace_source(trace, 0, &source) == LS_OK && !source.authored_value);
    assert(ls_list_get(source.chain, 1, &row) == LS_OK && same(row.name, "/Glaze/Graph.outputs:out"));
    ls_shading_trace_free(trace);

    ls_shading_view_t view;
    assert(ls_shading_view(ports, &view) == LS_OK && view.inputs == 3 && view.outputs == 1);
    assert(view.has_id && same(view.id, "UsdPreviewSurface"));
    ls_port_view_t port;
    assert(ls_shading_port(ports, 4, &port) == LS_NOT_FOUND);
    assert(ls_shading_port(ports, 0, &port) == LS_OK && same(port.name, "diffuseColor"));
    assert(ls_list_get(port.connections, 0, &row) == LS_OK && same(row.name, "/Glaze/Graph/Texture.outputs:rgb"));
    ls_shading_free(ports);
}

static void point_instances(const char *filename)
{
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_string_t file = {(const uint8_t *)filename, strlen(filename)};
    check(ls_stage_open_file(file, &stage, &error), &error);
    ls_point_instances_t *rows = NULL;
    ls_time_t now = {0};
    assert(ls_stage_point_instances(stage, TEXT("/Bad"), now, now, 0, &rows, &error) == LS_FAILED);
    assert(!rows && same(ls_error_code(error), "instancer.prototype_index"));
    ls_error_free(error);
    error = NULL;
    ls_bytes_t *mask = NULL;
    check(ls_stage_instance_mask(stage, TEXT("/Rocks"), now, &mask, &error), &error);
    check(ls_stage_point_instances(stage, TEXT("/Rocks"), now, now, 0, &rows, &error), &error);
    ls_stage_free(stage);
    ls_string_t bits = ls_bytes_view(mask);
    assert(bits.length == 3 && bits.data[0] == 1 && bits.data[1] == 0 && bits.data[2] == 1);
    ls_bytes_free(mask);
    ls_point_instances_view_t view;
    assert(ls_point_instances_view(rows, &view) == LS_OK && view.count == 2);
    assert(view.ids[1] == INT64_C(9007199254740993) && view.indices[1] == 2 && view.matrices[28] == 4);
    ls_list_entry_t row;
    assert(ls_list_get(view.prototypes, view.prototype_indices[1], &row) == LS_OK);
    assert(same(row.name, "/Rocks/Pebble"));
    ls_point_instances_free(rows);
}

static void instances(const char *filename)
{
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    ls_string_t file = {(const uint8_t *)filename, strlen(filename)};
    check(ls_stage_open_file(file, &stage, &error), &error);
    ls_prim_status_t status;
    check(ls_stage_prim_status(stage, TEXT("/North"), &status, &error), &error);
    assert(status.instance && !status.instance_proxy);
    check(ls_stage_prim_status(stage, TEXT("/North/Bulb"), &status, &error), &error);
    assert(status.instance_proxy && !status.instance && status.loaded);
    ls_list_t *list = NULL;
    check(ls_stage_traverse(stage, TEXT("Sphere"), LS_INSTANCE_PROXIES, &list, &error), &error);
    assert(ls_list_count(list) == 3);
    ls_list_free(list);
    ls_prototypes_t *groups = NULL;
    check(ls_stage_prototypes(stage, &groups, &error), &error);
    ls_stage_free(stage);
    assert(ls_prototypes_count(groups) == 2);
    const ls_list_t *roots = NULL;
    assert(ls_prototypes_instances(groups, 2, &roots) == LS_NOT_FOUND);
    assert(ls_prototypes_instances(groups, 0, &roots) == LS_OK && ls_list_count(roots) == 2);
    ls_list_entry_t row;
    assert(ls_list_get(roots, 1, &row) == LS_OK && same(row.name, "/North"));
    ls_prototypes_free(groups);
}

static void primvars(const char *filename)
{
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_primvars_t *vars = NULL;
    ls_string_t file = {(const uint8_t *)filename, strlen(filename)};
    ls_string_t path = TEXT("/Root/Group/Mesh");
    check(ls_stage_open_file(file, &stage, &error), &error);
    check(ls_stage_primvars(stage, path, 1, &vars, &error), &error);
    assert(ls_primvars_count(vars) > 1);
    ls_primvars_free(vars);
    ls_layer_t *root = NULL;
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    ls_numeric_t *source = NULL;
    check(ls_stage_root_layer(stage, &root, &error), &error);
    check(ls_edit_batch_create(&batch, &error), &error);
    check(ls_stage_read_numeric(stage, TEXT("/Root/Group/Mesh.primvars:packed"),
                                (ls_time_t){0}, &source, &error), &error);
    ls_primvar_indices_t indices = {NULL, 1};
    assert(ls_edit_set_primvar(batch, path, TEXT("copy"), source, TEXT("vertex"),
                               2, &indices, &error) == LS_INVALID_ARGUMENT);
    ls_error_free(error);
    error = NULL;
    indices.count = 0;
    check(ls_edit_set_primvar(batch, path, TEXT("copy"), source, TEXT("vertex"), 2, &indices, &error), &error);
    ls_numeric_free(source);
    check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
    ls_edit_batch_free(batch);
    ls_receipt_free(receipt);
    ls_layer_free(root);
    check(ls_stage_find_primvar(stage, path, TEXT("copy"), 0, &vars, &error), &error);
    ls_primvar_view_t copy;
    assert(ls_primvars_get(vars, 0, &copy) == LS_OK && copy.indexed && copy.element_size == 2);
    ls_primvars_free(vars);
    check(ls_stage_find_primvar(stage, path, TEXT("primvars:packed"), 0, &vars, &error), &error);
    assert(ls_primvars_count(vars) == 1);
    ls_primvar_view_t row;
    assert(ls_primvars_get(vars, 1, &row) == LS_NOT_FOUND);
    assert(ls_primvars_get(vars, 0, &row) == LS_OK);
    ls_numeric_t *values = NULL;
    assert(ls_stage_flatten_primvar(stage, path, TEXT("invalid"), (ls_time_t){0},
                                    &values, &error) == LS_FAILED);
    assert(!values && same(ls_error_code(error), "primvar.index"));
    ls_error_free(error);
    error = NULL;
    check(ls_stage_flatten_primvar(stage, row.prim, row.name, (ls_time_t){0}, &values, &error), &error);
    ls_stage_free(stage);
    assert(same(row.name, "packed") && same(row.interpolation, "faceVarying"));
    assert(row.indexed && row.element_size == 2 && row.unauthored_values_index == 1);
    ls_primvars_free(vars);
    ls_numeric_view_t view;
    assert(ls_numeric_view(values, &view) == LS_OK && view.scalar_kind == LS_NUMERIC_F32);
    const float expected[] = {50, 60, 10, 20, 30, 40};
    assert(view.element_count == 6 && !memcmp(view.data, expected, sizeof expected));
    ls_numeric_free(values);
}

static void geometry(const char *filename)
{
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_mesh_t *mesh = NULL;
    ls_string_t path = {(const uint8_t *)filename, strlen(filename)};
    check(ls_stage_open_file(path, &stage, &error), &error);
    assert(ls_stage_read_mesh_with_uv_sets(stage, TEXT("/Plate"), (ls_time_t){0},
           NULL, 1, &mesh, &error) == LS_INVALID_ARGUMENT);
    assert(!mesh && error);
    ls_error_free(error);
    error = NULL;
    const ls_string_t names[] = {TEXT("missing"), TEXT("st1"), TEXT("st"), TEXT("st1")};
    check(ls_stage_read_mesh_with_uv_sets(stage, TEXT("/Plate"), (ls_time_t){0},
                                         names, 4, &mesh, &error), &error);
    ls_stage_free(stage);

    ls_mesh_view_t view;
    ls_mesh_channels_t channels;
    ls_mesh_uv_set_t uv;
    ls_mesh_range_t range;
    assert(ls_mesh_view(mesh, &view) == LS_OK && view.vertex_count == 5);
    assert(ls_mesh_channels(mesh, &channels) == LS_OK && channels.range_count == 2);
    assert(channels.uv_set_count == 1 && channels.colors[2] == 0.75f);
    assert(ls_mesh_uv_set(mesh, 0, &uv) == LS_OK && same(uv.name, "st1"));
    assert(ls_mesh_range(mesh, 0, &range) == LS_OK && same(range.subset_path, "/Plate/Paint"));
    assert(range.first == 0 && range.count == 3 && view.triangle_faces[0] == 1);
    assert(ls_mesh_range(mesh, 1, &range) == LS_OK && !range.subset_path.length);
    assert(range.first == 3 && range.count == 3 && view.triangle_faces[1] == 0);
    unsigned hits = 0;
    for (size_t i = 0; i < view.index_count; i++) {
        uint32_t v = view.indices[i];
        if (channels.vertex_points[v] == 2) {
            assert(view.st[2*v] == 1 && uv.values[2*v] == (view.triangle_faces[i/3] ? 2 : 1));
            ++hits;
        }
    }
    assert(hits == 2);
    assert(ls_mesh_uv_set(mesh, 1, &uv) == LS_NOT_FOUND);
    assert(ls_mesh_range(mesh, 2, &range) == LS_NOT_FOUND);
    assert(ls_mesh_range(mesh, 0, NULL) == LS_INVALID_ARGUMENT);
    ls_mesh_free(mesh);
}

static void clip_plan(void)
{
    const char *source =
        "#usda 1.0\n"
        "def \"Model\" (\n"
        "    clips = {\n"
        "        dictionary default = {\n"
        "            asset[] assetPaths = [@./clip.usda@]\n"
        "            string primPath = \"/Clip\"\n"
        "            double2[] active = [(0, 0)]\n"
        "        }\n"
        "    }\n"
        ") {\n"
        "    double height\n"
        "}\n";
    ls_stage_t *stage = NULL;
    ls_error_t *error = NULL;
    check(ls_stage_open_bytes(TEXT("models/root.usda"), (const uint8_t *)source, strlen(source),
                              &stage, &error), &error);
    ls_clips_t *plan = NULL;
    check(ls_stage_prepare_clip_query(stage, TEXT("/Model.height"), (ls_time_t){2, 1}, 1, 64,
                                      &plan, &error), &error);
    ls_stage_free(stage);
    ls_clips_view_t view;
    assert(ls_clips_view(plan, &view) == LS_OK && !view.complete && view.attempts == 1);
    assert(view.unavailable == 1 && view.failures == 0 && view.demands == 1);
    ls_clip_demand_t row;
    assert(ls_clips_unavailable(plan, 0, &row) == LS_OK && same(row.identifier, "models/clip.usda"));
    assert(ls_clips_demand(plan, 0, &row) == LS_OK && same(row.owner, "/Model"));
    assert(ls_clips_demand(plan, 1, &row) == LS_NOT_FOUND);
    ls_clips_free(plan);
}

static void replay_fin(const char *file)
{
    ls_string_t path = {(const uint8_t *)file, strlen(file)};
    ls_stage_t *stage = NULL;
    ls_skinning_t *binding = NULL;
    ls_numeric_t *points = NULL;
    ls_error_t *error = NULL;
    check(ls_stage_open_file(path, &stage, &error), &error);
    check(ls_stage_skinning(stage, TEXT("/Fish/Fin"), &binding, &error), &error);
    check(ls_stage_skel_sample(stage, TEXT("/Fish/Fin"), (ls_time_t){13, 1},
                               LS_SKEL_DEFORMED_POINTS, &points, &error), &error);
    ls_stage_free(stage);
    ls_skinning_view_t skin;
    assert(ls_skinning_view(binding, &skin) == LS_OK);
    assert(same(skin.skeleton, "/Fish/Spine") && same(skin.animation, "/Fish/Swim"));
    assert(skin.element_size == 1 && same(skin.interpolation, "constant"));
    ls_skinning_free(binding);
    ls_numeric_view_t view;
    assert(ls_numeric_view(points, &view) == LS_OK && view.element_count == 3);
    assert(same(view.type_name, "point3f[]") && ((const float *)view.data)[8] == 1.0f);
    ls_numeric_free(points);
}

int main(int argc, char **argv)
{
    assert(argc == 9);
    clip_plan();
    replay_fin(argv[8]);
    validation();
    composition(argv[7]);
    author_shading();
    shading(argv[6]);
    point_instances(argv[5]);
    instances(argv[4]);
    primvars(argv[3]);
    geometry(argv[2]);
    _Static_assert(LS_ABI_VERSION == 0x00010000u, "expected native ABI 1.0");
    assert(ls_abi_version() == LS_ABI_VERSION);
    navigation();
    inspect_bounds_failures();
    property_lists();
    typed_metadata();
    scene_authoring();
    session_stack();
    load_report();
    ls_error_t *error = NULL;
    ls_stage_t *stage = NULL;
    ls_string_t path = {(const uint8_t *)argv[1], strlen(argv[1])};
    check(ls_stage_open_file(path, &stage, &error), &error);
    assert(weight(stage) == 2.5);

    ls_inspection_t *inspection = NULL;
    ls_string_t plate = TEXT("/World/Plate");
    uint32_t is_mesh = 0;
    check(ls_stage_prim_is_a(stage, plate, TEXT("Mesh"), &is_mesh, &error), &error);
    assert(is_mesh);
    assert(ls_stage_inspect(stage, NULL, 1, 0, (ls_time_t){0}, TEXT(""),
                            &inspection, NULL) == LS_INVALID_ARGUMENT);
    assert(ls_stage_inspect(stage, &plate, 1, LS_INSPECT_TRAVERSE, (ls_time_t){0},
                            TEXT(""), &inspection, NULL) == LS_INVALID_ARGUMENT);
    assert(inspection == NULL);
    check(ls_stage_inspect(stage, &plate, 1, 0, (ls_time_t){0}, TEXT(""),
                           &inspection, &error), &error);
    ls_prim_view_t row;
    assert(ls_inspection_get(inspection, 0, &row) == LS_OK && row.is_mesh);
    assert(!row.world_bounds && !row.world_transform);
    ls_inspection_free(inspection);
    check(ls_stage_inspect(stage, NULL, 0, LS_INSPECT_TRAVERSE | LS_INSPECT_TRANSFORM |
                           LS_INSPECT_BOUNDS, (ls_time_t){0}, TEXT(""), &inspection, &error), &error);
    assert(ls_inspection_count(inspection) == 2);
    assert(ls_inspection_get(inspection, 2, &row) == LS_NOT_FOUND);
    assert(ls_inspection_get(inspection, 1, &row) == LS_OK);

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
    ls_mesh_channels_t channels;
    assert(ls_mesh_channels(mesh, &channels) == LS_OK);
    assert(!channels.colors && !channels.uv_set_count && channels.range_count == 1);
    assert(view.index_count == 6);
    assert(view.st && view.st[2] == 1);
    assert(view.triangle_faces[0] == 0 && view.triangle_faces[1] == 0);

    ls_layer_t *root = NULL;
    check(ls_stage_root_layer(stage, &root, &error), &error);
    ls_edit_batch_t *batch = NULL;
    ls_receipt_t *receipt = NULL;
    ls_time_t now = {0};
    for (int retry = 0; retry <= 1; ++retry) {
        check(ls_edit_batch_create(&batch, &error), &error);
        check(ls_edit_set_scalar(batch, TEXT("/World.weight"), now,
              (ls_scalar_t){.kind = LS_REAL, .real_value = 9.5}, &error), &error);
        check(ls_edit_set_scalar(batch, TEXT("/World.counter"), now,
              (ls_scalar_t){.kind = LS_SIGNED, .signed_value = retry ? 6 : INT64_MAX}, &error), &error);
        if (!retry) {
            assert(ls_stage_apply(stage, root, batch, &receipt, &error) == LS_INVALID_ARGUMENT);
            assert(!receipt && same(ls_error_code(error), "value.type"));
            assert(ls_error_edit_index(error) == 1);
            ls_error_free(error);
            error = NULL;
            assert(weight(stage) == 2.5);
        } else {
            check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
        }
        ls_edit_batch_free(batch);
    }
    assert(weight(stage) == 9.5);
    ls_change_impact_t impact;
    check(ls_receipt_impact(receipt, TEXT("/World.weight"), &impact, &error), &error);
    assert(impact.info_only && impact.affected && !impact.resynced && impact.field_count == 1);
    ls_change_t field;
    assert(ls_receipt_change(receipt, impact.first_field, &field) == LS_OK);
    assert(same(field.field, "default") && same(field.path, "/World.weight"));
    check(ls_receipt_impact(receipt, TEXT("/"), &impact, &error), &error);
    assert(!impact.affected && impact.subtree_affected);
    ls_receipt_t *inverse = NULL, *redo = NULL;
    check(ls_stage_undo(stage, receipt, &inverse, &error), &error);
    assert(weight(stage) == 2.5);
    check(ls_stage_undo(stage, inverse, &redo, &error), &error);
    assert(weight(stage) == 9.5);
    ls_receipt_free(receipt);
    ls_receipt_free(inverse);
    ls_receipt_free(redo);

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
    check(ls_edit_batch_create(&batch, &error), &error);
    check(ls_edit_set_numeric(batch, TEXT("/World/Plate.points"), now, points, &error), &error);
    check(ls_edit_set_scalar(batch, TEXT("/World.weight"), (ls_time_t){.value = 10, .kind = LS_TIME_CODE},
          (ls_scalar_t){.kind = LS_REAL, .real_value = 20}, &error), &error);
    check(ls_edit_define_prim(batch, TEXT("/New/Plate"), TEXT("Mesh"), &error), &error);
    check(ls_edit_apply_api(batch, TEXT("/New/Plate"), TEXT("CollectionAPI"), TEXT("draw"), &error), &error);
    check(ls_edit_set_scalar(batch, TEXT("/New/Plate.collection:draw:includeRoot"), now,
          (ls_scalar_t){.kind = LS_BOOL, .unsigned_value = 1}, &error), &error);
    check(ls_edit_set_numeric(batch, TEXT("/New/Plate.points"), now, points, &error), &error);
    ls_numeric_free(points);
    check(ls_stage_apply(stage, root, batch, &receipt, &error), &error);
    ls_receipt_view_t delta;
    assert(ls_receipt_view(receipt, &delta) == LS_OK);
    assert(delta.target == ls_layer_id(root) && delta.written_count == 1);
    assert(delta.written[0] == delta.target && delta.change_count > 0);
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

    assert(ls_stage_apply(second, root, batch, &redo, &error) == LS_INVALID_ARGUMENT);
    assert(same(ls_error_code(error), "layer.outside_stack"));
    ls_error_free(error);
    error = NULL;
    ls_edit_batch_free(batch);
    ls_layer_free(root);
    ls_stage_free(second);
    ls_stage_free(stage);

    /* Output owners continue to hold the data after both stages close. */
    assert(same(row.path, "/World/Plate") && same(row.type_name, "FutureMesh"));
    assert(row.world_transform[15] == 1 && row.world_bounds && row.world_bounds[3] == 1);
    ls_inspection_free(inspection);
    assert(memcmp(bytes.data, "PXR-USDC", 8) == 0);
    assert(view.indices[5] == 3 && view.positions[3] == 1);
    assert(((const float *)original.data)[2] == 0.0f);
    ls_load_report_view_t load;
    ls_change_t change;
    assert(ls_load_report_view(delta.load, &load) == LS_OK);
    assert(ls_receipt_change(receipt, 0, &change) == LS_OK && change.path.length);
    assert(ls_receipt_change(receipt, delta.change_count, &change) == LS_NOT_FOUND);
    ls_receipt_free(receipt);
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

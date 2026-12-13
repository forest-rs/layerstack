/* Copyright 2026 the LayerStack Authors
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */

#ifndef LAYERSTACK_H
#define LAYERSTACK_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Ownership and threading
 *
 * A function returning an opaque handle transfers one ownership reference.
 * Release it with its matching ls_*_free. Free accepts null; use a handle
 * only while it is live. Do not free a handle while a call is using it.
 * Calls sharing a stage are serialized internally. Lists, layers, scalars,
 * exported bytes, meshes and load reports have their own lifetimes. A layer selection
 * can author only in the stage that created it. Use ls_abi_version before
 * calling an independently installed library.
 *
 * Strings are UTF-8, may contain NUL, and do not need a terminator. A
 * nonempty input span must be aligned and readable for its entire length.
 * Output pointers must be aligned and writable. Input spans must not
 * overlap output slots. Borrowed views are immutable and valid until the
 * owning handle is freed. Copy them to keep them beyond that point.
 *
 * Fallible functions can return an owned error through a nonnull error
 * slot. Release it with ls_error_free. A slot does not transfer ownership
 * of anything previously stored in it. On failure a valid output handle
 * slot is cleared. LS_APPLIED_LOAD_FAILED means the edit took effect before
 * a subsequent load failed. On LS_PANIC, discard the affected stage.
 */

typedef uint32_t ls_status_t;
enum {
    LS_OK = 0,
    LS_INVALID_ARGUMENT = 1,
    LS_NOT_FOUND = 2,
    LS_UNSUPPORTED = 3,
    LS_FAILED = 4,
    LS_PANIC = 5,
    LS_APPLIED_LOAD_FAILED = 6
};

enum {
    LS_BOOL = 1,
    LS_SIGNED = 2,
    LS_UNSIGNED = 3,
    LS_REAL = 4,
    LS_STRING = 5,
    LS_TOKEN = 6,
    LS_ASSET = 7
};

enum { LS_TIME_DEFAULT = 0, LS_TIME_CODE = 1 };
enum { LS_USDA = 1, LS_USDC = 2 };

typedef struct ls_stage ls_stage_t;
typedef struct ls_layer ls_layer_t;
typedef struct ls_asset_status ls_asset_status_t;
typedef struct ls_list ls_list_t;
typedef struct ls_value ls_value_t;
typedef struct ls_edit_batch ls_edit_batch_t;
typedef struct ls_bytes ls_bytes_t;
typedef struct ls_mesh ls_mesh_t;
typedef struct ls_error ls_error_t;

typedef struct {
    const uint8_t *data;
    size_t length;
} ls_string_t;

typedef struct {
    double value;
    uint32_t kind;
} ls_time_t;

typedef struct {
    uint32_t kind;
    int64_t signed_value;
    uint64_t unsigned_value;
    double real_value;
    ls_string_t text;
} ls_scalar_t;

typedef struct {
    ls_string_t name;
    ls_string_t detail;
} ls_list_entry_t;

typedef struct {
    const float *positions;
    const float *normals;
    const float *st;
    size_t vertex_count;
    const uint32_t *indices;
    size_t index_count;
    const uint32_t *triangle_faces;
} ls_mesh_view_t;

typedef struct {
    const uint32_t *vertex_points; /* Source USD point number per packed vertex. */
    const float *colors; /* Linear displayColor RGB per vertex or NULL. */
    size_t uv_set_count, range_count;
} ls_mesh_channels_t;

typedef struct {
    ls_string_t name;
    const float *values; /* Two floats per vertex. */
} ls_mesh_uv_set_t;

typedef struct {
    ls_string_t subset_path; /* Empty for faces outside materialBind face subsets. */
    uint32_t first, count; /* Measured in indices, not triangles or bytes. */
} ls_mesh_range_t;

/* ABI 1.0 includes every function in this header. The high 16 bits are
 * the major version and the low 16 bits are the minor version. Check the
 * major version before using an independently installed library. */
#define LS_ABI_VERSION 0x00010000u
uint32_t ls_abi_version(void);

/* Create an empty host-backed stage with a .usda, .usdc or .usd identifier.
 * No filesystem I/O. Persist with ls_stage_export_layer. */
ls_status_t ls_stage_create(ls_string_t identifier, ls_stage_t **out, ls_error_t **error);

/* All inputs borrowed through the call. With zero options these three
 * sources match create/open_file/open_bytes respectively. Only BYTES
 * accepts a nonzero length. Schemas inherit all properties of their base. */
enum { LS_CREATE = 0, LS_FILE = 1, LS_BYTES = 2 };
enum { LS_SESSION = 1, LS_LOAD_NONE = 2 };
typedef struct {
    const ls_string_t *schemas; /* Alternating name, base in dependency order. */
    size_t schema_count; /* Number of pairs. */
    uint32_t flags;
} ls_open_options_t;
ls_status_t ls_stage_open_with_options(uint32_t source, ls_string_t identifier,
    const uint8_t *data, size_t length, ls_open_options_t options,
    ls_stage_t **out, ls_error_t **error);
/* Own the returned selection. LS_NOT_FOUND unless LS_SESSION was set.
 * The anonymous session has no identifier and is omitted by local_layers. */
ls_status_t ls_stage_session_layer(const ls_stage_t *stage, ls_layer_t **out, ls_error_t **error);

/* Zero-based failing edit, or SIZE_MAX when unrelated or unavailable. */
size_t ls_error_edit_index(const ls_error_t *error);
/* Stage-local identifier used by receipts. */
uint64_t ls_layer_id(const ls_layer_t *layer);

/* Opens a filesystem-backed stage with USD schema fallbacks. */
ls_status_t ls_stage_open_file(ls_string_t path, ls_stage_t **out, ls_error_t **error);

/* Opens a host-backed stage and copies the initial source. */
ls_status_t ls_stage_open_bytes(
    ls_string_t identifier,
    const uint8_t *data,
    size_t length,
    ls_stage_t **out,
    ls_error_t **error);

/* Returns an owned selection of the stage's root layer. */
ls_status_t ls_stage_root_layer(const ls_stage_t *stage, ls_layer_t **out, ls_error_t **error);

/* Selects a local layer by its exact storage identifier. */
ls_status_t ls_stage_local_layer(
    const ls_stage_t *stage,
    ls_string_t identifier,
    ls_layer_t **out,
    ls_error_t **error);

/* Takes a snapshot of the stage's default USD traversal. */
ls_status_t ls_stage_prims(const ls_stage_t *stage, ls_list_t **out, ls_error_t **error);

/* These prim lists use entry.name for the absolute path and entry.detail
 * for the composed type name before fallback. Release with ls_list_free. */
/* An empty list or the single resolved default prim (AOUSD Core §7.6.1). */
ls_status_t ls_stage_default_prim(const ls_stage_t *stage,
    ls_list_t **out, ls_error_t **error);
/* Default traversal filtered by typed schema ancestry, including fallback types. */
ls_status_t ls_stage_prims_of_type(const ls_stage_t *stage, ls_string_t schema,
    ls_list_t **out, ls_error_t **error);
/* Zero selects active, loaded, defined, non-abstract prims and stops at
 * native instance roots. OR these flags to change the two filters independently. */
enum {
    LS_INCLUDE_ALL = 1,
    LS_INSTANCE_PROXIES = 2
};
/* Depth first, then filter by schema ancestry. Empty schema disables that filter. */
ls_status_t ls_stage_traverse(const ls_stage_t *stage, ls_string_t schema, uint32_t flags,
    ls_list_t **out, ls_error_t **error);
/* Direct children in composed order, using the same flags. */
ls_status_t ls_stage_children(const ls_stage_t *stage, ls_string_t path, uint32_t flags,
    ls_list_t **out, ls_error_t **error);

typedef struct {
    uint32_t active, loaded, defined, is_abstract, instance, instance_proxy;
} ls_prim_status_t;
ls_status_t ls_stage_prim_status(const ls_stage_t *stage, ls_string_t path,
    ls_prim_status_t *out, ls_error_t **error);

/* Native prototype groups in first-instance traversal order. Group indices
 * are local to the snapshot. These groups exclude point instancers. */
typedef struct ls_prototypes ls_prototypes_t;
ls_status_t ls_stage_prototypes(const ls_stage_t *stage, ls_prototypes_t **out, ls_error_t **error);
size_t ls_prototypes_count(const ls_prototypes_t *groups);
/* Borrow the instance roots of one group (entry.name). The list and paths
 * live until ls_prototypes_free. Do not pass the list to ls_list_free. */
ls_status_t ls_prototypes_instances(const ls_prototypes_t *groups, size_t index, const ls_list_t **out);
void ls_prototypes_free(ls_prototypes_t *groups);

/* Point instancers use authored arrays, independently of native prototypes.
 * Zero flags applies prototype transforms and removes masked instances.
 * Use matching time and base_time unless sampling motion from another time. */
typedef struct ls_point_instances ls_point_instances_t;
enum {
    LS_EXCLUDE_PROTOTYPE_TRANSFORM = 1,
    LS_IGNORE_INSTANCE_MASK = 2
};
typedef struct {
    const ls_list_t *prototypes; /* Relationship paths in order, borrowed. */
    size_t count;
    const double *matrices; /* 16 row-major values per instance, in instancer space. */
    const int64_t *ids; /* Authored IDs, or the source indices when absent. */
    const uint32_t *indices; /* Position in the source arrays before masking. */
    const uint32_t *prototype_indices; /* Position in prototypes. */
} ls_point_instances_view_t;
ls_status_t ls_stage_point_instances(const ls_stage_t *stage, ls_string_t path,
    ls_time_t time, ls_time_t base_time, uint32_t flags,
    ls_point_instances_t **out, ls_error_t **error);
/* The arrays and list borrow from owner. Do not free prototypes separately. */
ls_status_t ls_point_instances_view(const ls_point_instances_t *owner, ls_point_instances_view_t *out);
void ls_point_instances_free(ls_point_instances_t *owner);
/* 1 for visible and 0 for hidden in source order. Empty means all visible.
 * Release the result with ls_bytes_free. */
ls_status_t ls_stage_instance_mask(const ls_stage_t *stage, ls_string_t path,
    ls_time_t time, ls_bytes_t **out, ls_error_t **error);

/* Port and trace snapshots can outlive the stage. All strings and lists
 * borrow from the corresponding snapshot. Never free these lists separately.
 * Metadata entries are (key, value), path lists are (path, empty). */
typedef struct ls_shading ls_shading_t;
typedef struct ls_shading_trace ls_shading_trace_t;
typedef struct {
    ls_string_t id, implementation_source, base_material;
    const ls_list_t *metadata; /* Shader sdrMetadata. */
    size_t inputs, outputs;
    uint32_t has_id; /* Distinguishes an authored empty ID from no ID. */
} ls_shading_view_t;
typedef struct {
    ls_string_t name, type_name; /* Name excludes inputs: or outputs:. */
    const ls_list_t *metadata, *connections, *invalid_connections;
    uint32_t authored;
} ls_port_view_t;
/* Any prim. Pass 0 to include schema ports or 1 for authored ports only. */
ls_status_t ls_stage_shading(const ls_stage_t *stage, ls_string_t path,
    uint32_t authored_only, ls_shading_t **out, ls_error_t **error);
ls_status_t ls_shading_view(const ls_shading_t *owner, ls_shading_view_t *out);
/* Inputs first then outputs, in property order within each group. */
ls_status_t ls_shading_port(const ls_shading_t *owner, size_t index, ls_port_view_t *out);
void ls_shading_free(ls_shading_t *owner);

typedef struct {
    ls_string_t shader, context; /* Terminal only, empty shader if none. */
    const ls_list_t *issues; /* (code, path), including failed contexts. */
    size_t count; /* Successful branches, in connection order. */
    uint32_t has_context; /* 1 with empty context means universal. */
} ls_shading_trace_view_t;
typedef struct {
    const ls_list_t *chain; /* Requested attribute first, producer last. */
    uint32_t authored_value; /* 1 to read a value, 0 for a shader output. */
} ls_shading_source_t;
/* Material path and surface, displacement or volume. Try contexts in order,
 * then universal unless explicitly requested. NULL with zero selects universal. */
ls_status_t ls_stage_material_terminal(const ls_stage_t *stage, ls_string_t path,
    ls_string_t terminal, const ls_string_t *contexts, size_t count,
    ls_shading_trace_t **out, ls_error_t **error);
/* Full input or output property path. Follows connections without evaluating shaders. */
ls_status_t ls_stage_value_sources(const ls_stage_t *stage, ls_string_t path,
    ls_shading_trace_t **out, ls_error_t **error);
ls_status_t ls_shading_trace_view(const ls_shading_trace_t *owner, ls_shading_trace_view_t *out);
ls_status_t ls_shading_trace_source(const ls_shading_trace_t *owner, size_t index, ls_shading_source_t *out);
void ls_shading_trace_free(ls_shading_trace_t *owner);

/* Typed schema ancestry includes fallback prim types.
 * A missing prim returns LS_NOT_FOUND. */
ls_status_t ls_stage_prim_is_a(const ls_stage_t *stage, ls_string_t path,
    ls_string_t schema, uint32_t *out, ls_error_t **error);

typedef struct ls_inspection ls_inspection_t;
#define LS_INSPECT_TRANSFORM 1u
#define LS_INSPECT_BOUNDS 2u
#define LS_INSPECT_MATERIAL 4u
#define LS_INSPECT_TRAVERSE 8u
/* Combine with LS_INSPECT_BOUNDS to keep rows whose bounds cannot be
 * computed. Their world_bounds is null. Query ls_inspection_bounds_error
 * to distinguish a failure from a genuinely empty range. */
#define LS_INSPECT_REPORT_BOUNDS_ERRORS 16u

typedef struct {
    ls_string_t path, type_name; /* Composed path and type before fallback. */
    ls_string_t relationship, target; /* Empty if unbound or not requested. */
    const double *world_transform; /* 16 row-major doubles, translation at 12..14. */
    const double *world_bounds; /* Aligned min xyz then max xyz, null if empty or unavailable. */
    uint32_t is_mesh, resolved; /* Effective Mesh type, target resolves to Material. */
} ls_prim_view_t;

/* Read one stage revision in path order, preserving duplicates. With
 * LS_INSPECT_TRAVERSE, pass NULL and zero to read the default traversal.
 * Combine flags with |. Unrequested arrays are null. Bounds use default
 * purpose and visibility. The purpose string selects the material binding
 * (empty for all-purpose). A missing prim fails the entire batch.
 * The snapshot owns all strings and arrays and can outlive the stage. */
ls_status_t ls_stage_inspect(const ls_stage_t *stage, const ls_string_t *paths,
    size_t count, uint32_t flags, ls_time_t time, ls_string_t purpose,
    ls_inspection_t **out, ls_error_t **error);
size_t ls_inspection_count(const ls_inspection_t *snapshot);
ls_status_t ls_inspection_get(const ls_inspection_t *snapshot, size_t index, ls_prim_view_t *out);
/* Strings borrow the snapshot. Both are empty if no failure was recorded
 * for this index, including a null snapshot or an out-of-range index. */
typedef struct {
    ls_string_t code, message;
} ls_bounds_error_view_t;
ls_bounds_error_view_t ls_inspection_bounds_error(const ls_inspection_t *snapshot, size_t index);
void ls_inspection_free(ls_inspection_t *snapshot);

/* Takes a snapshot of currently unanswered asset requests. */
ls_status_t ls_stage_pending_assets(const ls_stage_t *stage, ls_list_t **out, ls_error_t **error);

/* Local layer identifiers (entry.name), strongest first, for ls_stage_local_layer. */
ls_status_t ls_stage_local_layers(const ls_stage_t *stage, ls_list_t **out, ls_error_t **error);

/* Current dependencies, pending first, then unresolved. All views and prim
 * lists borrow from the status. Absent strings have null data. */
typedef struct {
    ls_string_t identifier, asset_path, anchor_identifier, used_by, reason;
    const ls_list_t *prims; /* entry.name is a composed prim path */
    uint64_t anchor;
    uint32_t unresolved;
} ls_asset_view_t;
ls_status_t ls_stage_asset_status(const ls_stage_t *stage, ls_asset_status_t **out, ls_error_t **error);
size_t ls_asset_status_count(const ls_asset_status_t *status);
ls_status_t ls_asset_status_get(const ls_asset_status_t *status, size_t index, ls_asset_view_t *out);
void ls_asset_status_free(ls_asset_status_t *status);

/* Copies a host-provided resource into storage, or marks it absent. */
ls_status_t ls_stage_supply_asset(
    const ls_stage_t *stage,
    ls_string_t identifier,
    const uint8_t *data,
    size_t length,
    uint32_t present,
    ls_error_t **error);

typedef struct ls_load_report ls_load_report_t;

typedef struct {
    size_t loaded_count, failure_count, read_count, composition_count, diagnostic_count;
    uint32_t has_errors; /* Any asset failure or error diagnostic. */
} ls_load_report_view_t;

typedef struct {
    ls_string_t asset_path, code, message, identifier;
    uint64_t anchor;
    uint32_t has_anchor;
} ls_asset_failure_t;

typedef struct {
    uint64_t layer;
    ls_string_t identifier;
    uint64_t bytes, prims;
    double start_ms, end_ms, own_ms;
    uint32_t has_time;
} ls_layer_read_t;

typedef struct {
    uint64_t layers;
    double start_ms, end_ms;
    uint32_t has_time;
} ls_composition_t;

typedef struct {
    ls_string_t identifier, member, message;
    uint32_t is_error; /* 0 for warning, 1 for error. */
} ls_import_diagnostic_t;

/* Initial import evidence retained by the document, including missing dependencies. */
ls_status_t ls_stage_open_report(
    const ls_stage_t *stage, ls_load_report_t **out, ls_error_t **error);

/* Stage state only. Mute (1) or unmute (0) by root-anchored identifier.
 * Returns an owned report of newly requested assets. */
ls_status_t ls_stage_set_muted(const ls_stage_t *stage, ls_string_t name, uint32_t muted,
    ls_load_report_t **out, ls_error_t **error);
ls_status_t ls_stage_muted_layers(const ls_stage_t *stage, ls_list_t **out, ls_error_t **error);

/* Revisit unresolved dependencies and changed sources. Refuses dirty layers. */
ls_status_t ls_stage_reload(
    const ls_stage_t *stage, ls_load_report_t **out, ls_error_t **error);

/* Loads supplied dependencies and composes accepted layers, reporting rejected
 * dependencies individually. LS_OK means a report was produced: inspect
 * has_errors and failures. Unanswered assets stay pending, not failed.
 * Reports cover this call only and remain valid after subsequent loads or stage
 * disposal. Caller and operation-level errors use status/error and clear out.
 * AOUSD Core section 10.6: unresolved dependencies are composition errors. */
ls_status_t ls_stage_load_supplied(
    const ls_stage_t *stage, ls_load_report_t **out, ls_error_t **error);

/* All strings borrow from the report. Optional identifiers have null data when
 * absent. anchor is meaningful only with has_anchor == 1. Layer IDs are local
 * to the originating stage; rejected reads may name nonresident layers.
 * Times are milliseconds on the host clock, meaningful only with has_time == 1;
 * native stages currently have no clock. Counts remain available without one.
 * Indexed accessors return LS_NOT_FOUND out of range and leave out unchanged. */
ls_status_t ls_load_report_view(const ls_load_report_t *report, ls_load_report_view_t *out);
ls_status_t ls_load_report_loaded(const ls_load_report_t *report, size_t index, uint64_t *out);
ls_status_t ls_load_report_failure(const ls_load_report_t *report, size_t index, ls_asset_failure_t *out);
ls_status_t ls_load_report_read(const ls_load_report_t *report, size_t index, ls_layer_read_t *out);
ls_status_t ls_load_report_composition(const ls_load_report_t *report, size_t index, ls_composition_t *out);
ls_status_t ls_load_report_diagnostic(const ls_load_report_t *report, size_t index, ls_import_diagnostic_t *out);
void ls_load_report_free(ls_load_report_t *report);

/* Value clips use explicit, bounded loading before timed reads. The
 * returned plan is owned. All strings borrow from it. A complete plan
 * can describe a gap. For unavailable rows supply identifier and retry.
 * Default time prepares the untimed introspection query. */
typedef struct ls_clips ls_clips_t;
typedef struct {
    ls_string_t error;
    size_t attempts, demands, unavailable, failures, issues;
    uint32_t complete, exhausted;
} ls_clips_view_t;
typedef struct {
    ls_string_t asset, owner, set_name, role, status, reason, identifier;
    uint64_t anchor;
} ls_clip_demand_t;
typedef struct { ls_string_t owner, set_name, code; } ls_clip_issue_t;
ls_status_t ls_stage_prepare_clip_query(const ls_stage_t *stage, ls_string_t path, ls_time_t time,
    size_t max_loads, size_t max_demands, ls_clips_t **out, ls_error_t **error);
ls_status_t ls_clips_view(const ls_clips_t *owner, ls_clips_view_t *out);
ls_status_t ls_clips_demand(const ls_clips_t *owner, size_t index, ls_clip_demand_t *out);
ls_status_t ls_clips_unavailable(const ls_clips_t *owner, size_t index, ls_clip_demand_t *out);
ls_status_t ls_clips_issue(const ls_clips_t *owner, size_t index, ls_clip_issue_t *out);
ls_status_t ls_clips_failure(const ls_clips_t *owner, size_t index, ls_asset_failure_t *out);
void ls_clips_free(ls_clips_t *owner);

/* The root timing edit sets both endpoints and rates. Rates must be positive. */
typedef struct {
    double start, end, time_codes_per_second, frames_per_second;
    uint32_t has_range;
} ls_timing_t;
ls_status_t ls_stage_timing(const ls_stage_t *stage, ls_timing_t *out, ls_error_t **error);
ls_status_t ls_edit_set_timing(ls_edit_batch_t *batch, double start, double end,
    double time_codes_per_second, double frames_per_second, ls_error_t **error);

/* An owned snapshot in stage time. LS_NOT_FOUND if a spline does not win
 * resolution. The count excludes loop repetitions. Knot values are copies. */
typedef struct ls_spline ls_spline_t;
typedef struct {
    double time, value, pre_value, pre_width, post_width, pre_slope, post_slope;
    uint32_t interpolation, dual; /* 0 block, 1 held, 2 linear, 3 curve. */
} ls_knot_t;
ls_status_t ls_stage_spline(const ls_stage_t *stage, ls_string_t path, ls_spline_t **out, ls_error_t **error);
size_t ls_spline_count(const ls_spline_t *owner);
ls_status_t ls_spline_knot(const ls_spline_t *owner, size_t index, ls_knot_t *out);
/* Flags select the left limit (bit 0) and derivative (bit 1).
 * On success, present == 0 means no value at this time. */
ls_status_t ls_spline_evaluate(const ls_spline_t *owner, double time, uint32_t flags,
    double *out, uint32_t *present, ls_error_t **error);
void ls_spline_free(ls_spline_t *owner);

/* Reads an attribute into an owned scalar snapshot. */
ls_status_t ls_stage_read_scalar(
    const ls_stage_t *stage,
    ls_string_t path,
    ls_time_t time,
    ls_value_t **out,
    ls_error_t **error);

/* Exports the selected layer to owned USDA or USDC bytes. */
ls_status_t ls_stage_export_layer(
    const ls_stage_t *stage,
    const ls_layer_t *layer,
    uint32_t format,
    ls_bytes_t **out,
    ls_error_t **error);

/* Builds an owned renderer-ready mesh snapshot. */
ls_status_t ls_stage_read_mesh(
    const ls_stage_t *stage,
    ls_string_t path,
    ls_time_t time,
    ls_mesh_t **out,
    ls_error_t **error);

/* As above, also drawing the named UV primvars (e.g. "st1"). Names omit
 * "primvars:". Missing, unreadable and duplicate sets are skipped. "st"
 * stays in the base view. UV seams can split vertices, so use the indices
 * and source point numbers from the same snapshot. */
ls_status_t ls_stage_read_mesh_with_uv_sets(
    const ls_stage_t *stage, ls_string_t path, ls_time_t time,
    const ls_string_t *names, size_t count, ls_mesh_t **out, ls_error_t **error);

/* Returns the number of entries in an owned list. */
size_t ls_list_count(const ls_list_t *list);

/* Reads a list entry. Both strings are valid until the list is freed. */
ls_status_t ls_list_get(const ls_list_t *list, size_t index, ls_list_entry_t *out);

/* Metadata values are detached snapshots. Scalar constructors take the USD
 * storage type (bool, uchar, int, uint, int64, uint64, float, double, timecode,
 * duration, string, token, asset). Dictionaries copy their entries, rejecting
 * duplicate keys and nesting deeper than 32 dictionaries. */
typedef struct {
    ls_string_t key;
    const ls_value_t *value;
} ls_dictionary_entry_t;

ls_status_t ls_value_scalar(ls_string_t type, ls_scalar_t value,
    ls_value_t **out, ls_error_t **error);
ls_status_t ls_value_dictionary(const ls_dictionary_entry_t *entries, size_t count,
    ls_value_t **out, ls_error_t **error);

/* Borrowed keys and child values live until the parent is freed. Do not free
 * a child. Scalar values have zero entries. Out-of-range returns LS_NOT_FOUND. */
size_t ls_value_entry_count(const ls_value_t *value);
ls_status_t ls_value_entry(const ls_value_t *value, size_t index, ls_dictionary_entry_t *out);

/* Composed prim or property metadata. Empty key_path selects the whole field,
 * otherwise use a colon-separated dictionary path. LS_OK with *out == NULL
 * means no value. Unsupported values fail instead of omitting entries. */
ls_status_t ls_stage_metadata(const ls_stage_t *stage, ls_string_t path, ls_string_t field,
    ls_string_t key_path, ls_value_t **out, ls_error_t **error);

/* Copies the value into the batch. NULL clears the local field or key.
 * Key edits preserve sibling opinions in the edit target. */
ls_status_t ls_edit_metadata(ls_edit_batch_t *batch, ls_string_t path, ls_string_t field,
    ls_string_t key_path, const ls_value_t *value, ls_error_t **error);

/* Borrows the USD type name, or "dictionary" for a dictionary. */
ls_string_t ls_value_type(const ls_value_t *value);

/* Borrows the scalar's payload until the value is freed. Dictionaries return LS_UNSUPPORTED. */
ls_status_t ls_value_get(const ls_value_t *value, ls_scalar_t *out);

/* Borrows the layer's source identifier. */
ls_string_t ls_layer_identifier(const ls_layer_t *layer);

/* Borrows exported bytes. The view is valid until its owner is freed. */
ls_string_t ls_bytes_view(const ls_bytes_t *bytes);

/* Borrows packed mesh data. The views remain valid until the mesh is freed. */
ls_status_t ls_mesh_view(const ls_mesh_t *mesh, ls_mesh_view_t *out);
ls_status_t ls_mesh_channels(const ls_mesh_t *mesh, ls_mesh_channels_t *out);
/* The indexed views return LS_NOT_FOUND past the corresponding channel count.
 * UV sets follow request order. Ranges follow subset order, then the remaining
 * faces. Empty ranges are included. All views borrow from the mesh. */
ls_status_t ls_mesh_uv_set(const ls_mesh_t *mesh, size_t index, ls_mesh_uv_set_t *out);
ls_status_t ls_mesh_range(const ls_mesh_t *mesh, size_t index, ls_mesh_range_t *out);

/* Borrows the error's stable symbolic code. */
ls_string_t ls_error_code(const ls_error_t *error);

/* Borrows the error's human-readable message. */
ls_string_t ls_error_message(const ls_error_t *error);

/* Frees an owned stage handle. Null is accepted. */
void ls_stage_free(ls_stage_t *value);

/* Frees an owned layer handle. Null is accepted. */
void ls_layer_free(ls_layer_t *value);

/* Frees an owned list handle. Null is accepted. */
void ls_list_free(ls_list_t *value);

/* Frees an owned value handle. Null is accepted. */
void ls_value_free(ls_value_t *value);

/* Frees an owned mesh handle. Null is accepted. */
void ls_mesh_free(ls_mesh_t *value);

/* Frees an owned bytes handle. Null is accepted. */
void ls_bytes_free(ls_bytes_t *value);

/* Frees an owned error handle. Null is accepted. */
void ls_error_free(ls_error_t *value);

/* Schema snapshots and the value sources they describe. */
enum {
    LS_SCHEMA_UNKNOWN = 0,
    LS_SCHEMA_CONCRETE = 1,
    LS_SCHEMA_ABSTRACT = 2,
    LS_SCHEMA_SINGLE_APPLY = 3,
    LS_SCHEMA_MULTIPLE_APPLY = 4
};

enum { LS_PROPERTY_ATTRIBUTE = 1, LS_PROPERTY_RELATIONSHIP = 2 };
enum {
    LS_PROPERTY_AUTHORED = 1,
    LS_PROPERTY_SCHEMA_DEFINED = 2,
    LS_PROPERTY_CUSTOM = 4,
    LS_PROPERTY_UNIFORM = 8,
    LS_PROPERTY_HAS_FALLBACK = 16
};

enum {
    LS_SOURCE_NONE = 0,
    LS_SOURCE_FALLBACK = 1,
    LS_SOURCE_DEFAULT = 2,
    LS_SOURCE_SAMPLES = 3,
    LS_SOURCE_SPLINE = 4,
    LS_SOURCE_CLIPS = 5
};

typedef struct ls_schema ls_schema_t;

typedef struct {
    ls_string_t type_name;
    ls_string_t schema_type;
    uint32_t kind;
    size_t ancestry_count;
    size_t applied_count;
    size_t property_count;
} ls_schema_view_t;

typedef struct {
    ls_string_t name;
    ls_string_t type_name;
    uint32_t kind;
    uint32_t flags;
} ls_property_info_t;

typedef struct {
    uint32_t kind;
    uint32_t has_value;
    uint32_t seeded_by_fallback;
} ls_value_source_t;

/* Composition arcs and variants. Strings and choice lists borrow from their
 * snapshot, which can outlive the stage. Never free the choice lists separately. */
typedef struct ls_arcs ls_arcs_t;
typedef struct ls_variants ls_variants_t;
typedef struct {
    uint64_t id; /* Local to the source document. */
    ls_string_t identifier; /* Empty if unknown. */
} ls_layer_identity_t;
typedef struct {
    ls_string_t kind, site;
    ls_layer_identity_t stack, author; /* Stack root and optional author. */
    ls_string_t asset_path;
    size_t parent, layers; /* Parent row or SIZE_MAX, then layer count. */
    uint32_t implied, has_asset, has_author;
} ls_arc_view_t;
typedef struct {
    ls_layer_identity_t layer;
    double offset, scale; /* stage_time = layer_time * scale + offset */
} ls_arc_layer_t;
/* Strongest first. The authored asset and author identify a surviving
 * reference or payload. Internal arcs have no asset path. */
ls_status_t ls_stage_composition_arcs(const ls_stage_t *stage, ls_string_t path,
    ls_arcs_t **out, ls_error_t **error);
size_t ls_arcs_count(const ls_arcs_t *owner);
ls_status_t ls_arcs_get(const ls_arcs_t *owner, size_t index, ls_arc_view_t *out);
ls_status_t ls_arcs_layer(const ls_arcs_t *owner, size_t index, size_t layer, ls_arc_layer_t *out);
void ls_arcs_free(ls_arcs_t *owner);

typedef struct {
    ls_string_t name, selection;
    const ls_list_t *choices; /* Each entry name is one variant. */
    uint32_t selected;
} ls_variant_set_view_t;
ls_status_t ls_stage_variant_sets(const ls_stage_t *stage, ls_string_t path,
    ls_variants_t **out, ls_error_t **error);
size_t ls_variants_count(const ls_variants_t *owner);
ls_status_t ls_variants_get(const ls_variants_t *owner, size_t index, ls_variant_set_view_t *out);
void ls_variants_free(ls_variants_t *owner);

/* Validation. Zeroed options select all rules at default time on the stage.
 * Whole-stage package validators can read files through stage storage.
 * A prim or subtree run skips package validators. Release the validator
 * catalog with ls_list_free and the report with ls_validation_free. */
typedef struct ls_validation ls_validation_t;

/* Borrowed inputs for one run. */
typedef struct {
    const ls_string_t *names; /* Validator identifiers or short names. */
    size_t name_count; /*Number of names. */
    const ls_string_t *keywords; /* Select rules matching any keyword. */
    size_t keyword_count; /*Number of keywords. */
    const ls_time_t *times; /* Requested times, empty selects default time. */
    size_t time_count; /*Number of requested times. */
    ls_string_t prim; /*Scope root, empty selects the whole stage. */
    uint32_t subtree; /*Include descendants of that prim. */
} ls_validation_options_t;

/* A composed location and its authored origin when known. */
typedef struct {
    ls_string_t path; /*Prim or property path, empty for a stage or layer site. */
    ls_layer_identity_t layer; /*Source layer, meaningful when has_layer is set. */
    ls_string_t spec; /*Authored spec path if known. */
    uint32_t has_layer; /*Whether a source layer is known. */
} ls_validation_site_t;

/* Run summary. All lists and strings borrow from the validation owner. */
typedef struct {
    const ls_list_t *rules; /* Selected validators in execution order. */
    size_t problem_count; /*Number of scene findings. */
    size_t failure_count; /*Number of incomplete checks. */
    uint32_t valid; /*All checks completed without error findings. */
    size_t prims; /*Prims visited. */
    size_t rule_invocations; /*Rule invocations. */
    size_t custom_invocations; /*Custom callback invocations. */
    size_t property_specs; /*Property declarations examined. */
    size_t token_values; /*Token values checked. */
    size_t mesh_time_evaluations; /*Mesh topology evaluations. */
    size_t subset_families; /*Subset families checked. */
    size_t connections; /*Connection targets examined. */
} ls_validation_view_t;

/* A scene finding at one site. */
typedef struct {
    ls_string_t rule; /*Validator identifier. */
    ls_string_t code; /*Problem code. */
    ls_string_t severity; /*error, warning or info. */
    ls_string_t message; /*Human-readable finding. */
    ls_validation_site_t site; /*Primary location. */
    size_t related_count; /*Number of related locations. */
    ls_time_t time; /*Sample time when known, default otherwise. */
    const ls_list_t *fixers; /* Available fixer names and descriptions. */
} ls_validation_problem_t;

/* An incomplete check, separate from scene findings. */
typedef struct {
    ls_string_t rule; /*Validator identifier. */
    ls_string_t code; /*Failure code. */
    ls_string_t message; /*Reason the check failed. */
} ls_validation_failure_t;

ls_status_t ls_stage_validators(const ls_stage_t *stage, ls_list_t **out, ls_error_t **error);
ls_status_t ls_stage_validate(const ls_stage_t *stage, ls_validation_options_t options,
    ls_validation_t **out, ls_error_t **error);
ls_status_t ls_validation_view(const ls_validation_t *report, ls_validation_view_t *out);
ls_status_t ls_validation_problem(const ls_validation_t *report, size_t index, ls_validation_problem_t *out);
ls_status_t ls_validation_related(const ls_validation_t *report, size_t index, size_t related, ls_validation_site_t *out);
ls_status_t ls_validation_failure(const ls_validation_t *report, size_t index, ls_validation_failure_t *out);
void ls_validation_free(ls_validation_t *owner);

/* Detached, strongest-first snapshots. Each string borrows from the owner.
 * Repeated visits to a spec retain each occurrence and its composed offset.
 * stage_time = layer_time * scale + offset. Layer IDs are local to a document. */
typedef struct ls_opinions ls_opinions_t;
typedef struct {
    uint64_t layer;
    ls_string_t identifier, spec_path, arc; /* Empty identifier or arc if unavailable. */
    ls_string_t role, detail; /* Empty on raw stacks. See below for explanations. */
    double offset, scale;
} ls_opinion_view_t;
typedef struct {
    ls_value_source_t source;
    double lower, upper; /* Stage times for LS_SOURCE_SAMPLES only. */
} ls_resolution_t;
/* Prim or property path. A schema-only property has an empty stack. */
ls_status_t ls_stage_spec_stack(const ls_stage_t *stage, ls_string_t path,
    ls_opinions_t **out, ls_error_t **error);
/* Attribute value resolution. Only consulted opinions appear, with role
 * contributed, block or ignored. Detail names the contribution or cause.
 * This does not copy the value's payload into the snapshot. */
ls_status_t ls_stage_explain_attribute(const ls_stage_t *stage, ls_string_t path,
    ls_time_t time, ls_opinions_t **out, ls_error_t **error);
size_t ls_opinions_count(const ls_opinions_t *owner);
ls_status_t ls_opinions_get(const ls_opinions_t *owner, size_t index, ls_opinion_view_t *out);
/* Returns LS_NOT_FOUND for a raw spec stack. */
ls_status_t ls_opinions_resolution(const ls_opinions_t *owner, ls_resolution_t *out);
void ls_opinions_free(ls_opinions_t *owner);

/* Lists registered schemas by name and kind. */
ls_status_t ls_stage_schemas(const ls_stage_t *stage, ls_list_t **out, ls_error_t **error);

/* Snapshots a registered schema definition. Multiple-apply properties retain their instance placeholders. */
ls_status_t ls_stage_schema_definition(
    const ls_stage_t *stage,
    ls_string_t name,
    ls_schema_t **out,
    ls_error_t **error);

/* Snapshots a prim's composed schema identity, applied APIs, and properties. */
ls_status_t ls_stage_inspect_schema(
    const ls_stage_t *stage,
    ls_string_t path,
    ls_schema_t **out,
    ls_error_t **error);

/* Borrows a schema snapshot's header. */
ls_status_t ls_schema_view(const ls_schema_t *schema, ls_schema_view_t *out);

/* Borrows a typed ancestor name from the snapshot. */
ls_status_t ls_schema_ancestor(const ls_schema_t *schema, size_t index, ls_string_t *out);

/* Borrows an applied schema name and its optional instance from the snapshot. */
ls_status_t ls_schema_applied(const ls_schema_t *schema, size_t index, ls_list_entry_t *out);

/* Borrows a property declaration from the snapshot. */
ls_status_t ls_schema_property(const ls_schema_t *schema, size_t index, ls_property_info_t *out);

/* Explains whether an attribute has a value and how composition found it. */
ls_status_t ls_stage_value_source(
    const ls_stage_t *stage,
    ls_string_t path,
    ls_time_t time,
    ls_value_source_t *out,
    ls_error_t **error);

/* Snapshots a relationship's composed targets in list order. */
ls_status_t ls_stage_relationship_targets(
    const ls_stage_t *stage,
    ls_string_t path,
    ls_list_t **out,
    ls_error_t **error);

/* Frees an owned schema snapshot. Null is accepted. */
/* LS_PROPERTY_ATTRIBUTE, LS_PROPERTY_RELATIONSHIP or zero for no property. */
ls_status_t ls_stage_property_kind(const ls_stage_t *stage, ls_string_t path,
    uint32_t *out, ls_error_t **error);
/* Each list entry's name is a target path. Release with ls_list_free. */
/* Composed attribute connection paths in list order. */
ls_status_t ls_stage_attribute_connections(const ls_stage_t *stage, ls_string_t path,
    ls_list_t **out, ls_error_t **error);
/* Composed relationship targets after relationship forwarding. */
ls_status_t ls_stage_forwarded_targets(const ls_stage_t *stage, ls_string_t path,
    ls_list_t **out, ls_error_t **error);
void ls_schema_free(ls_schema_t *schema);

/*
 * Packed numeric values use native byte order. Matrices are row-major,
 * quaternions store imaginary components first (i, j, k, real), and
 * half-precision scalars retain their IEEE binary16 bits. Boolean input
 * bytes must be zero or one. The type name retains the USD role and the
 * array suffix even when an array is empty.
 */
enum ls_numeric_kind {
    LS_NUMERIC_BOOL = 1,
    LS_NUMERIC_U8 = 2,
    LS_NUMERIC_I32 = 3,
    LS_NUMERIC_U32 = 4,
    LS_NUMERIC_I64 = 5,
    LS_NUMERIC_U64 = 6,
    LS_NUMERIC_HALF_BITS = 7,
    LS_NUMERIC_F32 = 8,
    LS_NUMERIC_F64 = 9
};

typedef struct ls_numeric ls_numeric_t;

/* Release the double[] snapshot with ls_numeric_free, including empty results. */
/* Ascending composed sample times as an owned double array. */
ls_status_t ls_stage_time_samples(const ls_stage_t *stage, ls_string_t path,
    ls_numeric_t **out, ls_error_t **error);

typedef struct {
    ls_string_t type_name;
    const void *data;
    size_t element_count;
    size_t components;
    size_t dimension0;
    size_t dimension1;
    uint32_t scalar_kind;
    uint32_t is_array;
} ls_numeric_view_t;

/* Copies scalar_count packed scalars into an owned value. */
ls_status_t ls_numeric_create(
    ls_string_t type_name,
    uint32_t scalar_kind,
    const void *data,
    size_t scalar_count,
    ls_numeric_t **out,
    ls_error_t **error);

/* Reads a composed numeric value, sharing native array storage when available. */
ls_status_t ls_stage_read_numeric(
    const ls_stage_t *stage,
    ls_string_t path,
    ls_time_t time,
    ls_numeric_t **out,
    ls_error_t **error);

/* The view borrows element_count * components scalars from the numeric owner. */
ls_status_t ls_numeric_view(const ls_numeric_t *value, ls_numeric_view_t *out);

void ls_numeric_free(ls_numeric_t *value);

/* Skeletal reads. All outputs are independent owned snapshots. Lists
 * contain (joint, parent joint or empty), (shape, target path), or
 * (token, empty) respectively. Binding names borrow from ls_skinning_t.
 * The palette addresses joint indices in binding order. USD row vectors
 * multiply geom_bind_transform first. Shape offsets precede skinning. */
typedef struct ls_skinning ls_skinning_t;
typedef struct {
    ls_string_t skeleton, animation, method, interpolation;
    size_t element_size;
} ls_skinning_view_t;
ls_status_t ls_stage_skinning(const ls_stage_t *stage, ls_string_t path, ls_skinning_t **out, ls_error_t **error);
ls_status_t ls_skinning_view(const ls_skinning_t *owner, ls_skinning_view_t *out);
void ls_skinning_free(ls_skinning_t *owner);
ls_status_t ls_stage_joints(const ls_stage_t *stage, ls_string_t path, ls_list_t **out, ls_error_t **error);
ls_status_t ls_stage_blend_shapes(const ls_stage_t *stage, ls_string_t path, ls_list_t **out, ls_error_t **error);
ls_status_t ls_stage_read_tokens(const ls_stage_t *stage, ls_string_t path, ls_time_t time, ls_list_t **out, ls_error_t **error);
ls_status_t ls_edit_set_tokens(ls_edit_batch_t *batch, ls_string_t path, ls_time_t time,
    const ls_string_t *values, size_t count, ls_error_t **error);
enum ls_skel_field {
    LS_SKEL_DEFORMED_POINTS = 0, /* Points after blend shapes and skinning, in skeleton space. */
    LS_SKEL_DEFORMED_NORMALS = 1, /* Normals after blend shapes and skinning. */
    LS_SKEL_BLEND_SHAPED_POINTS = 2, /* Geometry-space points before skinning. */
    LS_SKEL_BLEND_SHAPED_NORMALS = 3, /* Geometry-space normals before skinning. */
    LS_SKEL_BLEND_SHAPE_WEIGHTS = 4, /* Weights in the geometry binding's shape order. */
    LS_SKEL_SKINNING_TRANSFORMS = 5, /* Joint palette in binding order, including any joint remapping. */
    LS_SKEL_GEOM_BIND_TRANSFORM = 6, /* Geometry bind matrix, one row-major matrix4d. */
    LS_SKEL_JOINT_INDICES = 7, /* Flattened joint indices in binding order. */
    LS_SKEL_JOINT_WEIGHTS = 8, /* Flattened skinning weights, unnormalized. */
    LS_SKEL_LOCAL_TRANSFORMS = 9, /* Joint transforms relative to parents, on a Skeleton prim. */
    LS_SKEL_SKELETON_TRANSFORMS = 10, /* Joint transforms in skeleton space, on a Skeleton prim. */
    LS_SKEL_REST_TRANSFORMS = 11, /* Local rest transforms on a Skeleton prim. */
};
ls_status_t ls_stage_skel_sample(const ls_stage_t *stage, ls_string_t path, ls_time_t time,
    uint32_t field, ls_numeric_t **out, ls_error_t **error);

/* Primvar declarations. The snapshot survives stage edits and disposal.
 * All four strings borrow from it. prim names the declaring prim, including
 * when a constant primvar was inherited. name omits the "primvars:" prefix. */
typedef struct ls_primvars ls_primvars_t;
typedef struct {
    ls_string_t prim, name, type_name, interpolation;
    int32_t element_size, unauthored_values_index; /* Defaults to 1 and -1. */
    uint32_t indexed, id_target, might_be_time_varying;
} ls_primvar_view_t;

/* inherited = 0 for local declarations, 1 for FindPrimvarsWithInheritance.
 * Named lookup accepts either spelling of the name and returns zero or one
 * rows. FindPrimvarWithInheritance can also find an unauthored local
 * declaration when no value is inherited. */
ls_status_t ls_stage_primvars(const ls_stage_t *stage, ls_string_t path,
    uint32_t inherited, ls_primvars_t **out, ls_error_t **error);
ls_status_t ls_stage_find_primvar(const ls_stage_t *stage, ls_string_t path,
    ls_string_t name, uint32_t inherited, ls_primvars_t **out, ls_error_t **error);
size_t ls_primvars_count(const ls_primvars_t *vars);
ls_status_t ls_primvars_get(const ls_primvars_t *vars, size_t index, ls_primvar_view_t *out);
void ls_primvars_free(ls_primvars_t *vars);

/* Sample on the declaring prim and expand indices in element_size groups.
 * Release with ls_numeric_free. Returns LS_NOT_FOUND for missing values and
 * LS_UNSUPPORTED for types without numeric storage. For the raw values and
 * indices, read the attribute and its :indices sidecar with ls_stage_read_numeric. */
ls_status_t ls_stage_flatten_primvar(const ls_stage_t *stage, ls_string_t prim,
    ls_string_t name, ls_time_t time, ls_numeric_t **out, ls_error_t **error);

/* Each append needs exclusive access to the batch. Arguments are copied
 * or retained before return. Failed appends leave the prior batch intact.
 * A completed batch may be reused and freed independently of receipts. */
typedef struct ls_receipt ls_receipt_t;

/* Owned snapshot in strongest-first authored order. Entry text borrows
 * from the snapshot. The edit copies all entries, including offsets.
 * Parent time = scale * local time + offset. Requires a direct local target. */
typedef struct ls_sublayers ls_sublayers_t;
typedef struct { ls_string_t asset; double offset, scale; } ls_sublayer_t;
ls_status_t ls_stage_sublayers(const ls_stage_t *stage, const ls_layer_t *layer,
    ls_sublayers_t **out, ls_error_t **error);
size_t ls_sublayers_count(const ls_sublayers_t *owner);
ls_status_t ls_sublayers_get(const ls_sublayers_t *owner, size_t index, ls_sublayer_t *out);
void ls_sublayers_free(ls_sublayers_t *owner);
ls_status_t ls_edit_set_sublayers(ls_edit_batch_t *batch, const ls_sublayer_t *entries,
    size_t count, ls_error_t **error);

ls_status_t ls_edit_batch_create(ls_edit_batch_t **out, ls_error_t **error);
void ls_edit_batch_free(ls_edit_batch_t *batch);
/* Empty schema defines an untyped prim. */
ls_status_t ls_edit_define_prim(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t schema, ls_error_t **error);
/* Stage state only. 0 unloads, 1 loads with descendants, 2 loads without.
 * Returns an owned report. Refused prim paths leave the rule unchanged. */
ls_status_t ls_stage_set_payload_loaded(const ls_stage_t *stage, ls_string_t path, uint32_t mode,
    ls_load_report_t **out, ls_error_t **error);

/* Edits copy their inputs. An empty asset selects an internal arc. Use a
 * positive scale. For removal, match the authored path, target and offset. */
typedef struct {
    ls_string_t asset, source;
    double offset, scale;
    uint32_t payload; /* 0 reference, 1 payload */
    uint32_t action; /* list position for add, 4 for remove */
} ls_arc_edit_t;
ls_status_t ls_edit_arc(ls_edit_batch_t *batch, ls_string_t path, ls_arc_edit_t arc, ls_error_t **error);
ls_status_t ls_edit_clear_arcs(ls_edit_batch_t *batch, ls_string_t path, uint32_t payload, ls_error_t **error);
/* 0 false, 1 true, 2 clear the local opinion. */
ls_status_t ls_edit_set_active(ls_edit_batch_t *batch, ls_string_t path, uint32_t value, ls_error_t **error);
ls_status_t ls_edit_set_instanceable(ls_edit_batch_t *batch, ls_string_t path, uint32_t value, ls_error_t **error);
/* Create an unselected variant, remove a full applied schema name, or
 * declare a relationship at a property path without editing targets. */
ls_status_t ls_edit_add_variant(ls_edit_batch_t *batch, ls_string_t path, ls_string_t set, ls_string_t name, ls_error_t **error);
ls_status_t ls_edit_remove_api(ls_edit_batch_t *batch, ls_string_t path, ls_string_t name, ls_error_t **error);
ls_status_t ls_edit_create_relationship(ls_edit_batch_t *batch, ls_string_t path, uint32_t custom, ls_error_t **error);

/* Add the reference at the back of the prepend list.
 * Use an empty target for the asset's default prim.
 * Translate sets the unsuffixed op, appending it when absent. The final
 * three calls require a direct root layer target. Supply an absolute root prim path,
 * a Y or Z token and a positive number of meters per scene unit. */
ls_status_t ls_edit_add_reference(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t asset, ls_string_t target, ls_error_t **error);
ls_status_t ls_edit_translate(ls_edit_batch_t *batch, ls_string_t path,
    ls_time_t time, double x, double y, double z, ls_error_t **error);
ls_status_t ls_edit_set_default_prim(ls_edit_batch_t *batch, ls_string_t path, ls_error_t **error);
ls_status_t ls_edit_set_up_axis(ls_edit_batch_t *batch, ls_string_t axis, ls_error_t **error);
ls_status_t ls_edit_set_meters_per_unit(ls_edit_batch_t *batch, double meters, ls_error_t **error);

/* External payloads use the same position and target rules as references.
 * An empty variant clears the local selection, allowing weaker opinions
 * to show through. */
ls_status_t ls_edit_add_payload(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t asset, ls_string_t target, ls_error_t **error);
ls_status_t ls_edit_set_variant_selection(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t set, ls_string_t variant, ls_error_t **error);

/* Empty instance for single-apply APIs. */
ls_status_t ls_edit_apply_api(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t schema, ls_string_t instance, ls_error_t **error);
ls_status_t ls_edit_create_attribute(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t type_name, uint32_t uniform, uint32_t custom, ls_error_t **error);
/* List positions match UsdListPosition. Zero is the default for AddTarget
 * and AddConnection. A source or target is a stage path, even when editing
 * through a reference. Use a relationship for targets and a declared
 * attribute for connections. Empty explicit lists hide weaker opinions.
 * Clearing a list erases the local opinion and keeps the property spec. */
enum {
    LS_BACK_OF_PREPEND = 0, LS_FRONT_OF_PREPEND = 1,
    LS_FRONT_OF_APPEND = 2, LS_BACK_OF_APPEND = 3
};
ls_status_t ls_edit_set_targets(ls_edit_batch_t *batch, ls_string_t path,
    const ls_string_t *items, size_t count, ls_error_t **error);
ls_status_t ls_edit_add_target(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t item, uint32_t position, ls_error_t **error);
ls_status_t ls_edit_remove_target(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t item, ls_error_t **error);
ls_status_t ls_edit_clear_targets(ls_edit_batch_t *batch, ls_string_t path,
    ls_error_t **error);
ls_status_t ls_edit_set_connections(ls_edit_batch_t *batch, ls_string_t path,
    const ls_string_t *items, size_t count, ls_error_t **error);
ls_status_t ls_edit_add_connection(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t item, uint32_t position, ls_error_t **error);
ls_status_t ls_edit_remove_connection(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t item, ls_error_t **error);
ls_status_t ls_edit_clear_connections(ls_edit_batch_t *batch, ls_string_t path,
    ls_error_t **error);

/* Remove the local default or one sample at stage time. */
ls_status_t ls_edit_clear_value(ls_edit_batch_t *batch, ls_string_t path, ls_time_t time, ls_error_t **error);
/* Remove the local default, time samples and spline, revealing weaker opinions. */
ls_status_t ls_edit_clear_attribute(ls_edit_batch_t *batch, ls_string_t path, ls_error_t **error);
/* Replace local values and animation with a value block. */
ls_status_t ls_edit_block_value(ls_edit_batch_t *batch, ls_string_t path, ls_error_t **error);
/* Suppress weaker animation while allowing a weaker static default. */
ls_status_t ls_edit_block_animation(ls_edit_batch_t *batch, ls_string_t path, ls_error_t **error);

ls_status_t ls_edit_set_scalar(ls_edit_batch_t *batch, ls_string_t path,
    ls_time_t time, ls_scalar_t value, ls_error_t **error);
ls_status_t ls_edit_set_numeric(ls_edit_batch_t *batch, ls_string_t path,
    ls_time_t time, const ls_numeric_t *value, ls_error_t **error);

/* Write a numeric primvar default on the prim at path. The value supplies
 * its USD type. Use element_size = 1 for ordinary values. A null indices
 * descriptor blocks weaker indexing on arrays. A non-null descriptor with
 * count = 0 authors an empty index array. The batch copies index data. */
typedef struct {
    const int32_t *data;
    size_t count;
} ls_primvar_indices_t;
ls_status_t ls_edit_set_primvar(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t name, const ls_numeric_t *value, ls_string_t interpolation,
    int32_t element_size, const ls_primvar_indices_t *indices, ls_error_t **error);

/* Direct binding on a prim. Empty purpose means all-purpose. Strength is
 * empty for fallback, strongerThanDescendants or weakerThanDescendants.
 * Binding also applies MaterialBindingAPI. Unbinding blocks this direct binding. */
ls_status_t ls_edit_bind_material(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t material, ls_string_t purpose, ls_string_t strength, ls_error_t **error);
ls_status_t ls_edit_unbind_material(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t purpose, ls_error_t **error);
/* Declare an inputs: or outputs: property or check its existing type. */
ls_status_t ls_edit_create_port(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t type_name, ls_error_t **error);
/* Full inputs: property path. Declare or validate and write one sample
 * in a single operation. Numeric values carry their own USD type. */
ls_status_t ls_edit_set_shader_input(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t type_name, ls_time_t time, ls_scalar_t value, ls_error_t **error);
ls_status_t ls_edit_set_shader_input_numeric(ls_edit_batch_t *batch, ls_string_t path,
    ls_time_t time, const ls_numeric_t *value, ls_error_t **error);
/* Full port paths. Supply the destination type to create or validate the
 * port. An empty type requires an existing port. Missing source ports on
 * existing prims inherit the destination type. Use replace, prepend or
 * append. An empty source on disconnect blocks all weaker connections. */
ls_status_t ls_edit_connect_to_source(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t source, ls_string_t type_name, ls_string_t mode, ls_error_t **error);
ls_status_t ls_edit_disconnect_source(ls_edit_batch_t *batch, ls_string_t path,
    ls_string_t source, ls_error_t **error);

/* Targets bind a path and time mapping to the source stage. Revalidation
 * at commit rejects a target whose composition mapping has changed. */
typedef struct ls_edit_target ls_edit_target_t;
typedef struct {
    ls_string_t kind, site; /* From ls_arc_view_t. */
    uint64_t layer; /* ID from the selected ls_arc_layer_t. */
    double offset, scale; /* Same layer occurrence. */
} ls_arc_target_t;
ls_status_t ls_stage_arc_edit_target(const ls_stage_t *stage, ls_string_t prim,
    ls_arc_target_t arc, ls_edit_target_t **out, ls_error_t **error);
/* A direct local variant site such as /Asset{style=plain}, in layer time. */
ls_status_t ls_stage_variant_edit_target(const ls_stage_t *stage, const ls_layer_t *layer,
    ls_string_t site, ls_edit_target_t **out, ls_error_t **error);
/* Independently owned handle to the layer receiving the writes. */
ls_status_t ls_edit_target_layer(const ls_edit_target_t *target, ls_layer_t **out, ls_error_t **error);
/* Owned UTF-8 bytes. Empty for paths the target does not map. */
ls_status_t ls_stage_map_to_spec_path(const ls_stage_t *stage, const ls_edit_target_t *target,
    ls_string_t path, ls_bytes_t **out, ls_error_t **error);
ls_status_t ls_stage_apply_target(const ls_stage_t *stage, const ls_edit_target_t *target,
    const ls_edit_batch_t *batch, ls_receipt_t **out, ls_error_t **error);
void ls_edit_target_free(ls_edit_target_t *target);

/* Apply in order in one local-layer transaction. Undo consumes the inverse
 * on commit and returns a new receipt for redo. Only the originating stage
 * may undo. All receipt views remain readable after undo or stage disposal. */
ls_status_t ls_stage_apply(const ls_stage_t *stage, const ls_layer_t *layer,
    const ls_edit_batch_t *batch, ls_receipt_t **out, ls_error_t **error);
ls_status_t ls_stage_undo(const ls_stage_t *stage, const ls_receipt_t *receipt,
    ls_receipt_t **out, ls_error_t **error);

typedef struct {
    uint64_t target;
    const uint64_t *written;
    size_t written_count;
    size_t change_count;
    const ls_load_report_t *load; /* borrowed, never free separately */
} ls_receipt_view_t;

typedef struct {
    /* created, removed, resynced, resyncedProperty, changedInfoOnly,
     * primField or propertyField. */
    ls_string_t kind;
    ls_string_t path;
    ls_string_t field; /* empty for structural changes */
} ls_change_t;

ls_status_t ls_receipt_view(const ls_receipt_t *receipt, ls_receipt_view_t *out);
ls_status_t ls_receipt_change(const ls_receipt_t *receipt, size_t index, ls_change_t *out);
/* Query one absolute prim or property path, even after undo or stage close.
 * Builds a sorted index on first use. Read the field rows at this exact path
 * with ls_receipt_change starting at first_field, for field_count entries. */
typedef struct {
    uint32_t resynced;         /* This object or an ancestor was resynced. */
    uint32_t info_only;        /* This exact object changed info-only. */
    uint32_t affected;         /* Object or own properties. */
    uint32_t subtree_affected; /* Also includes descendants. */
    size_t first_field, field_count;
} ls_change_impact_t;
ls_status_t ls_receipt_impact(const ls_receipt_t *receipt, ls_string_t path,
    ls_change_impact_t *out, ls_error_t **error);
void ls_receipt_free(ls_receipt_t *receipt);

#ifdef __cplusplus
}
#endif

#endif

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import type { ResolveResult } from "./types.js";

/**
 * The stable code of a {@link LayerstackError}: dotted lowercase, a family
 * and a case. A released code keeps its spelling and meaning.
 *
 * Codes from the wrapper:
 * - `module.load`: the Wasm module could not be fetched or instantiated.
 * - `module.abi`: the module speaks another ABI or lacks an operation this call needs.
 * - `module.trapped`: the module trapped without evidence of allocation failure; the instance is dead
 *   and every later call fails with this code. Load a new instance.
 * - `module.out_of_memory`: the module trapped because an allocation
 *   failed: the work needed more memory than the module could get (a
 *   32-bit Wasm module addresses at most 4 GiB, and a browser may give
 *   less). The instance is dead, as for `module.trapped`; a new instance
 *   starts with its memory empty.
 * - `data.load`: a data file the module reads could not be fetched or
 *   read: the MaterialX attribute table
 *   (`ShaderNodeRegistry.registerMaterialXStandardLibrary()`).
 * - `stage.disposed`: the stage was disposed.
 * - `registry.disposed`: the shader node registry was freed.
 * - `layer.affinity`: a layer of another stage was passed to this one.
 * - `argument.invalid`: an argument has the wrong type.
 * - `resolve.fetch`: the asset source could not fetch bytes or look up their size.
 * - `resolve.aborted`: the `signal` passed to `resolve` aborted.
 * - `resolve.stuck`: an asset was supplied but the stage still wants it.
 * - `resolve.limit`: `resolve` reached its `maxRounds`.
 * - `target.affinity`: an edit target of another stage was passed to this one.
 * - `target.not_in_arc`: {@link CompositionArc.editTarget} was given a layer
 *   outside the arc's layer stack.
 * - `target.relocate_source`: {@link CompositionArc.editTarget} of a
 *   `relocates` arc, whose specs never contribute.
 * - `receipt.affinity`: a receipt of another stage was passed to this one.
 * - `edit.closed`: the edit session was committed or released.
 * - `receipt.released`: the receipt was undone or released already.
 * - `array.released`: the array handle was released.
 * - `array.no_memory`: the module does not expose its memory, so an array
 *   handle cannot be viewed or copied.
 * - `listener.failed`: a change listener threw. Not thrown: reported
 *   (`reportError`, else `console.error`) with the listener's error as
 *   `cause`, after the other listeners ran.
 * - `history.empty`: {@link UndoHistory.undo} or `redo` with no step.
 * - `history.group_open`: `undo`, `redo` or `unwindTo` of an
 *   {@link UndoHistory} while a group is open.
 * - `history.no_group`: `endGroup` or `abandonGroup` with no group open.
 * - `history.mark_gone`: `unwindTo` a mark whose step was undone, dropped
 *   by the bound or reset.
 * - `history.stale`: a step whose slots an edit the history did not record
 *   changed since; nothing changed and the step stays. The `cause` is the
 *   `edit.stale` error.
 * - `history.rejected`: a step's undo was refused for another reason; the
 *   `cause` is the native error.
 *
 * Codes from the native module:
 * - `io.*`: a read, import or export failure (`io.rejected` for a layer
 *   that does not parse or cannot be written as it stands,
 *   `io.unsupported` for valid content a format cannot hold,
 *   `io.limit_exceeded` for a read or package budget, `io.not_found`,
 *   `io.unavailable`, ...), the codes of `layerstack_io::IoErrorKind::code`.
 * - `path.invalid`: a path argument is not an absolute prim path (or a
 *   property path, where one is asked for).
 * - `prim.not_found`: no composed prim is at the path.
 * - `layer.unknown`: the stage holds no layer with the id: it has not read
 *   that asset yet, or it mutes it and never read it.
 * - `value.decode`: a retained array failed to decode when read.
 * - `value.unknown_type`, `value.kind`, `value.shape`, `value.range`,
 *   `value.unsupported`: a `ValueInput` does not make a value of its
 *   type (an unregistered type name, the wrong kind of scalar, the wrong
 *   number of components, a number that is not an exact integer of the
 *   type, a value kind that cannot be authored).
 * - `layer.read_only`: the edits target a layer that cannot be saved (a
 *   USDZ member); open with `editLayer: "session"`. A move or delete
 *   that would change such a layer fails with it too, naming the layer.
 * - `layer.outside_stack`: the edits target a layer the stage reaches only
 *   through an arc: edit it through an {@link Opinion.editTarget} or a
 *   {@link CompositionArc.editTarget}.
 * - `target.stale`: no arc maps the {@link EditTarget} any more (the arc
 *   was removed, or the prim renamed or removed); `path` is the prim.
 *   Take a new target from the prim's opinions or arcs.
 * - `layer.muted`: the edits target a muted layer ({@link Stage.muteLayer});
 *   unmute it to edit it.
 * - `mute.root_layer`: {@link Stage.muteLayer} or
 *   {@link Stage.muteAndUnmuteLayers} was given the root layer, by any
 *   spelling, which cannot be muted; nothing changed.
 * - `mute.refused`: the module refused a mute request for a reason this
 *   package does not know yet.
 * - `namespace.*`: a {@link Stage.move} or {@link Stage.delete} that
 *   cannot be made; nothing changed: `namespace.invalid_paths` (not two
 *   distinct non-root prims or two properties), `namespace.not_found`,
 *   `namespace.collision` (the destination is occupied),
 *   `namespace.missing_parent`, `namespace.cycle` (a prim beneath
 *   itself), `namespace.instance_proxy` (inside an instance),
 *   `namespace.unmappable`, `namespace.split_opinions`,
 *   `namespace.unsupported` (a composition case not handled yet),
 *   `namespace.incomplete_composition` (the stage does not compose
 *   everything the edit coordinates: a population mask, an unloaded
 *   payload, composition errors), `namespace.unresolved_arc` (an arc the
 *   stage does not compose targets a layer that is not loaded;
 *   `identifier` is the layer authoring it),
 *   `namespace.invalid_path_expression` (an authored path expression the
 *   edit would repair does not parse), `namespace.conflicting_relocates`
 *   (two relocates move different prims to one target). The module keeps
 *   its stage in step with its layers, so `namespace.stale_stage`,
 *   `namespace.foreign_store`, `namespace.mismatched_muting`,
 *   `namespace.target_not_on_stage`, `namespace.missing_layer` and
 *   `namespace.no_root_layer` mean a bug; `namespace.invalid` is a case
 *   this package does not know yet.
 * - `flatten.failed`: the stage could not be flattened: the flatten was
 *   refused even with every unmet requirement accepted, the stage has no
 *   root layer, or the document has no free layer id for the flattened
 *   layer.
 * - `package.failed`: the stage could not be packaged (it has no root).
 * - `edit.*`: the edits were rejected and nothing changed:
 *   `edit.stale` (an undo whose slots changed since; the receipt stays
 *   undoable), `edit.rejected.*` (such as `edit.rejected.type_mismatch`
 *   or `edit.rejected.spec_exists`), the codes of
 *   `layerstack::EditError::code`.
 * - `subset.*`: `subset.geometry`, a subset read or
 *   {@link CreateGeomSubsetEdit} on a prim that is not geometry of the
 *   subsets' element type ({@link Prim.materialSubsets} of a prim that is
 *   not a mesh); and refused subset edits: `subset.indices` (an index out
 *   of the geometry's range), `subset.invalid_name`, `subset.name_taken`
 *   (a prim of another type has the name), `subset.family_declaration`,
 *   `subset.unrestricted_material_bind`, and `subset.refused` for a
 *   refusal this package does not know yet.
 * - `material.not_found`: {@link BindMaterialEdit} names a material
 *   where no prim is, on the stage or defined earlier in the same edits,
 *   as OpenUSD's `Bind` refuses it (any existing prim binds).
 * - `material.not_material`: {@link SetBaseMaterialEdit} of a prim that
 *   is not a `Material`.
 * - `material.binding_name`: a collection binding name with a namespace,
 *   or a purpose that is not an identifier.
 * - `shading.*`: a refused shading edit: `shading.no_port` (no input or
 *   output at the path), `shading.not_shader`, `shading.type_mismatch`
 *   (an input exists with another type), `shading.invalid_name`,
 *   `shading.invalid_attribute`.
 * - `prim.not_class`: a {@link DefinePrimEdit} with specifier `class` of
 *   a defined prim that is not a class, which OpenUSD's `CreateClassPrim`
 *   refuses.
 * - `schema.cannot_edit`: a schema edit of a prim beneath an instance or
 *   in a prototype, which OpenUSD refuses; `schema.cannot_apply`: an API
 *   schema the prim may not have.
 * - `coord_sys.no_binding`: {@link ClearCoordSysEdit} of a binding that
 *   does not exist.
 * - `validation.*`: `validation.unknown_validator`, a name
 *   {@link Stage.validators} does not list; and refused
 *   {@link FixValidationProblemEdit}s: `validation.no_problem` (the
 *   validator no longer reports the problem), `validation.fix_after_edit`
 *   (the fix follows another edit of its apply), `validation.unknown_fixer`,
 *   `validation.fix_not_applicable` (OpenUSD's `CanApplyFix` is false)
 *   and `validation.fix_failed`.
 * - `xform.*`: a refused common transform edit
 *   ({@link SetCommonTransformEdit}), as OpenUSD's
 *   `UsdGeomXformCommonAPI` refuses it: `xform.incompatible_ops` (the
 *   ops are not a common stack), `xform.rotation_order` (an existing
 *   rotation op has another order), `xform.op_listed` (an op to add is
 *   already listed), `xform.attribute_type` (an op holds another type),
 *   `xform.not_xformable`.
 * - `metadata.key_path`, `metadata.field`: an `sdrMetadata` key with an
 *   empty part, or a field the spec cannot hold.
 * - `skel.*`: a skinning read or computation that cannot be made:
 *   `skel.unbound` (no skeleton with joint influences binds the prim),
 *   `skel.influences` (influences not shaped as their element size and
 *   interpolation need: not as many weights as joint indices, not one
 *   block per point, not constant for a rigid transform; whether read
 *   from a binding or passed in), `skel.deformation_length` (blend-shape
 *   offsets or normals that do not fit the points),
 *   `skel.deformation_index` (a joint index past the palette, a point
 *   index past the points or repeated), `skel.non_finite` (a weight or
 *   result that is not finite), `skel.transform_cache_time`, `skel.input`
 *   (a required input is missing or of another type), `skel.array_length`,
 *   `skel.target`, `skel.topology`, `skel.primvar`, `skel.method` (an
 *   unknown skinning method), `skel.singular` (a transform without an
 *   inverse), and `skel.invalid` for a case this package does not know
 *   yet.
 * - `primvar.*`: a primvar read that cannot be made: `primvar.not_found`
 *   (the prim declares no such primvar), `primvar.indices` (an indexed
 *   primvar without readable indices), `primvar.index` (an index past the
 *   values).
 * - `bounds.*`: a bound that cannot be computed: `bounds.extent` (a
 *   boundable without a valid extent nor geometry to compute one from),
 *   `bounds.extent_provider`, `bounds.instancer` (invalid instance data),
 *   `bounds.instancer_cycle`, `bounds.singular`, and `bounds.invalid` for
 *   a case this package does not know yet.
 * - `instancer.*`: a point instancer read that cannot be made:
 *   `instancer.not_instancer` (the prim is not a `PointInstancer`),
 *   `instancer.instance_range` (a point-instance bound of a position past
 *   the instances),
 *   `instancer.length` (an array of another length than the instances),
 *   `instancer.prototype_index`, `instancer.prototypes` (no prototypes),
 *   `instancer.missing_attribute`, `instancer.time` (a time that is not
 *   finite, or not of the base time's kind: the default time with a
 *   numeric base time, or the reverse), `instancer.time_codes_per_second`
 *   (the stage's rate is not finite and positive), `instancer.motion`,
 *   and `instancer.invalid` for a case this package does not know yet.
 * - `camera.invalid`: a camera whose parameters or transform make no
 *   camera (an unknown projection, an aperture or clipping range that
 *   makes no frustum, a singular transform).
 * - `data.invalid`: a data file is not this module's: the MaterialX
 *   attribute table of another release, of another format, or truncated
 *   or edited.
 * - `shader_node.duplicate`: a shader node registry already holds a node
 *   with the identifier and shading system of the one registered; the
 *   message names where each comes from
 *   (`ShaderNodeRegistry.register`; `replace` overrides it).
 *
 * Composition errors are not thrown; {@link Stage.status} lists them as
 * {@link Issue}s with `composition.*` codes
 * (`layerstack::CompositionError::code`).
 *
 * A {@link LayerstackError}'s `code` may also be a {@link HostErrorCode}.
 */
export type ErrorCode =
  | "module.load"
  | "module.abi"
  | "module.trapped"
  | "module.out_of_memory"
  | "data.load"
  | "data.invalid"
  | "shader_node.duplicate"
  | "stage.disposed"
  | "registry.disposed"
  | "layer.affinity"
  | "argument.invalid"
  | "resolve.fetch"
  | "resolve.aborted"
  | "resolve.stuck"
  | "resolve.limit"
  | "target.affinity"
  | "target.not_in_arc"
  | "target.relocate_source"
  | "target.stale"
  | "receipt.affinity"
  | "edit.closed"
  | "receipt.released"
  | "array.released"
  | "array.no_memory"
  | "listener.failed"
  | "history.empty"
  | "history.group_open"
  | "history.no_group"
  | "history.mark_gone"
  | "history.stale"
  | "history.rejected"
  | "path.invalid"
  | "prim.not_found"
  | "prim.not_class"
  | "layer.unknown"
  | "value.decode"
  | "value.unknown_type"
  | "value.kind"
  | "value.shape"
  | "value.range"
  | "value.unsupported"
  | "layer.read_only"
  | "layer.outside_stack"
  | "layer.muted"
  | "mute.root_layer"
  | "mute.refused"
  | "flatten.failed"
  | "package.failed"
  | "camera.invalid"
  | "edit.foreign_store"
  | "edit.rejected.copy_between_kinds"
  | "edit.rejected.copy_into_source"
  | "edit.rejected.diverged"
  | "edit.rejected.duplicate_relocate_source"
  | "edit.rejected.duplicate_sublayer"
  | "edit.rejected.empty_sublayer_asset"
  | "edit.rejected.invalid_prim_name"
  | "edit.rejected.invalid_relocate"
  | "edit.rejected.invalid_variant_set_name"
  | "edit.rejected.no_such_layer"
  | "edit.rejected.no_such_spec"
  | "edit.rejected.no_such_sublayer"
  | "edit.rejected.not_a_prim"
  | "edit.rejected.not_a_property"
  | "edit.rejected.not_an_attribute"
  | "edit.rejected.not_on_variant"
  | "edit.rejected.pseudo_root"
  | "edit.rejected.pseudo_root_arc"
  | "edit.rejected.reserved_field"
  | "edit.rejected.spec_exists"
  | "edit.rejected.sublayer_cycle"
  | "edit.rejected.type_mismatch"
  | "edit.rejected.undeclared_type"
  | "edit.rejected.unknown_value_type"
  | "edit.rejected.unmappable"
  | "edit.rejected.unmappable_target"
  | "edit.rejected.unsupported_copy"
  | "edit.rejected.variant_copy"
  | "edit.stale"
  | "edit.unresolved_precondition"
  | "namespace.collision"
  | "namespace.conflicting_relocates"
  | "namespace.cycle"
  | "namespace.foreign_store"
  | "namespace.incomplete_composition"
  | "namespace.instance_proxy"
  | "namespace.invalid"
  | "namespace.invalid_path_expression"
  | "namespace.invalid_paths"
  | "namespace.mismatched_muting"
  | "namespace.missing_layer"
  | "namespace.missing_parent"
  | "namespace.no_root_layer"
  | "namespace.not_found"
  | "namespace.split_opinions"
  | "namespace.stale_stage"
  | "namespace.target_not_on_stage"
  | "namespace.unmappable"
  | "namespace.unresolved_arc"
  | "namespace.unsupported"
  | "subset.family_declaration"
  | "subset.geometry"
  | "subset.indices"
  | "subset.invalid_name"
  | "subset.name_taken"
  | "subset.refused"
  | "subset.unrestricted_material_bind"
  | "material.binding_name"
  | "material.not_found"
  | "material.not_material"
  | "shading.invalid_attribute"
  | "shading.invalid_name"
  | "shading.no_port"
  | "shading.not_shader"
  | "shading.type_mismatch"
  | "schema.cannot_apply"
  | "schema.cannot_edit"
  | "coord_sys.no_binding"
  | "validation.unknown_validator"
  | "validation.no_problem"
  | "validation.fix_after_edit"
  | "validation.unknown_fixer"
  | "validation.fix_not_applicable"
  | "validation.fix_failed"
  | "xform.attribute_type"
  | "xform.incompatible_ops"
  | "xform.not_xformable"
  | "xform.op_listed"
  | "xform.rotation_order"
  | "metadata.field"
  | "metadata.key_path"
  | "skel.array_length"
  | "skel.deformation_index"
  | "skel.deformation_length"
  | "skel.influences"
  | "skel.input"
  | "skel.invalid"
  | "skel.method"
  | "skel.non_finite"
  | "skel.primvar"
  | "skel.singular"
  | "skel.target"
  | "skel.topology"
  | "skel.transform_cache_time"
  | "skel.unbound"
  | "primvar.index"
  | "primvar.indices"
  | "primvar.invalid"
  | "primvar.not_found"
  | "bounds.extent"
  | "bounds.extent_provider"
  | "bounds.instancer"
  | "bounds.instancer_cycle"
  | "bounds.invalid"
  | "bounds.singular"
  | "instancer.instance_range"
  | "instancer.invalid"
  | "instancer.length"
  | "instancer.missing_attribute"
  | "instancer.motion"
  | "instancer.not_instancer"
  | "instancer.prototype_index"
  | "instancer.prototypes"
  | "instancer.time"
  | "instancer.time_codes_per_second"
  | "io.decode"
  | "io.dirty_reload"
  | "io.foreign_schema_registry"
  | "io.identity_exhausted"
  | "io.limit_exceeded"
  | "io.missing_layer"
  | "io.not_found"
  | "io.package_escape"
  | "io.read_only"
  | "io.rejected"
  | "io.storage"
  | "io.unavailable"
  | "io.unsupported";

/**
 * The code of an error a native extension raises, through
 * {@link Stage.withNative}: the code of the `layerstack_wasm::Error` its
 * Rust returns, passed through as it is. It is any string, so
 * `error.code === "domain.failed"` type-checks while editors still offer
 * this package's {@link ErrorCode}s. An extension names its codes in a
 * family of its own (`domain.*`), outside this package's families, so a
 * code always says whose error it is.
 */
export type HostErrorCode = string & {};

/** What a {@link LayerstackError} is about, beyond its code. */
export interface ErrorDetails {
  /** The prim or property path the failure is about. */
  path?: string | undefined;
  /** The asset identifier the failure is about. */
  identifier?: string | undefined;
  /** The index of the edit the failure is about, in the edits passed to `Stage.apply`. */
  edit?: number | undefined;
  /** The underlying error, such as the one an asset source's `fetch` threw. */
  cause?: unknown;
  /** The reads and failures accumulated before a `Stage.resolve` rejection. */
  partialResult?: ResolveResult;
}

/**
 * Every failure this package throws: a stable {@link ErrorCode} (or a
 * native extension's {@link HostErrorCode}), the operation that failed
 * (the method name, such as `open` or `resolve`, or the operation named
 * to {@link Stage.withNative}), and the path, asset identifier or edit it
 * is about.
 */
export class LayerstackError extends Error {
  /** The stable code naming the kind of failure: one of {@link ErrorCode}, or a native extension's own. */
  readonly code: ErrorCode | HostErrorCode;
  /** The method that failed. */
  readonly operation: string;
  /** The prim or property path the failure is about, if any. */
  readonly path: string | undefined;
  /** The asset identifier the failure is about, if any. */
  readonly identifier: string | undefined;
  /** The index of the edit the failure is about, in the edits passed to `Stage.apply`, if any. */
  readonly edit: number | undefined;
  /** The completed work of a rejected `Stage.resolve` call, when available. */
  declare readonly partialResult?: ResolveResult;

  constructor(code: ErrorCode | HostErrorCode, operation: string, message: string, details: ErrorDetails = {}) {
    super(`${operation}: ${message}`, details.cause === undefined ? undefined : { cause: details.cause });
    this.name = "LayerstackError";
    this.code = code;
    this.operation = operation;
    this.path = details.path;
    this.identifier = details.identifier;
    this.edit = details.edit;
    if (details.partialResult !== undefined) this.partialResult = details.partialResult;
  }
}

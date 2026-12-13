# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""A standard-library Python adapter for the Layerstack native ABI."""

from __future__ import annotations

from array import array
from collections.abc import Sequence
from contextlib import ExitStack, contextmanager
import ctypes as c
from dataclasses import dataclass
from enum import IntEnum, IntFlag
from functools import lru_cache
import os
import struct
from threading import RLock
from typing import Generic, TypeVar, Union, overload
import weakref


class LayerstackError(RuntimeError):
    """Native error with a stable status and code."""

    def __init__(self, status: int, code: str, message: str, edit_index: int | None = None):
        super().__init__(message)
        self.status = status
        self.code = code
        self.edit_index = edit_index

    @property
    def edit_applied(self) -> bool:
        return self.status == 6


class ScalarKind(IntEnum):
    BOOL = 1
    SIGNED = 2
    UNSIGNED = 3
    REAL = 4
    STRING = 5
    TOKEN = 6
    ASSET = 7


class ListPosition(IntEnum):
    """Position in the target layer's prepend or append list."""
    BACK_OF_PREPEND = 0
    FRONT_OF_PREPEND = 1
    FRONT_OF_APPEND = 2
    BACK_OF_APPEND = 3


class NumericKind(IntEnum):
    BOOL = 1
    U8 = 2
    I32 = 3
    U32 = 4
    I64 = 5
    U64 = 6
    HALF_BITS = 7
    F32 = 8
    F64 = 9


_ARRAY_STORAGE = {
    NumericKind.BOOL: ("B", 1), NumericKind.U8: ("B", 1),
    NumericKind.I32: ("i", 4), NumericKind.U32: ("I", 4),
    NumericKind.I64: ("q", 8), NumericKind.U64: ("Q", 8),
    NumericKind.HALF_BITS: ("H", 2), NumericKind.F32: ("f", 4),
    NumericKind.F64: ("d", 8),
}


@dataclass(frozen=True)
class NumericLayout:
    type_name: str
    kind: NumericKind
    element_count: int
    components: int
    dimensions: tuple[int, ...]
    is_array: bool


class LayerFormat(IntEnum):
    USDA = 1
    USDC = 2


class SchemaKind(IntEnum):
    UNKNOWN = 0
    CONCRETE_TYPED = 1
    ABSTRACT_TYPED = 2
    SINGLE_APPLY = 3
    MULTIPLE_APPLY = 4


_SCHEMA_KINDS = {
    "concreteTyped": SchemaKind.CONCRETE_TYPED,
    "abstractTyped": SchemaKind.ABSTRACT_TYPED,
    "singleApplyApi": SchemaKind.SINGLE_APPLY,
    "multipleApplyApi": SchemaKind.MULTIPLE_APPLY,
}


class PropertyKind(IntEnum):
    ATTRIBUTE = 1
    RELATIONSHIP = 2


class PropertyFlags(IntFlag):
    AUTHORED = 1
    SCHEMA_DEFINED = 2
    CUSTOM = 4
    UNIFORM = 8
    HAS_FALLBACK = 16


class ValueSourceKind(IntEnum):
    NONE = 0
    FALLBACK = 1
    DEFAULT = 2
    SAMPLES = 3
    SPLINE = 4
    CLIPS = 5


@dataclass(frozen=True)
class RegisteredSchema:
    name: str
    kind: SchemaKind


@dataclass(frozen=True)
class AppliedSchema:
    name: str
    instance: str | None


@dataclass(frozen=True)
class PropertyInfo:
    name: str
    type_name: str | None
    kind: PropertyKind
    flags: PropertyFlags


@dataclass(frozen=True)
class SchemaSnapshot:
    type_name: str | None
    schema_type: str | None
    kind: SchemaKind
    ancestry: tuple[str, ...]
    applied: tuple[AppliedSchema, ...]
    properties: tuple[PropertyInfo, ...]

    def is_a(self, schema: str) -> bool:
        return schema in self.ancestry

    def has_api(self, schema: str, instance: str | None = None) -> bool:
        return any(api.name == schema and (instance is None or api.instance == instance)
                   for api in self.applied)


@dataclass(frozen=True)
class ValueSource:
    kind: ValueSourceKind
    has_value: bool
    seeded_by_fallback: bool


@dataclass(frozen=True)
class LayerIdentity:
    """Read-only source identity. The numeric ID belongs to this document."""
    id: int
    identifier: str | None


@dataclass(frozen=True)
class ArcLayer:
    """One layer occurrence. Stage time is layer time times scale plus offset."""
    layer: LayerIdentity
    offset: float
    scale: float


@dataclass(frozen=True)
class ValidationSite:
    """Composed prim or property and authored source, where known."""
    path: str | None
    layer: LayerIdentity | None
    spec: str | None


@dataclass(frozen=True)
class ValidationProblem:
    """Scene finding. Fixers list applicable names and descriptions."""
    rule: str
    code: str
    severity: str
    message: str
    site: ValidationSite
    related: tuple[ValidationSite, ...]
    time: float | None
    fixers: dict[str, str]


@dataclass(frozen=True)
class ValidationFailure:
    """An incomplete check, separate from scene findings."""
    rule: str
    code: str
    message: str


@dataclass(frozen=True)
class ValidationWork:
    """Observed counts for this run."""
    prims: int
    rule_invocations: int
    custom_invocations: int
    property_specs: int
    token_values: int
    mesh_time_evaluations: int
    subset_families: int
    connections: int


@dataclass(frozen=True)
class ValidationReport:
    """Detached validation result. Valid means complete with no errors."""
    valid: bool
    rules: tuple[str, ...]
    problems: tuple[ValidationProblem, ...]
    failures: tuple[ValidationFailure, ...]
    work: ValidationWork


@dataclass(frozen=True)
class CompositionArc:
    """One prim index node. Parent indexes the same snapshot, or None at the root."""
    kind: str
    site: str
    stack: LayerIdentity
    layers: tuple[ArcLayer, ...]
    parent: int | None
    implied: bool
    asset_path: str | None
    authoring_layer: LayerIdentity | None


@dataclass(frozen=True)
class VariantSet:
    """A composed set, its current selection and available choices."""
    name: str
    selection: str | None
    choices: tuple[str, ...]


@dataclass(frozen=True)
class Opinion:
    """One visit to an authored spec. Stage time is layer time times scale plus offset.

    The layer ID belongs to the source document. Only explanations have
    a role (contributed, block or ignored) and optional contribution or cause.
    """
    layer_id: int
    identifier: str | None
    spec_path: str
    arc: str | None
    offset: float
    scale: float
    role: str | None
    detail: str | None


@dataclass(frozen=True)
class ValueExplanation:
    """Resolution summary, stage-time sample bracket and consulted opinions, strongest first."""
    source: ValueSource
    samples: tuple[float, float] | None
    opinions: tuple[Opinion, ...]


@dataclass(frozen=True)
class Scalar:
    kind: ScalarKind
    value: bool | int | float | str


@dataclass(frozen=True)
class AttributeValue:
    type_name: str
    value: Scalar


MetadataValue = Union[AttributeValue, dict[str, "MetadataValue"]]


@dataclass(frozen=True)
class MetadataEdit:
    """Set a prim or property field or dictionary key. None clears the local opinion."""
    path: str
    field: str
    value: MetadataValue | None
    key_path: str = ""


@dataclass(frozen=True)
class DefaultEdit:
    path: str
    value: Scalar


@dataclass(frozen=True)
class ValueEdit:
    path: str
    value: Scalar | NumericValue
    time: float | None = None


@dataclass(frozen=True)
class DefinePrimEdit:
    """Define an absolute prim and any undefined ancestors."""

    path: str
    schema: str = ""


@dataclass(frozen=True)
class ApplySchemaEdit:
    """Apply a registered API schema with a separate multiple-apply instance name."""

    path: str
    schema: str
    instance: str | None = None


@dataclass(frozen=True)
class CreateAttributeEdit:
    """Declare an attribute with an explicit USD type."""

    path: str
    type_name: str
    uniform: bool = False
    custom: bool = True


@dataclass(frozen=True)
class SetTargetsEdit:
    """Replace the explicit targets of a relationship, in stage space."""

    path: str
    targets: tuple[str, ...]


@dataclass(frozen=True)
class Change:
    """A changed stage path and optional field name."""

    kind: str
    path: str
    field: str


@dataclass(frozen=True)
class ChangeImpact:
    """Resyncs include ancestors. Info and fields apply to this exact path.

    affected includes a prim's own properties. subtree_affected also includes
    descendants. Neither follows inherited values or relationship targets.
    """

    resynced: bool
    info_only: bool
    affected: bool
    subtree_affected: bool
    fields: tuple[str, ...]


@dataclass(frozen=True)
class PrimInfo:
    path: str
    type_name: str


@dataclass(frozen=True)
class AssetStatus:
    """One dependency still pending or unresolved in the composed stage."""

    identifier: str | None
    asset_path: str
    anchor_identifier: str | None
    used_by: str
    reason: str | None
    prims: tuple[str, ...]
    anchor: int
    unresolved: bool


@dataclass(frozen=True)
class AssetRequest:
    identifier: str
    authored_path: str


@dataclass(frozen=True)
class DrawRange:
    """Index offset and length for one material subset, or None for remaining faces."""
    subset_path: str | None
    first: int
    count: int


@dataclass(frozen=True)
class MeshBuffers:
    """Detached triangle buffers with positions, normals and optional linear RGB.

    vertex_points maps each packed vertex to a USD point. UV seams can give
    one point several vertices. Each uv_sets entry has two floats per vertex.
    ranges includes the final unassigned range even when it is empty.
    """

    positions: array
    normals: array
    st: array | None
    indices: array
    triangle_faces: array
    vertex_points: array
    colors: array | None
    uv_sets: dict[str, array]
    ranges: tuple[DrawRange, ...]

    @property
    def vertex_count(self) -> int:
        return len(self.positions) // 3


@dataclass(frozen=True)
class AssetFailure:
    """A missing or rejected dependency, with authored and storage identities."""
    asset_path: str
    anchor: int | None
    code: str
    message: str
    identifier: str | None


@dataclass(frozen=True)
class LayerRead:
    """Read work; times are milliseconds on the host clock, or None without one."""
    layer: int
    identifier: str | None
    bytes: int
    prims: int
    start_ms: float | None
    end_ms: float | None
    own_ms: float | None


@dataclass(frozen=True)
class Composition:
    """Composition work; times are milliseconds on the host clock, or None."""
    layers: int
    start_ms: float | None
    end_ms: float | None


@dataclass(frozen=True)
class ImportDiagnostic:
    """Import evidence with source/member identity and formatted span/path detail."""
    identifier: str | None
    member: str
    message: str
    is_error: bool


@dataclass(frozen=True)
class LoadReport:
    """Evidence from one call, copied into Python. IDs belong to the originating stage."""
    loaded: tuple[int, ...]
    failures: tuple[AssetFailure, ...]
    reads: tuple[LayerRead, ...]
    compositions: tuple[Composition, ...]
    diagnostics: tuple[ImportDiagnostic, ...]

    @property
    def has_errors(self) -> bool:
        return bool(self.failures) or any(diagnostic.is_error for diagnostic in self.diagnostics)


class _String(c.Structure):
    _fields_ = [("data", c.c_void_p), ("length", c.c_size_t)]

    def copy(self) -> bytes:
        return c.string_at(self.data, self.length) if self.length else b""

    def text(self) -> str:
        return self.copy().decode("utf-8")


_TRANSFORM, _BOUNDS, _MATERIAL, _TRAVERSE, _REPORT_BOUNDS_ERRORS = 1, 2, 4, 8, 16


class _BoundsErrorView(c.Structure):
    _fields_ = [("code", _String), ("message", _String)]


class _PrimView(c.Structure):
    _fields_ = [
        ("path", _String), ("type_name", _String), ("relationship", _String),
        ("target", _String), ("transform", c.POINTER(c.c_double)),
        ("bounds", c.POINTER(c.c_double)), ("is_mesh", c.c_uint32), ("resolved", c.c_uint32),
    ]

    def copy(self, bounds_error: BoundsFailure | None) -> PrimInspection:
        return PrimInspection(
            self.path.text(), self.type_name.text(), bool(self.is_mesh),
            tuple(self.transform[:16]) if self.transform else (),
            Bounds3d(tuple(self.bounds[:3]), tuple(self.bounds[3:6])) if self.bounds else None,
            MaterialBinding(self.relationship.text(), self.target.text(), bool(self.resolved))
            if self.relationship.length else None,
            bounds_error,
        )


class _AssetView(c.Structure):
    _fields_ = [
        ("identifier", _String), ("asset_path", _String), ("anchor_identifier", _String),
        ("used_by", _String), ("reason", _String), ("prims", c.c_void_p),
        ("anchor", c.c_uint64), ("unresolved", c.c_uint32),
    ]


class _LoadReportView(c.Structure):
    _fields_ = [("loaded_count", c.c_size_t), ("failure_count", c.c_size_t),
                ("read_count", c.c_size_t), ("composition_count", c.c_size_t),
                ("diagnostic_count", c.c_size_t), ("has_errors", c.c_uint32)]


@dataclass(frozen=True)
class ClipDemand:
    """One anchored demand. Pending assets include the identifier to supply."""
    asset_path: str
    owner: str
    set_name: str
    role: str
    status: str
    reason: str | None
    identifier: str | None
    anchor: int


@dataclass(frozen=True)
class ClipIssue:
    """A problem in the clip set's configuration."""
    owner: str
    set_name: str
    code: str


@dataclass(frozen=True)
class ClipPreparation:
    """Snapshot after bounded clip loading. A complete query may still have a gap."""
    complete: bool
    budget_exhausted: bool
    load_attempts: int
    error: str | None
    demands: tuple[ClipDemand, ...]
    unavailable: tuple[ClipDemand, ...]
    failures: tuple[AssetFailure, ...]
    issues: tuple[ClipIssue, ...]


class _Clips(c.Structure):
    _fields_ = [("error", _String)] + [(name, c.c_size_t) for name in (
        "attempts", "demands", "unavailable", "failures", "issues"
    )] + [("complete", c.c_uint32), ("exhausted", c.c_uint32)]


class _ClipDemand(c.Structure):
    _fields_ = [(name, _String) for name in (
        "asset", "owner", "set_name", "role", "status", "reason", "identifier"
    )] + [("anchor", c.c_uint64)]


class _ClipIssue(c.Structure):
    _fields_ = [("owner", _String), ("set_name", _String), ("code", _String)]


class _AssetFailure(c.Structure):
    _fields_ = [("asset_path", _String), ("code", _String), ("message", _String),
                ("identifier", _String), ("anchor", c.c_uint64), ("has_anchor", c.c_uint32)]


class _LayerRead(c.Structure):
    _fields_ = [("layer", c.c_uint64), ("identifier", _String), ("bytes", c.c_uint64),
                ("prims", c.c_uint64), ("start_ms", c.c_double), ("end_ms", c.c_double),
                ("own_ms", c.c_double), ("has_time", c.c_uint32)]


class _Composition(c.Structure):
    _fields_ = [("layers", c.c_uint64), ("start_ms", c.c_double),
                ("end_ms", c.c_double), ("has_time", c.c_uint32)]


class _ImportDiagnostic(c.Structure):
    _fields_ = [("identifier", _String), ("member", _String),
                ("message", _String), ("is_error", c.c_uint32)]


@dataclass(frozen=True)
class Timing:
    """Composed stage playback settings. Times are expressed in time codes."""
    start: float
    end: float
    time_codes_per_second: float
    frames_per_second: float
    has_range: bool


class _Timing(c.Structure):
    _fields_ = [("start", c.c_double), ("end", c.c_double), ("tcps", c.c_double),
                ("fps", c.c_double), ("has_range", c.c_uint32)]


class KnotInterpolation(IntEnum):
    BLOCK = 0
    HELD = 1
    LINEAR = 2
    CURVE = 3


@dataclass(frozen=True)
class Knot:
    """Stage-time knot. A non-None pre_value indicates a dual-valued knot."""
    time: float
    value: float
    pre_value: float | None
    pre_width: float
    post_width: float
    pre_slope: float
    post_slope: float
    interpolation: KnotInterpolation


class _Knot(c.Structure):
    _fields_ = [(name, c.c_double) for name in (
        "time", "value", "pre_value", "pre_width", "post_width", "pre_slope", "post_slope"
    )] + [("interpolation", c.c_uint32), ("dual", c.c_uint32)]


class _Time(c.Structure):
    _fields_ = [("value", c.c_double), ("kind", c.c_uint32)]

    @classmethod
    def from_optional(cls, time: float | None) -> _Time:
        return cls() if time is None else cls(time, 1)


class _DictionaryEntry(c.Structure):
    _fields_ = [("key", _String), ("value", c.c_void_p)]


class _Scalar(c.Structure):
    _fields_ = [
        ("kind", c.c_uint32),
        ("signed", c.c_int64),
        ("unsigned", c.c_uint64),
        ("real", c.c_double),
        ("text", _String),
    ]

    def decode(self) -> Scalar:
        kind = ScalarKind(self.kind)
        if kind == ScalarKind.BOOL:
            value = bool(self.unsigned)
        elif kind == ScalarKind.SIGNED:
            value = self.signed
        elif kind == ScalarKind.UNSIGNED:
            value = self.unsigned
        elif kind == ScalarKind.REAL:
            value = self.real
        else:
            value = self.text.text()
        return Scalar(kind, value)


class _ReceiptView(c.Structure):
    _fields_ = [
        ("target", c.c_uint64), ("written", c.POINTER(c.c_uint64)),
        ("written_count", c.c_size_t), ("change_count", c.c_size_t), ("load", c.c_void_p),
    ]


class _ChangeImpact(c.Structure):
    _fields_ = [
        ("resynced", c.c_uint32), ("info_only", c.c_uint32),
        ("affected", c.c_uint32), ("subtree_affected", c.c_uint32),
        ("first_field", c.c_size_t), ("field_count", c.c_size_t),
    ]


class _Change(c.Structure):
    _fields_ = [("kind", _String), ("path", _String), ("field", _String)]


class _NumericView(c.Structure):
    _fields_ = [
        ("type_name", _String), ("data", c.c_void_p), ("element_count", c.c_size_t),
        ("components", c.c_size_t), ("dimension0", c.c_size_t), ("dimension1", c.c_size_t),
        ("scalar_kind", c.c_uint32), ("is_array", c.c_uint32),
    ]


class _Entry(c.Structure):
    _fields_ = [("name", _String), ("detail", _String)]


class _PrimStatus(c.Structure):
    _fields_ = [(field, c.c_uint32) for field in
                ("active", "loaded", "defined", "abstract", "instance", "instance_proxy")]


class _PrimvarIndices(c.Structure):
    _fields_ = [("data", c.POINTER(c.c_int32)), ("count", c.c_size_t)]


class _PrimvarView(c.Structure):
    _fields_ = [
        ("prim", _String), ("name", _String), ("type_name", _String), ("interpolation", _String),
        ("element_size", c.c_int32), ("unauthored_values_index", c.c_int32),
        ("indexed", c.c_uint32), ("id_target", c.c_uint32), ("might_be_time_varying", c.c_uint32),
    ]

    def copy(self, stage: Stage) -> Primvar:
        return Primvar(Prim(stage, self.prim.text()), self.name.text(), self.type_name.text(),
                       self.interpolation.text(), self.element_size, self.unauthored_values_index,
                       bool(self.indexed), bool(self.id_target), bool(self.might_be_time_varying))


class _MeshChannels(c.Structure):
    _fields_ = [("vertex_points", c.c_void_p), ("colors", c.c_void_p),
                ("uv_set_count", c.c_size_t), ("range_count", c.c_size_t)]


class _MeshUvSet(c.Structure):
    _fields_ = [("name", _String), ("values", c.c_void_p)]


class _MeshRange(c.Structure):
    _fields_ = [("subset_path", _String), ("first", c.c_uint32), ("count", c.c_uint32)]


def _copy_array(kind, pointer, count):
    result = array(kind)
    if count:
        result.frombytes(c.string_at(pointer, count * result.itemsize))
    return result


class _LayerIdentity(c.Structure):
    _fields_ = [("id", c.c_uint64), ("identifier", _String)]

    def copy(self):
        return LayerIdentity(self.id, self.identifier.text() or None)


class _ValidationOptions(c.Structure):
    _fields_ = [
        ("names", c.POINTER(_String)),
        ("name_count", c.c_size_t),
        ("keywords", c.POINTER(_String)),
        ("keyword_count", c.c_size_t),
        ("times", c.POINTER(_Time)),
        ("time_count", c.c_size_t),
        ("prim", _String),
        ("subtree", c.c_uint32),
    ]


class _ValidationSite(c.Structure):
    _fields_ = [
        ("path", _String),
        ("layer", _LayerIdentity),
        ("spec", _String),
        ("has_layer", c.c_uint32),
    ]


class _ValidationView(c.Structure):
    _fields_ = [
        ("rules", c.c_void_p),
        ("problem_count", c.c_size_t),
        ("failure_count", c.c_size_t),
        ("valid", c.c_uint32),
        ("prims", c.c_size_t),
        ("rule_invocations", c.c_size_t),
        ("custom_invocations", c.c_size_t),
        ("property_specs", c.c_size_t),
        ("token_values", c.c_size_t),
        ("mesh_time_evaluations", c.c_size_t),
        ("subset_families", c.c_size_t),
        ("connections", c.c_size_t),
    ]


class _ValidationProblem(c.Structure):
    _fields_ = [
        ("rule", _String),
        ("code", _String),
        ("severity", _String),
        ("message", _String),
        ("site", _ValidationSite),
        ("related_count", c.c_size_t),
        ("time", _Time),
        ("fixers", c.c_void_p),
    ]


class _ValidationFailure(c.Structure):
    _fields_ = [
        ("rule", _String),
        ("code", _String),
        ("message", _String),
    ]


class _Arc(c.Structure):
    _fields_ = [("kind", _String), ("site", _String), ("stack", _LayerIdentity),
                ("author", _LayerIdentity), ("asset", _String), ("parent", c.c_size_t),
                ("layers", c.c_size_t), ("implied", c.c_uint32),
                ("has_asset", c.c_uint32), ("has_author", c.c_uint32)]


class _ArcTarget(c.Structure):
    _fields_ = [("kind", _String), ("site", _String), ("layer", c.c_uint64),
                ("offset", c.c_double), ("scale", c.c_double)]


class _ArcLayer(c.Structure):
    _fields_ = [("layer", _LayerIdentity), ("offset", c.c_double), ("scale", c.c_double)]


class _VariantSet(c.Structure):
    _fields_ = [("name", _String), ("selection", _String),
                ("choices", c.c_void_p), ("selected", c.c_uint32)]


class _Opinion(c.Structure):
    _fields_ = [("layer", c.c_uint64), ("identifier", _String), ("spec_path", _String),
                ("arc", _String), ("role", _String), ("detail", _String),
                ("offset", c.c_double), ("scale", c.c_double)]


class _Source(c.Structure):
    _fields_ = [
        ("kind", c.c_uint32), ("has_value", c.c_uint32),
        ("seeded_by_fallback", c.c_uint32),
    ]


class _Resolution(c.Structure):
    _fields_ = [("source", _Source), ("lower", c.c_double), ("upper", c.c_double)]


class _Shading(c.Structure):
    _fields_ = [("id", _String), ("implementation", _String), ("base", _String),
                ("metadata", c.c_void_p), ("inputs", c.c_size_t), ("outputs", c.c_size_t),
                ("has_id", c.c_uint32)]


class _Port(c.Structure):
    _fields_ = [("name", _String), ("type_name", _String), ("metadata", c.c_void_p),
                ("connections", c.c_void_p), ("invalid", c.c_void_p), ("authored", c.c_uint32)]


class _Trace(c.Structure):
    _fields_ = [("shader", _String), ("context", _String), ("issues", c.c_void_p),
                ("count", c.c_size_t), ("has_context", c.c_uint32)]


class _Producer(c.Structure):
    _fields_ = [("chain", c.c_void_p), ("authored_value", c.c_uint32)]


class _PointInstances(c.Structure):
    _fields_ = [("prototypes", c.c_void_p), ("count", c.c_size_t),
                ("matrices", c.c_void_p), ("ids", c.c_void_p),
                ("indices", c.c_void_p), ("prototype_indices", c.c_void_p)]


class _Mesh(c.Structure):
    _fields_ = [
        ("positions", c.c_void_p),
        ("normals", c.c_void_p),
        ("st", c.c_void_p),
        ("vertex_count", c.c_size_t),
        ("indices", c.c_void_p),
        ("index_count", c.c_size_t),
        ("triangle_faces", c.c_void_p),
    ]

    def copy(self, lib, mesh) -> MeshBuffers:
        channels = _MeshChannels()
        _check(lib, lib.ls_mesh_channels(mesh, c.byref(channels)))
        uv_sets = {}
        for i in range(channels.uv_set_count):
            uv = _MeshUvSet()
            _check(lib, lib.ls_mesh_uv_set(mesh, i, c.byref(uv)))
            uv_sets[uv.name.text()] = _copy_array("f", uv.values, self.vertex_count * 2)
        ranges = []
        for i in range(channels.range_count):
            row = _MeshRange()
            _check(lib, lib.ls_mesh_range(mesh, i, c.byref(row)))
            ranges.append(DrawRange(row.subset_path.text() or None, row.first, row.count))
        return MeshBuffers(
            _copy_array("f", self.positions, self.vertex_count * 3),
            _copy_array("f", self.normals, self.vertex_count * 3),
            _copy_array("f", self.st, self.vertex_count * 2) if self.st else None,
            _copy_array("I", self.indices, self.index_count),
            _copy_array("I", self.triangle_faces, self.index_count // 3),
            _copy_array("I", channels.vertex_points, self.vertex_count),
            _copy_array("f", channels.colors, self.vertex_count * 3) if channels.colors else None,
            uv_sets, tuple(ranges),
        )


class _Schema(c.Structure):
    _fields_ = [
        ("type_name", _String),
        ("schema_type", _String),
        ("kind", c.c_uint32),
        ("ancestry_count", c.c_size_t),
        ("applied_count", c.c_size_t),
        ("property_count", c.c_size_t),
    ]


class _Property(c.Structure):
    _fields_ = [
        ("name", _String), ("type_name", _String),
        ("kind", c.c_uint32), ("flags", c.c_uint32),
    ]


@dataclass(frozen=True)
class Sublayer:
    """An authored asset path with parent time equal to local time * scale + offset."""
    asset: str
    offset: float = 0
    scale: float = 1


class _Sublayer(c.Structure):
    _fields_ = [("asset", _String), ("offset", c.c_double), ("scale", c.c_double)]


@dataclass(frozen=True)
class Skinning:
    """Resolved binding. element_size is the number of joint influences per block."""
    skeleton: str
    animation: str | None
    method: str
    interpolation: str
    element_size: int


class _Skinning(c.Structure):
    _fields_ = [("skeleton", _String), ("animation", _String), ("method", _String),
                ("interpolation", _String), ("element_size", c.c_size_t)]


class _ArcEdit(c.Structure):
    _fields_ = [("asset", _String), ("source", _String), ("offset", c.c_double),
                ("scale", c.c_double), ("payload", c.c_uint32), ("action", c.c_uint32)]


class _Options(c.Structure):
    _fields_ = [("schemas", c.POINTER(_String)), ("count", c.c_size_t), ("flags", c.c_uint32)]


class _Inputs:
    """Keep UTF-8 owners alive until a native call returns."""

    def __init__(self):
        self.buffers = []

    def string(self, value: str) -> _String:
        data = value.encode("utf-8")
        owner = c.create_string_buffer(data)
        self.buffers.append(owner)
        return _String(c.addressof(owner), len(data))

    def scalar(self, value: Scalar) -> _Scalar:
        kind = ScalarKind(value.kind)
        result = _Scalar()
        result.kind = kind
        payload = value.value
        if kind == ScalarKind.BOOL and type(payload) is bool:
            result.unsigned = int(payload)
        elif kind == ScalarKind.SIGNED and type(payload) is int and -(1 << 63) <= payload < (1 << 63):
            result.signed = payload
        elif kind == ScalarKind.UNSIGNED and type(payload) is int and 0 <= payload < (1 << 64):
            result.unsigned = payload
        elif kind == ScalarKind.REAL and type(payload) in (int, float):
            result.real = payload
        elif kind in (ScalarKind.STRING, ScalarKind.TOKEN, ScalarKind.ASSET) and isinstance(payload, str):
            result.text = self.string(payload)
        else:
            raise ValueError(f"invalid payload for {kind.name}")
        return result


def _check(lib, status, error=None):
    if error and error.value:
        try:
            if status:
                index = lib.ls_error_edit_index(error)
                raise LayerstackError(
                    status, lib.ls_error_code(error).text(), lib.ls_error_message(error).text(),
                    None if index == c.c_size_t(-1).value else index,
                )
        finally:
            lib.ls_error_free(error)
    elif status:
        raise LayerstackError(status, "native.status", f"Layerstack returned status {status}")


@lru_cache
def _library(path: str):
    lib = c.CDLL(path)
    pointer, size, status = c.c_void_p, c.c_size_t, c.c_uint32
    out = c.POINTER(pointer)
    lib.ls_abi_version.restype = status
    abi = lib.ls_abi_version()
    if abi >> 16 != 1:
        raise RuntimeError(f"Layerstack ABI 1.x is required. The loaded library reports {abi:#x}")
    signatures = {
        "error_edit_index": (size, pointer),
        "layer_id": (c.c_uint64, pointer),
        "stage_open_with_options": (status, c.c_uint32, _String, pointer, size, _Options, out, out),
        "stage_session_layer": (status, pointer, out, out),
        "stage_prepare_clip_query": (status, pointer, _String, _Time, size, size, out, out),
        "clips_view": (status, pointer, c.POINTER(_Clips)),
        "clips_demand": (status, pointer, size, c.POINTER(_ClipDemand)),
        "clips_unavailable": (status, pointer, size, c.POINTER(_ClipDemand)),
        "clips_issue": (status, pointer, size, c.POINTER(_ClipIssue)),
        "clips_failure": (status, pointer, size, c.POINTER(_AssetFailure)),
        "clips_free": (None, pointer),
        "stage_timing": (status, pointer, c.POINTER(_Timing), out),
        "edit_set_timing": (status, pointer, c.c_double, c.c_double, c.c_double, c.c_double, out),
        "stage_spline": (status, pointer, _String, out, out),
        "spline_count": (size, pointer),
        "spline_knot": (status, pointer, size, c.POINTER(_Knot)),
        "spline_evaluate": (status, pointer, c.c_double, c.c_uint32, c.POINTER(c.c_double), c.POINTER(c.c_uint32), out),
        "spline_free": (None, pointer),
        "stage_skinning": (status, pointer, _String, out, out),
        "skinning_view": (status, pointer, c.POINTER(_Skinning)),
        "skinning_free": (None, pointer),
        "stage_joints": (status, pointer, _String, out, out),
        "stage_blend_shapes": (status, pointer, _String, out, out),
        "stage_read_tokens": (status, pointer, _String, _Time, out, out),
        "stage_skel_sample": (status, pointer, _String, _Time, c.c_uint32, out, out),
        "edit_set_tokens": (status, pointer, _String, _Time, c.POINTER(_String), size, out),
        "stage_set_payload_loaded": (status, pointer, _String, c.c_uint32, out, out),
        "edit_arc": (status, pointer, _String, _ArcEdit, out),
        "edit_clear_arcs": (status, pointer, _String, c.c_uint32, out),
        "edit_set_active": (status, pointer, _String, c.c_uint32, out),
        "edit_set_instanceable": (status, pointer, _String, c.c_uint32, out),
        "edit_add_variant": (status, pointer, _String, _String, _String, out),
        "edit_remove_api": (status, pointer, _String, _String, out),
        "edit_create_relationship": (status, pointer, _String, c.c_uint32, out),
        "stage_set_muted": (status, pointer, _String, c.c_uint32, out, out),
        "stage_muted_layers": (status, pointer, out, out),
        "stage_sublayers": (status, pointer, pointer, out, out),
        "sublayers_count": (size, pointer),
        "sublayers_get": (status, pointer, size, c.POINTER(_Sublayer)),
        "sublayers_free": (None, pointer),
        "edit_set_sublayers": (status, pointer, c.POINTER(_Sublayer), size, out),
        "stage_create": (status, _String, out, out),
        "stage_open_file": (status, _String, out, out),
        "stage_open_bytes": (status, _String, pointer, size, out, out),
        "stage_root_layer": (status, pointer, out, out),
        "stage_local_layer": (status, pointer, _String, out, out),
        "stage_prims": (status, pointer, out, out),
        "stage_default_prim": (status, pointer, out, out),
        "stage_prims_of_type": (status, pointer, _String, out, out),
        "stage_traverse": (status, pointer, _String, c.c_uint32, out, out),
        "stage_prim_status": (status, pointer, _String, c.POINTER(_PrimStatus), out),
        "stage_shading": (status, pointer, _String, c.c_uint32, out, out),
        "shading_view": (status, pointer, c.POINTER(_Shading)),
        "shading_port": (status, pointer, size, c.POINTER(_Port)),
        "stage_material_terminal": (status, pointer, _String, _String, c.POINTER(_String), size, out, out),
        "stage_value_sources": (status, pointer, _String, out, out),
        "shading_trace_view": (status, pointer, c.POINTER(_Trace)),
        "shading_trace_source": (status, pointer, size, c.POINTER(_Producer)),
        "stage_point_instances": (status, pointer, _String, _Time, _Time, c.c_uint32, out, out),
        "stage_instance_mask": (status, pointer, _String, _Time, out, out),
        "point_instances_view": (status, pointer, c.POINTER(_PointInstances)),
        "stage_prototypes": (status, pointer, out, out),
        "prototypes_count": (size, pointer),
        "prototypes_instances": (status, pointer, size, out),
        "stage_children": (status, pointer, _String, c.c_uint32, out, out),
        "stage_property_kind": (status, pointer, _String, c.POINTER(c.c_uint32), out),
        "stage_time_samples": (status, pointer, _String, out, out),
        "stage_attribute_connections": (status, pointer, _String, out, out),
        "stage_forwarded_targets": (status, pointer, _String, out, out),
        "stage_primvars": (status, pointer, _String, c.c_uint32, out, out),
        "stage_find_primvar": (status, pointer, _String, _String, c.c_uint32, out, out),
        "stage_flatten_primvar": (status, pointer, _String, _String, _Time, out, out),
        "primvars_count": (size, pointer),
        "primvars_get": (status, pointer, size, c.POINTER(_PrimvarView)),
        "stage_prim_is_a": (status, pointer, _String, _String, c.POINTER(c.c_uint32), out),
        "stage_inspect": (status, pointer, c.POINTER(_String), size, c.c_uint32, _Time, _String, out, out),
        "inspection_bounds_error": (_BoundsErrorView, pointer, size),
        "inspection_count": (size, pointer),
        "inspection_get": (status, pointer, size, c.POINTER(_PrimView)),
        "stage_asset_status": (status, pointer, out, out),
        "asset_status_count": (size, pointer),
        "asset_status_get": (status, pointer, size, c.POINTER(_AssetView)),
        "stage_local_layers": (status, pointer, out, out),
        "stage_pending_assets": (status, pointer, out, out),
        "stage_supply_asset": (status, pointer, _String, pointer, size, status, out),
        "stage_open_report": (status, pointer, out, out),
        "stage_reload": (status, pointer, out, out),
        "stage_load_supplied": (status, pointer, out, out),
        "load_report_view": (status, pointer, c.POINTER(_LoadReportView)),
        "load_report_loaded": (status, pointer, size, c.POINTER(c.c_uint64)),
        "load_report_failure": (status, pointer, size, c.POINTER(_AssetFailure)),
        "load_report_read": (status, pointer, size, c.POINTER(_LayerRead)),
        "load_report_composition": (status, pointer, size, c.POINTER(_Composition)),
        "load_report_diagnostic": (status, pointer, size, c.POINTER(_ImportDiagnostic)),
        "stage_read_scalar": (status, pointer, _String, _Time, out, out),
        "edit_batch_create": (status, out, out),
        "edit_define_prim": (status, pointer, _String, _String, out),
        "edit_add_reference": (status, pointer, _String, _String, _String, out),
        "edit_add_payload": (status, pointer, _String, _String, _String, out),
        "edit_set_variant_selection": (status, pointer, _String, _String, _String, out),
        "edit_translate": (status, pointer, _String, _Time, c.c_double, c.c_double, c.c_double, out),
        "edit_set_default_prim": (status, pointer, _String, out),
        "edit_set_up_axis": (status, pointer, _String, out),
        "edit_set_meters_per_unit": (status, pointer, c.c_double, out),
        "edit_apply_api": (status, pointer, _String, _String, _String, out),
        "edit_bind_material": (status, pointer, _String, _String, _String, _String, out),
        "edit_unbind_material": (status, pointer, _String, _String, out),
        "edit_set_shader_input": (status, pointer, _String, _String, _Time, _Scalar, out),
        "edit_set_shader_input_numeric": (status, pointer, _String, _Time, pointer, out),
        "edit_create_port": (status, pointer, _String, _String, out),
        "edit_connect_to_source": (status, pointer, _String, _String, _String, _String, out),
        "edit_disconnect_source": (status, pointer, _String, _String, out),
        "edit_clear_value": (status, pointer, _String, _Time, out),
        "edit_clear_attribute": (status, pointer, _String, out),
        "edit_block_value": (status, pointer, _String, out),
        "edit_block_animation": (status, pointer, _String, out),
        "edit_set_scalar": (status, pointer, _String, _Time, _Scalar, out),
        "edit_set_primvar": (status, pointer, _String, _String, pointer, _String, c.c_int32,
                             c.POINTER(_PrimvarIndices), out),
        "edit_set_numeric": (status, pointer, _String, _Time, pointer, out),
        "edit_add_target": (status, pointer, _String, _String, c.c_uint32, out),
        "edit_remove_target": (status, pointer, _String, _String, out),
        "edit_clear_targets": (status, pointer, _String, out),
        "edit_set_connections": (status, pointer, _String, c.POINTER(_String), size, out),
        "edit_add_connection": (status, pointer, _String, _String, c.c_uint32, out),
        "edit_remove_connection": (status, pointer, _String, _String, out),
        "edit_clear_connections": (status, pointer, _String, out),
        "edit_set_targets": (status, pointer, _String, c.POINTER(_String), size, out),
        "edit_create_attribute": (status, pointer, _String, _String, status, status, out),
        "stage_arc_edit_target": (status, pointer, _String, _ArcTarget, out, out),
        "stage_variant_edit_target": (status, pointer, pointer, _String, out, out),
        "edit_target_layer": (status, pointer, out, out),
        "stage_map_to_spec_path": (status, pointer, pointer, _String, out, out),
        "stage_apply_target": (status, pointer, pointer, pointer, out, out),
        "stage_apply": (status, pointer, pointer, pointer, out, out),
        "stage_undo": (status, pointer, pointer, out, out),
        "receipt_view": (status, pointer, c.POINTER(_ReceiptView)),
        "receipt_impact": (status, pointer, _String, c.POINTER(_ChangeImpact), out),
        "receipt_change": (status, pointer, size, c.POINTER(_Change)),
        "stage_read_numeric": (status, pointer, _String, _Time, out, out),
        "numeric_create": (status, _String, status, pointer, size, out, out),
        "numeric_view": (status, pointer, c.POINTER(_NumericView)),
        "stage_export_layer": (status, pointer, pointer, status, out, out),
        "stage_read_mesh": (status, pointer, _String, _Time, out, out),
        "stage_read_mesh_with_uv_sets": (status, pointer, _String, _Time, c.POINTER(_String), size, out, out),
        "stage_schemas": (status, pointer, out, out),
        "stage_schema_definition": (status, pointer, _String, out, out),
        "stage_inspect_schema": (status, pointer, _String, out, out),
        "stage_validators": (status, pointer, out, out),
        "stage_validate": (status, pointer, _ValidationOptions, out, out),
        "validation_view": (status, pointer, c.POINTER(_ValidationView)),
        "validation_problem": (status, pointer, size, c.POINTER(_ValidationProblem)),
        "validation_failure": (status, pointer, size, c.POINTER(_ValidationFailure)),
        "validation_related": (status, pointer, size, size, c.POINTER(_ValidationSite)),
        "stage_composition_arcs": (status, pointer, _String, out, out),
        "arcs_count": (size, pointer),
        "arcs_get": (status, pointer, size, c.POINTER(_Arc)),
        "arcs_layer": (status, pointer, size, size, c.POINTER(_ArcLayer)),
        "stage_variant_sets": (status, pointer, _String, out, out),
        "variants_count": (size, pointer),
        "variants_get": (status, pointer, size, c.POINTER(_VariantSet)),
        "stage_spec_stack": (status, pointer, _String, out, out),
        "stage_explain_attribute": (status, pointer, _String, _Time, out, out),
        "opinions_count": (size, pointer),
        "opinions_get": (status, pointer, size, c.POINTER(_Opinion)),
        "opinions_resolution": (status, pointer, c.POINTER(_Resolution)),
        "stage_value_source": (status, pointer, _String, _Time, c.POINTER(_Source), out),
        "stage_relationship_targets": (status, pointer, _String, out, out),
        "schema_view": (status, pointer, c.POINTER(_Schema)),
        "schema_ancestor": (status, pointer, size, c.POINTER(_String)),
        "schema_applied": (status, pointer, size, c.POINTER(_Entry)),
        "schema_property": (status, pointer, size, c.POINTER(_Property)),
        "list_count": (size, pointer),
        "list_get": (status, pointer, size, c.POINTER(_Entry)),
        "value_scalar": (status, _String, _Scalar, out, out),
        "value_dictionary": (status, c.POINTER(_DictionaryEntry), size, out, out),
        "value_entry_count": (size, pointer),
        "value_entry": (status, pointer, size, c.POINTER(_DictionaryEntry)),
        "stage_metadata": (status, pointer, _String, _String, _String, out, out),
        "edit_metadata": (status, pointer, _String, _String, _String, pointer, out),
        "value_type": (_String, pointer),
        "value_get": (status, pointer, c.POINTER(_Scalar)),
        "layer_identifier": (_String, pointer),
        "bytes_view": (_String, pointer),
        "mesh_view": (status, pointer, c.POINTER(_Mesh)),
        "mesh_channels": (status, pointer, c.POINTER(_MeshChannels)),
        "mesh_uv_set": (status, pointer, size, c.POINTER(_MeshUvSet)),
        "mesh_range": (status, pointer, size, c.POINTER(_MeshRange)),
        "error_code": (_String, pointer),
        "error_message": (_String, pointer),
    }
    signatures.update({
        kind + "_free": (None, pointer)
        for kind in (
            "stage", "layer", "list", "value", "mesh", "bytes", "error", "schema", "numeric",
            "load_report", "receipt", "edit_batch", "asset_status", "inspection", "primvars", "prototypes", "point_instances", "shading", "shading_trace", "opinions", "arcs", "variants", "edit_target", "validation",
        )
    })
    for name, (result, *arguments) in signatures.items():
        function = getattr(lib, "ls_" + name)
        function.restype = result
        function.argtypes = arguments
    return lib


def _load(path):
    filename = path if path is not None else os.environ.get("LAYERSTACK_NATIVE_LIBRARY")
    if not filename:
        raise ValueError("supply a native library path or set LAYERSTACK_NATIVE_LIBRARY")
    return _library(os.fspath(filename))


def _decode_metadata(lib, handle) -> MetadataValue:
    kind = lib.ls_value_type(handle).text()
    if kind != "dictionary":
        scalar = _Scalar()
        _check(lib, lib.ls_value_get(handle, c.byref(scalar)))
        return AttributeValue(kind, scalar.decode())
    result = {}
    for index in range(lib.ls_value_entry_count(handle)):
        entry = _DictionaryEntry()
        _check(lib, lib.ls_value_entry(handle, index, c.byref(entry)))
        result[entry.key.text()] = _decode_metadata(lib, entry.value)
    return result


@contextmanager
def _encode_metadata(lib, value: MetadataValue, depth: int = 0):
    inputs = _Inputs()
    result, error = c.c_void_p(), c.c_void_p()
    if isinstance(value, AttributeValue):
        _check(lib, lib.ls_value_scalar(inputs.string(value.type_name), inputs.scalar(value.value),
                                       c.byref(result), c.byref(error)), error)
    elif isinstance(value, dict):
        if depth >= 32:
            raise ValueError("dictionary nesting exceeds 32 levels")
        with ExitStack() as children:
            entries = (_DictionaryEntry * len(value))()
            for index, (key, child) in enumerate(value.items()):
                handle = children.enter_context(_encode_metadata(lib, child, depth + 1))
                entries[index] = _DictionaryEntry(inputs.string(key), handle)
            _check(lib, lib.ls_value_dictionary(entries, len(entries), c.byref(result), c.byref(error)), error)
    else:
        raise TypeError("expected AttributeValue or a dictionary of typed values")
    try:
        yield result
    finally:
        lib.ls_value_free(result)


class _Owner:
    """Hold a handle alive across calls that can release the GIL."""

    def __init__(self, lib, pointer, release):
        self._lib = lib
        self._pointer = pointer
        self._lock = RLock()
        self._release = weakref.finalize(self, release, pointer)

    @contextmanager
    def _borrow(self):
        with self._lock:
            if not self._release.alive:
                raise RuntimeError("the Layerstack handle is closed")
            yield self._pointer

    def close(self):
        with self._lock:
            self._release()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


class Spline(_Owner):
    """An independent stage-time spline snapshot. Close it when finished."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_spline_free)

    def knots(self) -> list[Knot]:
        """Copy authored knots, excluding loop repetitions."""
        with self._borrow() as handle:
            rows = []
            for i in range(self._lib.ls_spline_count(handle)):
                k = _Knot()
                _check(self._lib, self._lib.ls_spline_knot(handle, i, c.byref(k)))
                rows.append(Knot(k.time, k.value, k.pre_value if k.dual else None, k.pre_width,
                                 k.post_width, k.pre_slope, k.post_slope, KnotInterpolation(k.interpolation)))
            return rows

    def evaluate(self, time: float, *, before=False, derivative=False) -> float | None:
        """Value or slope, optionally from the left. Blocked segments return None."""
        value, present, error = c.c_double(), c.c_uint32(), c.c_void_p()
        flags = int(bool(before)) | (2 if derivative else 0)
        with self._borrow() as handle:
            _check(self._lib, self._lib.ls_spline_evaluate(handle, time, flags, c.byref(value),
                                                           c.byref(present), c.byref(error)), error)
        return value.value if present.value else None


class Layer(_Owner):
    """A store-bound layer selection."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_layer_free)
        self.id = lib.ls_layer_id(pointer)
        self.identifier = lib.ls_layer_identifier(pointer).text()


class EditTarget(_Owner):
    """An owned path and time mapping. Keep it open until the edit commits."""

    def __init__(self, stage: Stage, pointer):
        self._stage = stage
        super().__init__(stage._lib, pointer, stage._lib.ls_edit_target_free)

    def layer(self) -> Layer:
        """Return a separately owned handle to the layer receiving edits."""
        pointer, error = c.c_void_p(), c.c_void_p()
        with self._borrow() as target:
            _check(self._lib, self._lib.ls_edit_target_layer(target, c.byref(pointer), c.byref(error)), error)
        return Layer(self._lib, pointer)

    def map_to_spec_path(self, path: str) -> str | None:
        """Map a prim or property path, returning None outside this target."""
        inputs = _Inputs()
        with self._stage._borrow(), self._borrow() as target, self._stage._owned_result(
            self._lib.ls_stage_map_to_spec_path, target, inputs.string(path), release=self._lib.ls_bytes_free,
        ) as result:
            return self._lib.ls_bytes_view(result).text() or None

    def edit(self) -> EditSession:
        """Begin a batch using stage paths and time codes through this target."""
        return EditSession(self._stage, target=self)


class NumericValue(_Owner):
    """An owned numeric snapshot which can be used as input to a stage edit."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_numeric_free)
        try:
            view = self._view(pointer)
            self.layout = NumericLayout(
                view.type_name.text(), NumericKind(view.scalar_kind),
                view.element_count, view.components,
                tuple(dim for dim in (view.dimension0, view.dimension1) if dim),
                bool(view.is_array),
            )
        except BaseException:
            self.close()
            raise

    @classmethod
    def create(cls, type_name: str, kind: NumericKind, data: array, *, library=None) -> NumericValue:
        """Copy native scalars into an owned value with the specified USD type."""
        return cls._from_components(_load(library), type_name, NumericKind(kind), data)

    def with_components(self, data: array) -> NumericValue:
        """Copy new components into a separate value with the same USD role and storage.

        Arrays may change length. The component count must form complete elements.
        """
        return self._from_components(self._lib, self.layout.type_name, self.layout.kind, data)

    @classmethod
    def _from_components(cls, lib, type_name, kind, data):
        typecode, size = _ARRAY_STORAGE[kind]
        if data.typecode != typecode or data.itemsize != size:
            raise ValueError(f"{kind.name} requires array({typecode!r}) with {size}-byte scalars")
        value, error = c.c_void_p(), c.c_void_p()
        inputs = _Inputs()
        with memoryview(data):
            pointer, count = data.buffer_info()
            _check(lib, lib.ls_numeric_create(
                inputs.string(type_name), kind, pointer, count, c.byref(value), c.byref(error),
            ), error)
        return cls(lib, value)

    def _view(self, pointer):
        view = _NumericView()
        _check(self._lib, self._lib.ls_numeric_view(pointer, c.byref(view)))
        return view

    def copy(self) -> array:
        """Copy packed components. Half components are returned as raw bits."""
        typecode, size = _ARRAY_STORAGE[self.layout.kind]
        result = array(typecode)
        if result.itemsize != size:
            raise RuntimeError("Python's native array storage does not match Layerstack")
        with self._borrow() as value:
            view = self._view(value)
            count = view.element_count * view.components * size
            if count:
                result.frombytes((c.c_char * count).from_address(view.data))
        return result


def _asset_failure(item):
    return AssetFailure(item.asset_path.text(), item.anchor if item.has_anchor else None,
                        item.code.text(), item.message.text(), item.identifier.text() or None)


def _copy_report(lib, report):
    view = _LoadReportView()
    _check(lib, lib.ls_load_report_view(report, c.byref(view)))

    def entries(operation, kind, count, decode):
        result = []
        for index in range(count):
            entry = kind()
            _check(lib, operation(report, index, c.byref(entry)))
            result.append(decode(entry))
        return tuple(result)

    def optional(text):
        return text.text() if text.data else None

    loaded = entries(lib.ls_load_report_loaded, c.c_uint64, view.loaded_count,
                     lambda item: item.value)
    failures = entries(lib.ls_load_report_failure, _AssetFailure, view.failure_count, _asset_failure)
    reads = entries(lib.ls_load_report_read, _LayerRead, view.read_count,
                    lambda item: LayerRead(
                        item.layer, optional(item.identifier), item.bytes, item.prims,
                        item.start_ms if item.has_time else None,
                        item.end_ms if item.has_time else None,
                        item.own_ms if item.has_time else None))
    compositions = entries(lib.ls_load_report_composition, _Composition, view.composition_count,
                           lambda item: Composition(
                               item.layers, item.start_ms if item.has_time else None,
                               item.end_ms if item.has_time else None))
    diagnostics = entries(lib.ls_load_report_diagnostic, _ImportDiagnostic, view.diagnostic_count,
                          lambda item: ImportDiagnostic(
                              optional(item.identifier), item.member.text(), item.message.text(),
                              bool(item.is_error)))
    return LoadReport(loaded, failures, reads, compositions, diagnostics)

class EditReceipt(_Owner):
    """Owned undo handle. Copied changes and load evidence survive close()."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_receipt_free)
        try:
            view = _ReceiptView()
            _check(lib, lib.ls_receipt_view(pointer, c.byref(view)))
            self.target = view.target
            self.written_layers = tuple(view.written[:view.written_count])
            changes = []
            for i in range(view.change_count):
                item = _Change()
                _check(lib, lib.ls_receipt_change(pointer, i, c.byref(item)))
                changes.append(Change(item.kind.text(), item.path.text(), item.field.text()))
            self.changes = tuple(changes)
            self.load = _copy_report(lib, view.load)
        except BaseException:
            self.close()
            raise

    def impact(self, path: str) -> ChangeImpact:
        """Query one absolute stage path. The first query indexes this receipt."""
        inputs, view, error = _Inputs(), _ChangeImpact(), c.c_void_p()
        with self._borrow() as handle:
            _check(self._lib, self._lib.ls_receipt_impact(
                handle, inputs.string(path), c.byref(view), c.byref(error),
            ), error)
        start = view.first_field
        fields = tuple(row.field for row in self.changes[start:start + view.field_count])
        return ChangeImpact(bool(view.resynced), bool(view.info_only), bool(view.affected),
                            bool(view.subtree_affected), fields)


@dataclass(frozen=True)
class Bounds3d:
    """Axis-aligned world range, including visible default-purpose descendants."""
    minimum: tuple[float, float, float]
    maximum: tuple[float, float, float]


@dataclass(frozen=True)
class MaterialBinding:
    """Winning relationship and target, preserved even for a dangling binding."""
    relationship: str
    target: str
    resolved: bool


@dataclass(frozen=True)
class BoundsFailure:
    """Why a requested bound could not be computed, including the offending path."""
    code: str
    message: str


@dataclass(frozen=True)
class PrimInspection(PrimInfo):
    """Detached scene data. The row-major matrix uses row vectors."""
    is_mesh: bool
    world_transform: tuple[float, ...]
    world_bounds: Bounds3d | None
    material_binding: MaterialBinding | None
    bounds_error: BoundsFailure | None = None


@dataclass(frozen=True)
class PrimStatus:
    """Snapshot of the prim's composed traversal flags."""
    active: bool
    loaded: bool
    defined: bool
    abstract: bool
    instance: bool
    instance_proxy: bool


@dataclass(frozen=True)
class PointInstances:
    """Detached point instances in instancer space.

    Matrices hold 16 row-major doubles per instance. indices addresses
    the original arrays before masking. prototype_indices addresses prototypes.
    """
    prototypes: tuple[str, ...]
    matrices: array
    ids: array
    indices: array
    prototype_indices: array

    @property
    def count(self) -> int:
        """Number of returned instances."""
        return len(self.ids)


@dataclass(frozen=True)
class Prototype:
    """Paths of native instance roots sharing a prototype at the time of lookup."""
    instances: tuple[str, ...]


def _traversal_flags(include_all, instance_proxies):
    return int(bool(include_all)) | (int(bool(instance_proxies)) << 1)


@dataclass(frozen=True)
class ShadingIssue:
    """A recoverable problem and the USD path where it occurred."""
    kind: str
    at: str


@dataclass(frozen=True)
class ShadingSource:
    """Connection chain from the requested property to a live producer."""
    attribute: Attribute
    kind: str  # shaderOutput or authoredValue
    chain: tuple[str, ...]


@dataclass(frozen=True)
class ShadingTrace:
    """Successful branches and recoverable failures in connection order.

    Only terminal queries set shader and context. The universal context is
    the empty string. None means no context supplied a source.
    """
    sources: tuple[ShadingSource, ...]
    issues: tuple[ShadingIssue, ...]
    shader: Prim | None
    context: str | None


@dataclass(frozen=True)
class ShaderPort:
    """Port metadata and direct targets at inspection time, with a live attribute."""
    attribute: Attribute
    name: str
    type_name: str | None
    authored: bool
    sdr_metadata: dict[str, str]
    connections: tuple[str, ...]
    invalid_connections: tuple[str, ...]

    def value_sources(self) -> ShadingTrace:
        """Follow current connections through node graphs without executing shaders."""
        stage, inputs = self.attribute.stage, _Inputs()
        return stage._trace(stage._lib.ls_stage_value_sources, inputs.string(self.attribute.path))


@dataclass(frozen=True)
class Shading:
    """Port tables keyed by name without the inputs: or outputs: prefix."""
    inputs: dict[str, ShaderPort]
    outputs: dict[str, ShaderPort]
    shader_id: str | None
    implementation_source: str | None
    base_material: Prim | None
    sdr_metadata: dict[str, str]


@dataclass(frozen=True)
class Prim:
    """A live stage path. Reads observe later edits and require an open stage."""
    stage: Stage
    path: str

    def metadata(self, field: str, key_path: str = "") -> MetadataValue | None:
        """Read a composed field or a colon-separated dictionary entry."""
        return self.stage.metadata(self.path, field, key_path)

    @property
    def name(self) -> str:
        """Last path component, empty at the pseudo-root."""
        return self.path.rsplit("/", 1)[1]

    def parent(self) -> Prim | None:
        """Return the parent, including the pseudo-root for top-level prims."""
        return None if self.path == "/" else self.stage.prim(self.path.rsplit("/", 1)[0] or "/")

    def skinning(self) -> Skinning:
        """Resolve inherited skeleton, animation and skinning settings."""
        lib, inputs = self.stage._lib, _Inputs()
        with self.stage._owned_result(lib.ls_stage_skinning, inputs.string(self.path),
                                      release=lib.ls_skinning_free) as owner:
            row = _Skinning()
            _check(lib, lib.ls_skinning_view(owner, c.byref(row)))
            return Skinning(row.skeleton.text(), row.animation.text() or None, row.method.text(),
                            row.interpolation.text(), row.element_size)

    def joints(self) -> list[tuple[str, str | None]]:
        """Skeleton joint names with their parents. Root joints have no parent."""
        inputs = _Inputs()
        return self.stage._read_list(self.stage._lib.ls_stage_joints, lambda n, p: (n, p or None),
                                     inputs.string(self.path))

    def blend_shapes(self) -> list[tuple[str, str]]:
        """Bound shape names and target paths in binding order."""
        inputs = _Inputs()
        return self.stage._read_list(self.stage._lib.ls_stage_blend_shapes, lambda n, p: (n, p),
                                     inputs.string(self.path))

    def _sample(self, field, time):
        inputs = _Inputs()
        lib = self.stage._lib
        with self.stage._owned_result(lib.ls_stage_skel_sample, inputs.string(self.path),
                                      _Time.from_optional(time), field) as value:
            return NumericValue(lib, value)

    def deformed_points(self, time: float | None = None) -> NumericValue:
        """Points after blend shapes and skinning, in skeleton space. Close the returned snapshot."""
        return self._sample(0, time)

    def deformed_normals(self, time: float | None = None) -> NumericValue:
        """Normals after blend shapes and skinning. Close the returned snapshot."""
        return self._sample(1, time)

    def blend_shaped_points(self, time: float | None = None) -> NumericValue:
        """Geometry-space points before skinning. Close the returned snapshot."""
        return self._sample(2, time)

    def blend_shaped_normals(self, time: float | None = None) -> NumericValue:
        """Geometry-space normals before skinning. Close the returned snapshot."""
        return self._sample(3, time)

    def blend_shape_weights(self, time: float | None = None) -> NumericValue:
        """Weights in the geometry binding’s shape order. Close the returned snapshot."""
        return self._sample(4, time)

    def skinning_transforms(self, time: float | None = None) -> NumericValue:
        """Joint palette in binding order, including any joint remapping. Close the returned snapshot."""
        return self._sample(5, time)

    def geom_bind_transform(self, time: float | None = None) -> NumericValue:
        """Geometry bind matrix, one row-major matrix4d. Close the returned snapshot."""
        return self._sample(6, time)

    def joint_indices(self, time: float | None = None) -> NumericValue:
        """Flattened joint indices in binding order. Close the returned snapshot."""
        return self._sample(7, time)

    def joint_weights(self, time: float | None = None) -> NumericValue:
        """Flattened skinning weights, unnormalized. Close the returned snapshot."""
        return self._sample(8, time)

    def local_transforms(self, time: float | None = None) -> NumericValue:
        """Joint transforms relative to parents, on a Skeleton prim. Close the returned snapshot."""
        return self._sample(9, time)

    def skeleton_transforms(self, time: float | None = None) -> NumericValue:
        """Joint transforms in skeleton space, on a Skeleton prim. Close the returned snapshot."""
        return self._sample(10, time)

    def rest_transforms(self, time: float | None = None) -> NumericValue:
        """Local rest transforms on a Skeleton prim. Close the returned snapshot."""
        return self._sample(11, time)

    def status(self) -> PrimStatus:
        """Read all six composed traversal flags at the same revision."""
        inputs = _Inputs()
        view, error = _PrimStatus(), c.c_void_p()
        lib = self.stage._lib
        with self.stage._borrow() as stage:
            _check(lib, lib.ls_stage_prim_status(stage, inputs.string(self.path),
                                                c.byref(view), c.byref(error)), error)
        return PrimStatus(*(bool(getattr(view, field)) for field, _ in view._fields_))

    def children(self, *, include_all: bool = False, instance_proxies: bool = False) -> list[Prim]:
        """Read direct children. Opt into instance proxies to descend into instances."""
        inputs = _Inputs()
        return self.stage._read_list(
            self.stage._lib.ls_stage_children, lambda path, _: Prim(self.stage, path),
            inputs.string(self.path), _traversal_flags(include_all, instance_proxies),
        )

    def composition_arcs(self) -> tuple[CompositionArc, ...]:
        """Read the composed prim index strongest first, including local opinions."""
        lib, inputs = self.stage._lib, _Inputs()
        with self.stage._owned_result(lib.ls_stage_composition_arcs, inputs.string(self.path),
                                      release=lib.ls_arcs_free) as owner:
            arcs = []
            for i in range(lib.ls_arcs_count(owner)):
                arc = _Arc()
                _check(lib, lib.ls_arcs_get(owner, i, c.byref(arc)))
                layers = []
                for j in range(arc.layers):
                    item = _ArcLayer()
                    _check(lib, lib.ls_arcs_layer(owner, i, j, c.byref(item)))
                    layers.append(ArcLayer(item.layer.copy(), item.offset, item.scale))
                arcs.append(CompositionArc(
                    arc.kind.text(), arc.site.text(), arc.stack.copy(), tuple(layers),
                    None if arc.parent == c.c_size_t(-1).value else arc.parent, bool(arc.implied),
                    arc.asset.text() if arc.has_asset else None, arc.author.copy() if arc.has_author else None,
                ))
            return tuple(arcs)

    def arc_edit_target(self, arc: CompositionArc, *, layer_index: int = 0) -> EditTarget:
        """Select the matching occurrence on this prim. Layer zero is strongest."""
        occurrence = arc.layers[layer_index]
        inputs = _Inputs()
        key = _ArcTarget(inputs.string(arc.kind), inputs.string(arc.site), occurrence.layer.id,
                         occurrence.offset, occurrence.scale)
        with self.stage._owned_result(self.stage._lib.ls_stage_arc_edit_target,
                                      inputs.string(self.path), key) as pointer:
            return EditTarget(self.stage, pointer)

    def variant_sets(self) -> dict[str, VariantSet]:
        """Read composed choices and selections, keyed by variant set name."""
        lib, inputs = self.stage._lib, _Inputs()
        with self.stage._owned_result(lib.ls_stage_variant_sets, inputs.string(self.path),
                                      release=lib.ls_variants_free) as owner:
            sets = {}
            for i in range(lib.ls_variants_count(owner)):
                view = _VariantSet()
                _check(lib, lib.ls_variants_get(owner, i, c.byref(view)))
                name = view.name.text()
                sets[name] = VariantSet(name, view.selection.text() if view.selected else None,
                                        self.stage._paths(view.choices))
            return sets

    def prim_stack(self) -> tuple[Opinion, ...]:
        """Return all prim spec occurrences, strongest first."""
        return self.stage._stack(self.path)

    def schema(self) -> SchemaSnapshot:
        """Snapshot the effective type, applied APIs and composed properties."""
        return self.stage.inspect_schema(self.path)

    def attributes(self, *, authored_only: bool = False) -> list[Attribute]:
        """Enumerate attribute handles in property order."""
        return [Attribute(self.stage, f"{self.path}.{p.name}") for p in self.schema().properties
                if p.kind == PropertyKind.ATTRIBUTE and (not authored_only or p.flags & PropertyFlags.AUTHORED)]

    def relationships(self, *, authored_only: bool = False) -> list[Relationship]:
        """Enumerate relationship handles in property order."""
        return [Relationship(self.stage, f"{self.path}.{p.name}") for p in self.schema().properties
                if p.kind == PropertyKind.RELATIONSHIP and (not authored_only or p.flags & PropertyFlags.AUTHORED)]

    def attribute(self, name: str) -> Attribute | None:
        """Look up a composed attribute by name."""
        return self.stage.attribute(f"{self.path}.{name}")

    def relationship(self, name: str) -> Relationship | None:
        """Look up a composed relationship by name."""
        return self.stage.relationship(f"{self.path}.{name}")

    def is_a(self, schema: str) -> bool:
        """Test typed schema ancestry, including fallback prim types."""
        lib = self.stage._lib
        inputs, result, error = _Inputs(), c.c_uint32(), c.c_void_p()
        with self.stage._borrow() as stage:
            _check(lib, lib.ls_stage_prim_is_a(
                stage, inputs.string(self.path), inputs.string(schema), c.byref(result), c.byref(error),
            ), error)
        return bool(result.value)

    def primvars(self, *, inherited: bool = False) -> list[Primvar]:
        """List local declarations or effective primvars with inheritance."""
        return self._primvars(None, inherited)

    def primvar(self, name: str, *, inherited: bool = False) -> Primvar | None:
        """Look up a primvar with or without the primvars: prefix."""
        if not isinstance(name, str):
            raise TypeError("expected a primvar name")
        return next(iter(self._primvars(name, inherited)), None)

    def _primvars(self, name, inherited):
        inputs = _Inputs()
        lib = self.stage._lib
        query = (lib.ls_stage_primvars, inputs.string(self.path)) if name is None else (
            lib.ls_stage_find_primvar, inputs.string(self.path), inputs.string(name))
        with self.stage._owned_result(*query, inherited, release=lib.ls_primvars_free) as snapshot:
            rows = []
            for i in range(lib.ls_primvars_count(snapshot)):
                view = _PrimvarView()
                _check(lib, lib.ls_primvars_get(snapshot, i, c.byref(view)))
                rows.append(view.copy(self.stage))
            return rows

    def as_mesh(self) -> Mesh | None:
        """Return a mesh reader if this prim currently conforms to Mesh."""
        return Mesh(self) if self.is_a("Mesh") else None

    def world_transform(self, *, time: float | None = None) -> tuple[float, ...]:
        """Return 16 row-major doubles. Translation occupies elements 12 through 14."""
        return self.stage._inspect([self.path], _TRANSFORM, time, "")[0].world_transform

    def world_bounds(self, *, time: float | None = None) -> Bounds3d | None:
        """Return the aligned world range or None for an empty bound."""
        return self.stage._inspect([self.path], _BOUNDS, time, "")[0].world_bounds

    def material_binding(self, purpose: str = "") -> MaterialBinding | None:
        """Read the winning binding, including unresolved targets."""
        return self.stage._inspect([self.path], _MATERIAL, None, purpose)[0].material_binding

    def material_terminal(self, terminal: str = "surface", contexts: Sequence[str] = ()) -> ShadingTrace:
        """Resolve surface, displacement or volume in context order, then universal."""
        if isinstance(contexts, str):
            raise TypeError("pass a sequence of render contexts")
        inputs = _Inputs()
        names = (_String * len(contexts))(*(inputs.string(name) for name in contexts))
        return self.stage._trace(self.stage._lib.ls_stage_material_terminal, inputs.string(self.path),
                                 inputs.string(terminal), names, len(names))

    def inspect_shading(self, *, authored_only: bool = False) -> Shading:
        """Capture shader identity, base material and all ports at one revision."""
        inputs, lib = _Inputs(), self.stage._lib

        def metadata(pointer):
            return dict(self.stage._copy_list(pointer, lambda k, v: (k, v)))

        with self.stage._owned_result(
            lib.ls_stage_shading, inputs.string(self.path), int(bool(authored_only)),
            release=lib.ls_shading_free,
        ) as owner:
            view = _Shading()
            _check(lib, lib.ls_shading_view(owner, c.byref(view)))
            ports_in, ports_out = {}, {}
            for i in range(view.inputs + view.outputs):
                port = _Port()
                _check(lib, lib.ls_shading_port(owner, i, c.byref(port)))
                ports, prefix = (ports_in, "inputs") if i < view.inputs else (ports_out, "outputs")
                name = port.name.text()
                attribute = Attribute(self.stage, f"{self.path}.{prefix}:{name}")
                ports[name] = ShaderPort(attribute, name, port.type_name.text() or None, bool(port.authored),
                                         metadata(port.metadata), self.stage._paths(port.connections),
                                         self.stage._paths(port.invalid))
            base = view.base.text()
            return Shading(ports_in, ports_out, view.id.text() if view.has_id else None,
                           view.implementation.text() or None, Prim(self.stage, base) if base else None,
                           metadata(view.metadata))

    def bound_material(self, purpose: str = "") -> Prim | None:
        """Return the resolved Material, if any."""
        binding = self.material_binding(purpose)
        return Prim(self.stage, binding.target) if binding and binding.resolved else None


@dataclass(frozen=True)
class Primvar:
    """Metadata captured at lookup. Reads sample the live declaring prim.

    Repeat the lookup after changing inheritance or interpolation. The
    unauthored values index defaults to -1 and flattening retains its value.
    """
    prim: Prim
    name: str
    type_name: str
    interpolation: str
    element_size: int
    unauthored_values_index: int
    indexed: bool
    id_target: bool
    might_be_time_varying: bool

    @property
    def attribute(self) -> Attribute:
        """Live attribute holding the original, unexpanded values."""
        return Attribute(self.prim.stage, f"{self.prim.path}.primvars:{self.name}")

    def indices(self, *, time: float | None = None) -> array | None:
        """Copy the indices at time, or return None if no indices resolve."""
        try:
            with self.prim.stage.read_numeric(self.attribute.path + ":indices", time=time) as values:
                return values.copy() if values.layout.type_name == "int[]" else None
        except LayerstackError as error:
            if error.code in ("attribute.not_found", "value.not_found"):
                return None
            raise

    def flattened(self, *, time: float | None = None) -> NumericValue:
        """Expand numeric values in element_size groups. Close the owned result."""
        inputs = _Inputs()
        stage = self.prim.stage
        with stage._owned_result(
            stage._lib.ls_stage_flatten_primvar, inputs.string(self.prim.path),
            inputs.string(self.name), _Time.from_optional(time),
        ) as value:
            return NumericValue(stage._lib, value)


@dataclass(frozen=True)
class Mesh:
    """Live mesh reader returned by Prim.as_mesh()."""
    prim: Prim

    def read(self, *, time: float | None = None, uv_sets: Sequence[str] = ()) -> MeshBuffers:
        """Extract triangles with optional UV sets named without the primvars: prefix."""
        return self.prim.stage.read_mesh(self.prim.path, time=time, uv_sets=uv_sets)


@dataclass(frozen=True)
class _PropertyHandle:
    stage: Stage
    path: str

    def metadata(self, field: str, key_path: str = "") -> MetadataValue | None:
        """Read a composed field or a colon-separated dictionary entry."""
        return self.stage.metadata(self.path, field, key_path)

    @property
    def name(self) -> str:
        """Property name including any USD namespace."""
        return self.path.rsplit(".", 1)[1]

    def property_stack(self) -> tuple[Opinion, ...]:
        """Return all authored property specs, including connections without values."""
        return self.stage._stack(self.path)

    @property
    def prim(self) -> Prim:
        """The owning prim."""
        return Prim(self.stage, self.path.rsplit(".", 1)[0])


class Attribute(_PropertyHandle):
    """Live attribute resolved against the stage on each read."""

    def read_scalar(self, *, time: float | None = None) -> AttributeValue:
        """Read a scalar together with its USD type."""
        return self.stage.read_scalar(self.path, time=time)

    def read_tokens(self, *, time: float | None = None) -> list[str]:
        """Copy a token array in authored order."""
        inputs = _Inputs()
        return self.stage._read_list(self.stage._lib.ls_stage_read_tokens, lambda name, _: name,
                                     inputs.string(self.path), _Time.from_optional(time))

    def read_numeric(self, *, time: float | None = None) -> NumericValue:
        """Return an owned numeric snapshot. Close it when done."""
        return self.stage.read_numeric(self.path, time=time)

    def explain(self, *, time: float | None = None) -> ValueExplanation:
        """Capture why a value resolves without copying the value itself."""
        stage, inputs = self.stage, _Inputs()
        lib = stage._lib
        with stage._owned_result(lib.ls_stage_explain_attribute, inputs.string(self.path),
                                 _Time.from_optional(time), release=lib.ls_opinions_free) as owner:
            view = _Resolution()
            _check(lib, lib.ls_opinions_resolution(owner, c.byref(view)))
            source = view.source
            summary = ValueSource(ValueSourceKind(source.kind), bool(source.has_value),
                                  bool(source.seeded_by_fallback))
            samples = (view.lower, view.upper) if summary.kind == ValueSourceKind.SAMPLES else None
            return ValueExplanation(summary, samples, stage._opinions(owner))

    def value_source(self, *, time: float | None = None) -> ValueSource:
        """Explain how the composed value resolves."""
        return self.stage.get_value_source(self.path, time=time)

    def prepare_clip_query(self, time: float | None = None, *, max_loads=16, max_demands=64) -> ClipPreparation:
        """Load clip sources before a timed read. Supply pending identifiers and retry as needed."""
        for limit in (max_loads, max_demands):
            if type(limit) is not int or not 0 <= limit <= c.c_size_t(-1).value:
                raise ValueError("expected a nonnegative native-size clip budget")
        inputs, lib = _Inputs(), self.stage._lib
        with self.stage._owned_result(lib.ls_stage_prepare_clip_query, inputs.string(self.path),
                                      _Time.from_optional(time), max_loads, max_demands,
                                      release=lib.ls_clips_free) as report:
            view = _Clips()
            _check(lib, lib.ls_clips_view(report, c.byref(view)))

            def rows(get, count, kind, decode):
                result = []
                for i in range(count):
                    row = kind()
                    _check(lib, get(report, i, c.byref(row)))
                    result.append(decode(row))
                return tuple(result)

            def demand(row):
                return ClipDemand(row.asset.text(), row.owner.text(), row.set_name.text(), row.role.text(),
                                  row.status.text(), row.reason.text() or None, row.identifier.text() or None, row.anchor)

            return ClipPreparation(
                bool(view.complete), bool(view.exhausted), view.attempts, view.error.text() or None,
                rows(lib.ls_clips_demand, view.demands, _ClipDemand, demand),
                rows(lib.ls_clips_unavailable, view.unavailable, _ClipDemand, demand),
                rows(lib.ls_clips_failure, view.failures, _AssetFailure, _asset_failure),
                rows(lib.ls_clips_issue, view.issues, _ClipIssue,
                     lambda row: ClipIssue(row.owner.text(), row.set_name.text(), row.code.text())))

    def spline(self) -> Spline:
        """Copy the winning spline, or raise spline.not_found for other value sources."""
        inputs = _Inputs()
        with self.stage._owned_result(self.stage._lib.ls_stage_spline, inputs.string(self.path)) as owner:
            return Spline(self.stage._lib, owner)

    def time_samples(self) -> list[float]:
        """Ascending sample times in stage time, empty for an unsampled value."""
        inputs = _Inputs()
        with self.stage._owned_result(
            self.stage._lib.ls_stage_time_samples, inputs.string(self.path),
        ) as pointer:
            with NumericValue(self.stage._lib, pointer) as value:
                return value.copy().tolist()

    def connections(self) -> list[str]:
        """Composed connection paths in list order."""
        inputs = _Inputs()
        return self.stage._read_list(self.stage._lib.ls_stage_attribute_connections,
                                     lambda name, _: name, inputs.string(self.path))


class Relationship(_PropertyHandle):
    """Live relationship resolved against the stage on each read."""

    def targets(self, *, forwarded: bool = False) -> list[str]:
        """Read direct targets or follow relationship chains."""
        if not forwarded:
            return self.stage.relationship_targets(self.path)
        inputs = _Inputs()
        return self.stage._read_list(self.stage._lib.ls_stage_forwarded_targets,
                                     lambda name, _: name, inputs.string(self.path))


class Stage(_Owner):
    """A native composition stage with explicit resource lifetime."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_stage_free)

    @classmethod
    def create(cls, identifier: str, *, session=False, load_payloads=True, schemas=None, library=None) -> Stage:
        """Create a host stage. Optional schemas map typed names to previously registered bases."""
        return cls._open(0, identifier, b"", session, load_payloads, schemas, library)

    @classmethod
    def open(cls, path, *, session=False, load_payloads=True, schemas=None, library=None) -> Stage:
        """Open a file, optionally with a stronger anonymous session layer."""
        return cls._open(1, os.fspath(path), b"", session, load_payloads, schemas, library)

    @classmethod
    def open_bytes(cls, identifier: str, data: bytes, *, session=False, load_payloads=True,
                   schemas=None, library=None) -> Stage:
        """Open host bytes. Set load_payloads=False to defer payload reads."""
        return cls._open(2, identifier, data, session, load_payloads, schemas, library)

    @classmethod
    def _open(cls, source, identifier, data, session, load_payloads, schemas, library):
        lib = _load(library)
        inputs = _Inputs()
        stage, error = c.c_void_p(), c.c_void_p()
        pairs = [inputs.string(s) for pair in (schemas or {}).items() for s in pair]
        options = _Options((_String * len(pairs))(*pairs), len(pairs) // 2,
                           int(bool(session)) | (0 if load_payloads else 2))
        _check(lib, lib.ls_stage_open_with_options(
            source, inputs.string(identifier), c.c_char_p(data), len(data), options,
            c.byref(stage), c.byref(error)), error)
        return cls(lib, stage)

    def validators(self) -> dict[str, str]:
        """List validator identifiers and descriptions without reading scene files."""
        return dict(self._read_list(self._lib.ls_stage_validators, lambda name, desc: (name, desc)))

    def validate(self, *, validators: Sequence[str] = (), keywords: Sequence[str] = (),
                 prim: str | None = None, subtree: bool = False,
                 times: Sequence[float | None] = (None,)) -> ValidationReport:
        """Run the union of named validators and keyword matches, all by default.

        Only stage runs gather package evidence, which can read files. Use
        None for default time. Reports remain usable after the stage closes.
        """
        if not times or prim == "":
            raise ValueError("expected at least one time and a nonempty path when supplied")
        if isinstance(validators, str) or isinstance(keywords, str):
            raise TypeError("validators and keywords require sequences of names")
        lib, inputs = self._lib, _Inputs()
        names = (_String * len(validators))(*(inputs.string(name) for name in validators))
        keys = (_String * len(keywords))(*(inputs.string(key) for key in keywords))
        samples = (_Time * len(times))(*(_Time.from_optional(t) for t in times))
        options = _ValidationOptions(names, len(names), keys, len(keys), samples, len(samples),
                                     inputs.string(prim or ""), subtree)

        def site(row):
            return ValidationSite(row.path.text() or None, row.layer.copy() if row.has_layer else None,
                                  row.spec.text() or None)

        with self._owned_result(lib.ls_stage_validate, options, release=lib.ls_validation_free) as owner:
            view = _ValidationView()
            _check(lib, lib.ls_validation_view(owner, c.byref(view)))
            problems, failures = [], []
            for i in range(view.problem_count):
                p, related = _ValidationProblem(), []
                _check(lib, lib.ls_validation_problem(owner, i, c.byref(p)))
                for j in range(p.related_count):
                    row = _ValidationSite()
                    _check(lib, lib.ls_validation_related(owner, i, j, c.byref(row)))
                    related.append(site(row))
                problems.append(ValidationProblem(
                    p.rule.text(), p.code.text(), p.severity.text(), p.message.text(), site(p.site),
                    tuple(related), p.time.value if p.time.kind else None,
                    dict(self._copy_list(p.fixers, lambda name, desc: (name, desc))),
                ))
            for i in range(view.failure_count):
                f = _ValidationFailure()
                _check(lib, lib.ls_validation_failure(owner, i, c.byref(f)))
                failures.append(ValidationFailure(f.rule.text(), f.code.text(), f.message.text()))
            rules = tuple(self._copy_list(view.rules, lambda name, _: name))
            work = ValidationWork(view.prims, view.rule_invocations, view.custom_invocations,
                                  view.property_specs, view.token_values, view.mesh_time_evaluations,
                                  view.subset_families, view.connections)
            return ValidationReport(bool(view.valid), rules, tuple(problems), tuple(failures), work)

    def root_layer(self) -> Layer:
        """Select the stage's root layer."""
        with self._owned_result(self._lib.ls_stage_root_layer) as result:
            return Layer(self._lib, result)

    def variant_edit_target(self, site: str, layer: Layer | None = None) -> EditTarget:
        """Select a local variant spec such as /Asset{style=plain}, in layer time."""
        if layer is None:
            with self.root_layer() as root:
                return self.variant_edit_target(site, root)
        self._check_layer(layer)
        inputs = _Inputs()
        with self._borrow(), layer._borrow() as handle, self._owned_result(
            self._lib.ls_stage_variant_edit_target, handle, inputs.string(site),
        ) as pointer:
            return EditTarget(self, pointer)

    def timing(self) -> Timing:
        """Return composed playback settings including defaults."""
        timing, error = _Timing(), c.c_void_p()
        with self._borrow() as handle:
            _check(self._lib, self._lib.ls_stage_timing(handle, c.byref(timing), c.byref(error)), error)
        return Timing(timing.start, timing.end, timing.tcps, timing.fps, bool(timing.has_range))

    def session_layer(self) -> Layer:
        """Select the anonymous layer requested with session=True."""
        with self._owned_result(self._lib.ls_stage_session_layer) as result:
            return Layer(self._lib, result)

    def sublayers(self, layer: Layer) -> list[Sublayer]:
        """Copy the layer's authored sublayers in strength order."""
        self._check_layer(layer)
        lib = self._lib
        with layer._borrow() as handle, self._owned_result(
                lib.ls_stage_sublayers, handle, release=lib.ls_sublayers_free) as owner:
            result = []
            for i in range(lib.ls_sublayers_count(owner)):
                row = _Sublayer()
                _check(lib, lib.ls_sublayers_get(owner, i, c.byref(row)))
                result.append(Sublayer(row.asset.text(), row.offset, row.scale))
            return result

    def muted_layers(self) -> list[str]:
        """Return the current muted identifiers."""
        return self._read_list(self._lib.ls_stage_muted_layers, lambda name, _: name)

    def set_payload_loaded(self, path: str, loaded: bool, *, descendants=True) -> LoadReport:
        """Load a prim's payloads or unload its subtree without changing the layer."""
        inputs = _Inputs()
        mode = (1 if descendants else 2) if loaded else 0
        return self._load_report(self._lib.ls_stage_set_payload_loaded, inputs.string(path), mode)

    def set_muted(self, identifier: str, muted: bool) -> LoadReport:
        """Change stage muting and read any newly requested assets."""
        inputs = _Inputs()
        return self._load_report(self._lib.ls_stage_set_muted, inputs.string(identifier), muted)

    def local_layer(self, identifier: str) -> Layer:
        """Select a local layer by its exact storage identifier."""
        inputs = _Inputs()
        with self._owned_result(self._lib.ls_stage_local_layer, inputs.string(identifier)) as result:
            return Layer(self._lib, result)

    def prims(self) -> list[PrimInfo]:
        return self._read_list(self._lib.ls_stage_prims, PrimInfo)

    def traverse(self, *, is_a: str | None = None, include_all: bool = False,
                 instance_proxies: bool = False) -> list[Prim]:
        """Depth-first traversal with optional schema filtering and instance expansion."""
        inputs = _Inputs()
        return self._read_list(self._lib.ls_stage_traverse, lambda path, _: Prim(self, path),
                               inputs.string("" if is_a is None else is_a),
                               _traversal_flags(include_all, instance_proxies))

    def point_instances(self, path: str, *, time: float | None = None, base_time: float | None = None,
                        include_prototype_transform: bool = True, apply_mask: bool = True) -> PointInstances:
        """Sample point instances. By default include prototype transforms and omit hidden IDs."""
        inputs = _Inputs()
        flags = int(not include_prototype_transform) | (int(not apply_mask) << 1)
        lib = self._lib
        with self._owned_result(
            lib.ls_stage_point_instances, inputs.string(path), _Time.from_optional(time),
            _Time.from_optional(time if base_time is None else base_time), flags,
            release=lib.ls_point_instances_free,
        ) as result:
            view = _PointInstances()
            _check(lib, lib.ls_point_instances_view(result, c.byref(view)))
            return PointInstances(
                tuple(self._copy_list(view.prototypes, lambda name, _: name)),
                _copy_array("d", view.matrices, view.count * 16),
                _copy_array("q", view.ids, view.count),
                _copy_array("I", view.indices, view.count),
                _copy_array("I", view.prototype_indices, view.count),
            )

    def instance_mask(self, path: str, *, time: float | None = None) -> bytes:
        """One byte per source instance, 1 visible and 0 hidden. Empty means all visible."""
        inputs = _Inputs()
        with self._owned_result(self._lib.ls_stage_instance_mask, inputs.string(path),
                                _Time.from_optional(time), release=self._lib.ls_bytes_free) as mask:
            return self._lib.ls_bytes_view(mask).copy()

    def prototypes(self) -> list[Prototype]:
        """Native prototype groups in first-instance order, scoped to this snapshot."""
        lib = self._lib
        with self._owned_result(lib.ls_stage_prototypes, release=lib.ls_prototypes_free) as groups:
            result = []
            for i in range(lib.ls_prototypes_count(groups)):
                roots = c.c_void_p()
                _check(lib, lib.ls_prototypes_instances(groups, i, c.byref(roots)))
                result.append(Prototype(tuple(self._copy_list(roots, lambda path, _: path))))
            return result

    def default_prim(self) -> Prim | None:
        """Resolve the root layer's default prim, if present."""
        rows = self._read_list(self._lib.ls_stage_default_prim, lambda path, _: Prim(self, path))
        return rows[0] if rows else None

    def pseudo_root(self) -> Prim:
        """Return the stage's namespace root."""
        return self.prim("/")

    def _property_kind(self, path):
        inputs, result, error = _Inputs(), c.c_uint32(), c.c_void_p()
        with self._borrow() as stage:
            _check(self._lib, self._lib.ls_stage_property_kind(
                stage, inputs.string(path), c.byref(result), c.byref(error),
            ), error)
        return result.value

    def attribute(self, path: str) -> Attribute | None:
        """Look up an attribute by absolute property path."""
        return Attribute(self, path) if self._property_kind(path) == PropertyKind.ATTRIBUTE else None

    def relationship(self, path: str) -> Relationship | None:
        """Look up a relationship by absolute property path."""
        return Relationship(self, path) if self._property_kind(path) == PropertyKind.RELATIONSHIP else None

    def prim(self, path: str) -> Prim:
        """Look up a live prim. Missing paths raise a native lookup error."""
        self._inspect([path], 0, None, "")
        return Prim(self, path)

    def inspect(self, paths: Sequence[str] | None = None, *, time: float | None = None,
                purpose: str = "", report_bounds_errors: bool = False) -> list[PrimInspection]:
        """Snapshot one revision in path order, or the default traversal if omitted.

        An empty sequence selects nothing. Purpose selects the material binding.
        Set report_bounds_errors to keep rows with a bounds_error instead of
        raising on the first unavailable bound. Missing paths always raise.
        """
        flags = _TRANSFORM | _BOUNDS | _MATERIAL
        if report_bounds_errors:
            flags |= _REPORT_BOUNDS_ERRORS
        return self._inspect(paths, flags, time, purpose)

    def _inspect(self, paths, flags, time, purpose):
        lib, inputs = self._lib, _Inputs()
        if paths is None:
            flags |= _TRAVERSE
            paths = ()
        elif isinstance(paths, str):
            raise TypeError("pass a sequence of paths, not a single string")
        strings = [inputs.string(path) for path in paths]
        names = (_String * len(strings))(*strings)
        with self._owned_result(
            lib.ls_stage_inspect, names, len(names), flags, _Time.from_optional(time),
            inputs.string(purpose), release=lib.ls_inspection_free,
        ) as snapshot:
            rows = []
            for i in range(lib.ls_inspection_count(snapshot)):
                view = _PrimView()
                _check(lib, lib.ls_inspection_get(snapshot, i, c.byref(view)))
                failure = None
                if flags & _REPORT_BOUNDS_ERRORS and not view.bounds:
                    error = lib.ls_inspection_bounds_error(snapshot, i)
                    if error.code.length:
                        failure = BoundsFailure(error.code.text(), error.message.text())
                rows.append(view.copy(failure))
            return rows

    def local_layers(self) -> list[str]:
        """Identifiers accepted by local_layer(), strongest first."""
        return self._read_list(self._lib.ls_stage_local_layers, lambda name, _: name)

    def asset_status(self) -> list[AssetStatus]:
        """Snapshot current pending requests followed by unresolved dependencies."""
        lib = self._lib
        with self._owned_result(lib.ls_stage_asset_status, release=lib.ls_asset_status_free) as status:
            result = []
            for index in range(lib.ls_asset_status_count(status)):
                item = _AssetView()
                _check(lib, lib.ls_asset_status_get(status, index, c.byref(item)))
                prims = self._copy_list(item.prims, lambda name, _: name)
                result.append(AssetStatus(
                    item.identifier.text() if item.identifier.data else None,
                    item.asset_path.text(),
                    item.anchor_identifier.text() if item.anchor_identifier.data else None,
                    item.used_by.text(), item.reason.text() if item.reason.data else None,
                    tuple(prims), item.anchor, bool(item.unresolved)))
            return result

    def pending_assets(self) -> list[AssetRequest]:
        return self._read_list(self._lib.ls_stage_pending_assets, AssetRequest)

    def schemas(self) -> list[RegisteredSchema]:
        """List typed and applied schemas registered on this stage."""
        return self._read_list(self._lib.ls_stage_schemas, lambda name, kind: RegisteredSchema(
            name, _SCHEMA_KINDS.get(kind, SchemaKind.UNKNOWN),
        ))

    def schema_definition(self, name: str) -> SchemaSnapshot:
        """Read a registered definition, including multiple-apply templates."""
        return self._read_schema(self._lib.ls_stage_schema_definition, name)

    def inspect_schema(self, prim_path: str) -> SchemaSnapshot:
        """Read the prim's effective schema and composed property declarations."""
        return self._read_schema(self._lib.ls_stage_inspect_schema, prim_path)

    def get_value_source(self, path: str, *, time: float | None = None) -> ValueSource:
        """Explain how the attribute resolves independently of its declaration."""
        inputs = _Inputs()
        source, error = _Source(), c.c_void_p()
        with self._borrow() as stage:
            _check(self._lib, self._lib.ls_stage_value_source(
                stage, inputs.string(path), _Time.from_optional(time), c.byref(source), c.byref(error),
            ), error)
        return ValueSource(ValueSourceKind(source.kind), bool(source.has_value), bool(source.seeded_by_fallback))

    def relationship_targets(self, path: str) -> list[str]:
        """Read composed relationship targets in list order."""
        inputs = _Inputs()
        return self._read_list(self._lib.ls_stage_relationship_targets, lambda target, _: target, inputs.string(path))

    def supply_asset(self, identifier: str, data: bytes | None):
        """Copy a resource or confirm absence with None."""
        inputs = _Inputs()
        payload = c.c_char_p(data)
        error = c.c_void_p()
        with self._borrow() as stage:
            _check(self._lib, self._lib.ls_stage_supply_asset(
                stage, inputs.string(identifier), payload, 0 if data is None else len(data),
                int(data is not None), c.byref(error),
            ), error)

    def load_supplied(self) -> LoadReport:
        """Compose accepted dependencies and return this call's owned evidence.

        Missing and rejected assets are individual failures in the report;
        unanswered assets stay pending. Caller and operation-level failures
        raise LayerstackError. The result survives later calls and stage closure.
        """
        return self._load_report(self._lib.ls_stage_load_supplied)

    def open_report(self) -> LoadReport:
        """Return initial import diagnostics and work, independent of later loads."""
        return self._load_report(self._lib.ls_stage_open_report)

    def reload(self) -> LoadReport:
        """Revisit unresolved assets and changed sources while protecting dirty layers."""
        return self._load_report(self._lib.ls_stage_reload)

    def _load_report(self, operation, *args) -> LoadReport:
        with self._owned_result(operation, *args, release=self._lib.ls_load_report_free) as report:
            return _copy_report(self._lib, report)

    def metadata(self, path: str, field: str, key_path: str = "") -> MetadataValue | None:
        """Read a composed prim or property field. Missing fields and keys return None."""
        inputs = _Inputs()
        with self._owned_result(
            self._lib.ls_stage_metadata, inputs.string(path), inputs.string(field),
            inputs.string(key_path), release=self._lib.ls_value_free,
        ) as result:
            return _decode_metadata(self._lib, result) if result else None

    def read_scalar(self, path: str, *, time: float | None = None) -> AttributeValue:
        inputs = _Inputs()
        with self._owned_result(
            self._lib.ls_stage_read_scalar, inputs.string(path), _Time.from_optional(time),
            release=self._lib.ls_value_free,
        ) as result:
            value = _Scalar()
            _check(self._lib, self._lib.ls_value_get(result, c.byref(value)))
            return AttributeValue(self._lib.ls_value_type(result).text(), value.decode())

    def apply_defaults(self, layer: Layer, *edits: DefaultEdit) -> EditReceipt:
        """Apply a batch atomically in a selected local layer."""
        return self.apply_values(layer, *(ValueEdit(edit.path, edit.value) for edit in edits))

    def read_numeric(self, path: str, *, time: float | None = None) -> NumericValue:
        """Read a numeric snapshot that can outlive the stage or be authored elsewhere."""
        inputs = _Inputs()
        with self._owned_result(
            self._lib.ls_stage_read_numeric, inputs.string(path), _Time.from_optional(time),
        ) as value:
            return NumericValue(self._lib, value)

    def apply_values(self, layer: Layer, *edits: ValueEdit) -> EditReceipt:
        """Author scalar and numeric defaults or samples as one transaction."""
        return self.apply_edits(layer, *edits)

    def apply_edits(
        self, layer: Layer,
        *edits: MetadataEdit | DefinePrimEdit | ApplySchemaEdit | CreateAttributeEdit | SetTargetsEdit | ValueEdit,
    ) -> EditReceipt:
        """Commit ordered operations together and return a guarded undo handle."""
        self._check_layer(layer)
        with self.edit(layer) as session:
            for edit in edits:
                session.add(edit)
            return session.commit()

    def edit(self, layer: Layer | None = None) -> EditSession:
        """Begin an explicit batch on the root or a borrowed local layer.

        Commit once. Leaving the scope without committing discards the batch.
        """
        return EditSession(self, layer)

    @contextmanager
    def transaction(self, layer: Layer | None = None):
        """Commit on clean exit and discard on exceptions. Use edit() to retain a receipt."""
        with self.edit(layer) as edit:
            yield edit
            edit.commit().close()

    def undo(self, receipt: EditReceipt) -> EditReceipt:
        """Undo a committed edit once. Undo the returned receipt to redo it."""
        if not isinstance(receipt, EditReceipt) or receipt._lib is not self._lib:
            raise ValueError("receipt must come from the same native library")
        with self._borrow(), receipt._borrow() as prior, self._owned_result(
            self._lib.ls_stage_undo, prior,
        ) as result:
            return EditReceipt(self._lib, result)

    def export_layer(self, layer: Layer, format: LayerFormat = LayerFormat.USDA) -> bytes:
        self._check_layer(layer)
        with self._borrow(), layer._borrow() as target, self._owned_result(
            self._lib.ls_stage_export_layer, target, LayerFormat(format),
            release=self._lib.ls_bytes_free,
        ) as result:
            return self._lib.ls_bytes_view(result).copy()

    def read_mesh(self, path: str, *, time: float | None = None,
                  uv_sets: Sequence[str] = ()) -> MeshBuffers:
        """Pack a mesh and any available UV sets requested by name, e.g. ["st1"].

        The default st channel stays separate. Missing and duplicate sets are skipped.
        """
        if isinstance(uv_sets, str):
            raise TypeError("pass a sequence of UV set names")
        inputs = _Inputs()
        names = (_String * len(uv_sets))(*(inputs.string(name) for name in uv_sets))
        with self._owned_result(
            self._lib.ls_stage_read_mesh_with_uv_sets, inputs.string(path), _Time.from_optional(time),
            names, len(names),
            release=self._lib.ls_mesh_free,
        ) as result:
            view = _Mesh()
            _check(self._lib, self._lib.ls_mesh_view(result, c.byref(view)))
            return view.copy(self._lib, result)

    def _check_layer(self, layer):
        if not isinstance(layer, Layer) or layer._lib is not self._lib:
            raise ValueError("layer must come from the same native library")

    @contextmanager
    def _owned_result(self, operation, *args, release=None):
        result, error = c.c_void_p(), c.c_void_p()
        with self._borrow() as stage:
            _check(self._lib, operation(stage, *args, c.byref(result), c.byref(error)), error)
        try:
            yield result
        finally:
            if release is not None:
                release(result)

    def _opinions(self, owner):
        result = []
        for i in range(self._lib.ls_opinions_count(owner)):
            row = _Opinion()
            _check(self._lib, self._lib.ls_opinions_get(owner, i, c.byref(row)))
            result.append(Opinion(row.layer, row.identifier.text() or None, row.spec_path.text(),
                                  row.arc.text() or None, row.offset, row.scale,
                                  row.role.text() or None, row.detail.text() or None))
        return tuple(result)

    def _stack(self, path):
        inputs = _Inputs()
        with self._owned_result(self._lib.ls_stage_spec_stack, inputs.string(path),
                                release=self._lib.ls_opinions_free) as owner:
            return self._opinions(owner)

    def _paths(self, pointer):
        return tuple(self._copy_list(pointer, lambda path, _: path))

    def _trace(self, operation, *args):
        lib = self._lib
        with self._owned_result(operation, *args, release=lib.ls_shading_trace_free) as owner:
            view = _Trace()
            _check(lib, lib.ls_shading_trace_view(owner, c.byref(view)))
            sources = []
            for i in range(view.count):
                item = _Producer()
                _check(lib, lib.ls_shading_trace_source(owner, i, c.byref(item)))
                chain = self._paths(item.chain)
                kind = "authoredValue" if item.authored_value else "shaderOutput"
                sources.append(ShadingSource(Attribute(self, chain[-1]), kind, chain))
            shader = view.shader.text()
            return ShadingTrace(tuple(sources), tuple(self._copy_list(view.issues, ShadingIssue)),
                                Prim(self, shader) if shader else None,
                                view.context.text() if view.has_context else None)

    def _read_list(self, operation, make, *args):
        with self._owned_result(operation, *args, release=self._lib.ls_list_free) as result:
            return self._copy_list(result, make)

    def _copy_list(self, result, make):
        entries = []
        for i in range(self._lib.ls_list_count(result)):
            item = _Entry()
            _check(self._lib, self._lib.ls_list_get(result, i, c.byref(item)))
            entries.append(make(item.name.text(), item.detail.text()))
        return entries

    def _read_schema(self, operation, name):
        inputs = _Inputs()

        def entries(access, count, layout, decode):
            for index in range(count):
                item = layout()
                _check(self._lib, access(result, index, c.byref(item)))
                yield decode(item)

        with self._owned_result(operation, inputs.string(name), release=self._lib.ls_schema_free) as result:
            header = _Schema()
            _check(self._lib, self._lib.ls_schema_view(result, c.byref(header)))
            return SchemaSnapshot(
                header.type_name.text() or None, header.schema_type.text() or None, SchemaKind(header.kind),
                tuple(entries(self._lib.ls_schema_ancestor, header.ancestry_count, _String, _String.text)),
                tuple(entries(self._lib.ls_schema_applied, header.applied_count, _Entry,
                              lambda item: AppliedSchema(item.name.text(), item.detail.text() or None))),
                tuple(entries(self._lib.ls_schema_property, header.property_count, _Property,
                              lambda item: PropertyInfo(item.name.text(), item.type_name.text() or None,
                                                        PropertyKind(item.kind), PropertyFlags(item.flags)))),
            )


class EditSession(_Owner):
    """An ordered, single-use transaction. The native batch retains each input."""

    def __init__(self, stage: Stage, layer: Layer | None = None, *, target: EditTarget | None = None):
        if target is not None and (target._stage is not stage or layer is not None):
            raise ValueError("select one target belonging to this stage")
        self._target = target
        if layer is not None:
            stage._check_layer(layer)
        self._stage = stage
        self._layer = layer
        lib = stage._lib
        batch, error = c.c_void_p(), c.c_void_p()
        with stage._borrow():
            _check(lib, lib.ls_edit_batch_create(c.byref(batch), c.byref(error)), error)
        super().__init__(lib, batch, lib.ls_edit_batch_free)

    def _append(self, operation, *args):
        error = c.c_void_p()
        with self._borrow() as batch:
            _check(self._lib, operation(batch, *args, c.byref(error)), error)

    def _scene(self, name: str, strings: tuple[str, ...], *args):
        inputs = _Inputs()
        self._append(getattr(self._lib, "ls_edit_" + name),
                     *(inputs.string(text) for text in strings), *args)

    def add(self, edit: MetadataEdit | DefinePrimEdit | ApplySchemaEdit | CreateAttributeEdit | SetTargetsEdit | ValueEdit):
        """Append an operation accepted by Stage.apply_edits without committing it."""
        lib = self._lib
        inputs = _Inputs()
        path = inputs.string(edit.path)

        if isinstance(edit, DefinePrimEdit):
            self._append(lib.ls_edit_define_prim, path, inputs.string(edit.schema))
        elif isinstance(edit, ApplySchemaEdit):
            instance = _String() if edit.instance is None else inputs.string(edit.instance)
            self._append(lib.ls_edit_apply_api, path, inputs.string(edit.schema), instance)
        elif isinstance(edit, CreateAttributeEdit):
            self._append(lib.ls_edit_create_attribute, path, inputs.string(edit.type_name),
                         edit.uniform, edit.custom)
        elif isinstance(edit, SetTargetsEdit):
            paths = (_String * len(edit.targets))(*(inputs.string(t) for t in edit.targets))
            self._append(lib.ls_edit_set_targets, path, paths, len(paths))
        elif isinstance(edit, MetadataEdit):
            field, key = inputs.string(edit.field), inputs.string(edit.key_path)
            if edit.value is None:
                self._append(lib.ls_edit_metadata, path, field, key, None)
            else:
                with _encode_metadata(lib, edit.value) as value:
                    self._append(lib.ls_edit_metadata, path, field, key, value)
        elif isinstance(edit, ValueEdit):
            time = _Time.from_optional(edit.time)
            if isinstance(edit.value, NumericValue):
                if edit.value._lib is not lib:
                    raise ValueError("numeric values must come from the same native library")
                with edit.value._borrow() as numeric:
                    self._append(lib.ls_edit_set_numeric, path, time, numeric)
            else:
                self._append(lib.ls_edit_set_scalar, path, time, inputs.scalar(edit.value))
        else:
            raise TypeError("expected a stage edit")

    def set_sublayers(self, entries):
        """Replace all sublayers on a direct local target. Pass an empty iterable to clear."""
        inputs = _Inputs()
        rows = [_Sublayer(inputs.string(e.asset), e.offset, e.scale) for e in entries]
        self._append(self._lib.ls_edit_set_sublayers, (_Sublayer * len(rows))(*rows), len(rows))

    def define_prim(self, path: str, schema: str = "") -> PrimEdit:
        """Define a prim and any missing ancestors in this edit."""
        self.add(DefinePrimEdit(path, schema))
        return self.prim(path)

    # BEGIN generated definitions
    # Generated by bindings/generate.py from OpenUSD registry.json. Do not edit.

    def define_backdrop(self, path: str) -> BackdropEdit:
        """Define a Backdrop in this edit."""
        self.add(DefinePrimEdit(path, "Backdrop"))
        return BackdropEdit(self, path)

    def backdrop(self, path: str) -> BackdropEdit:
        """Address an existing or pending Backdrop without defining it."""
        return BackdropEdit(self, path)

    def define_blend_shape(self, path: str) -> BlendShapeEdit:
        """Define a BlendShape in this edit."""
        self.add(DefinePrimEdit(path, "BlendShape"))
        return BlendShapeEdit(self, path)

    def blend_shape(self, path: str) -> BlendShapeEdit:
        """Address an existing or pending BlendShape without defining it."""
        return BlendShapeEdit(self, path)

    def define_geom_subset(self, path: str) -> GeomSubsetEdit:
        """Define a GeomSubset in this edit."""
        self.add(DefinePrimEdit(path, "GeomSubset"))
        return GeomSubsetEdit(self, path)

    def geom_subset(self, path: str) -> GeomSubsetEdit:
        """Address an existing or pending GeomSubset without defining it."""
        return GeomSubsetEdit(self, path)

    def define_node_graph(self, path: str) -> NodeGraphEdit:
        """Define a NodeGraph in this edit."""
        self.add(DefinePrimEdit(path, "NodeGraph"))
        return NodeGraphEdit(self, path)

    def node_graph(self, path: str) -> NodeGraphEdit:
        """Address an existing or pending NodeGraph without defining it."""
        return NodeGraphEdit(self, path)

    def define_physics_collision_group(self, path: str) -> PhysicsCollisionGroupEdit:
        """Define a PhysicsCollisionGroup in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsCollisionGroup"))
        return PhysicsCollisionGroupEdit(self, path)

    def physics_collision_group(self, path: str) -> PhysicsCollisionGroupEdit:
        """Address an existing or pending PhysicsCollisionGroup without defining it."""
        return PhysicsCollisionGroupEdit(self, path)

    def define_physics_scene(self, path: str) -> PhysicsSceneEdit:
        """Define a PhysicsScene in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsScene"))
        return PhysicsSceneEdit(self, path)

    def physics_scene(self, path: str) -> PhysicsSceneEdit:
        """Address an existing or pending PhysicsScene without defining it."""
        return PhysicsSceneEdit(self, path)

    def define_render_pass(self, path: str) -> RenderPassEdit:
        """Define a RenderPass in this edit."""
        self.add(DefinePrimEdit(path, "RenderPass"))
        return RenderPassEdit(self, path)

    def render_pass(self, path: str) -> RenderPassEdit:
        """Address an existing or pending RenderPass without defining it."""
        return RenderPassEdit(self, path)

    def define_render_var(self, path: str) -> RenderVarEdit:
        """Define a RenderVar in this edit."""
        self.add(DefinePrimEdit(path, "RenderVar"))
        return RenderVarEdit(self, path)

    def render_var(self, path: str) -> RenderVarEdit:
        """Address an existing or pending RenderVar without defining it."""
        return RenderVarEdit(self, path)

    def define_shader(self, path: str, shader_id: str | None = None) -> ShaderEdit:
        """Define a Shader in this edit."""
        self.add(DefinePrimEdit(path, "Shader"))
        shader = ShaderEdit(self, path)
        if shader_id is not None:
            shader.info_id.set(shader_id)
        return shader

    def shader(self, path: str) -> ShaderEdit:
        """Address an existing or pending Shader without defining it."""
        return ShaderEdit(self, path)

    def define_skel_animation(self, path: str) -> SkelAnimationEdit:
        """Define a SkelAnimation in this edit."""
        self.add(DefinePrimEdit(path, "SkelAnimation"))
        return SkelAnimationEdit(self, path)

    def skel_animation(self, path: str) -> SkelAnimationEdit:
        """Address an existing or pending SkelAnimation without defining it."""
        return SkelAnimationEdit(self, path)

    def define_lod_distance_heuristic(self, path: str) -> LODDistanceHeuristicEdit:
        """Define a LODDistanceHeuristic in this edit."""
        self.add(DefinePrimEdit(path, "LODDistanceHeuristic"))
        return LODDistanceHeuristicEdit(self, path)

    def lod_distance_heuristic(self, path: str) -> LODDistanceHeuristicEdit:
        """Address an existing or pending LODDistanceHeuristic without defining it."""
        return LODDistanceHeuristicEdit(self, path)

    def define_lod_screen_size_heuristic(self, path: str) -> LODScreenSizeHeuristicEdit:
        """Define a LODScreenSizeHeuristic in this edit."""
        self.add(DefinePrimEdit(path, "LODScreenSizeHeuristic"))
        return LODScreenSizeHeuristicEdit(self, path)

    def lod_screen_size_heuristic(self, path: str) -> LODScreenSizeHeuristicEdit:
        """Address an existing or pending LODScreenSizeHeuristic without defining it."""
        return LODScreenSizeHeuristicEdit(self, path)

    def define_material(self, path: str) -> MaterialEdit:
        """Define a Material in this edit."""
        self.add(DefinePrimEdit(path, "Material"))
        return MaterialEdit(self, path)

    def material(self, path: str) -> MaterialEdit:
        """Address an existing or pending Material without defining it."""
        return MaterialEdit(self, path)

    def define_physics_joint(self, path: str) -> PhysicsJointEdit:
        """Define a PhysicsJoint in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsJoint"))
        return PhysicsJointEdit(self, path)

    def physics_joint(self, path: str) -> PhysicsJointEdit:
        """Address an existing or pending PhysicsJoint without defining it."""
        return PhysicsJointEdit(self, path)

    def define_render_product(self, path: str) -> RenderProductEdit:
        """Define a RenderProduct in this edit."""
        self.add(DefinePrimEdit(path, "RenderProduct"))
        return RenderProductEdit(self, path)

    def render_product(self, path: str) -> RenderProductEdit:
        """Address an existing or pending RenderProduct without defining it."""
        return RenderProductEdit(self, path)

    def define_render_settings(self, path: str) -> RenderSettingsEdit:
        """Define a RenderSettings in this edit."""
        self.add(DefinePrimEdit(path, "RenderSettings"))
        return RenderSettingsEdit(self, path)

    def render_settings(self, path: str) -> RenderSettingsEdit:
        """Address an existing or pending RenderSettings without defining it."""
        return RenderSettingsEdit(self, path)

    def define_scope(self, path: str) -> ScopeEdit:
        """Define a Scope in this edit."""
        self.add(DefinePrimEdit(path, "Scope"))
        return ScopeEdit(self, path)

    def scope(self, path: str) -> ScopeEdit:
        """Address an existing or pending Scope without defining it."""
        return ScopeEdit(self, path)

    def define_camera(self, path: str) -> CameraEdit:
        """Define a Camera in this edit."""
        self.add(DefinePrimEdit(path, "Camera"))
        return CameraEdit(self, path)

    def camera(self, path: str) -> CameraEdit:
        """Address an existing or pending Camera without defining it."""
        return CameraEdit(self, path)

    def define_light_filter(self, path: str) -> LightFilterEdit:
        """Define a LightFilter in this edit."""
        self.add(DefinePrimEdit(path, "LightFilter"))
        return LightFilterEdit(self, path)

    def light_filter(self, path: str) -> LightFilterEdit:
        """Address an existing or pending LightFilter without defining it."""
        return LightFilterEdit(self, path)

    def define_physics_distance_joint(self, path: str) -> PhysicsDistanceJointEdit:
        """Define a PhysicsDistanceJoint in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsDistanceJoint"))
        return PhysicsDistanceJointEdit(self, path)

    def physics_distance_joint(self, path: str) -> PhysicsDistanceJointEdit:
        """Address an existing or pending PhysicsDistanceJoint without defining it."""
        return PhysicsDistanceJointEdit(self, path)

    def define_physics_fixed_joint(self, path: str) -> PhysicsFixedJointEdit:
        """Define a PhysicsFixedJoint in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsFixedJoint"))
        return PhysicsFixedJointEdit(self, path)

    def physics_fixed_joint(self, path: str) -> PhysicsFixedJointEdit:
        """Address an existing or pending PhysicsFixedJoint without defining it."""
        return PhysicsFixedJointEdit(self, path)

    def define_physics_prismatic_joint(self, path: str) -> PhysicsPrismaticJointEdit:
        """Define a PhysicsPrismaticJoint in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsPrismaticJoint"))
        return PhysicsPrismaticJointEdit(self, path)

    def physics_prismatic_joint(self, path: str) -> PhysicsPrismaticJointEdit:
        """Address an existing or pending PhysicsPrismaticJoint without defining it."""
        return PhysicsPrismaticJointEdit(self, path)

    def define_physics_revolute_joint(self, path: str) -> PhysicsRevoluteJointEdit:
        """Define a PhysicsRevoluteJoint in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsRevoluteJoint"))
        return PhysicsRevoluteJointEdit(self, path)

    def physics_revolute_joint(self, path: str) -> PhysicsRevoluteJointEdit:
        """Address an existing or pending PhysicsRevoluteJoint without defining it."""
        return PhysicsRevoluteJointEdit(self, path)

    def define_physics_spherical_joint(self, path: str) -> PhysicsSphericalJointEdit:
        """Define a PhysicsSphericalJoint in this edit."""
        self.add(DefinePrimEdit(path, "PhysicsSphericalJoint"))
        return PhysicsSphericalJointEdit(self, path)

    def physics_spherical_joint(self, path: str) -> PhysicsSphericalJointEdit:
        """Address an existing or pending PhysicsSphericalJoint without defining it."""
        return PhysicsSphericalJointEdit(self, path)

    def define_plugin_light(self, path: str) -> PluginLightEdit:
        """Define a PluginLight in this edit."""
        self.add(DefinePrimEdit(path, "PluginLight"))
        return PluginLightEdit(self, path)

    def plugin_light(self, path: str) -> PluginLightEdit:
        """Address an existing or pending PluginLight without defining it."""
        return PluginLightEdit(self, path)

    def define_spatial_audio(self, path: str) -> SpatialAudioEdit:
        """Define a SpatialAudio in this edit."""
        self.add(DefinePrimEdit(path, "SpatialAudio"))
        return SpatialAudioEdit(self, path)

    def spatial_audio(self, path: str) -> SpatialAudioEdit:
        """Address an existing or pending SpatialAudio without defining it."""
        return SpatialAudioEdit(self, path)

    def define_xform(self, path: str) -> XformEdit:
        """Define a Xform in this edit."""
        self.add(DefinePrimEdit(path, "Xform"))
        return XformEdit(self, path)

    def xform(self, path: str) -> XformEdit:
        """Address an existing or pending Xform without defining it."""
        return XformEdit(self, path)

    def define_distant_light(self, path: str) -> DistantLightEdit:
        """Define a DistantLight in this edit."""
        self.add(DefinePrimEdit(path, "DistantLight"))
        return DistantLightEdit(self, path)

    def distant_light(self, path: str) -> DistantLightEdit:
        """Address an existing or pending DistantLight without defining it."""
        return DistantLightEdit(self, path)

    def define_dome_light(self, path: str) -> DomeLightEdit:
        """Define a DomeLight in this edit."""
        self.add(DefinePrimEdit(path, "DomeLight"))
        return DomeLightEdit(self, path)

    def dome_light(self, path: str) -> DomeLightEdit:
        """Address an existing or pending DomeLight without defining it."""
        return DomeLightEdit(self, path)

    def define_dome_light_1(self, path: str) -> DomeLight_1Edit:
        """Define a DomeLight_1 in this edit."""
        self.add(DefinePrimEdit(path, "DomeLight_1"))
        return DomeLight_1Edit(self, path)

    def dome_light_1(self, path: str) -> DomeLight_1Edit:
        """Address an existing or pending DomeLight_1 without defining it."""
        return DomeLight_1Edit(self, path)

    def define_generative_procedural(self, path: str) -> GenerativeProceduralEdit:
        """Define a GenerativeProcedural in this edit."""
        self.add(DefinePrimEdit(path, "GenerativeProcedural"))
        return GenerativeProceduralEdit(self, path)

    def generative_procedural(self, path: str) -> GenerativeProceduralEdit:
        """Address an existing or pending GenerativeProcedural without defining it."""
        return GenerativeProceduralEdit(self, path)

    def define_geometry_light(self, path: str) -> GeometryLightEdit:
        """Define a GeometryLight in this edit."""
        self.add(DefinePrimEdit(path, "GeometryLight"))
        return GeometryLightEdit(self, path)

    def geometry_light(self, path: str) -> GeometryLightEdit:
        """Address an existing or pending GeometryLight without defining it."""
        return GeometryLightEdit(self, path)

    def define_plugin_light_filter(self, path: str) -> PluginLightFilterEdit:
        """Define a PluginLightFilter in this edit."""
        self.add(DefinePrimEdit(path, "PluginLightFilter"))
        return PluginLightFilterEdit(self, path)

    def plugin_light_filter(self, path: str) -> PluginLightFilterEdit:
        """Address an existing or pending PluginLightFilter without defining it."""
        return PluginLightFilterEdit(self, path)

    def define_point_instancer(self, path: str) -> PointInstancerEdit:
        """Define a PointInstancer in this edit."""
        self.add(DefinePrimEdit(path, "PointInstancer"))
        return PointInstancerEdit(self, path)

    def point_instancer(self, path: str) -> PointInstancerEdit:
        """Address an existing or pending PointInstancer without defining it."""
        return PointInstancerEdit(self, path)

    def define_skel_root(self, path: str) -> SkelRootEdit:
        """Define a SkelRoot in this edit."""
        self.add(DefinePrimEdit(path, "SkelRoot"))
        return SkelRootEdit(self, path)

    def skel_root(self, path: str) -> SkelRootEdit:
        """Address an existing or pending SkelRoot without defining it."""
        return SkelRootEdit(self, path)

    def define_skeleton(self, path: str) -> SkeletonEdit:
        """Define a Skeleton in this edit."""
        self.add(DefinePrimEdit(path, "Skeleton"))
        return SkeletonEdit(self, path)

    def skeleton(self, path: str) -> SkeletonEdit:
        """Address an existing or pending Skeleton without defining it."""
        return SkeletonEdit(self, path)

    def define_capsule(self, path: str) -> CapsuleEdit:
        """Define a Capsule in this edit."""
        self.add(DefinePrimEdit(path, "Capsule"))
        return CapsuleEdit(self, path)

    def capsule(self, path: str) -> CapsuleEdit:
        """Address an existing or pending Capsule without defining it."""
        return CapsuleEdit(self, path)

    def define_capsule_1(self, path: str) -> Capsule_1Edit:
        """Define a Capsule_1 in this edit."""
        self.add(DefinePrimEdit(path, "Capsule_1"))
        return Capsule_1Edit(self, path)

    def capsule_1(self, path: str) -> Capsule_1Edit:
        """Address an existing or pending Capsule_1 without defining it."""
        return Capsule_1Edit(self, path)

    def define_cone(self, path: str) -> ConeEdit:
        """Define a Cone in this edit."""
        self.add(DefinePrimEdit(path, "Cone"))
        return ConeEdit(self, path)

    def cone(self, path: str) -> ConeEdit:
        """Address an existing or pending Cone without defining it."""
        return ConeEdit(self, path)

    def define_cube(self, path: str) -> CubeEdit:
        """Define a Cube in this edit."""
        self.add(DefinePrimEdit(path, "Cube"))
        return CubeEdit(self, path)

    def cube(self, path: str) -> CubeEdit:
        """Address an existing or pending Cube without defining it."""
        return CubeEdit(self, path)

    def define_cylinder(self, path: str) -> CylinderEdit:
        """Define a Cylinder in this edit."""
        self.add(DefinePrimEdit(path, "Cylinder"))
        return CylinderEdit(self, path)

    def cylinder(self, path: str) -> CylinderEdit:
        """Address an existing or pending Cylinder without defining it."""
        return CylinderEdit(self, path)

    def define_cylinder_light(self, path: str) -> CylinderLightEdit:
        """Define a CylinderLight in this edit."""
        self.add(DefinePrimEdit(path, "CylinderLight"))
        return CylinderLightEdit(self, path)

    def cylinder_light(self, path: str) -> CylinderLightEdit:
        """Address an existing or pending CylinderLight without defining it."""
        return CylinderLightEdit(self, path)

    def define_cylinder_1(self, path: str) -> Cylinder_1Edit:
        """Define a Cylinder_1 in this edit."""
        self.add(DefinePrimEdit(path, "Cylinder_1"))
        return Cylinder_1Edit(self, path)

    def cylinder_1(self, path: str) -> Cylinder_1Edit:
        """Address an existing or pending Cylinder_1 without defining it."""
        return Cylinder_1Edit(self, path)

    def define_disk_light(self, path: str) -> DiskLightEdit:
        """Define a DiskLight in this edit."""
        self.add(DefinePrimEdit(path, "DiskLight"))
        return DiskLightEdit(self, path)

    def disk_light(self, path: str) -> DiskLightEdit:
        """Address an existing or pending DiskLight without defining it."""
        return DiskLightEdit(self, path)

    def define_particle_field(self, path: str) -> ParticleFieldEdit:
        """Define a ParticleField in this edit."""
        self.add(DefinePrimEdit(path, "ParticleField"))
        return ParticleFieldEdit(self, path)

    def particle_field(self, path: str) -> ParticleFieldEdit:
        """Address an existing or pending ParticleField without defining it."""
        return ParticleFieldEdit(self, path)

    def define_plane(self, path: str) -> PlaneEdit:
        """Define a Plane in this edit."""
        self.add(DefinePrimEdit(path, "Plane"))
        return PlaneEdit(self, path)

    def plane(self, path: str) -> PlaneEdit:
        """Address an existing or pending Plane without defining it."""
        return PlaneEdit(self, path)

    def define_portal_light(self, path: str) -> PortalLightEdit:
        """Define a PortalLight in this edit."""
        self.add(DefinePrimEdit(path, "PortalLight"))
        return PortalLightEdit(self, path)

    def portal_light(self, path: str) -> PortalLightEdit:
        """Address an existing or pending PortalLight without defining it."""
        return PortalLightEdit(self, path)

    def define_rect_light(self, path: str) -> RectLightEdit:
        """Define a RectLight in this edit."""
        self.add(DefinePrimEdit(path, "RectLight"))
        return RectLightEdit(self, path)

    def rect_light(self, path: str) -> RectLightEdit:
        """Address an existing or pending RectLight without defining it."""
        return RectLightEdit(self, path)

    def define_sphere(self, path: str) -> SphereEdit:
        """Define a Sphere in this edit."""
        self.add(DefinePrimEdit(path, "Sphere"))
        return SphereEdit(self, path)

    def sphere(self, path: str) -> SphereEdit:
        """Address an existing or pending Sphere without defining it."""
        return SphereEdit(self, path)

    def define_sphere_light(self, path: str) -> SphereLightEdit:
        """Define a SphereLight in this edit."""
        self.add(DefinePrimEdit(path, "SphereLight"))
        return SphereLightEdit(self, path)

    def sphere_light(self, path: str) -> SphereLightEdit:
        """Address an existing or pending SphereLight without defining it."""
        return SphereLightEdit(self, path)

    def define_volume(self, path: str) -> VolumeEdit:
        """Define a Volume in this edit."""
        self.add(DefinePrimEdit(path, "Volume"))
        return VolumeEdit(self, path)

    def volume(self, path: str) -> VolumeEdit:
        """Address an existing or pending Volume without defining it."""
        return VolumeEdit(self, path)

    def define_mesh(self, path: str) -> MeshEdit:
        """Define a Mesh in this edit."""
        self.add(DefinePrimEdit(path, "Mesh"))
        return MeshEdit(self, path)

    def mesh(self, path: str) -> MeshEdit:
        """Address an existing or pending Mesh without defining it."""
        return MeshEdit(self, path)

    def define_nurbs_patch(self, path: str) -> NurbsPatchEdit:
        """Define a NurbsPatch in this edit."""
        self.add(DefinePrimEdit(path, "NurbsPatch"))
        return NurbsPatchEdit(self, path)

    def nurbs_patch(self, path: str) -> NurbsPatchEdit:
        """Address an existing or pending NurbsPatch without defining it."""
        return NurbsPatchEdit(self, path)

    def define_particle_field3_d_gaussian_splat(self, path: str) -> ParticleField3DGaussianSplatEdit:
        """Define a ParticleField3DGaussianSplat in this edit."""
        self.add(DefinePrimEdit(path, "ParticleField3DGaussianSplat"))
        return ParticleField3DGaussianSplatEdit(self, path)

    def particle_field3_d_gaussian_splat(self, path: str) -> ParticleField3DGaussianSplatEdit:
        """Address an existing or pending ParticleField3DGaussianSplat without defining it."""
        return ParticleField3DGaussianSplatEdit(self, path)

    def define_points(self, path: str) -> PointsEdit:
        """Define a Points in this edit."""
        self.add(DefinePrimEdit(path, "Points"))
        return PointsEdit(self, path)

    def points(self, path: str) -> PointsEdit:
        """Address an existing or pending Points without defining it."""
        return PointsEdit(self, path)

    def define_tet_mesh(self, path: str) -> TetMeshEdit:
        """Define a TetMesh in this edit."""
        self.add(DefinePrimEdit(path, "TetMesh"))
        return TetMeshEdit(self, path)

    def tet_mesh(self, path: str) -> TetMeshEdit:
        """Address an existing or pending TetMesh without defining it."""
        return TetMeshEdit(self, path)

    def define_basis_curves(self, path: str) -> BasisCurvesEdit:
        """Define a BasisCurves in this edit."""
        self.add(DefinePrimEdit(path, "BasisCurves"))
        return BasisCurvesEdit(self, path)

    def basis_curves(self, path: str) -> BasisCurvesEdit:
        """Address an existing or pending BasisCurves without defining it."""
        return BasisCurvesEdit(self, path)

    def define_field3_d_asset(self, path: str) -> Field3DAssetEdit:
        """Define a Field3DAsset in this edit."""
        self.add(DefinePrimEdit(path, "Field3DAsset"))
        return Field3DAssetEdit(self, path)

    def field3_d_asset(self, path: str) -> Field3DAssetEdit:
        """Address an existing or pending Field3DAsset without defining it."""
        return Field3DAssetEdit(self, path)

    def define_hermite_curves(self, path: str) -> HermiteCurvesEdit:
        """Define a HermiteCurves in this edit."""
        self.add(DefinePrimEdit(path, "HermiteCurves"))
        return HermiteCurvesEdit(self, path)

    def hermite_curves(self, path: str) -> HermiteCurvesEdit:
        """Address an existing or pending HermiteCurves without defining it."""
        return HermiteCurvesEdit(self, path)

    def define_nurbs_curves(self, path: str) -> NurbsCurvesEdit:
        """Define a NurbsCurves in this edit."""
        self.add(DefinePrimEdit(path, "NurbsCurves"))
        return NurbsCurvesEdit(self, path)

    def nurbs_curves(self, path: str) -> NurbsCurvesEdit:
        """Address an existing or pending NurbsCurves without defining it."""
        return NurbsCurvesEdit(self, path)

    def define_open_vdb_asset(self, path: str) -> OpenVDBAssetEdit:
        """Define a OpenVDBAsset in this edit."""
        self.add(DefinePrimEdit(path, "OpenVDBAsset"))
        return OpenVDBAssetEdit(self, path)

    def open_vdb_asset(self, path: str) -> OpenVDBAssetEdit:
        """Address an existing or pending OpenVDBAsset without defining it."""
        return OpenVDBAssetEdit(self, path)
    # END generated definitions

    def prim(self, path: str) -> PrimEdit:
        """Address an existing or pending prim. The stage checks it at commit."""
        return PrimEdit(self, path)

    def set_timing(self, start: float, end: float, *, time_codes_per_second: float, frames_per_second: float):
        """Author both endpoints and rates on the root layer."""
        self._append(self._lib.ls_edit_set_timing, start, end, time_codes_per_second, frames_per_second)

    def set_up_axis(self, axis: str):
        """Set the root layer's up axis to Y or Z."""
        self._scene("set_up_axis", (axis,))

    def set_meters_per_unit(self, meters: float):
        """Set the root layer's positive, finite scale in meters."""
        self._scene("set_meters_per_unit", (), meters)

    def commit(self) -> EditReceipt:
        """Apply the batch once and close it even if rejected."""
        with self._borrow() as batch:
            try:
                if self._target is not None:
                    return self._apply(self._target, batch)
                if self._layer is not None:
                    return self._apply(self._layer, batch)
                with self._stage.root_layer() as root:
                    return self._apply(root, batch)
            finally:
                self.close()

    def _apply(self, layer, batch):
        with self._stage._borrow(), layer._borrow() as target, self._stage._owned_result(
            self._lib.ls_stage_apply_target if self._target is not None else self._lib.ls_stage_apply,
            target, batch,
        ) as result:
            return EditReceipt(self._lib, result)


@dataclass(frozen=True)
class PrimEdit:
    """An absolute prim path bound to one open edit session."""

    _session: EditSession
    path: str

    def set_metadata(self, field: str, value: MetadataValue, key_path: str = ""):
        """Author a whole field or a single dictionary key, preserving sibling keys."""
        if value is None:
            raise TypeError("use clear_metadata to clear an opinion")
        self._session.add(MetadataEdit(self.path, field, value, key_path))

    def clear_metadata(self, field: str, key_path: str = ""):
        """Erase the local field or key, revealing weaker opinions."""
        self._session.add(MetadataEdit(self.path, field, None, key_path))

    def make_default(self):
        """Use this top-level prim as the root layer's default prim."""
        self._session._scene("set_default_prim", (self.path,))

    def set_active(self, value: bool | None):
        """Author activity, or pass None to clear the local opinion."""
        self._session._scene("set_active", (self.path,), 2 if value is None else int(bool(value)))

    def set_instanceable(self, value: bool | None):
        """Author instanceability, or pass None to clear the local opinion."""
        self._session._scene("set_instanceable", (self.path,), 2 if value is None else int(bool(value)))

    def add_variant(self, set_name: str, variant: str):
        """Add a variant without selecting it."""
        self._session._scene("add_variant", (self.path, set_name, variant))

    def remove_api(self, name: str):
        """Remove the full applied name, including any instance suffix."""
        self._session._scene("remove_api", (self.path, name))

    def create_relationship(self, name: str, *, custom: bool = True):
        """Declare a relationship and leave its targets untouched."""
        self._session._scene("create_relationship", (f"{self.path}.{name}",), custom)

    def _arc(self, payload, asset, target, offset, scale, action):
        inputs = _Inputs()
        arc = _ArcEdit(inputs.string(asset), inputs.string(target), offset, scale, payload, action)
        self._session._scene("arc", (self.path,), arc)

    def add_reference(self, asset: str, target: str = "", *, offset=0, scale=1,
                      position=ListPosition.BACK_OF_PREPEND):
        """Add a reference. Use an empty asset for an internal arc."""
        self._arc(0, asset, target, offset, scale, ListPosition(position))

    def remove_reference(self, asset: str, target: str = "", *, offset=0, scale=1):
        """Remove the matching authored reference."""
        self._arc(0, asset, target, offset, scale, 4)

    def clear_references(self):
        """Clear the local reference list, exposing weaker opinions."""
        self._session._scene("clear_arcs", (self.path,), 0)

    def add_payload(self, asset: str, target: str = "", *, offset=0, scale=1,
                      position=ListPosition.BACK_OF_PREPEND):
        """Add a payload. Use an empty asset for an internal arc."""
        self._arc(1, asset, target, offset, scale, ListPosition(position))

    def remove_payload(self, asset: str, target: str = "", *, offset=0, scale=1):
        """Remove the matching authored payload."""
        self._arc(1, asset, target, offset, scale, 4)

    def clear_payloads(self):
        """Clear the local payload list, exposing weaker opinions."""
        self._session._scene("clear_arcs", (self.path,), 1)

    def set_variant_selection(self, set_name: str, variant: str | None):
        """Select a variant or pass None to clear the local opinion."""
        self._session._scene("set_variant_selection", (self.path, set_name, "" if variant is None else variant))

    def translate(self, x: float, y: float, z: float, *, time: float | None = None):
        """Set the local translate op, optionally at a stage time code."""
        self._session._scene("translate", (self.path,), _Time.from_optional(time), x, y, z)

    def set_tokens(self, name: str, values, *, time: float | None = None):
        """Copy an iterable of tokens into a declared token[] attribute."""
        if isinstance(values, str):
            raise TypeError("expected a sequence of tokens")
        inputs = _Inputs()
        items = [inputs.string(v) for v in values]
        self._session._append(self._session._lib.ls_edit_set_tokens, inputs.string(f"{self.path}.{name}"),
                              _Time.from_optional(time), (_String * len(items))(*items), len(items))

    def set(self, name: str, value: Scalar | NumericValue, *, time: float | None = None):
        """Set a declared attribute by USD name, retaining its value immediately."""
        self._session.add(ValueEdit(f"{self.path}.{name}", value, time))

    def clear_value(self, name: str, *, time: float | None = None):
        """Remove the local default or one sample at stage time."""
        self._session._scene("clear_value", (f"{self.path}.{name}",), _Time.from_optional(time))

    def clear_attribute(self, name: str):
        """Remove the local default, time samples and spline, revealing weaker opinions."""
        self._session._scene("clear_attribute", (f"{self.path}.{name}",))

    def block_value(self, name: str):
        """Replace local values and animation with a value block."""
        self._session._scene("block_value", (f"{self.path}.{name}",))

    def block_animation(self, name: str):
        """Suppress weaker animation while allowing a weaker static default."""
        self._session._scene("block_animation", (f"{self.path}.{name}",))

    def create_input(self, name: str, type_name: str) -> str:
        """Declare a typed shading input and return its absolute path for connections."""
        path = f"{self.path}.inputs:{name}"
        self._session._scene("create_port", (path, type_name))
        return path

    def create_output(self, name: str, type_name: str) -> str:
        """Declare a typed shading output and return its absolute path for connections."""
        path = f"{self.path}.outputs:{name}"
        self._session._scene("create_port", (path, type_name))
        return path

    def bind_material(self, material: str, *, purpose: str = "", strength: str = ""):
        """Bind a material path, applying MaterialBindingAPI if needed.

        Use strongerThanDescendants, weakerThanDescendants or empty for fallback.
        """
        self._session._scene("bind_material", (self.path, material, purpose, strength))

    def unbind_material(self, *, purpose: str = ""):
        """Block this prim's direct material binding for one purpose."""
        self._session._scene("unbind_material", (self.path, purpose))

    def set_shader_input(self, name: str, value: Scalar | NumericValue, *,
                         type_name: str | None = None, time: float | None = None):
        """Create or validate an input and set its value. Supply the USD type for scalars."""
        path = f"{self.path}.inputs:{name}"
        sample = _Time.from_optional(time)
        if isinstance(value, NumericValue):
            if value._lib is not self._session._lib:
                raise ValueError("numeric values must come from the same native library")
            if type_name is not None and type_name != value.layout.type_name:
                raise ValueError("type_name disagrees with numeric value")
            with value._borrow() as numeric:
                self._session._scene("set_shader_input_numeric", (path,), sample, numeric)
        else:
            if not type_name:
                raise TypeError("a scalar shader input requires type_name")
            inputs = _Inputs()
            self._session._scene("set_shader_input", (path, type_name), sample, inputs.scalar(value))

    def connect_to_source(self, port: str, source: str, *, type_name: str = "", mode: str = "replace"):
        """Connect inputs:name or outputs:name to an absolute source property path.

        Supply type_name to declare or validate the destination. Mode is replace,
        prepend or append. An absent source port inherits the destination type.
        """
        self._session._scene("connect_to_source", (f"{self.path}.{port}", source, type_name, mode))

    def disconnect_source(self, port: str, source: str = ""):
        """Disconnect one absolute source path or block all connections when omitted."""
        self._session._scene("disconnect_source", (f"{self.path}.{port}", source))

    def set_primvar(self, name: str, value: NumericValue, interpolation: str, *,
                    indices: Sequence[int] | None = None, element_size: int = 1):
        """Author a numeric default. Omit indices to block weaker array indexing.

        An empty sequence authors empty indices. Both buffers can be released
        after this call. Use set() for later time samples on a declared attribute.
        """
        if value._lib is not self._session._lib:
            raise ValueError("numeric values must come from the same native library")
        if type(element_size) is not int or not 0 < element_size < 2**31:
            raise ValueError("expected a positive 32-bit element size")
        sidecar = None
        if indices is not None:
            data = indices if isinstance(indices, array) and indices.typecode == "i" else array("i", indices)
            if data.itemsize != 4:
                raise ValueError("expected 32-bit indices")
            view = (c.c_int32 * len(data)).from_buffer(data)
            sidecar = _PrimvarIndices(view, len(data))
        inputs = _Inputs()
        with value._borrow() as numeric:
            self._session._append(self._session._lib.ls_edit_set_primvar,
                                  inputs.string(self.path), inputs.string(name), numeric,
                                  inputs.string(interpolation), element_size, sidecar)

    # BEGIN generated applications
    # Generated by bindings/generate.py from OpenUSD registry.json. Do not edit.

    def apply_accessibility(self, instance: str) -> AccessibilityEdit:
        """Apply AccessibilityAPI and edit its properties."""
        self.apply_api("AccessibilityAPI", instance)
        return AccessibilityEdit(self._session, self.path, instance)

    def apply_asset_previews(self) -> AssetPreviewsEdit:
        """Apply AssetPreviewsAPI and edit its properties."""
        self.apply_api("AssetPreviewsAPI")
        return AssetPreviewsEdit(self._session, self.path)

    def apply_authorship(self, instance: str) -> AuthorshipEdit:
        """Apply AuthorshipAPI and edit its properties."""
        self.apply_api("AuthorshipAPI", instance)
        return AuthorshipEdit(self._session, self.path, instance)

    def apply_back_plate(self, instance: str) -> BackPlateEdit:
        """Apply BackPlateAPI and edit its properties."""
        self.apply_api("BackPlateAPI", instance)
        return BackPlateEdit(self._session, self.path, instance)

    def apply_claims(self) -> ClaimsEdit:
        """Apply ClaimsAPI and edit its properties."""
        self.apply_api("ClaimsAPI")
        return ClaimsEdit(self._session, self.path)

    def apply_collection(self, instance: str) -> CollectionEdit:
        """Apply CollectionAPI and edit its properties."""
        self.apply_api("CollectionAPI", instance)
        return CollectionEdit(self._session, self.path, instance)

    def apply_color_space(self) -> ColorSpaceEdit:
        """Apply ColorSpaceAPI and edit its properties."""
        self.apply_api("ColorSpaceAPI")
        return ColorSpaceEdit(self._session, self.path)

    def apply_color_space_definition(self, instance: str) -> ColorSpaceDefinitionEdit:
        """Apply ColorSpaceDefinitionAPI and edit its properties."""
        self.apply_api("ColorSpaceDefinitionAPI", instance)
        return ColorSpaceDefinitionEdit(self._session, self.path, instance)

    def apply_coord_sys(self, instance: str) -> CoordSysEdit:
        """Apply CoordSysAPI and edit its properties."""
        self.apply_api("CoordSysAPI", instance)
        return CoordSysEdit(self._session, self.path, instance)

    def apply_geom_model(self) -> GeomModelEdit:
        """Apply GeomModelAPI and edit its properties."""
        self.apply_api("GeomModelAPI")
        return GeomModelEdit(self._session, self.path)

    def apply_hydra_generative_procedural(self) -> HydraGenerativeProceduralEdit:
        """Apply HydraGenerativeProceduralAPI and edit its properties."""
        self.apply_api("HydraGenerativeProceduralAPI")
        return HydraGenerativeProceduralEdit(self._session, self.path)

    def apply_hydra_prim(self) -> HydraPrimEdit:
        """Apply HydraPrimAPI and edit its properties."""
        self.apply_api("HydraPrimAPI")
        return HydraPrimEdit(self._session, self.path)

    def apply_hydra_render_pass(self) -> HydraRenderPassEdit:
        """Apply HydraRenderPassAPI and edit its properties."""
        self.apply_api("HydraRenderPassAPI")
        return HydraRenderPassEdit(self._session, self.path)

    def apply_lod_override(self) -> LODOverrideEdit:
        """Apply LODOverrideAPI and edit its properties."""
        self.apply_api("LODOverrideAPI")
        return LODOverrideEdit(self._session, self.path)

    def apply_lod_root(self) -> LODRootEdit:
        """Apply LODRootAPI and edit its properties."""
        self.apply_api("LODRootAPI")
        return LODRootEdit(self._session, self.path)

    def apply_light(self) -> LightEdit:
        """Apply LightAPI and edit its properties."""
        self.apply_api("LightAPI")
        return LightEdit(self._session, self.path)

    def apply_light_list(self) -> LightListEdit:
        """Apply LightListAPI and edit its properties."""
        self.apply_api("LightListAPI")
        return LightListEdit(self._session, self.path)

    def apply_list(self) -> ListEdit:
        """Apply ListAPI and edit its properties."""
        self.apply_api("ListAPI")
        return ListEdit(self._session, self.path)

    def apply_material_binding(self) -> MaterialBindingEdit:
        """Apply MaterialBindingAPI and edit its properties."""
        self.apply_api("MaterialBindingAPI")
        return MaterialBindingEdit(self._session, self.path)

    def apply_material_x_config(self) -> MaterialXConfigEdit:
        """Apply MaterialXConfigAPI and edit its properties."""
        self.apply_api("MaterialXConfigAPI")
        return MaterialXConfigEdit(self._session, self.path)

    def apply_mesh_light(self) -> MeshLightEdit:
        """Apply MeshLightAPI and edit its properties."""
        self.apply_api("MeshLightAPI")
        return MeshLightEdit(self._session, self.path)

    def apply_motion(self) -> MotionEdit:
        """Apply MotionAPI and edit its properties."""
        self.apply_api("MotionAPI")
        return MotionEdit(self._session, self.path)

    def apply_node_def(self) -> NodeDefEdit:
        """Apply NodeDefAPI and edit its properties."""
        self.apply_api("NodeDefAPI")
        return NodeDefEdit(self._session, self.path)

    def apply_node_graph_node(self) -> NodeGraphNodeEdit:
        """Apply NodeGraphNodeAPI and edit its properties."""
        self.apply_api("NodeGraphNodeAPI")
        return NodeGraphNodeEdit(self._session, self.path)

    def apply_particle_field_kernel_base(self) -> ParticleFieldKernelBaseEdit:
        """Apply ParticleFieldKernelBaseAPI and edit its properties."""
        self.apply_api("ParticleFieldKernelBaseAPI")
        return ParticleFieldKernelBaseEdit(self._session, self.path)

    def apply_particle_field_kernel_constant_surflet(self) -> ParticleFieldKernelConstantSurfletEdit:
        """Apply ParticleFieldKernelConstantSurfletAPI and edit its properties."""
        self.apply_api("ParticleFieldKernelConstantSurfletAPI")
        return ParticleFieldKernelConstantSurfletEdit(self._session, self.path)

    def apply_particle_field_kernel_gaussian_ellipsoid(self) -> ParticleFieldKernelGaussianEllipsoidEdit:
        """Apply ParticleFieldKernelGaussianEllipsoidAPI and edit its properties."""
        self.apply_api("ParticleFieldKernelGaussianEllipsoidAPI")
        return ParticleFieldKernelGaussianEllipsoidEdit(self._session, self.path)

    def apply_particle_field_kernel_gaussian_surflet(self) -> ParticleFieldKernelGaussianSurfletEdit:
        """Apply ParticleFieldKernelGaussianSurfletAPI and edit its properties."""
        self.apply_api("ParticleFieldKernelGaussianSurfletAPI")
        return ParticleFieldKernelGaussianSurfletEdit(self._session, self.path)

    def apply_particle_field_opacity_attribute(self) -> ParticleFieldOpacityAttributeEdit:
        """Apply ParticleFieldOpacityAttributeAPI and edit its properties."""
        self.apply_api("ParticleFieldOpacityAttributeAPI")
        return ParticleFieldOpacityAttributeEdit(self._session, self.path)

    def apply_particle_field_orientation_attribute(self) -> ParticleFieldOrientationAttributeEdit:
        """Apply ParticleFieldOrientationAttributeAPI and edit its properties."""
        self.apply_api("ParticleFieldOrientationAttributeAPI")
        return ParticleFieldOrientationAttributeEdit(self._session, self.path)

    def apply_particle_field_position_attribute(self) -> ParticleFieldPositionAttributeEdit:
        """Apply ParticleFieldPositionAttributeAPI and edit its properties."""
        self.apply_api("ParticleFieldPositionAttributeAPI")
        return ParticleFieldPositionAttributeEdit(self._session, self.path)

    def apply_particle_field_position_base(self) -> ParticleFieldPositionBaseEdit:
        """Apply ParticleFieldPositionBaseAPI and edit its properties."""
        self.apply_api("ParticleFieldPositionBaseAPI")
        return ParticleFieldPositionBaseEdit(self._session, self.path)

    def apply_particle_field_radiance_base(self) -> ParticleFieldRadianceBaseEdit:
        """Apply ParticleFieldRadianceBaseAPI and edit its properties."""
        self.apply_api("ParticleFieldRadianceBaseAPI")
        return ParticleFieldRadianceBaseEdit(self._session, self.path)

    def apply_particle_field_scale_attribute(self) -> ParticleFieldScaleAttributeEdit:
        """Apply ParticleFieldScaleAttributeAPI and edit its properties."""
        self.apply_api("ParticleFieldScaleAttributeAPI")
        return ParticleFieldScaleAttributeEdit(self._session, self.path)

    def apply_particle_field_spherical_harmonics_attribute(self) -> ParticleFieldSphericalHarmonicsAttributeEdit:
        """Apply ParticleFieldSphericalHarmonicsAttributeAPI and edit its properties."""
        self.apply_api("ParticleFieldSphericalHarmonicsAttributeAPI")
        return ParticleFieldSphericalHarmonicsAttributeEdit(self._session, self.path)

    def apply_physics_articulation_root(self) -> PhysicsArticulationRootEdit:
        """Apply PhysicsArticulationRootAPI and edit its properties."""
        self.apply_api("PhysicsArticulationRootAPI")
        return PhysicsArticulationRootEdit(self._session, self.path)

    def apply_physics_collision(self) -> PhysicsCollisionEdit:
        """Apply PhysicsCollisionAPI and edit its properties."""
        self.apply_api("PhysicsCollisionAPI")
        return PhysicsCollisionEdit(self._session, self.path)

    def apply_physics_drive(self, instance: str) -> PhysicsDriveEdit:
        """Apply PhysicsDriveAPI and edit its properties."""
        self.apply_api("PhysicsDriveAPI", instance)
        return PhysicsDriveEdit(self._session, self.path, instance)

    def apply_physics_filtered_pairs(self) -> PhysicsFilteredPairsEdit:
        """Apply PhysicsFilteredPairsAPI and edit its properties."""
        self.apply_api("PhysicsFilteredPairsAPI")
        return PhysicsFilteredPairsEdit(self._session, self.path)

    def apply_physics_limit(self, instance: str) -> PhysicsLimitEdit:
        """Apply PhysicsLimitAPI and edit its properties."""
        self.apply_api("PhysicsLimitAPI", instance)
        return PhysicsLimitEdit(self._session, self.path, instance)

    def apply_physics_mass(self) -> PhysicsMassEdit:
        """Apply PhysicsMassAPI and edit its properties."""
        self.apply_api("PhysicsMassAPI")
        return PhysicsMassEdit(self._session, self.path)

    def apply_physics_material(self) -> PhysicsMaterialEdit:
        """Apply PhysicsMaterialAPI and edit its properties."""
        self.apply_api("PhysicsMaterialAPI")
        return PhysicsMaterialEdit(self._session, self.path)

    def apply_physics_mesh_collision(self) -> PhysicsMeshCollisionEdit:
        """Apply PhysicsMeshCollisionAPI and edit its properties."""
        self.apply_api("PhysicsMeshCollisionAPI")
        return PhysicsMeshCollisionEdit(self._session, self.path)

    def apply_physics_rigid_body(self) -> PhysicsRigidBodyEdit:
        """Apply PhysicsRigidBodyAPI and edit its properties."""
        self.apply_api("PhysicsRigidBodyAPI")
        return PhysicsRigidBodyEdit(self._session, self.path)

    def apply_ri_material(self) -> RiMaterialEdit:
        """Apply RiMaterialAPI and edit its properties."""
        self.apply_api("RiMaterialAPI")
        return RiMaterialEdit(self._session, self.path)

    def apply_ri_spline(self) -> RiSplineEdit:
        """Apply RiSplineAPI and edit its properties."""
        self.apply_api("RiSplineAPI")
        return RiSplineEdit(self._session, self.path)

    def apply_scene_graph_prim(self) -> SceneGraphPrimEdit:
        """Apply SceneGraphPrimAPI and edit its properties."""
        self.apply_api("SceneGraphPrimAPI")
        return SceneGraphPrimEdit(self._session, self.path)

    def apply_semantics_labels(self, instance: str) -> SemanticsLabelsEdit:
        """Apply SemanticsLabelsAPI and edit its properties."""
        self.apply_api("SemanticsLabelsAPI", instance)
        return SemanticsLabelsEdit(self._session, self.path, instance)

    def apply_shadow(self) -> ShadowEdit:
        """Apply ShadowAPI and edit its properties."""
        self.apply_api("ShadowAPI")
        return ShadowEdit(self._session, self.path)

    def apply_shaping(self) -> ShapingEdit:
        """Apply ShapingAPI and edit its properties."""
        self.apply_api("ShapingAPI")
        return ShapingEdit(self._session, self.path)

    def apply_skel_binding(self) -> SkelBindingEdit:
        """Apply SkelBindingAPI and edit its properties."""
        self.apply_api("SkelBindingAPI")
        return SkelBindingEdit(self._session, self.path)

    def apply_statements(self) -> StatementsEdit:
        """Apply StatementsAPI and edit its properties."""
        self.apply_api("StatementsAPI")
        return StatementsEdit(self._session, self.path)

    def apply_visibility(self) -> VisibilityEdit:
        """Apply VisibilityAPI and edit its properties."""
        self.apply_api("VisibilityAPI")
        return VisibilityEdit(self._session, self.path)

    def apply_volume_light(self) -> VolumeLightEdit:
        """Apply VolumeLightAPI and edit its properties."""
        self.apply_api("VolumeLightAPI")
        return VolumeLightEdit(self._session, self.path)
    # END generated applications

    def apply_api(self, schema: str, instance: str | None = None):
        """Apply a registered API schema to this prim."""
        self._session.add(ApplySchemaEdit(self.path, schema, instance))

    def set_targets(self, name: str, *targets: str):
        """Replace the explicit targets of a relationship."""
        self._session.add(SetTargetsEdit(f"{self.path}.{name}", targets))

    def add_target(self, name: str, target: str, position: ListPosition = ListPosition.BACK_OF_PREPEND):
        """Add a target at the chosen list position."""
        self._session._scene("add_target", (f"{self.path}.{name}", target), ListPosition(position))

    def remove_target(self, name: str, target: str):
        """Remove a target, including one authored by a weaker layer."""
        self._session._scene("remove_target", (f"{self.path}.{name}", target))

    def clear_targets(self, name: str):
        """Clear the local target list to reveal weaker opinions."""
        self._session._scene("clear_targets", (f"{self.path}.{name}",))

    def set_connections(self, name: str, *sources: str):
        """Replace all connections. An explicit empty list hides weaker opinions."""
        inputs = _Inputs()
        paths = (_String * len(sources))(*(inputs.string(source) for source in sources))
        self._session._scene("set_connections", (f"{self.path}.{name}",), paths, len(paths))

    def add_connection(self, name: str, source: str, position: ListPosition = ListPosition.BACK_OF_PREPEND):
        """Add a connection at the chosen list position."""
        self._session._scene("add_connection", (f"{self.path}.{name}", source), ListPosition(position))

    def remove_connection(self, name: str, source: str):
        """Remove a connection, including one authored by a weaker layer."""
        self._session._scene("remove_connection", (f"{self.path}.{name}", source))

    def clear_connections(self, name: str):
        """Clear the local connection list to reveal weaker opinions."""
        self._session._scene("clear_connections", (f"{self.path}.{name}",))


_T = TypeVar("_T")


@dataclass(frozen=True)
class AttributeEdit(Generic[_T]):
    """A schema-declared attribute bound to an open edit session."""

    prim: PrimEdit
    name: str
    type_name: str
    _kind: ScalarKind | NumericKind
    _width: int

    def set(self, value: _T, *, time: float | None = None) -> None:
        """Copy a default or sample. Use row-major matrices and (x, y, z, w) quaternions."""
        if self.type_name == "token[]":
            self.prim.set_tokens(self.name, value, time=time)
        elif isinstance(self._kind, ScalarKind):
            expected = {
                ScalarKind.REAL: (float, int), ScalarKind.SIGNED: int, ScalarKind.BOOL: bool,
                ScalarKind.STRING: str, ScalarKind.TOKEN: str, ScalarKind.ASSET: str,
            }[self._kind]
            if not isinstance(value, expected) or (isinstance(value, bool) and self._kind != ScalarKind.BOOL):
                raise TypeError(f"{self.name} requires {self.type_name}")
            self.prim.set(self.name, Scalar(self._kind, value), time=time)
        elif isinstance(value, NumericValue):
            if value.layout.type_name != self.type_name:
                raise TypeError(f"{self.name} requires {self.type_name}")
            self.prim.set(self.name, value, time=time)
        else:
            data = self._pack(value)
            with NumericValue._from_components(self.prim._session._lib, self.type_name, self._kind, data) as numeric:
                self.prim.set(self.name, numeric, time=time)

    def _pack(self, value):
        # Python's array does not have a half type. A packed array('H')
        # carries raw bits, while sequences of numbers carry actual values.
        if isinstance(value, array):
            return value
        code, _ = _ARRAY_STORAGE[self._kind]
        data = array(code)
        groups = value if self.type_name.endswith("[]") else (value,)
        for item in groups:
            components = (item,) if self._width == 1 else item
            if isinstance(components, (str, bytes)) or len(components) != self._width:
                raise ValueError(f"{self.name} expects groups of {self._width} components")
            if self._kind == NumericKind.HALF_BITS:
                data.frombytes(struct.pack(f"={self._width}e", *components))
            else:
                data.extend(components)
        return data

    def block_animation(self) -> None:
        """Suppress weaker samples and splines while retaining the static fallback."""
        self.prim.block_animation(self.name)

    def clear(self, *, time: float | None = None) -> None:
        """Remove the local default or one sample."""
        self.prim.clear_value(self.name, time=time)


class _Field(Generic[_T]):
    """Only bind a property to a prim when the caller accesses it."""

    def __init__(self, name, type_name, kind, width=1):
        self.spec = name, type_name, kind, width

    @overload
    def __get__(self, prim: None, owner: type) -> _Field[_T]: ...

    @overload
    def __get__(self, prim: PrimEdit, owner: type | None = None) -> AttributeEdit[_T]: ...

    def __get__(self, prim, owner=None):
        if prim is None:
            return self
        name, kind, storage, width = self.spec
        if isinstance(prim, _InstanceEdit):
            name = name.format(instance=prim.instance)
        return AttributeEdit(prim, name, kind, storage, width)

    def __set__(self, prim, value):
        raise AttributeError("use .set(value) to author a schema attribute")


@dataclass(frozen=True)
class RelationshipEdit:
    """A schema-declared relationship bound to an open edit session."""

    prim: PrimEdit
    name: str

    def set_targets(self, *paths: str) -> None:
        """Replace the explicit list of target paths."""
        self.prim.set_targets(self.name, *paths)


@dataclass(frozen=True)
class _InstanceEdit(PrimEdit):
    instance: str


# BEGIN generated editors
# Generated by bindings/generate.py from OpenUSD registry.json. Do not edit.


class AccessibilityEdit(_InstanceEdit):
    """Edit AccessibilityAPI properties in one session."""
    description = _Field[str]("accessibility:{instance}:description", "string", ScalarKind.STRING)
    label = _Field[str]("accessibility:{instance}:label", "string", ScalarKind.STRING)
    priority = _Field[str]("accessibility:{instance}:priority", "token", ScalarKind.TOKEN)


class AssetPreviewsEdit(PrimEdit):
    """Edit AssetPreviewsAPI properties in one session."""


class AuthorshipEdit(_InstanceEdit):
    """Edit AuthorshipAPI properties in one session."""
    created = _Field[str]("authorship:{instance}:created", "string", ScalarKind.STRING)
    description = _Field[str]("authorship:{instance}:description", "string", ScalarKind.STRING)
    digital_source_type = _Field[str]("authorship:{instance}:digitalSourceType", "string", ScalarKind.STRING)
    instance_id = _Field[str]("authorship:{instance}:instanceID", "string", ScalarKind.STRING)
    software_package = _Field[str]("authorship:{instance}:softwarePackage", "string", ScalarKind.STRING)
    software_version = _Field[str]("authorship:{instance}:softwareVersion", "string", ScalarKind.STRING)
    usage_terms = _Field[str]("authorship:{instance}:usageTerms", "string", ScalarKind.STRING)


class BackPlateEdit(_InstanceEdit):
    """Edit BackPlateAPI properties in one session."""
    alpha_image = _Field[str]("backPlate:{instance}:alpha:image", "asset", ScalarKind.ASSET)
    depth_camera_space_offset = _Field[float]("backPlate:{instance}:depth:cameraSpaceOffset", "float", ScalarKind.REAL)
    depth_image = _Field[str]("backPlate:{instance}:depth:image", "asset", ScalarKind.ASSET)
    depth_min_offset = _Field[float]("backPlate:{instance}:depth:minOffset", "float", ScalarKind.REAL)
    depth_normalizing_factor = _Field[float]("backPlate:{instance}:depth:normalizingFactor", "float", ScalarKind.REAL)
    image = _Field[str]("backPlate:{instance}:image", "asset", ScalarKind.ASSET)
    luma_offset = _Field[Sequence[float] | array | NumericValue]("backPlate:{instance}:luma:offset", "float3", NumericKind.F32, 3)
    luma_power = _Field[Sequence[float] | array | NumericValue]("backPlate:{instance}:luma:power", "float3", NumericKind.F32, 3)
    luma_slope = _Field[Sequence[float] | array | NumericValue]("backPlate:{instance}:luma:slope", "float3", NumericKind.F32, 3)
    plate_visibility = _Field[str]("backPlate:{instance}:plateVisibility", "token", ScalarKind.TOKEN)
    rotate_xyz_tweak = _Field[Sequence[float] | array | NumericValue]("backPlate:{instance}:rotateXYZ:tweak", "float3", NumericKind.F32, 3)
    scale_tweak = _Field[Sequence[float] | array | NumericValue]("backPlate:{instance}:scale:tweak", "float2", NumericKind.F32, 2)
    translate_tweak = _Field[Sequence[float] | array | NumericValue]("backPlate:{instance}:translate:tweak", "float3", NumericKind.F32, 3)


class ClaimsEdit(PrimEdit):
    """Edit ClaimsAPI properties in one session."""


class CollectionEdit(_InstanceEdit):
    """Edit CollectionAPI properties in one session."""

    @property
    def excludes(self) -> RelationshipEdit:
        """Edit collection:{instance}:excludes targets."""
        return RelationshipEdit(self, f"collection:{self.instance}:excludes")

    expansion_rule = _Field[str]("collection:{instance}:expansionRule", "token", ScalarKind.TOKEN)
    include_root = _Field[bool]("collection:{instance}:includeRoot", "bool", ScalarKind.BOOL)

    @property
    def includes(self) -> RelationshipEdit:
        """Edit collection:{instance}:includes targets."""
        return RelationshipEdit(self, f"collection:{self.instance}:includes")

    mode = _Field[str]("collection:{instance}:mode", "token", ScalarKind.TOKEN)


class ColorSpaceEdit(PrimEdit):
    """Edit ColorSpaceAPI properties in one session."""
    color_space_name = _Field[str]("colorSpace:name", "token", ScalarKind.TOKEN)


class ColorSpaceDefinitionEdit(_InstanceEdit):
    """Edit ColorSpaceDefinitionAPI properties in one session."""
    blue_chroma = _Field[Sequence[float] | array | NumericValue]("colorSpaceDefinition:{instance}:blueChroma", "float2", NumericKind.F32, 2)
    gamma = _Field[float]("colorSpaceDefinition:{instance}:gamma", "float", ScalarKind.REAL)
    green_chroma = _Field[Sequence[float] | array | NumericValue]("colorSpaceDefinition:{instance}:greenChroma", "float2", NumericKind.F32, 2)
    linear_bias = _Field[float]("colorSpaceDefinition:{instance}:linearBias", "float", ScalarKind.REAL)
    name = _Field[str]("colorSpaceDefinition:{instance}:name", "token", ScalarKind.TOKEN)
    red_chroma = _Field[Sequence[float] | array | NumericValue]("colorSpaceDefinition:{instance}:redChroma", "float2", NumericKind.F32, 2)
    white_point = _Field[Sequence[float] | array | NumericValue]("colorSpaceDefinition:{instance}:whitePoint", "float2", NumericKind.F32, 2)


class CoordSysEdit(_InstanceEdit):
    """Edit CoordSysAPI properties in one session."""

    @property
    def binding(self) -> RelationshipEdit:
        """Edit coordSys:{instance}:binding targets."""
        return RelationshipEdit(self, f"coordSys:{self.instance}:binding")


class GeomModelEdit(PrimEdit):
    """Edit GeomModelAPI properties in one session."""
    model_apply_draw_mode = _Field[bool]("model:applyDrawMode", "bool", ScalarKind.BOOL)
    model_card_geometry = _Field[str]("model:cardGeometry", "token", ScalarKind.TOKEN)
    model_card_texture_x_neg = _Field[str]("model:cardTextureXNeg", "asset", ScalarKind.ASSET)
    model_card_texture_x_pos = _Field[str]("model:cardTextureXPos", "asset", ScalarKind.ASSET)
    model_card_texture_y_neg = _Field[str]("model:cardTextureYNeg", "asset", ScalarKind.ASSET)
    model_card_texture_y_pos = _Field[str]("model:cardTextureYPos", "asset", ScalarKind.ASSET)
    model_card_texture_z_neg = _Field[str]("model:cardTextureZNeg", "asset", ScalarKind.ASSET)
    model_card_texture_z_pos = _Field[str]("model:cardTextureZPos", "asset", ScalarKind.ASSET)
    model_card_visibility = _Field[str]("model:cardVisibility", "token", ScalarKind.TOKEN)
    model_draw_mode = _Field[str]("model:drawMode", "token", ScalarKind.TOKEN)
    model_draw_mode_color = _Field[Sequence[float] | array | NumericValue]("model:drawModeColor", "float3", NumericKind.F32, 3)


class HydraGenerativeProceduralEdit(PrimEdit):
    """Edit HydraGenerativeProceduralAPI properties in one session."""
    hd_gp_procedural_type = _Field[str]("primvars:hdGp:proceduralType", "token", ScalarKind.TOKEN)
    procedural_system = _Field[str]("proceduralSystem", "token", ScalarKind.TOKEN)


class HydraPrimEdit(PrimEdit):
    """Edit HydraPrimAPI properties in one session."""
    hydra_expand_instances = _Field[bool]("hydra:expandInstances", "bool", ScalarKind.BOOL)


class HydraRenderPassEdit(PrimEdit):
    """Edit HydraRenderPassAPI properties in one session."""
    hydra_renderer_name = _Field[str]("hydra:rendererName", "token", ScalarKind.TOKEN)


class LODOverrideEdit(PrimEdit):
    """Edit LODOverrideAPI properties in one session."""
    lod_override_index = _Field[float]("lod:override:index", "float", ScalarKind.REAL)
    lod_override_mode = _Field[str]("lod:override:mode", "token", ScalarKind.TOKEN)


class LODRootEdit(PrimEdit):
    """Edit LODRootAPI properties in one session."""
    lod_default_index = _Field[int]("lod:default:index", "int", ScalarKind.SIGNED)

    @property
    def lod_heuristics(self) -> RelationshipEdit:
        """Edit lod:heuristics targets."""
        return RelationshipEdit(self, "lod:heuristics")


class LightEdit(PrimEdit):
    """Edit LightAPI properties in one session."""
    color = _Field[Sequence[float] | array | NumericValue]("inputs:color", "color3f", NumericKind.F32, 3)
    color_temperature = _Field[float]("inputs:colorTemperature", "float", ScalarKind.REAL)
    diffuse = _Field[float]("inputs:diffuse", "float", ScalarKind.REAL)
    enable_color_temperature = _Field[bool]("inputs:enableColorTemperature", "bool", ScalarKind.BOOL)
    exposure = _Field[float]("inputs:exposure", "float", ScalarKind.REAL)
    intensity = _Field[float]("inputs:intensity", "float", ScalarKind.REAL)
    normalize = _Field[bool]("inputs:normalize", "bool", ScalarKind.BOOL)
    specular = _Field[float]("inputs:specular", "float", ScalarKind.REAL)

    @property
    def light_filters(self) -> RelationshipEdit:
        """Edit light:filters targets."""
        return RelationshipEdit(self, "light:filters")

    light_material_sync_mode = _Field[str]("light:materialSyncMode", "token", ScalarKind.TOKEN)
    light_shader_id = _Field[str]("light:shaderId", "token", ScalarKind.TOKEN)


class LightListEdit(PrimEdit):
    """Edit LightListAPI properties in one session."""

    @property
    def light_list(self) -> RelationshipEdit:
        """Edit lightList targets."""
        return RelationshipEdit(self, "lightList")

    light_list_cache_behavior = _Field[str]("lightList:cacheBehavior", "token", ScalarKind.TOKEN)


class ListEdit(PrimEdit):
    """Edit ListAPI properties in one session."""

    @property
    def light_list(self) -> RelationshipEdit:
        """Edit lightList targets."""
        return RelationshipEdit(self, "lightList")

    light_list_cache_behavior = _Field[str]("lightList:cacheBehavior", "token", ScalarKind.TOKEN)


class MaterialBindingEdit(PrimEdit):
    """Edit MaterialBindingAPI properties in one session."""


class MaterialXConfigEdit(PrimEdit):
    """Edit MaterialXConfigAPI properties in one session."""
    config_mtlx_version = _Field[str]("config:mtlx:version", "string", ScalarKind.STRING)


class MeshLightEdit(PrimEdit):
    """Edit MeshLightAPI properties in one session."""
    color = _Field[Sequence[float] | array | NumericValue]("inputs:color", "color3f", NumericKind.F32, 3)
    color_temperature = _Field[float]("inputs:colorTemperature", "float", ScalarKind.REAL)
    diffuse = _Field[float]("inputs:diffuse", "float", ScalarKind.REAL)
    enable_color_temperature = _Field[bool]("inputs:enableColorTemperature", "bool", ScalarKind.BOOL)
    exposure = _Field[float]("inputs:exposure", "float", ScalarKind.REAL)
    intensity = _Field[float]("inputs:intensity", "float", ScalarKind.REAL)
    normalize = _Field[bool]("inputs:normalize", "bool", ScalarKind.BOOL)
    specular = _Field[float]("inputs:specular", "float", ScalarKind.REAL)

    @property
    def light_filters(self) -> RelationshipEdit:
        """Edit light:filters targets."""
        return RelationshipEdit(self, "light:filters")

    light_material_sync_mode = _Field[str]("light:materialSyncMode", "token", ScalarKind.TOKEN)
    light_shader_id = _Field[str]("light:shaderId", "token", ScalarKind.TOKEN)


class MotionEdit(PrimEdit):
    """Edit MotionAPI properties in one session."""
    motion_blur_scale = _Field[float]("motion:blurScale", "float", ScalarKind.REAL)
    motion_nonlinear_sample_count = _Field[int]("motion:nonlinearSampleCount", "int", ScalarKind.SIGNED)
    motion_velocity_scale = _Field[float]("motion:velocityScale", "float", ScalarKind.REAL)


class NodeDefEdit(PrimEdit):
    """Edit NodeDefAPI properties in one session."""
    info_id = _Field[str]("info:id", "token", ScalarKind.TOKEN)
    info_implementation_source = _Field[str]("info:implementationSource", "token", ScalarKind.TOKEN)


class NodeGraphNodeEdit(PrimEdit):
    """Edit NodeGraphNodeAPI properties in one session."""
    ui_nodegraph_node_display_color = _Field[Sequence[float] | array | NumericValue]("ui:nodegraph:node:displayColor", "color3f", NumericKind.F32, 3)
    ui_nodegraph_node_doc_uri = _Field[str]("ui:nodegraph:node:docURI", "string", ScalarKind.STRING)
    ui_nodegraph_node_expansion_state = _Field[str]("ui:nodegraph:node:expansionState", "token", ScalarKind.TOKEN)
    ui_nodegraph_node_icon = _Field[str]("ui:nodegraph:node:icon", "asset", ScalarKind.ASSET)
    ui_nodegraph_node_pos = _Field[Sequence[float] | array | NumericValue]("ui:nodegraph:node:pos", "float2", NumericKind.F32, 2)
    ui_nodegraph_node_size = _Field[Sequence[float] | array | NumericValue]("ui:nodegraph:node:size", "float2", NumericKind.F32, 2)
    ui_nodegraph_node_stacking_order = _Field[int]("ui:nodegraph:node:stackingOrder", "int", ScalarKind.SIGNED)


class ParticleFieldKernelBaseEdit(PrimEdit):
    """Edit ParticleFieldKernelBaseAPI properties in one session."""


class ParticleFieldKernelConstantSurfletEdit(PrimEdit):
    """Edit ParticleFieldKernelConstantSurfletAPI properties in one session."""


class ParticleFieldKernelGaussianEllipsoidEdit(PrimEdit):
    """Edit ParticleFieldKernelGaussianEllipsoidAPI properties in one session."""


class ParticleFieldKernelGaussianSurfletEdit(PrimEdit):
    """Edit ParticleFieldKernelGaussianSurfletAPI properties in one session."""


class ParticleFieldOpacityAttributeEdit(PrimEdit):
    """Edit ParticleFieldOpacityAttributeAPI properties in one session."""
    opacities = _Field[Sequence[float] | array | NumericValue]("opacities", "float[]", NumericKind.F32, 1)
    opacitiesh = _Field[Sequence[float] | array | NumericValue]("opacitiesh", "half[]", NumericKind.HALF_BITS, 1)


class ParticleFieldOrientationAttributeEdit(PrimEdit):
    """Edit ParticleFieldOrientationAttributeAPI properties in one session."""
    orientations = _Field[Sequence[Sequence[float]] | array | NumericValue]("orientations", "quatf[]", NumericKind.F32, 4)
    orientationsh = _Field[Sequence[Sequence[float]] | array | NumericValue]("orientationsh", "quath[]", NumericKind.HALF_BITS, 4)


class ParticleFieldPositionAttributeEdit(PrimEdit):
    """Edit ParticleFieldPositionAttributeAPI properties in one session."""
    positions = _Field[Sequence[Sequence[float]] | array | NumericValue]("positions", "point3f[]", NumericKind.F32, 3)
    positionsh = _Field[Sequence[Sequence[float]] | array | NumericValue]("positionsh", "point3h[]", NumericKind.HALF_BITS, 3)


class ParticleFieldPositionBaseEdit(PrimEdit):
    """Edit ParticleFieldPositionBaseAPI properties in one session."""


class ParticleFieldRadianceBaseEdit(PrimEdit):
    """Edit ParticleFieldRadianceBaseAPI properties in one session."""


class ParticleFieldScaleAttributeEdit(PrimEdit):
    """Edit ParticleFieldScaleAttributeAPI properties in one session."""
    scales = _Field[Sequence[Sequence[float]] | array | NumericValue]("scales", "float3[]", NumericKind.F32, 3)
    scalesh = _Field[Sequence[Sequence[float]] | array | NumericValue]("scalesh", "half3[]", NumericKind.HALF_BITS, 3)


class ParticleFieldSphericalHarmonicsAttributeEdit(PrimEdit):
    """Edit ParticleFieldSphericalHarmonicsAttributeAPI properties in one session."""
    radiance_spherical_harmonics_coefficients = _Field[Sequence[Sequence[float]] | array | NumericValue]("radiance:sphericalHarmonicsCoefficients", "float3[]", NumericKind.F32, 3)
    radiance_spherical_harmonics_coefficientsh = _Field[Sequence[Sequence[float]] | array | NumericValue]("radiance:sphericalHarmonicsCoefficientsh", "half3[]", NumericKind.HALF_BITS, 3)
    radiance_spherical_harmonics_degree = _Field[int]("radiance:sphericalHarmonicsDegree", "int", ScalarKind.SIGNED)


class PhysicsArticulationRootEdit(PrimEdit):
    """Edit PhysicsArticulationRootAPI properties in one session."""


class PhysicsCollisionEdit(PrimEdit):
    """Edit PhysicsCollisionAPI properties in one session."""
    collision_enabled = _Field[bool]("physics:collisionEnabled", "bool", ScalarKind.BOOL)

    @property
    def simulation_owner(self) -> RelationshipEdit:
        """Edit physics:simulationOwner targets."""
        return RelationshipEdit(self, "physics:simulationOwner")


class PhysicsDriveEdit(_InstanceEdit):
    """Edit PhysicsDriveAPI properties in one session."""
    damping = _Field[float]("drive:{instance}:physics:damping", "float", ScalarKind.REAL)
    max_force = _Field[float]("drive:{instance}:physics:maxForce", "float", ScalarKind.REAL)
    stiffness = _Field[float]("drive:{instance}:physics:stiffness", "float", ScalarKind.REAL)
    target_position = _Field[float]("drive:{instance}:physics:targetPosition", "float", ScalarKind.REAL)
    target_velocity = _Field[float]("drive:{instance}:physics:targetVelocity", "float", ScalarKind.REAL)
    type = _Field[str]("drive:{instance}:physics:type", "token", ScalarKind.TOKEN)


class PhysicsFilteredPairsEdit(PrimEdit):
    """Edit PhysicsFilteredPairsAPI properties in one session."""

    @property
    def filtered_pairs(self) -> RelationshipEdit:
        """Edit physics:filteredPairs targets."""
        return RelationshipEdit(self, "physics:filteredPairs")


class PhysicsLimitEdit(_InstanceEdit):
    """Edit PhysicsLimitAPI properties in one session."""
    high = _Field[float]("limit:{instance}:physics:high", "float", ScalarKind.REAL)
    low = _Field[float]("limit:{instance}:physics:low", "float", ScalarKind.REAL)


class PhysicsMassEdit(PrimEdit):
    """Edit PhysicsMassAPI properties in one session."""
    center_of_mass = _Field[Sequence[float] | array | NumericValue]("physics:centerOfMass", "point3f", NumericKind.F32, 3)
    density = _Field[float]("physics:density", "float", ScalarKind.REAL)
    diagonal_inertia = _Field[Sequence[float] | array | NumericValue]("physics:diagonalInertia", "float3", NumericKind.F32, 3)
    mass = _Field[float]("physics:mass", "float", ScalarKind.REAL)
    principal_axes = _Field[Sequence[float] | array | NumericValue]("physics:principalAxes", "quatf", NumericKind.F32, 4)


class PhysicsMaterialEdit(PrimEdit):
    """Edit PhysicsMaterialAPI properties in one session."""
    density = _Field[float]("physics:density", "float", ScalarKind.REAL)
    dynamic_friction = _Field[float]("physics:dynamicFriction", "float", ScalarKind.REAL)
    restitution = _Field[float]("physics:restitution", "float", ScalarKind.REAL)
    static_friction = _Field[float]("physics:staticFriction", "float", ScalarKind.REAL)


class PhysicsMeshCollisionEdit(PrimEdit):
    """Edit PhysicsMeshCollisionAPI properties in one session."""
    approximation = _Field[str]("physics:approximation", "token", ScalarKind.TOKEN)


class PhysicsRigidBodyEdit(PrimEdit):
    """Edit PhysicsRigidBodyAPI properties in one session."""
    angular_velocity = _Field[Sequence[float] | array | NumericValue]("physics:angularVelocity", "vector3f", NumericKind.F32, 3)
    kinematic_enabled = _Field[bool]("physics:kinematicEnabled", "bool", ScalarKind.BOOL)
    rigid_body_enabled = _Field[bool]("physics:rigidBodyEnabled", "bool", ScalarKind.BOOL)

    @property
    def simulation_owner(self) -> RelationshipEdit:
        """Edit physics:simulationOwner targets."""
        return RelationshipEdit(self, "physics:simulationOwner")

    starts_asleep = _Field[bool]("physics:startsAsleep", "bool", ScalarKind.BOOL)
    velocity = _Field[Sequence[float] | array | NumericValue]("physics:velocity", "vector3f", NumericKind.F32, 3)


class RiMaterialEdit(PrimEdit):
    """Edit RiMaterialAPI properties in one session."""
    outputs_ri_displacement = _Field[str]("outputs:ri:displacement", "token", ScalarKind.TOKEN)
    outputs_ri_surface = _Field[str]("outputs:ri:surface", "token", ScalarKind.TOKEN)
    outputs_ri_volume = _Field[str]("outputs:ri:volume", "token", ScalarKind.TOKEN)


class RiSplineEdit(PrimEdit):
    """Edit RiSplineAPI properties in one session."""


class SceneGraphPrimEdit(PrimEdit):
    """Edit SceneGraphPrimAPI properties in one session."""
    ui_display_group = _Field[str]("ui:displayGroup", "token", ScalarKind.TOKEN)
    ui_display_name = _Field[str]("ui:displayName", "token", ScalarKind.TOKEN)


class SemanticsLabelsEdit(_InstanceEdit):
    """Edit SemanticsLabelsAPI properties in one session."""
    labels = _Field[Sequence[str]]("semantics:labels:{instance}", "token[]", ScalarKind.TOKEN)


class ShadowEdit(PrimEdit):
    """Edit ShadowAPI properties in one session."""
    shadow_color = _Field[Sequence[float] | array | NumericValue]("inputs:shadow:color", "color3f", NumericKind.F32, 3)
    shadow_distance = _Field[float]("inputs:shadow:distance", "float", ScalarKind.REAL)
    shadow_enable = _Field[bool]("inputs:shadow:enable", "bool", ScalarKind.BOOL)
    shadow_falloff = _Field[float]("inputs:shadow:falloff", "float", ScalarKind.REAL)
    shadow_falloff_gamma = _Field[float]("inputs:shadow:falloffGamma", "float", ScalarKind.REAL)


class ShapingEdit(PrimEdit):
    """Edit ShapingAPI properties in one session."""
    shaping_cone_angle = _Field[float]("inputs:shaping:cone:angle", "float", ScalarKind.REAL)
    shaping_cone_softness = _Field[float]("inputs:shaping:cone:softness", "float", ScalarKind.REAL)
    shaping_focus = _Field[float]("inputs:shaping:focus", "float", ScalarKind.REAL)
    shaping_focus_tint = _Field[Sequence[float] | array | NumericValue]("inputs:shaping:focusTint", "color3f", NumericKind.F32, 3)
    shaping_ies_angle_scale = _Field[float]("inputs:shaping:ies:angleScale", "float", ScalarKind.REAL)
    shaping_ies_file = _Field[str]("inputs:shaping:ies:file", "asset", ScalarKind.ASSET)
    shaping_ies_normalize = _Field[bool]("inputs:shaping:ies:normalize", "bool", ScalarKind.BOOL)


class SkelBindingEdit(PrimEdit):
    """Edit SkelBindingAPI properties in one session."""
    geom_bind_transform = _Field[Sequence[float] | array | NumericValue]("primvars:skel:geomBindTransform", "matrix4d", NumericKind.F64, 16)
    joint_indices = _Field[Sequence[int] | array | NumericValue]("primvars:skel:jointIndices", "int[]", NumericKind.I32, 1)
    joint_weights = _Field[Sequence[float] | array | NumericValue]("primvars:skel:jointWeights", "float[]", NumericKind.F32, 1)
    skinning_method = _Field[str]("primvars:skel:skinningMethod", "token", ScalarKind.TOKEN)

    @property
    def animation_source(self) -> RelationshipEdit:
        """Edit skel:animationSource targets."""
        return RelationshipEdit(self, "skel:animationSource")

    @property
    def blend_shape_targets(self) -> RelationshipEdit:
        """Edit skel:blendShapeTargets targets."""
        return RelationshipEdit(self, "skel:blendShapeTargets")

    blend_shapes = _Field[Sequence[str]]("skel:blendShapes", "token[]", ScalarKind.TOKEN)
    joints = _Field[Sequence[str]]("skel:joints", "token[]", ScalarKind.TOKEN)

    @property
    def skeleton(self) -> RelationshipEdit:
        """Edit skel:skeleton targets."""
        return RelationshipEdit(self, "skel:skeleton")


class StatementsEdit(PrimEdit):
    """Edit StatementsAPI properties in one session."""


class VisibilityEdit(PrimEdit):
    """Edit VisibilityAPI properties in one session."""
    guide_visibility = _Field[str]("guideVisibility", "token", ScalarKind.TOKEN)
    proxy_visibility = _Field[str]("proxyVisibility", "token", ScalarKind.TOKEN)
    render_visibility = _Field[str]("renderVisibility", "token", ScalarKind.TOKEN)


class VolumeLightEdit(PrimEdit):
    """Edit VolumeLightAPI properties in one session."""
    color = _Field[Sequence[float] | array | NumericValue]("inputs:color", "color3f", NumericKind.F32, 3)
    color_temperature = _Field[float]("inputs:colorTemperature", "float", ScalarKind.REAL)
    diffuse = _Field[float]("inputs:diffuse", "float", ScalarKind.REAL)
    enable_color_temperature = _Field[bool]("inputs:enableColorTemperature", "bool", ScalarKind.BOOL)
    exposure = _Field[float]("inputs:exposure", "float", ScalarKind.REAL)
    intensity = _Field[float]("inputs:intensity", "float", ScalarKind.REAL)
    normalize = _Field[bool]("inputs:normalize", "bool", ScalarKind.BOOL)
    specular = _Field[float]("inputs:specular", "float", ScalarKind.REAL)

    @property
    def light_filters(self) -> RelationshipEdit:
        """Edit light:filters targets."""
        return RelationshipEdit(self, "light:filters")

    light_material_sync_mode = _Field[str]("light:materialSyncMode", "token", ScalarKind.TOKEN)
    light_shader_id = _Field[str]("light:shaderId", "token", ScalarKind.TOKEN)


class BackdropEdit(PrimEdit):
    """Edit Backdrop properties in one session."""
    ui_description = _Field[str]("ui:description", "token", ScalarKind.TOKEN)


class BlendShapeEdit(PrimEdit):
    """Edit BlendShape properties in one session."""
    normal_offsets = _Field[Sequence[Sequence[float]] | array | NumericValue]("normalOffsets", "vector3f[]", NumericKind.F32, 3)
    offsets = _Field[Sequence[Sequence[float]] | array | NumericValue]("offsets", "vector3f[]", NumericKind.F32, 3)
    point_indices = _Field[Sequence[int] | array | NumericValue]("pointIndices", "int[]", NumericKind.I32, 1)


class GeomSubsetEdit(PrimEdit):
    """Edit GeomSubset properties in one session."""
    element_type = _Field[str]("elementType", "token", ScalarKind.TOKEN)
    family_name = _Field[str]("familyName", "token", ScalarKind.TOKEN)
    indices = _Field[Sequence[int] | array | NumericValue]("indices", "int[]", NumericKind.I32, 1)


class ImageableEdit(PrimEdit):
    """Edit Imageable properties in one session."""

    @property
    def proxy_prim(self) -> RelationshipEdit:
        """Edit proxyPrim targets."""
        return RelationshipEdit(self, "proxyPrim")

    purpose = _Field[str]("purpose", "token", ScalarKind.TOKEN)
    visibility = _Field[str]("visibility", "token", ScalarKind.TOKEN)


class LODHeuristicEdit(PrimEdit):
    """Edit LODHeuristic properties in one session."""
    lod_domain = _Field[str]("lod:domain", "token", ScalarKind.TOKEN)


class NodeGraphEdit(PrimEdit):
    """Edit NodeGraph properties in one session."""


class PhysicsCollisionGroupEdit(PrimEdit):
    """Edit PhysicsCollisionGroup properties in one session."""

    @property
    def filtered_groups(self) -> RelationshipEdit:
        """Edit physics:filteredGroups targets."""
        return RelationshipEdit(self, "physics:filteredGroups")

    invert_filtered_groups = _Field[bool]("physics:invertFilteredGroups", "bool", ScalarKind.BOOL)
    merge_group = _Field[str]("physics:mergeGroup", "string", ScalarKind.STRING)


class PhysicsSceneEdit(PrimEdit):
    """Edit PhysicsScene properties in one session."""
    gravity_direction = _Field[Sequence[float] | array | NumericValue]("physics:gravityDirection", "vector3f", NumericKind.F32, 3)
    gravity_magnitude = _Field[float]("physics:gravityMagnitude", "float", ScalarKind.REAL)


class RenderPassEdit(PrimEdit):
    """Edit RenderPass properties in one session."""
    file_name = _Field[str]("fileName", "asset", ScalarKind.ASSET)

    @property
    def input_passes(self) -> RelationshipEdit:
        """Edit inputPasses targets."""
        return RelationshipEdit(self, "inputPasses")

    pass_type = _Field[str]("passType", "token", ScalarKind.TOKEN)

    @property
    def render_source(self) -> RelationshipEdit:
        """Edit renderSource targets."""
        return RelationshipEdit(self, "renderSource")


class RenderSettingsBaseEdit(PrimEdit):
    """Edit RenderSettingsBase properties in one session."""
    aspect_ratio_conform_policy = _Field[str]("aspectRatioConformPolicy", "token", ScalarKind.TOKEN)

    @property
    def camera(self) -> RelationshipEdit:
        """Edit camera targets."""
        return RelationshipEdit(self, "camera")

    data_window_ndc = _Field[Sequence[float] | array | NumericValue]("dataWindowNDC", "float4", NumericKind.F32, 4)
    disable_depth_of_field = _Field[bool]("disableDepthOfField", "bool", ScalarKind.BOOL)
    disable_motion_blur = _Field[bool]("disableMotionBlur", "bool", ScalarKind.BOOL)
    instantaneous_shutter = _Field[bool]("instantaneousShutter", "bool", ScalarKind.BOOL)
    pixel_aspect_ratio = _Field[float]("pixelAspectRatio", "float", ScalarKind.REAL)
    resolution = _Field[Sequence[int] | array | NumericValue]("resolution", "int2", NumericKind.I32, 2)


class RenderVarEdit(PrimEdit):
    """Edit RenderVar properties in one session."""
    data_type = _Field[str]("dataType", "token", ScalarKind.TOKEN)
    source_name = _Field[str]("sourceName", "string", ScalarKind.STRING)
    source_type = _Field[str]("sourceType", "token", ScalarKind.TOKEN)


class ShaderEdit(PrimEdit):
    """Edit Shader properties in one session."""
    info_id = _Field[str]("info:id", "token", ScalarKind.TOKEN)
    info_implementation_source = _Field[str]("info:implementationSource", "token", ScalarKind.TOKEN)


class SkelAnimationEdit(PrimEdit):
    """Edit SkelAnimation properties in one session."""
    blend_shape_weights = _Field[Sequence[float] | array | NumericValue]("blendShapeWeights", "float[]", NumericKind.F32, 1)
    blend_shapes = _Field[Sequence[str]]("blendShapes", "token[]", ScalarKind.TOKEN)
    joints = _Field[Sequence[str]]("joints", "token[]", ScalarKind.TOKEN)
    rotations = _Field[Sequence[Sequence[float]] | array | NumericValue]("rotations", "quatf[]", NumericKind.F32, 4)
    scales = _Field[Sequence[Sequence[float]] | array | NumericValue]("scales", "half3[]", NumericKind.HALF_BITS, 3)
    translations = _Field[Sequence[Sequence[float]] | array | NumericValue]("translations", "float3[]", NumericKind.F32, 3)


class LODDistanceHeuristicEdit(LODHeuristicEdit):
    """Edit LODDistanceHeuristic properties in one session."""
    blend_thresholds = _Field[Sequence[float] | array | NumericValue]("blendThresholds", "float[]", NumericKind.F32, 1)

    @property
    def bounding_volume(self) -> RelationshipEdit:
        """Edit boundingVolume targets."""
        return RelationshipEdit(self, "boundingVolume")

    center = _Field[Sequence[float] | array | NumericValue]("center", "point3f", NumericKind.F32, 3)
    thresholds = _Field[Sequence[float] | array | NumericValue]("thresholds", "float[]", NumericKind.F32, 1)


class LODScreenSizeHeuristicEdit(LODHeuristicEdit):
    """Edit LODScreenSizeHeuristic properties in one session."""
    blend_thresholds = _Field[Sequence[float] | array | NumericValue]("blendThresholds", "float[]", NumericKind.F32, 1)

    @property
    def bounding_volume(self) -> RelationshipEdit:
        """Edit boundingVolume targets."""
        return RelationshipEdit(self, "boundingVolume")

    extent = _Field[Sequence[Sequence[float]] | array | NumericValue]("extent", "float3[]", NumericKind.F32, 3)
    projection_method = _Field[str]("projectionMethod", "token", ScalarKind.TOKEN)
    thresholds = _Field[Sequence[float] | array | NumericValue]("thresholds", "float[]", NumericKind.F32, 1)


class MaterialEdit(NodeGraphEdit):
    """Edit Material properties in one session."""
    outputs_displacement = _Field[str]("outputs:displacement", "token", ScalarKind.TOKEN)
    outputs_surface = _Field[str]("outputs:surface", "token", ScalarKind.TOKEN)
    outputs_volume = _Field[str]("outputs:volume", "token", ScalarKind.TOKEN)


class PhysicsJointEdit(ImageableEdit):
    """Edit PhysicsJoint properties in one session."""

    @property
    def body0(self) -> RelationshipEdit:
        """Edit physics:body0 targets."""
        return RelationshipEdit(self, "physics:body0")

    @property
    def body1(self) -> RelationshipEdit:
        """Edit physics:body1 targets."""
        return RelationshipEdit(self, "physics:body1")

    break_force = _Field[float]("physics:breakForce", "float", ScalarKind.REAL)
    break_torque = _Field[float]("physics:breakTorque", "float", ScalarKind.REAL)
    collision_enabled = _Field[bool]("physics:collisionEnabled", "bool", ScalarKind.BOOL)
    exclude_from_articulation = _Field[bool]("physics:excludeFromArticulation", "bool", ScalarKind.BOOL)
    joint_enabled = _Field[bool]("physics:jointEnabled", "bool", ScalarKind.BOOL)
    local_pos0 = _Field[Sequence[float] | array | NumericValue]("physics:localPos0", "point3f", NumericKind.F32, 3)
    local_pos1 = _Field[Sequence[float] | array | NumericValue]("physics:localPos1", "point3f", NumericKind.F32, 3)
    local_rot0 = _Field[Sequence[float] | array | NumericValue]("physics:localRot0", "quatf", NumericKind.F32, 4)
    local_rot1 = _Field[Sequence[float] | array | NumericValue]("physics:localRot1", "quatf", NumericKind.F32, 4)


class RenderProductEdit(RenderSettingsBaseEdit):
    """Edit RenderProduct properties in one session."""

    @property
    def ordered_vars(self) -> RelationshipEdit:
        """Edit orderedVars targets."""
        return RelationshipEdit(self, "orderedVars")

    product_name = _Field[str]("productName", "token", ScalarKind.TOKEN)
    product_type = _Field[str]("productType", "token", ScalarKind.TOKEN)


class RenderSettingsEdit(RenderSettingsBaseEdit):
    """Edit RenderSettings properties in one session."""
    included_purposes = _Field[Sequence[str]]("includedPurposes", "token[]", ScalarKind.TOKEN)
    material_binding_purposes = _Field[Sequence[str]]("materialBindingPurposes", "token[]", ScalarKind.TOKEN)

    @property
    def products(self) -> RelationshipEdit:
        """Edit products targets."""
        return RelationshipEdit(self, "products")

    rendering_color_space = _Field[str]("renderingColorSpace", "token", ScalarKind.TOKEN)


class ScopeEdit(ImageableEdit):
    """Edit Scope properties in one session."""


class XformableEdit(ImageableEdit):
    """Edit Xformable properties in one session."""
    xform_op_order = _Field[Sequence[str]]("xformOpOrder", "token[]", ScalarKind.TOKEN)


class BoundableEdit(XformableEdit):
    """Edit Boundable properties in one session."""
    extent = _Field[Sequence[Sequence[float]] | array | NumericValue]("extent", "float3[]", NumericKind.F32, 3)


class CameraEdit(XformableEdit):
    """Edit Camera properties in one session."""
    clipping_planes = _Field[Sequence[Sequence[float]] | array | NumericValue]("clippingPlanes", "float4[]", NumericKind.F32, 4)
    clipping_range = _Field[Sequence[float] | array | NumericValue]("clippingRange", "float2", NumericKind.F32, 2)
    exposure = _Field[float]("exposure", "float", ScalarKind.REAL)
    exposure_f_stop = _Field[float]("exposure:fStop", "float", ScalarKind.REAL)
    exposure_iso = _Field[float]("exposure:iso", "float", ScalarKind.REAL)
    exposure_responsivity = _Field[float]("exposure:responsivity", "float", ScalarKind.REAL)
    exposure_time = _Field[float]("exposure:time", "float", ScalarKind.REAL)
    f_stop = _Field[float]("fStop", "float", ScalarKind.REAL)
    focal_length = _Field[float]("focalLength", "float", ScalarKind.REAL)
    focus_distance = _Field[float]("focusDistance", "float", ScalarKind.REAL)
    horizontal_aperture = _Field[float]("horizontalAperture", "float", ScalarKind.REAL)
    horizontal_aperture_offset = _Field[float]("horizontalApertureOffset", "float", ScalarKind.REAL)
    projection = _Field[str]("projection", "token", ScalarKind.TOKEN)
    shutter_close = _Field[float]("shutter:close", "double", ScalarKind.REAL)
    shutter_open = _Field[float]("shutter:open", "double", ScalarKind.REAL)
    stereo_role = _Field[str]("stereoRole", "token", ScalarKind.TOKEN)
    vertical_aperture = _Field[float]("verticalAperture", "float", ScalarKind.REAL)
    vertical_aperture_offset = _Field[float]("verticalApertureOffset", "float", ScalarKind.REAL)


class LightFilterEdit(XformableEdit):
    """Edit LightFilter properties in one session."""
    light_filter_shader_id = _Field[str]("lightFilter:shaderId", "token", ScalarKind.TOKEN)


class NonboundableLightBaseEdit(XformableEdit):
    """Edit NonboundableLightBase properties in one session."""
    color = _Field[Sequence[float] | array | NumericValue]("inputs:color", "color3f", NumericKind.F32, 3)
    color_temperature = _Field[float]("inputs:colorTemperature", "float", ScalarKind.REAL)
    diffuse = _Field[float]("inputs:diffuse", "float", ScalarKind.REAL)
    enable_color_temperature = _Field[bool]("inputs:enableColorTemperature", "bool", ScalarKind.BOOL)
    exposure = _Field[float]("inputs:exposure", "float", ScalarKind.REAL)
    intensity = _Field[float]("inputs:intensity", "float", ScalarKind.REAL)
    normalize = _Field[bool]("inputs:normalize", "bool", ScalarKind.BOOL)
    specular = _Field[float]("inputs:specular", "float", ScalarKind.REAL)

    @property
    def light_filters(self) -> RelationshipEdit:
        """Edit light:filters targets."""
        return RelationshipEdit(self, "light:filters")

    light_material_sync_mode = _Field[str]("light:materialSyncMode", "token", ScalarKind.TOKEN)
    light_shader_id = _Field[str]("light:shaderId", "token", ScalarKind.TOKEN)


class PhysicsDistanceJointEdit(PhysicsJointEdit):
    """Edit PhysicsDistanceJoint properties in one session."""
    max_distance = _Field[float]("physics:maxDistance", "float", ScalarKind.REAL)
    min_distance = _Field[float]("physics:minDistance", "float", ScalarKind.REAL)


class PhysicsFixedJointEdit(PhysicsJointEdit):
    """Edit PhysicsFixedJoint properties in one session."""


class PhysicsPrismaticJointEdit(PhysicsJointEdit):
    """Edit PhysicsPrismaticJoint properties in one session."""
    axis = _Field[str]("physics:axis", "token", ScalarKind.TOKEN)
    lower_limit = _Field[float]("physics:lowerLimit", "float", ScalarKind.REAL)
    upper_limit = _Field[float]("physics:upperLimit", "float", ScalarKind.REAL)


class PhysicsRevoluteJointEdit(PhysicsJointEdit):
    """Edit PhysicsRevoluteJoint properties in one session."""
    axis = _Field[str]("physics:axis", "token", ScalarKind.TOKEN)
    lower_limit = _Field[float]("physics:lowerLimit", "float", ScalarKind.REAL)
    upper_limit = _Field[float]("physics:upperLimit", "float", ScalarKind.REAL)


class PhysicsSphericalJointEdit(PhysicsJointEdit):
    """Edit PhysicsSphericalJoint properties in one session."""
    axis = _Field[str]("physics:axis", "token", ScalarKind.TOKEN)
    cone_angle0_limit = _Field[float]("physics:coneAngle0Limit", "float", ScalarKind.REAL)
    cone_angle1_limit = _Field[float]("physics:coneAngle1Limit", "float", ScalarKind.REAL)


class PluginLightEdit(XformableEdit):
    """Edit PluginLight properties in one session."""
    info_id = _Field[str]("info:id", "token", ScalarKind.TOKEN)
    info_implementation_source = _Field[str]("info:implementationSource", "token", ScalarKind.TOKEN)
    color = _Field[Sequence[float] | array | NumericValue]("inputs:color", "color3f", NumericKind.F32, 3)
    color_temperature = _Field[float]("inputs:colorTemperature", "float", ScalarKind.REAL)
    diffuse = _Field[float]("inputs:diffuse", "float", ScalarKind.REAL)
    enable_color_temperature = _Field[bool]("inputs:enableColorTemperature", "bool", ScalarKind.BOOL)
    exposure = _Field[float]("inputs:exposure", "float", ScalarKind.REAL)
    intensity = _Field[float]("inputs:intensity", "float", ScalarKind.REAL)
    normalize = _Field[bool]("inputs:normalize", "bool", ScalarKind.BOOL)
    specular = _Field[float]("inputs:specular", "float", ScalarKind.REAL)

    @property
    def light_filters(self) -> RelationshipEdit:
        """Edit light:filters targets."""
        return RelationshipEdit(self, "light:filters")

    light_material_sync_mode = _Field[str]("light:materialSyncMode", "token", ScalarKind.TOKEN)
    light_shader_id = _Field[str]("light:shaderId", "token", ScalarKind.TOKEN)


class SpatialAudioEdit(XformableEdit):
    """Edit SpatialAudio properties in one session."""
    aural_mode = _Field[str]("auralMode", "token", ScalarKind.TOKEN)
    end_time = _Field[float]("endTime", "timecode", ScalarKind.REAL)
    file_path = _Field[str]("filePath", "asset", ScalarKind.ASSET)
    gain = _Field[float]("gain", "double", ScalarKind.REAL)
    media_offset = _Field[float]("mediaOffset", "double", ScalarKind.REAL)
    playback_mode = _Field[str]("playbackMode", "token", ScalarKind.TOKEN)
    start_time = _Field[float]("startTime", "timecode", ScalarKind.REAL)


class VolumeFieldBaseEdit(XformableEdit):
    """Edit VolumeFieldBase properties in one session."""


class XformEdit(XformableEdit):
    """Edit Xform properties in one session."""


class BoundableLightBaseEdit(BoundableEdit):
    """Edit BoundableLightBase properties in one session."""
    color = _Field[Sequence[float] | array | NumericValue]("inputs:color", "color3f", NumericKind.F32, 3)
    color_temperature = _Field[float]("inputs:colorTemperature", "float", ScalarKind.REAL)
    diffuse = _Field[float]("inputs:diffuse", "float", ScalarKind.REAL)
    enable_color_temperature = _Field[bool]("inputs:enableColorTemperature", "bool", ScalarKind.BOOL)
    exposure = _Field[float]("inputs:exposure", "float", ScalarKind.REAL)
    intensity = _Field[float]("inputs:intensity", "float", ScalarKind.REAL)
    normalize = _Field[bool]("inputs:normalize", "bool", ScalarKind.BOOL)
    specular = _Field[float]("inputs:specular", "float", ScalarKind.REAL)

    @property
    def light_filters(self) -> RelationshipEdit:
        """Edit light:filters targets."""
        return RelationshipEdit(self, "light:filters")

    light_material_sync_mode = _Field[str]("light:materialSyncMode", "token", ScalarKind.TOKEN)
    light_shader_id = _Field[str]("light:shaderId", "token", ScalarKind.TOKEN)


class DistantLightEdit(NonboundableLightBaseEdit):
    """Edit DistantLight properties in one session."""
    angle = _Field[float]("inputs:angle", "float", ScalarKind.REAL)


class DomeLightEdit(NonboundableLightBaseEdit):
    """Edit DomeLight properties in one session."""
    guide_radius = _Field[float]("guideRadius", "float", ScalarKind.REAL)
    texture_file = _Field[str]("inputs:texture:file", "asset", ScalarKind.ASSET)
    texture_format = _Field[str]("inputs:texture:format", "token", ScalarKind.TOKEN)

    @property
    def portals(self) -> RelationshipEdit:
        """Edit portals targets."""
        return RelationshipEdit(self, "portals")


class DomeLight_1Edit(NonboundableLightBaseEdit):
    """Edit DomeLight_1 properties in one session."""
    guide_radius = _Field[float]("guideRadius", "float", ScalarKind.REAL)
    texture_file = _Field[str]("inputs:texture:file", "asset", ScalarKind.ASSET)
    texture_format = _Field[str]("inputs:texture:format", "token", ScalarKind.TOKEN)
    pole_axis = _Field[str]("poleAxis", "token", ScalarKind.TOKEN)

    @property
    def portals(self) -> RelationshipEdit:
        """Edit portals targets."""
        return RelationshipEdit(self, "portals")


class FieldBaseEdit(VolumeFieldBaseEdit):
    """Edit FieldBase properties in one session."""


class GenerativeProceduralEdit(BoundableEdit):
    """Edit GenerativeProcedural properties in one session."""
    procedural_system = _Field[str]("proceduralSystem", "token", ScalarKind.TOKEN)


class GeometryLightEdit(NonboundableLightBaseEdit):
    """Edit GeometryLight properties in one session."""

    @property
    def geometry(self) -> RelationshipEdit:
        """Edit geometry targets."""
        return RelationshipEdit(self, "geometry")


class GprimEdit(BoundableEdit):
    """Edit Gprim properties in one session."""
    double_sided = _Field[bool]("doubleSided", "bool", ScalarKind.BOOL)
    orientation = _Field[str]("orientation", "token", ScalarKind.TOKEN)
    display_color = _Field[Sequence[Sequence[float]] | array | NumericValue]("primvars:displayColor", "color3f[]", NumericKind.F32, 3)
    display_opacity = _Field[Sequence[float] | array | NumericValue]("primvars:displayOpacity", "float[]", NumericKind.F32, 1)


class PluginLightFilterEdit(LightFilterEdit):
    """Edit PluginLightFilter properties in one session."""
    info_id = _Field[str]("info:id", "token", ScalarKind.TOKEN)
    info_implementation_source = _Field[str]("info:implementationSource", "token", ScalarKind.TOKEN)


class PointInstancerEdit(BoundableEdit):
    """Edit PointInstancer properties in one session."""
    accelerations = _Field[Sequence[Sequence[float]] | array | NumericValue]("accelerations", "vector3f[]", NumericKind.F32, 3)
    angular_velocities = _Field[Sequence[Sequence[float]] | array | NumericValue]("angularVelocities", "vector3f[]", NumericKind.F32, 3)
    ids = _Field[Sequence[int] | array | NumericValue]("ids", "int64[]", NumericKind.I64, 1)
    invisible_ids = _Field[Sequence[int] | array | NumericValue]("invisibleIds", "int64[]", NumericKind.I64, 1)
    orientations = _Field[Sequence[Sequence[float]] | array | NumericValue]("orientations", "quath[]", NumericKind.HALF_BITS, 4)
    orientationsf = _Field[Sequence[Sequence[float]] | array | NumericValue]("orientationsf", "quatf[]", NumericKind.F32, 4)
    positions = _Field[Sequence[Sequence[float]] | array | NumericValue]("positions", "point3f[]", NumericKind.F32, 3)
    proto_indices = _Field[Sequence[int] | array | NumericValue]("protoIndices", "int[]", NumericKind.I32, 1)

    @property
    def prototypes(self) -> RelationshipEdit:
        """Edit prototypes targets."""
        return RelationshipEdit(self, "prototypes")

    scales = _Field[Sequence[Sequence[float]] | array | NumericValue]("scales", "float3[]", NumericKind.F32, 3)
    velocities = _Field[Sequence[Sequence[float]] | array | NumericValue]("velocities", "vector3f[]", NumericKind.F32, 3)


class SkelRootEdit(BoundableEdit):
    """Edit SkelRoot properties in one session."""


class SkeletonEdit(BoundableEdit):
    """Edit Skeleton properties in one session."""
    bind_transforms = _Field[Sequence[Sequence[float]] | array | NumericValue]("bindTransforms", "matrix4d[]", NumericKind.F64, 16)
    joint_names = _Field[Sequence[str]]("jointNames", "token[]", ScalarKind.TOKEN)
    joints = _Field[Sequence[str]]("joints", "token[]", ScalarKind.TOKEN)
    rest_transforms = _Field[Sequence[Sequence[float]] | array | NumericValue]("restTransforms", "matrix4d[]", NumericKind.F64, 16)


class CapsuleEdit(GprimEdit):
    """Edit Capsule properties in one session."""
    axis = _Field[str]("axis", "token", ScalarKind.TOKEN)
    height = _Field[float]("height", "double", ScalarKind.REAL)
    radius = _Field[float]("radius", "double", ScalarKind.REAL)


class Capsule_1Edit(GprimEdit):
    """Edit Capsule_1 properties in one session."""
    axis = _Field[str]("axis", "token", ScalarKind.TOKEN)
    height = _Field[float]("height", "double", ScalarKind.REAL)
    radius_bottom = _Field[float]("radiusBottom", "double", ScalarKind.REAL)
    radius_top = _Field[float]("radiusTop", "double", ScalarKind.REAL)


class ConeEdit(GprimEdit):
    """Edit Cone properties in one session."""
    axis = _Field[str]("axis", "token", ScalarKind.TOKEN)
    height = _Field[float]("height", "double", ScalarKind.REAL)
    radius = _Field[float]("radius", "double", ScalarKind.REAL)


class CubeEdit(GprimEdit):
    """Edit Cube properties in one session."""
    size = _Field[float]("size", "double", ScalarKind.REAL)


class CylinderEdit(GprimEdit):
    """Edit Cylinder properties in one session."""
    axis = _Field[str]("axis", "token", ScalarKind.TOKEN)
    height = _Field[float]("height", "double", ScalarKind.REAL)
    radius = _Field[float]("radius", "double", ScalarKind.REAL)


class CylinderLightEdit(BoundableLightBaseEdit):
    """Edit CylinderLight properties in one session."""
    length = _Field[float]("inputs:length", "float", ScalarKind.REAL)
    radius = _Field[float]("inputs:radius", "float", ScalarKind.REAL)
    treat_as_line = _Field[bool]("treatAsLine", "bool", ScalarKind.BOOL)


class Cylinder_1Edit(GprimEdit):
    """Edit Cylinder_1 properties in one session."""
    axis = _Field[str]("axis", "token", ScalarKind.TOKEN)
    height = _Field[float]("height", "double", ScalarKind.REAL)
    radius_bottom = _Field[float]("radiusBottom", "double", ScalarKind.REAL)
    radius_top = _Field[float]("radiusTop", "double", ScalarKind.REAL)


class DiskLightEdit(BoundableLightBaseEdit):
    """Edit DiskLight properties in one session."""
    radius = _Field[float]("inputs:radius", "float", ScalarKind.REAL)


class ParticleFieldEdit(GprimEdit):
    """Edit ParticleField properties in one session."""


class PlaneEdit(GprimEdit):
    """Edit Plane properties in one session."""
    axis = _Field[str]("axis", "token", ScalarKind.TOKEN)
    length = _Field[float]("length", "double", ScalarKind.REAL)
    width = _Field[float]("width", "double", ScalarKind.REAL)


class PointBasedEdit(GprimEdit):
    """Edit PointBased properties in one session."""
    accelerations = _Field[Sequence[Sequence[float]] | array | NumericValue]("accelerations", "vector3f[]", NumericKind.F32, 3)
    normals = _Field[Sequence[Sequence[float]] | array | NumericValue]("normals", "normal3f[]", NumericKind.F32, 3)
    points = _Field[Sequence[Sequence[float]] | array | NumericValue]("points", "point3f[]", NumericKind.F32, 3)
    velocities = _Field[Sequence[Sequence[float]] | array | NumericValue]("velocities", "vector3f[]", NumericKind.F32, 3)


class PortalLightEdit(BoundableLightBaseEdit):
    """Edit PortalLight properties in one session."""
    height = _Field[float]("inputs:height", "float", ScalarKind.REAL)
    width = _Field[float]("inputs:width", "float", ScalarKind.REAL)


class RectLightEdit(BoundableLightBaseEdit):
    """Edit RectLight properties in one session."""
    height = _Field[float]("inputs:height", "float", ScalarKind.REAL)
    texture_file = _Field[str]("inputs:texture:file", "asset", ScalarKind.ASSET)
    width = _Field[float]("inputs:width", "float", ScalarKind.REAL)


class SphereEdit(GprimEdit):
    """Edit Sphere properties in one session."""
    radius = _Field[float]("radius", "double", ScalarKind.REAL)


class SphereLightEdit(BoundableLightBaseEdit):
    """Edit SphereLight properties in one session."""
    radius = _Field[float]("inputs:radius", "float", ScalarKind.REAL)
    treat_as_point = _Field[bool]("treatAsPoint", "bool", ScalarKind.BOOL)


class VolumeEdit(GprimEdit):
    """Edit Volume properties in one session."""


class VolumeFieldAssetEdit(FieldBaseEdit):
    """Edit VolumeFieldAsset properties in one session."""
    field_data_type = _Field[str]("fieldDataType", "token", ScalarKind.TOKEN)
    field_index = _Field[int]("fieldIndex", "int", ScalarKind.SIGNED)
    field_name = _Field[str]("fieldName", "token", ScalarKind.TOKEN)
    file_path = _Field[str]("filePath", "asset", ScalarKind.ASSET)
    vector_data_role_hint = _Field[str]("vectorDataRoleHint", "token", ScalarKind.TOKEN)


class CurvesEdit(PointBasedEdit):
    """Edit Curves properties in one session."""
    curve_vertex_counts = _Field[Sequence[int] | array | NumericValue]("curveVertexCounts", "int[]", NumericKind.I32, 1)
    widths = _Field[Sequence[float] | array | NumericValue]("widths", "float[]", NumericKind.F32, 1)


class FieldAssetEdit(VolumeFieldAssetEdit):
    """Edit FieldAsset properties in one session."""


class MeshEdit(PointBasedEdit):
    """Edit Mesh properties in one session."""
    corner_indices = _Field[Sequence[int] | array | NumericValue]("cornerIndices", "int[]", NumericKind.I32, 1)
    corner_sharpnesses = _Field[Sequence[float] | array | NumericValue]("cornerSharpnesses", "float[]", NumericKind.F32, 1)
    crease_indices = _Field[Sequence[int] | array | NumericValue]("creaseIndices", "int[]", NumericKind.I32, 1)
    crease_lengths = _Field[Sequence[int] | array | NumericValue]("creaseLengths", "int[]", NumericKind.I32, 1)
    crease_sharpnesses = _Field[Sequence[float] | array | NumericValue]("creaseSharpnesses", "float[]", NumericKind.F32, 1)
    face_varying_linear_interpolation = _Field[str]("faceVaryingLinearInterpolation", "token", ScalarKind.TOKEN)
    face_vertex_counts = _Field[Sequence[int] | array | NumericValue]("faceVertexCounts", "int[]", NumericKind.I32, 1)
    face_vertex_indices = _Field[Sequence[int] | array | NumericValue]("faceVertexIndices", "int[]", NumericKind.I32, 1)
    hole_indices = _Field[Sequence[int] | array | NumericValue]("holeIndices", "int[]", NumericKind.I32, 1)
    interpolate_boundary = _Field[str]("interpolateBoundary", "token", ScalarKind.TOKEN)
    subdivision_scheme = _Field[str]("subdivisionScheme", "token", ScalarKind.TOKEN)
    triangle_subdivision_rule = _Field[str]("triangleSubdivisionRule", "token", ScalarKind.TOKEN)


class NurbsPatchEdit(PointBasedEdit):
    """Edit NurbsPatch properties in one session."""
    point_weights = _Field[Sequence[float] | array | NumericValue]("pointWeights", "double[]", NumericKind.F64, 1)
    trim_curve_counts = _Field[Sequence[int] | array | NumericValue]("trimCurve:counts", "int[]", NumericKind.I32, 1)
    trim_curve_knots = _Field[Sequence[float] | array | NumericValue]("trimCurve:knots", "double[]", NumericKind.F64, 1)
    trim_curve_orders = _Field[Sequence[int] | array | NumericValue]("trimCurve:orders", "int[]", NumericKind.I32, 1)
    trim_curve_points = _Field[Sequence[Sequence[float]] | array | NumericValue]("trimCurve:points", "double3[]", NumericKind.F64, 3)
    trim_curve_ranges = _Field[Sequence[Sequence[float]] | array | NumericValue]("trimCurve:ranges", "double2[]", NumericKind.F64, 2)
    trim_curve_vertex_counts = _Field[Sequence[int] | array | NumericValue]("trimCurve:vertexCounts", "int[]", NumericKind.I32, 1)
    u_form = _Field[str]("uForm", "token", ScalarKind.TOKEN)
    u_knots = _Field[Sequence[float] | array | NumericValue]("uKnots", "double[]", NumericKind.F64, 1)
    u_order = _Field[int]("uOrder", "int", ScalarKind.SIGNED)
    u_range = _Field[Sequence[float] | array | NumericValue]("uRange", "double2", NumericKind.F64, 2)
    u_vertex_count = _Field[int]("uVertexCount", "int", ScalarKind.SIGNED)
    v_form = _Field[str]("vForm", "token", ScalarKind.TOKEN)
    v_knots = _Field[Sequence[float] | array | NumericValue]("vKnots", "double[]", NumericKind.F64, 1)
    v_order = _Field[int]("vOrder", "int", ScalarKind.SIGNED)
    v_range = _Field[Sequence[float] | array | NumericValue]("vRange", "double2", NumericKind.F64, 2)
    v_vertex_count = _Field[int]("vVertexCount", "int", ScalarKind.SIGNED)


class ParticleField3DGaussianSplatEdit(ParticleFieldEdit):
    """Edit ParticleField3DGaussianSplat properties in one session."""
    opacities = _Field[Sequence[float] | array | NumericValue]("opacities", "float[]", NumericKind.F32, 1)
    opacitiesh = _Field[Sequence[float] | array | NumericValue]("opacitiesh", "half[]", NumericKind.HALF_BITS, 1)
    orientations = _Field[Sequence[Sequence[float]] | array | NumericValue]("orientations", "quatf[]", NumericKind.F32, 4)
    orientationsh = _Field[Sequence[Sequence[float]] | array | NumericValue]("orientationsh", "quath[]", NumericKind.HALF_BITS, 4)
    positions = _Field[Sequence[Sequence[float]] | array | NumericValue]("positions", "point3f[]", NumericKind.F32, 3)
    positionsh = _Field[Sequence[Sequence[float]] | array | NumericValue]("positionsh", "point3h[]", NumericKind.HALF_BITS, 3)
    projection_mode_hint = _Field[str]("projectionModeHint", "token", ScalarKind.TOKEN)
    radiance_spherical_harmonics_coefficients = _Field[Sequence[Sequence[float]] | array | NumericValue]("radiance:sphericalHarmonicsCoefficients", "float3[]", NumericKind.F32, 3)
    radiance_spherical_harmonics_coefficientsh = _Field[Sequence[Sequence[float]] | array | NumericValue]("radiance:sphericalHarmonicsCoefficientsh", "half3[]", NumericKind.HALF_BITS, 3)
    radiance_spherical_harmonics_degree = _Field[int]("radiance:sphericalHarmonicsDegree", "int", ScalarKind.SIGNED)
    scales = _Field[Sequence[Sequence[float]] | array | NumericValue]("scales", "float3[]", NumericKind.F32, 3)
    scalesh = _Field[Sequence[Sequence[float]] | array | NumericValue]("scalesh", "half3[]", NumericKind.HALF_BITS, 3)
    sorting_mode_hint = _Field[str]("sortingModeHint", "token", ScalarKind.TOKEN)


class PointsEdit(PointBasedEdit):
    """Edit Points properties in one session."""
    ids = _Field[Sequence[int] | array | NumericValue]("ids", "int64[]", NumericKind.I64, 1)
    widths = _Field[Sequence[float] | array | NumericValue]("widths", "float[]", NumericKind.F32, 1)


class TetMeshEdit(PointBasedEdit):
    """Edit TetMesh properties in one session."""
    surface_face_vertex_indices = _Field[Sequence[Sequence[int]] | array | NumericValue]("surfaceFaceVertexIndices", "int3[]", NumericKind.I32, 3)
    tet_vertex_indices = _Field[Sequence[Sequence[int]] | array | NumericValue]("tetVertexIndices", "int4[]", NumericKind.I32, 4)


class BasisCurvesEdit(CurvesEdit):
    """Edit BasisCurves properties in one session."""
    basis = _Field[str]("basis", "token", ScalarKind.TOKEN)
    type = _Field[str]("type", "token", ScalarKind.TOKEN)
    wrap = _Field[str]("wrap", "token", ScalarKind.TOKEN)


class Field3DAssetEdit(FieldAssetEdit):
    """Edit Field3DAsset properties in one session."""
    field_purpose = _Field[str]("fieldPurpose", "token", ScalarKind.TOKEN)


class HermiteCurvesEdit(CurvesEdit):
    """Edit HermiteCurves properties in one session."""
    tangents = _Field[Sequence[Sequence[float]] | array | NumericValue]("tangents", "vector3f[]", NumericKind.F32, 3)


class NurbsCurvesEdit(CurvesEdit):
    """Edit NurbsCurves properties in one session."""
    knots = _Field[Sequence[float] | array | NumericValue]("knots", "double[]", NumericKind.F64, 1)
    order = _Field[Sequence[int] | array | NumericValue]("order", "int[]", NumericKind.I32, 1)
    point_weights = _Field[Sequence[float] | array | NumericValue]("pointWeights", "double[]", NumericKind.F64, 1)
    ranges = _Field[Sequence[Sequence[float]] | array | NumericValue]("ranges", "double2[]", NumericKind.F64, 2)


class OpenVDBAssetEdit(FieldAssetEdit):
    """Edit OpenVDBAsset properties in one session."""
    field_class = _Field[str]("fieldClass", "token", ScalarKind.TOKEN)
# END generated editors

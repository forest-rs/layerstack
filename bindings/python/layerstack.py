# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""A standard-library Python adapter for the Layerstack native ABI."""

from __future__ import annotations

from array import array
from contextlib import contextmanager
import ctypes as c
from dataclasses import dataclass
from enum import IntEnum
from functools import lru_cache
import os
from threading import RLock
import weakref


class LayerstackError(RuntimeError):
    """Native error with a stable status and code."""

    def __init__(self, status: int, code: str, message: str):
        super().__init__(message)
        self.status = status
        self.code = code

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


class LayerFormat(IntEnum):
    USDA = 1
    USDC = 2


@dataclass(frozen=True)
class Scalar:
    kind: ScalarKind
    value: bool | int | float | str


@dataclass(frozen=True)
class AttributeValue:
    type_name: str
    value: Scalar


@dataclass(frozen=True)
class DefaultEdit:
    path: str
    value: Scalar


@dataclass(frozen=True)
class PrimInfo:
    path: str
    type_name: str


@dataclass(frozen=True)
class AssetRequest:
    identifier: str
    authored_path: str


@dataclass(frozen=True)
class MeshBuffers:
    """Owned packed arrays. Each position and normal holds three floats."""

    positions: array
    normals: array
    st: array | None
    indices: array
    triangle_faces: array

    @property
    def vertex_count(self) -> int:
        return len(self.positions) // 3


class _String(c.Structure):
    _fields_ = [("data", c.c_void_p), ("length", c.c_size_t)]

    def copy(self) -> bytes:
        return c.string_at(self.data, self.length) if self.length else b""

    def text(self) -> str:
        return self.copy().decode("utf-8")


class _Time(c.Structure):
    _fields_ = [("value", c.c_double), ("kind", c.c_uint32)]

    @classmethod
    def from_optional(cls, time: float | None) -> _Time:
        return cls() if time is None else cls(time, 1)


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


class _Edit(c.Structure):
    _fields_ = [("path", _String), ("value", _Scalar)]


class _Entry(c.Structure):
    _fields_ = [("name", _String), ("detail", _String)]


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

    def copy(self) -> MeshBuffers:
        def copy_array(kind, pointer, count):
            result = array(kind)
            if count:
                result.frombytes(c.string_at(pointer, count * result.itemsize))
            return result

        return MeshBuffers(
            copy_array("f", self.positions, self.vertex_count * 3),
            copy_array("f", self.normals, self.vertex_count * 3),
            copy_array("f", self.st, self.vertex_count * 2) if self.st else None,
            copy_array("I", self.indices, self.index_count),
            copy_array("I", self.triangle_faces, self.index_count // 3),
        )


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
                raise LayerstackError(
                    status, lib.ls_error_code(error).text(), lib.ls_error_message(error).text(),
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
    signatures = {
        "abi_version": (status,),
        "stage_open_file": (status, _String, out, out),
        "stage_open_bytes": (status, _String, pointer, size, out, out),
        "stage_root_layer": (status, pointer, out, out),
        "stage_local_layer": (status, pointer, _String, out, out),
        "stage_prims": (status, pointer, out, out),
        "stage_pending_assets": (status, pointer, out, out),
        "stage_supply_asset": (status, pointer, _String, pointer, size, status, out),
        "stage_load_supplied": (status, pointer, out),
        "stage_read_scalar": (status, pointer, _String, _Time, out, out),
        "stage_apply_defaults": (status, pointer, pointer, c.POINTER(_Edit), size, out),
        "stage_export_layer": (status, pointer, pointer, status, out, out),
        "stage_read_mesh": (status, pointer, _String, _Time, out, out),
        "list_count": (size, pointer),
        "list_get": (status, pointer, size, c.POINTER(_Entry)),
        "value_type": (_String, pointer),
        "value_get": (status, pointer, c.POINTER(_Scalar)),
        "layer_identifier": (_String, pointer),
        "bytes_view": (_String, pointer),
        "mesh_view": (status, pointer, c.POINTER(_Mesh)),
        "error_code": (_String, pointer),
        "error_message": (_String, pointer),
    }
    signatures.update({
        kind + "_free": (None, pointer)
        for kind in ("stage", "layer", "list", "value", "mesh", "bytes", "error")
    })
    for name, (result, *arguments) in signatures.items():
        function = getattr(lib, "ls_" + name)
        function.restype = result
        function.argtypes = arguments
    abi = lib.ls_abi_version()
    if abi != 1:
        raise RuntimeError(f"Layerstack ABI 1 is required. The loaded library uses ABI {abi}")
    return lib


def _load(path):
    filename = path if path is not None else os.environ.get("LAYERSTACK_NATIVE_LIBRARY")
    if not filename:
        raise ValueError("supply a native library path or set LAYERSTACK_NATIVE_LIBRARY")
    return _library(os.fspath(filename))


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


class Layer(_Owner):
    """A store-bound layer selection."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_layer_free)
        self.identifier = lib.ls_layer_identifier(pointer).text()


class Stage(_Owner):
    """A native composition stage with explicit resource lifetime."""

    def __init__(self, lib, pointer):
        super().__init__(lib, pointer, lib.ls_stage_free)

    @classmethod
    def open(cls, path, *, library=None) -> Stage:
        """Open a filesystem-backed stage."""
        lib = _load(library)
        inputs = _Inputs()
        stage, error = c.c_void_p(), c.c_void_p()
        _check(lib, lib.ls_stage_open_file(inputs.string(os.fspath(path)), c.byref(stage), c.byref(error)), error)
        return cls(lib, stage)

    @classmethod
    def open_bytes(cls, identifier: str, data: bytes, *, library=None) -> Stage:
        """Open bytes, leaving unresolved dependencies for the host to answer."""
        lib = _load(library)
        inputs = _Inputs()
        stage, error = c.c_void_p(), c.c_void_p()
        payload = c.c_char_p(data)
        _check(lib, lib.ls_stage_open_bytes(
            inputs.string(identifier), payload, len(data), c.byref(stage), c.byref(error),
        ), error)
        return cls(lib, stage)

    def root_layer(self) -> Layer:
        """Select the stage's root layer."""
        with self._owned_result(self._lib.ls_stage_root_layer) as result:
            return Layer(self._lib, result)

    def local_layer(self, identifier: str) -> Layer:
        """Select a local layer by its exact storage identifier."""
        inputs = _Inputs()
        with self._owned_result(self._lib.ls_stage_local_layer, inputs.string(identifier)) as result:
            return Layer(self._lib, result)

    def prims(self) -> list[PrimInfo]:
        return self._read_list(self._lib.ls_stage_prims, PrimInfo)

    def pending_assets(self) -> list[AssetRequest]:
        return self._read_list(self._lib.ls_stage_pending_assets, AssetRequest)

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

    def load_supplied(self):
        """Read supplied sources and update composition."""
        error = c.c_void_p()
        with self._borrow() as stage:
            _check(self._lib, self._lib.ls_stage_load_supplied(stage, c.byref(error)), error)

    def read_scalar(self, path: str, *, time: float | None = None) -> AttributeValue:
        inputs = _Inputs()
        with self._owned_result(
            self._lib.ls_stage_read_scalar, inputs.string(path), _Time.from_optional(time),
            release=self._lib.ls_value_free,
        ) as result:
            value = _Scalar()
            _check(self._lib, self._lib.ls_value_get(result, c.byref(value)))
            return AttributeValue(self._lib.ls_value_type(result).text(), value.decode())

    def apply_defaults(self, layer: Layer, *edits: DefaultEdit):
        """Apply a batch atomically in a selected local layer."""
        self._check_layer(layer)
        inputs = _Inputs()
        batch = (_Edit * len(edits))(*(
            _Edit(inputs.string(edit.path), inputs.scalar(edit.value)) for edit in edits
        ))
        error = c.c_void_p()
        with self._borrow() as stage, layer._borrow() as target:
            _check(self._lib, self._lib.ls_stage_apply_defaults(
                stage, target, batch, len(batch), c.byref(error),
            ), error)

    def export_layer(self, layer: Layer, format: LayerFormat = LayerFormat.USDA) -> bytes:
        self._check_layer(layer)
        with self._borrow(), layer._borrow() as target, self._owned_result(
            self._lib.ls_stage_export_layer, target, LayerFormat(format),
            release=self._lib.ls_bytes_free,
        ) as result:
            return self._lib.ls_bytes_view(result).copy()

    def read_mesh(self, path: str, *, time: float | None = None) -> MeshBuffers:
        inputs = _Inputs()
        with self._owned_result(
            self._lib.ls_stage_read_mesh, inputs.string(path), _Time.from_optional(time),
            release=self._lib.ls_mesh_free,
        ) as result:
            view = _Mesh()
            _check(self._lib, self._lib.ls_mesh_view(result, c.byref(view)))
            return view.copy()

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

    def _read_list(self, operation, make):
        with self._owned_result(operation, release=self._lib.ls_list_free) as result:
            entries = []
            for i in range(self._lib.ls_list_count(result)):
                item = _Entry()
                _check(self._lib, self._lib.ls_list_get(result, i, c.byref(item)))
                entries.append(make(item.name.text(), item.detail.text()))
            return entries

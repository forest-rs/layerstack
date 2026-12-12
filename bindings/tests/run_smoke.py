# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Build the native library and exercise its language entry points."""

from pathlib import Path
import os
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[2]
TESTS = ROOT / "bindings" / "tests"


def run(*args, env=None):
    subprocess.run([os.fspath(arg) for arg in args], cwd=ROOT, env=env, check=True)


def main():
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    if not target.is_absolute():
        target = ROOT / target
    env = {**os.environ, "CARGO_TARGET_DIR": str(target)}
    run("cargo", "build", "--locked", "-p", "layerstack_ffi", env=env)

    if sys.platform == "win32":
        filename = "layerstack_ffi.dll"
    elif sys.platform == "darwin":
        filename = "liblayerstack_ffi.dylib"
    else:
        filename = "liblayerstack_ffi.so"
    library = target / "debug" / filename
    env["LAYERSTACK_NATIVE_LIBRARY"] = str(library)
    env["PYTHONPATH"] = str(ROOT / "bindings" / "python")
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    fixture = TESTS / "stage.usda"

    with TemporaryDirectory(prefix="layerstack-bindings-") as temporary:
        temporary = Path(temporary)
        if sys.platform != "win32":
            binary = temporary / "native_smoke"
            run(
                *shlex.split(os.environ.get("CC", "cc")),
                "-std=c11", "-pedantic", "-Wall", "-Wextra", "-Werror",
                "-I", ROOT / "layerstack_ffi" / "include", TESTS / "native_smoke.c",
                library, f"-Wl,-rpath,{library.parent}", "-o", binary,
            )
            run(binary, fixture)
        run(sys.executable, TESTS / "python_smoke.py", fixture, "-v", env=env)
        run(
            "dotnet", "build", ROOT / "bindings" / "csharp" / "Smoke" / "Smoke.csproj",
            "--artifacts-path", temporary / "dotnet", "--output", temporary / "smoke", env=env,
        )
        # .NET 8's `run --artifacts-path` can still look in the default bin directory.
        run("dotnet", temporary / "smoke" / "Smoke.dll", fixture, env=env)


if __name__ == "__main__":
    main()

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Build the native bindings and run the market examples or the test suite."""

import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory

BINDINGS = Path(__file__).resolve().parent
ROOT = BINDINGS.parent
TESTS = BINDINGS / "tests"
EXAMPLES = BINDINGS / "examples"


def run(*args, env=None, stdout=None):
    subprocess.run([os.fspath(arg) for arg in args], cwd=ROOT, env=env, stdout=stdout, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=["examples", "test"])
    args = parser.parse_args()

    if args.task == "test":
        run(sys.executable, BINDINGS / "generate.py", "--check")

    target = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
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
    env["PYTHONPATH"] = str(BINDINGS / "python")
    env["PYTHONDONTWRITEBYTECODE"] = "1"

    with TemporaryDirectory(prefix="layerstack-bindings-") as temporary:
        build = Path(temporary)

        def c_program(source, *args, stdout=None):
            binary = build / source.stem
            run(
                *shlex.split(os.environ.get("CC", "cc")),
                "-std=c11", "-pedantic", "-Wall", "-Wextra", "-Werror",
                "-I", ROOT / "layerstack_ffi" / "include", source,
                library, "-lm", f"-Wl,-rpath,{library.parent}", "-o", binary,
            )
            run(binary, *args, stdout=stdout)

        def dotnet(project, *args, stdout=None):
            # .NET 8's run --artifacts-path can still look in the default bin directory.
            output = build / project.stem
            run("dotnet", "build", project, "--artifacts-path", build / "dotnet",
                "--output", output, env=env)
            run("dotnet", output / (project.stem + ".dll"), *args, env=env, stdout=stdout)

        market = (build if args.task == "test" else target) / "market"
        market.mkdir(exist_ok=True)
        dotnet(EXAMPLES / "Canopy" / "Canopy.csproj", market / "canopy.usdc")
        run(sys.executable, EXAMPLES / "raise_roof.py", market, env=env)
        if sys.platform != "win32":
            with (market / "roofs.svg").open("wb") as svg:
                c_program(EXAMPLES / "preview.c", market / "market.usda", stdout=svg)
            print("Preview", market / "roofs.svg")

        scene = market / "market.usda"
        run(sys.executable, EXAMPLES / "recolor_canopy.py", scene, env=env)
        run(sys.executable, EXAMPLES / "repair_triangle.py", env=env)
        dotnet(EXAMPLES / "AnimateFin" / "AnimateFin.csproj", market / "fin.usdc")
        run(sys.executable, EXAMPLES / "bake_fin.py", market, env=env)
        dotnet(EXAMPLES / "CameraMove" / "CameraMove.csproj", market)
        run(sys.executable, EXAMPLES / "preview_lens.py", market, env=env)
        with (market / "csharp.json").open("wb") as output:
            dotnet(EXAMPLES / "Inspect" / "Inspect.csproj", scene, stdout=output)
        with (market / "python.json").open("wb") as output:
            run(sys.executable, EXAMPLES / "inspect_scene.py", scene, env=env, stdout=output)
        meshes = json.loads((market / "python.json").read_bytes())
        if meshes != json.loads((market / "csharp.json").read_bytes()):
            raise SystemExit("C# and Python disagree on the mesh inventory")
        print(f"Inspected {len(meshes)} meshes in {scene}")

        if args.task == "test":
            fixture = TESTS / "stage.usda"
            primvars = ROOT / "layerstack_conformance" / "fixtures" / "primvar_behavior.usda"
            if sys.platform != "win32":
                c_program(TESTS / "native_smoke.c", fixture, TESTS / "geometry.usda", primvars,
                          TESTS / "instances.usda", TESTS / "point_instances.usda", TESTS / "shading.usda",
                          TESTS / "composition.usda", market / "fin.usdc")
            with (market / "materials.json").open("wb") as output:
                run(sys.executable, EXAMPLES / "audit_materials.py", TESTS / "shading.usda",
                    "--context", "preview", env=env, stdout=output)
            glaze = json.loads((market / "materials.json").read_bytes())["materials"]["/Glaze"]
            if (glaze["textures"] != {"/Glaze/Graph/Texture.inputs:file": "glaze.png"}
                    or [issue["at"] for issue in glaze["issues"]] != [
                        "/Glaze/Missing.outputs:surface", "/Glaze/Graph/Missing.outputs:r"]):
                raise SystemExit("Surface audit lost a texture or broken connection")
            with (market / "pick.json").open("wb") as output:
                run(sys.executable, EXAMPLES / "pick_triangle.py", TESTS / "geometry.usda",
                    "/Plate", "0", "--uv", "st1", env=env, stdout=output)
            pick = json.loads((market / "pick.json").read_bytes())
            if pick["face"] != 1 or pick["binding"]["target"] != "/Blue":
                raise SystemExit("Triangle selection lost its source face or subset binding")
            run(sys.executable, TESTS / "python_smoke.py", fixture, market, "-v", env=env)
            dotnet(BINDINGS / "csharp" / "Smoke" / "Smoke.csproj", fixture, primvars)


if __name__ == "__main__":
    main()

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Records OpenUSD's reads of non-applied coordinate-system bindings.

Usage: coord_sys_non_applied_oracle.py [--check]

Needs OpenUSD through Python `pxr`, for example `pip install usd-core==26.11`.

Before `CoordSysAPI` became a multiple-apply schema a prim bound a name
with a plain `coordSys:<name>` relationship. OpenUSD's deprecated
`UsdShadeCoordSysAPI` members `FindBindingsWithInheritance`,
`GetLocalBindings` and `HasLocalBindings` still read that form, as the
`USD_SHADE_COORD_SYS_IS_MULTI_APPLY` environment setting (`True`, `Warn`,
the default, or `False`) chooses. OpenUSD reads the setting once per
process, so this script runs itself once per value.

Opens `fixtures/coord_sys/non_applied.usda` and records, for every prim
(instance proxies included) and every value, the three members' results
and the count of deprecation warnings each of them raises; plus
`IsCoordSysAPIPath` for a set of property names, malformed ones too, and
`GetCoordSysRelationshipName`. The scene binds both forms on one prim and
on an ancestor and a descendant, blocks a multi-apply binding, repeats a
name, blocks and declares empty relationships, binds several targets,
forwards, orders properties and binds inside instances.

`tests/conformance/coord_sys.rs` compares everything.
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys

from pxr import Sdf, Tf, Usd, UsdShade

ROOT = pathlib.Path(__file__).resolve().parents[1] / "fixtures" / "coord_sys"
MODES = ["True", "Warn", "False"]
PATHS = [
    "coordSys:paint",
    "coordSys:a:b",
    "coordSys:binding:a",
    "coordSys:paint:binding",
    "coordSys:a:b:binding",
    "coordSys:binding",
    "coordSys",
    "coordSysX:a",
    "other:coordSys:a",
    "coordSys:a::b",
    "coordSys:9x",
    "coordSys:a:9",
    "coordSys:a.b",
    "coordSys:\u00e9t\u00e9",
]


def binding(b):
    name, relationship, target = b
    return {"name": str(name), "relationship": str(relationship), "target": str(target)}


def read_mode():
    """This process's reads, under the setting it was started with."""
    stage = Usd.Stage.Open(str(ROOT / "non_applied.usda"))
    prims = {}
    for prim in stage.Traverse(Usd.TraverseInstanceProxies()):
        api = UsdShade.CoordSysAPI(prim, "")
        record = {"warnings": {}}
        for key, read in [
            ("inherited", lambda: [binding(b) for b in api.FindBindingsWithInheritance()]),
            ("local", lambda: [binding(b) for b in api.GetLocalBindings()]),
            ("has_local", api.HasLocalBindings),
        ]:
            with Tf.DiagnosticTrap() as trap:
                record[key] = read()
                record["warnings"][key] = len(trap.GetWarnings())
                trap.Clear()
        prims[str(prim.GetPath())] = record
    return prims


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--mode", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.mode:
        json.dump(read_mode(), sys.stdout)
        return
    modes = {}
    for mode in MODES:
        env = dict(os.environ, USD_SHADE_COORD_SYS_IS_MULTI_APPLY=mode)
        output = subprocess.run([sys.executable, __file__, "--mode", mode], env=env,
                                check=True, capture_output=True, text=True).stdout
        modes[mode] = json.loads(output)
    result = {
        "openusd_version": ".".join(map(str, Usd.GetVersion()[1:])),
        "modes": modes,
        "api_paths": {name: UsdShade.CoordSysAPI.IsCoordSysAPIPath(Sdf.Path("/X." + name))
                      for name in PATHS},
        "relationship_name": str(UsdShade.CoordSysAPI.GetCoordSysRelationshipName("paint")),
    }
    text = json.dumps(result, indent=2, sort_keys=True) + "\n"
    output = ROOT / "non_applied_oracle.json"
    if args.check:
        assert output.read_text() == text, "non_applied_oracle.json is out of date"
    else:
        output.write_text(text)


main()

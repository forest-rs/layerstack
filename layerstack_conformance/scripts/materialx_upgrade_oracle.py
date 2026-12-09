# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Record the 1.39 documents MaterialX makes of the 1.38 fixtures.

Usage: materialx_upgrade_oracle.py [--check] [DIR]

OpenUSD's usdMtlx reads `.mtlx` files through MaterialX 1.39.5 (the
version OpenUSD 26.11 builds against), whose reader upgrades a 1.38
document (`Document::upgradeVersion`) before OpenUSD translates it. For
each `fixtures/materialx_upgrade/*.mtlx` (or each `.mtlx` in DIR), this
reads it with the `MaterialX` Python bindings, which upgrade it the same
way, and writes the result (`writeToXmlString`) to `upgraded/` beside it,
or `UPGRADE FAILED: <reason>` where MaterialX refuses it.
Included documents (`includes/`) are written inline, where MaterialX
imports them, not as `<xi:include>`s. `layerstack_conformance`'s
`materialx_upgrade` test reads both with `layerstack_mtlx` and compares
the documents; `layerstack_mtlx`'s own tests compare the element trees
of the documents without includes. `--check` rewrites them
into a temporary directory and fails unless they match the committed
files. Needs `pip install MaterialX==1.39.5`.
"""
import argparse
import filecmp
import os
import tempfile

import MaterialX as mx

FIXTURES = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "fixtures",
    "materialx_upgrade",
)


def upgraded(path):
    """The document MaterialX reads from `path`, as XML."""
    doc = mx.createDocument()
    try:
        mx.readFromXmlFile(doc, path)
    except Exception as error:  # MaterialX raises its own exception types.
        return f"UPGRADE FAILED: {error}\n"
    options = mx.XmlWriteOptions()
    options.writeXIncludeEnable = False
    return mx.writeToXmlString(doc, options)


def write(source, out):
    os.makedirs(out, exist_ok=True)
    for name in sorted(os.listdir(source)):
        if name.endswith(".mtlx"):
            with open(os.path.join(out, name), "w") as f:
                f.write(upgraded(os.path.join(source, name)))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true")
    parser.add_argument("source", nargs="?", default=FIXTURES)
    args = parser.parse_args()
    assert mx.getVersionString() == "1.39.5", mx.getVersionString()
    committed = os.path.join(args.source, "upgraded")
    if not args.check:
        write(args.source, committed)
        return
    with tempfile.TemporaryDirectory() as tmp:
        write(args.source, tmp)
        names = sorted(os.listdir(tmp))
        if names != sorted(os.listdir(committed)):
            raise SystemExit(f"{committed} holds other files than {names}")
        for name in names:
            if not filecmp.cmp(os.path.join(tmp, name), os.path.join(committed, name),
                               shallow=False):
                raise SystemExit(f"{name} differs from {committed}")


if __name__ == "__main__":
    main()

# Copyright 2026 the LayerStack Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Extract MaterialX NodeDef interfaces using Python's XML reader.

`extract` gives the selected NodeDefs' ports and attributes; `signatures`
gives every NodeDef's name, node, version and port types, with the
attributes OpenUSD's usdMtlx parser reads (`SDR_NODE_ATTRIBUTES`,
`SDR_PORT_ATTRIBUTES`) and, from a file of node graphs, the nodes of each
NodeDef's graph that the parser reads (`GRAPH_ATTRIBUTE`). This does not
convert node graphs, implementations, looks or material bindings.
"""
import json
from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET

# A top-level comment naming a library file, as `standard.mtlx` marks the
# file each run of its NodeDefs comes from (`libraries/stdlib/stdlib_defs.mtlx`).
SOURCE_MARKER = re.compile(r"libraries/[^\s]+\.mtlx")

# The pseudo-attribute that holds the file a NodeDef comes from: no XML
# attribute can be named so.
SOURCE_ATTRIBUTE = "#source"

# The pseudo-attribute that holds the nodes of a NodeDef's node-graph
# implementation that OpenUSD's usdMtlx parser reads for its primvars
# (`ParseElement`, `pxr/usd/usdMtlx/parser.cpp`): `|` between nodes, each
# `<category> <type>`, a `geompropvalue` followed by its `geomprop` input's
# value (empty when connected), in the graph's order.
GRAPH_ATTRIBUTE = "#graph"

# The node categories `ParseElement` looks for in a node graph.
GRAPH_CATEGORIES = ("geompropvalue", "texcoord", "image", "tiledimage")


def load_definitions(path):
    """Every NodeDef of `path` and its includes, by name, in document order.
    A NodeDef after a top-level comment naming a library file
    (`SOURCE_MARKER`) records it as its `SOURCE_ATTRIBUTE`."""
    definitions, loaded, active = {}, set(), set()

    def load(path):
        path = path.resolve(strict=True)
        if path in active:
            raise ValueError(f"cyclic MaterialX include: {path}")
        if path in loaded:
            return
        if len(active) >= 64:
            raise ValueError("MaterialX include depth exceeds 64")
        active.add(path)
        text = path.read_text(encoding="utf8")
        if "<!DOCTYPE" in text or "<!ENTITY" in text:
            raise ValueError("XML declarations are unsupported")
        parser = ET.XMLParser(target=ET.TreeBuilder(insert_comments=True))
        root = ET.fromstring(text, parser=parser)
        if root.tag != "materialx":
            raise ValueError("expected materialx root")
        source = None
        for element in root:
            if element.tag is ET.Comment:
                marker = (element.text or "").strip()
                if SOURCE_MARKER.fullmatch(marker):
                    source = marker
            elif element.tag == "{http://www.w3.org/2001/XInclude}include":
                if element.get("parse", "xml") != "xml" or element.get("xpointer"):
                    raise ValueError("only whole-file XML includes are supported")
                href = element.get("href", "")
                if not href or "://" in href:
                    raise ValueError("expected a local include path")
                load(path.parent / href)
            elif element.tag == "nodedef":
                name = element.get("name")
                if not name or name in definitions:
                    raise ValueError(f"{path}: duplicate or unnamed NodeDef {name!r}")
                definitions[name] = element
                if source is not None:
                    element.set(SOURCE_ATTRIBUTE, source)
        active.remove(path)
        loaded.add(path)

    load(path)
    return definitions


def interfaces(definitions):
    """A function giving a NodeDef's ports and attributes, inherited ones included."""

    def interface(name, ancestors=()):
        if name in ancestors:
            raise ValueError("cyclic NodeDef inheritance: " + name)
        if len(ancestors) >= 64:
            raise ValueError("NodeDef inheritance depth exceeds 64")
        if name not in definitions:
            raise ValueError("unknown NodeDef: " + name)
        node = definitions[name]
        ports, attrs = {}, {}
        if node.get("inherit"):
            ports, attrs = interface(node.get("inherit"), ancestors + (name,))
        attrs.update(node.attrib)
        seen = set()
        for port in node:
            if port.tag not in ("input", "output"):
                continue
            key = (port.tag, port.get("name"))
            if not key[1] or key in seen:
                raise ValueError("duplicate or unnamed port in " + name)
            seen.add(key)
            previous = ports.get(key, {})
            if previous.get("type") and port.get("type") and previous["type"] != port.get("type"):
                raise ValueError(f"{name}.{key[1]}: incompatible inherited port type")
            merged = dict(previous)
            literal_attrs = ("value", "defaultgeomprop") if port.tag == "input" else ("value", "default")
            # A local default replaces an inherited spelling of that default.
            # An output's pass-through input and fallback literal are independent.
            if any(attr in port.attrib for attr in literal_attrs):
                for attr in literal_attrs:
                    merged.pop(attr, None)
            merged.update(port.attrib)
            ports[key] = merged
        return ports, attrs

    return interface


def with_legacy_output(ports, attrs):
    """Infer a legacy single output after all inherited attributes are overlaid."""
    if not any(key[0] == "output" for key in ports):
        if attrs.get("type") == "multioutput":
            raise ValueError("multioutput NodeDef has no outputs")
        ports[("output", "out")] = {"type": attrs.get("type", "")}
    return ports


def extract(path, selected):
    if not selected:
        raise ValueError("select at least one NodeDef")
    if len(set(selected)) != len(selected):
        raise ValueError("duplicate NodeDef selection")
    interface = interfaces(load_definitions(path))
    nodes = []
    for name in selected:
        ports = with_legacy_output(*interface(name))
        nodes.append((name, [
            (direction, port_name, port)
            for (direction, port_name), port in sorted(ports.items())
        ]))
    return nodes


# The attributes of a NodeDef and of its ports that OpenUSD's usdMtlx
# parser reads (`pxr/usd/usdMtlx/parser.cpp`, `ParseElement` and
# `ShaderBuilder::AddProperty`; `discovery.cpp` for `inherit`).
# `SOURCE_ATTRIBUTE` stands for the element's source URI (`getSourceUri`),
# relative to the MaterialX repository.
SDR_NODE_ATTRIBUTES = (
    SOURCE_ATTRIBUTE, "doc", "inherit", "internalgeomprops", "nodegroup", "target",
)
SDR_PORT_ATTRIBUTES = (
    "colorspace", "default", "defaultgeomprop", "defaultinput", "doc", "enum",
    "enumvalues", "target", "uifolder", "uimax", "uimin", "uiname", "uisoftmax",
    "uisoftmin", "uistep", "unit", "unittype", "value",
)


def declaring_element(definitions, name, tag, port_name):
    """The element MaterialX's `getActiveInputs`/`getActiveOutputs` gives
    for a port: the nearest NodeDef up the inheritance chain that declares
    it; None for an inferred legacy output."""
    while name in definitions:
        for port in definitions[name]:
            if port.tag == tag and port.get("name") == port_name:
                return name, port
        name = definitions[name].get("inherit")
    return None, None


def graph_nodes(path, definitions):
    """The `GRAPH_ATTRIBUTE` of each NodeDef a `<nodegraph nodedef>` of
    `path` implements, by NodeDef name."""
    root = ET.parse(path).getroot()
    if root.tag != "materialx":
        raise ValueError("expected materialx root")
    result = {}
    for graph in root:
        if graph.tag != "nodegraph":
            continue
        name = graph.get("nodedef")
        if name not in definitions:
            raise ValueError(f"node graph {graph.get('name')!r} implements no known NodeDef")
        if name in result:
            raise ValueError(f"several node graphs implement {name}")
        nodes = []
        for node in graph:
            if node.tag not in GRAPH_CATEGORIES:
                continue
            if not node.get("type") or " " in node.get("type") or "|" in node.get("type"):
                raise ValueError(f"{name}: unsupported node type {node.get('type')!r}")
            text = f"{node.tag} {node.get('type')}"
            if node.tag == "geompropvalue":
                inputs = [i for i in node if i.tag == "input" and i.get("name") == "geomprop"]
                if not inputs:
                    continue
                value = inputs[0].get("value", "")
                if "|" in value:
                    raise ValueError(f"{name}: unsupported geomprop {value!r}")
                text += " " + value
            nodes.append(text)
        if nodes:
            result[name] = "|".join(nodes)
    return result


def signatures(path, graphs=None):
    """[name, node, version, isdefaultversion, inputs, outputs, attributes,
    port attributes] of every NodeDef, in document order; ports are [name,
    type] pairs, inherited ones included. The version attributes are the
    NodeDef's own, as MaterialX reads them. Attributes are [name, value]
    pairs, with the NodeDef's `GRAPH_ATTRIBUTE` from `graphs`, a file of
    node graphs, when given; each port's (inputs, then outputs) are
    [inherited, pairs], from the element that declares it, inherited when
    an ancestor does."""
    definitions = load_definitions(path)
    graph = graph_nodes(graphs, definitions) if graphs else {}
    interface = interfaces(definitions)
    result = []
    for name, element in definitions.items():
        if not element.get("node"):
            raise ValueError(f"NodeDef {name!r} names no node")
        ports = with_legacy_output(*interface(name))

        def typed(direction):
            return [
                [port_name, port.get("type", "")]
                for (tag, port_name), port in ports.items()
                if tag == direction
            ]

        def kept(element, names):
            return [[key, element.get(key)] for key in names if element.get(key) is not None]

        port_attributes = []
        for direction in ("input", "output"):
            for (tag, port_name) in ports:
                if tag != direction:
                    continue
                owner, port = declaring_element(definitions, name, tag, port_name)
                port_attributes.append([
                    owner is not None and owner != name,
                    [] if port is None else kept(port, SDR_PORT_ATTRIBUTES),
                ])
        result.append([
            name,
            element.get("node"),
            element.get("version", ""),
            element.get("isdefaultversion") == "true",
            typed("input"),
            typed("output"),
            kept(element, SDR_NODE_ATTRIBUTES)
            + ([[GRAPH_ATTRIBUTE, graph[name]]] if name in graph else []),
            port_attributes,
        ])
    return result


if __name__ == "__main__":
    try:
        if sys.argv[1] == "--signatures":
            graphs = Path(sys.argv[3]) if len(sys.argv) > 3 else None
            json.dump(signatures(Path(sys.argv[2]), graphs), sys.stdout)
        else:
            json.dump(extract(Path(sys.argv[1]), sys.argv[2:]), sys.stdout)
    except (OSError, ValueError, ET.ParseError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)

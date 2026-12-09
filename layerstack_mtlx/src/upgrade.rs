// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `MaterialX` 1.38 to 1.39 document upgrade.
//!
//! OpenUSD's `usdMtlx` reads a `.mtlx` file through `MaterialX`, whose
//! reader upgrades an older document to the library's version before
//! anything sees it (`documentFromXml` calls `Document::upgradeVersion`).
//! OpenUSD 26.11 builds against `MaterialX` 1.39.5, so a 1.38 document is
//! translated as the 1.39 document the upgrade makes of it, and its
//! materials record `config:mtlx:version = "1.39"`. This pass makes the
//! same rewrites on the element tree a document is read into
//! ([`crate::tree`]), in the same order and with the same names, before
//! the tree is lowered to an [`MtlxDocument`](crate::MtlxDocument), whose
//! [`upgraded_from`](crate::MtlxDocument::upgraded_from) then records the
//! version as written:
//!
//! 1. Each port's `channels` attribute becomes a `swizzle` node placed
//!    before the port's node (or the port, for a graph's own port), whose
//!    `in` takes the port's connection with the upstream node's type
//!    (inferred from the channel pattern, or `color4`/`color3`, when the
//!    upstream is unknown or `multioutput`); a scalar-to-scalar `channels`
//!    is dropped.
//! 2. Then every node, in document order:
//!    - `layer` over a `thin_film_bsdf`: each `dielectric_bsdf`,
//!      `conductor_bsdf` and `generalized_schlick_bsdf` upstream whose
//!      `scatter_mode` is not `T` takes the film's `thickness` and `ior`
//!      as `thinfilm_thickness` and `thinfilm_ior`; what read the layer
//!      reads its base, and the layer and the film are removed;
//!    - `subsurface_bsdf` with a `vector3` `radius`: a `convert` to
//!      `color3` feeds it;
//!    - `switch` with a constant `which` of 5 or more: `which` becomes 0,
//!      as the five-input node fell back to its first input;
//!    - `swizzle`: becomes a `constant` (a constant `in`, or every
//!      channel `0` or `1`), an `extract` (one channel), a `convert`
//!      (`rgb`, `rgba`, `xyz`, `xyzw` and scalar broadcasts), a `combineN`
//!      (a scalar source), or a `separateN` feeding a `combineN`;
//!    - `atan2`: `in1` and `in2` become `iny` and `inx`;
//!    - `normalmap`: object space becomes `normalize((in * 2) - 1)`;
//!      otherwise `space` is dropped, a `normal` or `tangent` without a
//!      `bitangent` gets `normalize(cross(normal, tangent))` as one, and
//!      `nodedef="ND_normalmap"` becomes `ND_normalmap_float`.
//!
//! New nodes are named as `Element::createValidChildName` names them
//! (`swizzle`, then `swizzle2`, ...). Where `MaterialX` throws, such as
//! renaming `in1` beside an `iny`, reading fails with the same reason.
//!
//! Only a 1.38 document is upgraded, and only it is read into a tree; a
//! document of any other version is lowered straight from the parsed XML.
//! One older than 1.38 is read as written: `MaterialX` would first apply
//! its upgrades from 1.22 through 1.37, which this crate does not carry.
//!
//! Names are matched as written, as `MaterialX` matches them: a prefixed
//! `<v:normalmap>` is not upgraded. A `switch`'s `which` reads as a C++
//! stream reads its type, as `ValueElement::getValue` reads it.
//!
//! A document's `<xi:include>`s are upgraded each by its own version, as
//! `MaterialX` reads them. Read with
//! [`parse_mtlx_with_includes`](crate::parse_mtlx_with_includes), the
//! elements they bring in are in the tree first, as `MaterialX` imports
//! them, and the upgrade reads them where its result depends on them (the
//! type of a node a `channels` attribute reads, a name a new node must not
//! take), but does not rewrite them. `MaterialX`'s does: there the 1.38
//! rules reach 1.39 elements, so that an included ten-input `switch`
//! selecting input 7 is reset to 0, and an included `normalmap` with a
//! `normal` gains a second bitangent graph. Read with
//! [`parse_mtlx_with_options`](crate::parse_mtlx_with_options) and merged
//! later ([`resolve_includes_with`](crate::resolve_includes_with)), the
//! includes are not seen at all. [`MtlxFileFormat`](crate::MtlxFileFormat)
//! reads a document with [`parse_mtlx_with_includes`](crate::parse_mtlx_with_includes),
//! its includes through the stage document's storage.
//!
//! Reference: `MaterialX` 1.39.5 `source/MaterialXCore/Version.cpp`
//! (`Document::upgradeVersion`, "Upgrade from 1.38 to 1.39"),
//! `Interface.cpp` (`PortElement::getConnectedNode`,
//! `Input::getConnectedNode`, `PortElement::getConnectedOutput`),
//! `Node.cpp` (`Node::getDownstreamPorts`) and `Traversal.cpp`
//! (`TreeIterator`, `GraphIterator`).

use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};
use hashbrown::HashSet;

use crate::{
    error::{MtlxError, MtlxErrorKind},
    nodedef::{document_version, stoi},
    tree::{ElementId, Kind, Tree},
};

/// Whether a document of `version` is upgraded: it is `MaterialX` 1.38
/// (`Document::getVersionIntegers`).
pub(crate) fn upgrades(version: &str) -> bool {
    document_version(version) == (1, 38)
}

/// Upgrades `tree`, read from a `MaterialX` 1.38 document, in place,
/// returning the `version` it was written with.
///
/// # Errors
///
/// Fails where `MaterialX`'s upgrade throws: a name an added or renamed
/// element needs is taken, or a `layer`'s upstream graph has a cycle.
pub(crate) fn upgrade_version(tree: &mut Tree<'_>) -> Result<Option<String>, MtlxError> {
    let version = tree.attr(Tree::ROOT, "version");
    if !upgrades(version) {
        return Ok(None);
    }
    let written = version.to_string();
    convert_channels(tree)?;
    let unused = upgrade_nodes(tree)?;
    for node in unused {
        if let Some(parent) = tree.parent(node) {
            tree.remove_child(parent, node);
        }
    }
    // `InterfaceElement::setVersionIntegers(1, 39)`.
    tree.set_attribute(Tree::ROOT, "version", "1.39");
    Ok(Some(written))
}

/// `TreeIterator`: every element from the root, depth first, reading each
/// element's children as they are when the walk reaches them, so that
/// `visit` may edit the tree as `MaterialX`'s loops do.
fn traverse_tree<'a>(
    tree: &mut Tree<'a>,
    mut visit: impl FnMut(&mut Tree<'a>, ElementId) -> Result<(), MtlxError>,
) -> Result<(), MtlxError> {
    let mut stack: Vec<(ElementId, usize)> = Vec::new();
    let mut current = Some(Tree::ROOT);
    while let Some(element) = current {
        current = None;
        // What an `<xi:include>` brought in is never rewritten
        // ([`crate::tree`]).
        let foreign = tree.is_foreign(element);
        if !foreign {
            visit(tree, element)?;
        }
        if let Some(&first) = tree.children(element).first().filter(|_| !foreign) {
            stack.push((element, 0));
            current = Some(first);
            continue;
        }
        while let Some((parent, index)) = stack.last_mut() {
            let siblings = tree.children(*parent);
            if *index + 1 < siblings.len() {
                *index += 1;
                current = Some(siblings[*index]);
                break;
            }
            stack.pop();
        }
    }
    Ok(())
}

/// Channel patterns that name the upstream type of a connection whose
/// upstream node is unknown or `multioutput`.
const CHANNEL_ATTRIBUTE_PATTERNS: [(&[&str], &str); 3] = [
    (&["xx", "xxx", "xxxx"], "float"),
    (&["xyz", "x", "y", "z"], "vector3"),
    (&["rgba", "a"], "color4"),
];

/// Pass one: each port's `channels` attribute becomes a `swizzle` node.
fn convert_channels(tree: &mut Tree<'_>) -> Result<(), MtlxError> {
    traverse_tree(tree, |tree, port| {
        if !matches!(tree.kind(port), Kind::Input | Kind::Output) {
            return Ok(());
        }
        let channels = tree.attr(port, "channels").to_string();
        if channels.is_empty() {
            return Ok(());
        }
        let (Some(parent), Some(graph)) = (tree.parent(port), tree.graph_of(port)) else {
            return Ok(());
        };
        let port_type = tree.attr(port, "type").to_string();

        // Determine the upstream type.
        let mut upstream_type = connected_node(tree, port)
            .map(|node| tree.attr(node, "type").to_string())
            .unwrap_or_default();
        if upstream_type.is_empty() || upstream_type == "multioutput" {
            if let Some((_, pattern_type)) = CHANNEL_ATTRIBUTE_PATTERNS
                .iter()
                .find(|(patterns, _)| patterns.contains(&channels.as_str()))
            {
                upstream_type = (*pattern_type).to_string();
            }
            if upstream_type.is_empty() || upstream_type == "multioutput" {
                let inferred = if port_type == "color3" {
                    "color4"
                } else {
                    "color3"
                };
                upstream_type = inferred.to_string();
            }
        }

        // A purely scalar connection drops its channels.
        if upstream_type == "float" && port_type == "float" {
            tree.remove_attribute(port, "channels");
            return Ok(());
        }

        let name = tree.valid_child_name(graph, "swizzle");
        let swizzle = add_node(tree, graph, "swizzle", name, port_type)?;
        let anchor = if tree.parent(parent) == Some(graph) {
            tree.name(parent).to_string()
        } else {
            tree.name(port).to_string()
        };
        if let Some(index) = tree.child_index(graph, &anchor) {
            tree.set_child_index(graph, swizzle, index);
        }
        let input = add_input(tree, swizzle, "in", "color3")?;
        tree.copy_content(input, port)?;
        tree.remove_attribute(input, "channels");
        tree.set_attribute(input, "type", upstream_type);
        set_input_value(tree, swizzle, "channels", "string", channels)?;

        // Connect the original port to the swizzle. Its `nodegraph` is gone
        // with the connection, so `MaterialX`'s update of a nodegraph
        // reference that follows finds none.
        set_connected_node(tree, port, swizzle);
        tree.remove_attribute(port, "output");
        tree.remove_attribute(port, "interfacename");
        tree.remove_attribute(port, "channels");
        Ok(())
    })
}

/// The BSDFs a thin-film layer becomes parameters of.
const BSDF_WITH_THINFILM: [&str; 3] = [
    "dielectric_bsdf",
    "conductor_bsdf",
    "generalized_schlick_bsdf",
];

/// Pass two: every node's own upgrade. Returns the nodes the thin-film
/// conversion leaves unused, removed once the walk is over.
fn upgrade_nodes(tree: &mut Tree<'_>) -> Result<Vec<ElementId>, MtlxError> {
    let mut unused = Vec::new();
    traverse_tree(tree, |tree, node| {
        if tree.kind(node) != Kind::Node {
            return Ok(());
        }
        match tree.category(node) {
            "layer" => upgrade_thin_film_layer(tree, node, &mut unused),
            "subsurface_bsdf" => upgrade_subsurface(tree, node),
            "switch" => {
                upgrade_switch(tree, node);
                Ok(())
            }
            "swizzle" => upgrade_swizzle(tree, node),
            "atan2" => {
                if let Some(input) = tree.child_of_kind(node, "in1", Kind::Input) {
                    tree.rename(input, "iny")?;
                }
                if let Some(input) = tree.child_of_kind(node, "in2", Kind::Input) {
                    tree.rename(input, "inx")?;
                }
                Ok(())
            }
            "normalmap" => upgrade_normalmap(tree, node),
            _ => Ok(()),
        }
    })?;
    Ok(unused)
}

/// A `layer` of a `thin_film_bsdf` over a base becomes thin-film
/// parameters on the BSDFs upstream of it.
fn upgrade_thin_film_layer(
    tree: &mut Tree<'_>,
    node: ElementId,
    unused: &mut Vec<ElementId>,
) -> Result<(), MtlxError> {
    let top = node_input_connection(tree, node, "top");
    let base = node_input_connection(tree, node, "base");
    let (Some(top), Some(base)) = (top, base) else {
        return Ok(());
    };
    if tree.category(top) != "thin_film_bsdf" {
        return Ok(());
    }

    let mut walk = GraphWalk::new(node);
    loop {
        let upstream = walk.upstream;
        if let Some(upstream) = upstream
            && !tree.is_foreign(upstream)
            && BSDF_WITH_THINFILM.contains(&tree.category(upstream))
        {
            let scatter_mode = tree.child_of_kind(upstream, "scatter_mode", Kind::Input);
            if scatter_mode.is_none_or(|mode| tree.attr(mode, "value") != "T") {
                copy_input_with_bindings(tree, top, "thickness", upstream, "thinfilm_thickness")?;
                copy_input_with_bindings(tree, top, "ior", upstream, "thinfilm_ior")?;
            }
        }
        if !walk.advance(tree)? {
            break;
        }
    }

    // Bypass the thin-film layer operator.
    let base_name = tree.name(base).to_string();
    for port in downstream_ports(tree, node) {
        tree.set_attribute(port, "nodename", base_name.clone());
    }
    unused.push(node);
    if !tree.is_foreign(top) {
        unused.push(top);
    }
    Ok(())
}

/// A `vector3` `radius` of a `subsurface_bsdf` goes through a `convert`
/// to `color3`.
fn upgrade_subsurface(tree: &mut Tree<'_>, node: ElementId) -> Result<(), MtlxError> {
    let Some(radius) = tree.child_of_kind(node, "radius", Kind::Input) else {
        return Ok(());
    };
    if tree.attr(radius, "type") != "vector3" {
        return Ok(());
    }
    let Some(graph) = tree.graph_of(node) else {
        return Ok(());
    };
    let name = tree.valid_child_name(graph, "convert");
    let convert = add_node(tree, graph, "convert", name, "color3")?;
    copy_input_with_bindings(tree, node, "radius", convert, "in")?;
    set_connected_node(tree, radius, convert);
    tree.set_attribute(radius, "type", "color3");
    Ok(())
}

/// A constant `which` of 5 or more selected the first of a `switch`'s five
/// inputs; with ten it would select another, so it becomes 0.
fn upgrade_switch(tree: &mut Tree<'_>, node: ElementId) {
    let Some(which) = tree.child_of_kind(node, "which", Kind::Input) else {
        return;
    };
    let Some(value) = tree.attribute(which, "value") else {
        return;
    };
    // `ValueElement::getValue`: typed by the input's type; a value that
    // does not parse is no `int` or `float`, and stays.
    match tree.attr(which, "type") {
        "integer" if parse_int(value).is_some_and(|which| which >= 5) => {
            set_value(tree, which, "integer", "0");
        }
        "float" if parse_float(value).is_some_and(|which| which >= 5.0) => {
            set_value(tree, which, "float", "0");
        }
        _ => {}
    }
}

/// The number of channels of a type a `swizzle` reads or writes.
fn channel_count(type_name: &str) -> Option<usize> {
    match type_name {
        "float" => Some(1),
        "vector2" => Some(2),
        "color3" | "vector3" => Some(3),
        "color4" | "vector4" => Some(4),
        _ => None,
    }
}

/// The source channel a channel letter reads.
fn channel_index(channel: u8) -> Option<usize> {
    match channel {
        b'r' | b'x' => Some(0),
        b'g' | b'y' => Some(1),
        b'b' | b'z' => Some(2),
        b'a' | b'w' => Some(3),
        _ => None,
    }
}

/// Whether a channel letter is a constant, `0` or `1`.
fn is_constant_channel(channel: u8) -> bool {
    matches!(channel, b'0' | b'1')
}

/// The channel patterns, with their source channel count, a `convert`
/// performs.
const CHANNEL_CONVERT_PATTERNS: [(&str, usize); 10] = [
    ("rgb", 3),
    ("rgb", 4),
    ("rgba", 4),
    ("xyz", 3),
    ("xyz", 4),
    ("xyzw", 4),
    ("rr", 1),
    ("rrr", 1),
    ("xx", 1),
    ("xxx", 1),
];

/// A `swizzle` node, which 1.39 removed, becomes the nodes that do its
/// work.
fn upgrade_swizzle(tree: &mut Tree<'_>, node: ElementId) -> Result<(), MtlxError> {
    let in_input = tree.child_of_kind(node, "in", Kind::Input);
    let source_type = in_input.map_or("float", |input| tree.attr(input, "type"));
    let source_type = source_type.to_string();
    let dest_type = tree.attr(node, "type").to_string();
    let (Some(source_count), Some(dest_count)) =
        (channel_count(&source_type), channel_count(&dest_type))
    else {
        return Ok(());
    };
    let channels_input = tree.child_of_kind(node, "channels", Kind::Input);
    let channels = channels_input
        .map(|input| tree.attr(input, "value").to_string())
        .unwrap_or_default();
    let channel = |i: usize| channels.as_bytes().get(i).copied();

    // A connection and a value both: the value goes.
    if let Some(input) = in_input
        && tree.has_attribute(input, "value")
        && ["nodename", "nodegraph", "interfacename"]
            .iter()
            .any(|key| tree.has_attribute(input, key))
    {
        tree.remove_attribute(input, "value");
    }

    // A constant `in`, or none, or only constant channels: a `constant`.
    let constant = in_input.is_none_or(|input| tree.has_attribute(input, "value"))
        || (0..dest_count).all(|i| channel(i).is_some_and(is_constant_channel));

    if constant {
        tree.set_category(node, "constant");
        if tree.has_attribute(node, "nodedef") {
            tree.set_attribute(node, "nodedef", format!("ND_constant_{dest_type}"));
        }
        let value = in_input.map_or("0", |input| tree.attr(input, "value"));
        // `splitString` over `ARRAY_VALID_SEPARATORS`, `", "`.
        let original: Vec<String> = value
            .split([',', ' '])
            .filter(|token| !token.is_empty())
            .map(ToString::to_string)
            .collect();
        let mut tokens = Vec::with_capacity(dest_count);
        for i in 0..dest_count {
            match channel(i) {
                Some(c) if channel_index(c).is_some_and(|index| index < original.len()) => {
                    let index = channel_index(c).unwrap_or_default();
                    tokens.push(original[index].clone());
                    continue;
                }
                // `std::to_string` of the constant.
                Some(b'0') => {
                    tokens.push(String::from("0.000000"));
                    continue;
                }
                Some(b'1') => {
                    tokens.push(String::from("1.000000"));
                    continue;
                }
                _ => {}
            }
            // An invalid or missing channel repeats the first.
            let Some(first) = original.first() else {
                return Err(MtlxError::new(
                    MtlxErrorKind::Unsupported,
                    "upgrading to MaterialX 1.39: a `swizzle` of an empty value has no \
                     channel to repeat",
                )
                .at_element(tree.path(node)));
            };
            tokens.push(first.clone());
        }
        let value_input = add_input(tree, node, "value", dest_type)?;
        tree.set_attribute(value_input, "value", tokens.join(", "));
        if let Some(input) = in_input {
            tree.remove_child(node, input);
        }
    } else if dest_count == 1 {
        tree.set_category(node, "extract");
        if tree.has_attribute(node, "nodedef") {
            tree.set_attribute(node, "nodedef", format!("ND_extract_{source_type}"));
        }
        if let Some(index) = channel(0).and_then(channel_index) {
            set_input_value(tree, node, "index", "integer", index.to_string())?;
        }
    } else if source_type != dest_type
        && CHANNEL_CONVERT_PATTERNS.contains(&(channels.as_str(), source_count))
    {
        tree.set_category(node, "convert");
        if tree.has_attribute(node, "nodedef") {
            tree.set_attribute(
                node,
                "nodedef",
                format!("ND_convert_{source_type}_{dest_type}"),
            );
        }
    } else if source_count == 1 {
        set_combine(tree, node, dest_count, &dest_type);
        for i in 0..dest_count {
            let input = add_input(tree, node, format!("in{}", i + 1), "float")?;
            match channel(i) {
                Some(b'0') => set_value(tree, input, "float", "0"),
                Some(b'1') => set_value(tree, input, "float", "1"),
                _ => {
                    let name = tree.name(input).to_string();
                    copy_input_with_bindings(tree, node, "in", node, &name)?;
                }
            }
        }
        if let Some(input) = in_input {
            tree.remove_child(node, input);
        }
    } else {
        let Some(graph) = tree.graph_of(node) else {
            return Ok(());
        };
        let name = tree.valid_child_name(graph, "separate");
        let category = format!("separate{source_count}");
        let separate = add_node(tree, graph, category, name, "multioutput")?;
        let node_name = tree.name(node).to_string();
        if let Some(index) = tree.child_index(graph, &node_name) {
            tree.set_child_index(graph, separate, index);
        }
        set_combine(tree, node, dest_count, &dest_type);
        let color_source = matches!(source_type.as_str(), "color3" | "color4");
        for i in 0..dest_count {
            let input = add_input(tree, node, format!("in{}", i + 1), "float")?;
            let output = match channel(i) {
                Some(c) if channel_index(c).is_some() => format!("out{}", char::from(c)),
                Some(b'0') => {
                    set_value(tree, input, "float", "0");
                    continue;
                }
                Some(b'1') => {
                    set_value(tree, input, "float", "1");
                    continue;
                }
                // An invalid or missing channel reads the first.
                _ if color_source => String::from("outr"),
                _ => String::from("outx"),
            };
            set_connected_node(tree, input, separate);
            tree.set_attribute(input, "output", output);
        }
        copy_input_with_bindings(tree, node, "in", separate, "in")?;
        if let Some(input) = in_input {
            tree.remove_child(node, input);
        }
    }

    if let Some(input) = channels_input {
        tree.remove_child(node, input);
    }
    Ok(())
}

/// Turns a `swizzle` into a `combineN` of `count` channels.
fn set_combine(tree: &mut Tree<'_>, node: ElementId, count: usize, dest_type: &str) {
    tree.set_category(node, format!("combine{count}"));
    if tree.has_attribute(node, "nodedef") {
        tree.set_attribute(node, "nodedef", format!("ND_combine{count}_{dest_type}"));
    }
}

/// A `normalmap`: object space becomes a graph; tangent space loses its
/// `space` input and gains a `bitangent` when it has a `normal` or
/// `tangent` without one.
fn upgrade_normalmap(tree: &mut Tree<'_>, node: ElementId) -> Result<(), MtlxError> {
    let space = tree.child_of_kind(node, "space", Kind::Input);
    if space.is_some_and(|space| tree.attr(space, "value") == "object") {
        let Some(graph) = tree.graph_of(node) else {
            return Ok(());
        };
        let name = tree.valid_child_name(graph, "multiply");
        let multiply = add_node(tree, graph, "multiply", name, "vector3")?;
        copy_input_with_bindings(tree, node, "in", multiply, "in1")?;
        set_input_value(tree, multiply, "in2", "float", "2")?;
        let name = tree.valid_child_name(graph, "subtract");
        let subtract = add_node(tree, graph, "subtract", name, "vector3")?;
        let input = add_input(tree, subtract, "in1", "vector3")?;
        set_connected_node(tree, input, multiply);
        set_input_value(tree, subtract, "in2", "float", "1")?;
        tree.set_category(node, "normalize");
        for input in tree.children_of_kind(node, Kind::Input) {
            tree.remove_child(node, input);
        }
        let input = add_input(tree, node, "in", "vector3")?;
        set_connected_node(tree, input, subtract);
        if tree.has_attribute(node, "nodedef") {
            tree.set_attribute(node, "nodedef", "ND_normalize_vector3");
        }
        return Ok(());
    }

    if let Some(space) = space {
        tree.remove_child(node, space);
    }
    let normal = tree.child_of_kind(node, "normal", Kind::Input);
    let tangent = tree.child_of_kind(node, "tangent", Kind::Input);
    let bitangent = tree.child_of_kind(node, "bitangent", Kind::Input);
    if (normal.is_some() || tangent.is_some())
        && bitangent.is_none()
        && let Some(graph) = tree.graph_of(node)
    {
        let name = tree.valid_child_name(graph, "normalmap_cross");
        let cross = add_node(tree, graph, "crossproduct", name, "vector3")?;
        copy_input_with_bindings(tree, node, "normal", cross, "in1")?;
        copy_input_with_bindings(tree, node, "tangent", cross, "in2")?;
        let name = tree.valid_child_name(graph, "normalmap_cross_norm");
        let normalize = add_node(tree, graph, "normalize", name, "vector3")?;
        let input = add_input(tree, normalize, "in", "vector3")?;
        set_connected_node(tree, input, cross);
        let input = add_input(tree, node, "bitangent", "vector3")?;
        set_connected_node(tree, input, normalize);
    }
    if tree.attr(node, "nodedef") == "ND_normalmap" {
        tree.set_attribute(node, "nodedef", "ND_normalmap_float");
    }
    Ok(())
}

/// `GraphElement::addNode`: a new last child of `graph`, a node whatever
/// its category.
fn add_node<'a>(
    tree: &mut Tree<'a>,
    graph: ElementId,
    category: impl Into<Cow<'a, str>>,
    name: String,
    type_name: impl Into<Cow<'a, str>>,
) -> Result<ElementId, MtlxError> {
    let node = tree.add_child(graph, category, name)?;
    tree.set_kind(node, Kind::Node);
    tree.set_attribute(node, "type", type_name);
    Ok(node)
}

/// `InterfaceElement::addInput`.
fn add_input<'a>(
    tree: &mut Tree<'a>,
    node: ElementId,
    name: impl Into<Cow<'a, str>>,
    type_name: impl Into<Cow<'a, str>>,
) -> Result<ElementId, MtlxError> {
    let input = tree.add_child(node, "input", name)?;
    tree.set_attribute(input, "type", type_name);
    Ok(input)
}

/// `ValueElement::setValue`: the value's type, then its string.
fn set_value<'a>(
    tree: &mut Tree<'a>,
    element: ElementId,
    type_name: &'static str,
    value: impl Into<Cow<'a, str>>,
) {
    tree.set_attribute(element, "type", type_name);
    tree.set_attribute(element, "value", value);
}

/// `InterfaceElement::setInputValue`: the input named `name`, added when
/// there is none, takes the value.
fn set_input_value<'a>(
    tree: &mut Tree<'a>,
    node: ElementId,
    name: &'static str,
    type_name: &'static str,
    value: impl Into<Cow<'a, str>>,
) -> Result<(), MtlxError> {
    let input = match tree.child_of_kind(node, name, Kind::Input) {
        Some(input) => input,
        None => add_input(tree, node, name, "color3")?,
    };
    set_value(tree, input, type_name, value);
    Ok(())
}

/// `PortElement::setConnectedNode`.
fn set_connected_node(tree: &mut Tree<'_>, port: ElementId, node: ElementId) {
    let name = tree.name(node).to_string();
    tree.set_attribute(port, "nodename", name);
    tree.remove_attribute(port, "value");
    tree.remove_attribute(port, "nodegraph");
    tree.remove_attribute(port, "interfacename");
}

/// `copyInputWithBindings`: `dest`'s input `dest_name`, added with the
/// source's type when missing, takes the content of `source`'s input
/// `source_name`, when there is one.
fn copy_input_with_bindings(
    tree: &mut Tree<'_>,
    source: ElementId,
    source_name: &str,
    dest: ElementId,
    dest_name: &str,
) -> Result<(), MtlxError> {
    let Some(source_input) = tree.child_of_kind(source, source_name, Kind::Input) else {
        return Ok(());
    };
    let dest_input = match tree.child_of_kind(dest, dest_name, Kind::Input) {
        Some(input) => input,
        None => {
            let type_name = tree.attr(source_input, "type").to_string();
            add_input(tree, dest, dest_name.to_string(), type_name)?
        }
    };
    tree.copy_content(dest_input, source_input)
}

/// `Node::getConnectedNode(inputName)`.
fn node_input_connection(tree: &Tree<'_>, node: ElementId, name: &str) -> Option<ElementId> {
    let input = tree.child_of_kind(node, name, Kind::Input)?;
    connected_node(tree, input)
}

/// The node a port reads: `Input::getConnectedNode` for an input,
/// `PortElement::getConnectedNode` for an output.
fn connected_node(tree: &Tree<'_>, port: ElementId) -> Option<ElementId> {
    if tree.kind(port) == Kind::Input {
        input_connected_node(tree, port, 0)
    } else {
        port_connected_node(tree, port)
    }
}

/// `PortElement::getConnectedNode`: the node its graph has of the port's
/// `nodename`.
fn port_connected_node(tree: &Tree<'_>, port: ElementId) -> Option<ElementId> {
    let graph = tree.graph_of(port)?;
    tree.child_of_kind(graph, tree.attr(port, "nodename"), Kind::Node)
}

/// How many interface inputs a connection is followed through; a graph
/// input naming itself would otherwise never end.
const MAX_INTERFACE_DEPTH: usize = 64;

/// `Input::getConnectedNode`: through a connected interface input, a
/// compound graph's input's document node, a connected output, else the
/// port's own `nodename`.
fn input_connected_node(tree: &Tree<'_>, input: ElementId, depth: usize) -> Option<ElementId> {
    if tree.has_attribute(input, "interfacename")
        && depth < MAX_INTERFACE_DEPTH
        && let Some(graph) = tree.graph_of(input)
        && let Some(interface) =
            tree.child_of_kind(graph, tree.attr(input, "interfacename"), Kind::Input)
        && (tree.has_attribute(interface, "nodename") || tree.has_attribute(interface, "nodegraph"))
    {
        return input_connected_node(tree, interface, depth + 1);
    }
    if tree
        .parent(input)
        .is_some_and(|parent| tree.kind(parent) == Kind::NodeGraph)
        && let Some(node) = tree.child_of_kind(Tree::ROOT, tree.attr(input, "nodename"), Kind::Node)
    {
        return Some(node);
    }
    if let Some(output) = connected_output(tree, input)
        && let Some(node) = port_connected_node(tree, output)
    {
        return Some(node);
    }
    port_connected_node(tree, input)
}

/// `PortElement::getConnectedOutput`: the output of the graph or node the
/// port names (its first, without an `output`), found beside the port's
/// node or at the root, else a document output of the port's `output`.
fn connected_output(tree: &Tree<'_>, port: ElementId) -> Option<ElementId> {
    let output_name = tree.attr(port, "output");
    let scope = tree.parent(port).and_then(|parent| tree.parent(parent));
    let pick = |owner: ElementId| {
        let outputs = tree.children_of_kind(owner, Kind::Output);
        match (outputs.first(), output_name.is_empty()) {
            (None, _) => None,
            (Some(&first), true) => Some(first),
            (Some(_), false) => tree.child_of_kind(owner, output_name, Kind::Output),
        }
    };
    let resolve = |name: &str, kind: Kind| {
        tree.resolve_reference(port, name, kind, scope)
            .or_else(|| tree.resolve_reference(port, name, kind, None))
    };
    let result = if tree.has_attribute(port, "nodegraph") {
        resolve(tree.attr(port, "nodegraph"), Kind::NodeGraph).and_then(pick)
    } else if tree.has_attribute(port, "nodename") {
        resolve(tree.attr(port, "nodename"), Kind::Node).and_then(pick)
    } else {
        None
    };
    result.or_else(|| tree.child_of_kind(Tree::ROOT, output_name, Kind::Output))
}

/// `Node::getDownstreamPorts`: the ports of the document whose `nodename`
/// (or, without one, `nodegraph`) names `node` and that read it.
fn downstream_ports(tree: &mut Tree<'_>, node: ElementId) -> Vec<ElementId> {
    let wanted = tree.qualified_name(node, tree.name(node));
    let mut ports = Vec::new();
    // Reading only: the walk edits nothing.
    let _ = traverse_tree(tree, |tree, element| {
        if matches!(tree.kind(element), Kind::Input | Kind::Output) {
            let node_name = tree.attr(element, "nodename");
            let key = if node_name.is_empty() {
                tree.attr(element, "nodegraph")
            } else {
                node_name
            };
            if !key.is_empty()
                && tree.qualified_name(element, key) == wanted
                && connected_node(tree, element) == Some(node)
            {
                ports.push(element);
            }
        }
        Ok(())
    });
    ports
}

/// An edge of a [`GraphWalk`]: downstream element, connecting input and
/// upstream element.
type Edge = (Option<ElementId>, Option<ElementId>, Option<ElementId>);

/// `GraphIterator` from a node: every edge upstream of it, depth first,
/// each once, reading each node's inputs as they are when the walk
/// reaches them. The first edge has the start node upstream and nothing
/// downstream.
struct GraphWalk {
    stack: Vec<(ElementId, usize)>,
    path: HashSet<ElementId>,
    visited: HashSet<Edge>,
    upstream: Option<ElementId>,
}

impl GraphWalk {
    fn new(start: ElementId) -> Self {
        let mut path = HashSet::new();
        path.insert(start);
        Self {
            stack: Vec::new(),
            path,
            visited: HashSet::new(),
            upstream: Some(start),
        }
    }

    /// The number of upstream edges of an element: a node's inputs.
    fn edge_count(tree: &Tree<'_>, element: ElementId) -> usize {
        if tree.kind(element) == Kind::Node {
            tree.children_of_kind(element, Kind::Input).len()
        } else {
            0
        }
    }

    /// `Node::getUpstreamEdge(index)`, when the input reads a node.
    fn edge(tree: &Tree<'_>, element: ElementId, index: usize) -> Option<Edge> {
        let input = *tree.children_of_kind(element, Kind::Input).get(index)?;
        let upstream = input_connected_node(tree, input, 0)?;
        Some((Some(element), Some(input), Some(upstream)))
    }

    /// Follows `edge` unless it was walked already; a node already on the
    /// path is a cycle, which `MaterialX` throws on.
    fn try_extend(&mut self, tree: &Tree<'_>, edge: Option<Edge>) -> Result<bool, MtlxError> {
        let Some(edge @ (_, _, Some(upstream))) = edge else {
            return Ok(false);
        };
        if !self.visited.insert(edge) {
            return Ok(false);
        }
        if !self.path.insert(upstream) {
            return Err(MtlxError::new(
                MtlxErrorKind::CyclicReference,
                "upgrading to MaterialX 1.39: a `layer`'s upstream graph has a cycle",
            )
            .at_element(tree.path(upstream)));
        }
        self.upstream = Some(upstream);
        Ok(true)
    }

    /// `GraphIterator::operator++`; `false` once the walk is over.
    fn advance(&mut self, tree: &Tree<'_>) -> Result<bool, MtlxError> {
        if let Some(upstream) = self.upstream
            && Self::edge_count(tree, upstream) > 0
        {
            self.stack.push((upstream, 0));
            if self.try_extend(tree, Self::edge(tree, upstream, 0))? {
                return Ok(true);
            }
        }
        loop {
            if let Some(upstream) = self.upstream.take() {
                self.path.remove(&upstream);
            }
            let Some(&mut (element, ref mut index)) = self.stack.last_mut() else {
                return Ok(false);
            };
            if *index + 1 < Self::edge_count(tree, element) {
                *index += 1;
                let edge = Self::edge(tree, element, *index);
                if self.try_extend(tree, edge)? {
                    return Ok(true);
                }
                continue;
            }
            self.path.remove(&element);
            self.stack.pop();
        }
    }
}

/// A C++ `std::istream >> int`: leading white space, a sign and digits,
/// whatever follows; `None` without digits or beyond `int`, as `stoi`.
fn parse_int(text: &str) -> Option<i32> {
    stoi(text).map(|(value, _)| value)
}

/// A C++ `std::istream >> float` as libc++ reads one (`num_get`): after
/// leading white space, the longest run of characters a number may hold
/// (digits, hex digits, `x`, signs, `p`, `.`, and `i` and `n` for the
/// infinities and NaN it then refuses) must read whole as a decimal or
/// hexadecimal `float`, and in range; `None` otherwise. `MaterialX`
/// 1.39.5's wheel, the oracle, reads `4.9999999` as 5, and refuses `6e`,
/// `6.5x`, `1e100`, `inf` and `nan`.
fn parse_float(text: &str) -> Option<f32> {
    let text = text.trim_start_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']);
    let run_len = text
        .bytes()
        .take_while(|b| b.is_ascii_hexdigit() || b"xXpPiInN+-.".contains(b))
        .count();
    let run = &text[..run_len];
    let (negative, unsigned) = match run.as_bytes().first() {
        Some(b'-') => (true, &run[1..]),
        Some(b'+') => (false, &run[1..]),
        _ => (false, run),
    };
    let value = match unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        Some(hex) => parse_hex_float(hex)?,
        None if unsigned.contains(['i', 'I', 'n', 'N']) => return None,
        None => unsigned.parse::<f32>().ok()?,
    };
    if !value.is_finite() {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// The digits of a hexadecimal float after `0x`: hex digits, an optional
/// fraction, and an optional binary exponent (`p`), read whole.
fn parse_hex_float(hex: &str) -> Option<f32> {
    let (digits, exponent) = match hex.find(['p', 'P']) {
        Some(at) => (&hex[..at], hex[at + 1..].parse::<i32>().ok()?),
        None => (hex, 0),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut mantissa = 0_f64;
    for digit in whole.chars().chain(fraction.chars()) {
        mantissa = mantissa * 16.0 + f64::from(digit.to_digit(16)?);
    }
    let scale = exponent.saturating_sub(i32::try_from(fraction.len()).ok()?.saturating_mul(4));
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a float `which` is read at `float` precision"
    )]
    Some((mantissa * libm_exp2(scale)) as f32)
}

/// `2^exponent`, saturating to zero and infinity.
fn libm_exp2(exponent: i32) -> f64 {
    let mut value = 1.0_f64;
    let step = if exponent < 0 { 0.5 } else { 2.0 };
    for _ in 0..exponent.unsigned_abs().min(2048) {
        value *= step;
    }
    value
}

#[cfg(test)]
mod tests {
    use super::{parse_float, parse_int};

    #[test]
    fn values_parse_as_a_cpp_stream_reads_them() {
        assert_eq!(parse_int(" 7.5"), Some(7));
        assert_eq!(parse_int("+12abc"), Some(12));
        assert_eq!(parse_int("abc"), None);
        assert_eq!(parse_int("99999999999"), None);
        assert_eq!(parse_float("5"), Some(5.0));
        assert_eq!(parse_float(" 6"), Some(6.0));
        assert_eq!(parse_float("4.9999999"), Some(5.0));
        assert!(parse_float("4.99999").is_some_and(|value| value < 5.0));
        assert_eq!(parse_float("0x10"), Some(16.0));
        assert_eq!(parse_float("6e"), None);
        assert_eq!(parse_float("6.5x"), None);
        assert_eq!(parse_float("1e100"), None);
        assert_eq!(parse_float("inf"), None);
        assert_eq!(parse_float("nan"), None);
        assert_eq!(parse_float("."), None);
    }
}

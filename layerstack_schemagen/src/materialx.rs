// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Convert selected `MaterialX` XML interfaces to the shader code generator's
//! model, and every `NodeDef`'s signature to a table.

use crate::shader_nodes::{Node, NodePort, finite_default};
use layerstack::{PropertyType, Value, Variability};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;
use std::sync::Arc;

type XmlPort = (String, String, BTreeMap<String, String>);
type XmlNode = (String, Vec<XmlPort>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Input,
    Output,
}

#[derive(Debug)]
enum Default {
    Literal(String),
    GeomProp(String),
    Input {
        name: String,
        fallback: Option<String>,
    },
}

#[derive(Debug)]
pub(crate) struct PortDefinition {
    name: String,
    direction: Direction,
    type_name: String,
    default: Option<Default>,
}

/// A `NodeDef`'s name, node, own `version` and `isdefaultversion`, its
/// input and output `(name, type)` pairs, inherited ones included, its own
/// attributes OpenUSD's `usdMtlx` parser reads, and each port's (inputs,
/// then outputs): whether an ancestor declares it, and its attributes.
type XmlSignature = (
    String,
    String,
    String,
    bool,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<(bool, Vec<(String, String)>)>,
);

/// The characters an attribute value's index is spelled in, two per index.
const INDEX_DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Runs `materialx.py` with `args`: the JSON it prints.
fn extract(args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let output = Command::new("python3")
        .arg("-c")
        .arg(include_str!("materialx.py"))
        .args(args)
        .output()
        .map_err(|e| format!("`MaterialX` generation needs python3: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`MaterialX`: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

pub(crate) fn read(path: &Path, definitions: &[&str]) -> Result<Vec<Node>, String> {
    let mut args = vec![path.as_os_str()];
    args.extend(definitions.iter().map(std::ffi::OsStr::new));
    let xml: Vec<XmlNode> = serde_json::from_slice(&extract(&args)?)
        .map_err(|error| format!("invalid extracted MaterialX interface: {error}"))?;
    let mut nodes = xml
        .into_iter()
        .map(|(id, ports)| node(id, &ports))
        .collect::<Result<Vec<_>, _>>()?;
    nodes.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(nodes)
}

fn node(id: String, ports: &[XmlPort]) -> Result<Node, String> {
    let single_output = ports.iter().filter(|(tag, _, _)| tag == "output").count() == 1;
    let ports = ports
        .iter()
        .map(|port| {
            port_definition(port, ports, single_output)
                .map_err(|error| format!("{id}.{}: {error}", port.1))
        })
        .collect::<Result<_, _>>()?;
    Ok(Node { id, ports })
}

fn port_definition(
    (tag, name, attrs): &XmlPort,
    ports: &[XmlPort],
    single_output: bool,
) -> Result<NodePort, String> {
    let direction = match tag.as_str() {
        "input" => Direction::Input,
        "output" => Direction::Output,
        _ => return Err(format!("unknown port direction {tag:?}")),
    };
    // AOUSD Core §7.3.3 (property names) and §8.5 (path grammar).
    if !name.split(':').all(layerstack::ident::is_identifier) {
        return Err("invalid port name".into());
    }
    let attr = |key: &str| attrs.get(key).map(String::as_str);
    let type_name = attr("type")
        .filter(|name| !name.is_empty())
        .ok_or("missing port type")?;
    let ty = usd_type(type_name)?;
    let default = definition_default(direction, type_name, attr, ports)?;
    let literal = match &default {
        Some(Default::Literal(value)) => Some(value),
        Some(Default::Input { fallback, .. }) => fallback.as_ref(),
        _ => None,
    };
    let value = literal
        .map(|value| literal_value(&ty, value).map_err(|error| format!("{error}: {value:?}")))
        .transpose()?;
    // usdMtlx reader.cpp's _Context::_AddShaderOutput uses outputs:surface
    // for the material terminal. _NodeGraphBuilder::_AddOutput keeps port
    // names, so apply the terminal spelling only to the conventional sole
    // surface output. The descriptor keeps the original name in both cases.
    let usd_name = match (direction, single_output, type_name, name.as_str()) {
        (Direction::Input, _, _, _) => format!("inputs:{name}"),
        (Direction::Output, true, "surfaceshader", "out") => "outputs:surface".into(),
        (Direction::Output, _, _, _) => format!("outputs:{name}"),
    };
    Ok(NodePort {
        name: usd_name,
        ty,
        variability: Variability::Varying,
        default: value,
        doc: attr("doc").unwrap_or_default().into(),
        materialx: Some(PortDefinition {
            name: name.clone(),
            direction,
            type_name: type_name.into(),
            default,
        }),
    })
}

fn definition_default<'a>(
    direction: Direction,
    type_name: &str,
    attr: impl Fn(&str) -> Option<&'a str>,
    ports: &[XmlPort],
) -> Result<Option<Default>, String> {
    // MaterialX 1.39, NodeDef Input Elements and NodeDef Output Elements.
    let value = attr("value");
    let fallback = attr("default");
    let geomprop = attr("defaultgeomprop");
    let input = attr("defaultinput");
    match direction {
        Direction::Input => {
            if fallback.is_some() || input.is_some() {
                return Err("default and defaultinput are output attributes".into());
            }
            match (value, geomprop) {
                (Some(_), Some(_)) => {
                    Err("value and defaultgeomprop are mutually exclusive".into())
                }
                (Some(text), None) => Ok(Some(Default::Literal(text.into()))),
                (None, Some(name)) => {
                    if name.trim().is_empty() || !matches!(type_name, "vector2" | "vector3") {
                        return Err("defaultgeomprop requires a named property on a vector2 or vector3 input".into());
                    }
                    Ok(Some(Default::GeomProp(name.into())))
                }
                (None, None) => Ok(None),
            }
        }
        Direction::Output => {
            if geomprop.is_some() {
                return Err("defaultgeomprop is an input attribute".into());
            }
            if value.is_some() && fallback.is_some() {
                return Err("value and default specify the same output literal".into());
            }
            let fallback = fallback.or(value).map(String::from);
            if let Some(name) = input {
                let typed_input = ports.iter().any(|(tag, port_name, attrs)| {
                    tag == "input"
                        && port_name == name
                        && attrs.get("type").is_some_and(|ty| ty == type_name)
                });
                if !typed_input {
                    return Err(format!(
                        "defaultinput {name:?} must name an input of type {type_name}"
                    ));
                }
                Ok(Some(Default::Input {
                    name: name.into(),
                    fallback,
                }))
            } else {
                Ok(fallback.map(Default::Literal))
            }
        }
    }
}

fn usd_type(type_name: &str) -> Result<PropertyType, String> {
    // usdMtlx utils.cpp's UsdMtlxGetUsdType defines these shared spellings.
    let usd = match type_name {
        "boolean" => "bool",
        "integer" => "int",
        "float" => "float",
        "color3" => "color3f",
        "color4" => "color4f",
        "vector2" => "float2",
        "vector3" => "float3",
        "vector4" => "float4",
        "matrix33" => "matrix3d",
        "matrix44" => "matrix4d",
        "string" => "string",
        "filename" => "asset",
        "surfaceshader" => "token",
        other => return Err(format!("unsupported MaterialX type {other:?}")),
    };
    PropertyType::parse(usd).map_err(|error| error.to_string())
}

fn literal_value(ty: &PropertyType, literal: &str) -> Result<Value, &'static str> {
    let value = match ty.default_scalar() {
        Value::Bool(_) => Value::Bool(parse(literal)?),
        Value::Int(_) => Value::Int(parse(literal)?),
        Value::Float(_) => Value::Float(parse(literal)?),
        Value::Vec2f(_) => Value::Vec2f(components(literal)?),
        Value::Vec3f(_) => Value::Vec3f(components(literal)?),
        Value::Vec4f(_) => Value::Vec4f(components(literal)?),
        Value::Matrix3d(_) => Value::Matrix3d(Box::new(components(literal)?)),
        Value::Matrix4d(_) => Value::Matrix4d(Box::new(components(literal)?)),
        Value::String(_) => Value::string(literal),
        Value::Asset(_) => Value::Asset(Arc::from(literal)),
        _ => return Err("MaterialX shader ports cannot have a literal default"),
    };
    if !finite_default(&value) {
        return Err("literal defaults must contain finite numbers");
    }
    Ok(value)
}

fn parse<T: FromStr>(text: &str) -> Result<T, &'static str> {
    text.trim().parse().map_err(|_| "invalid literal default")
}

fn components<T: FromStr, const N: usize>(text: &str) -> Result<[T; N], &'static str> {
    text.split(',')
        .map(parse)
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| "incorrect number of components in literal default")
}

pub(crate) fn render_definition(out: &mut String, node: &Node, schema_crate: &str) {
    let default_ty = format!("{schema_crate}::materialx::MaterialXDefault");
    let _ = writeln!(
        out,
        "    /// The MaterialX NodeDef interface, independent of authored scene state.\n    pub const DEFINITION: MaterialXNode = MaterialXNode {{ id: Self::ID, ports: &["
    );
    for port in &node.ports {
        let metadata = port.materialx.as_ref().expect("MaterialX port definition");
        let default = match &metadata.default {
            Some(Default::Literal(value)) => format!("Some({default_ty}::Literal({value:?}))"),
            Some(Default::GeomProp(name)) => format!("Some({default_ty}::GeomProp({name:?}))"),
            Some(Default::Input { name, fallback }) => {
                format!("Some({default_ty}::Input {{ name: {name:?}, fallback: {fallback:?} }})")
            }
            None => "None".into(),
        };
        let _ = writeln!(
            out,
            "        MaterialXPort {{ name: {:?}, direction: PortKind::{:?}, type_name: {:?}, usd_name: {:?}, usd_type_name: {:?}, default: {default} }},",
            metadata.name,
            metadata.direction,
            metadata.type_name,
            port.name,
            port.ty.type_name()
        );
    }
    out.push_str("    ] };\n");
}

/// Renders the signature of every `NodeDef` in `path`, packed into the
/// `STANDARD_LIBRARY` text `layerstack_schemas`' `materialx` module reads
/// (its `Packed` documents the form), with the `PORT_TYPES` its type
/// letters index. Definitions are ordered by
/// node and, within a node, as the documents declare them: the order
/// `MaterialX`'s `Document::getMatchingNodeDefs` returns, which OpenUSD's
/// `_FindMatchingNodeDef` (`pxr/usd/usdMtlx/reader.cpp`) depends on.
///
/// The text is packed because it ships in every build that reads `.mtlx`,
/// the WebAssembly module included. The attributes OpenUSD's `usdMtlx`
/// parser reads go to a separate table (`MaterialXAttributes`
/// documents its form), which only a shader node description reads: the
/// WebAssembly package ships it beside its module rather than in it. The
/// table names a hash of both, so a table pairs only with the signatures
/// it was made with. With `graphs`, a file of the library's node graphs,
/// each definition one implements also records the graph's nodes the
/// parser reads for its primvars (`#graph`).
pub(crate) fn render_signatures(
    path: &Path,
    graphs: Option<&Path>,
) -> Result<MaterialXLibrary, String> {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut args = vec![std::ffi::OsStr::new("--signatures"), path.as_os_str()];
    args.extend(graphs.map(Path::as_os_str));
    let json = extract(&args)?;
    let mut signatures: Vec<XmlSignature> = serde_json::from_slice(&json)
        .map_err(|error| format!("invalid extracted MaterialX signatures: {error}"))?;
    // A stable sort keeps each node's declaration order.
    signatures.sort_by(|left, right| left.1.cmp(&right.1));

    // Every word must survive the packing: no separators, nothing a Rust
    // raw string or the markers could mistake.
    let plain = |word: &str| {
        !word.is_empty()
            && word.is_ascii()
            && !word.contains([
                ' ', '|', '@', '=', '~', '^', '*', '"', '#', '\t', '\n', '\r',
            ])
    };
    let mut types: Vec<&str> = Vec::new();
    for (name, node, version, _, inputs, outputs, _, _) in &signatures {
        if !plain(name) || !plain(node) || !(version.is_empty() || plain(version)) {
            return Err(format!("{name}: unsupported name, node or version"));
        }
        for (port, ty) in inputs.iter().chain(outputs) {
            if !plain(port) || !plain(ty) {
                return Err(format!(
                    "{name}.{port}: unsupported port name or type {ty:?}"
                ));
            }
            types.push(ty);
        }
    }
    types.sort_unstable();
    types.dedup();
    if types.len() > LETTERS.len() {
        return Err(format!(
            "{} port types; the packing spells {}",
            types.len(),
            LETTERS.len()
        ));
    }
    let letter = |ty: &str| {
        let index = types.binary_search(&ty).unwrap_or_default();
        char::from(LETTERS[index])
    };

    // Attribute names are spelled by a letter, values by two index digits
    // into one table of distinct values.
    let mut attribute_names: Vec<&str> = Vec::new();
    let mut values: Vec<&str> = Vec::new();
    for (.., attributes, ports) in &signatures {
        let pairs = attributes
            .iter()
            .chain(ports.iter().flat_map(|(_, pairs)| pairs));
        for (key, value) in pairs {
            attribute_names.push(key);
            values.push(value);
        }
    }
    attribute_names.sort_unstable();
    attribute_names.dedup();
    values.sort_unstable();
    values.dedup();
    if attribute_names.len() > 26 || values.len() > INDEX_DIGITS.len().pow(2) {
        return Err("too many MaterialX attribute names or values to pack".into());
    }
    let spell = |pairs: &[(String, String)]| -> String {
        let mut text = String::new();
        for (key, value) in pairs {
            let key = attribute_names
                .binary_search(&key.as_str())
                .unwrap_or_default();
            let index = values.binary_search(&value.as_str()).unwrap_or_default();
            text.push(char::from(b'a' + u8::try_from(key).unwrap_or_default()));
            text.push(char::from(INDEX_DIGITS[index / INDEX_DIGITS.len()]));
            text.push(char::from(INDEX_DIGITS[index % INDEX_DIGITS.len()]));
        }
        text
    };

    let mut text = String::new();
    let mut groups = String::new();
    let mut group_ends = Vec::new();
    let mut lists: Vec<String> = Vec::new();
    let mut current: Option<&str> = None;
    for (name, node, version, default_version, inputs, outputs, attributes, ports) in &signatures {
        if current != Some(node.as_str()) {
            current = Some(node);
            lists.clear();
            let _ = write!(text, "\n@{node}");
        }
        let names = |ports: &[(String, String)]| {
            ports
                .iter()
                .map(|(port, _)| port.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let list = format!("{}|{}", names(inputs), names(outputs));
        let number = match lists.iter().position(|known| *known == list) {
            Some(number) => number,
            None => {
                let _ = write!(text, "\n={list}");
                lists.push(list);
                lists.len() - 1
            }
        };
        if number > 9 {
            return Err(format!("{node}: more than ten port lists"));
        }
        let prefix = format!("ND_{node}");
        let packed_name = match name.strip_prefix(&prefix) {
            Some("") => String::from("~"),
            Some(rest) if rest.len() > 1 && rest.starts_with('_') => {
                let suffix = &rest[1..];
                // Most overloads are named for a port type: `^` and the
                // type's letter spell it.
                let ty = types
                    .iter()
                    .filter(|ty| suffix.starts_with(**ty))
                    .max_by_key(|ty| ty.len());
                match ty {
                    Some(ty) => format!("^{}{}", letter(ty), &suffix[ty.len()..]),
                    None => format!("~{suffix}"),
                }
            }
            _ => name.clone(),
        };
        let _ = write!(text, "\n{packed_name} {number}");
        for (_, ty) in inputs.iter().chain(outputs) {
            text.push(letter(ty));
        }
        if !version.is_empty() {
            let _ = write!(text, " {version}");
        }
        if *default_version {
            text.push('*');
        }
        let mut group = spell(attributes);
        let last = ports
            .iter()
            .rposition(|(inherited, pairs)| *inherited || !pairs.is_empty());
        for (inherited, pairs) in ports.iter().take(last.map_or(0, |last| last + 1)) {
            group.push(',');
            if *inherited {
                group.push('+');
            }
            group.push_str(&spell(pairs));
        }
        groups.push_str(&group);
        group_ends.push(groups.len());
    }
    let signatures = format!("{}\n", text.trim_start_matches('\n'));

    // The attribute table: the attribute names, where each definition's
    // group and each value ends, the groups and the values, a line each.
    let mut joined = String::new();
    let mut value_ends = Vec::new();
    for value in &values {
        if value.contains(['\n', '\r']) {
            return Err(format!("MaterialX attribute value {value:?} spans lines"));
        }
        joined.push_str(value);
        value_ends.push(joined.len());
    }
    let offsets = |ends: &[usize]| -> Result<String, String> {
        let base = INDEX_DIGITS.len();
        let mut text = String::new();
        for &end in ends {
            if end >= base.pow(4) {
                return Err("MaterialX attribute table exceeds its offsets".into());
            }
            for place in [3, 2, 1, 0] {
                text.push(char::from(INDEX_DIGITS[end / base.pow(place) % base]));
            }
        }
        Ok(text)
    };
    let body = format!(
        "{}\n{}\n{}\n{groups}\n{joined}\n",
        attribute_names.join(" "),
        offsets(&group_ends)?,
        offsets(&value_ends)?,
    );
    let hash = fnv1a(fnv1a(FNV_OFFSET, signatures.as_bytes()), body.as_bytes());

    let mut rust = String::from(
        "//! Every `MaterialX` `<nodedef>` signature of the bundled libraries,\n\
         //! generated from `materialx/standard.mtlx` with `attributes.txt`.\n\n\
         /// The port types `STANDARD_LIBRARY`'s type letters index, `a` first.\n\
         pub(super) static PORT_TYPES: &[&str] = &[\n",
    );
    for ty in &types {
        let _ = writeln!(rust, "    {ty:?},");
    }
    let hex = format!("{hash:016x}");
    let _ = write!(
        rust,
        "];\n\n\
         /// The hash an attribute table made with this library names in its\n\
         /// header: FNV-1a (64-bit) of `STANDARD_LIBRARY`, then of the table\n\
         /// past its header line.\n\
         pub(super) const LIBRARY_HASH: u64 = 0x{}_{}_{}_{};\n\n",
        &hex[..4],
        &hex[4..8],
        &hex[8..12],
        &hex[12..],
    );
    rust.push_str(
        "/// Every `<nodedef>` of the bundled `MaterialX` libraries, by node,\n\
         /// in the packed form `super::standard_library` reads.\n\
         pub(super) static STANDARD_LIBRARY: &str = r\"",
    );
    rust.push_str(&signatures);
    rust.push_str("\";\n");
    Ok(MaterialXLibrary {
        signatures: rust,
        attributes: format!("{ATTRIBUTES_HEADER} {hex}\n{body}"),
    })
}

/// The first line of an attribute table, before its library hash: the
/// format and its version, as `layerstack_schemas`' `MaterialXAttributes`
/// reads them.
const ATTRIBUTES_HEADER: &str = "layerstack-materialx-attributes 1";

/// FNV-1a's 64-bit offset basis.
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a (64-bit) of `bytes`, continuing from `hash`.
fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The two files `--materialx-library` writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialXLibrary {
    /// The Rust module of the packed signatures (`materialx/library.rs`),
    /// unformatted.
    pub signatures: String,
    /// The attribute table (`materialx/attributes.txt`), which
    /// `layerstack_schemas` embeds with its `materialx-attributes` feature
    /// and the WebAssembly package ships beside its module.
    pub attributes: String,
}

#[cfg(test)]
mod tests {
    use crate::{generate_materialx_library, generate_materialx_signatures};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Source(PathBuf);

    impl Source {
        fn new(xml: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "layerstack-materialx-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("nodes.mtlx"), xml).unwrap();
            Self(dir)
        }

        fn generate(&self, definitions: &[&str]) -> Result<String, String> {
            generate_materialx_library(self.0.join("nodes.mtlx"), definitions)
        }
    }

    impl Drop for Source {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn defaults_are_preserved_across_inheritance() {
        let source = Source::new(
            r#"<materialx xmlns:xi="http://www.w3.org/2001/XInclude">
                <xi:include href="base.mtlx"/>
                <nodedef name="ND_child" inherit="ND_base">
                    <input name="uv" value="0.25, 0.75"/>
                    <input name="normal" defaultgeomprop="Nworld"/>
                    <output name="out" value="0, 1"/>
                </nodedef>
            </materialx>"#,
        );
        fs::write(
            source.0.join("base.mtlx"),
            r#"<materialx>
                <nodedef name="ND_base">
                    <input name="uv" type="vector2" defaultgeomprop="UV0"/>
                    <input name="normal" type="vector3" value="0, 0, 1"/>
                    <output name="out" type="vector2" defaultinput="uv" default="1, 0"/>
                </nodedef>
            </materialx>"#,
        )
        .unwrap();
        let child = source.generate(&["ND_child"]).unwrap();
        assert!(child.contains("pub const DEFINITION: MaterialXNode"));
        assert!(child.contains(r#"MaterialXDefault::Literal("0.25, 0.75")"#));
        assert!(child.contains(r#"MaterialXDefault::GeomProp("Nworld")"#));
        assert!(
            child.contains(r#"MaterialXDefault::Input { name: "uv", fallback: Some("0, 1") }"#)
        );
        assert!(child.contains("pub fn uv_default() -> [f32; 2] { [0.25, 0.75] }"));
        assert!(!child.contains("pub fn normal_default("));
        let base = source.generate(&["ND_base"]).unwrap();
        assert!(base.contains(r#"MaterialXDefault::GeomProp("UV0")"#));
        assert!(base.contains(r#"MaterialXDefault::Input { name: "uv", fallback: Some("1, 0") }"#));
    }

    #[test]
    fn surface_terminal_names_are_normalized_only_for_a_conventional_single_output() {
        let source = Source::new(
            r#"<materialx>
                <nodedef name="ND_explicit">
                    <output name="out" type="surfaceshader"/>
                </nodedef>
                <nodedef name="ND_legacy" type="surfaceshader"/>
                <nodedef name="ND_named">
                    <output name="beauty" type="surfaceshader"/>
                </nodedef>
                <nodedef name="ND_pair">
                    <output name="out" type="surfaceshader"/>
                    <output name="surface" type="float"/>
                </nodedef>
            </materialx>"#,
        );
        let conventional = source.generate(&["ND_legacy", "ND_explicit"]).unwrap();
        assert!(conventional.ends_with(
            "pub const NODE_DEFINITIONS: &[MaterialXNode] = &[\n    NdExplicit::DEFINITION,\n    NdLegacy::DEFINITION,\n];\n"
        ));
        let descriptor = r#"name: "out", direction: PortKind::Output, type_name: "surfaceshader", usd_name: "outputs:surface", usd_type_name: "token", default: None"#;
        assert_eq!(conventional.matches(descriptor).count(), 2);
        assert_eq!(
            conventional
                .matches("pub fn create_surface_output(")
                .count(),
            2
        );
        let other = source.generate(&["ND_named", "ND_pair"]).unwrap();
        assert!(other.contains(r#"name: "beauty", direction: PortKind::Output, type_name: "surfaceshader", usd_name: "outputs:beauty", usd_type_name: "token""#));
        assert!(other.contains(r#"name: "out", direction: PortKind::Output, type_name: "surfaceshader", usd_name: "outputs:out", usd_type_name: "token""#));
        assert!(other.contains(r#"name: "surface", direction: PortKind::Output, type_name: "float", usd_name: "outputs:surface", usd_type_name: "float""#));
    }

    #[test]
    fn signatures_cover_every_definition_by_node_in_declaration_order() {
        let source = Source::new(
            r#"<materialx>
                <nodedef name="ND_b_float" node="b"><input name="in" type="float"/><output name="out" type="float"/></nodedef>
                <nodedef name="ND_a_new" node="a" version="2" isdefaultversion="true" doc="A">
                    <input name="x" type="color3" uiname="X"/>
                    <output name="out" type="color3"/>
                    <output name="alpha" type="float"/>
                </nodedef>
                <nodedef name="ND_a_old" node="a" version="1" inherit="ND_a_new"><input name="y" type="BSDF"/></nodedef>
                <nodedef name="ND_legacy" node="a" type="vector2"/>
            </materialx>"#,
        );
        let library = generate_materialx_signatures(source.0.join("nodes.mtlx"), None).unwrap();
        let text = &library.signatures;
        assert!(text.contains(
            "pub(super) static PORT_TYPES: &[&str] = &[\n    \"BSDF\",\n    \"color3\",\n    \"float\",\n    \"vector2\",\n];"
        ));
        assert!(text.ends_with(concat!(
            "pub(super) static STANDARD_LIBRARY: &str = r\"@a\n",
            "=x|out alpha\n",
            "~new 0bbc 2*\n",
            // Inherited ports, the definition's own version attributes.
            "=x y|out alpha\n",
            "~old 1babc 1\n",
            "=|out\n",
            "ND_legacy 2d\n",
            "@b\n",
            "=in|out\n",
            "^c 0cc\n",
            "\";\n",
        )));
        let (header, body) = library.attributes.split_once('\n').unwrap();
        let hash = header
            .strip_prefix("layerstack-materialx-attributes 1 ")
            .unwrap();
        assert_eq!(hash.len(), 16);
        let grouped = format!(
            "{}_{}_{}_{}",
            &hash[..4],
            &hash[4..8],
            &hash[8..12],
            &hash[12..]
        );
        assert!(text.contains(&format!("LIBRARY_HASH: u64 = 0x{grouped};")));
        assert_eq!(
            body,
            concat!(
                "doc inherit uiname\n",
                // Where each definition's group ends, in library order.
                "0007000K000K000K\n",
                // Where each value ends.
                "00010009000A\n",
                // `doc` (`a`) and `uiname` (`c`) by value index; `+` marks a
                // port an ancestor declares.
                "a00,c02b01,+c02,,+,+\n",
                "AND_a_newX\n",
            )
        );
        let unnamed = Source::new(r#"<materialx><nodedef name="ND_x"/></materialx>"#);
        assert!(generate_materialx_signatures(unnamed.0.join("nodes.mtlx"), None).is_err());
    }

    #[test]
    fn signatures_keep_the_nodes_of_each_definitions_graph() {
        let source = Source::new(
            r#"<materialx>
                <nodedef name="ND_a" node="a"><output name="out" type="color3"/></nodedef>
                <nodedef name="ND_b" node="b"><output name="out" type="float"/></nodedef>
            </materialx>"#,
        );
        let graphs = source.0.join("graphs.mtlx");
        fs::write(
            &graphs,
            r#"<materialx>
                <nodegraph name="NG_a" nodedef="ND_a">
                    <geompropvalue name="g" type="vector2"><input name="geomprop" type="string" interfacename="name"/></geompropvalue>
                    <geompropvalue name="skipped" type="float"/>
                    <constant name="c" type="float"/>
                    <image name="i" type="color3"/>
                </nodegraph>
            </materialx>"#,
        )
        .unwrap();
        let library =
            generate_materialx_signatures(source.0.join("nodes.mtlx"), Some(&graphs)).unwrap();
        let (_, body) = library.attributes.split_once('\n').unwrap();
        let mut lines = body.lines();
        assert_eq!(lines.next(), Some("#graph"));
        // `ND_a`'s group names its graph's nodes; `ND_b` has none.
        assert_eq!(lines.nth(2), Some("a00"));
        assert_eq!(lines.next(), Some("geompropvalue vector2 |image color3"));

        fs::write(
            &graphs,
            r#"<materialx><nodegraph name="NG" nodedef="ND_missing"><image name="i" type="float"/></nodegraph></materialx>"#,
        )
        .unwrap();
        let error =
            generate_materialx_signatures(source.0.join("nodes.mtlx"), Some(&graphs)).unwrap_err();
        assert!(error.contains("implements no known NodeDef"), "{error}");
    }

    #[test]
    fn rejects_malformed_or_colliding_interfaces() {
        for (xml, message) in [
            (
                r#"<nodedef name="ND_test" type="float"><input name="uv" type="vector2" value="0,0" defaultgeomprop="UV0"/></nodedef>"#,
                "value and defaultgeomprop are mutually exclusive",
            ),
            (
                r#"<nodedef name="ND_test" type="float"><input name="uv" type="float" defaultgeomprop="UV0"/></nodedef>"#,
                "defaultgeomprop requires",
            ),
            (
                r#"<nodedef name="ND_test"><input name="uv" type="color3"/><output name="out" type="vector3" defaultinput="uv"/></nodedef>"#,
                "defaultinput \"uv\" must name an input of type vector3",
            ),
            (
                r#"<nodedef name="ND_test"><output name="out" type="float" default="1e40"/></nodedef>"#,
                "literal defaults must contain finite numbers",
            ),
            (
                r#"<nodedef name="ND_test" type="float"><input name="uv" type="vector2" value="1,2,3"/></nodedef>"#,
                "incorrect number of components",
            ),
            (
                r#"<nodedef name="ND_test" type="float"><input name="bad:9name" type="float"/></nodedef>"#,
                "invalid port name",
            ),
            (
                r#"<nodedef name="ND_test" type="float"><input name="x" type="float"/><input name="x" type="float"/></nodedef>"#,
                "duplicate or unnamed port",
            ),
            (
                r#"<nodedef name="ND_test" type="multioutput"/>"#,
                "multioutput NodeDef has no outputs",
            ),
            (
                r#"<nodedef name="ND_test" inherit="ND_base"/><nodedef name="ND_base" inherit="ND_test"/>"#,
                "cyclic NodeDef inheritance",
            ),
            (
                r#"<nodedef name="ND_base" type="float"><input name="x" type="float"/></nodedef><nodedef name="ND_test" inherit="ND_base"><input name="x" type="integer"/></nodedef>"#,
                "incompatible inherited port",
            ),
            (
                r#"<nodedef name="ND_test" type="surfaceshader"><input name="surfaceOutput" type="float"/></nodedef>"#,
                "generated method collision `surface_output`",
            ),
        ] {
            let source = Source::new(&format!("<materialx>{xml}</materialx>"));
            let error = source.generate(&["ND_test"]).unwrap_err();
            assert!(error.contains(message), "{xml}: {error}");
        }
        let source = Source::new(
            r#"<materialx>
                <nodedef name="ND_example" type="float"/>
                <nodedef name="NDExample" type="float"/>
            </materialx>"#,
        );
        let error = source.generate(&["ND_example", "NDExample"]).unwrap_err();
        assert!(
            error.contains("generated shader node type collision"),
            "{error}"
        );
    }
}

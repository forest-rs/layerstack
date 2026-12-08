// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `MaterialX` node interfaces for USD shading.
//!
//! Generated bindings expose a node's interface through its `DEFINITION`
//! constant. A port retains its `MaterialX` type even when several types share a
//! USD representation. Defaults describe what the node implementation supplies
//! when an input is left unauthored.
//!
//! With `usd-mtlx`, [`standard_library`] lists the signature of every
//! `<nodedef>` of the `MaterialX` 1.39.5 libraries ([`MaterialXNodeDef`]),
//! and this module ships selected bindings for
//! image and tiled-image sampling, texture coordinates and placement, normal
//! and bump mapping, channel operations, math and color adjustment, and
//! `OpenPBR` Surface, Standard Surface and `glTF` PBR. Their descriptors are
//! available in `STANDARD_NODES`. With `usd-shade`, custom libraries can use
//! `layerstack_schemagen --materialx` to generate their own bindings.
//!
//! Pass the selected definitions to
//! [`PortEdit::connect_to_materialx_source`](crate::shading::PortEdit::connect_to_materialx_source)
//! to check a wire between two shader nodes before authoring it.
//! Material terminals use the ordinary USD connection API.
//!
//! ```
//! # #[cfg(feature = "usd-mtlx")]
//! # fn paint(edit: &mut layerstack_schemas::SchemaEdit<'_>, material: layerstack::PathId,
//! #          albedo: layerstack::PathId, surface: layerstack::PathId) -> Result<(), Box<dyn std::error::Error>> {
//! use layerstack_schemas::materialx::{ImageColor3, OpenPbrSurface, STANDARD_NODES};
//! use layerstack_schemas::shading::ConnectionModification::Replace;
//! use layerstack_schemas::usd_shade::Material;
//!
//! let paint = Material::define(edit, material)?;
//! let image = ImageColor3::define(edit, albedo)?;
//! image.set_file(edit, "albedo.exr")?;
//! let surface = OpenPbrSurface::define(edit, surface)?;
//!
//! let rgb = image.create_out_output(edit)?;
//! surface.create_base_color_input(edit)?.connect_to_materialx_source(edit, rgb, STANDARD_NODES, Replace)?;
//! let shader = surface.create_surface_output(edit)?;
//! paint.create_surface_output(edit, "mtlx")?.connect_to_source(edit, shader, Replace)?;
//! # Ok(()) }
//! ```

use crate::shading::PortKind;
use alloc::{borrow::Cow, format};

#[cfg(feature = "usd-mtlx")]
mod attributes;
mod connections;
#[cfg(feature = "usd-mtlx")]
pub use attributes::{
    MaterialXAttributes, MaterialXAttributesError, MaterialXGraphNode, MaterialXNodeDefAttributes,
    MaterialXPortAttributes,
};
pub use connections::MaterialXConnectionError;

/// A `MaterialX` `<nodedef>` selected when generating bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXNode {
    /// Node definition name authored on the USD Shader's `info:id`.
    pub id: &'static str,
    /// The node's inputs and outputs, including inherited ports.
    pub ports: &'static [MaterialXPort],
}

/// A `MaterialX` port and the USD shading attribute used to author it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXPort {
    /// Local port name in the `MaterialX` interface.
    pub name: &'static str,
    /// Whether the port supplies or consumes a value.
    pub direction: PortKind,
    /// `MaterialX` type name, such as `color3` or `surfaceshader`.
    pub type_name: &'static str,
    /// Full USD attribute name, including `inputs:` or `outputs:`.
    pub usd_name: &'static str,
    /// USD value type name, such as `color3f` or `token`.
    pub usd_type_name: &'static str,
    /// Default declared by the node definition, if any.
    pub default: Option<MaterialXDefault>,
}

/// How a `MaterialX` definition describes a port's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialXDefault {
    /// A constant in the `MaterialX` type's lexical representation.
    Literal(&'static str),
    /// An input obtains its value from a named geometry property.
    GeomProp(&'static str),
    /// An output takes its default from a named input.
    Input {
        /// The input named by the output's `defaultinput`.
        name: &'static str,
        /// The output's optional literal `default`, in `MaterialX` syntax.
        fallback: Option<&'static str>,
    },
}

/// A `MaterialX` `<nodedef>`'s signature: its name, the node it defines, its
/// version, and the names and types of its ports, inherited ones included.
///
/// This is what OpenUSD's `usdMtlx` matches a node against to choose the
/// node's definition, and so its `info:id` (`_FindMatchingNodeDef` in
/// `pxr/usd/usdMtlx/reader.cpp`): the node's category, its type against
/// [`Self::type_name`], and each of its inputs against an input of the same
/// name and type. With `usd-mtlx`, [`standard_library`] lists the signature
/// of every definition of the bundled `MaterialX` libraries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXNodeDef {
    /// Its position in the library, which indexes its attributes
    /// ([`MaterialXAttributes`]).
    index: u16,
    node: &'static str,
    /// The name as packed: `~` for `ND_<node>`, `~x` for `ND_<node>_x`,
    /// `^tx` for `ND_<node>_<type t>x`.
    name: &'static str,
    version: &'static str,
    default_version: bool,
    /// Input names, separated by spaces.
    input_names: &'static str,
    /// Output names, separated by spaces.
    output_names: &'static str,
    /// One letter per port, inputs then outputs, indexing `types`.
    port_types: &'static str,
    types: &'static [&'static str],
}

/// A port of a [`MaterialXNodeDef`]: its name and `MaterialX` type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXPortSignature {
    /// Local port name in the `MaterialX` interface.
    pub name: &'static str,
    /// `MaterialX` type name, such as `color3` or `surfaceshader`.
    pub type_name: &'static str,
    /// Its definition's [`MaterialXNodeDef::index`].
    definition: u16,
    /// Its position among the definition's ports, inputs then outputs.
    position: u16,
}

#[cfg(feature = "materialx-attributes")]
impl MaterialXPortSignature {
    /// The attribute `name` of the `<input>` or `<output>` that declares
    /// the port (its own, or an ancestor's when inherited), among those
    /// [`MaterialXNodeDef::attribute`] lists; `None` when not authored.
    /// Reads the embedded table ([`MaterialXAttributes::port`]).
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&'static str> {
        MaterialXAttributes::standard().port(self).get(name)
    }

    /// Whether an ancestor (`inherit`) declares the port rather than the
    /// definition itself, as `MaterialX`'s `getActiveInputs` tells them
    /// apart. Reads the embedded table
    /// ([`MaterialXPortAttributes::is_inherited`]).
    #[must_use]
    pub fn is_inherited(&self) -> bool {
        MaterialXAttributes::standard().port(self).is_inherited()
    }
}

impl MaterialXNodeDef {
    /// The `<nodedef>` name, which a USD `Shader` authors as its `info:id`.
    #[must_use]
    pub fn name(&self) -> Cow<'static, str> {
        match self.name_suffix() {
            None => Cow::Borrowed(self.name),
            Some(None) => Cow::Owned(format!("ND_{}", self.node)),
            Some(Some((ty, rest))) => Cow::Owned(format!("ND_{}_{ty}{rest}", self.node)),
        }
    }

    /// Whether the definition is named `name`, without spelling its name.
    #[must_use]
    pub fn is_named(&self, name: &str) -> bool {
        let Some(suffix) = self.name_suffix() else {
            return self.name == name;
        };
        let Some(name) = name
            .strip_prefix("ND_")
            .and_then(|name| name.strip_prefix(self.node))
        else {
            return false;
        };
        match (suffix, name.strip_prefix('_')) {
            (None, _) => name.is_empty(),
            (Some((ty, rest)), Some(name)) => name.strip_prefix(ty) == Some(rest),
            (Some(_), None) => false,
        }
    }

    /// The packed name past `ND_<node>`: `None` for a name spelled out,
    /// `Some(None)` for `ND_<node>` itself, else the suffix past its `_`,
    /// split after the port type that starts it (empty when none does).
    fn name_suffix(&self) -> Option<Option<(&'static str, &'static str)>> {
        if let Some(rest) = self.name.strip_prefix('~') {
            return Some((!rest.is_empty()).then_some(("", rest)));
        }
        let rest = self.name.strip_prefix('^')?;
        let letter = rest.bytes().next().unwrap_or_default();
        Some(Some((
            self.type_of(letter),
            rest.get(1..).unwrap_or_default(),
        )))
    }

    /// The type a port type letter indexes.
    fn type_of(&self, letter: u8) -> &'static str {
        let index = match letter {
            b'a'..=b'z' => usize::from(letter - b'a'),
            _ => usize::from(letter.wrapping_sub(b'A')) + 26,
        };
        self.types.get(index).copied().unwrap_or_default()
    }

    /// The node category it defines, such as `mix`.
    #[must_use]
    pub const fn node(&self) -> &'static str {
        self.node
    }

    /// The `version` attribute as authored, if any.
    #[must_use]
    pub fn version(&self) -> Option<&'static str> {
        (!self.version.is_empty()).then_some(self.version)
    }

    /// Whether `isdefaultversion="true"` marks it as its node's default
    /// version. The flag is the definition's own, not inherited.
    #[must_use]
    pub const fn is_default_version(&self) -> bool {
        self.default_version
    }

    /// The attribute `name` of the `<nodedef>` itself, as authored: one of
    /// those OpenUSD's `usdMtlx` parser reads (`doc`, `inherit`,
    /// `internalgeomprops`, `nodegroup`, `target`); `None` when not
    /// authored. Its ports' ([`MaterialXPortSignature::attribute`]):
    /// `colorspace`, `default`, `defaultgeomprop`, `defaultinput`, `doc`,
    /// `enum`, `enumvalues`, `target`, `uifolder`, `uimax`, `uimin`,
    /// `uiname`, `uisoftmax`, `uisoftmin`, `uistep`, `unit`, `unittype` and
    /// `value`. Reads the embedded table ([`MaterialXAttributes::node_def`]).
    #[cfg(feature = "materialx-attributes")]
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&'static str> {
        MaterialXAttributes::standard().node_def(self).get(name)
    }

    /// The library file it comes from, relative to the `MaterialX`
    /// repository (`libraries/stdlib/stdlib_defs.mtlx`). Reads the embedded
    /// table ([`MaterialXNodeDefAttributes::source_file`]).
    #[cfg(feature = "materialx-attributes")]
    #[must_use]
    pub fn source_file(&self) -> Option<&'static str> {
        MaterialXAttributes::standard().node_def(self).source_file()
    }

    /// The inputs, inherited ones included.
    pub fn inputs(&self) -> impl Iterator<Item = MaterialXPortSignature> + use<> {
        self.ports(self.input_names, 0)
    }

    /// The outputs, inherited ones included.
    pub fn outputs(&self) -> impl Iterator<Item = MaterialXPortSignature> + use<> {
        self.ports(self.output_names, self.inputs().count())
    }

    /// The type of the input `name`, if it has one.
    #[must_use]
    pub fn input_type(&self, name: &str) -> Option<&'static str> {
        self.inputs()
            .find(|port| port.name == name)
            .map(|port| port.type_name)
    }

    /// The definition's type, as `MaterialX`'s `NodeDef::getType` gives it:
    /// `multioutput` with several outputs, else its output's type.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        let mut outputs = self.outputs();
        match (outputs.next(), outputs.next()) {
            (Some(_), Some(_)) => "multioutput",
            (Some(output), None) => output.type_name,
            // `DEFAULT_TYPE_STRING`; every generated signature has an output.
            (None, _) => "color3",
        }
    }

    fn ports(
        &self,
        names: &'static str,
        first: usize,
    ) -> impl Iterator<Item = MaterialXPortSignature> + use<> {
        let def = *self;
        let letters = self.port_types.as_bytes().get(first..).unwrap_or_default();
        names
            .split(' ')
            .filter(|name| !name.is_empty())
            .zip(letters)
            .zip(0_u16..)
            .map(move |((name, letter), offset)| MaterialXPortSignature {
                name,
                type_name: def.type_of(*letter),
                definition: def.index,
                // Fewer than `u16::MAX` ports, as the table spells them.
                position: u16::try_from(first)
                    .unwrap_or(u16::MAX)
                    .saturating_add(offset),
            })
    }
}

/// Signatures packed one line per item, as `layerstack_schemagen
/// --materialx-library` writes them, with the type names `types` their
/// letters index:
///
/// - `@node` starts a node's block;
/// - `=in1 in2|out` lists port names, inputs then outputs: the block's port
///   lists, numbered from `0` in order, each before its first use;
/// - `name 0abc[ version][*]` is a definition: its name (`~` for
///   `ND_<node>`, `~x` for `ND_<node>_x`, `^cx` for `ND_<node>_<type c>x`),
///   its port list's number followed by one letter per port type (`a` to
///   `z`, then `A` to `Z`), its `version`, and `*` when
///   `isdefaultversion="true"`.
///
/// The bundled library is packed because every build that reads `.mtlx`
/// ships it, the WebAssembly module included. Its attributes are in a
/// table of their own ([`MaterialXAttributes`]), by definition in this
/// order.
#[cfg_attr(
    not(feature = "usd-mtlx"),
    expect(dead_code, reason = "only the bundled library is packed")
)]
#[derive(Clone, Copy, Debug)]
struct Packed {
    text: &'static str,
    types: &'static [&'static str],
}

#[cfg_attr(
    not(feature = "usd-mtlx"),
    expect(dead_code, reason = "only the bundled library is packed")
)]
impl Packed {
    /// Every node's block: the node, its lines, and the position of its
    /// first definition in the library.
    fn blocks(self) -> impl Iterator<Item = (&'static str, &'static str, u16)> {
        self.text
            .split('@')
            .filter_map(|block| block.split_once('\n'))
            .scan(0_u16, |first, (node, lines)| {
                let block = (node, lines, *first);
                let count = definition_lines(lines).count();
                *first = first.saturating_add(u16::try_from(count).unwrap_or(u16::MAX));
                Some(block)
            })
    }

    /// The definitions of a block, the first at position `first`.
    fn definitions(
        self,
        node: &'static str,
        lines: &'static str,
        first: u16,
    ) -> impl Iterator<Item = MaterialXNodeDef> {
        let lists = || lines.lines().filter(|line| line.starts_with('='));
        definition_lines(lines)
            .zip(first..)
            .map(move |(line, index)| {
                let (line, default_version) = match line.strip_suffix('*') {
                    Some(line) => (line, true),
                    None => (line, false),
                };
                let mut fields = line.split(' ');
                let name = fields.next().unwrap_or_default();
                let ports = fields.next().unwrap_or_default();
                let version = fields.next().unwrap_or_default();
                let number = ports
                    .bytes()
                    .next()
                    .map_or(0, |digit| digit.wrapping_sub(b'0'));
                let list = lists().nth(usize::from(number)).unwrap_or_default();
                let (input_names, output_names) = list
                    .trim_start_matches('=')
                    .split_once('|')
                    .unwrap_or_default();
                MaterialXNodeDef {
                    index,
                    node,
                    name,
                    version,
                    default_version,
                    input_names,
                    output_names,
                    port_types: ports.get(1..).unwrap_or_default(),
                    types: self.types,
                }
            })
    }

    fn all(self) -> impl Iterator<Item = MaterialXNodeDef> {
        self.blocks()
            .flat_map(move |(node, lines, first)| self.definitions(node, lines, first))
    }

    fn node(self, node: &str) -> impl Iterator<Item = MaterialXNodeDef> {
        self.blocks()
            .filter(move |(name, ..)| *name == node)
            .flat_map(move |(node, lines, first)| self.definitions(node, lines, first))
    }
}

/// The definition lines of a block, past its port lists.
#[cfg_attr(
    not(feature = "usd-mtlx"),
    expect(dead_code, reason = "only the bundled library is packed")
)]
fn definition_lines(lines: &'static str) -> impl Iterator<Item = &'static str> {
    lines
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('='))
}

#[cfg(feature = "usd-mtlx")]
mod library;

#[cfg(feature = "usd-mtlx")]
const STANDARD_LIBRARY: Packed = Packed {
    text: library::STANDARD_LIBRARY,
    types: library::PORT_TYPES,
};

/// Every `<nodedef>` of the `MaterialX` 1.39.5 libraries OpenUSD's `usdMtlx`
/// loads as its standard library (`UsdMtlxStandardLibraryPaths`), ordered by
/// [`MaterialXNodeDef::node`] and, within a node, as the libraries declare
/// them. Files are taken in path order, where OpenUSD takes them in
/// directory order; only nodes defined in several files could tell, and
/// those overloads (`add`, `mix` and `multiply` on closures) never share a
/// type.
#[cfg(feature = "usd-mtlx")]
pub fn standard_library() -> impl Iterator<Item = MaterialXNodeDef> {
    STANDARD_LIBRARY.all()
}

/// The bundled definitions of `node`, in the order `MaterialX` declares
/// them (`Document::getMatchingNodeDefs`), which decides among equally
/// good matches.
#[cfg(feature = "usd-mtlx")]
pub fn standard_node_defs(node: &str) -> impl Iterator<Item = MaterialXNodeDef> {
    STANDARD_LIBRARY.node(node)
}

/// The bundled definition named `name`, as `Document::getNodeDef` finds it.
#[cfg(feature = "usd-mtlx")]
#[must_use]
pub fn standard_node_def(name: &str) -> Option<MaterialXNodeDef> {
    standard_library().find(|def| def.is_named(name))
}

#[cfg(feature = "usd-mtlx")]
mod pbr;
#[cfg(feature = "usd-mtlx")]
mod standard;
#[cfg(feature = "usd-mtlx")]
pub use pbr::{PbrMaterialEdit, PbrMaterialError, PbrMaterialInputs, define_pbr_material};

#[cfg(feature = "usd-mtlx")]
pub use standard::{
    NODE_DEFINITIONS as STANDARD_NODES, NdAddColor3 as AddColor3, NdAddColor3Edit as AddColor3Edit,
    NdAddFloat as AddFloat, NdAddFloatEdit as AddFloatEdit, NdBumpVector3 as Bump,
    NdBumpVector3Edit as BumpEdit, NdClampFloat as ClampFloat, NdClampFloatEdit as ClampFloatEdit,
    NdColorcorrectColor3 as ColorCorrectColor3, NdColorcorrectColor3Edit as ColorCorrectColor3Edit,
    NdCombine3Color3 as Combine3Color3, NdCombine3Color3Edit as Combine3Color3Edit,
    NdExtractColor3 as ExtractColor3, NdExtractColor3Edit as ExtractColor3Edit,
    NdExtractColor4 as ExtractColor4, NdExtractColor4Edit as ExtractColor4Edit,
    NdExtractVector3 as ExtractVector3, NdExtractVector3Edit as ExtractVector3Edit,
    NdGltfPbrSurfaceshader as GltfPbr, NdGltfPbrSurfaceshaderEdit as GltfPbrEdit,
    NdImageColor3 as ImageColor3, NdImageColor3Edit as ImageColor3Edit,
    NdImageColor4 as ImageColor4, NdImageColor4Edit as ImageColor4Edit, NdImageFloat as ImageFloat,
    NdImageFloatEdit as ImageFloatEdit, NdImageVector3 as ImageVector3,
    NdImageVector3Edit as ImageVector3Edit, NdInvertFloat as InvertFloat,
    NdInvertFloatEdit as InvertFloatEdit, NdLuminanceColor3 as LuminanceColor3,
    NdLuminanceColor3Edit as LuminanceColor3Edit, NdMixColor3 as MixColor3,
    NdMixColor3Edit as MixColor3Edit, NdMixFloat as MixFloat, NdMixFloatEdit as MixFloatEdit,
    NdMultiplyColor3 as MultiplyColor3, NdMultiplyColor3Edit as MultiplyColor3Edit,
    NdMultiplyColor3Fa as MultiplyColor3ByFloat,
    NdMultiplyColor3FaEdit as MultiplyColor3ByFloatEdit, NdMultiplyFloat as MultiplyFloat,
    NdMultiplyFloatEdit as MultiplyFloatEdit, NdNormalmapFloat as NormalMap,
    NdNormalmapFloatEdit as NormalMapEdit, NdOpenPbrSurfaceSurfaceshader as OpenPbrSurface,
    NdOpenPbrSurfaceSurfaceshaderEdit as OpenPbrSurfaceEdit, NdPlace2dVector2 as Place2dVector2,
    NdPlace2dVector2Edit as Place2dVector2Edit, NdRemapFloat as RemapFloat,
    NdRemapFloatEdit as RemapFloatEdit, NdSeparate3Vector3 as Separate3Vector3,
    NdSeparate3Vector3Edit as Separate3Vector3Edit,
    NdStandardSurfaceSurfaceshader as StandardSurface,
    NdStandardSurfaceSurfaceshaderEdit as StandardSurfaceEdit,
    NdTexcoordVector2 as TexcoordVector2, NdTexcoordVector2Edit as TexcoordVector2Edit,
    NdTiledimageColor3 as TiledImageColor3, NdTiledimageColor3Edit as TiledImageColor3Edit,
    NdTiledimageFloat as TiledImageFloat, NdTiledimageFloatEdit as TiledImageFloatEdit,
    NdTiledimageVector3 as TiledImageVector3, NdTiledimageVector3Edit as TiledImageVector3Edit,
};

#[cfg(all(test, feature = "usd-mtlx"))]
mod tests {
    use super::{standard_library, standard_node_def, standard_node_defs};
    use alloc::vec::Vec;

    #[test]
    fn the_standard_library_lists_every_overload_by_node() {
        let all: Vec<_> = standard_library().collect();
        assert_eq!(all.len(), 807);
        // Commented out upstream (`usd_preview_surface.mtlx`), so no
        // library MaterialX loads declares it.
        assert_eq!(standard_node_def("ND_UsdPrimvarReader_matrix44"), None);
        assert!(all.windows(2).all(|pair| pair[0].node() <= pair[1].node()));
        // Every name, however packed, finds its definition.
        for def in &all {
            assert_eq!(standard_node_def(&def.name()), Some(*def));
        }
        let mixes: Vec<_> = standard_node_defs("mix")
            .map(|def| def.name())
            .filter(|name| name.starts_with("ND_mix_color3"))
            .collect();
        // Declaration order, which decides among equally good matches.
        assert_eq!(mixes, ["ND_mix_color3", "ND_mix_color3_color3"]);
        assert_eq!(standard_node_defs("no_such_node").count(), 0);
        assert_eq!(standard_node_def("ND_mix"), None);
        assert_eq!(standard_node_def("ND_mix_"), None);
        assert_eq!(
            standard_node_def("ND_logical_and").map(|def| def.node()),
            Some("and")
        );
        assert_eq!(
            standard_node_def("ND_blackbody").map(|def| def.node()),
            Some("blackbody")
        );
    }

    #[cfg(feature = "materialx-attributes")]
    #[test]
    fn signatures_carry_the_attributes_usdmtlx_reads() {
        // `libraries/bxdf/disney_principled.mtlx`.
        let disney = standard_node_def("ND_disney_principled").expect("disney_principled");
        assert_eq!(disney.attribute("doc"), Some("The Disney Principled BSDF"));
        assert_eq!(disney.attribute("nodegroup"), Some("pbr"));
        assert_eq!(disney.attribute("uiname"), None);
        assert_eq!(
            disney.source_file(),
            Some("libraries/bxdf/disney_principled.mtlx")
        );
        assert_eq!(
            standard_node_def("ND_image_color3").and_then(|def| def.source_file()),
            Some("libraries/stdlib/stdlib_defs.mtlx")
        );
        // The nodes of a definition's graph usdMtlx reads for primvars.
        let graph_nodes = |name: &str| {
            let def = standard_node_def(name).expect("a standard definition");
            super::MaterialXAttributes::standard()
                .node_def(&def)
                .graph_nodes()
                .map(|node| (node.category, node.type_name, node.geomprop))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            graph_nodes("ND_tiledimage_color3"),
            [("image", "color3", None)]
        );
        assert_eq!(
            graph_nodes("ND_UsdPrimvarReader_vector2"),
            [("geompropvalue", "vector2", Some(""))]
        );
        assert_eq!(graph_nodes("ND_image_color3"), []);
        assert_eq!(disney.attribute("#graph"), None);
        let ior = disney
            .inputs()
            .find(|port| port.name == "ior")
            .expect("ior");
        assert_eq!(ior.attribute("value"), Some("1.5"));
        assert_eq!(ior.attribute("uisoftmin"), Some("1.0"));
        assert_eq!(ior.attribute("uisoftmax"), Some("3.0"));
        assert_eq!(ior.attribute("uiname"), Some("IOR"));
        assert_eq!(ior.attribute("uifolder"), Some("Transmission"));
        assert_eq!(ior.attribute("uimin"), None);
        let out = disney.outputs().next().expect("out");
        assert_eq!(out.attribute("value"), None);

        // `ND_standard_surface_surfaceshader` (1.0.1) redeclares `base` and
        // inherits the rest from `ND_standard_surface_surfaceshader_100`.
        let surface = standard_node_def("ND_standard_surface_surfaceshader").expect("surface");
        assert_eq!(
            surface.attribute("inherit"),
            Some("ND_standard_surface_surfaceshader_100")
        );
        let port = |name: &str| {
            surface
                .inputs()
                .find(|port| port.name == name)
                .expect("port")
        };
        assert!(!port("base").is_inherited());
        assert!(port("diffuse_roughness").is_inherited());
        assert_eq!(
            port("diffuse_roughness").attribute("uiname"),
            Some("Diffuse Roughness")
        );
    }

    #[test]
    fn signatures_carry_port_types_versions_and_inheritance() {
        let clamp = standard_node_def("ND_clamp_color3FA").expect("clamp");
        assert_eq!(clamp.node(), "clamp");
        assert_eq!(clamp.type_name(), "color3");
        assert_eq!(clamp.input_type("in"), Some("color3"));
        assert_eq!(clamp.input_type("low"), Some("float"));
        assert_eq!(clamp.input_type("missing"), None);
        assert_eq!(
            clamp
                .outputs()
                .map(|port| (port.name, port.type_name))
                .collect::<Vec<_>>(),
            [("out", "color3")]
        );
        assert_eq!(clamp.version(), None);
        assert!(!clamp.is_default_version());

        let separate = standard_node_def("ND_separate3_color3").expect("separate3");
        assert_eq!(separate.type_name(), "multioutput");

        // `ND_UsdUVTexture` inherits its ports from the default version but
        // not its `isdefaultversion`.
        let old = standard_node_def("ND_UsdUVTexture").expect("UsdUVTexture 2.2");
        assert_eq!(old.version(), Some("2.2"));
        assert!(!old.is_default_version());
        assert_eq!(old.input_type("file"), Some("filename"));
        let current = standard_node_def("ND_UsdUVTexture_23").expect("UsdUVTexture 2.3");
        assert!(current.is_default_version());
        assert_eq!(current.version(), Some("2.3"));
        assert_eq!(current.inputs().count(), 7);
        assert_eq!(current.outputs().count(), 5);
    }
}

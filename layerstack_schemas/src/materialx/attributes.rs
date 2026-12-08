// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The attribute table of the bundled `MaterialX` library: what OpenUSD's
//! `usdMtlx` parser reads beyond a definition's signature.

use core::{fmt, str};

use super::{MaterialXNodeDef, MaterialXPortSignature, library};

/// The attributes OpenUSD's `usdMtlx` parser reads from the bundled
/// library's `<nodedef>`s ([`standard_library`](super::standard_library))
/// and their ports, as authored: a definition's `doc`, `inherit`,
/// `internalgeomprops`, `nodegroup` and `target`, and a port's
/// `colorspace`, `default`, `defaultgeomprop`, `defaultinput`, `doc`,
/// `enum`, `enumvalues`, `target`, `uifolder`, `uimax`, `uimin`, `uiname`,
/// `uisoftmax`, `uisoftmin`, `uistep`, `unit`, `unittype` and `value`;
/// the library file each definition comes from
/// ([`MaterialXNodeDefAttributes::source_file`]); and the nodes of its
/// node-graph implementation the parser reads for its primvars
/// ([`MaterialXNodeDefAttributes::graph_nodes`]). The interpretation stays
/// with the reader (`layerstack_mtlx`'s shader nodes).
///
/// The table is apart from the signatures because only a node's shader
/// description reads it, while every `.mtlx` translation matches nodes
/// against the signatures: about 59 KB, mostly `doc` strings, that a build
/// shipping to a browser fetches when asked for rather than carrying in
/// its module. It has one form, the text `layerstack_schemagen
/// --materialx-library` writes next to the signatures
/// (`src/materialx/attributes.txt`): the `materialx-attributes` feature
/// embeds it ([`Self::standard`]), and [`Self::parse`] reads a copy
/// supplied at run time, such as the file the WebAssembly package ships
/// beside its module.
///
/// A table pairs with the signatures it was made with, and only those: its
/// header names a hash of both, which [`Self::parse`] checks, so a table
/// from another build is refused rather than misread.
///
/// The text is six lines: the header (`layerstack-materialx-attributes 1`
/// and the hash, 16 hexadecimal digits); the attribute names, separated by
/// spaces; where each definition's group ends, then where each value ends,
/// as offsets of four digits (`0`–`9`, `A`–`Z`, `a`–`z`); the groups, in
/// library order; and the distinct values. A group is the definition's
/// attributes, then `,` before each port's (inputs, then outputs; trailing
/// empty ones left out), `+` starting the port's when an ancestor
/// (`inherit`) declares the port. An attribute is a letter for its name
/// (`a` the first) and two digits for its value's index. A definition's
/// file is its attribute `#source`, and its graph's nodes its attribute
/// `#graph` (`|` between nodes, each `<category> <type>`, a
/// `geompropvalue` followed by a space and its `geomprop` value), names no
/// XML attribute can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXAttributes<'a> {
    names: &'a str,
    group_ends: &'a [u8],
    value_ends: &'a [u8],
    groups: &'a str,
    values: &'a str,
}

/// What a table's first line starts with: the format and its version.
const HEADER: &[u8] = b"layerstack-materialx-attributes 1 ";

/// The table the `materialx-attributes` feature embeds, split when the
/// crate compiles.
#[cfg(feature = "materialx-attributes")]
const STANDARD: MaterialXAttributes<'static> = match split_line(include_str!("attributes.txt")) {
    Some((_, body)) => match MaterialXAttributes::sections(body) {
        Some(table) => table,
        None => panic!("the embedded MaterialX attribute table is malformed"),
    },
    None => panic!("the embedded MaterialX attribute table has no header"),
};

#[cfg(feature = "materialx-attributes")]
impl MaterialXAttributes<'static> {
    /// The table of the bundled library, embedded by the
    /// `materialx-attributes` feature.
    #[must_use]
    pub const fn standard() -> Self {
        STANDARD
    }
}

impl<'a> MaterialXAttributes<'a> {
    /// Reads `bytes`, a table `layerstack_schemagen --materialx-library`
    /// wrote, checking that it was made with this build's library.
    ///
    /// # Errors
    ///
    /// [`MaterialXAttributesError::Unrecognized`] for bytes that are not a
    /// table of this format, [`MaterialXAttributesError::OtherLibrary`] for
    /// a table made with another library, and
    /// [`MaterialXAttributesError::Corrupt`] for one whose contents are
    /// not what its header promises.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, MaterialXAttributesError> {
        let (header, body) = bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|end| (&bytes[..end], &bytes[end + 1..]))
            .ok_or(MaterialXAttributesError::Unrecognized)?;
        let found = header
            .strip_prefix(HEADER)
            .filter(|hash| hash.len() == 16)
            .and_then(|hash| str::from_utf8(hash).ok())
            .and_then(|hash| u64::from_str_radix(hash, 16).ok())
            .ok_or(MaterialXAttributesError::Unrecognized)?;
        if found != library::LIBRARY_HASH {
            return Err(MaterialXAttributesError::OtherLibrary {
                expected: library::LIBRARY_HASH,
                found,
            });
        }
        let hash = fnv1a(
            fnv1a(FNV_OFFSET, library::STANDARD_LIBRARY.as_bytes()),
            body,
        );
        if hash != library::LIBRARY_HASH {
            return Err(MaterialXAttributesError::Corrupt);
        }
        str::from_utf8(body)
            .ok()
            .and_then(Self::sections)
            .ok_or(MaterialXAttributesError::Corrupt)
    }

    /// The table whose text past its header line is `body`, split into its
    /// lines; `None` when it does not have them.
    const fn sections(body: &'a str) -> Option<Self> {
        let Some((names, rest)) = split_line(body) else {
            return None;
        };
        let Some((group_ends, rest)) = split_line(rest) else {
            return None;
        };
        let Some((value_ends, rest)) = split_line(rest) else {
            return None;
        };
        let Some((groups, rest)) = split_line(rest) else {
            return None;
        };
        let Some((values, rest)) = split_line(rest) else {
            return None;
        };
        if !rest.is_empty() || group_ends.len() % 4 != 0 || value_ends.len() % 4 != 0 {
            return None;
        }
        Some(Self {
            names,
            group_ends: group_ends.as_bytes(),
            value_ends: value_ends.as_bytes(),
            groups,
            values,
        })
    }

    /// The attributes of the `<nodedef>` `def`.
    #[must_use]
    pub fn node_def(&self, def: &MaterialXNodeDef) -> MaterialXNodeDefAttributes<'a> {
        let group = self.group(def.index);
        MaterialXNodeDefAttributes {
            table: *self,
            group: group.split(',').next().unwrap_or_default(),
        }
    }

    /// The attributes of the `<input>` or `<output>` that declares `port`:
    /// its definition's own, or an ancestor's when inherited.
    #[must_use]
    pub fn port(&self, port: &MaterialXPortSignature) -> MaterialXPortAttributes<'a> {
        let group = self.group(port.definition);
        MaterialXPortAttributes {
            table: *self,
            group: group
                .split(',')
                .nth(1 + usize::from(port.position))
                .unwrap_or_default(),
        }
    }

    /// The group of the definition at `index` in library order.
    fn group(&self, index: u16) -> &'a str {
        let index = usize::from(index);
        let start = match index {
            0 => Some(0),
            _ => offset(self.group_ends, index - 1),
        };
        start
            .zip(offset(self.group_ends, index))
            .and_then(|(start, end)| self.groups.get(start..end))
            .unwrap_or_default()
    }

    /// The value of the attribute `name` in the packed attributes `group`.
    fn lookup(&self, group: &'a str, name: &str) -> Option<&'a str> {
        let key = self.names.split(' ').position(|known| known == name)?;
        let key = b'a'.checked_add(u8::try_from(key).ok()?)?;
        let (chunks, _) = group.trim_start_matches('+').as_bytes().as_chunks::<3>();
        let &[_, high, low] = chunks.iter().find(|[letter, ..]| *letter == key)?;
        let index = usize::from(digit(high)?) * 62 + usize::from(digit(low)?);
        let start = match index {
            0 => 0,
            _ => offset(self.value_ends, index - 1)?,
        };
        self.values.get(start..offset(self.value_ends, index)?)
    }
}

/// The attributes of a `<nodedef>` itself ([`MaterialXAttributes::node_def`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXNodeDefAttributes<'a> {
    table: MaterialXAttributes<'a>,
    group: &'a str,
}

impl<'a> MaterialXNodeDefAttributes<'a> {
    /// The attribute `name` as authored (`doc`, `inherit`,
    /// `internalgeomprops`, `nodegroup` or `target`); `None` when not
    /// authored.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.table.lookup(self.group, name)
    }

    /// The library file the definition comes from, `/`-separated and
    /// relative to the `MaterialX` repository
    /// (`libraries/stdlib/stdlib_defs.mtlx`): the file whose path
    /// `MaterialX`'s `getSourceUri` gives in an installation, which OpenUSD's
    /// `usdMtlx` reports as the node's definition URI.
    #[must_use]
    pub fn source_file(&self) -> Option<&'a str> {
        self.table.lookup(self.group, SOURCE)
    }
}

impl<'a> MaterialXNodeDefAttributes<'a> {
    /// The nodes of the definition's node-graph implementation that
    /// OpenUSD's `usdMtlx` parser reads for its primvars (`ParseElement`):
    /// its `geompropvalue`, `texcoord`, `image` and `tiledimage` nodes, in
    /// the graph's order. The implementation is the one `MaterialX`'s
    /// `NodeDef::getImplementation` finds in the libraries, read from
    /// `materialx/graphs.mtlx`; none when it is not a node graph.
    pub fn graph_nodes(&self) -> impl Iterator<Item = MaterialXGraphNode<'a>> + use<'a> {
        self.table
            .lookup(self.group, GRAPH)
            .unwrap_or_default()
            .split('|')
            .filter(|node| !node.is_empty())
            .map(|node| {
                let mut parts = node.splitn(3, ' ');
                MaterialXGraphNode {
                    category: parts.next().unwrap_or_default(),
                    type_name: parts.next().unwrap_or_default(),
                    geomprop: parts.next(),
                }
            })
    }
}

/// A node of a definition's node-graph implementation
/// ([`MaterialXNodeDefAttributes::graph_nodes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MaterialXGraphNode<'a> {
    /// Its category: `geompropvalue`, `texcoord`, `image` or `tiledimage`.
    pub category: &'a str,
    /// Its output type, such as `vector2`.
    pub type_name: &'a str,
    /// A `geompropvalue`'s `geomprop` input value: empty when the input is
    /// connected rather than set, `None` for other nodes.
    pub geomprop: Option<&'a str>,
}

/// The attribute that holds a definition's library file.
const SOURCE: &str = "#source";

/// The attribute that holds a definition's graph nodes.
const GRAPH: &str = "#graph";

/// The attributes of a `<nodedef>`'s port ([`MaterialXAttributes::port`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialXPortAttributes<'a> {
    table: MaterialXAttributes<'a>,
    group: &'a str,
}

impl<'a> MaterialXPortAttributes<'a> {
    /// The attribute `name` as authored on the element that declares the
    /// port (`colorspace`, `default`, `defaultgeomprop`, `defaultinput`,
    /// `doc`, `enum`, `enumvalues`, `target`, `uifolder`, `uimax`,
    /// `uimin`, `uiname`, `uisoftmax`, `uisoftmin`, `uistep`, `unit`,
    /// `unittype` or `value`); `None` when not authored.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.table.lookup(self.group, name)
    }

    /// Whether an ancestor (`inherit`) declares the port rather than the
    /// definition itself, as `MaterialX`'s `getActiveInputs` tells them
    /// apart.
    #[must_use]
    pub fn is_inherited(&self) -> bool {
        self.group.starts_with('+')
    }
}

/// Why [`MaterialXAttributes::parse`] refused a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaterialXAttributesError {
    /// The bytes do not start with this format's header
    /// (`layerstack-materialx-attributes 1` and a hash): not an attribute
    /// table, or one of another format version.
    Unrecognized,
    /// A table made with another library than this build's, such as the
    /// file of another release: its header names the hash `found`, where
    /// this build's library hashes to `expected`.
    OtherLibrary {
        /// This build's library hash.
        expected: u64,
        /// The hash the table names.
        found: u64,
    },
    /// The header names this build's library, but the table does not hash
    /// to it: it was truncated or edited.
    Corrupt,
}

impl fmt::Display for MaterialXAttributesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unrecognized => f.write_str("not a MaterialX attribute table of format 1"),
            Self::OtherLibrary { expected, found } => write!(
                f,
                "a MaterialX attribute table of another library ({found:016x}; this build's is {expected:016x})"
            ),
            Self::Corrupt => f.write_str(
                "a MaterialX attribute table whose contents do not match its header (truncated or edited)",
            ),
        }
    }
}

impl core::error::Error for MaterialXAttributesError {}

/// FNV-1a's 64-bit offset basis.
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a (64-bit) of `bytes`, continuing from `hash`.
fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `text` split after its first line, without the line break.
const fn split_line(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\n' {
            let (line, rest) = text.split_at(at);
            return Some((line, rest.split_at(1).1));
        }
        at += 1;
    }
    None
}

/// The value of a digit (`0`–`9`, `A`–`Z`, `a`–`z`).
fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'Z' => Some(byte - b'A' + 10),
        b'a'..=b'z' => Some(byte - b'a' + 36),
        _ => None,
    }
}

/// The `index`th four-digit offset of `ends`.
fn offset(ends: &[u8], index: usize) -> Option<usize> {
    let digits = ends.get(index * 4..index * 4 + 4)?;
    digits
        .iter()
        .try_fold(0, |sum, &byte| Some(sum * 62 + usize::from(digit(byte)?)))
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{MaterialXAttributes, MaterialXAttributesError};
    use crate::materialx::standard_node_def;

    const TABLE: &str = include_str!("attributes.txt");

    #[test]
    fn a_table_reads_only_with_the_library_it_was_made_with() {
        let table = MaterialXAttributes::parse(TABLE.as_bytes()).expect("this build's table");
        #[cfg(feature = "materialx-attributes")]
        assert_eq!(table, MaterialXAttributes::standard());
        let disney = standard_node_def("ND_disney_principled").expect("disney_principled");
        assert_eq!(
            table.node_def(&disney).get("doc"),
            Some("The Disney Principled BSDF")
        );

        let (header, body) = TABLE.split_once('\n').expect("a header");
        let other = alloc::format!("{}0123456789abcdef\n{body}", &header[..header.len() - 16]);
        assert!(matches!(
            MaterialXAttributes::parse(other.as_bytes()),
            Err(MaterialXAttributesError::OtherLibrary {
                found: 0x0123_4567_89ab_cdef,
                ..
            })
        ));
        let truncated = &TABLE.as_bytes()[..TABLE.len() - 2];
        assert_eq!(
            MaterialXAttributes::parse(truncated),
            Err(MaterialXAttributesError::Corrupt)
        );
        let edited: Vec<u8> = TABLE
            .bytes()
            .map(|byte| if byte == b'.' { b',' } else { byte })
            .collect();
        assert_eq!(
            MaterialXAttributes::parse(&edited),
            Err(MaterialXAttributesError::Corrupt)
        );
        for bytes in [
            &b""[..],
            b"layerstack-materialx-attributes 2 0\n",
            b"<materialx/>\n",
        ] {
            assert_eq!(
                MaterialXAttributes::parse(bytes),
                Err(MaterialXAttributesError::Unrecognized)
            );
        }
    }
}

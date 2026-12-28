// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Deterministic USDA serialization of an explicitly authored document.
//!
//! A [`layerstack::Layer`] is saved through [`save`](super::save), which
//! lowers it to a document. This module serializes that small, owned
//! *authored* representation — [`Document`], [`Prim`], [`Attribute`],
//! [`Relationship`], [`Metadatum`] and [`Value`] — which states every
//! authoring detail, such as `custom` and `uniform` qualifiers and
//! metadata, explicitly.
//!
//! Output is deterministic: the same document always produces byte-identical
//! text, ordered as OpenUSD's text writer orders a layer
//! (`pxr/usd/sdf/fileIO_Common.h`, `usdaFileFormat.cpp`), whatever order
//! the document holds it in:
//!
//! - a `comment` first in each metadata section, then the other fields by
//!   name: in a prim's or variant's section the metadata, arcs, variant
//!   selections and `variantSets` together, and in a property's, in
//!   `TfDictionaryLessThan` order ([`dictionary_cmp`]); in the layer's,
//!   `defaultPrim`, the metadata and `subLayers` in byte order, then
//!   `relocates`. A field is placed by its field name: `doc` as
//!   `documentation`, `inherits` as `inheritPaths`, `variants` as
//!   `variantSelection`, `variantSets` as `variantSetNames`;
//! - properties by name in [`dictionary_cmp`] order, an attribute before a
//!   relationship of the same name;
//! - variants by name, dictionary entries (variant selections included) by
//!   key, in byte order;
//! - and in document order everything else: root and child prims,
//!   variant sets, list-op items, sublayers, targets, connections and
//!   time samples.
//!
//! The document's own order is kept for the crate writer, which, like
//! OpenUSD's, stores a layer's fields and properties in their authored
//! order. Nothing is deduplicated behind the caller's back; invalid input
//! is rejected with a [`WriteError`] rather than silently repaired. Values are
//! spelled as OpenUSD's `SdfLayer::ExportToString` spells them: strings in
//! the quotes `Sdf_FileIOUtility::Quote` picks (single quotes around text
//! with a double quote and no single quote, triple quotes around text with
//! a line break, which is written as it is), dictionary keys bare when they
//! are ASCII identifiers, `bool` values as `1` and `0` (metadata fields as
//! `true` and `false`), `double` and `float` values in the fewest digits
//! that read back, with an exponent outside `[-6, 15)` (`3.42e-8`), `half`
//! and `timecode` values in six significant digits (`0.0999756`,
//! `1e-07`), a time code that needs more in the digits that keep it, and
//! a blank line ending the layer. Written in
//! OpenUSD's field order, a layer is the text OpenUSD writes for it.
//!
//! Scope: prims with their children and property order (`reorder
//! nameChildren`, `reorder properties`, `reorder rootPrims`); attributes with
//! default values (including a value block, `= None`), time samples
//! (including blocked samples) and connection lists; relationships with
//! target lists; explicit and list-edited (`delete`, `add`, `prepend`,
//! `append`, `reorder`) connections and targets; metadata, including list operations of tokens,
//! strings and integers such as `prepend apiSchemas = [...]`
//! ([`Value::TokenListOp`] and its siblings); values of every scalar,
//! vector, quaternion and matrix type, and arrays of them; and
//! composition arcs by their authored asset paths: sublayers with layer
//! offsets ([`Document::sublayers`]), and references, payloads, inherits
//! and specializes in any list-op form ([`Prim::references`] and its
//! siblings); and variant sets with their variants, nested variant sets
//! included, the `variantSets` list op and variant selections
//! ([`Prim::variant_sets`] and its siblings); and splines
//! ([`Attribute::spline`]), written as OpenUSD writes them.
//!
//! # Example
//!
//! ```
//! use layerstack_io::usda::writer::{Attribute, Document, Metadatum, Prim, Value};
//!
//! let mut root = Prim::def("Xform", "Root");
//! root.push_property(
//!     Attribute::new("xformOpOrder", "token[]", Value::TokenArray(vec![
//!         "xformOp:translate".into(),
//!     ]))
//!     .uniform(),
//! );
//! root.push_property(Attribute::new(
//!     "xformOp:translate",
//!     "double3",
//!     Value::Double3([0.0, 0.0, 1.5]),
//! ));
//!
//! let mut doc = Document::new();
//! doc.default_prim = Some("Root".into());
//! doc.metadata.push(Metadatum::new("upAxis", Value::Token("Z".into())));
//! doc.prims.push(root);
//!
//! let text = doc.to_usda()?;
//! assert!(text.starts_with("#usda 1.0\n(\n    defaultPrim = \"Root\"\n"));
//! assert!(text.contains("uniform token[] xformOpOrder = [\"xformOp:translate\"]"));
//! # Ok::<(), layerstack_io::usda::writer::WriteError>(())
//! ```
//!
//! List operations are [`layerstack::ListOp`]s, written in OpenUSD's
//! order (`pxr/usd/sdf/fileIO_Common.cpp`, `_WriteListOp`): the explicit
//! list as `key = [...]`; otherwise one statement per non-empty edit,
//! `delete`, then `add`, then `prepend`, then `append`, then `reorder`. An
//! explicit list excludes edits, and a list op must say something: both
//! are checked ([`WriteError::InvalidListOp`]). AOUSD Core §6.6.3 (list
//! operations), §16.2.14 (list-op syntax).
//!
//! Spec: AOUSD Core §16.2 (USDA grammar), §7.3.3 (names), §7.6 (core
//! metadata fields), §6.2–§6.5 (value types and semantic aliases).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt::{self, Write as _};
use core::ptr;
use layerstack::sort;

use layerstack::SharedVec;
use layerstack::array_edit::ArrayIndex;
use layerstack::ident::dictionary_cmp;
use layerstack::spline::SplineData;
use layerstack::value_type::ValueType;
use opinionated::{ArrayEditOp as Instruction, ArrayEditOperand as Operand};
use smallvec::SmallVec;

use layerstack::float_text;

mod error;
#[cfg(test)]
mod tests;
mod text;
pub use error::WriteError;
#[cfg(feature = "std")]
pub use text::IoText;
use text::{Writer, is_written, text_version};
pub(crate) use text::{body_text_version, value_text_version};
pub(crate) mod borrowed;
pub(crate) use borrowed::CheckedNames;
mod prepared;
pub use prepared::PreparedUsda;
use prepared::TextBody;
pub(crate) use prepared::{Layout, TextOutput, TextString};
mod walk;

use walk::{Step, VariantOrder, walk};

use layerstack::{ListOp, Specifier, Variability};

const HEADER_PREFIX: &str = "#usda 1.";
const INDENT: &str = "    ";

// ── Document model ──────────────────────────────────────────────────────

/// A USDA layer to be written: layer metadata plus root prims.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    /// The `defaultPrim` layer metadata field, written as given. It need
    /// not name a prim of the document: a root layer often names one its
    /// sublayers or references hold, and OpenUSD writes any value
    /// (`SdfLayer::SetDefaultPrim`, `Sdf_WriteLayer`).
    ///
    /// Spec: AOUSD Core §7.6.1.2.3 (`defaultPrim`).
    pub default_prim: Option<String>,
    /// Further layer metadata (e.g. `upAxis`, `metersPerUnit`, `doc`),
    /// written with `defaultPrim` and `subLayers` in byte order of their
    /// field names (see the [module docs](self)).
    pub metadata: Vec<Metadatum>,
    /// Root prim ordering (`reorder rootPrims = [...]`, the pseudo-root's
    /// `primOrder` field), or `None` when not authored. Written only when
    /// it names two prims or more, as OpenUSD writes it.
    ///
    /// Spec: AOUSD Core §7.6.1 (layer spec fields), §16.2.18.
    pub prim_order: Option<Vec<String>>,
    /// Sublayers (the `subLayers` and `subLayerOffsets` fields), strongest
    /// first, written after the layer metadata; empty when not authored.
    ///
    /// Spec: AOUSD Core §10.3.1 (sublayers), §7.6.1 (layer spec fields).
    pub sublayers: Vec<SubLayer>,
    /// Ordered layer relocates, or `None` when the layer authors no
    /// relocates; `Some` with no entries writes an empty `relocates = {}`.
    /// Spec: AOUSD Core §7.6.1.2.4, §16.2.18.5.
    pub relocates: Option<Vec<Relocate>>,
    /// Root prims, in order.
    pub prims: Vec<Prim>,
}

impl Document {
    /// Creates an empty document.
    pub fn new() -> Self {
        Self::default()
    }

    /// Serializes the document as USDA text. To append to a `String` or
    /// another sink, use [`Self::write_usda_to`].
    ///
    /// # Errors
    ///
    /// Returns a [`WriteError`] when a name is not a valid identifier, a
    /// sibling name repeats, an attribute's type name is unknown or does not
    /// match its value, or an asset path cannot be quoted. Nothing is
    /// written in that case.
    pub fn to_usda(&self) -> Result<String, WriteError> {
        self.validate_text()?;
        let mut out = String::new();
        Writer::new(&mut out).document(self, text_version(self));
        Ok(out)
    }

    /// Serializes the document as USDA text into `sink`, a piece at a time,
    /// without holding the whole text: the bytes [`Self::to_usda`] returns
    /// reach `sink` in order, in pieces of about 64 KiB.
    ///
    /// Validation runs before anything is written, so a document error
    /// leaves `sink` untouched. Once `sink` refuses a piece
    /// ([`fmt::Write::write_str`] returns an error) nothing more is handed to
    /// it and [`WriteError::Sink`] is returned: what `sink` received is an
    /// incomplete prefix, for the caller to discard (`layerstack_io` writes a
    /// file through a temporary that replaces it only when complete).
    ///
    /// # Errors
    ///
    /// See [`Self::to_usda`], and [`WriteError::Sink`].
    pub fn write_usda_to<W: fmt::Write + ?Sized>(&self, sink: &mut W) -> Result<(), WriteError> {
        self.validate_text()?;
        let minor = text_version(self);
        Writer::stream(sink, |w| w.document(self, minor))
    }

    /// [`Self::validate`] plus the checks only text needs: text cannot
    /// preserve every binary value description, so those differences are
    /// rejected before output rather than silently rewritten.
    ///
    /// # Errors
    ///
    /// See [`Self::to_usda`].
    pub fn validate_text(&self) -> Result<(), WriteError> {
        self.validate()?;
        self.validate_text_specs()
    }

    /// The checks only text needs of the layer's metadata and its prims
    /// ([`Self::validate_text`] less [`Self::validate`]).
    pub(crate) fn validate_text_specs(&self) -> Result<(), WriteError> {
        text_metadata(&self.metadata, "/")?;
        validate_text_prims(&self.prims)
    }

    /// Checks everything [`Self::to_usda`] checks, without writing.
    ///
    /// Other serializations of a document (e.g. the binary crate writer in
    /// `layerstack_io::usdc`) run this first, so every format accepts and rejects
    /// the same documents for the same reasons.
    ///
    /// # Errors
    ///
    /// See [`Self::to_usda`].
    pub fn validate(&self) -> Result<(), WriteError> {
        let mut keys: Vec<&str> = Vec::new();
        if self.default_prim.is_some() {
            keys.push("defaultPrim");
        }
        validate_metadata(&self.metadata, &mut keys, "/")?;
        for sublayer in &self.sublayers {
            validate_asset_path(&sublayer.asset_path, "/")?;
            validate_layer_offset(sublayer.offset, "/")?;
        }
        for relocate in self.relocates.iter().flatten() {
            for path in core::iter::once(&relocate.source).chain(&relocate.target) {
                if validate_prim_path(path, "/#relocates").is_err() || path == "/" {
                    return Err(WriteError::InvalidArcPath {
                        path: "/#relocates".into(),
                        target: path.clone(),
                    });
                }
            }
        }
        validate_order(self.prim_order.as_deref(), "/", is_identifier)?;
        // Every spec in turn, prim specs before their contents, without
        // recursing through the namespace ([`walk()`]).
        // The first duplicate is the only one validation can reach. Retain
        // its position across a depth-first visit to a wide sibling group.
        let mut wide_duplicates = Vec::new();
        walk(
            &self.prims,
            VariantOrder::Authored,
            |step, path, depth| match step {
                Step::Prim {
                    prim,
                    siblings,
                    index,
                } => {
                    let duplicate = if siblings.len() < 32 {
                        siblings[..index].iter().any(|p| p.name == prim.name)
                    } else {
                        if index == 0 {
                            wide_duplicates.resize(depth + 1, None);
                            wide_duplicates[depth] =
                                first_duplicate(siblings.iter().map(|p| p.name.as_str()));
                        }
                        wide_duplicates[depth] == Some(index)
                    };
                    prim.validate(path, duplicate)
                }
                Step::Set {
                    set,
                    siblings,
                    index,
                } => set.validate(path, &siblings[..index]),
                Step::Variant {
                    variant,
                    set,
                    index,
                } => validate_variant(variant, path, &set.variants[..index]),
                Step::LeavePrim | Step::LeaveSet | Step::LeaveVariant => Ok(()),
            },
        )
    }
}

// Find the first duplicate in authored order so validation still reports the
// same first invalid spec. Narrow groups avoid allocating a hash table.
fn first_duplicate<'a>(names: impl ExactSizeIterator<Item = &'a str>) -> Option<usize> {
    if names.len() < 32 {
        let mut seen = SmallVec::<[&str; 8]>::new();
        for (i, name) in names.enumerate() {
            if seen.contains(&name) {
                return Some(i);
            }
            seen.push(name);
        }
        None
    } else {
        let mut seen = hashbrown::HashSet::with_capacity(names.len());
        names.into_iter().position(|name| !seen.insert(name))
    }
}

/// A prim spec with its metadata, properties and child prims.
///
/// Spec: AOUSD Core §7.3.5 (prim specs), §16.2.17 (prim spec grammar).
#[derive(Clone, Debug, PartialEq)]
pub struct Prim {
    /// `def`, `over` or `class`; `None` for a prim spec that authors no
    /// specifier, as `Sdf.CreatePrimInLayer` makes one
    /// (`Sdf_UncheckedCreatePrimInLayer`, `pxr/usd/sdf/primSpec.cpp`).
    /// OpenUSD reads such a spec's specifier as its fallback, `over`
    /// (`SdfPrimSpec::GetSpecifier`), which USDA writes, having no
    /// spelling for none; a crate stores no `specifier` field.
    pub specifier: Option<Specifier>,
    /// Schema type name (e.g. `Mesh`), or `None` for a typeless prim.
    pub type_name: Option<String>,
    /// Prim name; must be a valid identifier (§7.3.3).
    pub name: String,
    /// Prim metadata (e.g. `kind`), in authored order; written sorted with
    /// the prim's arcs and variant fields (see the [module docs](self)).
    pub metadata: Vec<Metadatum>,
    /// Attributes and relationships, in one authored order (the
    /// `properties` children field); written sorted by name. Names must be unique across both
    /// kinds (§7.3.3).
    pub properties: Vec<Property>,
    /// Property ordering (`reorder properties = [...]`, the
    /// `propertyOrder` field), or `None` when not authored. Written only
    /// when it names two properties or more, as OpenUSD writes it.
    ///
    /// Spec: AOUSD Core §7.6.2 (prim spec fields).
    pub property_order: Option<Vec<String>>,
    /// Child ordering (`reorder nameChildren = [...]`, the `primOrder`
    /// field), or `None` when not authored. Written only when it names two
    /// children or more, as OpenUSD writes it.
    ///
    /// Spec: AOUSD Core §7.6.2 (prim spec fields).
    pub prim_order: Option<Vec<String>>,
    /// Inherit arcs (the `inheritPaths` field): absolute prim paths.
    ///
    /// Spec: AOUSD Core §10.3.2.3 (inherits).
    pub inherits: Option<ListOp<String>>,
    /// Payload arcs (the `payload` field).
    ///
    /// Spec: AOUSD Core §10.3.2.2 (payloads).
    pub payloads: Option<ListOp<Reference>>,
    /// Reference arcs (the `references` field).
    ///
    /// Spec: AOUSD Core §10.3.2.1 (references).
    pub references: Option<ListOp<Reference>>,
    /// Specialize arcs (the `specializes` field): absolute prim paths.
    ///
    /// Spec: AOUSD Core §10.3.2.4 (specializes).
    pub specializes: Option<ListOp<String>>,
    /// Variant selections (`variants = { string set = "variant" }`, the
    /// `variantSelection` field): set name and selected variant, each set
    /// once, written by set name in byte order, the name quoted and escaped
    /// where it is not an identifier. An empty variant name selects no
    /// variant; a variable expression (`` `"${V}"` ``) selects the variant
    /// it evaluates to.
    ///
    /// Spec: AOUSD Core §7.6.2.3.4 (`variantSelection`), §10.3.2.5
    /// (variants).
    pub variant_selections: Vec<(String, String)>,
    /// The variant sets the prim declares (`variantSets`, the
    /// `variantSetNames` field): identifiers, in strength order.
    ///
    /// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`).
    pub variant_set_names: Option<ListOp<String>>,
    /// Child prims, in order.
    pub children: Vec<Self>,
    /// Variant sets (`variantSet "name" = { ... }`), in order, written after
    /// the children.
    ///
    /// Spec: AOUSD Core §7.3.6 (variant set specs), §7.6.6 (variant set
    /// spec fields).
    pub variant_sets: Vec<VariantSet>,
}

/// A variant set spec: a named set of variants.
///
/// Spec: AOUSD Core §7.3.6 (variant set specs), §16.2.17 (`variantSet`
/// statements).
#[derive(Clone, Debug, PartialEq)]
pub struct VariantSet {
    /// Variant set name: identifier characters, `|` and `-`, after an
    /// optional leading `.`, or empty, as OpenUSD's text parser reads a set
    /// name (`SdfSchemaBase::IsValidVariantIdentifier`, the `VariantName`
    /// path grammar) and its writer writes it back.
    pub name: String,
    /// The variants; at least one, each named once. Written by name in
    /// byte order.
    ///
    /// Each variant is the prim spec it holds, as OpenUSD's
    /// `SdfVariantSpec::GetPrimSpec` presents it: named after the variant,
    /// `over` and untyped, with the opinions the variant contributes to
    /// the prim that hosts the set — metadata, arcs, variant selections,
    /// properties, child prims and nested variant sets. A variant name is
    /// made of identifier characters, `|` and `-`, after an optional
    /// leading `.` (OpenUSD's `VariantName` path grammar).
    ///
    /// Spec: AOUSD Core §7.3.6 (variant specs may contain any spec a prim
    /// spec contains), §7.6.7 (variant spec fields).
    pub variants: Vec<Prim>,
}

impl Prim {
    /// Creates a `def` prim of schema type `type_name`.
    pub fn def(type_name: impl Into<String>, name: impl Into<String>) -> Self {
        Self::new(Specifier::Def, Some(type_name.into()), name)
    }

    /// Creates a prim with an explicit specifier and optional type name.
    pub fn new(specifier: Specifier, type_name: Option<String>, name: impl Into<String>) -> Self {
        Self {
            specifier: Some(specifier),
            type_name,
            name: name.into(),
            metadata: Vec::new(),
            properties: Vec::new(),
            property_order: None,
            prim_order: None,
            inherits: None,
            payloads: None,
            references: None,
            specializes: None,
            variant_selections: Vec::new(),
            variant_set_names: None,
            children: Vec::new(),
            variant_sets: Vec::new(),
        }
    }

    /// Appends an attribute or relationship to [`Self::properties`].
    pub fn push_property(&mut self, property: impl Into<Property>) {
        self.properties.push(property.into());
    }

    /// Whether the prim writes a metadata section: metadata, arcs or
    /// variant fields.
    fn has_metadata(&self) -> bool {
        self.metadata.iter().any(is_written)
            || self.inherits.is_some()
            || self.payloads.is_some()
            || self.references.is_some()
            || self.specializes.is_some()
            || !self.variant_selections.is_empty()
            || self.variant_set_names.is_some()
    }

    /// Validates the prim body at `path`. The namespace walk supplies whether
    /// an earlier sibling has the same name.
    pub(crate) fn validate(&self, path: &str, duplicate: bool) -> Result<(), WriteError> {
        if !is_identifier(&self.name) {
            return Err(WriteError::InvalidName {
                path: path.into(),
                name: self.name.clone(),
            });
        }
        if duplicate {
            return Err(WriteError::Duplicate { path: path.into() });
        }
        if let Some(type_name) = &self.type_name
            && !is_prim_type(type_name)
        {
            return Err(WriteError::InvalidName {
                path: path.into(),
                name: type_name.clone(),
            });
        }
        self.validate_body(path)
    }

    /// Validates what a prim spec and a variant's prim spec both hold,
    /// apart from their child prims and variant sets; `path` names the
    /// spec (`/P` or `/P{v=x}`).
    fn validate_body(&self, path: &str) -> Result<(), WriteError> {
        validate_metadata(&self.metadata, &mut Vec::new(), path)?;
        // An arc list with no edits is a field an edit emptied, written
        // with no statements as OpenUSD writes it.
        for (key, arcs) in [
            ("inherits", &self.inherits),
            ("specializes", &self.specializes),
        ] {
            let Some(op) = arcs.as_ref().filter(|op| **op != ListOp::default()) else {
                continue;
            };
            validate_arc_list(op, path, key)?;
            for target in op.items() {
                validate_prim_path(target, path)?;
            }
        }
        for (key, arcs) in [
            ("payload", &self.payloads),
            ("references", &self.references),
        ] {
            let Some(op) = arcs.as_ref().filter(|op| **op != ListOp::default()) else {
                continue;
            };
            validate_arc_list(op, path, key)?;
            for arc in op.items() {
                if let Some(asset) = &arc.asset_path {
                    validate_asset_path(asset, path)?;
                }
                if let Some(target) = &arc.prim_path {
                    validate_prim_path(target, path)?;
                }
                validate_layer_offset(arc.offset, path)?;
                if key == "payload" && !arc.custom_data.is_empty() {
                    return Err(WriteError::PayloadCustomData { path: path.into() });
                }
                validate_value(&Value::Dictionary(arc.custom_data.clone()), path)?;
            }
        }
        validate_order(self.property_order.as_deref(), path, is_property_name)?;
        validate_order(self.prim_order.as_deref(), path, is_identifier)?;
        let duplicate = first_duplicate(self.properties.iter().map(Property::name));
        let mut prop_path = String::new();
        for (index, property) in self.properties.iter().enumerate() {
            let name = property.name();
            prop_path.clear();
            prop_path.push_str(path);
            prop_path.push('.');
            prop_path.push_str(name);
            if !is_property_name(name) {
                return Err(WriteError::InvalidName {
                    path: prop_path,
                    name: name.into(),
                });
            }
            if duplicate == Some(index) {
                return Err(WriteError::Duplicate { path: prop_path });
            }
            match property {
                Property::Attribute(attribute) => attribute.validate(&prop_path)?,
                Property::Relationship(relationship) => relationship.validate(&prop_path)?,
            }
        }
        self.validate_variant_fields(path)
    }

    /// Validates the variant selections and the `variantSets` list op:
    /// each set is selected once, by any name, as the `variants`
    /// dictionary's keys are any strings OpenUSD reads back; a selection is
    /// one [`is_variant_selection`] accepts; the list op is well formed and
    /// names each set once per operation.
    ///
    /// Spec: AOUSD Core §7.6.2.3.4, §7.6.2.3.5.
    fn validate_variant_fields(&self, path: &str) -> Result<(), WriteError> {
        let mut selected: Vec<&str> = Vec::new();
        for (set, variant) in &self.variant_selections {
            if !is_variant_selection(variant) {
                return Err(WriteError::InvalidName {
                    path: alloc::format!("{path}#variants"),
                    name: variant.clone(),
                });
            }
            if selected.contains(&set.as_str()) {
                return Err(WriteError::Duplicate {
                    path: alloc::format!("{path}#variants/{set}"),
                });
            }
            selected.push(set);
        }
        if let Some(op) = &self.variant_set_names {
            validate_arc_list(op, path, "variantSets")?;
            if let Some(name) = op.items().find(|name| !is_variant_identifier(name)) {
                return Err(WriteError::InvalidName {
                    path: alloc::format!("{path}#variantSets"),
                    name: name.clone(),
                });
            }
        }
        Ok(())
    }
}

/// Drops the specs below a prim without recursing through the namespace,
/// which may be deeper than a thread's stack allows one frame per level
/// for: they are taken out and dropped one by one.
impl Drop for Prim {
    fn drop(&mut self) {
        if self.children.is_empty() && self.variant_sets.is_empty() {
            return;
        }
        let mut pending = core::mem::take(&mut self.children);
        for set in &mut self.variant_sets {
            pending.append(&mut set.variants);
        }
        while let Some(mut prim) = pending.pop() {
            pending.append(&mut prim.children);
            for set in &mut prim.variant_sets {
                pending.append(&mut set.variants);
            }
        }
    }
}

impl VariantSet {
    /// Validates the set at `path` (`/P{v=}`), after the `earlier` sets of
    /// its spec, apart from its variants.
    fn validate(&self, path: &str, earlier: &[Self]) -> Result<(), WriteError> {
        validate_set_name(&self.name, path)?;
        if earlier.iter().any(|sibling| sibling.name == self.name) {
            return Err(WriteError::Duplicate { path: path.into() });
        }
        if self.variants.is_empty() {
            return Err(WriteError::EmptyVariantSet { path: path.into() });
        }
        Ok(())
    }
}

pub(crate) fn validate_set_name(name: &str, path: &str) -> Result<(), WriteError> {
    if is_variant_identifier(name) {
        Ok(())
    } else {
        Err(WriteError::InvalidName {
            path: path.into(),
            name: name.into(),
        })
    }
}

/// Validates the variant at `path` (`/P{v=x}`), after the `earlier`
/// variants of its set, apart from its child prims and variant sets.
pub(crate) fn validate_variant(
    variant: &Prim,
    path: &str,
    earlier: &[Prim],
) -> Result<(), WriteError> {
    if !is_variant_name(&variant.name) {
        return Err(WriteError::InvalidName {
            path: path.into(),
            name: variant.name.clone(),
        });
    }
    if earlier.iter().any(|sibling| sibling.name == variant.name) {
        return Err(WriteError::Duplicate { path: path.into() });
    }
    if variant.specifier != Some(Specifier::Over) || variant.type_name.is_some() {
        return Err(WriteError::InvalidVariant { path: path.into() });
    }
    variant.validate_body(path)
}

/// A property spec of a [`Prim`]: an attribute or a relationship.
///
/// Spec: AOUSD Core §7.3.7 (attribute specs and relationship specs are
/// collectively property specs).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::large_enum_variant,
        reason = "most properties are attributes, which boxing would allocate one by one"
    )
)]
pub enum Property {
    /// An attribute spec.
    Attribute(Attribute),
    /// A relationship spec.
    Relationship(Relationship),
}

impl Property {
    /// The property name.
    pub fn name(&self) -> &str {
        match self {
            Self::Attribute(attribute) => &attribute.name,
            Self::Relationship(relationship) => &relationship.name,
        }
    }
}

impl From<Attribute> for Property {
    fn from(attribute: Attribute) -> Self {
        Self::Attribute(attribute)
    }
}

impl From<Relationship> for Property {
    fn from(relationship: Relationship) -> Self {
        Self::Relationship(relationship)
    }
}

/// An attribute spec: declaration, optional default value, optional time
/// samples, optional connections and metadata.
///
/// Written as up to three kinds of statement, in the order OpenUSD writes
/// them (`pxr/usd/sdf/fileIO_Common.h`, `Sdf_WriteAttribute`):
///
/// - the declaration `[custom] [uniform] type name [= value] [( metadata )]`,
///   written unless the attribute only carries time samples or connections
///   (no default, no metadata, not `custom`);
/// - `[uniform] type name.timeSamples = { time: value, ... }` when
///   [`Self::time_samples`] is authored, with `None` for a blocked sample;
/// - `[uniform] type name.connect = <target>` (or `[<a>, <b>]`, or `None`
///   for an explicit empty list) when [`Self::connections`] is an explicit
///   list, otherwise one `delete`, `prepend` or `append` statement of that
///   form per non-empty edit.
///
/// So `token outputs:surface.connect = </M/S.outputs:surface>` is an
/// attribute with no value and one connection, and an input that has both
/// a default and a connection is written as two lines.
///
/// Spec: AOUSD Core §16.2.16 (attribute specs), §16.2.16.3 (time samples),
/// §16.2.16.4 (connections).
#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    /// Namespaced property name (e.g. `primvars:st`).
    pub name: String,
    /// Declared value type name, including a trailing `[]` for arrays (e.g.
    /// `texCoord2f[]`). Semantic aliases such as `point3f`, `normal3f` and
    /// `color3f` are accepted and preserved.
    pub type_name: String,
    /// Whether the declaration carries the `custom` keyword.
    pub custom: bool,
    /// Whether the declaration carries the `uniform` keyword.
    pub variability: Variability,
    /// Default value; `None` writes a bare declaration, and
    /// [`Value::Block`] a value block (`= None`).
    pub value: Option<Value>,
    /// Time samples (the `timeSamples` field): `(time, value)` pairs with
    /// finite, strictly increasing times, each value of the declared type
    /// or [`Value::Block`] for a blocked sample. `None` authors no samples;
    /// an empty list authors an empty sample map.
    ///
    /// Spec: AOUSD Core §16.2.16.3 (time samples), §12.3.6 (blocked
    /// samples).
    pub time_samples: Option<Vec<(f64, Value)>>,
    /// A spline (the `spline` field), written as a `.spline = { ... }`
    /// statement. The attribute's type must be a `double`, `float` or
    /// `half` scalar, and the knot times finite and strictly increasing.
    ///
    /// Spec: AOUSD Core §12.3.3 (spline opinions).
    pub spline: Option<Box<SplineData>>,
    /// Authored knot dictionaries converted to this writer's value types.
    pub spline_custom_data: Vec<(f64, Vec<(String, Value)>)>,
    /// Connections (the `connectionPaths` field): a list op of absolute
    /// property paths such as `/Root/Materials/M/Tex.outputs:rgb`. `None`
    /// authors no connections; an explicit empty list blocks weaker ones
    /// (`.connect = None`).
    pub connections: Option<ListOp<String>>,
    /// Attribute metadata (e.g. `interpolation`, `elementSize`), in
    /// authored order; written sorted by name.
    pub metadata: Vec<Metadatum>,
}

impl Attribute {
    /// Creates a varying, non-custom attribute with a default value.
    pub fn new(name: impl Into<String>, type_name: impl Into<String>, value: Value) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            custom: false,
            variability: Variability::Varying,
            value: Some(value),
            time_samples: None,
            spline: None,
            spline_custom_data: Vec::new(),
            connections: None,
            metadata: Vec::new(),
        }
    }

    /// Creates a varying, non-custom attribute without a default value: a
    /// bare declaration such as `float3 outputs:rgb`, or, with
    /// [`Self::with_connection`], a connection-only attribute.
    pub fn declared(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            custom: false,
            variability: Variability::Varying,
            value: None,
            time_samples: None,
            spline: None,
            spline_custom_data: Vec::new(),
            connections: None,
            metadata: Vec::new(),
        }
    }

    /// Appends a connection target (an absolute property path) to the
    /// explicit connection list, starting one when none is authored.
    #[must_use]
    pub fn with_connection(mut self, target: impl Into<String>) -> Self {
        self.connections
            .get_or_insert_with(|| ListOp::explicit(Vec::new()))
            .explicit
            .get_or_insert_with(Vec::new)
            .push(target.into());
        self
    }

    /// Marks the attribute `uniform`.
    #[must_use]
    pub fn uniform(mut self) -> Self {
        self.variability = Variability::Uniform;
        self
    }

    /// Marks the attribute `custom`.
    #[must_use]
    pub fn custom(mut self) -> Self {
        self.custom = true;
        self
    }

    /// Appends an attribute metadata entry.
    #[must_use]
    pub fn with_metadata(mut self, key: impl Into<String>, value: Value) -> Self {
        self.metadata.push(Metadatum::new(key, value));
        self
    }

    /// Validates an attribute of a type name no type registers, which
    /// OpenUSD reads and keeps (`foobar`, `Some::Type[]`), its values the
    /// text its parser recorded ([`Value::Unregistered`]). A registered
    /// type's array form it lacks (`opaque[]`), a legacy alias OpenUSD
    /// reads as a current name (`Vec3f`) and `dictionary`, a keyword, are
    /// no such names.
    fn validate_kept_type(&self, path: &str) -> Result<(), WriteError> {
        let base = self.type_name.strip_suffix("[]").unwrap_or(&self.type_name);
        let kept = base != "dictionary"
            && ValueType::from_name(base).is_none()
            && crate::usda::lower::current_type_name(base) == base
            && base.split("::").all(is_identifier);
        let unknown = || WriteError::UnknownType {
            path: path.into(),
            type_name: self.type_name.clone(),
        };
        if !kept || self.spline.is_some() {
            return Err(unknown());
        }
        let text = |value: &Value| matches!(value, Value::Unregistered(_) | Value::Block);
        if self.value.as_ref().is_some_and(|value| !text(value))
            || self
                .time_samples
                .iter()
                .flatten()
                .any(|(_, value)| !text(value))
        {
            return Err(unknown());
        }
        Ok(())
    }

    fn validate(&self, path: &str) -> Result<(), WriteError> {
        let Some(declared) = parse_type_name(&self.type_name) else {
            return self.validate_kept_type(path);
        };
        if let Some(value) = &self.value
            && !matches!(value, Value::Block | Value::AnimationBlock)
        {
            if value.shape() != Some(declared) {
                return Err(WriteError::TypeMismatch {
                    path: path.into(),
                    type_name: self.type_name.clone(),
                });
            }
            validate_value(value, path)?;
        }
        if let Some(samples) = &self.time_samples {
            let mut previous: Option<f64> = None;
            for (time, value) in samples {
                if !time.is_finite() || previous.is_some_and(|p| p >= *time) {
                    return Err(WriteError::InvalidTimeSamples { path: path.into() });
                }
                previous = Some(*time);
                if matches!(value, Value::Block) {
                    continue;
                }
                if value.shape() != Some(declared) {
                    return Err(WriteError::TypeMismatch {
                        path: path.into(),
                        type_name: self.type_name.clone(),
                    });
                }
                validate_value(value, path)?;
            }
        }
        if let Some(spline) = self.spline.as_deref() {
            if self
                .spline_custom_data
                .iter()
                .enumerate()
                .any(|(i, (time, _))| {
                    !spline.knots.iter().any(|k| k.time == *time)
                        || self.spline_custom_data[..i].iter().any(|(t, _)| t == time)
                })
                || spline.knots.iter().any(|k| {
                    !k.custom_data.is_empty()
                        && !self.spline_custom_data.iter().any(|(t, _)| *t == k.time)
                })
            {
                return Err(WriteError::InvalidSplineCustomData { path: path.into() });
            }
            for (_, entries) in &self.spline_custom_data {
                validate_value(&Value::Dictionary(entries.clone()), path)?;
            }
            let scalar = matches!(
                self.type_name.as_str(),
                "double" | "float" | "half" | "timecode" | "duration"
            );
            let increasing = spline
                .knots
                .windows(2)
                .all(|pair| pair[0].time < pair[1].time);
            if !scalar {
                return Err(WriteError::TypeMismatch {
                    path: path.into(),
                    type_name: self.type_name.clone(),
                });
            }
            if !increasing || spline.knots.iter().any(|knot| !knot.time.is_finite()) {
                return Err(WriteError::InvalidTimeSamples { path: path.into() });
            }
        }
        validate_targets(self.connections.as_ref(), path)?;
        validate_metadata(&self.metadata, &mut Vec::new(), path)
    }
}

/// A relationship spec: declaration, optional targets and metadata.
///
/// Written as `[custom] [varying] rel name [= targets] [( metadata )]`,
/// where `targets` is an explicit list: `<path>`, `[<a>, <b>]` or `None`.
/// A list-edited target list is written as one `delete`, `add`, `prepend`,
/// `append` or `reorder` `rel name = targets` statement per non-empty
/// edit, after the declaration; the declaration itself is then written only
/// when the relationship is `custom` or has metadata, as OpenUSD writes it.
///
/// Spec: AOUSD Core §16.2.16.7–§16.2.16.9 (relationship specs); OpenUSD
/// `pxr/usd/sdf/fileIO_Common.h`, `Sdf_WriteRelationship`.
#[derive(Clone, Debug, PartialEq)]
pub struct Relationship {
    /// Namespaced property name (e.g. `material:binding`).
    pub name: String,
    /// Whether the declaration carries the `custom` keyword.
    pub custom: bool,
    /// Whether the relationship is `varying`; a relationship is uniform
    /// otherwise. Every statement of a varying relationship says so, as
    /// OpenUSD writes it (`Sdf_WriteRelationship`,
    /// `pxr/usd/sdf/fileIO_Common.h`).
    pub varying: bool,
    /// Targets (the `targetPaths` field): a list op of absolute prim or
    /// property paths. `None` writes a bare declaration (`rel name`, no
    /// targets authored); an explicit empty list writes `rel name = None`,
    /// which blocks weaker opinions.
    pub targets: Option<ListOp<String>>,
    /// The legacy `default` path (`rel name.default = <path>`), as
    /// authored; written after the targets, as `Sdf_WriteRelationship`
    /// writes it (`pxr/usd/sdf/fileIO_Common.h`).
    pub default: Option<String>,
    /// Relationship metadata (e.g. `bindMaterialAs`), in authored order;
    /// written sorted by name.
    pub metadata: Vec<Metadatum>,
}

impl Relationship {
    /// Creates a non-custom relationship with one explicit target.
    pub fn new(name: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            custom: false,
            varying: false,
            targets: Some(ListOp::explicit(alloc::vec![target.into()])),
            default: None,
            metadata: Vec::new(),
        }
    }

    /// Marks the relationship `custom`.
    #[must_use]
    pub fn custom(mut self) -> Self {
        self.custom = true;
        self
    }

    fn validate(&self, path: &str) -> Result<(), WriteError> {
        validate_targets(self.targets.as_ref(), path)?;
        if let Some(default) = &self.default
            && default
                .chars()
                .any(|c| matches!(c, '<' | '>' | '\n' | '\r'))
        {
            return Err(WriteError::InvalidArcPath {
                path: path.into(),
                target: default.clone(),
            });
        }
        validate_metadata(&self.metadata, &mut Vec::new(), path)
    }
}

/// A time offset and scale (`SdfLayerOffset`) on a sublayer, reference or
/// payload: time `t` in the included layer is time `t * scale + offset` in
/// the including one. Both must be finite.
///
/// Written as `(offset = 10; scale = 2)` after the asset, leaving out an
/// identity part, as OpenUSD writes it
/// (`Sdf_FileIOUtility::WriteLayerOffset`).
///
/// Spec: AOUSD Core §12.3.2.1 (layer offsets).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerOffset {
    /// Time offset, in time codes.
    pub offset: f64,
    /// Time scale.
    pub scale: f64,
}

impl LayerOffset {
    /// The identity: no offset, unit scale.
    pub const IDENTITY: Self = Self {
        offset: 0.0,
        scale: 1.0,
    };

    /// Whether the offset is the identity to within 1e-6 in each part, as
    /// `SdfLayerOffset::operator==` compares (`pxr/usd/sdf/layerOffset.cpp`):
    /// such an offset is not written.
    #[must_use]
    pub fn is_identity(self) -> bool {
        const EPSILON: f64 = 1e-6;
        (self.offset - Self::IDENTITY.offset).abs() < EPSILON
            && (self.scale - Self::IDENTITY.scale).abs() < EPSILON
    }
}

impl Default for LayerOffset {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// A layer relocate (`relocates = { </From>: </To> }`): opinions authored
/// for the prim at `source` compose at `target` instead.
///
/// Spec: AOUSD Core §7.6.1.2.4 (`layerRelocates`), §16.2.18.5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relocate {
    /// The absolute prim path whose opinions move.
    pub source: String,
    /// The absolute prim path they move to, or `None` (written `<>`) to
    /// remove the source prim from namespace.
    pub target: Option<String>,
}

impl Relocate {
    /// A relocate of `source` to `target`, or of `source` out of namespace
    /// when `target` is `None`.
    pub fn new(source: impl Into<String>, target: Option<String>) -> Self {
        Self {
            source: source.into(),
            target,
        }
    }
}

/// A sublayer: the asset path as authored, not a resolved location, and
/// its layer offset.
///
/// Spec: AOUSD Core §10.3.1 (sublayers).
#[derive(Clone, Debug, PartialEq)]
pub struct SubLayer {
    /// The asset path, as authored; not empty, and without `@` or line
    /// breaks.
    pub asset_path: String,
    /// The sublayer's layer offset.
    pub offset: LayerOffset,
}

/// A reference or payload arc, as authored (`SdfReference`, `SdfPayload`).
///
/// Written `@asset@<prim path> (offset = ...; scale = ...)`: an internal
/// arc (no asset) is `<prim path>`, and one that targets the `defaultPrim`
/// has no prim path, `<>` for an internal arc.
///
/// Spec: AOUSD Core §10.3.2.1 (references), §10.3.2.2 (payloads).
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    /// Authored reference custom data. Payload arcs require an empty dictionary.
    pub custom_data: Vec<(String, Value)>,
    /// The asset path, as authored (never a resolved location); `None` for
    /// an internal arc into this layer. When set it is not empty, and has
    /// no `@` or line breaks.
    pub asset_path: Option<String>,
    /// The absolute prim path the arc targets; `None` targets the
    /// `defaultPrim` of the asset (of this layer, for an internal arc).
    pub prim_path: Option<String>,
    /// The arc's layer offset.
    pub offset: LayerOffset,
}

impl Reference {
    /// Whether the arc is written in brackets even alone: a reference with
    /// custom data (`SingleItemRequiresBrackets`).
    fn bracketed(&self) -> bool {
        !self.custom_data.is_empty()
    }
}

/// A `key = value` metadata entry on a layer, prim or attribute.
///
/// Spec: AOUSD Core §7.4 (metadata fields), §16.2.15 (common metadata).
#[derive(Clone, Debug, PartialEq)]
pub struct Metadatum {
    /// Metadata field name; must be a plain identifier.
    pub key: String,
    /// Field value. Tokens and strings are both written quoted, as USDA
    /// metadata syntax requires. A list op ([`Value::TokenListOp`] and its
    /// string and integer siblings) is written as one statement per
    /// operation (`prepend key = [...]`); it is accepted on prims,
    /// attributes and relationships, not in layer metadata. Inside a
    /// dictionary only a crate file holds one
    /// ([`WriteError::DictionaryListOp`]). The `comment` field takes a string or token and is
    /// written as USDA spells it, a bare quoted string.
    pub value: Value,
}

impl Metadatum {
    /// Creates a metadata entry.
    pub fn new(key: impl Into<String>, value: Value) -> Self {
        Self {
            key: key.into(),
            value,
        }
    }
}

/// An authored value.
///
/// Numeric element types are explicit so the declared attribute type can be
/// checked against the value (§6.5.1, type and alias agreement). Arrays of
/// small vectors are stored packed for large mesh buffers, and numeric
/// arrays are [`SharedVec`]s: cloning a value shares its buffer, and a
/// document lowered from a layer ([`crate::usda::save::usdc_document`]) shares
/// the layer's buffers rather than copying them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// `bool`.
    Bool(bool),
    /// `uchar`.
    UChar(u8),
    /// `int`.
    Int(i32),
    /// `uint`.
    UInt(u32),
    /// `int64`.
    Int64(i64),
    /// `uint64`.
    UInt64(u64),
    /// `half`, as its IEEE 754 binary16 bit pattern.
    Half(u16),
    /// `float`.
    Float(f32),
    /// `double` (also accepted for `timecode`).
    Double(f64),
    /// `timecode`: a time, written like a `double`. An attribute declared
    /// `timecode` may hold a [`Self::Double`] too; a dictionary entry needs
    /// this to be typed `timecode`.
    TimeCode(f64),
    /// `duration`: a length of time in time codes (`GfDuration`, OpenUSD
    /// 26.11), written like a [`Self::TimeCode`]. An attribute declared
    /// `duration` may hold a [`Self::Double`] too.
    Duration(f64),
    /// `string`.
    String(String),
    /// `token`.
    Token(String),
    /// `asset`; the path may not contain `@` or line breaks.
    Asset(String),
    /// Authored `SdfPathExpression` text, preserved without resolving references.
    PathExpression(String),
    /// Array of authored `SdfPathExpression` texts.
    PathExpressionArray(Vec<String>),
    /// A value kept as the text OpenUSD's USDA parser recorded for it
    /// (`SdfUnregisteredValue`), written as that text
    /// ([`layerstack::Value::Unregistered`]).
    Unregistered(String),
    /// A list op of metadata no schema registers, its items text written
    /// as it is (`SdfUnregisteredValueListOp`,
    /// [`layerstack::FieldValue::UnregisteredListOp`]).
    UnregisteredListOp(ListOp<String>),
    /// A native sparse array edit. `element` is the scalar type descriptor;
    /// its value is ignored. Instructions retain their authored order and
    /// operate over weaker arrays rather than storing an evaluated result.
    /// OpenUSD: `VtArrayEdit<T>`; sparse-array-edits proposal.
    ArrayEdit {
        /// Scalar descriptor, such as `Int(0)` or `Float3([0.0; 3])`.
        element: Box<Self>,
        /// Portable edit program; every literal must match `element`.
        instructions: Vec<Instruction<Self>>,
    },
    /// `float2` and its semantic aliases (e.g. `texCoord2f`).
    Float2([f32; 2]),
    /// `float3` and its semantic aliases (e.g. `point3f`, `color3f`).
    Float3([f32; 3]),
    /// `float4` and its semantic aliases (e.g. `color4f`).
    Float4([f32; 4]),
    /// `double2` and its semantic aliases.
    Double2([f64; 2]),
    /// `double3` and its semantic aliases.
    Double3([f64; 3]),
    /// `double4` and its semantic aliases.
    Double4([f64; 4]),
    /// `int2`.
    Int2([i32; 2]),
    /// `int3`.
    Int3([i32; 3]),
    /// `int4`.
    Int4([i32; 4]),
    /// `half2` and its semantic aliases, as binary16 bit patterns.
    Half2([u16; 2]),
    /// `half3` and its semantic aliases (e.g. `color3h`), as binary16 bit
    /// patterns.
    Half3([u16; 3]),
    /// `half4` and its semantic aliases, as binary16 bit patterns.
    Half4([u16; 4]),
    /// `quath`: one quaternion stored as [`Self::QuathArray`] stores each.
    Quath([u16; 4]),
    /// `quatf`: stored `[i, j, k, r]` and written `(r, i, j, k)`, like
    /// [`Self::QuathArray`].
    Quatf([f32; 4]),
    /// `quatd`: stored `[i, j, k, r]` and written `(r, i, j, k)`, like
    /// [`Self::QuathArray`].
    Quatd([f64; 4]),
    /// `matrix2d`, row-major.
    Matrix2d([[f64; 2]; 2]),
    /// `matrix3d`, row-major.
    Matrix3d([[f64; 3]; 3]),
    /// `matrix4d` (or `frame4d`), row-major with the translation in the
    /// last row, as USD authors it (row vectors, §6.3).
    Matrix4d([[f64; 4]; 4]),
    /// `bool[]`.
    BoolArray(SharedVec<bool>),
    /// `uchar[]`.
    UCharArray(SharedVec<u8>),
    /// `int[]`.
    IntArray(SharedVec<i32>),
    /// `uint[]`.
    UIntArray(SharedVec<u32>),
    /// `int64[]`.
    Int64Array(SharedVec<i64>),
    /// `uint64[]`.
    UInt64Array(SharedVec<u64>),
    /// `half[]`, as binary16 bit patterns.
    HalfArray(SharedVec<u16>),
    /// `float[]`.
    FloatArray(SharedVec<f32>),
    /// `double[]`.
    DoubleArray(SharedVec<f64>),
    /// `timecode[]`, as [`Self::TimeCode`] is to [`Self::Double`].
    TimeCodeArray(SharedVec<f64>),
    /// `duration[]`, as [`Self::Duration`] is to [`Self::Double`].
    DurationArray(SharedVec<f64>),
    /// `string[]`.
    StringArray(Vec<String>),
    /// `token[]`.
    TokenArray(Vec<String>),
    /// `asset[]`.
    AssetArray(Vec<String>),
    /// `float2[]` and aliases (e.g. `texCoord2f[]`).
    Float2Array(SharedVec<[f32; 2]>),
    /// `float3[]` and aliases (e.g. `point3f[]`, `normal3f[]`).
    Float3Array(SharedVec<[f32; 3]>),
    /// `float4[]` and aliases.
    Float4Array(SharedVec<[f32; 4]>),
    /// `double2[]` and aliases.
    Double2Array(SharedVec<[f64; 2]>),
    /// `double3[]` and aliases.
    Double3Array(SharedVec<[f64; 3]>),
    /// `double4[]` and aliases.
    Double4Array(SharedVec<[f64; 4]>),
    /// `int2[]`.
    Int2Array(SharedVec<[i32; 2]>),
    /// `int3[]`.
    Int3Array(SharedVec<[i32; 3]>),
    /// `int4[]`.
    Int4Array(SharedVec<[i32; 4]>),
    /// `half2[]` and aliases.
    Half2Array(SharedVec<[u16; 2]>),
    /// `half3[]` and aliases.
    Half3Array(SharedVec<[u16; 3]>),
    /// `half4[]` and aliases.
    Half4Array(SharedVec<[u16; 4]>),
    /// `quath[]`: half-precision quaternions as IEEE 754 binary16 bits, each
    /// stored `[i, j, k, r]` (imaginary part first, real part last), the
    /// memory order of OpenUSD's `GfQuath`. USDA writes each one real part
    /// first, `(r, i, j, k)`, as OpenUSD does.
    ///
    /// Spec: AOUSD Core §6.3 (`quath`, dimensioned types).
    QuathArray(SharedVec<[u16; 4]>),
    /// `quatf[]`, each as [`Self::Quatf`] stores it.
    QuatfArray(SharedVec<[f32; 4]>),
    /// `quatd[]`, each as [`Self::Quatd`] stores it.
    QuatdArray(SharedVec<[f64; 4]>),
    /// `matrix2d[]`.
    Matrix2dArray(Vec<[[f64; 2]; 2]>),
    /// `matrix3d[]`.
    Matrix3dArray(Vec<[[f64; 3]; 3]>),
    /// `matrix4d[]` (or `frame4d[]`).
    Matrix4dArray(Vec<[[f64; 4]; 4]>),
    /// A dictionary: string keys to values, written by key in byte order
    /// with each entry's canonical type name (§6.6.2), as OpenUSD keeps a
    /// `VtDictionary`.
    ///
    /// Dictionaries are *metadata* values (e.g. `customData`). They are not
    /// an attribute value type in USD (`Sdf` registers no `dictionary`
    /// attribute type), so an [`Attribute`] cannot hold or declare one.
    Dictionary(Vec<(String, Self)>),
    /// A token list operation (`SdfTokenListOp`), such as the `apiSchemas`
    /// prim metadata. Like [`Self::Dictionary`] it is a metadata value only;
    /// see [`ListOp`] for how it is written.
    ///
    /// Spec: AOUSD Core §6.6.3 (list operations), §16.2.14 (list-op
    /// syntax).
    TokenListOp(ListOp<String>),
    /// A string list operation (`SdfStringListOp`), such as `clipSets`;
    /// written like [`Self::TokenListOp`].
    StringListOp(ListOp<String>),
    /// An `int` list operation (`SdfIntListOp`).
    IntListOp(ListOp<i32>),
    /// A `uint` list operation (`SdfUIntListOp`).
    UIntListOp(ListOp<u32>),
    /// An `int64` list operation (`SdfInt64ListOp`), such as
    /// `PointInstancer`'s `inactiveIds`.
    Int64ListOp(ListOp<i64>),
    /// A `uint64` list operation (`SdfUInt64ListOp`).
    UInt64ListOp(ListOp<u64>),
    /// A value block (`None`, `SdfValueBlock`): valid only as an
    /// [`Attribute`] default, of any declared type, where it blocks weaker
    /// opinions.
    ///
    /// Spec: AOUSD Core §12.3 (value blocking).
    Block,
    /// A default-time animation block (`SdfAnimationBlock`).
    AnimationBlock,
}

/// Whether `op` is one USDA can write: an explicit list with no edits, or
/// edits without an explicit list.
fn list_op_is_valid<T>(op: &ListOp<T>) -> bool {
    let edits = !(op.delete.is_empty()
        && op.add.is_empty()
        && op.prepend.is_empty()
        && op.append.is_empty()
        && op.reorder.is_empty());
    if op.explicit.is_some() { !edits } else { edits }
}

// ── Validation helpers ──────────────────────────────────────────────────

/// Whether `name` is a USD identifier, as prim names must be:
/// `([XID_Start] / '_') [XID_Continue]*` — §7.3.3 (`PrimName`), with the
/// Unicode XID tables the lexer also uses, so written names always re-parse
/// here and in OpenUSD (`pxr/usd/sdf/path.cpp`, `_IsValidIdentifier`).
pub fn is_identifier(name: &str) -> bool {
    layerstack::ident::is_identifier(name)
}

// PrimTypeName (AOUSD Core §16.2, OpenUSD textFileFormatParser.h).
fn is_prim_type(name: &str) -> bool {
    name.split('.').all(is_identifier)
}

/// Whether `name` is a variant name: identifier characters, `|` and `-`,
/// after an optional leading `.` (so `.` itself is one) — OpenUSD's
/// `VariantName` path grammar (`pxr/usd/sdf/pathParser.h`), less the empty
/// name, which names a variant set rather than a variant.
fn is_variant_name(name: &str) -> bool {
    !name.is_empty() && is_variant_identifier(name)
}

/// Whether `selection` is a variant selection OpenUSD reads: a variable
/// expression, which composition evaluates (`SdfVariableExpression`, AOUSD
/// Core §10.3.2.5), or text of OpenUSD's `VariantName` path grammar, which
/// may be empty or a lone `.` (`SdfSchemaBase::IsValidVariantSelection`,
/// `pxr/usd/sdf/schema.cpp`, which the text parser applies to `variants`).
#[must_use]
pub fn is_variant_selection(selection: &str) -> bool {
    layerstack::variable_expression::is_expression(selection) || is_variant_identifier(selection)
}

/// Whether `name` is text of OpenUSD's `VariantName` path grammar
/// (`pxr/usd/sdf/pathParser.h`): identifier characters, `|` and `-`, after
/// an optional leading `.`, and possibly empty, as
/// `SdfSchemaBase::IsValidVariantIdentifier` accepts it.
pub(crate) fn is_variant_identifier(name: &str) -> bool {
    name.strip_prefix('.')
        .unwrap_or(name)
        .chars()
        .all(|c| crate::usda::ident::is_continue(c) || c == '|' || c == '-')
}

/// Colon-joined identifiers — §7.3.3 (`PropertyName`).
fn is_property_name(name: &str) -> bool {
    name.split(':').all(is_identifier)
}

/// An absolute path to a prim (`/A/B`) or, after one `.`, to a property of
/// it (`/A/B.ns:prop`) — the target forms USDA relationships and
/// connections use (§16.2.9; §16.2.16.9 excludes variant selections from
/// targets). A connection may name a prim as a relationship may, as
/// OpenUSD reads and writes it (`SdfSchema::IsValidAttributeConnectionPath`).
/// A path below a property (a relational attribute `/A.b[/C].d`, a mapper
/// `/A.b.mapper[/C]`, a target path `/A.b[/C]`, a mapper argument or an
/// expression) may be either, absolute, though a bracketed path may be
/// relative as OpenUSD keeps one that `SdfPath::MakeAbsolutePath` leaves
/// (`</A.b[C].d.mapper[/A/E]>`). Relative paths and variant selections in
/// the prim part are not produced by this writer.
///
/// Only a relational attribute and, as a target, a mapper read back:
/// OpenUSD's parser and its authoring refuse the others
/// (`SdfSchemaBase::IsValidRelationshipTargetPath` and
/// `IsValidAttributeConnectionPath`, `pxr/usd/sdf/schema.cpp`). A crate
/// file holds any of them as any other path, though, and OpenUSD's text
/// writer writes what it reads from there as it is
/// (`Sdf_WriteConnectionList`, `pxr/usd/sdf/fileIO_Common.h`), so this
/// writer writes them too.
fn validate_target(target: &str, path: &str) -> Result<(), WriteError> {
    let invalid = || WriteError::InvalidTargetPath {
        path: path.into(),
        target: target.into(),
    };
    // A path below a property: absolute, of the path grammar, and with no
    // variant selection in its prim part.
    if target.contains('[') || target.matches('.').nth(1).is_some() {
        if !crate::usda::lower::is_path_text(target)
            || !target.starts_with('/')
            || crate::usda::lower::has_prim_variant_selection(target)
        {
            return Err(invalid());
        }
        let Some((prim, _, _)) = crate::usda::lower::split_property_tail(target) else {
            return Err(invalid());
        };
        let prim_ok = prim
            .strip_prefix('/')
            .is_some_and(|rest| rest.split('/').all(is_identifier));
        return if prim_ok { Ok(()) } else { Err(invalid()) };
    }
    let (prim, prop) = match target.split_once('.') {
        Some((prim, prop)) => (prim, Some(prop)),
        None => (target, None),
    };
    let prim_ok = prim
        .strip_prefix('/')
        .is_some_and(|rest| rest.split('/').all(is_identifier));
    let prop_ok = prop.is_none_or(is_property_name);
    if prim_ok && prop_ok {
        Ok(())
    } else {
        Err(invalid())
    }
}

/// An asset path the writers can quote: not empty and without control
/// characters (`_ValidateAssetPathString`, `pxr/usd/sdf/assetPath.cpp`).
/// One holding `@` is written between `@@@` delimiters ([`Writer::asset`]).
fn validate_asset_path(asset: &str, path: &str) -> Result<(), WriteError> {
    if asset.is_empty() || asset.chars().any(char::is_control) {
        return Err(WriteError::InvalidAssetPath {
            path: path.into(),
            asset_path: asset.into(),
        });
    }
    Ok(())
}

/// An arc's prim path: `/A/B`, absolute prim names only (no property,
/// variant selection or relative path).
fn validate_prim_path(target: &str, path: &str) -> Result<(), WriteError> {
    let ok = target
        .strip_prefix('/')
        .is_some_and(|rest| rest.split('/').all(is_identifier));
    if ok {
        Ok(())
    } else {
        Err(WriteError::InvalidArcPath {
            path: path.into(),
            target: target.into(),
        })
    }
}

fn validate_layer_offset(offset: LayerOffset, path: &str) -> Result<(), WriteError> {
    if offset.offset.is_finite() && offset.scale.is_finite() {
        Ok(())
    } else {
        Err(WriteError::InvalidLayerOffset { path: path.into() })
    }
}

/// An arc list op is well formed (see [`ListOp`]) and no list repeats an
/// item: OpenUSD refuses to open a layer whose arc field lists one item
/// twice in the same operation ("Duplicate items exist for field"). The
/// same item may appear in different operations, such as a `delete` and a
/// `prepend`. Arcs compare as a whole: asset path, prim path and layer
/// offset.
///
/// Spec: AOUSD Core §6.6.3 (list operations).
fn validate_arc_list<T: PartialEq>(
    op: &ListOp<T>,
    path: &str,
    key: &str,
) -> Result<(), WriteError> {
    let repeats = |items: &[T]| {
        items
            .iter()
            .enumerate()
            .any(|(i, item)| items[..i].contains(item))
    };
    let lists = [
        op.explicit.as_deref().unwrap_or(&[]),
        &op.delete,
        &op.add,
        &op.prepend,
        &op.append,
        &op.reorder,
    ];
    if list_op_is_valid(op) && !lists.into_iter().any(repeats) {
        Ok(())
    } else {
        Err(WriteError::InvalidListOp {
            path: alloc::format!("{path}#{key}"),
        })
    }
}

/// Validates a connection or target list op: well formed (see
/// [`ListOp`]), with every path a valid target.
fn validate_targets(targets: Option<&ListOp<String>>, path: &str) -> Result<(), WriteError> {
    let Some(op) = targets else {
        return Ok(());
    };
    // A list with no edits is a field an edit emptied, written with no
    // statements, as OpenUSD writes the target list op a namespace edit
    // emptied (`SdfListOp::ModifyOperations`).
    if !list_op_is_valid(op) && *op != ListOp::default() {
        return Err(WriteError::InvalidListOp { path: path.into() });
    }
    for target in op.items() {
        validate_target(target, path)?;
    }
    Ok(())
}

/// Validates the names of a `reorder` statement: each a valid name, none
/// repeated.
fn validate_order(
    order: Option<&[String]>,
    path: &str,
    valid: fn(&str) -> bool,
) -> Result<(), WriteError> {
    let mut seen: Vec<&str> = Vec::new();
    for name in order.into_iter().flatten() {
        if !valid(name) {
            return Err(WriteError::InvalidName {
                path: path.into(),
                name: name.clone(),
            });
        }
        if seen.contains(&name.as_str()) {
            return Err(WriteError::Duplicate {
                path: alloc::format!("{path}#{name}"),
            });
        }
        seen.push(name);
    }
    Ok(())
}

/// Metadata keys with dedicated USDA syntax that a quoted `key = value`
/// statement cannot express (OpenUSD `pxr/usd/sdf/textFileFormat.peg`):
/// composition arcs, sublayers and variant fields (written from their own
/// members) and relocates. `permission`, `symmetryFunction` and
/// `displayUnit` are written bare ([`is_bare_metadata`]), and the
/// substitution maps as string maps ([`is_string_map`]).
const RESERVED_METADATA: &[&str] = &[
    "references",
    "payload",
    "inherits",
    "specializes",
    "variants",
    "variantSets",
    "subLayers",
    "relocates",
];

/// Whether `value` is a dictionary of strings, all a substitution map
/// (`prefixSubstitutions`, `suffixSubstitutions`) holds: USDA writes one
/// as `"key": "value"` items, which hold nothing else
/// (`StringDictionaryItem`, `pxr/usd/sdf/textFileFormatParser.h`).
fn is_string_map(value: &Value) -> bool {
    matches!(value, Value::Dictionary(entries)
        if entries.iter().all(|(_, v)| matches!(v, Value::String(_) | Value::Token(_))))
}

/// Whether USDA spells the metadata `key` with a bare identifier rather
/// than a value: `permission = private`, `symmetryFunction = Ns::mirror`
/// (or nothing, `symmetryFunction = `) and `displayUnit = mm`.
///
/// OpenUSD: `PermissionMetadata`, `SymmetryFunctionMetadata` and
/// `DisplayUnitMetadata` (`pxr/usd/sdf/textFileFormatParser.h`), written
/// by `Sdf_WritePrim` and its siblings (`pxr/usd/sdf/fileIO_Common.h`).
fn is_bare_metadata(key: &str) -> bool {
    matches!(key, "permission" | "symmetryFunction" | "displayUnit")
}

/// The identifier a bare-spelled metadatum ([`is_bare_metadata`]) writes,
/// or `None` when its value is not one that spelling can hold: a
/// permission of [`PERMISSIONS`], a `displayUnit` that is an identifier,
/// and a `symmetryFunction` that is empty or identifiers joined by `::`.
fn bare_identifier(entry: &Metadatum) -> Option<&str> {
    let (Value::Token(text) | Value::String(text)) = &entry.value else {
        return None;
    };
    let text = text.as_str();
    let fits = match entry.key.as_str() {
        "permission" => PERMISSIONS.contains(&text),
        "displayUnit" => is_identifier(text),
        "symmetryFunction" => text.is_empty() || text.split("::").all(is_identifier),
        _ => false,
    };
    fits.then_some(text)
}

/// The values of the `permission` field (`SdfPermission`), which USDA
/// writes as a bare identifier: `permission = private`.
///
/// Spec: AOUSD Core §7.6.2 and §7.6.3 (the prim and property `permission`
/// fields), §16.2.19 (`PermissionMetadata`, legacy content).
pub const PERMISSIONS: &[&str] = &["public", "private"];

/// Rejects binary descriptions USDA cannot preserve in the root prims
/// `prims` and every spec below them: per-knot curve types and
/// sparse-edit kinds distinct from their declaration.
fn validate_text_prims(prims: &[Prim]) -> Result<(), WriteError> {
    walk(prims, VariantOrder::Authored, |step, path, _| match step {
        Step::Prim { prim: body, .. } | Step::Variant { variant: body, .. } => {
            validate_text_body(body, path)
        }
        Step::Set { .. } | Step::LeavePrim | Step::LeaveSet | Step::LeaveVariant => Ok(()),
    })
}

/// [`validate_text_prims`] for one prim spec or variant's prim spec at
/// `path`, apart from its child prims and variant sets.
pub(crate) fn validate_text_body(body: &Prim, path: &str) -> Result<(), WriteError> {
    text_metadata(&body.metadata, path)?;
    for arc in body
        .references
        .iter()
        .chain(&body.payloads)
        .flat_map(ListOp::items)
    {
        if !arc.custom_data.is_empty() {
            text_dictionary(&arc.custom_data, &alloc::format!("{path}#references"), "")?;
        }
    }
    for property in &body.properties {
        let (name, metadata) = match property {
            Property::Attribute(attribute) => (&attribute.name, &attribute.metadata),
            Property::Relationship(relationship) => (&relationship.name, &relationship.metadata),
        };
        if !metadata.is_empty() {
            text_metadata(metadata, &[path, ".", name].concat())?;
        }
        if let Property::Attribute(attribute) = property {
            for (_, entries) in &attribute.spline_custom_data {
                text_dictionary(entries, &alloc::format!("{path}.{name}#spline"), "")?;
            }
        }
    }
    if body
        .variant_set_names
        .as_ref()
        .and_then(|op| op.explicit.as_ref())
        .is_some_and(Vec::is_empty)
    {
        return Err(WriteError::EmptyExplicitVariantSets {
            path: String::from(path),
        });
    }
    for property in &body.properties {
        let Property::Attribute(attribute) = property else {
            continue;
        };
        let location = || [path, ".", &attribute.name].concat();
        if let Some(spline) = attribute.spline.as_deref()
            && spline
                .knots
                .iter()
                .any(|knot| knot.curve_type != spline.default_curve_type)
        {
            return Err(WriteError::KnotCurveType { path: location() });
        }
        if let Some(spline) = attribute.spline.as_deref() {
            let mut recomputed = spline.clone();
            crate::usda::spline_text::apply_auto_ease(&mut recomputed);
            if spline.knots.iter().zip(&recomputed.knots).any(|(a, b)| {
                (a.pre_tan_algorithm == layerstack::spline::TangentAlgorithm::AutoEase
                    && (a.pre_tan_width.to_bits() != b.pre_tan_width.to_bits()
                        || a.pre_tan_slope.to_bits() != b.pre_tan_slope.to_bits()))
                    || (a.post_tan_algorithm == layerstack::spline::TangentAlgorithm::AutoEase
                        && (a.post_tan_width.to_bits() != b.post_tan_width.to_bits()
                            || a.post_tan_slope.to_bits() != b.post_tan_slope.to_bits()))
            }) {
                return Err(WriteError::StaleAutoEaseTangent { path: location() });
            }
        }

        for value in attribute.value.iter().chain(
            attribute
                .time_samples
                .iter()
                .flatten()
                .map(|(_, value)| value),
        ) {
            // Native VtArrayEdit keeps its own storage kind. USDA derives
            // that kind from the declaration (textFileFormatParser.h), so
            // double/timecode shape compatibility alone would change retiming.
            if let Value::ArrayEdit { element, .. } = value
                && matches!(&**element, Value::Double(_) | Value::TimeCode(_))
                && (attribute.type_name == "timecode[]") != matches!(&**element, Value::TimeCode(_))
            {
                return Err(WriteError::TypeMismatch {
                    path: location(),
                    type_name: attribute.type_name.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Refuses a dictionary entry holding a list op in `metadata`, the
/// metadata of the object at `path`: see [`WriteError::DictionaryListOp`].
pub(crate) fn text_metadata(metadata: &[Metadatum], path: &str) -> Result<(), WriteError> {
    for entry in metadata {
        if let Value::Dictionary(entries) = &entry.value {
            text_dictionary(entries, &alloc::format!("{path}#{}", entry.key), "")?;
        }
    }
    Ok(())
}

/// Refuses an entry of `entries`, or of a dictionary they hold, that holds
/// a list op, naming its key path below `prefix` (`d/x`).
fn text_dictionary(
    entries: &[(String, Value)],
    path: &str,
    prefix: &str,
) -> Result<(), WriteError> {
    for (key, value) in entries {
        let key = if prefix.is_empty() {
            key.clone()
        } else {
            alloc::format!("{prefix}/{key}")
        };
        match value {
            Value::Dictionary(nested) => text_dictionary(nested, path, &key)?,
            Value::TokenListOp(_)
            | Value::StringListOp(_)
            | Value::IntListOp(_)
            | Value::UIntListOp(_)
            | Value::Int64ListOp(_)
            | Value::UInt64ListOp(_)
            | Value::UnregisteredListOp(_) => {
                return Err(WriteError::DictionaryListOp {
                    path: String::from(path),
                    key,
                });
            }
            _ => {}
        }
    }
    Ok(())
}

/// Validates metadata keys and values. A list op is a statement of the
/// metadata of a layer, prim or property (OpenUSD writes one for metadata
/// authored so, `Sdf_FileIOUtility::WriteListOp`), not a value.
fn validate_metadata<'a>(
    entries: &'a [Metadatum],
    seen: &mut Vec<&'a str>,
    path: &str,
) -> Result<(), WriteError> {
    for entry in entries {
        if matches!(entry.value, Value::Block | Value::AnimationBlock) {
            return Err(WriteError::MisplacedBlock {
                path: alloc::format!("{path}#{}", entry.key),
            });
        }
        if entry.value.list_op_is_valid() == Some(false) {
            return Err(WriteError::InvalidListOp {
                path: alloc::format!("{path}#{}", entry.key),
            });
        }
        if !is_identifier(&entry.key) {
            return Err(WriteError::InvalidName {
                path: path.into(),
                name: entry.key.clone(),
            });
        }
        let substitutions = matches!(
            entry.key.as_str(),
            "prefixSubstitutions" | "suffixSubstitutions"
        );
        if RESERVED_METADATA.contains(&entry.key.as_str())
            || (is_bare_metadata(&entry.key) && bare_identifier(entry).is_none())
            || (substitutions && !is_string_map(&entry.value))
        {
            return Err(WriteError::ReservedMetadata {
                path: path.into(),
                key: entry.key.clone(),
            });
        }
        if entry.key == "comment" && !matches!(entry.value, Value::String(_) | Value::Token(_)) {
            return Err(WriteError::CommentNotText { path: path.into() });
        }
        if seen.contains(&entry.key.as_str()) {
            return Err(WriteError::Duplicate {
                path: alloc::format!("{path}#{}", entry.key),
            });
        }
        seen.push(&entry.key);
        validate_value(&entry.value, path)?;
    }
    Ok(())
}

fn validate_value(value: &Value, path: &str) -> Result<(), WriteError> {
    // OpenUSD's `SdfAssetPath` refuses control characters.
    let bad_asset = |asset: &String| {
        asset
            .chars()
            .any(char::is_control)
            .then(|| WriteError::InvalidAssetPath {
                path: path.into(),
                asset_path: asset.clone(),
            })
    };
    // USD strings cannot carry NUL: OpenUSD truncates at it, silently
    // dropping the rest of the value.
    let bad_text = |text: &String| {
        text.contains('\0')
            .then(|| WriteError::NulInString { path: path.into() })
    };
    match value {
        Value::String(text) | Value::Token(text) | Value::PathExpression(text) => {
            bad_text(text).map_or(Ok(()), Err)
        }
        Value::StringArray(texts)
        | Value::TokenArray(texts)
        | Value::PathExpressionArray(texts) => texts.iter().find_map(bad_text).map_or(Ok(()), Err),
        Value::ArrayEdit {
            element,
            instructions,
        } => {
            let shape = element
                .shape()
                .filter(|shape| {
                    !shape.array && !matches!(shape.elem, Elem::Dictionary | Elem::ListOp)
                })
                .ok_or_else(|| WriteError::TypeMismatch {
                    path: path.into(),
                    type_name: "array edit".into(),
                })?;
            let literal = |value: &Value| {
                if value.shape() != Some(shape) {
                    return Err(WriteError::TypeMismatch {
                        path: path.into(),
                        type_name: element.canonical_type_name().into(),
                    });
                }
                validate_value(value, path)
            };
            for op in instructions {
                match op {
                    Instruction::Write {
                        src: Operand::Literal(value),
                        ..
                    }
                    | Instruction::Insert {
                        src: Operand::Literal(value),
                        ..
                    }
                    | Instruction::MinSizeFill { fill: value, .. }
                    | Instruction::ResizeFill { fill: value, .. } => literal(value)?,
                    _ => {}
                }
            }
            Ok(())
        }
        Value::Asset(asset) => bad_asset(asset).map_or(Ok(()), Err),
        Value::AssetArray(assets) => assets.iter().find_map(bad_asset).map_or(Ok(()), Err),
        Value::Dictionary(entries) => {
            for (key, v) in entries {
                if let Some(error) = bad_text(key) {
                    return Err(error);
                }
                // An entry may hold a list op, as a `VtDictionary` entry
                // may; the text writer refuses it ([`Document::validate_text`]).
                if v.list_op_is_valid() == Some(false) {
                    return Err(WriteError::InvalidListOp {
                        path: alloc::format!("{path}#{key}"),
                    });
                }
                if matches!(v, Value::Block | Value::AnimationBlock) {
                    return Err(WriteError::MisplacedBlock {
                        path: alloc::format!("{path}#{key}"),
                    });
                }
                validate_value(v, path)?;
            }
            Ok(())
        }
        Value::TokenListOp(op) | Value::StringListOp(op) => {
            op.items().find_map(bad_text).map_or(Ok(()), Err)
        }
        _ => Ok(()),
    }
}

// ── Type table ──────────────────────────────────────────────────────────

/// Element storage of a value type, for type/value agreement checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Elem {
    Bool,
    UChar,
    Int,
    UInt,
    Int64,
    UInt64,
    Half,
    Float,
    Double,
    String,
    Token,
    Asset,
    PathExpression,
    /// A half-precision quaternion (`quath`).
    Quath,
    /// A single-precision quaternion (`quatf`).
    Quatf,
    /// A double-precision quaternion (`quatd`).
    Quatd,
    /// A square `double` matrix; the arity is its dimension.
    Matrix,
    Dictionary,
    ListOp,
    /// `opaque` and `group`: types that hold no value, only a declaration.
    Valueless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    elem: Elem,
    arity: u8,
    array: bool,
}

/// Maps a USD attribute value type name to its storage shape, through the
/// value type table ([`ValueType::parse`]): a registered type, optionally
/// with `[]`. A role shares its storage type's shape (`color3f` is a
/// `float3`). `opaque` and `group` hold no value (`SdfOpaqueValue`), so they
/// are declarations only and have no array form. `dictionary` is metadata
/// only, never an attribute type.
///
/// Spec: AOUSD Core §6.2 (scalar types), §6.3 (dimensioned types), §6.5
/// (semantic roles).
fn parse_type_name(type_name: &str) -> Option<Shape> {
    let (ty, array) = ValueType::parse(type_name)?;
    let (elem, arity) = match ty.storage() {
        ValueType::Bool => (Elem::Bool, 1),
        ValueType::UChar => (Elem::UChar, 1),
        ValueType::Int => (Elem::Int, 1),
        ValueType::UInt => (Elem::UInt, 1),
        ValueType::Int64 => (Elem::Int64, 1),
        ValueType::UInt64 => (Elem::UInt64, 1),
        ValueType::Half => (Elem::Half, 1),
        ValueType::Float => (Elem::Float, 1),
        ValueType::Double | ValueType::TimeCode | ValueType::Duration => (Elem::Double, 1),
        ValueType::String => (Elem::String, 1),
        ValueType::Token => (Elem::Token, 1),
        ValueType::Asset => (Elem::Asset, 1),
        ValueType::PathExpression => (Elem::PathExpression, 1),
        ValueType::Int2 => (Elem::Int, 2),
        ValueType::Int3 => (Elem::Int, 3),
        ValueType::Int4 => (Elem::Int, 4),
        ValueType::Half2 => (Elem::Half, 2),
        ValueType::Half3 => (Elem::Half, 3),
        ValueType::Half4 => (Elem::Half, 4),
        ValueType::Float2 => (Elem::Float, 2),
        ValueType::Float3 => (Elem::Float, 3),
        ValueType::Float4 => (Elem::Float, 4),
        ValueType::Double2 => (Elem::Double, 2),
        ValueType::Double3 => (Elem::Double, 3),
        ValueType::Double4 => (Elem::Double, 4),
        ValueType::Quath => (Elem::Quath, 1),
        ValueType::Quatf => (Elem::Quatf, 1),
        ValueType::Quatd => (Elem::Quatd, 1),
        ValueType::Matrix2d => (Elem::Matrix, 2),
        ValueType::Matrix3d => (Elem::Matrix, 3),
        ValueType::Matrix4d => (Elem::Matrix, 4),
        ValueType::Opaque => (Elem::Valueless, 1),
        // `storage` is a type without a role.
        _ => return None,
    };
    Some(Shape { elem, arity, array })
}

impl Value {
    /// The value as USDA writes it (`1.5`, `"text"`, `[1, 2]`), as OpenUSD's
    /// text parser records an unregistered metadata value: a `bool` as the
    /// `true` or `false` it read (`Sdf_ParserValueContext::AppendValue`),
    /// where an attribute value is written `1` or `0`.
    #[must_use]
    pub fn to_usda_text(&self) -> String {
        let spelling = |v: bool| if v { "true" } else { "false" };
        let mut out = String::new();
        let mut writer = Writer::new(&mut out);
        match self {
            Self::Bool(v) => writer.out.push_str(spelling(*v)),
            Self::BoolArray(items) => writer.array(items, |w, v| w.out.push_str(spelling(*v))),
            _ => writer.value(self, 0),
        }
        out
    }

    /// An empty array of the declared array type `type_name` (such as
    /// `point3f[]`), or `None` when the name is not an array type this
    /// writer has a [`Value`] for.
    pub(crate) fn empty_array_of(type_name: &str) -> Option<Self> {
        if type_name == "timecode[]" {
            return Some(Self::TimeCodeArray(SharedVec::new()));
        }
        if type_name == "duration[]" {
            return Some(Self::DurationArray(SharedVec::new()));
        }
        let shape = parse_type_name(type_name).filter(|shape| shape.array)?;
        Some(match (shape.elem, shape.arity) {
            (Elem::Bool, 1) => Self::BoolArray(SharedVec::new()),
            (Elem::UChar, 1) => Self::UCharArray(SharedVec::new()),
            (Elem::Int, 1) => Self::IntArray(SharedVec::new()),
            (Elem::UInt, 1) => Self::UIntArray(SharedVec::new()),
            (Elem::Int64, 1) => Self::Int64Array(SharedVec::new()),
            (Elem::UInt64, 1) => Self::UInt64Array(SharedVec::new()),
            (Elem::Half, 1) => Self::HalfArray(SharedVec::new()),
            (Elem::Half, 2) => Self::Half2Array(SharedVec::new()),
            (Elem::Half, 3) => Self::Half3Array(SharedVec::new()),
            (Elem::Half, 4) => Self::Half4Array(SharedVec::new()),
            (Elem::Quath, 1) => Self::QuathArray(SharedVec::new()),
            (Elem::Quatf, 1) => Self::QuatfArray(SharedVec::new()),
            (Elem::Quatd, 1) => Self::QuatdArray(SharedVec::new()),
            (Elem::Matrix, 2) => Self::Matrix2dArray(Vec::new()),
            (Elem::Matrix, 3) => Self::Matrix3dArray(Vec::new()),
            (Elem::Matrix, 4) => Self::Matrix4dArray(Vec::new()),
            (Elem::Float, 1) => Self::FloatArray(SharedVec::new()),
            (Elem::Double, 1) => Self::DoubleArray(SharedVec::new()),
            (Elem::String, 1) => Self::StringArray(Vec::new()),
            (Elem::Token, 1) => Self::TokenArray(Vec::new()),
            (Elem::Asset, 1) => Self::AssetArray(Vec::new()),
            (Elem::PathExpression, 1) => Self::PathExpressionArray(Vec::new()),
            (Elem::Float, 2) => Self::Float2Array(SharedVec::new()),
            (Elem::Float, 3) => Self::Float3Array(SharedVec::new()),
            (Elem::Float, 4) => Self::Float4Array(SharedVec::new()),
            (Elem::Double, 2) => Self::Double2Array(SharedVec::new()),
            (Elem::Double, 3) => Self::Double3Array(SharedVec::new()),
            (Elem::Double, 4) => Self::Double4Array(SharedVec::new()),
            (Elem::Int, 2) => Self::Int2Array(SharedVec::new()),
            (Elem::Int, 3) => Self::Int3Array(SharedVec::new()),
            (Elem::Int, 4) => Self::Int4Array(SharedVec::new()),
            _ => return None,
        })
    }

    /// Builds a homogeneous array from a scalar descriptor and elements.
    ///
    /// Returns `None` for unsupported descriptors or any mismatched element.
    /// The descriptor's value is ignored, so an empty array keeps its type.
    /// Semantic aliases belong to the attribute declaration.
    #[must_use]
    pub fn array_of(element: &Self, values: impl IntoIterator<Item = Self>) -> Option<Self> {
        let mut array =
            Self::empty_array_of(&alloc::format!("{}[]", element.canonical_type_name()))?;
        for value in values {
            if !crate::usda::save::push_element(&mut array, value) {
                return None;
            }
        }
        Some(array)
    }

    /// For a list-op value, whether it is well formed (see the module
    /// docs on list operations);
    /// `None` for any other value.
    fn list_op_is_valid(&self) -> Option<bool> {
        Some(match self {
            Self::TokenListOp(op) | Self::StringListOp(op) => list_op_is_valid(op),
            Self::IntListOp(op) => list_op_is_valid(op),
            Self::UIntListOp(op) => list_op_is_valid(op),
            Self::Int64ListOp(op) => list_op_is_valid(op),
            Self::UInt64ListOp(op) => list_op_is_valid(op),
            _ => return None,
        })
    }

    fn shape(&self) -> Option<Shape> {
        if let Self::ArrayEdit { element, .. } = self {
            let mut shape = element.shape().filter(|shape| !shape.array)?;
            shape.array = true;
            return Some(shape);
        }
        let (elem, arity, array) = match self {
            Self::Bool(_) => (Elem::Bool, 1, false),
            Self::UChar(_) => (Elem::UChar, 1, false),
            Self::Int(_) => (Elem::Int, 1, false),
            Self::UInt(_) => (Elem::UInt, 1, false),
            Self::Int64(_) => (Elem::Int64, 1, false),
            Self::UInt64(_) => (Elem::UInt64, 1, false),
            Self::Half(_) => (Elem::Half, 1, false),
            Self::Float(_) => (Elem::Float, 1, false),
            Self::Double(_) | Self::TimeCode(_) | Self::Duration(_) => (Elem::Double, 1, false),
            Self::String(_) => (Elem::String, 1, false),
            Self::Token(_) => (Elem::Token, 1, false),
            Self::Asset(_) => (Elem::Asset, 1, false),
            Self::PathExpression(_) => (Elem::PathExpression, 1, false),
            Self::PathExpressionArray(_) => (Elem::PathExpression, 1, true),
            Self::Float2(_) => (Elem::Float, 2, false),
            Self::Float3(_) => (Elem::Float, 3, false),
            Self::Float4(_) => (Elem::Float, 4, false),
            Self::Double2(_) => (Elem::Double, 2, false),
            Self::Double3(_) => (Elem::Double, 3, false),
            Self::Double4(_) => (Elem::Double, 4, false),
            Self::Int2(_) => (Elem::Int, 2, false),
            Self::Int3(_) => (Elem::Int, 3, false),
            Self::Int4(_) => (Elem::Int, 4, false),
            Self::Half2(_) => (Elem::Half, 2, false),
            Self::Half3(_) => (Elem::Half, 3, false),
            Self::Half4(_) => (Elem::Half, 4, false),
            Self::Quath(_) => (Elem::Quath, 1, false),
            Self::Quatf(_) => (Elem::Quatf, 1, false),
            Self::Quatd(_) => (Elem::Quatd, 1, false),
            Self::Matrix2d(_) => (Elem::Matrix, 2, false),
            Self::Matrix3d(_) => (Elem::Matrix, 3, false),
            Self::Matrix4d(_) => (Elem::Matrix, 4, false),
            Self::BoolArray(_) => (Elem::Bool, 1, true),
            Self::UCharArray(_) => (Elem::UChar, 1, true),
            Self::IntArray(_) => (Elem::Int, 1, true),
            Self::UIntArray(_) => (Elem::UInt, 1, true),
            Self::Int64Array(_) => (Elem::Int64, 1, true),
            Self::UInt64Array(_) => (Elem::UInt64, 1, true),
            Self::HalfArray(_) => (Elem::Half, 1, true),
            Self::FloatArray(_) => (Elem::Float, 1, true),
            Self::DoubleArray(_) | Self::TimeCodeArray(_) | Self::DurationArray(_) => {
                (Elem::Double, 1, true)
            }
            Self::StringArray(_) => (Elem::String, 1, true),
            Self::TokenArray(_) => (Elem::Token, 1, true),
            Self::AssetArray(_) => (Elem::Asset, 1, true),
            Self::Float2Array(_) => (Elem::Float, 2, true),
            Self::Float3Array(_) => (Elem::Float, 3, true),
            Self::Float4Array(_) => (Elem::Float, 4, true),
            Self::Double2Array(_) => (Elem::Double, 2, true),
            Self::Double3Array(_) => (Elem::Double, 3, true),
            Self::Double4Array(_) => (Elem::Double, 4, true),
            Self::Int2Array(_) => (Elem::Int, 2, true),
            Self::Int3Array(_) => (Elem::Int, 3, true),
            Self::Int4Array(_) => (Elem::Int, 4, true),
            Self::Half2Array(_) => (Elem::Half, 2, true),
            Self::Half3Array(_) => (Elem::Half, 3, true),
            Self::Half4Array(_) => (Elem::Half, 4, true),
            Self::QuathArray(_) => (Elem::Quath, 1, true),
            Self::QuatfArray(_) => (Elem::Quatf, 1, true),
            Self::QuatdArray(_) => (Elem::Quatd, 1, true),
            Self::Matrix2dArray(_) => (Elem::Matrix, 2, true),
            Self::Matrix3dArray(_) => (Elem::Matrix, 3, true),
            Self::Matrix4dArray(_) => (Elem::Matrix, 4, true),
            Self::Dictionary(_) => (Elem::Dictionary, 1, false),
            Self::TokenListOp(_)
            | Self::StringListOp(_)
            | Self::IntListOp(_)
            | Self::UIntListOp(_)
            | Self::Int64ListOp(_)
            | Self::UInt64ListOp(_)
            | Self::UnregisteredListOp(_) => (Elem::ListOp, 1, false),
            Self::Block | Self::AnimationBlock | Self::ArrayEdit { .. } | Self::Unregistered(_) => {
                return None;
            }
        };
        Some(Shape { elem, arity, array })
    }

    /// The canonical (alias-free) USD type name of this value, as used for
    /// typed dictionary entries. For the metadata-only values this is the
    /// `Sdf` value type name (`dictionary`, `tokenListOp`), which is not an
    /// attribute type; a [`Self::Block`] has the `SdfValueBlock` type.
    pub fn canonical_type_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::UChar(_) => "uchar",
            Self::Int(_) => "int",
            Self::UInt(_) => "uint",
            Self::Int64(_) => "int64",
            Self::UInt64(_) => "uint64",
            Self::Half(_) => "half",
            Self::Float(_) => "float",
            Self::Double(_) => "double",
            Self::TimeCode(_) => "timecode",
            Self::Duration(_) => "duration",
            Self::String(_) => "string",
            Self::Token(_) => "token",
            Self::Asset(_) => "asset",
            Self::PathExpression(_) => "pathExpression",
            Self::PathExpressionArray(_) => "pathExpression[]",
            Self::Float2(_) => "float2",
            Self::Float3(_) => "float3",
            Self::Float4(_) => "float4",
            Self::Double2(_) => "double2",
            Self::Double3(_) => "double3",
            Self::Double4(_) => "double4",
            Self::Int2(_) => "int2",
            Self::Int3(_) => "int3",
            Self::Int4(_) => "int4",
            Self::Half2(_) => "half2",
            Self::Half3(_) => "half3",
            Self::Half4(_) => "half4",
            Self::Quath(_) => "quath",
            Self::Quatf(_) => "quatf",
            Self::Quatd(_) => "quatd",
            Self::Matrix2d(_) => "matrix2d",
            Self::Matrix3d(_) => "matrix3d",
            Self::Matrix4d(_) => "matrix4d",
            Self::BoolArray(_) => "bool[]",
            Self::UCharArray(_) => "uchar[]",
            Self::IntArray(_) => "int[]",
            Self::UIntArray(_) => "uint[]",
            Self::Int64Array(_) => "int64[]",
            Self::UInt64Array(_) => "uint64[]",
            Self::HalfArray(_) => "half[]",
            Self::FloatArray(_) => "float[]",
            Self::DoubleArray(_) => "double[]",
            Self::TimeCodeArray(_) => "timecode[]",
            Self::DurationArray(_) => "duration[]",
            Self::StringArray(_) => "string[]",
            Self::TokenArray(_) => "token[]",
            Self::AssetArray(_) => "asset[]",
            Self::Float2Array(_) => "float2[]",
            Self::Float3Array(_) => "float3[]",
            Self::Float4Array(_) => "float4[]",
            Self::Double2Array(_) => "double2[]",
            Self::Double3Array(_) => "double3[]",
            Self::Double4Array(_) => "double4[]",
            Self::Int2Array(_) => "int2[]",
            Self::Int3Array(_) => "int3[]",
            Self::Int4Array(_) => "int4[]",
            Self::Half2Array(_) => "half2[]",
            Self::Half3Array(_) => "half3[]",
            Self::Half4Array(_) => "half4[]",
            Self::QuathArray(_) => "quath[]",
            Self::QuatfArray(_) => "quatf[]",
            Self::QuatdArray(_) => "quatd[]",
            Self::Matrix2dArray(_) => "matrix2d[]",
            Self::Matrix3dArray(_) => "matrix3d[]",
            Self::Matrix4dArray(_) => "matrix4d[]",
            Self::Dictionary(_) => "dictionary",
            Self::TokenListOp(_) => "tokenListOp",
            Self::StringListOp(_) => "stringListOp",
            Self::IntListOp(_) => "intListOp",
            Self::UIntListOp(_) => "uintListOp",
            Self::Int64ListOp(_) => "int64ListOp",
            Self::UInt64ListOp(_) => "uint64ListOp",
            Self::UnregisteredListOp(_) => "SdfUnregisteredValueListOp",
            Self::ArrayEdit { element, .. } => {
                Self::empty_array_of(&alloc::format!("{}[]", element.canonical_type_name()))
                    .map_or("opaque", |array| array.canonical_type_name())
            }
            Self::Block => "SdfValueBlock",
            Self::AnimationBlock => "SdfAnimationBlock",
            Self::Unregistered(_) => "SdfUnregisteredValue",
        }
    }
}

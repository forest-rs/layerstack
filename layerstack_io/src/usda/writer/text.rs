// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

// ── Text emission ───────────────────────────────────────────────────────

/// The USDA minor version a document needs: the newest any of its values
/// or splines asks for ([`value_text_version`], [`spline_text_version`]),
/// found without recursing through the namespace ([`walk()`]).
pub(super) fn text_version(doc: &Document) -> u8 {
    let mut minor = value_text_version::metadata(&doc.metadata);
    let Ok(()) = walk(&doc.prims, VariantOrder::Authored, |step, _, _| {
        if let Step::Prim { prim: spec, .. } | Step::Variant { variant: spec, .. } = step {
            minor = minor.max(body_text_version(spec));
        }
        Ok::<(), core::convert::Infallible>(())
    });
    minor
}

pub(crate) fn body_text_version(prim: &Prim) -> u8 {
    spline_text_version(prim).max(value_text_version::in_spec(prim))
}

/// Minimum USDA version for the splines of one prim spec or variant,
/// apart from its child prims and variant sets.
fn spline_text_version(prim: &Prim) -> u8 {
    prim.properties
        .iter()
        .filter_map(|p| match p {
            Property::Attribute(a) => a.spline.as_deref(),
            _ => None,
        })
        .map(|s| {
            // OpenUSD requests 1.3 for a loop boundary time and 1.1 for a
            // tangent algorithm it writes, nothing for the spline's value
            // type (`RequestWriteVersionUpgrade`,
            // `pxr/usd/sdf/fileIO_Common.cpp`).
            if s.pre_loop_boundary.is_some() || s.post_loop_boundary.is_some() {
                3
            } else if crate::usda::spline_text::writes_tangent_algorithm(s) {
                1
            } else {
                0
            }
        })
        .max()
        .unwrap_or(0)
}

/// The USDA minor version the values of the document need, as OpenUSD
/// 26.11 requests one while it writes a value (`_StringFromVtValueHelper`,
/// `pxr/usd/sdf/fileIO_Common.cpp`): 4 for a `GfDuration`,
/// `VtArray<GfDuration>` or `VtArrayEdit<GfDuration>`, 2 for an array edit
/// of strings, tokens, asset paths or path expressions; 0 otherwise. An
/// array edit of any other element type requests nothing there, so a layer
/// whose only array edits are numeric is `#usda 1.0`; a `duration`
/// attribute declared without a value, or with a spline, writes no value
/// and needs no newer version.
pub(crate) mod value_text_version {
    use super::{ListOp, Metadatum, Prim, Property, Reference, Value};

    fn in_value(value: &Value) -> u8 {
        match value {
            Value::Duration(_) | Value::DurationArray(_) => 4,
            Value::ArrayEdit { element, .. } => match **element {
                Value::Duration(_) => 4,
                Value::String(_) | Value::Token(_) | Value::Asset(_) | Value::PathExpression(_) => {
                    2
                }
                _ => 0,
            },
            Value::Dictionary(entries) => {
                entries.iter().map(|(_, v)| in_value(v)).max().unwrap_or(0)
            }
            _ => 0,
        }
    }
    /// The version metadata entries need.
    pub(crate) fn metadata(metadata: &[Metadatum]) -> u8 {
        metadata
            .iter()
            .map(|m| in_value(&m.value))
            .max()
            .unwrap_or(0)
    }
    fn references(list: Option<&ListOp<Reference>>) -> u8 {
        list.map_or(0, |list| {
            [
                list.explicit.as_deref().unwrap_or_default(),
                &list.delete,
                &list.add,
                &list.prepend,
                &list.append,
                &list.reorder,
            ]
            .iter()
            .flat_map(|items| items.iter())
            .flat_map(|r| r.custom_data.iter())
            .map(|(_, v)| in_value(v))
            .max()
            .unwrap_or(0)
        })
    }
    /// The version one prim spec or variant needs, apart from its child
    /// prims and variant sets.
    pub(super) fn in_spec(prim: &Prim) -> u8 {
        let properties = prim.properties.iter().map(|p| match p {
            Property::Attribute(a) => a
                .value
                .iter()
                .chain(a.time_samples.iter().flatten().map(|(_, v)| v))
                .chain(
                    a.spline_custom_data
                        .iter()
                        .flat_map(|(_, entries)| entries.iter().map(|(_, v)| v)),
                )
                .map(in_value)
                .max()
                .unwrap_or(0)
                .max(metadata(&a.metadata)),
            Property::Relationship(r) => metadata(&r.metadata),
        });
        [
            metadata(&prim.metadata),
            references(prim.references.as_ref()),
            references(prim.payloads.as_ref()),
        ]
        .into_iter()
        .chain(properties)
        .max()
        .unwrap_or(0)
    }
}

/// `items` in the order `cmp` gives, by reference. Items already in order,
/// as a layer read from OpenUSD's text holds them, cost one comparison
/// each and nothing else; others are sorted as references, on the heap so
/// that a recursive caller's frame stays small. Equal items keep their
/// order, as a stable sort keeps them.
fn sorted_by<'a, T>(items: &'a [T], mut cmp: impl FnMut(&T, &T) -> Ordering) -> InOrder<'a, T> {
    if items.is_sorted_by(|a, b| cmp(a, b) != Ordering::Greater) {
        return InOrder::Given(items.iter());
    }
    let mut refs: Vec<&T> = items.iter().collect();
    // Ties go by place in `items`: the unstable sort needs no buffer.
    sort::sort_unstable_by(&mut refs, |a, b| {
        cmp(a, b).then_with(|| ptr::from_ref(*a).cmp(&ptr::from_ref(*b)))
    });
    InOrder::Sorted(refs.into_iter())
}

/// What properties are sorted by: the name, then whether the property is
/// a relationship, as `_SortByNameThenType` puts an attribute before a
/// relationship of the same name (which validation does not let a
/// document hold).
type PropertyKey<'a> = (&'a str, bool);

fn property_key(property: &Property) -> PropertyKey<'_> {
    (
        property.name(),
        matches!(property, Property::Relationship(_)),
    )
}

/// The order of [`PropertyKey`]s: names in [`dictionary_cmp`] order.
fn property_order(a: &PropertyKey<'_>, b: &PropertyKey<'_>) -> Ordering {
    dictionary_cmp(a.0, b.0).then(a.1.cmp(&b.1))
}

/// The items [`sorted_by`] gives.
enum InOrder<'a, T> {
    Given(core::slice::Iter<'a, T>),
    Sorted(alloc::vec::IntoIter<&'a T>),
}

impl<'a, T> Iterator for InOrder<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        match self {
            Self::Given(items) => items.next(),
            Self::Sorted(items) => items.next(),
        }
    }
}

/// The field a metadata key names, which decides where OpenUSD writes it:
/// USDA spells the `documentation` field `doc`.
fn field_name(key: &str) -> &str {
    match key {
        "doc" => "documentation",
        key => key,
    }
}

/// A field of a prim's or variant's metadata section, ordered as
/// `Sdf_WritePrimMetadata` sorts them: by field name, in
/// [`dictionary_cmp`] order.
#[derive(Clone, Copy)]
enum PrimField<'a> {
    Metadatum(&'a Metadatum),
    Inherits(&'a ListOp<String>),
    Payloads(&'a ListOp<Reference>),
    References(&'a ListOp<Reference>),
    Specializes(&'a ListOp<String>),
    VariantSelections,
    VariantSetNames(&'a ListOp<String>),
}

impl PrimField<'_> {
    /// The field name (`SdfFieldKeys`) the entry is sorted by.
    fn name(&self) -> &str {
        match self {
            Self::Metadatum(entry) => field_name(&entry.key),
            Self::Inherits(_) => "inheritPaths",
            Self::Payloads(_) => "payload",
            Self::References(_) => "references",
            Self::Specializes(_) => "specializes",
            Self::VariantSelections => "variantSelection",
            Self::VariantSetNames(_) => "variantSetNames",
        }
    }
}

/// A field of the layer's metadata section, ordered as `_WriteLayer`
/// (`pxr/usd/sdf/usdaFileFormat.cpp`) sorts them: by field name, in byte
/// order (`TfToken::operator<`).
#[derive(Clone, Copy)]
enum LayerField<'a> {
    DefaultPrim(&'a str),
    Metadatum(&'a Metadatum),
    SubLayers(&'a [SubLayer]),
}

impl LayerField<'_> {
    fn name(&self) -> &str {
        match self {
            Self::DefaultPrim(_) => "defaultPrim",
            Self::Metadatum(entry) => field_name(&entry.key),
            Self::SubLayers(_) => "subLayers",
        }
    }
}

/// The `comment` entry of a metadata list, which OpenUSD writes first, as
/// a bare string; an empty one is not written.
fn comment_of(entries: &[Metadatum]) -> Option<&str> {
    entries
        .iter()
        .find_map(|entry| match (&*entry.key, &entry.value) {
            ("comment", Value::String(text) | Value::Token(text)) if !text.is_empty() => {
                Some(text.as_str())
            }
            _ => None,
        })
}

/// Whether OpenUSD writes the metadatum: all but an empty `comment`
/// (`Sdf_WritePrimMetadata`, `Sdf_WriteAttribute` and
/// `Sdf_WriteRelationship` test `GetComment().empty()`,
/// `pxr/usd/sdf/fileIO_Common.h`).
pub(super) fn is_written(entry: &Metadatum) -> bool {
    !(entry.key == "comment"
        && matches!(&entry.value, Value::String(text) | Value::Token(text) if text.is_empty()))
}

/// Whether OpenUSD writes the layer metadatum: as [`is_written`], and not
/// an empty `doc` or a false `hasOwnedSubLayers`, which `_WriteLayer`
/// leaves out (`pxr/usd/sdf/usdaFileFormat.cpp`).
fn is_written_on_layer(entry: &Metadatum) -> bool {
    is_written(entry)
        && !matches!(
            (entry.key.as_str(), &entry.value),
            ("doc", Value::String(text) | Value::Token(text)) if text.is_empty()
        )
        && !matches!(
            (entry.key.as_str(), &entry.value),
            ("hasOwnedSubLayers", Value::Bool(false))
        )
}

/// A [`std::io::Write`] as the text sink of [`Document::write_usda_to`] and
/// [`crate::usda::save::save_usda_to`], keeping the first I/O error, which
/// [`core::fmt::Write`] cannot carry.
///
/// Each piece is written with `write_all`; the pieces are large, so `inner`
/// need not be buffered. On [`WriteError::Sink`], [`Self::take_error`]
/// returns the I/O error.
///
/// ```no_run
/// use std::fs::File;
/// use layerstack_io::usda::writer::{Document, IoText};
///
/// let doc = Document::new();
/// let mut text = IoText::new(File::create("layer.usda")?);
/// if doc.write_usda_to(&mut text).is_err() {
///     if let Some(error) = text.take_error() {
///         return Err(error.into());
///     }
/// }
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
#[cfg(feature = "std")]
#[derive(Debug)]
pub struct IoText<W> {
    inner: W,
    error: Option<std::io::Error>,
}

#[cfg(feature = "std")]
impl<W: std::io::Write> IoText<W> {
    /// Wraps `inner`.
    pub fn new(inner: W) -> Self {
        Self { inner, error: None }
    }

    /// The I/O error that made the sink refuse text, if any, taken out.
    pub fn take_error(&mut self) -> Option<std::io::Error> {
        self.error.take()
    }

    /// The wrapped writer.
    pub fn into_inner(self) -> W {
        self.inner
    }
}

#[cfg(feature = "std")]
impl<W: std::io::Write> fmt::Write for IoText<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.inner.write_all(s.as_bytes()).map_err(|error| {
            self.error = Some(error);
            fmt::Error
        })
    }
}

/// How many bytes of text [`Document::write_usda_to`] gathers before handing
/// them to its sink.
const SPILL_BYTES: usize = 64 * 1024;

/// Room past [`SPILL_BYTES`] for the item written after the last check, so
/// the buffer rarely grows.
const SPILL_SLACK: usize = 4 * 1024;

/// A `fmt::Write` of any size behind one pointer.
struct StrSink<'s, W: ?Sized>(&'s mut W);

impl<W: fmt::Write + ?Sized> fmt::Write for StrSink<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.write_str(s)
    }
}

/// Where a streaming [`Writer`] hands its buffered text.
struct Spill<'s> {
    sink: &'s mut dyn fmt::Write,
    /// Set once `sink` refuses text; nothing more is handed to it.
    failed: bool,
}

/// Infallible text sink over a validated document.
///
/// Text goes to `out`; with a `spill`, `out` is a buffer handed on and
/// cleared between items ([`Self::spill`]) once it holds [`SPILL_BYTES`].
pub(super) struct Writer<'o> {
    pub(super) out: &'o mut String,
    spill: Option<&'o mut Spill<'o>>,
}

impl<'o> Writer<'o> {
    /// A writer appending all its text to `out`.
    pub(super) fn new(out: &'o mut String) -> Self {
        Self { out, spill: None }
    }
}

impl Writer<'_> {
    pub(super) fn stream<W: fmt::Write + ?Sized>(
        sink: &mut W,
        emit: impl FnOnce(&mut Writer<'_>),
    ) -> Result<(), WriteError> {
        let mut buffer = String::with_capacity(SPILL_BYTES + SPILL_SLACK);
        let mut sink = StrSink(sink);
        let mut spill = Spill {
            sink: &mut sink,
            failed: false,
        };
        let mut w = Writer {
            out: &mut buffer,
            spill: Some(&mut spill),
        };
        emit(&mut w);
        w.flush();
        if w.spill.is_some_and(|spill| spill.failed) {
            Err(WriteError::Sink)
        } else {
            Ok(())
        }
    }

    /// Hands the buffered text on once there is enough of it. Called
    /// between items and while quoting long text.
    pub(super) fn spill(&mut self) {
        if self.out.len() >= SPILL_BYTES {
            self.flush();
        }
    }

    /// Streams a single large token or string in UTF-8 pieces. Small
    /// fragments share the normal buffer until the next spill point.
    pub(super) fn text(&mut self, text: &str) {
        if self.spill.is_none() {
            self.out.push_str(text);
            return;
        }
        if text.len() < SPILL_SLACK {
            self.spill();
            self.out.push_str(text);
            return;
        }
        let mut rest = text;
        while !rest.is_empty() {
            let room = SPILL_BYTES.saturating_sub(self.out.len());
            let mut end = room.min(rest.len());
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            self.out.push_str(&rest[..end]);
            rest = &rest[end..];
            if !rest.is_empty() {
                self.flush();
            }
        }
    }

    /// Hands any buffered text on.
    fn flush(&mut self) {
        let Some(spill) = self.spill.as_deref_mut() else {
            return;
        };
        if !spill.failed && spill.sink.write_str(self.out).is_err() {
            spill.failed = true;
        }
        self.out.clear();
    }

    /// The layer as `_WriteLayer` (`pxr/usd/sdf/usdaFileFormat.cpp`)
    /// writes it: the header with the comment first, the other fields
    /// sorted by name, then relocates; `reorder rootPrims`; the root prims
    /// in document order.
    pub(super) fn document(&mut self, doc: &Document, minor: u8) {
        self.header(doc, minor);
        self.prims(&doc.prims);
        self.out.push('\n');
    }

    pub(super) fn header(&mut self, doc: &Document, minor: u8) {
        // §16.2.18.1: the layer header.
        self.out.push_str(HEADER_PREFIX);
        self.display(&minor);
        self.out.push('\n');
        if doc.default_prim.is_some()
            || doc.metadata.iter().any(is_written_on_layer)
            || !doc.sublayers.is_empty()
            || doc.relocates.is_some()
        {
            self.out.push_str("(\n");
            if let Some(text) = comment_of(&doc.metadata) {
                self.comment(text, 1);
            }
            let mut fields: SmallVec<[LayerField<'_>; 16]> = doc
                .metadata
                .iter()
                .filter(|entry| entry.key != "comment" && is_written_on_layer(entry))
                .map(LayerField::Metadatum)
                .collect();
            fields.extend(doc.default_prim.as_deref().map(LayerField::DefaultPrim));
            if !doc.sublayers.is_empty() {
                fields.push(LayerField::SubLayers(&doc.sublayers));
            }
            sort::sort_unstable_by(&mut fields, |a, b| a.name().cmp(b.name()));
            for field in fields {
                match field {
                    LayerField::DefaultPrim(name) => {
                        self.out.push_str(INDENT);
                        self.out.push_str("defaultPrim = ");
                        self.string(name);
                        self.out.push('\n');
                    }
                    LayerField::Metadatum(entry) => self.metadatum(entry, 1),
                    LayerField::SubLayers(sublayers) => {
                        // §16.2.18.3: `subLayers = [ @asset@ (offset = ...), ... ]`.
                        self.out.push_str(INDENT);
                        self.out.push_str("subLayers = [\n");
                        for (i, sublayer) in sublayers.iter().enumerate() {
                            self.indent(2);
                            self.asset(&sublayer.asset_path);
                            self.layer_offset(sublayer.offset);
                            if i + 1 < sublayers.len() {
                                self.out.push(',');
                            }
                            self.out.push('\n');
                        }
                        self.out.push_str(INDENT);
                        self.out.push_str("]\n");
                    }
                }
            }
            if let Some(relocates) = &doc.relocates {
                self.out.push_str("    relocates = {\n");
                for (i, relocate) in relocates.iter().enumerate() {
                    self.indent(2);
                    self.path(&relocate.source);
                    self.out.push_str(": ");
                    self.path(relocate.target.as_deref().unwrap_or(""));
                    // `, ` after each pair but the last, as `_WriteRelocates`
                    // writes it (`pxr/usd/sdf/fileIO_Common.cpp`).
                    if i + 1 < relocates.len() {
                        self.out.push_str(", ");
                    }
                    self.out.push('\n');
                }
                self.out.push_str("    }\n");
            }
            self.out.push_str(")\n");
        }
        if let Some(order) = &doc.prim_order
            && order.len() > 1
        {
            self.out.push('\n');
            self.reorder("rootPrims", order, 0);
        }
    }

    /// The root prims `prims` and every spec below them, as
    /// `Sdf_WritePrim`, `Sdf_WriteVariantSet` and `Sdf_WriteVariant`
    /// (`pxr/usd/sdf/fileIO_Common.h`) write them: each root prim after a
    /// blank line, child prims in document order with a blank line
    /// between them, then the variant sets in document order and each
    /// set's variants by name. A [`walk()`] keeps its place on the heap, so
    /// no namespace is too deep to write.
    fn prims(&mut self, prims: &[Prim]) {
        let Ok(()) = walk(prims, VariantOrder::ByName, |step, _, depth| {
            match step {
                Step::Prim { prim, index, .. } => {
                    self.open_body(
                        prim.into(),
                        Layout {
                            depth,
                            variant: false,
                            blank_before: depth == 0 || index > 0,
                            children: !prim.children.is_empty(),
                        },
                    );
                }
                Step::Variant { variant, .. } => self.open_body(
                    variant.into(),
                    Layout {
                        depth,
                        variant: true,
                        blank_before: false,
                        children: !variant.children.is_empty(),
                    },
                ),
                Step::Set { set, .. } => self.open_set(&set.name, depth),
                Step::LeavePrim | Step::LeaveSet => self.close(depth, false),
                Step::LeaveVariant => self.close(depth, true),
            }
            Ok::<(), core::convert::Infallible>(())
        });
    }

    pub(super) fn indent(&mut self, depth: usize) {
        const EIGHT: &str = "                                ";
        for _ in 0..depth / 8 {
            self.out.push_str(EIGHT);
        }
        self.out.push_str(&EIGHT[..(depth % 8) * INDENT.len()]);
    }

    /// The metadata section of a property: the comment first, then the
    /// other entries sorted by field name in [`dictionary_cmp`] order, as
    /// `Sdf_WriteAttribute` and `Sdf_WriteRelationship` write them.
    fn metadata_entries(&mut self, entries: &[Metadatum], depth: usize) {
        if let Some(text) = comment_of(entries) {
            self.comment(text, depth);
        }
        let sorted = sorted_by(entries, |a, b| {
            dictionary_cmp(field_name(&a.key), field_name(&b.key))
        });
        for entry in sorted {
            if entry.key != "comment" {
                self.metadatum(entry, depth);
            }
        }
    }

    /// §16.2.15: a bare string is the `comment` field.
    fn comment(&mut self, text: &str, depth: usize) {
        self.indent(depth);
        self.string(text);
        self.out.push('\n');
    }

    /// One `key = value` entry, or one statement per operation of a list
    /// op.
    fn metadatum(&mut self, entry: &Metadatum, depth: usize) {
        let key = entry.key.as_str();
        match &entry.value {
            Value::TokenListOp(op) | Value::StringListOp(op) => {
                return self.list_op(key, op, depth, |w, s| w.string(s));
            }
            Value::IntListOp(op) => return self.list_op(key, op, depth, |w, x| w.display(x)),
            Value::UIntListOp(op) => return self.list_op(key, op, depth, |w, x| w.display(x)),
            Value::Int64ListOp(op) => return self.list_op(key, op, depth, |w, x| w.display(x)),
            Value::UInt64ListOp(op) => return self.list_op(key, op, depth, |w, x| w.display(x)),
            Value::UnregisteredListOp(op) => {
                return self.list_op(key, op, depth, |w, text| w.text(text));
            }
            _ => {}
        }
        self.indent(depth);
        self.text(key);
        self.out.push_str(" = ");
        if let Some(identifier) = bare_identifier(entry) {
            self.text(identifier);
        } else {
            match (key, &entry.value) {
                ("prefixSubstitutions" | "suffixSubstitutions", Value::Dictionary(entries)) => {
                    self.string_dictionary(entries, depth);
                }
                (_, Value::Bool(v)) => self.out.push_str(if *v { "true" } else { "false" }),
                _ => self.value(&entry.value, depth),
            }
        }
        self.out.push('\n');
    }

    /// §16.2.14: one `[op] key = [items]` statement per operation, in
    /// OpenUSD's order; an explicit empty list is `key = None`, as
    /// OpenUSD writes it (`_WriteListOpList`, `pxr/usd/sdf/fileIO_Common.cpp`).
    /// Validation guarantees the op is non-empty and not mixed.
    pub(super) fn list_op<T>(
        &mut self,
        key: &str,
        op: &ListOp<T>,
        depth: usize,
        mut item: impl FnMut(&mut Self, &T),
    ) {
        self.list_op_statements(op, depth, |w, keyword, items| {
            w.out.push_str(keyword);
            w.text(key);
            w.out.push_str(" = ");
            if items.is_empty() && keyword.is_empty() {
                w.out.push_str("None");
            } else {
                w.array(items, &mut item);
            }
        });
    }

    /// §16.2.17: `specifier [type] "name" [( metadata )] {` and the start
    /// of the body ([`Self::prim_body`]); [`Self::prims`] writes the rest.
    pub(super) fn open_body(&mut self, body: TextBody<'_>, layout: Layout) {
        self.open_header(
            body.name,
            body.type_name,
            body.specifier,
            layout,
            |w, depth| {
                if let Some(fields) = body.fields {
                    w.prim_metadata(fields, depth);
                }
            },
        );
        self.prim_body(body, layout.depth + 1, layout.children);
    }

    pub(super) fn open_header(
        &mut self,
        name: &str,
        type_name: Option<&str>,
        specifier: Option<Specifier>,
        layout: Layout,
        metadata: impl FnOnce(&mut Self, usize),
    ) {
        let Layout {
            depth,
            variant,
            blank_before,
            children: _,
        } = layout;
        self.spill();
        if blank_before {
            self.out.push('\n');
        }
        self.indent(depth);
        if !variant {
            self.out.push_str(match specifier {
                Some(Specifier::Def) => "def ",
                Some(Specifier::Over) | None => "over ",
                Some(Specifier::Class) => "class ",
            });
            if let Some(type_name) = type_name.filter(|&t| t != "__AnyType__") {
                self.text(type_name);
                self.out.push(' ');
            }
        }
        self.string(name);
        metadata(self, depth);
        if variant {
            self.out.push(' ');
        } else {
            self.out.push('\n');
            self.indent(depth);
        }
        self.out.push_str("{\n");
    }

    pub(super) fn open_set(&mut self, name: &str, depth: usize) {
        self.indent(depth);
        self.out.push_str("variantSet ");
        self.string(name);
        self.out.push_str(" = {\n");
    }

    pub(super) fn close(&mut self, depth: usize, variant: bool) {
        if variant {
            self.out.push('\n');
        }
        self.indent(depth);
        self.out.push_str("}\n");
    }

    /// ` ( metadata )` after a prim or variant name, when there is any, as
    /// `Sdf_WritePrimMetadata` writes it: the comment first, then every
    /// other field — metadata, arcs, variant selections and the
    /// `variantSets` list op — sorted by field name in [`dictionary_cmp`]
    /// order (`doc` as `documentation`, `inherits` as `inheritPaths`,
    /// `variants` as `variantSelection`, `variantSets` as
    /// `variantSetNames`).
    fn prim_metadata(&mut self, prim: &Prim, depth: usize) {
        if prim.has_metadata() {
            self.prim_fields(prim, depth);
        }
    }

    /// [`Self::prim_metadata`]'s section.
    fn prim_fields(&mut self, prim: &Prim, depth: usize) {
        self.out.push_str(" (\n");
        let depth = depth + 1;
        if let Some(text) = comment_of(&prim.metadata) {
            self.comment(text, depth);
        }
        let mut fields: SmallVec<[PrimField<'_>; 16]> = prim
            .metadata
            .iter()
            .filter(|entry| entry.key != "comment")
            .map(PrimField::Metadatum)
            .collect();
        fields.extend(prim.inherits.as_ref().map(PrimField::Inherits));
        fields.extend(prim.payloads.as_ref().map(PrimField::Payloads));
        fields.extend(prim.references.as_ref().map(PrimField::References));
        fields.extend(prim.specializes.as_ref().map(PrimField::Specializes));
        if !prim.variant_selections.is_empty() {
            fields.push(PrimField::VariantSelections);
        }
        fields.extend(
            prim.variant_set_names
                .as_ref()
                .map(PrimField::VariantSetNames),
        );
        sort::sort_unstable_by(&mut fields, |a, b| dictionary_cmp(a.name(), b.name()));
        for field in fields {
            match field {
                PrimField::Metadatum(entry) => self.metadatum(entry, depth),
                // §16.2.17.4, §16.2.17.5: arcs as list-op statements.
                PrimField::Inherits(op) => {
                    self.arc_statements(
                        "inherits",
                        op,
                        depth,
                        |_| false,
                        |w, path, _| {
                            w.path(path);
                        },
                    );
                }
                PrimField::Payloads(op) => {
                    self.arc_statements(
                        "payload",
                        op,
                        depth,
                        Reference::bracketed,
                        Self::reference,
                    );
                }
                PrimField::References(op) => {
                    self.arc_statements(
                        "references",
                        op,
                        depth,
                        Reference::bracketed,
                        Self::reference,
                    );
                }
                PrimField::Specializes(op) => {
                    self.arc_statements(
                        "specializes",
                        op,
                        depth,
                        |_| false,
                        |w, path, _| {
                            w.path(path);
                        },
                    );
                }
                PrimField::VariantSelections => {
                    // §16.2.17.3: `variants = { string set = "variant" }`, a
                    // dictionary of strings.
                    let selections = prim
                        .variant_selections
                        .iter()
                        .map(|(set, variant)| (set.clone(), Value::String(variant.clone())))
                        .collect::<Vec<_>>();
                    self.indent(depth);
                    self.out.push_str("variants = ");
                    self.dictionary(&selections, depth);
                    self.out.push('\n');
                }
                PrimField::VariantSetNames(op) => {
                    // `WriteNameVector`: one name without brackets.
                    self.list_op_statements(op, depth, |w, keyword, names| {
                        w.out.push_str(keyword);
                        w.out.push_str("variantSets = ");
                        w.names(names);
                    });
                }
            }
        }
        self.indent(depth - 1);
        self.out.push(')');
    }

    /// The statements of a prim or variant body at `depth` that come
    /// before its child prims, as `Sdf_WritePrimBody` orders and spaces
    /// them: `reorder` statements; properties sorted by name in
    /// [`dictionary_cmp`] order, an attribute before a relationship of the
    /// same name (`_SortByNameThenType`); and a blank line between the
    /// properties and the children. [`Self::prims`] writes the child prims
    /// (the `primChildren` field) and variant sets (`variantSetChildren`)
    /// after them, in document order.
    fn prim_body(&mut self, body: TextBody<'_>, depth: usize, has_children: bool) {
        if let Some(order) = body.fields.and_then(|p| p.property_order.as_ref()) {
            self.reorder("properties", order, depth);
        }
        if let Some(order) = body.fields.and_then(|p| p.prim_order.as_ref()) {
            self.reorder("nameChildren", order, depth);
        }
        let in_order = body.properties.is_sorted_by(|a, b| {
            property_order(&property_key(a), &property_key(b)) != Ordering::Greater
        });
        if in_order {
            for property in body.properties {
                self.property(property, depth);
            }
        } else {
            self.sorted_properties(body.properties, depth);
        }
        // A blank line between the properties and the children (and, in
        // `Self::prims`, between children); none before or between variant
        // sets.
        if !body.properties.is_empty() && has_children {
            self.out.push('\n');
        }
    }

    /// Writes `properties`, which are out of order, sorted.
    fn sorted_properties(&mut self, properties: &[Property], depth: usize) {
        let mut keyed: SmallVec<[(PropertyKey<'_>, &Property); 16]> =
            properties.iter().map(|p| (property_key(p), p)).collect();
        sort::sort_unstable_by(&mut keyed, |a, b| property_order(&a.0, &b.0));
        for (_, property) in keyed {
            self.property(property, depth);
        }
    }

    fn property(&mut self, property: &Property, depth: usize) {
        match property {
            Property::Attribute(attribute) => self.attribute(attribute, depth),
            Property::Relationship(relationship) => self.relationship(relationship, depth),
        }
        self.spill();
    }

    /// `[op] key = item`, a list or `None` per list-op statement, as
    /// `_WriteListOpList` (`pxr/usd/sdf/fileIO_Common.cpp`) writes a list of
    /// paths, references or payloads: one item bare unless `bracketed`
    /// says it needs brackets, otherwise one item per line. `item` writes
    /// an item at the depth it is given.
    fn arc_statements<T>(
        &mut self,
        key: &str,
        op: &ListOp<T>,
        depth: usize,
        bracketed: impl Fn(&T) -> bool,
        mut item: impl FnMut(&mut Self, &T, usize),
    ) {
        self.list_op_statements(op, depth, |w, keyword, items| {
            w.out.push_str(keyword);
            w.text(key);
            w.out.push_str(" = ");
            match items {
                [] => w.out.push_str("None"),
                [one] if !bracketed(one) => item(w, one, depth),
                _ => {
                    w.out.push_str("[\n");
                    for (i, one) in items.iter().enumerate() {
                        w.indent(depth + 1);
                        item(w, one, depth + 1);
                        w.out
                            .push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                    }
                    w.indent(depth);
                    w.out.push(']');
                }
            }
        });
    }

    /// `@asset@<path> (offset = ...; scale = ...)`, or with custom data the
    /// offset, scale and `customData` on lines of their own, as
    /// `_ListOpWriter<SdfReference>` writes them; `depth` is the item's.
    fn reference(&mut self, arc: &Reference, depth: usize) {
        if let Some(asset) = &arc.asset_path {
            self.asset(asset);
        }
        match (&arc.asset_path, &arc.prim_path) {
            (_, Some(path)) => self.path(path),
            (None, None) => self.out.push_str("<>"),
            (Some(_), None) => {}
        }
        if arc.custom_data.is_empty() {
            self.layer_offset(arc.offset);
            return;
        }
        self.out.push_str(" (\n");
        let offset = if arc.offset.is_identity() {
            LayerOffset::IDENTITY
        } else {
            arc.offset
        };
        if offset.offset != 0.0 {
            self.indent(depth + 1);
            self.out.push_str("offset = ");
            self.f64(offset.offset);
            self.out.push('\n');
        }
        if offset.scale != 1.0 {
            self.indent(depth + 1);
            self.out.push_str("scale = ");
            self.f64(offset.scale);
            self.out.push('\n');
        }
        self.indent(depth + 1);
        self.out.push_str("customData = ");
        self.dictionary(&arc.custom_data, depth + 1);
        self.out.push('\n');
        self.indent(depth);
        self.out.push(')');
    }

    /// ` (offset = 10; scale = 2)`, leaving out identity parts; nothing for
    /// the identity, or an offset within [`LayerOffset::is_identity`] of
    /// it, as `Sdf_FileIOUtility::WriteLayerOffset` writes it.
    fn layer_offset(&mut self, offset: LayerOffset) {
        if offset.is_identity() {
            return;
        }
        let has_offset = offset.offset != 0.0;
        let has_scale = offset.scale != 1.0;
        if !(has_offset || has_scale) {
            return;
        }
        self.out.push_str(" (");
        if has_offset {
            self.out.push_str("offset = ");
            self.f64(offset.offset);
        }
        if has_scale {
            if has_offset {
                self.out.push_str("; ");
            }
            self.out.push_str("scale = ");
            self.f64(offset.scale);
        }
        self.out.push(')');
    }

    /// `<path>`; validation guarantees plain identifiers.
    fn path(&mut self, path: &str) {
        self.out.push('<');
        self.text(path);
        self.out.push('>');
    }

    /// `reorder key = ["a", "b"]` (§16.2.17 for `nameChildren` and
    /// `properties`, §16.2.18 for `rootPrims`). An order of fewer than two
    /// names writes nothing, as `Sdf_WritePrimNamespaceReorders` and
    /// `_WriteLayer` leave it out: it reorders nothing.
    fn reorder(&mut self, key: &str, names: &[String], depth: usize) {
        if names.len() < 2 {
            return;
        }
        self.indent(depth);
        self.out.push_str("reorder ");
        self.text(key);
        self.out.push_str(" = ");
        self.names(names);
        self.out.push('\n');
    }

    /// Names as `Sdf_FileIOUtility::WriteNameVector` writes them: one
    /// quoted name alone, several in brackets.
    fn names(&mut self, names: &[String]) {
        match names {
            [one] => self.string(one),
            _ => self.array(names, |w, s| w.string(s)),
        }
    }

    /// §16.2.16.1: `[custom] [uniform] type name [= value] [( metadata )]`,
    /// then `[uniform] type name.timeSamples = { ... }` (§16.2.16.3), then
    /// `[op] [uniform] type name.connect = targets`. The declaration is
    /// skipped for an attribute that only has samples or connections, as
    /// `Sdf_WriteAttribute` does.
    fn attribute(&mut self, attribute: &Attribute, depth: usize) {
        let declare = attribute.value.is_some()
            || attribute.metadata.iter().any(is_written)
            || attribute.custom
            || (attribute.connections.is_none()
                && attribute.time_samples.is_none()
                && attribute.spline.is_none());
        if declare {
            self.indent(depth);
            if attribute.custom {
                self.out.push_str("custom ");
            }
            self.attribute_head(attribute);
            if let Some(value) = &attribute.value {
                self.out.push_str(" = ");
                self.attribute_value(attribute, value, depth);
            }
            if attribute.metadata.iter().any(is_written) {
                self.out.push_str(" (\n");
                self.metadata_entries(&attribute.metadata, depth + 1);
                self.indent(depth);
                self.out.push(')');
            }
            self.out.push('\n');
        }
        if let Some(samples) = &attribute.time_samples {
            self.indent(depth);
            self.attribute_head(attribute);
            self.out.push_str(".timeSamples = {\n");
            for (time, value) in samples {
                self.indent(depth + 1);
                self.f64(*time);
                self.out.push_str(": ");
                self.attribute_value(attribute, value, depth + 1);
                self.out.push_str(",\n");
                self.spill();
            }
            self.indent(depth);
            self.out.push_str("}\n");
        }
        if let Some(spline) = attribute.spline.as_deref() {
            self.indent(depth);
            self.attribute_head(attribute);
            self.out.push_str(".spline = {\n");
            let indent = "    ".repeat(depth + 1);
            let time = |out: &mut String, v: f64| Writer::new(out).f64(v);
            let value = |out: &mut String, v: f64| {
                #[allow(clippy::cast_possible_truncation, reason = "a float spline's values")]
                match attribute.type_name.as_str() {
                    "float" => Writer::new(out).f32(v as f32),
                    "half" => Writer::new(out).half(layerstack::half::from_f64(v)),
                    _ => Writer::new(out).f64(v),
                }
            };
            let custom = |out: &mut String, time: f64| {
                if let Some((_, entries)) = attribute
                    .spline_custom_data
                    .iter()
                    .find(|(t, _)| *t == time)
                {
                    out.push_str("; ");
                    Writer::new(out).inline_dictionary(entries);
                }
            };
            crate::usda::spline_text::write(self.out, &indent, spline, &time, &value, &custom);
            self.indent(depth);
            self.out.push_str("}\n");
        }
        if let Some(connections) = &attribute.connections {
            self.list_op_statements(connections, depth, |w, keyword, targets| {
                w.out.push_str(keyword);
                w.attribute_head(attribute);
                w.out.push_str(".connect = ");
                w.targets(targets, depth);
            });
        }
    }

    /// A default or time sample of `attribute`. A document holds a
    /// `timecode` attribute's values as doubles, as the crate writer reads
    /// them; they are written as the time codes they are (§6.3).
    fn attribute_value(&mut self, attribute: &Attribute, value: &Value, depth: usize) {
        match (attribute.type_name.as_str(), value) {
            ("timecode", Value::Double(v)) => self.time_code(*v),
            ("timecode[]", Value::DoubleArray(v)) => self.array(v, |w, x| w.time_code(*x)),
            ("duration", Value::Double(v)) => self.time_code(*v),
            ("duration[]", Value::DoubleArray(v)) => self.array(v, |w, x| w.time_code(*x)),
            _ => self.value(value, depth),
        }
    }

    /// One statement per list-op operation, in OpenUSD's order: the
    /// explicit list, otherwise `delete`, `add`, `prepend`, `append` and
    /// `reorder` for each non-empty edit. `statement` writes the line after the indentation,
    /// given the operation keyword (empty for the explicit list).
    fn list_op_statements<T>(
        &mut self,
        op: &ListOp<T>,
        depth: usize,
        mut statement: impl FnMut(&mut Self, &str, &[T]),
    ) {
        if let Some(items) = &op.explicit {
            self.indent(depth);
            statement(self, "", items);
            self.out.push('\n');
            return;
        }
        for (keyword, items) in [
            ("delete ", &op.delete),
            ("add ", &op.add),
            ("prepend ", &op.prepend),
            ("append ", &op.append),
            ("reorder ", &op.reorder),
        ] {
            if !items.is_empty() {
                self.indent(depth);
                statement(self, keyword, items);
                self.out.push('\n');
            }
        }
    }

    /// `[uniform] type name`.
    fn attribute_head(&mut self, attribute: &Attribute) {
        if attribute.variability == Variability::Uniform {
            self.out.push_str("uniform ");
        }
        self.text(&attribute.type_name);
        self.out.push(' ');
        self.text(&attribute.name);
    }

    /// §16.2.16.7: `[custom] rel name [= targets] [( metadata )]`, then
    /// `op rel name = targets` per edit of a list-edited target list.
    fn relationship(&mut self, relationship: &Relationship, depth: usize) {
        let explicit = relationship
            .targets
            .as_ref()
            .and_then(|op| op.explicit.as_deref());
        // An emptied edit list has no statement to declare the
        // relationship, so it is declared on its own (`rel name`).
        let edits = relationship
            .targets
            .as_ref()
            .filter(|op| op.explicit.is_none() && **op != ListOp::default());
        let metadata = relationship.metadata.iter().any(is_written);
        if edits.is_none() || relationship.custom || metadata {
            self.indent(depth);
            if relationship.custom {
                self.out.push_str("custom ");
            }
            if relationship.varying {
                self.out.push_str("varying ");
            }
            self.out.push_str("rel ");
            self.text(&relationship.name);
            if let Some(targets) = explicit {
                self.out.push_str(" = ");
                self.targets(targets, depth);
            }
            if metadata {
                self.out.push_str(" (\n");
                self.metadata_entries(&relationship.metadata, depth + 1);
                self.indent(depth);
                self.out.push(')');
            }
            self.out.push('\n');
        }
        if let Some(op) = edits {
            self.list_op_statements(op, depth, |w, keyword, targets| {
                w.out.push_str(keyword);
                if relationship.varying {
                    w.out.push_str("varying ");
                }
                w.out.push_str("rel ");
                w.text(&relationship.name);
                w.out.push_str(" = ");
                w.targets(targets, depth);
            });
        }
        // The default last, its line ended by the statement's indentation
        // and a line break, as `Sdf_WriteRelationship` ends it
        // (`Puts(out, indent, "\n")`, `pxr/usd/sdf/fileIO_Common.h`).
        if let Some(default) = &relationship.default {
            self.indent(depth);
            if relationship.varying {
                self.out.push_str("varying ");
            }
            self.out.push_str("rel ");
            self.text(&relationship.name);
            self.out.push_str(".default = ");
            self.path(default);
            self.indent(depth);
            self.out.push('\n');
        }
    }

    /// `<path>` for one target, `None` for none, and for several one per
    /// line, each followed by a comma, as `Sdf_WriteRelationshipTargetList`
    /// and `Sdf_WriteConnectionStatement` write them; `depth` is the
    /// statement's. Validation guarantees each path is plain identifiers,
    /// so it needs no escaping.
    fn targets(&mut self, targets: &[String], depth: usize) {
        self.target_list(targets, depth, |w, t| w.path(t));
    }

    pub(super) fn target_list<T>(
        &mut self,
        targets: &[T],
        depth: usize,
        mut path: impl FnMut(&mut Self, &T),
    ) {
        match targets {
            [] => self.out.push_str("None"),
            [one] => path(self, one),
            _ => {
                self.out.push_str("[\n");
                for target in targets {
                    self.indent(depth + 1);
                    path(self, target);
                    self.out.push_str(",\n");
                }
                self.indent(depth);
                self.out.push(']');
            }
        }
    }

    pub(super) fn value(&mut self, value: &Value, depth: usize) {
        match value {
            // The recorded text, as `Sdf_FileIOUtility` writes an
            // `SdfUnregisteredValue` (`pxr/usd/sdf/fileIO_Common.cpp`).
            Value::Unregistered(text) => self.text(text),
            Value::ArrayEdit { instructions, .. } => {
                self.out.push_str("edit [");
                for (i, op) in instructions.iter().enumerate() {
                    if i != 0 {
                        self.out.push_str("; ");
                    }
                    match op {
                        Instruction::Write { src, index } => {
                            self.out.push_str("write ");
                            self.edit_operand(src, depth);
                            self.out.push_str(" to ");
                            self.edit_index(*index);
                        }
                        // An insert at the front or the back is `prepend` or
                        // `append`, as `VtArrayEdit` streams it
                        // (`pxr/base/vt/arrayEdit.cpp`).
                        Instruction::Insert {
                            src,
                            index: ArrayIndex::End,
                        } => {
                            self.out.push_str("append ");
                            self.edit_operand(src, depth);
                        }
                        Instruction::Insert {
                            src,
                            index: ArrayIndex::Position(0),
                        } => {
                            self.out.push_str("prepend ");
                            self.edit_operand(src, depth);
                        }
                        Instruction::Insert { src, index } => {
                            self.out.push_str("insert ");
                            self.edit_operand(src, depth);
                            self.out.push_str(" at ");
                            self.edit_index(*index);
                        }
                        Instruction::Erase { index } => {
                            self.out.push_str("erase ");
                            self.edit_index(*index);
                        }
                        Instruction::MinSize { len } => {
                            self.out.push_str("minsize ");
                            self.display(len);
                        }
                        Instruction::MaxSize { len } => {
                            self.out.push_str("maxsize ");
                            self.display(len);
                        }
                        Instruction::Resize { len } => {
                            self.out.push_str("resize ");
                            self.display(len);
                        }
                        Instruction::MinSizeFill { len, fill }
                        | Instruction::ResizeFill { len, fill } => {
                            self.out
                                .push_str(if matches!(op, Instruction::MinSizeFill { .. }) {
                                    "minsize "
                                } else {
                                    "resize "
                                });
                            self.display(len);
                            self.out.push_str(" fill ");
                            self.value(fill, depth);
                        }
                    }
                }
                self.out.push(']');
            }
            Value::Bool(v) => self.out.push_str(if *v { "1" } else { "0" }),
            Value::UChar(v) => self.display(v),
            Value::Int(v) => self.display(v),
            Value::UInt(v) => self.display(v),
            Value::Int64(v) => self.display(v),
            Value::UInt64(v) => self.display(v),
            Value::Half(v) => self.half(*v),
            Value::Float(v) => self.f32(*v),
            Value::Double(v) => self.f64(*v),
            // OpenUSD 26.11 streams a `GfDuration` as its double
            // (`operator<<`, `pxr/base/gf/duration.cpp`), as a time code.
            Value::TimeCode(v) | Value::Duration(v) => self.time_code(*v),
            Value::String(v) | Value::Token(v) | Value::PathExpression(v) => self.string(v),
            Value::Asset(v) => self.asset(v),
            Value::Float2(v) => self.tuple(v, Self::f32),
            Value::Float3(v) => self.tuple(v, Self::f32),
            Value::Float4(v) => self.tuple(v, Self::f32),
            Value::Double2(v) => self.tuple(v, Self::f64),
            Value::Double3(v) => self.tuple(v, Self::f64),
            Value::Double4(v) => self.tuple(v, Self::f64),
            Value::Int2(v) => self.tuple(v, Self::i32),
            Value::Int3(v) => self.tuple(v, Self::i32),
            Value::Int4(v) => self.tuple(v, Self::i32),
            Value::Half2(v) => self.tuple(v, Self::half),
            Value::Half3(v) => self.tuple(v, Self::half),
            Value::Half4(v) => self.tuple(v, Self::half),
            Value::Quath(q) => self.quat(q, Self::half),
            Value::Quatf(q) => self.quat(q, Self::f32),
            Value::Quatd(q) => self.quat(q, Self::f64),
            Value::Matrix2d(rows) => self.matrix(rows),
            Value::Matrix3d(rows) => self.matrix(rows),
            Value::Matrix4d(rows) => self.matrix(rows),
            Value::BoolArray(v) => self.array(v, |w, b| {
                w.out.push_str(if *b { "1" } else { "0" });
            }),
            Value::UCharArray(v) => self.array(v, |w, x| w.display(x)),
            Value::IntArray(v) => self.array(v, |w, x| w.display(x)),
            Value::UIntArray(v) => self.array(v, |w, x| w.display(x)),
            Value::Int64Array(v) => self.array(v, |w, x| w.display(x)),
            Value::UInt64Array(v) => self.array(v, |w, x| w.display(x)),
            Value::HalfArray(v) => self.array(v, |w, x| w.half(*x)),
            Value::FloatArray(v) => self.array(v, |w, x| w.f32(*x)),
            Value::DoubleArray(v) => self.array(v, |w, x| w.f64(*x)),
            Value::TimeCodeArray(v) | Value::DurationArray(v) => {
                self.array(v, |w, x| w.time_code(*x));
            }
            Value::StringArray(v) | Value::TokenArray(v) | Value::PathExpressionArray(v) => {
                self.array(v, |w, s| w.string(s));
            }
            Value::AssetArray(v) => self.array(v, |w, s| w.asset(s)),
            Value::Float2Array(v) => self.array(v, |w, t| w.tuple(t, Self::f32)),
            Value::Float3Array(v) => self.array(v, |w, t| w.tuple(t, Self::f32)),
            Value::Float4Array(v) => self.array(v, |w, t| w.tuple(t, Self::f32)),
            Value::Double2Array(v) => self.array(v, |w, t| w.tuple(t, Self::f64)),
            Value::Double3Array(v) => self.array(v, |w, t| w.tuple(t, Self::f64)),
            Value::Double4Array(v) => self.array(v, |w, t| w.tuple(t, Self::f64)),
            Value::Int2Array(v) => self.array(v, |w, t| w.tuple(t, Self::i32)),
            Value::Int3Array(v) => self.array(v, |w, t| w.tuple(t, Self::i32)),
            Value::Int4Array(v) => self.array(v, |w, t| w.tuple(t, Self::i32)),
            Value::Half2Array(v) => self.array(v, |w, t| w.tuple(t, Self::half)),
            Value::Half3Array(v) => self.array(v, |w, t| w.tuple(t, Self::half)),
            Value::Half4Array(v) => self.array(v, |w, t| w.tuple(t, Self::half)),
            Value::QuathArray(v) => self.array(v, |w, &[i, j, k, r]| {
                w.tuple(&[r, i, j, k], Self::half);
            }),
            Value::QuatfArray(v) => self.array(v, |w, q| w.quat(q, Self::f32)),
            Value::QuatdArray(v) => self.array(v, |w, q| w.quat(q, Self::f64)),
            Value::Matrix2dArray(v) => self.array(v, |w, m| w.matrix(m)),
            Value::Matrix3dArray(v) => self.array(v, |w, m| w.matrix(m)),
            Value::Matrix4dArray(v) => self.array(v, |w, m| w.matrix(m)),
            // Written as statements by `metadata_entries`; validation keeps
            // list ops out of attribute values and dictionaries.
            Value::TokenListOp(_)
            | Value::StringListOp(_)
            | Value::IntListOp(_)
            | Value::UIntListOp(_)
            | Value::Int64ListOp(_)
            | Value::UInt64ListOp(_)
            | Value::UnregisteredListOp(_) => unreachable!("list ops are written as statements"),
            Value::Block => self.out.push_str("None"),
            Value::AnimationBlock => self.out.push_str("AnimationBlock"),
            Value::Dictionary(entries) => self.dictionary(entries, depth),
        }
    }

    /// §6.6.2, §16.2.15: `{ type key = value ... }`, typed entries with
    /// keys quoted unless they are identifiers, sorted by key in byte
    /// order, as `Sdf_FileIOUtility::WriteDictionary` writes the
    /// `std::map` it builds.
    fn dictionary(&mut self, entries: &[(String, Value)], depth: usize) {
        self.out.push_str("{\n");
        for (key, v) in sorted_by(entries, |a, b| a.0.cmp(&b.0)) {
            self.indent(depth + 1);
            self.out.push_str(v.canonical_type_name());
            self.out.push(' ');
            self.key(key);
            self.out.push_str(" = ");
            self.value(v, depth + 1);
            self.out.push('\n');
        }
        self.indent(depth);
        self.out.push('}');
    }

    /// A dictionary on one line, `{ string a = "x"; int b = 4 }`, as
    /// OpenUSD writes a spline knot's custom data (`_WriteDictionary` with
    /// `multiLine` false, `pxr/usd/sdf/fileIO_Common.cpp`).
    fn inline_dictionary(&mut self, entries: &[(String, Value)]) {
        self.out.push_str("{ ");
        for (i, (key, v)) in sorted_by(entries, |a, b| a.0.cmp(&b.0)).enumerate() {
            if i > 0 {
                self.out.push_str("; ");
            }
            match v {
                Value::Dictionary(nested) => {
                    self.out.push_str("dictionary ");
                    self.key(key);
                    self.out.push_str(" = ");
                    self.inline_dictionary(nested);
                }
                _ => {
                    self.out.push_str(v.canonical_type_name());
                    self.out.push(' ');
                    self.key(key);
                    self.out.push_str(" = ");
                    self.value(v, 0);
                }
            }
        }
        self.out.push_str(" }");
    }

    /// A string-to-string map, `prefixSubstitutions` or
    /// `suffixSubstitutions`: `"key": "value"` per line, sorted, each but
    /// the last followed by `, ` (`_WriteDictionary` with
    /// `stringValuesOnly`, `pxr/usd/sdf/fileIO_Common.cpp`).
    fn string_dictionary(&mut self, entries: &[(String, Value)], depth: usize) {
        self.out.push_str("{\n");
        let count = entries.len();
        for (i, (key, v)) in sorted_by(entries, |a, b| a.0.cmp(&b.0)).enumerate() {
            self.indent(depth + 1);
            self.string(key);
            self.out.push_str(": ");
            if let Value::String(text) | Value::Token(text) = v {
                self.string(text);
            }
            if i + 1 < count {
                self.out.push_str(", ");
            }
            self.out.push('\n');
        }
        self.indent(depth);
        self.out.push('}');
    }

    fn edit_index(&mut self, index: ArrayIndex) {
        self.out.push('[');
        self.display(&match index {
            ArrayIndex::Position(i) => i,
            ArrayIndex::End => i64::MIN,
        });
        self.out.push(']');
    }

    fn edit_operand(&mut self, src: &Operand<Value>, depth: usize) {
        match src {
            Operand::Literal(value) => self.value(value, depth),
            Operand::CopyFrom(index) => self.edit_index(*index),
        }
    }

    pub(super) fn display(&mut self, v: &impl fmt::Display) {
        let _ = write!(self.out, "{v}");
    }

    fn i32(&mut self, v: i32) {
        self.display(&v);
    }

    /// A `float` as OpenUSD writes it ([`float_text`]).
    pub(super) fn f32(&mut self, v: f32) {
        float_text::push_float(self.out, v);
    }

    /// A `half` as OpenUSD writes it: six significant digits, which read
    /// back as the same half ([`float_text`]).
    fn half(&mut self, bits: u16) {
        float_text::push_half(self.out, bits);
    }

    /// A `double` as OpenUSD writes it ([`float_text`]).
    pub(super) fn f64(&mut self, v: f64) {
        float_text::push_double(self.out, v);
    }

    /// A `timecode` as OpenUSD writes it where that reads back as the same
    /// time ([`float_text`]).
    fn time_code(&mut self, v: f64) {
        float_text::push_time_code(self.out, v);
    }

    /// `(r, i, j, k)`, the USDA order of a quaternion stored as `i, j, k,
    /// r` (§16.3.10.22).
    fn quat<T: Copy>(&mut self, &[i, j, k, r]: &[T; 4], item: impl FnMut(&mut Self, T)) {
        self.tuple(&[r, i, j, k], item);
    }

    /// `( (a, b), (c, d) )`: one tuple per row.
    fn matrix<const N: usize>(&mut self, rows: &[[f64; N]; N]) {
        self.out.push_str("( ");
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.tuple(row, Self::f64);
        }
        self.out.push_str(" )");
    }

    fn tuple<T>(&mut self, items: &[T], mut item: impl FnMut(&mut Self, T))
    where
        T: Copy,
    {
        self.out.push('(');
        for (i, x) in items.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            item(self, *x);
        }
        self.out.push(')');
    }

    pub(super) fn array<T>(&mut self, items: &[T], item: impl FnMut(&mut Self, &T)) {
        self.array_items(items.iter(), item);
    }

    pub(super) fn array_items<T>(
        &mut self,
        items: impl Iterator<Item = T>,
        mut item: impl FnMut(&mut Self, T),
    ) {
        self.out.push('[');
        for (i, x) in items.enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            item(self, x);
            self.spill();
        }
        self.out.push(']');
    }

    /// A quoted string with the escapes of §16.2.5, quoted as OpenUSD
    /// quotes it (`Sdf_FileIOUtility::Quote`): double quotes unless the
    /// text holds a double quote and no single quote, and triple quotes
    /// around text with a line break, which is then written as it is.
    pub(super) fn string(&mut self, s: &str) {
        if s.bytes()
            .all(|b| b >= b' ' && !matches!(b, b'"' | b'\\' | 0x7f))
        {
            self.out.push('"');
            self.text(s);
            self.out.push('"');
            return;
        }
        let quote = if s.contains('"') && !s.contains('\'') {
            '\''
        } else {
            '"'
        };
        let triple = s.contains('\n');
        let open = |out: &mut String| {
            for _ in 0..if triple { 3 } else { 1 } {
                out.push(quote);
            }
        };
        open(self.out);
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if c != quote && c != '\\' && (c >= ' ' && c != '\u{7f}' || triple && c == '\n') {
                continue;
            }
            self.text(&s[start..i]);
            match c {
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                '\\' => self.out.push_str("\\\\"),
                c if c == quote => {
                    self.out.push('\\');
                    self.out.push(c);
                }
                c => {
                    let _ = write!(self.out, "\\x{:02x}", u32::from(c));
                }
            }
            self.spill();
            start = i + c.len_utf8();
        }
        self.text(&s[start..]);
        open(self.out);
    }

    /// A dictionary key: bare when it is an ASCII identifier, as OpenUSD
    /// writes it, otherwise quoted.
    fn key(&mut self, key: &str) {
        let mut chars = key.chars();
        if chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            self.text(key);
        } else {
            self.string(key);
        }
    }

    /// `@path@`; validation guarantees the path has no `@` or line break.
    /// `@path@`, or `@@@path@@@` when the path holds `@`, with `@@@` in it
    /// escaped as `\@@@`, as `_StringFromAssetPath` writes it
    /// (`pxr/usd/sdf/fileIO_Common.cpp`).
    fn asset(&mut self, path: &str) {
        if !path.contains('@') {
            self.out.push('@');
            self.text(path);
            self.out.push('@');
            return;
        }
        self.out.push_str("@@@");
        let mut rest = path;
        while let Some(at) = rest.find("@@@") {
            self.text(&rest[..at]);
            self.out.push_str("\\@@@");
            self.spill();
            rest = &rest[at + 3..];
        }
        self.text(rest);
        self.out.push_str("@@@");
    }
}

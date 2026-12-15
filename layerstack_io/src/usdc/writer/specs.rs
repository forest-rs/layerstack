// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Fields retained between the authored namespace walk and crate packing.
//! Specs arrive in namespace order. The file groups properties by name, so
//! first-use indexes must wait until the specs are in crate order.

use alloc::string::String;
use alloc::vec::Vec;
use core::hash::{BuildHasher, Hash, Hasher};
use core::ops::Range;
use hashbrown::{DefaultHashBuilder, HashTable};

use super::{Field, Spec, SpecForm, Value};

/// A lowering writes the fields of the last spec it opened, in authored order.
pub(super) trait SpecSink {
    fn begin(&mut self, path: impl AsRef<str> + Into<String>, form: SpecForm);
    fn path(&self) -> &str;
    fn field(&mut self, name: impl AsRef<str> + Into<String>, value: Value);
    fn metadata(&mut self, field: Field) {
        self.field(field.name, field.value);
    }
}

impl SpecSink for Vec<Spec> {
    fn begin(&mut self, path: impl AsRef<str> + Into<String>, form: SpecForm) {
        self.push(Spec::new(path, form));
    }
    fn path(&self) -> &str {
        &self.last().expect("an open spec").path
    }
    fn field(&mut self, name: impl AsRef<str> + Into<String>, value: Value) {
        self.last_mut()
            .expect("an open spec")
            .fields
            .push(Field::new(name, value));
    }
}

/// A checked declaration already has an owner and a separate property name.
/// Keep that boundary until a diagnostic actually needs the full spelling.
#[derive(Clone, Copy)]
pub(super) enum SpecPath<'a> {
    Text(&'a str),
    Property { prim: &'a str, name: &'a str },
}

impl From<SpecPath<'_>> for String {
    fn from(path: SpecPath<'_>) -> Self {
        match path {
            SpecPath::Text(text) => text.into(),
            SpecPath::Property { prim, name } => [prim, ".", name].concat(),
        }
    }
}

pub(super) trait Specs {
    /// The authored namespace walk checked every name, duplicate and owner.
    /// Each owner immediately precedes its consecutive property specs.
    const VALIDATED_NAMESPACE: bool;
    fn len(&self) -> usize;
    fn header(&self, index: usize) -> (SpecPath<'_>, SpecForm);
    fn fields(&self, index: usize) -> impl ExactSizeIterator<Item = (Option<usize>, &Field)>;
    fn number(&self, _index: usize) -> Option<Number> {
        None
    }
    fn targets(&self, _index: usize) -> Option<(&str, &[Target])> {
        None
    }
    /// Caller-supplied names can shadow another field on the same spec.
    fn check_field_names(&self, _index: usize) -> bool {
        true
    }
    fn retained_field_count(&self) -> usize {
        0
    }
}

impl Specs for [Spec] {
    const VALIDATED_NAMESPACE: bool = false;
    fn len(&self) -> usize {
        self.len()
    }
    fn header(&self, index: usize) -> (SpecPath<'_>, SpecForm) {
        let spec = &self[index];
        (SpecPath::Text(&spec.path), spec.form)
    }
    fn fields(&self, index: usize) -> impl ExactSizeIterator<Item = (Option<usize>, &Field)> {
        self[index].fields.iter().map(|f| (None, f))
    }
}

/// Offsets into the shared target spelling buffer. The namespace walk
/// checked both parts, so packing can use them without parsing them again.
pub(super) struct Target {
    pub prim: Range<usize>,
    pub end: usize,
}

/// A scalar keeps its original type and exact bits until packing.
#[derive(Clone, Copy)]
pub(super) enum Number {
    Int(i32),
    Int64(i64),
    Float(f32),
    Double(f64),
}

// Checked properties can retain their last field directly. A numeric
// default or explicit target list needs neither an owned field name nor
// a full Value in the field pool. The preceding fields still use that pool.
enum Body {
    Fields { form: SpecForm, has_metadata: bool },
    Number(Number),
    Targets(Range<usize>),
}

struct Header {
    start: usize,
    /// Header holding the path prefix. A fully spelled path is its own prefix.
    prefix: usize,
    first_field: usize,
    body: Body,
}

#[derive(Default)]
pub(super) struct LayerSpecs {
    headers: Vec<Header>,
    text: String,
    target_text: String,
    targets: Vec<Target>,
    fields: Vec<Field>,
    occurrences: Vec<usize>,
    field_index: HashTable<usize>,
    custom: [Option<usize>; 2],
    variability: [Option<usize>; 2],
    hasher: DefaultHashBuilder,
}

// Repeated declaration fields and name lists occupy one value each.
// Every other value goes straight to the pool;
// the packer's typed caches handle their payloads, including float bit patterns.
#[derive(Clone, Copy)]
pub(super) enum Names<'a> {
    Stored(&'a [String]),
    Tokens(&'a [layerstack::TokenId], &'a layerstack::TokenInterner),
    Properties(&'a [crate::usda::save::Declaration<'a>]),
}

impl Names<'_> {
    fn as_names(&self) -> impl ExactSizeIterator<Item = &str> {
        let len = match self {
            Self::Stored(s) => s.len(),
            Self::Tokens(ids, _) => ids.len(),
            Self::Properties(properties) => properties.len(),
        };
        (0..len).map(move |i| match self {
            Self::Stored(s) => s[i].as_str(),
            Self::Tokens(ids, tokens) => tokens.resolve(ids[i]),
            Self::Properties(properties) => properties[i].name,
        })
    }
}
impl PartialEq for Names<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_names().eq(other.as_names())
    }
}
impl Eq for Names<'_> {}
impl Hash for Names<'_> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let names = self.as_names();
        names.len().hash(h);
        for n in names {
            n.hash(h);
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
enum CommonField<'a> {
    Specifier(u8),
    Variability(u8),
    Bool(bool),
    Token(&'a str),
    String(&'a str),
    Tokens(Names<'a>),
    Prepended(Names<'a>),
}

fn common_field(value: &Value) -> Option<CommonField<'_>> {
    Some(match value {
        Value::Specifier(s) => CommonField::Specifier(*s as u8),
        Value::Variability(v) => CommonField::Variability(*v as u8),
        Value::Bool(b) => CommonField::Bool(*b),
        Value::Token(t) => CommonField::Token(t),
        Value::String(s) => CommonField::String(s),
        Value::TokenVector(names) => CommonField::Tokens(Names::Stored(names)),
        Value::TokenListOp(op)
            if op.explicit.is_none()
                && op.added.is_empty()
                && op.appended.is_empty()
                && op.deleted.is_empty()
                && op.reordered.is_empty() =>
        {
            CommonField::Prepended(Names::Stored(&op.prepended))
        }
        _ => return None,
    })
}

impl SpecSink for LayerSpecs {
    fn begin(&mut self, path: impl AsRef<str> + Into<String>, form: SpecForm) {
        self.header(path.as_ref(), form, None);
    }

    fn path(&self) -> &str {
        let header = self.headers.last().expect("an open spec");
        debug_assert!(
            header.prefix == self.headers.len() - 1,
            "metadata uses a fully spelled path"
        );
        &self.text[header.start..]
    }

    fn metadata(&mut self, field: Field) {
        self.mark_metadata();
        self.field(field.name, field.value);
    }

    fn field(&mut self, name: impl AsRef<str> + Into<String>, value: Value) {
        // Every attribute repeats these two flags. Their four possible
        // fields need neither hashing nor a probe of the general pool.
        let flag = match (name.as_ref(), &value) {
            ("custom", Value::Bool(b)) => Some(&mut self.custom[usize::from(*b)]),
            ("variability", Value::Variability(v)) => Some(&mut self.variability[*v as usize]),
            _ => None,
        };
        if let Some(slot) = flag {
            if let Some(index) = *slot {
                self.occurrences.push(index);
                return;
            }
            *slot = Some(self.fields.len());
        } else if common_field(&value).is_some_and(|key| self.reuse(name.as_ref(), &key)) {
            return;
        }
        self.store(name, value);
    }
}

fn append_prim(
    text: &mut String,
    id: layerstack::PathId,
    paths: &layerstack::PathInterner,
    tokens: &layerstack::TokenInterner,
) {
    for &segment in paths.resolve(id).segments() {
        text.push('/');
        text.push_str(tokens.resolve(segment));
    }
}

impl LayerSpecs {
    fn mark_metadata(&mut self) {
        let Body::Fields { has_metadata, .. } =
            &mut self.headers.last_mut().expect("an open spec").body
        else {
            unreachable!("declarations have no metadata")
        };
        *has_metadata = true;
    }

    fn header(&mut self, part: &str, form: SpecForm, owner: Option<usize>) -> usize {
        let index = self.headers.len();
        self.headers.push(Header {
            start: self.text.len(),
            prefix: owner.unwrap_or(index),
            first_field: self.occurrences.len(),
            body: Body::Fields {
                form,
                has_metadata: false,
            },
        });
        self.text.push_str(part);
        index
    }

    pub(super) fn plain_prim(
        &mut self,
        id: layerstack::PathId,
        paths: &layerstack::PathInterner,
        tokens: &layerstack::TokenInterner,
    ) -> usize {
        let index = self.header("", SpecForm::Prim, None);
        append_prim(&mut self.text, id, paths, tokens);
        index
    }

    pub(super) fn property(&mut self, owner: usize, name: &str, form: SpecForm) {
        self.header(name, form, Some(owner));
    }

    pub(super) fn number_default(&mut self, value: Number) {
        self.headers.last_mut().expect("attribute").body = Body::Number(value);
    }

    pub(super) fn explicit_targets(
        &mut self,
        targets: &[layerstack::TargetPath],
        paths: &layerstack::PathInterner,
        tokens: &layerstack::TokenInterner,
    ) {
        let start = self.targets.len();
        self.headers.last_mut().expect("relationship").body =
            Body::Targets(start..start + targets.len());
        for target in targets {
            let text = &mut self.target_text;
            let start = text.len();
            append_prim(text, target.prim_path(), paths, tokens);
            let prim = start..text.len();
            if let Some(property) = target.property_path() {
                text.push_str(tokens.resolve(property.property()));
            }
            self.targets.push(Target {
                prim,
                end: text.len(),
            });
        }
    }

    fn part(&self, index: usize) -> &str {
        let end = self
            .headers
            .get(index + 1)
            .map_or(self.text.len(), |h| h.start);
        &self.text[self.headers[index].start..end]
    }

    /// Register the next slot on a miss so callers only copy a token when
    /// the new field will actually own it.
    fn reuse(&mut self, name: &str, key: &CommonField<'_>) -> bool {
        let hash = self.hasher.hash_one((name, key));
        if let Some(&found) = self.field_index.find(hash, |&i| {
            let f = &self.fields[i];
            f.name == name && common_field(&f.value).as_ref() == Some(key)
        }) {
            self.occurrences.push(found);
            return true;
        }
        self.field_index
            .insert_unique(hash, self.fields.len(), |&i| {
                let f = &self.fields[i];
                self.hasher
                    .hash_one((&f.name, common_field(&f.value).expect("indexed field")))
            });
        false
    }

    fn store(&mut self, name: impl Into<String>, value: Value) {
        self.occurrences.push(self.fields.len());
        self.fields.push(Field::new(name, value));
    }

    /// Name lists recur across prims of the same type. Probe with borrowed
    /// names so only distinct lists allocate strings in the field pool.
    pub(super) fn names(&mut self, field: &str, names: Names<'_>) {
        if !self.reuse(field, &CommonField::Tokens(names)) {
            self.store(
                field,
                Value::TokenVector(names.as_names().map(String::from).collect()),
            );
        }
    }

    /// Most applied schemas recur on many prims. Probe with the resolved
    /// names before allocating the individual tokens or their list op.
    pub(super) fn prepend_schemas(&mut self, names: Names<'_>) {
        self.mark_metadata();
        if !self.reuse("apiSchemas", &CommonField::Prepended(names)) {
            self.store(
                "apiSchemas",
                Value::TokenListOp(super::ListOp::prepend(
                    names.as_names().map(String::from).collect(),
                )),
            );
        }
    }

    pub(super) fn string(&mut self, name: &str, value: &str) {
        if !self.reuse(name, &CommonField::String(value)) {
            self.store(name, Value::String(value.into()));
        }
    }

    pub(super) fn token(&mut self, name: &str, token: &str) {
        if !self.reuse(name, &CommonField::Token(token)) {
            self.store(name, Value::Token(token.into()));
        }
    }
}

impl Specs for LayerSpecs {
    const VALIDATED_NAMESPACE: bool = true;
    fn number(&self, index: usize) -> Option<Number> {
        match self.headers[index].body {
            Body::Number(value) => Some(value),
            _ => None,
        }
    }
    fn targets(&self, index: usize) -> Option<(&str, &[Target])> {
        match &self.headers[index].body {
            Body::Targets(items) => Some((&self.target_text, &self.targets[items.clone()])),
            _ => None,
        }
    }
    fn check_field_names(&self, index: usize) -> bool {
        matches!(
            self.headers[index].body,
            Body::Fields {
                has_metadata: true,
                ..
            }
        )
    }
    fn retained_field_count(&self) -> usize {
        self.fields.len()
    }
    fn len(&self) -> usize {
        self.headers.len()
    }
    fn header(&self, index: usize) -> (SpecPath<'_>, SpecForm) {
        let header = &self.headers[index];
        (
            if header.prefix == index {
                SpecPath::Text(self.part(index))
            } else {
                SpecPath::Property {
                    prim: self.part(header.prefix),
                    name: self.part(index),
                }
            },
            match header.body {
                Body::Fields { form, .. } => form,
                Body::Targets(_) => SpecForm::Relationship,
                Body::Number(_) => SpecForm::Attribute,
            },
        )
    }
    fn fields(&self, index: usize) -> impl ExactSizeIterator<Item = (Option<usize>, &Field)> {
        let start = self.headers[index].first_field;
        let end = self
            .headers
            .get(index + 1)
            .map_or(self.occurrences.len(), |h| h.first_field);
        self.occurrences[start..end]
            .iter()
            .map(|&i| (Some(i), &self.fields[i]))
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The element tree a 1.38 `.mtlx` document is read into for its upgrade
//! ([`crate::upgrade`]): each element's category, name, attributes and
//! children in document order, as `MaterialX`'s own `Element` holds them,
//! so that the upgrade can rewrite a document exactly as `MaterialX`'s
//! `Document::upgradeVersion` does. It is then lowered to an
//! [`MtlxDocument`](crate::MtlxDocument).
//!
//! Names are kept as written, `prefix:local` included, as `MaterialX`
//! reads them (pugixml does no namespace processing), and the upgrade
//! matches categories and attributes by those names. Each name also
//! records where its local part starts, so that the lowering can look
//! names up as the reader of every other document does: by local name.
//!
//! The tree is read as `MaterialX`'s `elementFromXml` reads a document: a
//! child whose name a sibling already has is skipped with its subtree, and
//! a child without a name is named after its category
//! (`addChildOfCategory`). The elements a document's `<xi:include>`s bring
//! in are added first, as `documentFromXml` imports them, but as foreign
//! elements: the upgrade resolves connections to them and keeps clear of
//! their names, but neither rewrites nor lowers them.
//!
//! Strings borrow from the parsed XML until an edit replaces them.
//! Elements are kept in an arena; a removed element stays there, out of
//! its parent's children, and is never reached again.
//!
//! Reference: `MaterialX` 1.39.5 `source/MaterialXCore/Element.{h,cpp}`
//! (`Element`, `addChildOfCategory`, `createValidChildName`,
//! `setChildIndex`, `copyContentFrom`), `Util.cpp` (`incrementName`) and
//! `source/MaterialXFormat/XmlIo.cpp` (`elementFromXml`,
//! `documentFromXml`).

use alloc::{
    borrow::Cow,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::hash::{Hash, Hasher};

use hashbrown::{Equivalent, HashMap};

use crate::error::{MtlxError, MtlxErrorKind};

/// An element of a [`Tree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ElementId(u32);

/// The `MaterialX` class an element is created as. It follows from the
/// element's category and its parent when the element is added, and stays
/// when its category later changes (`Element::setCategory`), as in
/// `MaterialX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The `<materialx>` root, a graph element.
    Document,
    /// A `<nodegraph>`, a graph element.
    NodeGraph,
    /// Any category `MaterialX` registers no class for, inside a graph
    /// element.
    Node,
    /// An `<input>`, a port.
    Input,
    /// An `<output>`, a port.
    Output,
    /// Every other element.
    Other,
}

impl Kind {
    /// The class `Element::addChildOfCategory` creates a child of
    /// `category` as, under a parent of kind `parent`.
    fn of_child(category: &str, parent: Self) -> Self {
        match category {
            "nodegraph" => Self::NodeGraph,
            "input" => Self::Input,
            "output" => Self::Output,
            "materialx" => Self::Document,
            // The other classes `Element.cpp` registers a category for.
            "attributedef" | "backdrop" | "collection" | "comment" | "generic" | "geominfo"
            | "geomprop" | "geompropdef" | "implementation" | "look" | "lookgroup"
            | "materialassign" | "member" | "newline" | "nodedef" | "property"
            | "propertyassign" | "propertyset" | "propertysetassign" | "targetdef" | "token"
            | "typedef" | "unit" | "unitdef" | "unittypedef" | "variant" | "variantassign"
            | "variantset" | "visibility" => Self::Other,
            "node" => Self::Node,
            _ if parent.is_graph() => Self::Node,
            _ => Self::Other,
        }
    }

    /// Whether elements of this kind are `GraphElement`s.
    pub(crate) const fn is_graph(self) -> bool {
        matches!(self, Self::Document | Self::NodeGraph)
    }
}

/// A name as written, and where its local part starts: after the prefix
/// of a namespace the document declares, else at the start.
#[derive(Clone, Debug)]
pub(crate) struct Name<'a> {
    pub(crate) written: Cow<'a, str>,
    pub(crate) local: usize,
}

impl<'a> Name<'a> {
    /// A name without a prefix the lowering strips.
    pub(crate) fn plain(written: impl Into<Cow<'a, str>>) -> Self {
        Self {
            written: written.into(),
            local: 0,
        }
    }

    /// The name the lowering reads.
    pub(crate) fn local(&self) -> &str {
        &self.written[self.local..]
    }
}

/// An attribute, as written (the element's `name` apart).
#[derive(Clone, Debug)]
pub(crate) struct Attribute<'a> {
    pub(crate) name: Name<'a>,
    pub(crate) value: Cow<'a, str>,
}

/// One element: its category (the XML tag), name, attributes in the order
/// they were set, children in document order, and where it was read.
#[derive(Clone, Debug)]
pub(crate) struct Element<'a> {
    category: Name<'a>,
    /// The `name` attribute, or the name `addChildOfCategory` gave an
    /// element read without one; empty for the root.
    name: Cow<'a, str>,
    /// How many attributes precede the `name` attribute: the lowering's
    /// lookup of `name` finds a prefixed `name` attribute before it first.
    name_at: usize,
    kind: Kind,
    attributes: Vec<Attribute<'a>>,
    children: Vec<ElementId>,
    parent: Option<ElementId>,
    /// Byte offset in the source text of the element this one was read
    /// from, or was created for, for error positions.
    offset: usize,
    /// Brought in by an `<xi:include>`: seen, never rewritten or lowered.
    foreign: bool,
}

/// The key of a child by name: its parent and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ChildKey<'a>(ElementId, Cow<'a, str>);

impl Hash for ChildKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.as_ref().hash(state);
    }
}

/// A lookup of a child by name that borrows the name.
struct ChildLookup<'k>(ElementId, &'k str);

impl Hash for ChildLookup<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.hash(state);
    }
}

impl<'a> Equivalent<ChildKey<'a>> for ChildLookup<'_> {
    fn equivalent(&self, key: &ChildKey<'a>) -> bool {
        self.0 == key.0 && self.1 == key.1.as_ref()
    }
}

/// A `MaterialX` document's elements, rooted at [`Tree::ROOT`].
#[derive(Clone, Debug)]
pub(crate) struct Tree<'a> {
    elements: Vec<Element<'a>>,
    /// Each element's children by name.
    by_name: HashMap<ChildKey<'a>, ElementId>,
    /// For `createValidChildName` of a scope and base name: the first
    /// candidate not known to be taken. Removing or renaming a child of
    /// the scope forgets the scope's entries, as a name may come free.
    next_name: HashMap<(ElementId, String), String>,
}

impl<'a> Tree<'a> {
    /// The `<materialx>` element.
    pub(crate) const ROOT: ElementId = ElementId(0);

    /// A tree holding only its root, read from `offset`.
    pub(crate) fn new(attributes: Vec<Attribute<'a>>, offset: usize) -> Self {
        Self {
            elements: alloc::vec![Element {
                category: Name::plain("materialx"),
                name: Cow::Borrowed(""),
                name_at: attributes.len(),
                kind: Kind::Document,
                attributes,
                children: Vec::new(),
                parent: None,
                offset,
                foreign: false,
            }],
            by_name: HashMap::new(),
            next_name: HashMap::new(),
        }
    }

    fn element(&self, id: ElementId) -> &Element<'a> {
        &self.elements[id.0 as usize]
    }

    fn element_mut(&mut self, id: ElementId) -> &mut Element<'a> {
        &mut self.elements[id.0 as usize]
    }

    /// The category as written.
    pub(crate) fn category(&self, id: ElementId) -> &str {
        &self.element(id).category.written
    }

    /// The category the lowering reads: without a declared prefix.
    pub(crate) fn local_category(&self, id: ElementId) -> &str {
        self.element(id).category.local()
    }

    /// The element's name.
    pub(crate) fn name(&self, id: ElementId) -> &str {
        &self.element(id).name
    }

    pub(crate) fn kind(&self, id: ElementId) -> Kind {
        self.element(id).kind
    }

    pub(crate) fn parent(&self, id: ElementId) -> Option<ElementId> {
        self.element(id).parent
    }

    pub(crate) fn children(&self, id: ElementId) -> &[ElementId] {
        &self.element(id).children
    }

    pub(crate) fn offset(&self, id: ElementId) -> usize {
        self.element(id).offset
    }

    /// Whether the element came in through an `<xi:include>`.
    pub(crate) fn is_foreign(&self, id: ElementId) -> bool {
        self.element(id).foreign
    }

    /// `Element::getAttribute` by the name as written, `None` when
    /// absent; `name` is the element's name.
    pub(crate) fn attribute(&self, id: ElementId, key: &str) -> Option<&str> {
        let element = self.element(id);
        if key == "name" {
            return Some(&element.name);
        }
        element
            .attributes
            .iter()
            .find(|attribute| attribute.name.written == key)
            .map(|attribute| attribute.value.as_ref())
    }

    /// The attribute the lowering reads for `key`: the first whose local
    /// name is `key`, as `roxmltree` finds one, with the element's name
    /// in the place its `name` attribute was read.
    pub(crate) fn local_attribute(&self, id: ElementId, key: &str) -> Option<&str> {
        let element = self.element(id);
        let mut prefixed = element
            .attributes
            .iter()
            .enumerate()
            .filter(|(_, attribute)| attribute.name.local() == key);
        if key == "name" {
            return match prefixed.next() {
                Some((at, attribute)) if at < element.name_at => Some(&attribute.value),
                _ if element.parent.is_some() => Some(&element.name),
                _ => None,
            };
        }
        prefixed
            .next()
            .map(|(_, attribute)| attribute.value.as_ref())
    }

    /// `Element::getAttribute`: the attribute, or empty when absent.
    pub(crate) fn attr(&self, id: ElementId, key: &str) -> &str {
        self.attribute(id, key).unwrap_or_default()
    }

    /// `Element::hasAttribute`: whether it is authored, even empty.
    pub(crate) fn has_attribute(&self, id: ElementId, key: &str) -> bool {
        self.attribute(id, key).is_some()
    }

    /// `Element::setAttribute`: replaces the value in place, or appends.
    pub(crate) fn set_attribute(
        &mut self,
        id: ElementId,
        key: &'static str,
        value: impl Into<Cow<'a, str>>,
    ) {
        let value = value.into();
        let attributes = &mut self.element_mut(id).attributes;
        match attributes
            .iter_mut()
            .find(|attribute| attribute.name.written == key)
        {
            Some(attribute) => attribute.value = value,
            None => attributes.push(Attribute {
                name: Name::plain(key),
                value,
            }),
        }
    }

    /// `Element::removeAttribute`.
    pub(crate) fn remove_attribute(&mut self, id: ElementId, key: &str) {
        let element = self.element_mut(id);
        let mut at = 0;
        let mut name_at = element.name_at;
        element.attributes.retain(|attribute| {
            let keep = attribute.name.written != key;
            if !keep && at < name_at {
                name_at -= 1;
            }
            at += 1;
            keep
        });
        element.name_at = name_at;
    }

    /// Makes the element of `kind`, as `addChild<T>` creates a child of
    /// class `T` whatever its category.
    pub(crate) fn set_kind(&mut self, id: ElementId, kind: Kind) {
        self.element_mut(id).kind = kind;
    }

    /// `Element::setCategory`: the element keeps its kind.
    pub(crate) fn set_category(&mut self, id: ElementId, category: impl Into<Cow<'a, str>>) {
        self.element_mut(id).category = Name::plain(category);
    }

    /// `Element::getChild`: the child named `name`.
    pub(crate) fn child(&self, id: ElementId, name: &str) -> Option<ElementId> {
        self.by_name.get(&ChildLookup(id, name)).copied()
    }

    /// `Element::getChildOfType<T>`: the child named `name` when it is of
    /// `kind`.
    pub(crate) fn child_of_kind(&self, id: ElementId, name: &str, kind: Kind) -> Option<ElementId> {
        self.child(id, name)
            .filter(|&child| self.kind(child) == kind)
    }

    /// The children of `kind`, in order (`getChildrenOfType<T>`).
    pub(crate) fn children_of_kind(&self, id: ElementId, kind: Kind) -> Vec<ElementId> {
        self.children(id)
            .iter()
            .copied()
            .filter(|&child| self.kind(child) == kind)
            .collect()
    }

    /// `Element::getChildIndex`: where the child named `name` is.
    pub(crate) fn child_index(&self, id: ElementId, name: &str) -> Option<usize> {
        let child = self.child(id, name)?;
        self.children(id).iter().position(|&other| other == child)
    }

    /// `Element::setChildIndex`: moves `child` of `id` to `index`.
    pub(crate) fn set_child_index(&mut self, id: ElementId, child: ElementId, index: usize) {
        let children = &mut self.element_mut(id).children;
        if let Some(at) = children.iter().position(|&other| other == child)
            && index < children.len()
        {
            children.remove(at);
            children.insert(index, child);
        }
    }

    /// Reads a child as `elementFromXml` does: `None` when a sibling has
    /// its name already, and its subtree is skipped; without a name, it is
    /// named `createValidChildName(category + "1")`.
    pub(crate) fn push_read(
        &mut self,
        parent: ElementId,
        category: Name<'a>,
        name: Option<Name<'a>>,
        name_at: usize,
        attributes: Vec<Attribute<'a>>,
        offset: usize,
    ) -> Option<ElementId> {
        let name = match name {
            Some(name) => name.written,
            None => Cow::Owned(self.valid_child_name(parent, &format!("{}1", category.written))),
        };
        if self.child(parent, &name).is_some() {
            return None;
        }
        let kind = Kind::of_child(&category.written, self.kind(parent));
        Some(self.push(Element {
            category,
            name,
            name_at,
            kind,
            attributes,
            children: Vec::new(),
            parent: Some(parent),
            offset,
            foreign: false,
        }))
    }

    /// Adds an element an `<xi:include>` brings in, as `importLibrary`
    /// does: `None` when `parent` has a child of its name already.
    pub(crate) fn push_foreign(
        &mut self,
        parent: ElementId,
        category: impl Into<Cow<'a, str>>,
        name: impl Into<Cow<'a, str>>,
        attributes: Vec<Attribute<'a>>,
    ) -> Option<ElementId> {
        let name = name.into();
        if name.is_empty() || self.child(parent, &name).is_some() {
            return None;
        }
        let category = Name::plain(category);
        let kind = Kind::of_child(&category.written, self.kind(parent));
        let offset = self.offset(parent);
        Some(self.push(Element {
            category,
            name,
            name_at: 0,
            kind,
            attributes,
            children: Vec::new(),
            parent: Some(parent),
            offset,
            foreign: true,
        }))
    }

    fn push(&mut self, element: Element<'a>) -> ElementId {
        let id = ElementId(u32::try_from(self.elements.len()).unwrap_or(u32::MAX));
        if let Some(parent) = element.parent {
            self.element_mut(parent).children.push(id);
            self.by_name
                .insert(ChildKey(parent, element.name.clone()), id);
        }
        self.elements.push(element);
        id
    }

    /// `Element::addChildOfCategory`: a new last child of `parent`,
    /// refused when a child already has `name`.
    pub(crate) fn add_child(
        &mut self,
        parent: ElementId,
        category: impl Into<Cow<'a, str>>,
        name: impl Into<Cow<'a, str>>,
    ) -> Result<ElementId, MtlxError> {
        let name = name.into();
        if self.child(parent, &name).is_some() {
            return Err(MtlxError::new(
                MtlxErrorKind::DuplicateName,
                format!("upgrading to MaterialX 1.39: child name `{name}` is not unique"),
            )
            .at_element(self.path(parent)));
        }
        let category = Name::plain(category);
        let kind = Kind::of_child(&category.written, self.kind(parent));
        let offset = self.offset(parent);
        Ok(self.push(Element {
            category,
            name,
            name_at: 0,
            kind,
            attributes: Vec::new(),
            children: Vec::new(),
            parent: Some(parent),
            offset,
            foreign: false,
        }))
    }

    /// `Element::setName`: refused when a sibling already has `name`.
    pub(crate) fn rename(&mut self, id: ElementId, name: &'static str) -> Result<(), MtlxError> {
        let Some(parent) = self.parent(id) else {
            return Ok(());
        };
        if self.child(parent, name).is_some_and(|other| other != id) {
            return Err(MtlxError::new(
                MtlxErrorKind::DuplicateName,
                format!("upgrading to MaterialX 1.39: element name `{name}` is not unique"),
            )
            .at_element(self.path(parent)));
        }
        let old = core::mem::replace(&mut self.element_mut(id).name, Cow::Borrowed(name));
        self.by_name.remove(&ChildLookup(parent, &old));
        self.by_name
            .insert(ChildKey(parent, Cow::Borrowed(name)), id);
        self.forget_names(parent);
        Ok(())
    }

    /// Takes `child` out of `parent`'s children (`Element::removeChild`).
    pub(crate) fn remove_child(&mut self, parent: ElementId, child: ElementId) {
        self.element_mut(parent)
            .children
            .retain(|&other| other != child);
        let name = self.element(child).name.clone();
        if self.child(parent, &name) == Some(child) {
            self.by_name.remove(&ChildLookup(parent, &name));
        }
        self.forget_names(parent);
    }

    fn forget_names(&mut self, parent: ElementId) {
        if !self.next_name.is_empty() {
            self.next_name.retain(|(scope, _), _| *scope != parent);
        }
    }

    /// `Element::createValidChildName`: `name` with characters a name may
    /// not hold replaced by `_`, then incremented (`incrementName`) until
    /// no child of `id` has it. The search resumes where the last one for
    /// the same scope and name stopped.
    pub(crate) fn valid_child_name(&mut self, id: ElementId, name: &str) -> String {
        let base: String = if name.is_empty() {
            String::from("_")
        } else {
            name.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == ':' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        let key = (id, base);
        let mut candidate = self
            .next_name
            .get(&key)
            .cloned()
            .unwrap_or_else(|| key.1.clone());
        while self.child(id, &candidate).is_some() {
            candidate = increment_name(&candidate);
        }
        self.next_name.insert(key, candidate.clone());
        candidate
    }

    /// `Element::copyContentFrom`: `dest` takes `source`'s attributes, and
    /// a copy of each child of `source` it has no child of that name for.
    pub(crate) fn copy_content(
        &mut self,
        dest: ElementId,
        source: ElementId,
    ) -> Result<(), MtlxError> {
        let attributes = self.element(source).attributes.clone();
        let element = self.element_mut(dest);
        element.name_at = attributes.len();
        element.attributes = attributes;
        for child in self.children(source).to_vec() {
            let name = self.name(child).to_string();
            if self.child(dest, &name).is_some() {
                continue;
            }
            let category = self.element(child).category.written.clone();
            let copy = self.add_child(dest, category, name)?;
            self.copy_content(copy, child)?;
        }
        Ok(())
    }

    /// `Element::getAncestorOfType<GraphElement>`: the element itself when
    /// it is a graph, else its nearest graph ancestor.
    pub(crate) fn graph_of(&self, id: ElementId) -> Option<ElementId> {
        let mut current = Some(id);
        while let Some(element) = current {
            if self.kind(element).is_graph() {
                return Some(element);
            }
            current = self.parent(element);
        }
        None
    }

    /// `Element::getNamespace` at or above `id`: the nearest non-empty
    /// `namespace`, which `Element::getQualifiedName` qualifies names with.
    pub(crate) fn namespace_in_scope(&self, id: ElementId) -> Option<&str> {
        let mut current = Some(id);
        while let Some(element) = current {
            let namespace = self.attr(element, "namespace");
            if !namespace.is_empty() {
                return Some(namespace);
            }
            current = self.parent(element);
        }
        None
    }

    /// `Element::getQualifiedName`: `name` in the namespace of the nearest
    /// element at or above `id` that declares one.
    pub(crate) fn qualified_name(&self, id: ElementId, name: &str) -> String {
        qualify(self.namespace_in_scope(id), name).into_owned()
    }

    /// `Element::resolveNameReference<T>`: the child of `scope` (the root
    /// when `None`) of `kind` named `name` qualified at `from`, or named
    /// `name` itself.
    pub(crate) fn resolve_reference(
        &self,
        from: ElementId,
        name: &str,
        kind: Kind,
        scope: Option<ElementId>,
    ) -> Option<ElementId> {
        let scope = scope.unwrap_or(Self::ROOT);
        self.child_of_kind(scope, &self.qualified_name(from, name), kind)
            .or_else(|| self.child_of_kind(scope, name, kind))
    }

    /// The attributes as written, in order.
    #[cfg(test)]
    pub(crate) fn attributes(&self, id: ElementId) -> impl Iterator<Item = (&str, &str)> {
        self.element(id)
            .attributes
            .iter()
            .map(|attribute| (attribute.name.written.as_ref(), attribute.value.as_ref()))
    }

    /// The element's name path, for error context (`getNamePath`).
    pub(crate) fn path(&self, id: ElementId) -> String {
        let mut names = Vec::new();
        let mut current = Some(id);
        while let Some(element) = current {
            if element != Self::ROOT {
                names.push(self.name(element));
            }
            current = self.parent(element);
        }
        names.reverse();
        names.join("/")
    }
}

/// `Element::getQualifiedName` with `namespace` in scope: `namespace:name`,
/// or `name` when it is already qualified with `namespace` or there is
/// none.
pub(crate) fn qualify<'n>(namespace: Option<&str>, name: &'n str) -> Cow<'n, str> {
    match namespace.filter(|namespace| !namespace.is_empty()) {
        Some(namespace)
            if name
                .split_once(':')
                .is_none_or(|(prefix, _)| prefix != namespace) =>
        {
            Cow::Owned(format!("{namespace}:{name}"))
        }
        _ => Cow::Borrowed(name),
    }
}

/// `MaterialX`'s `incrementName`: one more than a trailing number, or `2`
/// appended.
fn increment_name(name: &str) -> String {
    let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let suffix = &name[prefix.len()..];
    match suffix.parse::<u64>() {
        Ok(number) => format!("{prefix}{}", number.saturating_add(1)),
        Err(_) => format!("{name}2"),
    }
}

#[cfg(test)]
mod tests {
    use alloc::{borrow::Cow, format, vec::Vec};

    use super::{Name, Tree, increment_name};

    #[test]
    fn names_increment_as_materialx_increments_them() {
        assert_eq!(increment_name("swizzle"), "swizzle2");
        assert_eq!(increment_name("swizzle2"), "swizzle3");
        assert_eq!(increment_name("node9"), "node10");
        assert_eq!(increment_name("n007"), "n8");
    }

    #[test]
    fn child_names_skip_every_kind_of_sibling() {
        let mut tree = Tree::new(Vec::new(), 0);
        let graph = tree
            .add_child(Tree::ROOT, "nodegraph", "NG")
            .expect("unique");
        tree.add_child(graph, "input", "convert").expect("unique");
        tree.add_child(graph, "constant", "convert2")
            .expect("unique");
        assert_eq!(tree.valid_child_name(graph, "convert"), "convert3");
        assert_eq!(tree.valid_child_name(graph, "a-b c"), "a_b_c");
        assert!(
            tree.add_child(graph, "input", Cow::Borrowed("convert"))
                .is_err()
        );
    }

    #[test]
    fn a_freed_name_is_the_first_free_again() {
        let mut tree = Tree::new(Vec::new(), 0);
        let first = tree
            .add_child(Tree::ROOT, "constant", "swizzle")
            .expect("unique");
        let name = tree.valid_child_name(Tree::ROOT, "swizzle");
        tree.add_child(Tree::ROOT, "constant", name)
            .expect("unique");
        assert_eq!(tree.valid_child_name(Tree::ROOT, "swizzle"), "swizzle3");
        tree.remove_child(Tree::ROOT, first);
        assert_eq!(tree.valid_child_name(Tree::ROOT, "swizzle"), "swizzle");
    }

    #[test]
    fn generated_names_stay_near_linear_in_a_wide_scope() {
        // Each search resumes where the last stopped: ten thousand names
        // take ten thousand probes, not fifty million.
        let mut tree = Tree::new(Vec::new(), 0);
        for _ in 0..10_000 {
            let name = tree.valid_child_name(Tree::ROOT, "swizzle");
            tree.add_child(Tree::ROOT, "extract", name).expect("unique");
        }
        assert_eq!(tree.children(Tree::ROOT).len(), 10_000);
        assert_eq!(
            tree.valid_child_name(Tree::ROOT, "swizzle"),
            format!("swizzle{}", 10_001)
        );
    }

    #[test]
    fn reading_skips_taken_names_and_names_unnamed_elements() {
        let mut tree = Tree::new(Vec::new(), 0);
        let read = |tree: &mut Tree<'_>, name: Option<&'static str>| {
            tree.push_read(
                Tree::ROOT,
                Name::plain("atan2"),
                name.map(Name::plain),
                0,
                Vec::new(),
                0,
            )
        };
        assert!(read(&mut tree, Some("a")).is_some());
        assert!(read(&mut tree, Some("a")).is_none());
        let unnamed = read(&mut tree, None).expect("named");
        assert_eq!(tree.name(unnamed), "atan21");
    }
}

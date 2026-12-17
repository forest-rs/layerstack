// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Layered sparse opinion resolution over typed addresses.
//!
//! Often several sources have a say in the same value: built-in defaults, a
//! project file, a user's override. Merging them into one map loses
//! information. You can no longer remove the override and get the default
//! back, or ask why a value is what it is. `opinionated` keeps each source's
//! input separate and computes the result when you ask for it. Removing an
//! opinion uncovers whatever was under it, and any result can be explained
//! source by source.
//!
//! The crate knows nothing about what your values mean. Addresses, fields,
//! values and provenance are your own types. It does not model namespaces,
//! schemas, references, variants or storage formats.
//!
//! The crate requires Rust **1.89** or later and is always `no_std` with
//! `alloc`; callers need an allocator. It has one feature, `hash-tables`, on by
//! default, which depends on `hashbrown` to hash long lists so list edits take
//! linear time (see [Features](#features)).
//!
//! # Features
//!
//! - `hash-tables` (default): list-op edits ([`ListOp::apply_to`],
//!   [`resolve_list_chain`], [`apply_list_order`] and the list resolvers built
//!   on them) scan short lists and hash long ones, taking time linear in the
//!   lengths of the list and of its authored items. A lookup scans while its
//!   scans make at most 1,024 comparisons in all, and hashes beyond that.
//!   Without the feature every lookup scans: results are the same, but an
//!   edit naming `k` items over a list of `n` items takes `O(n * k)` time,
//!   quadratic for long lists. The API is the same either way: list items
//!   need `Hash` with or without the feature, so turning it on or off never
//!   changes which item types compile.
//!
//! # Concepts
//!
//! An **opinion** is what one source says about one value: "set it to
//! `dark`", "append these items", "overwrite element 3", or "there is no
//! value". A **layer** is a source of opinions. Layers have a fixed
//! **strength** order, and when opinions disagree the stronger one wins.
//!
//! A **chain** is all the opinions about one value, strongest first. Every
//! resolve function in the crate folds a chain, and every one of them expects
//! the strongest opinion first.
//!
//! A **dense** opinion is a complete value. A **sparse** opinion is an edit
//! that needs a value underneath it: a list append, an array write. Resolution
//! walks the chain from the strongest end, collecting sparse edits until it
//! reaches a dense value, then applies the edits to that value, weakest edit
//! first. Opinions below the dense value do not contribute. The plain chain
//! resolvers stop reading there; [`resolve_ordered_chain_report`] (also used by
//! [`SparseComposer::explain`]) reads the whole chain to explain hidden opinions.
//!
//! A **block** says the value is deliberately unset. The walk stops there.
//! Sparse edits stronger than the block still apply, to the seed.
//!
//! The **seed** (or **fallback**) is what sparse edits apply to when the chain
//! has no dense value: an empty list, or a default your schema supplies. It is
//! not an opinion and carries no provenance.
//!
//! **Provenance** is whatever you attach to an opinion so you can find it again:
//! a file path, a layer id, an index into your own storage. The crate copies
//! it into results and reports and never inspects it.
//!
//! # Choosing an API
//!
//! - [`SparseComposer`] holds opinions for you, keyed by layer and
//!   `(address, field)`. Use it when you don't already store opinions
//!   somewhere else.
//! - [`resolve_ordered_chain`] resolves [`OpinionOp`] chains you already store,
//!   for example opinions read from files. Use
//!   [`resolve_ordered_chain_report`] when you need to explain the result.
//! - [`OpinionFamily`] and [`resolve_family_chain`] resolve values the
//!   built-in [`OpinionOp`] can't express. You describe which of your
//!   operations are dense, sparse or blocks, and how an edit applies; the
//!   crate does the walk.
//! - [`DictionaryAdapter`] and [`combine_dictionary_chain`] merge nested
//!   dictionaries stored in your own value type. [`OpinionOp::Dictionary`]
//!   and [`DictionaryFamily`] only merge the top level ([`ShallowOverlay`]).
//! - [`ArrayEdit<T>`] patches arrays by index without restating them. It works
//!   on its own or as the sparse edit of an [`OpinionFamily`].
//! - [`TemporalPlanner`] lines up sources that each have keys at different
//!   times, so animated values can be resolved before they are interpolated.
//! - [`resolve_list_chain`] reads [`ListOp`]s strongest first up to an
//!   explicit replacement, then folds the visible edits weakest first.
//!   [`resolve_list_chain_report`] also explains hidden operations.
//! - To trace one key through the layers, use [`ListOp::edits`] and
//!   [`ListEdit::effect_on`]. Use [`SourcedList`] to keep the last author
//!   of each surviving key. Both take edits weakest first.
//! - [`apply_list_order`] reorders runs in an existing list.
//!
//! Each resolve function has a `_report` variant that also returns events
//! saying how each opinion was used. The plain variants skip that work.
//! On [`SparseComposer`], use [`explain`](SparseComposer::explain) alongside
//! [`resolve`](SparseComposer::resolve), or
//! [`explain_with_fallback`](SparseComposer::explain_with_fallback) alongside
//! [`resolve_with_fallback`](SparseComposer::resolve_with_fallback).
//!
//! | Entry point | Result | Report |
//! | --- | --- | --- |
//! | [`SparseComposer::resolve`], [`resolve_ordered_chain`] | [`Resolution`] | [`ResolutionReport`] |
//! | [`resolve_family_chain`] | [`FamilyResolution`] | [`FamilyReport`] |
//! | [`resolve_list_chain`] | `Vec<T>` | [`ListReport`] |
//! | [`combine_dictionary_chain`] | `Vec<(K, V)>` | [`DictionaryReport`] |
//!
//! Layer order, the choice of family and the meaning of provenance are always
//! yours to decide.
//!
//! # More examples
//!
//! The crate's integration tests are written as small applications and are a
//! good place to see the pieces used together:
//!
//! - [`settings_profiles.rs`] layers application settings and explains them.
//! - [`document_metadata.rs`] uses the same composer for document metadata.
//! - [`custom_family.rs`] implements an [`OpinionFamily`] from scratch.
//! - [`dictionary_combine.rs`] merges nested dictionaries through an adapter.
//!
//! [`settings_profiles.rs`]: https://github.com/forest-rs/layerstack/blob/main/opinionated/tests/settings_profiles.rs
//! [`document_metadata.rs`]: https://github.com/forest-rs/layerstack/blob/main/opinionated/tests/document_metadata.rs
//! [`custom_family.rs`]: https://github.com/forest-rs/layerstack/blob/main/opinionated/tests/custom_family.rs
//! [`dictionary_combine.rs`]: https://github.com/forest-rs/layerstack/blob/main/opinionated/tests/dictionary_combine.rs
//!
//! # Stored opinions
//!
//! Each layer holds at most one opinion per `(address, field)` key; setting an
//! opinion again in the same layer replaces the previous one. Resolution
//! distinguishes a key with no opinions ([`Resolution::Absent`]) from a key
//! whose strongest opinion suppresses the value ([`Resolution::Blocked`]).
//!
//! # Example
//!
//! ```
//! use opinionated::{OpinionOp, SparseComposer};
//!
//! #[derive(Clone, Copy, Debug, Eq, PartialEq)]
//! enum Layer {
//!     Project,
//!     Defaults,
//! }
//!
//! #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
//! enum Address {
//!     Workspace,
//! }
//!
//! #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
//! enum Field {
//!     Theme,
//! }
//!
//! type Composer =
//!     SparseComposer<Layer, Address, Field, &'static str, &'static str, &'static str, &'static str>;
//!
//! let mut composer = Composer::try_new([Layer::Project, Layer::Defaults]).unwrap();
//!
//! composer
//!     .set_opinion(
//!         Layer::Defaults,
//!         Address::Workspace,
//!         Field::Theme,
//!         OpinionOp::Set("light"),
//!         "defaults",
//!     )
//!     .unwrap();
//! composer
//!     .set_opinion(
//!         Layer::Project,
//!         Address::Workspace,
//!         Field::Theme,
//!         OpinionOp::Set("dark"),
//!         "project",
//!     )
//!     .unwrap();
//!
//! let resolved = composer
//!     .resolve(Address::Workspace, Field::Theme)
//!     .resolved()
//!     .unwrap();
//! assert_eq!(resolved.value.as_scalar(), Some(&"dark"));
//! assert_eq!(resolved.provenance, "project");
//!
//! // Retracting an opinion restores inheritance from weaker layers.
//! composer
//!     .remove_opinion(Layer::Project, Address::Workspace, Field::Theme)
//!     .unwrap();
//! let inherited = composer
//!     .resolve(Address::Workspace, Field::Theme)
//!     .resolved()
//!     .unwrap();
//! assert_eq!(inherited.value.as_scalar(), Some(&"light"));
//! ```

#![no_std]

extern crate alloc;

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::{borrow::Borrow, fmt, hash::Hash};

mod array_edit;
mod dictionary;
mod family;
mod list_edit;
mod list_item;
mod list_order;
mod temporal;

pub use list_edit::append_missing;
use list_edit::{Occurrence, Positions};
pub use list_item::{ListEdit, ListItemEffect, SourcedList};
pub use list_order::{apply_list_order, apply_list_order_by_key};

pub use temporal::{SamplePick, TemporalMode, TemporalPlanner, TemporalSample, TemporalSelection};

pub use array_edit::{ArrayEdit, ArrayEditOp, ArrayEditOperand, ArrayFill, ArrayIndex, FillWith};
pub use dictionary::{
    DictionaryAdapter, DictionaryEvent, DictionaryReport, ShallowOverlay, combine_dictionaries,
    combine_dictionary_chain, combine_dictionary_chain_report,
};
pub use family::{
    DictionaryFamily, FamilyBase, FamilyEvent, FamilyMember, FamilyReport, FamilyResolution,
    ListFamily, OpinionFamily, ScalarFamily, resolve_family_chain, resolve_family_chain_report,
};

/// A stable key for resolving one field on one address.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OpinionKey<A, F> {
    /// The composed object, row, entity, or other domain address.
    pub address: A,
    /// The field being resolved on the address.
    pub field: F,
}

impl<A, F> OpinionKey<A, F> {
    /// Creates a new opinion key.
    #[must_use]
    pub const fn new(address: A, field: F) -> Self {
        Self { address, field }
    }
}

/// An ordered unique-list edit.
///
/// `ListOp` is intentionally small: explicit replaces the whole list, deletes
/// remove matching items, add inserts items the list lacks at the back (the
/// legacy `add`), prepend inserts items at the front, append inserts items
/// at the back, and reorder moves the items it names into its order.
/// Prepending or appending an existing item moves it to the requested
/// position; adding one leaves it where it is.
///
/// An authored `explicit` list makes the other edits spurious: applying the
/// operation keeps the first occurrence of each explicit item, in authored
/// order, matching OpenUSD's `SdfListOp::_AddKeys`. AOUSD Core §6.6.3.2
/// requires unique item sequences; first-occurrence normalization of duplicate
/// input is OpenUSD compatibility behavior, not a rule for valid spec inputs.
///
/// Build one from the list it authors, [`ListOp::explicit`],
/// [`ListOp::prepended`], [`ListOp::appended`], [`ListOp::deleted`],
/// [`ListOp::added`] or [`ListOp::reordered`], adding the others with the
/// `with_` builders; read
/// every item it names with [`ListOp::items`]. To inspect the edits that
/// take effect, see [`ListOp::edits`].
///
/// New kinds of edit may be added in minor releases, so the struct is
/// `#[non_exhaustive]`: its fields stay public to read and assign, but it
/// is built with [`ListOp::new`] and the constructors and builders above
/// rather than a struct literal, and a pattern that destructures it needs
/// `..`.
///
/// ```
/// use opinionated::ListOp;
/// let op = ListOp::prepended(vec![1, 2])
///     .with_appended(vec![5])
///     .with_deleted(vec![3]);
/// assert_eq!(op.apply_to(&[3, 4]), vec![1, 2, 4, 5]);
///
/// // An explicit list that may be absent is assigned to the field.
/// let mut op = ListOp::deleted(vec![1]);
/// op.explicit = Some(vec![2]);
/// assert_eq!(op.apply_to(&[1]), vec![2]);
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct ListOp<T> {
    /// Optional explicit list replacement. Application keeps only the first
    /// occurrence of each item. When present, the other edits are spurious.
    pub explicit: Option<Vec<T>>,
    /// Items to move or insert at the front, in authored order.
    pub prepend: Vec<T>,
    /// Items to move or insert at the back, in authored order.
    pub append: Vec<T>,
    /// Items to delete before prepends/appends are applied.
    pub delete: Vec<T>,
    /// Items to insert at the back, after the deletes, when the list does
    /// not hold them yet: the legacy `add`, which moves no item.
    pub add: Vec<T>,
    /// The order to move the items it names into, after the other edits
    /// (see [`ListOp::apply_to`]).
    pub reorder: Vec<T>,
}

impl<T> Default for ListOp<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ListOp<T> {
    /// An operation that edits nothing: applying it leaves any list as it
    /// is.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            explicit: None,
            prepend: Vec::new(),
            append: Vec::new(),
            delete: Vec::new(),
            add: Vec::new(),
            reorder: Vec::new(),
        }
    }

    /// An operation that replaces the whole list with `items`.
    #[must_use]
    pub const fn explicit(items: Vec<T>) -> Self {
        Self {
            explicit: Some(items),
            prepend: Vec::new(),
            append: Vec::new(),
            delete: Vec::new(),
            add: Vec::new(),
            reorder: Vec::new(),
        }
    }

    /// An operation that moves or inserts `items` at the front, in order.
    #[must_use]
    pub const fn prepended(items: Vec<T>) -> Self {
        Self {
            explicit: None,
            prepend: items,
            append: Vec::new(),
            delete: Vec::new(),
            add: Vec::new(),
            reorder: Vec::new(),
        }
    }

    /// An operation that moves or inserts `items` at the back, in order.
    #[must_use]
    pub const fn appended(items: Vec<T>) -> Self {
        Self {
            explicit: None,
            prepend: Vec::new(),
            append: items,
            delete: Vec::new(),
            add: Vec::new(),
            reorder: Vec::new(),
        }
    }

    /// An operation that deletes `items`.
    #[must_use]
    pub const fn deleted(items: Vec<T>) -> Self {
        Self {
            explicit: None,
            prepend: Vec::new(),
            append: Vec::new(),
            delete: items,
            add: Vec::new(),
            reorder: Vec::new(),
        }
    }

    /// An operation that inserts at the back the items of `items` a list
    /// does not hold yet (the legacy `add`; see [`ListOp::apply_to`]).
    #[must_use]
    pub const fn added(items: Vec<T>) -> Self {
        Self {
            explicit: None,
            prepend: Vec::new(),
            append: Vec::new(),
            delete: Vec::new(),
            add: items,
            reorder: Vec::new(),
        }
    }

    /// An operation that moves the items of `items` a list holds into the
    /// order of `items` (see [`ListOp::apply_to`]).
    #[must_use]
    pub const fn reordered(items: Vec<T>) -> Self {
        Self {
            explicit: None,
            prepend: Vec::new(),
            append: Vec::new(),
            delete: Vec::new(),
            add: Vec::new(),
            reorder: items,
        }
    }

    /// This operation with `items` as its explicit list, which replaces
    /// the whole list and makes the other edits spurious.
    #[must_use]
    pub fn with_explicit(mut self, items: Vec<T>) -> Self {
        self.explicit = Some(items);
        self
    }

    /// This operation with `items` as the items it moves or inserts at the
    /// front.
    #[must_use]
    pub fn with_prepended(mut self, items: Vec<T>) -> Self {
        self.prepend = items;
        self
    }

    /// This operation with `items` as the items it moves or inserts at the
    /// back.
    #[must_use]
    pub fn with_appended(mut self, items: Vec<T>) -> Self {
        self.append = items;
        self
    }

    /// This operation with `items` as the items it deletes.
    #[must_use]
    pub fn with_deleted(mut self, items: Vec<T>) -> Self {
        self.delete = items;
        self
    }

    /// This operation with `items` as the items it adds.
    #[must_use]
    pub fn with_added(mut self, items: Vec<T>) -> Self {
        self.add = items;
        self
    }

    /// This operation with `items` as the order it moves items into.
    #[must_use]
    pub fn with_reordered(mut self, items: Vec<T>) -> Self {
        self.reorder = items;
        self
    }

    /// Adds `other`, authored by the same spec, to this operation: its
    /// explicit list, if any, replaces this one's, and its edits follow
    /// this one's in each list.
    pub fn merge(&mut self, other: Self) {
        if other.explicit.is_some() {
            self.explicit = other.explicit;
        }
        self.prepend.extend(other.prepend);
        self.append.extend(other.append);
        self.delete.extend(other.delete);
        self.add.extend(other.add);
        self.reorder.extend(other.reorder);
    }

    /// Whether the operation authors nothing: no explicit list, however
    /// short, and no edit.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.explicit.is_none() && self.items().next().is_none()
    }

    /// Every item the operation names, in every list: the explicit list,
    /// then the deleted, added, prepended, appended and reordered items.
    pub fn items(&self) -> impl Iterator<Item = &T> {
        self.explicit
            .iter()
            .flatten()
            .chain(&self.delete)
            .chain(&self.add)
            .chain(&self.prepend)
            .chain(&self.append)
            .chain(&self.reorder)
    }

    /// Every item the operation can put into a list: the explicit list,
    /// then the added, prepended and appended items. Deleted and reordered
    /// items only name items a list may hold.
    pub fn inserted_items(&self) -> impl Iterator<Item = &T> {
        self.explicit
            .iter()
            .flatten()
            .chain(&self.add)
            .chain(&self.prepend)
            .chain(&self.append)
    }

    /// The lists of [`Self::inserted_items`], mutably.
    pub fn inserted_lists_mut(&mut self) -> impl Iterator<Item = &mut Vec<T>> {
        self.explicit
            .iter_mut()
            .chain([&mut self.add, &mut self.prepend, &mut self.append])
    }

    /// Every list of the operation, mutably, in the order of
    /// [`Self::items`].
    pub fn lists_mut(&mut self) -> impl Iterator<Item = &mut Vec<T>> {
        self.explicit.iter_mut().chain([
            &mut self.delete,
            &mut self.add,
            &mut self.prepend,
            &mut self.append,
            &mut self.reorder,
        ])
    }

    /// The same operation over other items: each list mapped by `f`.
    #[must_use]
    pub fn map_lists<'a, U>(&'a self, mut f: impl FnMut(&'a [T]) -> Vec<U>) -> ListOp<U> {
        ListOp {
            explicit: self.explicit.as_deref().map(&mut f),
            prepend: f(&self.prepend),
            append: f(&self.append),
            delete: f(&self.delete),
            add: f(&self.add),
            reorder: f(&self.reorder),
        }
    }
}

impl<T: Clone + Eq + Hash> ListOp<T> {
    /// Applies this list operation to `base`: an explicit list replaces
    /// it; otherwise the deleted items are removed, the added items the
    /// list lacks inserted at the back, the prepended and appended items
    /// moved or inserted, and then the items the reorder names moved into
    /// its order.
    ///
    /// A reorder keeps each item it names together with the items that
    /// follow it up to the next item it names, and moves those runs into
    /// its order, after every item that precedes the first item it names;
    /// items it names that the list does not hold are ignored.
    ///
    /// Each edit takes time linear in the lengths of the list and of its
    /// authored items: short lists are scanned and long ones hashed. Without
    /// the `hash-tables` feature every list is scanned, which is quadratic
    /// for long lists (see [Features](crate#features)).
    ///
    /// Spec: AOUSD Core §6.6.3 (list ops). OpenUSD:
    /// `SdfListOp::ApplyOperations`, `_AddKeys` and `_ReorderKeysHelper` in
    /// `pxr/usd/sdf/listOp.cpp`.
    #[must_use]
    pub fn apply_to(&self, base: &[T]) -> Vec<T> {
        let mut out = if self.explicit.is_some() {
            Vec::new()
        } else {
            base.to_vec()
        };
        self.apply_in_place(&mut out);
        out
    }

    /// Applies this operation to an owned result, retaining its allocation.
    ///
    /// This has the same semantics as [`Self::apply_to`], but does not clone
    /// unchanged elements. Only authored elements inserted or replaced by
    /// this operation are cloned. An explicit list replaces the result and
    /// makes the operation's other edits spurious. Repeated explicit items
    /// are skipped, retaining first-occurrence order.
    pub fn apply_in_place(&self, out: &mut Vec<T>) {
        if let Some(explicit) = &self.explicit {
            // AOUSD Core §6.6.3.2 requires unique sequences. For duplicate
            // input, match OpenUSD SdfListOp::ApplyOperations / _AddKeys:
            // preserve first-occurrence order without changing authored data.
            out.clear();
            out.reserve(explicit.len());
            append_missing(out, explicit);
            return;
        }

        // OpenUSD's order: `_DeleteKeys`, `_AddKeys`, `_PrependKeys`,
        // `_AppendKeys`, `_ReorderKeys`. OpenUSD maps an item the list
        // repeats to its last copy and deletes or moves only that one; here
        // every copy is deleted or moved.
        if !self.delete.is_empty() {
            Positions::new(&self.delete, Occurrence::First, out.len()).remove_from(out);
        }
        if !self.add.is_empty() {
            append_missing(out, &self.add);
        }
        if !self.prepend.is_empty() {
            list_edit::move_to_front(out, &self.prepend);
        }
        if !self.append.is_empty() {
            list_edit::move_to_back(out, &self.append);
        }
        if !self.reorder.is_empty() {
            apply_list_order(out, &self.reorder);
        }
    }

    /// The one operation that edits any list as applying `weaker` and then
    /// this operation does, if there is one.
    ///
    /// An explicit list composes over anything, and an operation without
    /// added or reordered items composes over an explicit list. Otherwise
    /// both operations may only delete, prepend and append: an add or a
    /// reorder depends on the list it edits, so no single operation stands
    /// for it over every list, and this returns `None`.
    ///
    /// Each list of the result is built in one pass over the authored items:
    /// short lists are scanned and long ones hashed (only scanned, and
    /// quadratic, without the `hash-tables` feature).
    ///
    /// Spec: AOUSD Core §6.6.3 (list ops). OpenUSD:
    /// `SdfListOp::ApplyOperations(const SdfListOp&)` in
    /// `pxr/usd/sdf/listOp.cpp`, which keeps repeated authored items as
    /// they are.
    ///
    /// ```
    /// use opinionated::ListOp;
    /// let weak = ListOp::appended(vec![1, 2]);
    /// let strong = ListOp::prepended(vec![2]).with_deleted(vec![3]);
    /// let op = strong.compose_over(&weak).unwrap();
    /// assert_eq!(op.apply_to(&[3, 4]), strong.apply_to(&weak.apply_to(&[3, 4])));
    /// assert_eq!(op, ListOp::prepended(vec![2]).with_appended(vec![1]).with_deleted(vec![3]));
    /// assert_eq!(ListOp::added(vec![5]).compose_over(&weak), None);
    /// ```
    #[must_use]
    pub fn compose_over(&self, weaker: &Self) -> Option<Self> {
        if self.explicit.is_some() {
            return Some(self.clone());
        }
        if !self.add.is_empty() || !self.reorder.is_empty() {
            return None;
        }
        if let Some(items) = &weaker.explicit {
            return Some(Self::explicit(self.apply_to(items)));
        }
        if !weaker.add.is_empty() || !weaker.reorder.is_empty() {
            return None;
        }
        // Every authored item of both operations may be looked up.
        let probes = self.items().count() + weaker.items().count();
        let lookup = |items| Positions::new(items, Occurrence::First, probes);
        let deleted = lookup(&self.delete);
        let prepended = lookup(&self.prepend);
        let appended = lookup(&self.append);
        let weaker_deleted = lookup(&weaker.delete);
        // A stronger prepend or append takes an item out of every weaker
        // list; a stronger delete takes it out of the weaker insertions.
        let moved = |item: &&T| prepended.contains(item) || appended.contains(item);
        let edited = |item: &&T| deleted.contains(item) || moved(item);
        let delete = weaker.delete.iter().filter(|item| !moved(item)).chain(
            deleted
                .unique()
                .filter(|item| !weaker_deleted.contains(item) && !moved(item)),
        );
        let prepend = self
            .prepend
            .iter()
            .filter(|item| !appended.contains(item))
            .chain(weaker.prepend.iter().filter(|item| !edited(item)));
        let append = weaker
            .append
            .iter()
            .filter(|item| !edited(item))
            .chain(&self.append);
        Some(Self {
            explicit: None,
            prepend: prepend.cloned().collect(),
            append: append.cloned().collect(),
            delete: delete.cloned().collect(),
            add: Vec::new(),
            reorder: Vec::new(),
        })
    }
}

/// Resolves a strongest-to-weakest chain of owned or borrowed list operations.
///
/// Stops pulling opinions at the first explicit list, which hides the
/// fallback and every weaker operation (AOUSD Core §6.6.3, list ops).
/// Without an explicit list, the resolver clones the fallback once.
///
/// The weakest visible operation starts the result. The resolver buffers
/// stronger edits and applies them in reverse input order to that same result.
/// A single edit needs no operation buffer. The operations are never cloned.
///
/// ```
/// use opinionated::{ListOp, resolve_list_chain};
///
/// let append = ListOp::appended(vec![3]);
/// assert_eq!(resolve_list_chain(&[9], [&append]), [9, 3]);
///
/// let replace = ListOp::explicit(vec![1, 2]);
/// assert_eq!(resolve_list_chain(&[9], [&append, &replace]), [1, 2, 3]);
/// ```
#[must_use]
pub fn resolve_list_chain<T: Clone + Eq + Hash>(
    fallback: &[T],
    ops_strong_to_weak: impl IntoIterator<Item = impl Borrow<ListOp<T>>>,
) -> Vec<T> {
    // The weakest visible operation can start the result directly. Only
    // stronger edits need buffering, so a lone edit needs no scratch Vec.
    let mut stronger = Vec::new();
    let mut weakest = None;
    for op in ops_strong_to_weak {
        let explicit = op.borrow().explicit.is_some();
        if let Some(previous) = weakest.replace(op) {
            stronger.push(previous);
        }
        if explicit {
            break;
        }
    }
    let mut out = weakest.map_or_else(|| fallback.to_vec(), |op| op.borrow().apply_to(fallback));
    for op in stronger.into_iter().rev() {
        op.borrow().apply_in_place(&mut out);
    }
    out
}

/// A composed list paired with events for every authored list operation.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct ListReport<T, P> {
    /// The list, exactly as [`resolve_list_chain`] returns it.
    pub value: Vec<T>,
    /// Events in strongest-to-weakest order, including hidden operations.
    pub events: Vec<ResolutionEvent<P>>,
}

/// Resolves borrowed list operations and explains their contributions.
///
/// Uses the same fold as [`resolve_list_chain`]. Operations below an explicit
/// list are visited for diagnostics but never applied, and are reported with
/// [`IgnoreReason::WeakerThanExplicit`]. Caller-owned provenance is moved into
/// the report rather than cloned. An empty chain returns the fallback with no
/// events; this low-level list kernel does not model field absence or blocks.
#[must_use]
pub fn resolve_list_chain_report<'a, T: Clone + Eq + Hash + 'a, P>(
    fallback: &[T],
    ops_strong_to_weak: impl IntoIterator<Item = (&'a ListOp<T>, P)>,
) -> ListReport<T, P> {
    let mut ops = ops_strong_to_weak.into_iter();
    let mut events = Vec::new();
    let value = resolve_list_chain(
        fallback,
        ops.by_ref().map(|(op, provenance)| {
            events.push(ResolutionEvent::Contributed {
                provenance,
                kind: OpinionKind::List,
            });
            op
        }),
    );
    events.extend(ops.map(|(_, provenance)| ResolutionEvent::Ignored {
        provenance,
        reason: IgnoreReason::WeakerThanExplicit,
    }));
    ListReport { value, events }
}

/// An authored operation for one `(address, field)` key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpinionOp<V, I = V, K = String> {
    /// Strongest-wins scalar value.
    Set(V),
    /// Blocks weaker opinions for this key.
    Block,
    /// Composes an ordered unique list.
    List(ListOp<I>),
    /// Combines dictionary entries by key, with stronger keys winning.
    ///
    /// `V` is opaque to the enum API, so entries combine under the
    /// [`ShallowOverlay`] policy: nested dictionaries are not merged. Hosts
    /// whose values nest dictionaries combine them recursively with
    /// [`combine_dictionary_chain`] and their own [`DictionaryAdapter`].
    Dictionary(Vec<(K, V)>),
}

/// The operation family authored by an [`OpinionOp`].
///
/// New kinds may be added in minor releases, so a `match` needs a
/// fallback arm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OpinionKind {
    /// A strongest-wins scalar set.
    Set,
    /// A block that suppresses weaker opinions.
    Block,
    /// An ordered unique-list edit.
    List,
    /// A dictionary edit.
    Dictionary,
}

/// A resolved value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolvedValue<V, I = V, K = String> {
    /// A strongest-wins scalar value.
    Scalar(V),
    /// A composed ordered unique list.
    List(Vec<I>),
    /// A combined dictionary.
    Dictionary(Vec<(K, V)>),
}

impl<V, I, K> ResolvedValue<V, I, K> {
    /// Returns the scalar value, if this is scalar.
    #[must_use]
    pub const fn as_scalar(&self) -> Option<&V> {
        match self {
            Self::Scalar(value) => Some(value),
            Self::List(_) | Self::Dictionary(_) => None,
        }
    }

    /// Returns the list value, if this is a list.
    #[must_use]
    pub fn as_list(&self) -> Option<&[I]> {
        match self {
            Self::List(value) => Some(value),
            Self::Scalar(_) | Self::Dictionary(_) => None,
        }
    }

    /// Returns the dictionary entries, if this is a dictionary.
    #[must_use]
    pub fn as_dictionary(&self) -> Option<&[(K, V)]> {
        match self {
            Self::Dictionary(value) => Some(value),
            Self::Scalar(_) | Self::List(_) => None,
        }
    }
}

/// A resolved value with provenance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resolved<V, I = V, K = String, P = ()> {
    /// The composed value.
    pub value: ResolvedValue<V, I, K>,
    /// Provenance from the strongest contributing opinion.
    pub provenance: P,
}

/// The outcome of resolving one `(address, field)` key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Resolution<V, I = V, K = String, P = ()> {
    /// No opinions are authored for the key.
    Absent,
    /// The strongest opinion blocks the key from resolving to a value.
    Blocked {
        /// Provenance for the blocking opinion.
        provenance: P,
    },
    /// The opinion chain resolved to a value.
    Resolved(Resolved<V, I, K, P>),
}

impl<V, I, K, P> Resolution<V, I, K, P> {
    /// Returns the resolved value, if the chain produced one.
    #[must_use]
    pub fn resolved(self) -> Option<Resolved<V, I, K, P>> {
        match self {
            Self::Resolved(resolved) => Some(resolved),
            Self::Absent | Self::Blocked { .. } => None,
        }
    }

    /// Returns a reference to the resolved value, if the chain produced one.
    #[must_use]
    pub const fn as_resolved(&self) -> Option<&Resolved<V, I, K, P>> {
        match self {
            Self::Resolved(resolved) => Some(resolved),
            Self::Absent | Self::Blocked { .. } => None,
        }
    }

    /// Returns `true` when no opinions are authored for the key.
    #[must_use]
    pub const fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    /// Returns `true` when the strongest opinion blocks the key.
    #[must_use]
    pub const fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked { .. })
    }
}

/// A storage-independent report for one resolution attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct ResolutionReport<V, I = V, K = String, P = ()> {
    /// The outcome of the resolution.
    pub resolution: Resolution<V, I, K, P>,
    /// Ordered events explaining how the chain was interpreted.
    pub events: Vec<ResolutionEvent<P>>,
}

/// One event in a [`ResolutionReport`].
///
/// New events may be added in minor releases, so a `match` needs a
/// fallback arm.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ResolutionEvent<P = ()> {
    /// An opinion contributed to the resolved value.
    Contributed {
        /// Provenance for the contributing opinion.
        provenance: P,
        /// Operation kind that contributed.
        kind: OpinionKind,
    },
    /// A block stopped weaker opinions from contributing.
    StoppedByBlock {
        /// Provenance for the block.
        provenance: P,
    },
    /// An opinion was present but did not contribute.
    Ignored {
        /// Provenance for the ignored opinion.
        provenance: P,
        /// Reason the opinion did not contribute.
        reason: IgnoreReason,
    },
}

impl<P> ResolutionEvent<P> {
    /// Provenance for the opinion the event is about; every event names
    /// one.
    #[must_use]
    pub const fn provenance(&self) -> &P {
        match self {
            Self::Contributed { provenance, .. }
            | Self::StoppedByBlock { provenance }
            | Self::Ignored { provenance, .. } => provenance,
        }
    }
}

/// Why an opinion in a chain did not contribute to the resolved value.
///
/// New reasons may be added in minor releases, so a `match` needs a fallback
/// arm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IgnoreReason {
    /// A stronger scalar set already resolved the value.
    WeakerThanSet,
    /// A stronger explicit list replaces every weaker operation.
    WeakerThanExplicit,
    /// A stronger block cut off this weaker opinion.
    WeakerThanBlock,
    /// The opinion's operation kind is incompatible with the resolved kind.
    IncompatibleOperation {
        /// The operation family selected by the strongest non-block opinion.
        resolved: OpinionKind,
        /// The incompatible operation family on the ignored opinion.
        ignored: OpinionKind,
    },
    /// The opinion belongs to a value family other than the one being
    /// resolved, and has no [`OpinionKind`].
    ///
    /// A host [`OpinionFamily`] returns this from
    /// [`OpinionFamily::classify`] for operations it does not own.
    OtherFamily,
}

/// Error returned when addressing a layer outside the composer's layer order.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct UnknownLayer<L> {
    /// The layer that was not present in the composer layer order.
    pub layer: L,
}

impl<L: fmt::Debug> fmt::Display for UnknownLayer<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "layer {:?} is not in the composer's layer order",
            self.layer
        )
    }
}

impl<L: fmt::Debug> core::error::Error for UnknownLayer<L> {}

/// Error returned when constructing a composer with duplicate layers.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct DuplicateLayer<L> {
    /// The duplicated layer.
    pub layer: L,
}

impl<L: fmt::Debug> fmt::Display for DuplicateLayer<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "layer {:?} appears more than once in the layer order",
            self.layer
        )
    }
}

impl<L: fmt::Debug> core::error::Error for DuplicateLayer<L> {}

/// A borrowed opinion in strength order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct OpinionRef<'a, L, V, I = V, K = String, P = ()> {
    /// The layer that authored the opinion.
    pub layer: &'a L,
    /// The authored operation.
    pub op: &'a OpinionOp<V, I, K>,
    /// Caller-supplied provenance for the opinion.
    pub provenance: &'a P,
}

impl<'a, L, V, I, K, P> OpinionRef<'a, L, V, I, K, P> {
    /// Drops layer metadata and returns the chain-resolution view.
    #[must_use]
    pub const fn as_chain_opinion(self) -> ChainOpinion<'a, V, I, K, P> {
        ChainOpinion {
            op: self.op,
            provenance: self.provenance,
        }
    }
}

/// A borrowed opinion in already-sorted chain order.
///
/// This is the lower-level input type for [`resolve_ordered_chain`]. It does
/// not carry layer metadata so callers that already own ordered opinion stacks
/// can use the resolver without adopting [`SparseComposer`]'s storage model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChainOpinion<'a, V, I = V, K = String, P = ()> {
    /// The authored operation.
    pub op: &'a OpinionOp<V, I, K>,
    /// Caller-supplied provenance for the opinion.
    pub provenance: &'a P,
}

#[derive(Clone, Debug)]
struct StoredOpinion<L, V, I, K, P> {
    layer: L,
    rank: usize,
    op: OpinionOp<V, I, K>,
    provenance: P,
}

type OpinionBucket<L, V, I, K, P> = Vec<StoredOpinion<L, V, I, K, P>>;
type OpinionMap<L, A, F, V, I, K, P> = BTreeMap<OpinionKey<A, F>, OpinionBucket<L, V, I, K, P>>;

/// A sparse opinion composer over typed addresses and fields.
///
/// Layers are supplied strongest-to-weakest and are fixed for the lifetime of
/// the composer. Each layer holds at most one opinion per `(address, field)`
/// key; [`SparseComposer::set_opinion`] replaces any previous opinion the same
/// layer authored for that key.
#[derive(Clone, Debug)]
pub struct SparseComposer<L, A, F, V, I = V, K = String, P = ()> {
    layers: Vec<L>,
    opinions: OpinionMap<L, A, F, V, I, K, P>,
}

impl<L, A, F, V, I, K, P> SparseComposer<L, A, F, V, I, K, P>
where
    L: PartialEq,
    A: Ord,
    F: Ord,
{
    /// Creates an empty composer with layers ordered strongest-to-weakest.
    ///
    /// Returns [`DuplicateLayer`] if a layer appears more than once. Duplicate
    /// layers would make strength ordering ambiguous.
    pub fn try_new(
        layers_strong_to_weak: impl IntoIterator<Item = L>,
    ) -> Result<Self, DuplicateLayer<L>> {
        let mut layers = Vec::new();
        for layer in layers_strong_to_weak {
            if layers.contains(&layer) {
                return Err(DuplicateLayer { layer });
            }
            layers.push(layer);
        }

        Ok(Self {
            layers,
            opinions: BTreeMap::new(),
        })
    }

    /// Returns the layer order, strongest-to-weakest.
    #[must_use]
    pub fn layers(&self) -> &[L] {
        &self.layers
    }

    /// Sets the opinion `layer` authors for one `(address, field)` key.
    ///
    /// Replaces any opinion the same layer previously authored for the key.
    /// Returns [`UnknownLayer`] if `layer` was not supplied in the composer's
    /// layer order.
    pub fn set_opinion(
        &mut self,
        layer: L,
        address: A,
        field: F,
        op: OpinionOp<V, I, K>,
        provenance: P,
    ) -> Result<(), UnknownLayer<L>> {
        let Some(rank) = self.layer_rank(&layer) else {
            return Err(UnknownLayer { layer });
        };

        let stored = StoredOpinion {
            layer,
            rank,
            op,
            provenance,
        };
        let bucket = self
            .opinions
            .entry(OpinionKey::new(address, field))
            .or_default();
        match bucket.binary_search_by(|opinion| opinion.rank.cmp(&rank)) {
            Ok(index) => bucket[index] = stored,
            Err(index) => bucket.insert(index, stored),
        }
        Ok(())
    }

    /// Removes the opinion `layer` authored for one `(address, field)` key.
    ///
    /// Returns `Ok(true)` when an opinion was removed, `Ok(false)` when the
    /// layer had no opinion for the key, and [`UnknownLayer`] if `layer` was
    /// not supplied in the composer's layer order.
    pub fn remove_opinion(
        &mut self,
        layer: L,
        address: A,
        field: F,
    ) -> Result<bool, UnknownLayer<L>> {
        let Some(rank) = self.layer_rank(&layer) else {
            return Err(UnknownLayer { layer });
        };

        let key = OpinionKey::new(address, field);
        let Some(bucket) = self.opinions.get_mut(&key) else {
            return Ok(false);
        };
        let Ok(index) = bucket.binary_search_by(|opinion| opinion.rank.cmp(&rank)) else {
            return Ok(false);
        };
        bucket.remove(index);
        if bucket.is_empty() {
            self.opinions.remove(&key);
        }
        Ok(true)
    }

    /// Removes every opinion authored by `layer` and returns how many were
    /// removed.
    ///
    /// Returns [`UnknownLayer`] if `layer` was not supplied in the composer's
    /// layer order.
    pub fn clear_layer(&mut self, layer: L) -> Result<usize, UnknownLayer<L>> {
        let Some(rank) = self.layer_rank(&layer) else {
            return Err(UnknownLayer { layer });
        };

        let mut removed = 0;
        self.opinions.retain(|_, bucket| {
            let before = bucket.len();
            bucket.retain(|opinion| opinion.rank != rank);
            removed += before - bucket.len();
            !bucket.is_empty()
        });
        Ok(removed)
    }

    /// Returns the keys that currently have authored opinions, in key order.
    pub fn keys(&self) -> impl Iterator<Item = &OpinionKey<A, F>> {
        self.opinions.keys()
    }

    /// Returns the authored opinion stack for one key, strongest-to-weakest.
    ///
    /// This is an inspection API for diagnostics and explain views. Resolution
    /// still happens through [`SparseComposer::resolve`].
    #[must_use]
    pub fn opinion_stack(&self, address: A, field: F) -> Vec<OpinionRef<'_, L, V, I, K, P>> {
        self.opinions
            .get(&OpinionKey::new(address, field))
            .map(|bucket| {
                bucket
                    .iter()
                    .map(|opinion| OpinionRef {
                        layer: &opinion.layer,
                        op: &opinion.op,
                        provenance: &opinion.provenance,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn layer_rank(&self, layer: &L) -> Option<usize> {
        self.layers.iter().position(|candidate| candidate == layer)
    }
}

impl<L, A, F, V, I, K, P> SparseComposer<L, A, F, V, I, K, P>
where
    L: PartialEq,
    A: Ord,
    F: Ord,
    V: Clone,
    I: Clone + Eq + Hash,
    K: Clone + Ord,
    P: Clone,
{
    /// Resolves one field on one address.
    #[must_use]
    pub fn resolve(&self, address: A, field: F) -> Resolution<V, I, K, P> {
        match self.opinions.get(&OpinionKey::new(address, field)) {
            Some(bucket) => resolve_ordered_chain(bucket.iter().map(|opinion| ChainOpinion {
                op: &opinion.op,
                provenance: &opinion.provenance,
            })),
            None => Resolution::Absent,
        }
    }

    /// Resolves one field on one address over a fallback seed.
    ///
    /// Use this when sparse opinions should edit a default that lives outside
    /// the composer, such as a schema default. The fallback acts as the weakest
    /// dense value without being stored as a layer; see
    /// [`resolve_ordered_chain_with_fallback`] for the exact rules.
    ///
    /// The fallback is not an opinion. If no layer has an opinion for the key,
    /// this returns [`Resolution::Absent`], not the fallback, so that callers
    /// can tell "nobody said anything" from "somebody edited the default".
    /// [`Self::explain_with_fallback`] explains the same seeded resolution.
    ///
    /// ```
    /// use opinionated::{ListOp, OpinionOp, ResolvedValue, SparseComposer};
    ///
    /// type Composer = SparseComposer<&'static str, &'static str, &'static str, (), &'static str>;
    /// let mut composer = Composer::try_new(["user"]).unwrap();
    /// let plugins = ResolvedValue::List(vec!["core"]);
    ///
    /// // Nobody has an opinion yet, so the caller decides to use the default.
    /// let resolution = composer.resolve_with_fallback("app", "plugins", &plugins);
    /// assert!(resolution.is_absent());
    ///
    /// // An append edits the default rather than replacing it.
    /// let append = OpinionOp::List(ListOp::appended(vec!["spell-check"]));
    /// composer.set_opinion("user", "app", "plugins", append, ()).unwrap();
    /// let resolved = composer
    ///     .resolve_with_fallback("app", "plugins", &plugins)
    ///     .resolved()
    ///     .unwrap();
    /// assert_eq!(resolved.value.as_list(), Some(&["core", "spell-check"][..]));
    /// ```
    #[must_use]
    pub fn resolve_with_fallback(
        &self,
        address: A,
        field: F,
        fallback: &ResolvedValue<V, I, K>,
    ) -> Resolution<V, I, K, P> {
        match self.opinions.get(&OpinionKey::new(address, field)) {
            Some(bucket) => resolve_ordered_chain_with_fallback(
                bucket.iter().map(|opinion| ChainOpinion {
                    op: &opinion.op,
                    provenance: &opinion.provenance,
                }),
                fallback,
            ),
            None => Resolution::Absent,
        }
    }

    /// Resolves one field and says how each opinion was used.
    ///
    /// The report has one event per opinion, strongest first: it contributed,
    /// it blocked everything weaker, or it was ignored and why. Use it for
    /// diagnostics and editing tools. [`SparseComposer::resolve`] gives the
    /// same value without the bookkeeping.
    ///
    /// ```
    /// use opinionated::{IgnoreReason, OpinionOp, ResolutionEvent, SparseComposer};
    ///
    /// // Layer, address, field, value, list item, dictionary key, provenance.
    /// type Composer =
    ///     SparseComposer<&'static str, &'static str, &'static str, u8, u8, String, &'static str>;
    /// let mut composer = Composer::try_new(["project", "defaults"]).unwrap();
    /// composer
    ///     .set_opinion("defaults", "editor", "tab-width", OpinionOp::Set(4), "defaults.toml")
    ///     .unwrap();
    /// composer
    ///     .set_opinion("project", "editor", "tab-width", OpinionOp::Set(2), "project.toml")
    ///     .unwrap();
    ///
    /// let report = composer.explain("editor", "tab-width");
    /// assert_eq!(
    ///     report.events,
    ///     [
    ///         ResolutionEvent::Contributed {
    ///             provenance: "project.toml",
    ///             kind: opinionated::OpinionKind::Set,
    ///         },
    ///         ResolutionEvent::Ignored {
    ///             provenance: "defaults.toml",
    ///             reason: IgnoreReason::WeakerThanSet,
    ///         },
    ///     ]
    /// );
    /// ```
    #[must_use]
    pub fn explain(&self, address: A, field: F) -> ResolutionReport<V, I, K, P> {
        match self.opinions.get(&OpinionKey::new(address, field)) {
            Some(bucket) => {
                resolve_ordered_chain_report(bucket.iter().map(|opinion| ChainOpinion {
                    op: &opinion.op,
                    provenance: &opinion.provenance,
                }))
            }
            None => ResolutionReport {
                resolution: Resolution::Absent,
                events: Vec::new(),
            },
        }
    }

    /// Resolves one field over a fallback seed and explains each opinion.
    ///
    /// The report's resolution is exactly [`Self::resolve_with_fallback`] for
    /// the same inputs. Events describe authored opinions, including those
    /// hidden by a stronger value or block. The fallback carries no provenance
    /// and adds no event; absence and block semantics are unchanged.
    ///
    /// ```
    /// use opinionated::{ListOp, OpinionOp, ResolvedValue, SparseComposer};
    ///
    /// type Settings = SparseComposer<&'static str, &'static str, &'static str, (), &'static str>;
    /// let mut settings = Settings::try_new(["user"]).unwrap();
    /// settings.set_opinion(
    ///     "user", "editor", "plugins", OpinionOp::List(ListOp::appended(vec!["lint"])), (),
    /// ).unwrap();
    /// let fallback = ResolvedValue::List(vec!["core"]);
    /// let report = settings.explain_with_fallback("editor", "plugins", &fallback);
    /// assert_eq!(report.resolution, settings.resolve_with_fallback("editor", "plugins", &fallback));
    /// assert_eq!(report.resolution.resolved().unwrap().value.as_list(), Some(&["core", "lint"][..]));
    /// assert_eq!(report.events.len(), 1); // the authored append, not the seed
    /// ```
    #[must_use]
    pub fn explain_with_fallback(
        &self,
        address: A,
        field: F,
        fallback: &ResolvedValue<V, I, K>,
    ) -> ResolutionReport<V, I, K, P> {
        let opinions = self.opinions.get(&OpinionKey::new(address, field));
        resolve_ordered_chain_with_fallback_report(
            opinions.into_iter().flatten().map(|opinion| ChainOpinion {
                op: &opinion.op,
                provenance: &opinion.provenance,
            }),
            fallback,
        )
    }
}

impl<V, I, K> OpinionOp<V, I, K> {
    /// Returns this operation's family.
    #[must_use]
    pub const fn kind(&self) -> OpinionKind {
        match self {
            Self::Set(_) => OpinionKind::Set,
            Self::Block => OpinionKind::Block,
            Self::List(_) => OpinionKind::List,
            Self::Dictionary(_) => OpinionKind::Dictionary,
        }
    }

    /// Returns `true` when this operation blocks weaker opinions.
    #[must_use]
    pub const fn is_block(&self) -> bool {
        matches!(self, Self::Block)
    }
}

/// Resolves an already ordered chain of opinions.
///
/// Opinions must be supplied strongest-to-weakest. This function is the
/// storage-agnostic resolver used by [`SparseComposer::resolve`]. It is useful
/// when a caller already has an ordered stack and does not need
/// [`SparseComposer`]'s sparse storage. Unlike
/// [`resolve_ordered_chain_report`], it does not record diagnostic events.
#[must_use]
pub fn resolve_ordered_chain<'a, V, I, K, P>(
    opinions_strong_to_weak: impl IntoIterator<Item = ChainOpinion<'a, V, I, K, P>>,
) -> Resolution<V, I, K, P>
where
    V: Clone + 'a,
    I: Clone + Eq + Hash + 'a,
    K: Clone + Ord + 'a,
    P: Clone + 'a,
{
    fold_ordered_chain(opinions_strong_to_weak, None)
}

/// Resolves an already ordered chain of opinions over a fallback seed.
///
/// Behaves exactly like [`resolve_ordered_chain`], with `fallback`
/// participating as the weakest dense seed for the resolved family: list
/// chains fold over the fallback list and dictionary chains combine over the
/// fallback entries. Scalar chains are strongest-wins and never consult the
/// seed, and a fallback whose shape does not match the resolved family is
/// ignored.
///
/// The fallback is a seed, not an opinion — it carries no provenance. An
/// empty chain therefore still resolves [`Resolution::Absent`], and a
/// strongest block still resolves [`Resolution::Blocked`]. A weaker block
/// cuts off weaker opinions, but edits accumulated from stronger opinions
/// still fold over the seed, matching [`resolve_family_chain`]'s block
/// semantics.
#[must_use]
pub fn resolve_ordered_chain_with_fallback<'a, V, I, K, P>(
    opinions_strong_to_weak: impl IntoIterator<Item = ChainOpinion<'a, V, I, K, P>>,
    fallback: &ResolvedValue<V, I, K>,
) -> Resolution<V, I, K, P>
where
    V: Clone + 'a,
    I: Clone + Eq + Hash + 'a,
    K: Clone + Ord + 'a,
    P: Clone + 'a,
{
    fold_ordered_chain(opinions_strong_to_weak, Some(fallback))
}

/// The shared fold used by both ordered-chain entry points.
///
/// When `fallback` is `Some`, it seeds the resolved family's fold as the
/// weakest dense value; when `None`, families fold over their empty seeds.
fn fold_ordered_chain<'a, V, I, K, P>(
    opinions_strong_to_weak: impl IntoIterator<Item = ChainOpinion<'a, V, I, K, P>>,
    fallback: Option<&ResolvedValue<V, I, K>>,
) -> Resolution<V, I, K, P>
where
    V: Clone + 'a,
    I: Clone + Eq + Hash + 'a,
    K: Clone + Ord + 'a,
    P: Clone + 'a,
{
    let mut opinions = opinions_strong_to_weak.into_iter();
    let Some(strongest) = opinions.next() else {
        return Resolution::Absent;
    };

    match strongest.op {
        OpinionOp::Block => Resolution::Blocked {
            provenance: strongest.provenance.clone(),
        },
        OpinionOp::Set(value) => Resolution::Resolved(Resolved {
            value: ResolvedValue::Scalar(value.clone()),
            provenance: strongest.provenance.clone(),
        }),
        OpinionOp::List(op) => {
            let ops = core::iter::once(op).chain(
                opinions
                    .take_while(|opinion| !matches!(opinion.op, OpinionOp::Block))
                    .filter_map(|opinion| match opinion.op {
                        OpinionOp::List(op) => Some(op),
                        _ => None,
                    }),
            );
            let seed = match fallback {
                Some(ResolvedValue::List(items)) => items.as_slice(),
                _ => &[],
            };
            Resolution::Resolved(Resolved {
                value: ResolvedValue::List(resolve_list_chain(seed, ops)),
                provenance: strongest.provenance.clone(),
            })
        }
        OpinionOp::Dictionary(entries) => {
            let mut dicts = Vec::new();
            dicts.push(entries.as_slice());
            for opinion in opinions {
                match opinion.op {
                    OpinionOp::Dictionary(entries) => dicts.push(entries.as_slice()),
                    OpinionOp::Block => break,
                    OpinionOp::Set(_) | OpinionOp::List(_) => {}
                }
            }
            if let Some(ResolvedValue::Dictionary(entries)) = fallback {
                dicts.push(entries.as_slice());
            }
            Resolution::Resolved(Resolved {
                value: ResolvedValue::Dictionary(combine_dictionary_chain(&ShallowOverlay, dicts)),
                provenance: strongest.provenance.clone(),
            })
        }
    }
}

/// Resolves an already ordered chain and returns an explanation report.
///
/// Mixed operation families are intentionally not coerced. The strongest
/// non-block operation selects the resolved value family; weaker incompatible
/// operations are reported as ignored. A block stops all weaker opinions.
#[must_use]
pub fn resolve_ordered_chain_report<'a, V, I, K, P>(
    opinions_strong_to_weak: impl IntoIterator<Item = ChainOpinion<'a, V, I, K, P>>,
) -> ResolutionReport<V, I, K, P>
where
    V: Clone + 'a,
    I: Clone + Eq + Hash + 'a,
    K: Clone + Ord + 'a,
    P: Clone + 'a,
{
    fold_ordered_chain_report(opinions_strong_to_weak, None)
}

/// Resolves an ordered chain over a fallback seed and explains each opinion.
///
/// The resolution is exactly [`resolve_ordered_chain_with_fallback`] for the
/// same inputs, including its absence, block, and mismatched-fallback rules.
/// As in [`resolve_ordered_chain_report`], the entire chain is read to report
/// hidden and incompatible opinions. Events describe only authored opinions;
/// the fallback is a seed with no provenance and adds no event.
#[must_use]
pub fn resolve_ordered_chain_with_fallback_report<'a, V, I, K, P>(
    opinions_strong_to_weak: impl IntoIterator<Item = ChainOpinion<'a, V, I, K, P>>,
    fallback: &ResolvedValue<V, I, K>,
) -> ResolutionReport<V, I, K, P>
where
    V: Clone + 'a,
    I: Clone + Eq + Hash + 'a,
    K: Clone + Ord + 'a,
    P: Clone + 'a,
{
    fold_ordered_chain_report(opinions_strong_to_weak, Some(fallback))
}

// Resolution and reporting share the value fold (AOUSD Core §12.4 for list
// edits, §6.6.2.1 for dictionaries). Diagnostics additionally visit hidden
// opinions, but cannot change which values or fallback entries participate.
fn fold_ordered_chain_report<'a, V, I, K, P>(
    opinions_strong_to_weak: impl IntoIterator<Item = ChainOpinion<'a, V, I, K, P>>,
    fallback: Option<&ResolvedValue<V, I, K>>,
) -> ResolutionReport<V, I, K, P>
where
    V: Clone + 'a,
    I: Clone + Eq + Hash + 'a,
    K: Clone + Ord + 'a,
    P: Clone + 'a,
{
    let opinions: Vec<_> = opinions_strong_to_weak.into_iter().collect();
    let resolution = fold_ordered_chain(
        opinions.iter().map(|opinion| ChainOpinion {
            op: opinion.op,
            provenance: opinion.provenance,
        }),
        fallback,
    );
    let events = ordered_chain_events(&opinions);
    ResolutionReport { resolution, events }
}

/// The events [`resolve_ordered_chain_report`] reports for an ordered
/// chain, without resolving its value: which opinions contributed, which a
/// block stopped and which were ignored, and why.
///
/// For a caller that needs only the opinions' roles, such as an
/// explanation of a value resolved elsewhere, this compiles and runs none
/// of the value fold. A fallback seed adds no event, so the events are
/// those of [`resolve_ordered_chain_with_fallback_report`] too.
///
/// ```
/// use opinionated::{
///     ChainOpinion, IgnoreReason, OpinionKind, OpinionOp, ResolutionEvent, ordered_chain_events,
/// };
/// let ops = [OpinionOp::<(), (), ()>::Set(()), OpinionOp::Block];
/// let chain: Vec<_> = ops
///     .iter()
///     .zip(&["strong", "weak"])
///     .map(|(op, provenance)| ChainOpinion { op, provenance })
///     .collect();
/// assert_eq!(
///     ordered_chain_events(&chain),
///     [
///         ResolutionEvent::Contributed { provenance: "strong", kind: OpinionKind::Set },
///         ResolutionEvent::Ignored { provenance: "weak", reason: IgnoreReason::WeakerThanSet },
///     ]
/// );
/// ```
#[must_use]
pub fn ordered_chain_events<V, I, K, P: Clone>(
    opinions_strong_to_weak: &[ChainOpinion<'_, V, I, K, P>],
) -> Vec<ResolutionEvent<P>> {
    let opinions = opinions_strong_to_weak;
    let mut events = Vec::new();
    let Some(strongest) = opinions.first() else {
        return events;
    };

    match strongest.op {
        OpinionOp::Block => {
            events.push(ResolutionEvent::StoppedByBlock {
                provenance: strongest.provenance.clone(),
            });
            events.extend(
                opinions
                    .iter()
                    .skip(1)
                    .map(|opinion| ResolutionEvent::Ignored {
                        provenance: opinion.provenance.clone(),
                        reason: IgnoreReason::WeakerThanBlock,
                    }),
            );
        }
        OpinionOp::Set(_) => {
            events.push(ResolutionEvent::Contributed {
                provenance: strongest.provenance.clone(),
                kind: OpinionKind::Set,
            });
            events.extend(
                opinions
                    .iter()
                    .skip(1)
                    .map(|opinion| ResolutionEvent::Ignored {
                        provenance: opinion.provenance.clone(),
                        reason: IgnoreReason::WeakerThanSet,
                    }),
            );
        }
        OpinionOp::List(_) => {
            record_list_events(opinions, &mut events);
        }
        OpinionOp::Dictionary(_) => {
            record_dictionary_events(opinions, &mut events);
        }
    }
    events
}

fn record_list_events<'a, V, I, K, P>(
    opinions: &[ChainOpinion<'a, V, I, K, P>],
    events: &mut Vec<ResolutionEvent<P>>,
) where
    P: Clone,
{
    let mut explicit = false;
    for (index, opinion) in opinions.iter().enumerate() {
        if explicit {
            events.push(ResolutionEvent::Ignored {
                provenance: opinion.provenance.clone(),
                reason: IgnoreReason::WeakerThanExplicit,
            });
            continue;
        }
        match opinion.op {
            OpinionOp::List(op) => {
                explicit = op.explicit.is_some();
                events.push(ResolutionEvent::Contributed {
                    provenance: opinion.provenance.clone(),
                    kind: OpinionKind::List,
                });
            }
            OpinionOp::Block => {
                record_block_cutoff(opinions, index, events);
                break;
            }
            OpinionOp::Set(_) | OpinionOp::Dictionary(_) => {
                events.push(ResolutionEvent::Ignored {
                    provenance: opinion.provenance.clone(),
                    reason: IgnoreReason::IncompatibleOperation {
                        resolved: OpinionKind::List,
                        ignored: opinion.op.kind(),
                    },
                });
            }
        }
    }
}

fn record_dictionary_events<'a, V, I, K, P>(
    opinions: &[ChainOpinion<'a, V, I, K, P>],
    events: &mut Vec<ResolutionEvent<P>>,
) where
    P: Clone,
{
    for (index, opinion) in opinions.iter().enumerate() {
        match opinion.op {
            OpinionOp::Dictionary(_) => {
                events.push(ResolutionEvent::Contributed {
                    provenance: opinion.provenance.clone(),
                    kind: OpinionKind::Dictionary,
                });
            }
            OpinionOp::Block => {
                record_block_cutoff(opinions, index, events);
                break;
            }
            OpinionOp::Set(_) | OpinionOp::List(_) => {
                events.push(ResolutionEvent::Ignored {
                    provenance: opinion.provenance.clone(),
                    reason: IgnoreReason::IncompatibleOperation {
                        resolved: OpinionKind::Dictionary,
                        ignored: opinion.op.kind(),
                    },
                });
            }
        }
    }
}

fn record_block_cutoff<'a, V, I, K, P>(
    opinions: &[ChainOpinion<'a, V, I, K, P>],
    block_index: usize,
    events: &mut Vec<ResolutionEvent<P>>,
) where
    P: Clone,
{
    let block = &opinions[block_index];
    events.push(ResolutionEvent::StoppedByBlock {
        provenance: block.provenance.clone(),
    });
    events.extend(
        opinions
            .iter()
            .skip(block_index + 1)
            .map(|opinion| ResolutionEvent::Ignored {
                provenance: opinion.provenance.clone(),
                reason: IgnoreReason::WeakerThanBlock,
            }),
    );
}

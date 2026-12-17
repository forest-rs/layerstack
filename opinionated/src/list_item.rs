// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Item-level inspection and source attribution for ordered list edits.

use alloc::vec::Vec;
use core::hash::{Hash, Hasher};

use crate::{
    ListOp,
    list_edit::{Occurrence, Positions},
};

/// A single borrowed operation in [`ListOp::edits`]. An empty explicit
/// list clears the result. Other empty edits have no effect.
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ListEdit<'a, T> {
    /// Replace the complete list.
    Explicit(&'a [T]),
    /// Remove matching items.
    Delete(&'a [T]),
    /// Append only missing items.
    Add(&'a [T]),
    /// Move or insert items at the front.
    Prepend(&'a [T]),
    /// Move or insert items at the back.
    Append(&'a [T]),
    /// Order runs starting with these items.
    Reorder(&'a [T]),
}

/// What an edit did to one item's membership. Retaining membership
/// does not imply that the item's position stayed the same.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ListItemEffect {
    /// A previously absent item entered the list.
    Inserted,
    /// An item left the list, including by omission from an explicit list.
    Removed,
    /// An explicit list supplied a fresh definition of a present item.
    Replaced,
    /// The edit named a present item and kept it in the list.
    Retained,
    /// A deletion or reorder named an absent item.
    Missing,
}

impl ListItemEffect {
    /// Whether the item is present immediately after this edit.
    #[must_use]
    pub const fn is_present(self) -> bool {
        !matches!(self, Self::Removed | Self::Missing)
    }
}

impl<'a, T> ListEdit<'a, T> {
    /// Entries in authored order, including any duplicate mentions.
    #[must_use]
    pub fn items(&self) -> &'a [T] {
        match self {
            Self::Explicit(items)
            | Self::Delete(items)
            | Self::Add(items)
            | Self::Prepend(items)
            | Self::Append(items)
            | Self::Reorder(items) => items,
        }
    }

    /// Inspect one logical key, using its membership before this edit.
    /// Returns `None` when the edit is unrelated. The predicate allows
    /// callers to query by identity without owning or cloning a payload.
    ///
    /// For an edit sequence, carry [`ListItemEffect::is_present`] forward.
    /// This query scans just the authored items and allocates nothing.
    /// An explicit replacement can remove a key without naming it.
    ///
    /// ```
    /// use opinionated::{ListItemEffect, ListOp};
    ///
    /// let base = ListOp::explicit(vec!["forward", "wait"]);
    /// let print = ListOp::deleted(vec!["wait"]);
    /// let mut present = false;
    /// let mut removed_by = None;
    /// for (layer, op) in [("Turtle", base), ("Print", print)] {
    ///     for edit in op.edits() {
    ///         if let Some(effect) = edit.effect_on(present, |key| *key == "wait") {
    ///             if effect == ListItemEffect::Removed {
    ///                 removed_by = Some(layer);
    ///             }
    ///             present = effect.is_present();
    ///         }
    ///     }
    /// }
    /// assert_eq!(removed_by, Some("Print"));
    /// assert!(!present);
    /// ```
    pub fn effect_on(
        &self,
        present: bool,
        matches: impl FnMut(&T) -> bool,
    ) -> Option<ListItemEffect> {
        use ListItemEffect::{Inserted, Missing, Removed, Replaced, Retained};
        if !self.items().iter().any(matches) {
            return (present && matches!(self, Self::Explicit(_))).then_some(Removed);
        }
        Some(match self {
            Self::Explicit(_) if present => Replaced,
            Self::Delete(_) if present => Removed,
            Self::Delete(_) => Missing,
            Self::Reorder(_) if !present => Missing,
            _ if present => Retained,
            _ => Inserted,
        })
    }
}

impl<T> ListOp<T> {
    /// Effective edits in application order (AOUSD Core §6.6.3). An explicit
    /// list hides every other edit in this operation. Empty sparse edits
    /// are skipped. For a full history, visit layers weakest first.
    ///
    /// ```
    /// use opinionated::{ListOp, ListItemEffect};
    /// let op = ListOp::deleted(vec!["wait"]).with_appended(vec!["wait"]);
    /// let mut present = true;
    /// let effects: Vec<_> = op.edits().filter_map(|edit| {
    ///     let effect = edit.effect_on(present, |item| *item == "wait")?;
    ///     present = effect.is_present();
    ///     Some(effect)
    /// }).collect();
    /// assert_eq!(effects, [ListItemEffect::Removed, ListItemEffect::Inserted]);
    /// ```
    pub fn edits(&self) -> impl Iterator<Item = ListEdit<'_, T>> {
        use ListEdit::{Add, Append, Delete, Explicit, Prepend, Reorder};
        self.explicit.as_deref().map(Explicit).into_iter().chain(
            [
                Delete(&self.delete),
                Add(&self.add),
                Prepend(&self.prepend),
                Append(&self.append),
                Reorder(&self.reorder),
            ]
            .into_iter()
            .filter(|edit| self.explicit.is_none() && !edit.items().is_empty()),
        )
    }
}

// Payloads never participate in list identity. Keep this equality private.
#[derive(Clone, Debug)]
struct Entry<K, P>(K, P);

impl<K: PartialEq, P> PartialEq for Entry<K, P> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<K: Eq, P> Eq for Entry<K, P> {}
impl<K: Hash, P> Hash for Entry<K, P> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// An ordered list keyed by `K` with the latest authored source `P` for
/// each surviving key. Apply operations from weakest to strongest. Use
/// [`ListOp::edits`] to inspect removed items.
///
/// Order and membership follow AOUSD Core §6.6.3 and §12.4 (list operations).
/// Source attribution follows OpenUSD's `_PcpComposeSiteReferencesOrPayloads`
/// for references and payloads (AOUSD Core §10.3.2). `LayerStack` supplies
/// the anchored identity as `K` and the layer and original spelling as `P`.
/// A stronger reorder can change the author even if the key stays in place.
#[derive(Debug)]
pub struct SourcedList<K, P>(Vec<Entry<K, P>>);

impl<K, P> Default for SourcedList<K, P> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: Clone + Hash + Eq, P: Clone> SourcedList<K, P> {
    /// Map authored items to (identity, source) before composition.
    /// Return `None` to omit an item. A source can include the layer and
    /// the original spelling of a key before normalization.
    ///
    /// Ordering and membership follow [`ListOp::apply_in_place`]. The last
    /// mention in explicit, add, prepend, append, reorder order supplies
    /// the source, including an add of an existing item or a reorder.
    /// Deletions never supply a source. Attribution records authored
    /// mentions even if an explicit list made a sparse edit spurious.
    /// The mapper may borrow from `op`.
    ///
    /// ```
    /// use opinionated::{ListOp, SourcedList};
    /// // Match by normalized key and keep the spelling from the last author.
    /// let base = ListOp::explicit(vec!["left", "right", "middle"]);
    /// let edit = ListOp::reordered(vec!["RIGHT", "Left"]);
    /// let mut list = SourcedList::default();
    /// for (layer, op) in [("base", &base), ("edit", &edit)] {
    ///     list.apply(op, |name| Some((name.to_ascii_lowercase(), (layer, *name))));
    /// }
    /// let sources: Vec<_> = list.into_items().map(|(_, source)| source).collect();
    /// assert_eq!(sources, [("edit", "RIGHT"), ("base", "middle"), ("edit", "Left")]);
    /// ```
    pub fn apply<'a, T>(
        &mut self,
        op: &'a ListOp<T>,
        mut map: impl FnMut(&'a T) -> Option<(K, P)>,
    ) {
        let mapped = op.map_lists(|items| {
            let mut entries = Vec::with_capacity(items.len());
            entries.extend(items.iter().filter_map(&mut map).map(|(k, p)| Entry(k, p)));
            entries
        });
        // A fresh list has no keys to move out of the way. Reserve once
        // for the common case of a single authored list with unique keys.
        if self.0.is_empty() && mapped.explicit.is_none() {
            self.0
                .reserve(mapped.add.len() + mapped.prepend.len() + mapped.append.len());
        }
        mapped.apply_in_place(&mut self.0);
        // The payload of an existing key may come from a different
        // occurrence than the one that determined its position.
        if let Some(items) = &mapped.explicit
            && self.0.len() != items.len()
        {
            self.attribute(items);
        }
        // An append already takes the last occurrence. A single prepend
        // also supplies its own source. Avoid rebuilding a membership
        // table for those common cases.
        if mapped.explicit.is_some() || !mapped.add.is_empty() || mapped.prepend.len() > 1 {
            self.attribute(&mapped.add);
            self.attribute(&mapped.prepend);
            self.attribute(&mapped.append);
        }
        self.attribute(&mapped.reorder);
    }

    fn attribute(&mut self, items: &[Entry<K, P>]) {
        if items.is_empty() || self.0.is_empty() {
            return;
        }
        let positions = Positions::new(items, Occurrence::Last, self.0.len());
        for entry in &mut self.0 {
            if let Some(index) = positions.position(entry) {
                entry.1.clone_from(&items[index].1);
            }
        }
    }
}

impl<K, P> SourcedList<K, P> {
    /// The surviving keys and their sources in composed order.
    pub fn into_items(self) -> impl ExactSizeIterator<Item = (K, P)> {
        self.0.into_iter().map(|Entry(key, source)| (key, source))
    }
}

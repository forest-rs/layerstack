// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Ordered maps and sets kept in one sorted vector.
//!
//! [`SortedMap`] and [`SortedSet`] keep their entries in a single `Vec`,
//! in key order without duplicates, and answer lookups by binary search.
//! They hold the small, read-mostly collections of the workspace: the
//! layers a reload marks, the members of a package, the variables of an
//! expression. For those they read faster than a B-tree (one contiguous
//! allocation, no node hops) and compile to far less code: every key and
//! value type of a [`BTreeMap`](alloc::collections::BTreeMap) instantiates
//! the tree's node splitting, merging and rebalancing (a few kilobytes
//! each in a WebAssembly module), where a sorted vector needs a binary
//! search and a `Vec` insert or remove.
//!
//! The costs are explicit:
//!
//! - lookups ([`SortedMap::get`], [`SortedSet::contains`], ranges) take
//!   `O(log n)` comparisons;
//! - [`SortedMap::insert`] and [`SortedMap::remove`] (and the set's) move
//!   the entries after the position, `O(n)`;
//! - building from an iterator, and [`Extend`], sort what they are given
//!   once: `O((n + m) log (n + m))`, linear when the input is already in
//!   order.
//!
//! So build a large collection in bulk, through `collect` or `extend`,
//! rather than one `insert` at a time, and keep a collection that grows
//! entry by entry to many thousands of entries in a `BTreeMap`.
//!
//! Iteration is in key order, as a `BTreeMap`'s is. A map's entries are
//! `(K, V)` pairs in one slice; a set borrows as a sorted slice
//! ([`SortedSet::as_slice`]).

use alloc::vec::{self, Vec};
use core::{
    borrow::Borrow,
    cmp::Ordering,
    fmt,
    iter::FusedIterator,
    mem,
    ops::{Bound, Index, RangeBounds},
    slice,
};

use crate::sort;

/// The positions of `entries` whose keys `range` holds, as a start and an
/// end index, for entries sorted by the key `key` reads.
fn range_positions<T, K, Q, R>(entries: &[T], key: impl Fn(&T) -> &K, range: &R) -> (usize, usize)
where
    K: Borrow<Q>,
    Q: Ord + ?Sized,
    R: RangeBounds<Q> + ?Sized,
{
    // Invalid bounds panic, as the B-tree collections' `range` does.
    match (range.start_bound(), range.end_bound()) {
        (Bound::Excluded(start), Bound::Excluded(end)) if start == end => {
            panic!("range start and end are equal and excluded")
        }
        (
            Bound::Included(start) | Bound::Excluded(start),
            Bound::Included(end) | Bound::Excluded(end),
        ) if start > end => panic!("range start is greater than range end"),
        _ => {}
    }
    let start = match range.start_bound() {
        Bound::Included(start) => entries.partition_point(|e| key(e).borrow() < start),
        Bound::Excluded(start) => entries.partition_point(|e| key(e).borrow() <= start),
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(end) => entries.partition_point(|e| key(e).borrow() <= end),
        Bound::Excluded(end) => entries.partition_point(|e| key(e).borrow() < end),
        Bound::Unbounded => entries.len(),
    };
    (start, end)
}

/// A map from `K` to `V` kept in a vector sorted by key.
///
/// See the [module documentation](self) for its costs. Its methods are
/// named and behave as [`BTreeMap`](alloc::collections::BTreeMap)'s: a
/// later insert of a key replaces the value and keeps the key, and
/// collecting keeps the last value given for a key.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SortedMap<K, V> {
    entries: Vec<(K, V)>,
}

impl<K, V> SortedMap<K, V> {
    /// Creates an empty map without allocating.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// The number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes every entry, keeping the allocation.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// The entries in key order.
    #[must_use]
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter {
            entries: self.entries.iter(),
        }
    }

    /// The entries in key order, with their values mutable.
    #[must_use]
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut {
            entries: self.entries.iter_mut(),
        }
    }

    /// The keys in order.
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> + ExactSizeIterator + Clone {
        self.entries.iter().map(|(key, _)| key)
    }

    /// The values, in the order of their keys.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> + ExactSizeIterator + Clone {
        self.entries.iter().map(|(_, value)| value)
    }

    /// The values, in the order of their keys, mutable.
    pub fn values_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut V> + ExactSizeIterator {
        self.entries.iter_mut().map(|(_, value)| value)
    }

    /// The keys in order, consuming the map.
    pub fn into_keys(self) -> impl DoubleEndedIterator<Item = K> + ExactSizeIterator {
        self.entries.into_iter().map(|(key, _)| key)
    }

    /// The values in the order of their keys, consuming the map.
    pub fn into_values(self) -> impl DoubleEndedIterator<Item = V> + ExactSizeIterator {
        self.entries.into_iter().map(|(_, value)| value)
    }

    /// The entry with the least key.
    #[must_use]
    pub fn first_key_value(&self) -> Option<(&K, &V)> {
        self.entries.first().map(|(key, value)| (key, value))
    }

    /// The entry with the greatest key.
    #[must_use]
    pub fn last_key_value(&self) -> Option<(&K, &V)> {
        self.entries.last().map(|(key, value)| (key, value))
    }

    /// Keeps only the entries `keep` returns `true` for, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        self.entries.retain_mut(|(key, value)| keep(key, value));
    }
}

impl<K: Ord, V> SortedMap<K, V> {
    /// The position of `key`, or where it would be inserted.
    fn search<Q>(&self, key: &Q) -> Result<usize, usize>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.entries
            .binary_search_by(|(probe, _)| probe.borrow().cmp(key))
    }

    /// The value of `key`.
    #[must_use]
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let index = self.search(key).ok()?;
        Some(&self.entries[index].1)
    }

    /// The stored key equal to `key`, and its value.
    #[must_use]
    pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let (key, value) = &self.entries[self.search(key).ok()?];
        Some((key, value))
    }

    /// The value of `key`, mutable.
    #[must_use]
    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let index = self.search(key).ok()?;
        Some(&mut self.entries[index].1)
    }

    /// Whether the map has an entry for `key`.
    #[must_use]
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.search(key).is_ok()
    }

    /// Sets the value of `key`, returning the value it replaces. A
    /// replaced entry keeps its key. `O(n)`: see the
    /// [module documentation](self).
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        match self.search(&key) {
            Ok(index) => Some(mem::replace(&mut self.entries[index].1, value)),
            Err(index) => {
                self.entries.insert(index, (key, value));
                None
            }
        }
    }

    /// Removes the entry for `key`, returning its value. `O(n)`.
    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.remove_entry(key).map(|(_, value)| value)
    }

    /// Removes the entry for `key`, returning it. `O(n)`.
    pub fn remove_entry<Q>(&mut self, key: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let index = self.search(key).ok()?;
        Some(self.entries.remove(index))
    }

    /// The entry for `key`, to read, insert or update in place.
    pub fn entry(&mut self, key: K) -> Entry<'_, K, V> {
        match self.search(&key) {
            Ok(index) => Entry::Occupied(OccupiedEntry { map: self, index }),
            Err(index) => Entry::Vacant(VacantEntry {
                map: self,
                index,
                key,
            }),
        }
    }

    /// The entries whose keys `range` holds, in key order.
    pub fn range<Q, R>(&self, range: R) -> Iter<'_, K, V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
        R: RangeBounds<Q>,
    {
        let (start, end) = range_positions(&self.entries, |(key, _)| key, &range);
        Iter {
            entries: self.entries[start..end].iter(),
        }
    }

    /// Restores key order after entries were appended, keeping the last
    /// value appended for each key.
    fn normalize(&mut self) {
        sort::sort_by(&mut self.entries, |a, b| a.0.cmp(&b.0));
        self.entries.dedup_by(|later, kept| {
            let same = later.0 == kept.0;
            if same {
                mem::swap(later, kept);
            }
            same
        });
    }
}

impl<K, V> Default for SortedMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for SortedMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<K: Ord, V> FromIterator<(K, V)> for SortedMap<K, V> {
    /// Collects `entries` with one sort; a key given twice keeps its last
    /// value.
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut map = Self {
            entries: entries.into_iter().collect(),
        };
        map.normalize();
        map
    }
}

impl<K: Ord, V> Extend<(K, V)> for SortedMap<K, V> {
    /// Adds `entries` with one sort and one merge, as inserting each in
    /// turn would: a key the map holds keeps its stored key and takes the
    /// last value given for it. The map is left as it was until every
    /// entry has been gathered and sorted, so a panic leaves it whole.
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, entries: I) {
        let mut added: Vec<(K, V)> = entries.into_iter().collect();
        if added.is_empty() {
            return;
        }
        sort::sort_by(&mut added, |a, b| a.0.cmp(&b.0));
        // The first of equal keys stays, with the last value.
        added.dedup_by(|later, kept| {
            let same = later.0 == kept.0;
            if same {
                mem::swap(&mut later.1, &mut kept.1);
            }
            same
        });
        let places: Vec<Result<usize, usize>> =
            added.iter().map(|(key, _)| self.search(key)).collect();
        // Only moves from here: no comparison runs, so nothing can panic
        // between taking the entries and putting them back.
        let mut kept = mem::take(&mut self.entries).into_iter();
        let mut merged = Vec::with_capacity(kept.len() + added.len());
        let mut taken = 0;
        for ((key, value), place) in added.into_iter().zip(places) {
            let (Ok(at) | Err(at)) = place;
            merged.extend(kept.by_ref().take(at - taken));
            taken = at;
            match place {
                Ok(_) => {
                    if let Some((stored, _)) = kept.next() {
                        taken += 1;
                        merged.push((stored, value));
                    }
                }
                Err(_) => merged.push((key, value)),
            }
        }
        merged.extend(kept);
        self.entries = merged;
    }
}

impl<K: Ord, V, const N: usize> From<[(K, V); N]> for SortedMap<K, V> {
    fn from(entries: [(K, V); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl<K, Q, V> Index<&Q> for SortedMap<K, V>
where
    K: Ord + Borrow<Q>,
    Q: Ord + ?Sized,
{
    type Output = V;

    /// The value of `key`.
    ///
    /// # Panics
    ///
    /// If the map has no entry for `key`.
    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("no entry for the key")
    }
}

impl<'a, K, V> IntoIterator for &'a SortedMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

impl<'a, K, V> IntoIterator for &'a mut SortedMap<K, V> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;

    fn into_iter(self) -> IterMut<'a, K, V> {
        self.iter_mut()
    }
}

impl<K, V> IntoIterator for SortedMap<K, V> {
    type Item = (K, V);
    type IntoIter = vec::IntoIter<(K, V)>;

    /// The entries in key order.
    fn into_iter(self) -> vec::IntoIter<(K, V)> {
        self.entries.into_iter()
    }
}

/// The entries of a [`SortedMap`] in key order.
pub struct Iter<'a, K, V> {
    entries: slice::Iter<'a, (K, V)>,
}

impl<K, V> Clone for Iter<'_, K, V> {
    fn clone(&self) -> Self {
        Self {
            entries: self.entries.clone(),
        }
    }
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        self.entries.next().map(|(key, value)| (key, value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

impl<K, V> DoubleEndedIterator for Iter<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.entries.next_back().map(|(key, value)| (key, value))
    }
}

impl<K, V> ExactSizeIterator for Iter<'_, K, V> {}

impl<K, V> FusedIterator for Iter<'_, K, V> {}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Iter<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// The entries of a [`SortedMap`] in key order, with their values mutable.
pub struct IterMut<'a, K, V> {
    entries: slice::IterMut<'a, (K, V)>,
}

impl<'a, K, V> Iterator for IterMut<'a, K, V> {
    type Item = (&'a K, &'a mut V);

    fn next(&mut self) -> Option<Self::Item> {
        self.entries.next().map(|(key, value)| (&*key, value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

impl<K, V> DoubleEndedIterator for IterMut<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.entries.next_back().map(|(key, value)| (&*key, value))
    }
}

impl<K, V> ExactSizeIterator for IterMut<'_, K, V> {}

impl<K, V> FusedIterator for IterMut<'_, K, V> {}

impl<K, V> fmt::Debug for IterMut<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IterMut")
            .field("remaining", &self.entries.len())
            .finish()
    }
}

/// One key's place in a [`SortedMap`], from [`SortedMap::entry`].
pub enum Entry<'a, K, V> {
    /// The map has no entry for the key.
    Vacant(VacantEntry<'a, K, V>),
    /// The map has an entry for the key.
    Occupied(OccupiedEntry<'a, K, V>),
}

impl<'a, K, V> Entry<'a, K, V> {
    /// The value, inserting `default` first if there is none.
    pub fn or_insert(self, default: V) -> &'a mut V {
        match self {
            Self::Vacant(entry) => entry.insert(default),
            Self::Occupied(entry) => entry.into_mut(),
        }
    }

    /// The value, inserting the one `default` makes first if there is none.
    pub fn or_insert_with(self, default: impl FnOnce() -> V) -> &'a mut V {
        match self {
            Self::Vacant(entry) => entry.insert(default()),
            Self::Occupied(entry) => entry.into_mut(),
        }
    }

    /// The value, inserting `V::default()` first if there is none.
    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }

    /// Updates the value in place if there is one.
    #[must_use]
    pub fn and_modify(mut self, update: impl FnOnce(&mut V)) -> Self {
        if let Self::Occupied(entry) = &mut self {
            update(entry.get_mut());
        }
        self
    }

    /// The entry's key.
    #[must_use]
    pub fn key(&self) -> &K {
        match self {
            Self::Vacant(entry) => &entry.key,
            Self::Occupied(entry) => entry.key(),
        }
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Entry<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vacant(entry) => f.debug_tuple("Vacant").field(&entry.key).finish(),
            Self::Occupied(entry) => f
                .debug_tuple("Occupied")
                .field(entry.key())
                .field(entry.get())
                .finish(),
        }
    }
}

/// A key a [`SortedMap`] has no entry for, from [`SortedMap::entry`].
pub struct VacantEntry<'a, K, V> {
    map: &'a mut SortedMap<K, V>,
    index: usize,
    key: K,
}

impl<'a, K, V> VacantEntry<'a, K, V> {
    /// The key.
    #[must_use]
    pub fn key(&self) -> &K {
        &self.key
    }

    /// The key, without inserting it.
    #[must_use]
    pub fn into_key(self) -> K {
        self.key
    }

    /// Inserts `value` for the key, returning it. `O(n)`.
    pub fn insert(self, value: V) -> &'a mut V {
        self.map.entries.insert(self.index, (self.key, value));
        &mut self.map.entries[self.index].1
    }
}

impl<K: fmt::Debug, V> fmt::Debug for VacantEntry<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("VacantEntry").field(&self.key).finish()
    }
}

/// A key a [`SortedMap`] has an entry for, from [`SortedMap::entry`].
pub struct OccupiedEntry<'a, K, V> {
    map: &'a mut SortedMap<K, V>,
    index: usize,
}

impl<'a, K, V> OccupiedEntry<'a, K, V> {
    /// The stored key.
    #[must_use]
    pub fn key(&self) -> &K {
        &self.map.entries[self.index].0
    }

    /// The value.
    #[must_use]
    pub fn get(&self) -> &V {
        &self.map.entries[self.index].1
    }

    /// The value, mutable.
    #[must_use]
    pub fn get_mut(&mut self) -> &mut V {
        &mut self.map.entries[self.index].1
    }

    /// The value, mutable for as long as the map is borrowed.
    #[must_use]
    pub fn into_mut(self) -> &'a mut V {
        &mut self.map.entries[self.index].1
    }

    /// Replaces the value, returning the old one.
    pub fn insert(&mut self, value: V) -> V {
        mem::replace(self.get_mut(), value)
    }

    /// Removes the entry, returning its value. `O(n)`.
    pub fn remove(self) -> V {
        self.map.entries.remove(self.index).1
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for OccupiedEntry<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OccupiedEntry")
            .field(self.key())
            .field(self.get())
            .finish()
    }
}

/// A set of `T` kept in a sorted vector.
///
/// See the [module documentation](self) for its costs. Its methods are
/// named and behave as [`BTreeSet`](alloc::collections::BTreeSet)'s:
/// inserting an item the set holds keeps the one it holds.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SortedSet<T> {
    items: Vec<T>,
}

impl<T> SortedSet<T> {
    /// Creates an empty set without allocating.
    #[must_use]
    pub const fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// The number of items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the set has no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Removes every item, keeping the allocation.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// The items in order.
    pub fn iter(&self) -> slice::Iter<'_, T> {
        self.items.iter()
    }

    /// The items as a sorted slice without duplicates.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }

    /// The items as a sorted vector without duplicates.
    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.items
    }

    /// The least item.
    #[must_use]
    pub fn first(&self) -> Option<&T> {
        self.items.first()
    }

    /// The greatest item.
    #[must_use]
    pub fn last(&self) -> Option<&T> {
        self.items.last()
    }

    /// Keeps only the items `keep` returns `true` for, in order.
    pub fn retain(&mut self, keep: impl FnMut(&T) -> bool) {
        self.items.retain(keep);
    }
}

impl<T: Ord> SortedSet<T> {
    /// The position of `item`, or where it would be inserted.
    fn search<Q>(&self, item: &Q) -> Result<usize, usize>
    where
        T: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.items
            .binary_search_by(|probe| probe.borrow().cmp(item))
    }

    /// Whether the set holds `item`.
    #[must_use]
    pub fn contains<Q>(&self, item: &Q) -> bool
    where
        T: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.search(item).is_ok()
    }

    /// The stored item equal to `item`.
    #[must_use]
    pub fn get<Q>(&self, item: &Q) -> Option<&T>
    where
        T: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        Some(&self.items[self.search(item).ok()?])
    }

    /// Adds `item`, returning whether the set did not hold it. A held item
    /// stays as it is. `O(n)`: see the [module documentation](self).
    pub fn insert(&mut self, item: T) -> bool {
        match self.search(&item) {
            Ok(_) => false,
            Err(index) => {
                self.items.insert(index, item);
                true
            }
        }
    }

    /// Removes `item`, returning whether the set held it. `O(n)`.
    pub fn remove<Q>(&mut self, item: &Q) -> bool
    where
        T: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.take(item).is_some()
    }

    /// Removes `item`, returning the one the set held. `O(n)`.
    pub fn take<Q>(&mut self, item: &Q) -> Option<T>
    where
        T: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let index = self.search(item).ok()?;
        Some(self.items.remove(index))
    }

    /// The items `range` holds, in order.
    pub fn range<Q, R>(&self, range: R) -> slice::Iter<'_, T>
    where
        T: Borrow<Q>,
        Q: Ord + ?Sized,
        R: RangeBounds<Q>,
    {
        let (start, end) = range_positions(&self.items, |item| item, &range);
        self.items[start..end].iter()
    }

    /// The items of `self` that `other` does not hold, in order.
    pub fn difference<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a T> + Clone {
        self.items.iter().filter(move |item| !other.contains(*item))
    }

    /// The items both sets hold, in order.
    pub fn intersection<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a T> + Clone {
        self.items.iter().filter(move |item| other.contains(*item))
    }

    /// The items either set holds, in order, each once.
    pub fn union<'a>(&'a self, other: &'a Self) -> Merge<'a, T> {
        Merge::new(self, other, true)
    }

    /// The items exactly one of the sets holds, in order.
    pub fn symmetric_difference<'a>(&'a self, other: &'a Self) -> Merge<'a, T> {
        Merge::new(self, other, false)
    }

    /// Whether `other` holds every item of `self`.
    #[must_use]
    pub fn is_subset(&self, other: &Self) -> bool {
        self.items.len() <= other.items.len() && self.items.iter().all(|item| other.contains(item))
    }

    /// Whether the sets hold no item in common.
    #[must_use]
    pub fn is_disjoint(&self, other: &Self) -> bool {
        self.intersection(other).next().is_none()
    }

    /// Restores order after items were appended, keeping the last of
    /// equal items.
    fn normalize(&mut self) {
        sort::sort_by(&mut self.items, T::cmp);
        // The last of equal items stays, as collecting a B-tree set keeps.
        self.items.dedup_by(|later, kept| {
            let same = later == kept;
            if same {
                mem::swap(later, kept);
            }
            same
        });
    }
}

/// The items of two [`SortedSet`]s merged in order: their
/// [union](SortedSet::union) or their
/// [symmetric difference](SortedSet::symmetric_difference).
#[derive(Clone, Debug)]
pub struct Merge<'a, T> {
    a: core::iter::Peekable<slice::Iter<'a, T>>,
    b: core::iter::Peekable<slice::Iter<'a, T>>,
    shared: bool,
}

impl<'a, T> Merge<'a, T> {
    fn new(a: &'a SortedSet<T>, b: &'a SortedSet<T>, shared: bool) -> Self {
        Self {
            a: a.items.iter().peekable(),
            b: b.items.iter().peekable(),
            shared,
        }
    }
}

impl<'a, T: Ord> Iterator for Merge<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        loop {
            let order = match (self.a.peek(), self.b.peek()) {
                (Some(a), Some(b)) => a.cmp(b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => return None,
            };
            match order {
                Ordering::Less => return self.a.next(),
                Ordering::Greater => return self.b.next(),
                Ordering::Equal => {
                    self.b.next();
                    let item = self.a.next();
                    if self.shared {
                        return item;
                    }
                }
            }
        }
    }
}

impl<T> Default for SortedSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for SortedSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

impl<T: Ord> FromIterator<T> for SortedSet<T> {
    /// Collects `items` with one sort, keeping the last of equal items, as
    /// collecting a B-tree set does.
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut set = Self {
            items: items.into_iter().collect(),
        };
        set.normalize();
        set
    }
}

impl<T: Ord> Extend<T> for SortedSet<T> {
    /// Adds `items` with one sort and one merge, as inserting each in turn
    /// would: an item the set holds, or one given earlier, stays as it
    /// is. The set is left as it was until every item has been gathered
    /// and sorted, so a panic leaves it whole.
    fn extend<I: IntoIterator<Item = T>>(&mut self, items: I) {
        let mut added: Vec<T> = items.into_iter().collect();
        if added.is_empty() {
            return;
        }
        sort::sort_by(&mut added, T::cmp);
        added.dedup_by(|later, kept| later == kept);
        let places: Vec<Result<usize, usize>> =
            added.iter().map(|item| self.search(item)).collect();
        // Only moves from here, as in `SortedMap::extend`.
        let mut kept = mem::take(&mut self.items).into_iter();
        let mut merged = Vec::with_capacity(kept.len() + added.len());
        let mut taken = 0;
        for (item, place) in added.into_iter().zip(places) {
            if let Err(at) = place {
                merged.extend(kept.by_ref().take(at - taken));
                taken = at;
                merged.push(item);
            }
        }
        merged.extend(kept);
        self.items = merged;
    }
}

impl<'a, T: Ord + Copy + 'a> Extend<&'a T> for SortedSet<T> {
    /// Adds copies of `items` with one sort.
    fn extend<I: IntoIterator<Item = &'a T>>(&mut self, items: I) {
        self.extend(items.into_iter().copied());
    }
}

impl<T: Ord, const N: usize> From<[T; N]> for SortedSet<T> {
    fn from(items: [T; N]) -> Self {
        items.into_iter().collect()
    }
}

impl<T: Ord> From<Vec<T>> for SortedSet<T> {
    /// Sorts `items` and drops duplicates, keeping the last of equal items.
    fn from(items: Vec<T>) -> Self {
        let mut set = Self { items };
        set.normalize();
        set
    }
}

impl<'a, T> IntoIterator for &'a SortedSet<T> {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;

    fn into_iter(self) -> slice::Iter<'a, T> {
        self.items.iter()
    }
}

impl<T> IntoIterator for SortedSet<T> {
    type Item = T;
    type IntoIter = vec::IntoIter<T>;

    /// The items in order.
    fn into_iter(self) -> vec::IntoIter<T> {
        self.items.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{SortedMap, SortedSet};
    use alloc::{
        collections::{BTreeMap, BTreeSet},
        string::{String, ToString},
        vec::Vec,
    };

    /// A deterministic sequence of small keys with repeats.
    fn keys() -> Vec<u32> {
        (0..400_u32).map(|i| (i * 7919) % 97).collect()
    }

    /// Inserts, removals, entries and ranges agree with `BTreeMap`.
    #[test]
    fn map_matches_btree_map() {
        let mut ours = SortedMap::new();
        let mut theirs = BTreeMap::new();
        for (i, key) in keys().into_iter().enumerate() {
            match i % 5 {
                0 => assert_eq!(ours.remove(&key), theirs.remove(&key)),
                1 => {
                    *ours.entry(key).or_insert(0) += i;
                    *theirs.entry(key).or_insert(0) += i;
                }
                _ => assert_eq!(ours.insert(key, i), theirs.insert(key, i)),
            }
            assert_eq!(ours.get(&key), theirs.get(&key));
        }
        assert!(ours.iter().eq(theirs.iter()));
        assert!(ours.range(10..40).eq(theirs.range(10..40)));
        assert!(ours.range(..=40).eq(theirs.range(..=40)));
        assert!(ours.range(50..).rev().eq(theirs.range(50..).rev()));
        assert_eq!(ours.first_key_value(), theirs.first_key_value());
        assert_eq!(ours.last_key_value(), theirs.last_key_value());
    }

    /// Collecting and extending keep the last value of a key, as
    /// `BTreeMap` does.
    #[test]
    fn map_collects_last_values() {
        let pairs: Vec<(u32, usize)> = keys().into_iter().zip(0..).collect();
        let ours: SortedMap<_, _> = pairs.iter().copied().collect();
        let theirs: BTreeMap<_, _> = pairs.iter().copied().collect();
        assert!(ours.iter().eq(theirs.iter()));

        let mut ours = SortedMap::from([(3, "a"), (1, "b")]);
        let mut theirs = BTreeMap::from([(3, "a"), (1, "b")]);
        ours.extend([(2, "c"), (3, "d"), (2, "e")]);
        theirs.extend([(2, "c"), (3, "d"), (2, "e")]);
        assert!(ours.iter().eq(theirs.iter()));
    }

    /// A key whose order and equality see only its id, so which of two
    /// equal keys a collection stores shows in its label.
    #[derive(Clone, Copy, Debug)]
    struct Labeled(u32, &'static str);

    impl PartialEq for Labeled {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Eq for Labeled {}

    impl PartialOrd for Labeled {
        fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }

    impl Ord for Labeled {
        fn cmp(&self, other: &Self) -> core::cmp::Ordering {
            self.0.cmp(&other.0)
        }
    }

    /// Equal keys and items keep the representative the B-tree
    /// collections keep: extending keeps the stored key or item, and
    /// collecting keeps the last.
    #[test]
    fn equal_keys_keep_the_b_tree_representative() {
        let stored = |map: &SortedMap<Labeled, u32>| {
            map.get_key_value(&Labeled(1, "")).map(|(k, v)| (k.1, *v))
        };
        let mut ours = SortedMap::from([(Labeled(1, "old"), 10)]);
        let mut theirs = BTreeMap::from([(Labeled(1, "old"), 10)]);
        ours.extend([
            (Labeled(1, "new"), 20),
            (Labeled(2, "a"), 1),
            (Labeled(2, "b"), 2),
        ]);
        theirs.extend([
            (Labeled(1, "new"), 20),
            (Labeled(2, "a"), 1),
            (Labeled(2, "b"), 2),
        ]);
        assert_eq!(stored(&ours), Some(("old", 20)));
        let labels = |pairs: Vec<(&Labeled, &u32)>| -> Vec<(&'static str, u32)> {
            pairs.into_iter().map(|(k, v)| (k.1, *v)).collect()
        };
        assert_eq!(
            labels(ours.iter().collect()),
            labels(theirs.iter().collect())
        );

        let pairs = [(Labeled(1, "first"), 1), (Labeled(1, "last"), 2)];
        let ours: SortedMap<_, _> = pairs.into_iter().collect();
        let theirs: BTreeMap<_, _> = pairs.into_iter().collect();
        assert_eq!(
            labels(ours.iter().collect()),
            labels(theirs.iter().collect())
        );

        let items = [Labeled(1, "first"), Labeled(1, "last")];
        let ours: SortedSet<_> = items.into_iter().collect();
        let theirs: BTreeSet<_> = items.into_iter().collect();
        assert_eq!(ours.first().map(|k| k.1), theirs.first().map(|k| k.1));
        let mut ours = ours;
        let mut theirs = theirs;
        ours.extend([Labeled(1, "again"), Labeled(0, "a"), Labeled(0, "b")]);
        theirs.extend([Labeled(1, "again"), Labeled(0, "a"), Labeled(0, "b")]);
        let labels = |items: Vec<&Labeled>| -> Vec<&'static str> {
            items.into_iter().map(|k| k.1).collect()
        };
        assert_eq!(
            labels(ours.iter().collect()),
            labels(theirs.iter().collect())
        );
    }

    /// An extend whose items panic part way leaves the collection as it
    /// was: still sorted, every lookup still finding its entry. Needs
    /// unwinding, so targets that abort on panic (wasm32) skip it.
    #[cfg(panic = "unwind")]
    #[test]
    fn extend_survives_a_panicking_iterator() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let mut map = SortedMap::from([(1, "a"), (4, "d")]);
        let mut set = SortedSet::from([1, 4]);
        let caught = catch_unwind(AssertUnwindSafe(|| {
            map.extend([2, 3].into_iter().map(|key| {
                assert!(key != 3, "the third entry fails");
                (key, "b")
            }));
        }));
        assert!(caught.is_err());
        let caught = catch_unwind(AssertUnwindSafe(|| {
            set.extend(
                [2, 3]
                    .into_iter()
                    .inspect(|&item| assert!(item != 3, "fails")),
            );
        }));
        assert!(caught.is_err());
        assert!(map.keys().copied().eq([1, 4]));
        assert!(map.contains_key(&1) && map.contains_key(&4));
        assert!(set.iter().copied().eq([1, 4]));
        assert!(set.contains(&1) && set.contains(&4));
    }

    /// Invalid bounds panic, as the B-tree collections' `range` does.
    #[test]
    #[should_panic(expected = "range start and end are equal and excluded")]
    fn equal_excluded_bounds_panic() {
        use core::ops::Bound;
        let set = SortedSet::from([2]);
        let _ = set.range((Bound::Excluded(2), Bound::Excluded(2)));
    }

    /// A start past the end panics, as the B-tree collections' does.
    #[test]
    #[should_panic(expected = "range start is greater than range end")]
    fn reversed_bounds_panic() {
        use core::ops::Bound;
        let map = SortedMap::from([(2, ())]);
        let _ = map.range((Bound::Included(3), Bound::Included(1)));
    }

    /// Lookups borrow the key, as `BTreeMap`'s do.
    #[test]
    fn map_borrows_keys() {
        let mut map: SortedMap<String, u8> = SortedMap::new();
        map.insert("b".to_string(), 2);
        map.insert("a".to_string(), 1);
        assert_eq!(map.get("a"), Some(&1));
        assert_eq!(map["b"], 2);
        assert!(!map.contains_key("c"));
        assert!(map.keys().eq(["a", "b"]));
    }

    /// Set operations agree with `BTreeSet`.
    #[test]
    fn set_matches_btree_set() {
        let mut ours = SortedSet::new();
        let mut theirs = BTreeSet::new();
        for (i, key) in keys().into_iter().enumerate() {
            if i % 4 == 0 {
                assert_eq!(ours.remove(&key), theirs.remove(&key));
            } else {
                assert_eq!(ours.insert(key), theirs.insert(key));
            }
        }
        assert!(ours.iter().eq(theirs.iter()));
        let other: SortedSet<u32> = (0..50).collect();
        let other_theirs: BTreeSet<u32> = (0..50).collect();
        assert!(ours.difference(&other).eq(theirs.difference(&other_theirs)));
        assert!(
            ours.intersection(&other)
                .eq(theirs.intersection(&other_theirs))
        );
        assert_eq!(ours.is_subset(&other), theirs.is_subset(&other_theirs));
        assert!(ours.union(&other).eq(theirs.union(&other_theirs)));
        assert!(
            ours.symmetric_difference(&other)
                .eq(theirs.symmetric_difference(&other_theirs))
        );
        assert!(ours.range(20..60).eq(theirs.range(20..60)));

        let collected: SortedSet<u32> = keys().into_iter().collect();
        let expected: BTreeSet<u32> = keys().into_iter().collect();
        assert!(collected.iter().eq(expected.iter()));
        let mut extended = SortedSet::from([5_u32, 500]);
        extended.extend(keys());
        let mut expected = BTreeSet::from([5_u32, 500]);
        expected.extend(keys());
        assert!(extended.iter().eq(expected.iter()));
    }
}

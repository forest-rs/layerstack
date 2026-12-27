// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared-state building blocks for tables several threads fill at once.
//!
//! With the `std` feature a [`ReadLock`] is a `RwLock`, and a [`Memo`] and
//! [`Slots`] are `OnceLock`s, so the tables built from them are [`Sync`];
//! without it they are a `RefCell` and `OnceCell`s, for one thread.

use alloc::boxed::Box;

#[cfg(not(feature = "std"))]
use core::cell::{OnceCell as Once, RefCell};
#[cfg(feature = "std")]
use std::sync::{OnceLock as Once, RwLock};

/// A value many threads read at once and one writes at a time: a `RwLock`
/// with the `std` feature, a `RefCell` without.
pub(crate) struct ReadLock<T>(
    #[cfg(feature = "std")] RwLock<T>,
    #[cfg(not(feature = "std"))] RefCell<T>,
);

impl<T> ReadLock<T> {
    pub(crate) fn new(value: T) -> Self {
        #[cfg(feature = "std")]
        let lock = RwLock::new(value);
        #[cfg(not(feature = "std"))]
        let lock = RefCell::new(value);
        Self(lock)
    }

    /// Runs `f` on the value, sharing it with other readers.
    pub(crate) fn read<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        #[cfg(feature = "std")]
        let value = self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(not(feature = "std"))]
        let value = self.0.borrow();
        f(&value)
    }

    /// Runs `f` on the value while no one else reads or writes it.
    pub(crate) fn write<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        #[cfg(feature = "std")]
        let mut value = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(not(feature = "std"))]
        let mut value = self.0.borrow_mut();
        f(&mut value)
    }

    /// The value, to change in place without locking: the exclusive
    /// borrow already keeps everyone else out.
    pub(crate) fn get_mut(&mut self) -> &mut T {
        #[cfg(feature = "std")]
        let value = self
            .0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(not(feature = "std"))]
        let value = self.0.get_mut();
        value
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for ReadLock<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // A writer holding the value, perhaps this very thread, is not
        // waited for.
        #[cfg(feature = "std")]
        let value = self.0.try_read().ok();
        #[cfg(not(feature = "std"))]
        let value = self.0.try_borrow().ok();
        match value {
            Some(value) => f.debug_tuple("ReadLock").field(&*value).finish(),
            None => f.write_str("ReadLock(<locked>)"),
        }
    }
}

impl<T: Default> Default for ReadLock<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// A value computed once, by whichever thread asks first, then read
/// through a shared reference without locking: a `OnceLock` with the `std`
/// feature, a `OnceCell` without.
pub(crate) struct Memo<T>(Once<T>);

impl<T> Memo<T> {
    /// Returns the value, computing it with `f` if no one has yet. Threads
    /// asking while it is computed wait for it.
    pub(crate) fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(f)
    }

    /// The value, if computed, to change in place.
    pub(crate) fn get_mut(&mut self) -> Option<&mut T> {
        self.0.get_mut()
    }

    /// The value, if computed.
    pub(crate) fn get(&self) -> Option<&T> {
        self.0.get()
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for Memo<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Memo").field(&self.0.get()).finish()
    }
}

impl<T> Default for Memo<T> {
    fn default() -> Self {
        Self(Once::new())
    }
}

/// The number of slots in the first chunk of [`Slots`], as a power of two;
/// each later chunk is twice the size of the one before. Small layer
/// imports often use only a few paths and tokens. Keep the first chunk
/// small because every slot is initialized even if it never gets a value.
const FIRST_CHUNK_BITS: u32 = 5;

/// The number of chunks of [`Slots`], enough for every `u32` position.
const CHUNKS: usize = 33 - FIRST_CHUNK_BITS as usize;

/// Values by position, each set once, read through a shared reference
/// without locking while others are set.
///
/// Chunk `k` holds positions `(2^k - 1) << FIRST_CHUNK_BITS` up to the next
/// chunk's first. A chunk, once allocated, never moves, and a value, once
/// set, never changes, so a reference to one lives as long as the slots.
pub(crate) struct Slots<T> {
    chunks: [Once<Box<[Once<T>]>>; CHUNKS],
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            chunks: core::array::from_fn(|_| Once::new()),
        }
    }
}

/// Returns the chunk holding position `n` and its place in that chunk.
fn chunk_of(n: u32) -> (usize, usize) {
    let biased = (n >> FIRST_CHUNK_BITS) + 1;
    let chunk = 31 - biased.leading_zeros();
    let first = ((1_u32 << chunk) - 1) << FIRST_CHUNK_BITS;
    (chunk as usize, (n - first) as usize)
}

impl<T> Slots<T> {
    /// Returns the value at position `n`, or `None` before it is set.
    pub(crate) fn get(&self, n: u32) -> Option<&T> {
        let (chunk, slot) = chunk_of(n);
        self.chunks[chunk].get()?[slot].get()
    }

    /// Sets the value at position `n`, which must not be set yet.
    pub(crate) fn set(&self, n: u32, value: T) {
        let (chunk, slot) = chunk_of(n);
        let chunk = self.chunks[chunk].get_or_init(|| {
            // The last chunks hold more positions than 32-bit memory can.
            let len = usize::try_from(1_u64 << (FIRST_CHUNK_BITS as usize + chunk))
                .expect("slot capacity");
            (0..len).map(|_| Once::new()).collect()
        });
        if chunk[slot].set(value).is_err() {
            unreachable!("each position is set once");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_cover_positions_without_gaps() {
        assert_eq!(chunk_of(0), (0, 0));
        let mut end = 0_u64;
        for index in 0..CHUNKS - 1 {
            let size = 1_u64 << (FIRST_CHUNK_BITS as usize + index);
            end += size;
            let edge = u32::try_from(end).unwrap();
            assert_eq!(
                chunk_of(edge - 1),
                (index, usize::try_from(size).unwrap() - 1)
            );
            assert_eq!(chunk_of(edge), (index + 1, 0));
        }
        let (last, slot) = chunk_of(u32::MAX);
        assert_eq!(last, CHUNKS - 1);
        assert!((slot as u64) < 1_u64 << (FIRST_CHUNK_BITS as usize + last));
    }

    #[test]
    fn slots_read_what_was_set() {
        let slots: Slots<u32> = Slots::default();
        for n in [0, 5, 31, 32, 95, 96, 70_000] {
            assert_eq!(slots.get(n), None);
            slots.set(n, n * 2);
            assert_eq!(slots.get(n), Some(&(n * 2)));
        }
        assert_eq!(slots.get(6), None);
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Path and predicate expressions are flat lists of operators and operands
//! in prefix order (each operator before its operands, a left operand's
//! entries before the right's), as OpenUSD stores them
//! (`SdfPathExpression` and `SdfPredicateExpression` keep their operations
//! in a vector and walk it with an explicit stack). Nothing about them
//! recurses, so no expression, however deep, can exhaust the stack.
//!
//! The lists are deques: combining two expressions moves the smaller one's
//! entries onto the larger one's, at either end, so building an expression
//! of `n` operands takes `O(n log n)` moves whatever its shape. OpenUSD
//! appends the left operand's entries to the right's, which is quadratic
//! in a left-nested chain such as a parsed `/A + /B + ...`.

use alloc::{collections::VecDeque, vec::Vec};
use core::ops::ControlFlow;

/// `front` then `back`, moving the shorter onto the longer.
pub(super) fn concat<T>(mut front: VecDeque<T>, mut back: VecDeque<T>) -> VecDeque<T> {
    if front.len() >= back.len() {
        front.append(&mut back);
        front
    } else {
        while let Some(item) = front.pop_back() {
            back.push_front(item);
        }
        back
    }
}

/// A node open in a [`walk`], with how many of its operands are done.
pub(super) type Open<'a, N> = (&'a N, usize);

/// Where a [`walk`] is: at `node`, with `done` of its operands done,
/// inside `parent`.
pub(super) struct Step<'a, N> {
    pub(super) node: &'a N,
    pub(super) done: usize,
    pub(super) parent: Option<Open<'a, N>>,
}

/// Walks the prefix-ordered `nodes`, as `SdfPathExpression::WalkWithOpStack`
/// does, with a stack of the open operators: an operand (arity 0) is
/// visited once; an operator of arity `n` is visited `n + 1` times, before
/// its first operand, between operands and after its last.
///
/// Stops when `visit` breaks, and says whether it did.
pub(super) fn walk<N>(
    nodes: &VecDeque<N>,
    arity: fn(&N) -> usize,
    visit: &mut dyn FnMut(Step<'_, N>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut open: Stack<Option<Open<'_, N>>> = Stack::new(None);
    for node in nodes {
        let parent = open.last().flatten();
        visit(Step {
            node,
            done: 0,
            parent,
        })?;
        if arity(node) > 0 {
            open.push(Some((node, 0)));
            continue;
        }
        // A finished operand advances its operator, which may finish too.
        while let Some((node, done)) = open.pop().flatten() {
            let done = done + 1;
            visit(Step {
                node,
                done,
                parent: open.last().flatten(),
            })?;
            if done < arity(node) {
                open.push(Some((node, done)));
                break;
            }
        }
    }
    ControlFlow::Continue(())
}

/// A stack that keeps its first eight entries in place: walks and
/// matches rarely nest deeper, and should not allocate when they do not.
pub(super) struct Stack<T> {
    inline: [T; 8],
    len: usize,
    spilled: Vec<T>,
}

impl<T: Copy> Stack<T> {
    /// An empty stack; `fill` fills the places not in use.
    pub(super) fn new(fill: T) -> Self {
        Self {
            inline: [fill; 8],
            len: 0,
            spilled: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, value: T) {
        match self.inline.get_mut(self.len) {
            Some(slot) => *slot = value,
            None => self.spilled.push(value),
        }
        self.len += 1;
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        self.len = self.len.checked_sub(1)?;
        match self.inline.get(self.len) {
            Some(slot) => Some(*slot),
            None => self.spilled.pop(),
        }
    }

    pub(super) fn last(&self) -> Option<T> {
        let top = self.len.checked_sub(1)?;
        match self.inline.get(top) {
            Some(slot) => Some(*slot),
            None => self.spilled.last().copied(),
        }
    }
}

/// Rebuilds a prefix-ordered expression bottom-up, one operand at a time,
/// left to right: the caller passes each operator to [`Rebuild::open`]
/// and each operand's replacement to [`Rebuild::push`], and operators are
/// applied as soon as their operands are in.
pub(super) struct Rebuild<O, T> {
    /// Operators waiting for operands, with how many they still need.
    pending: Vec<(O, usize)>,
    /// Finished operands of the pending operators.
    values: Vec<T>,
}

impl<O: Copy, T> Rebuild<O, T> {
    pub(super) fn new() -> Self {
        Self {
            pending: Vec::new(),
            values: Vec::new(),
        }
    }

    /// Takes in the operator `op`, which needs `arity` operands.
    pub(super) fn open(&mut self, op: O, arity: usize) {
        self.pending.push((op, arity));
    }

    /// The replacement of the last operand, applying each operator it
    /// completes with `apply(op, operands)`, operands left to right.
    pub(super) fn push(&mut self, value: T, apply: &mut impl FnMut(O, &mut Vec<T>) -> T) {
        self.values.push(value);
        while let Some(top) = self.pending.last_mut() {
            top.1 -= 1;
            if top.1 > 0 {
                break;
            }
            let op = top.0;
            self.pending.pop();
            let value = apply(op, &mut self.values);
            self.values.push(value);
        }
    }

    /// The rebuilt expression, once every operand is in.
    pub(super) fn finish(mut self) -> Option<T> {
        debug_assert!(
            self.pending.is_empty() && self.values.len() <= 1,
            "every operator has its operands"
        );
        self.values.pop()
    }
}

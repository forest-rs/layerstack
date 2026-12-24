// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reverse dependencies in the population a consumer actually holds.
//! Keep one link per namespace edge rather than one link per ancestor
//! per subscription. A removal uses the interned path even after its prim
//! has disappeared. Neither lookup nor deletion walks the live stage.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use layerstack::{PathId, PathInterner};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Edge<T> {
    Start,
    Child(PathId),
    Reader(T),
}

#[derive(Clone, Debug)]
pub(crate) struct Dependencies<T>(BTreeSet<(PathId, Edge<T>)>);

impl<T> Default for Dependencies<T> {
    fn default() -> Self {
        Self(BTreeSet::new())
    }
}

impl<T: Copy + Ord> Dependencies<T> {
    fn edges(&self, root: PathId) -> impl Iterator<Item = Edge<T>> + '_ {
        self.0
            .range((root, Edge::Start)..)
            .take_while(move |(p, _)| *p == root)
            .map(|(_, edge)| *edge)
    }

    pub(crate) fn has_reader(&self, path: PathId) -> bool {
        self.edges(path).any(|edge| matches!(edge, Edge::Reader(_)))
    }

    pub(crate) fn insert(&mut self, paths: &PathInterner, mut at: PathId, reader: T) {
        if !self.0.insert((at, Edge::Reader(reader))) {
            return;
        }
        while let Some(parent) = paths.parent(at) {
            if !self.0.insert((parent, Edge::Child(at))) {
                break;
            }
            at = parent;
        }
    }

    pub(crate) fn remove(&mut self, paths: &PathInterner, mut at: PathId, reader: T) {
        if !self.0.remove(&(at, Edge::Reader(reader))) {
            return;
        }
        while self.edges(at).next().is_none() {
            let Some(parent) = paths.parent(at) else {
                break;
            };
            self.0.remove(&(parent, Edge::Child(at)));
            at = parent;
        }
    }

    /// A reader can depend on several paths in this subtree. Callers fold
    /// the results by reader before doing any work. Returns edges examined.
    pub(crate) fn visit(&self, root: PathId, mut visit: impl FnMut(T)) -> usize {
        let mut stack = Vec::new();
        let mut at = root;
        let mut examined = 0;
        loop {
            for edge in self.edges(at) {
                examined += 1;
                match edge {
                    Edge::Start => unreachable!(),
                    Edge::Child(child) => stack.push(child),
                    Edge::Reader(reader) => visit(reader),
                }
            }
            let Some(child) = stack.pop() else { break };
            at = child;
        }
        examined
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

pub(crate) fn under(scene: &layerstack_schemas::Scene<'_>, path: PathId, root: PathId) -> bool {
    let paths = scene.store().paths();
    let mut at = Some(path);
    while let Some(current) = at {
        if current == root {
            return true;
        }
        at = paths.parent(current);
    }
    false
}

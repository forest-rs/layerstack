// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading a relationship's targets, directly or forwarded, with the
//! target path errors composition met. AOUSD Core §12.4; OpenUSD
//! `UsdRelationship::GetTargets` and `GetForwardedTargets`.
use super::*;
use crate::{InconsistentPropertyType, PropertyKind, TargetPath};
use alloc::vec;

/// A relationship's targets, whether any are authored, and the target path
/// errors composition met reading them: what OpenUSD's
/// `UsdRelationship::GetTargets` and `GetForwardedTargets` compute, their
/// `bool` result included ([`Self::is_ok`]).
///
/// The targets are what composition kept: a path it dropped is not among
/// them and is reported in [`Self::errors`] instead. OpenUSD fills the same
/// partial list when it returns `false`, and its schemas differ in what
/// they do with it: some read the list anyway (material bindings, render
/// products), others treat the read as failed (coordinate-system bindings,
/// skeleton bindings, volume fields). [`Self::is_ok`] is the test the
/// latter make.
///
/// Spec: AOUSD Core §10.3.2 (an arc maps its target's namespace), §12.4
/// (relationship targets).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct RelationshipTargets {
    /// The targets, in order, each once. Forwarded, these are the terminal
    /// targets: each relationship target is replaced by its own forwarded
    /// targets, depth first, and a relationship already visited forwards
    /// nothing again.
    pub targets: Vec<TargetPath>,
    /// Whether the targets are authored. Read directly: some opinion of
    /// the relationship authors a target list op that edits anything, an
    /// explicit empty list included (OpenUSD's `hasTargetOpinions`).
    /// Forwarded: the relationship contributes a terminal target, or, when
    /// it has no targets, is authored as above, or forwards to a
    /// relationship for which this holds. A relationship that forwards only
    /// to relationships without target opinions, or only around a cycle,
    /// is not authored.
    ///
    /// Composition removes the paths an arc cannot map, so an opinion
    /// across an arc whose every path it cannot map reads here as no
    /// opinion, where OpenUSD counts the list op it authored. Inserting
    /// such paths is an error either way, and the read is not ok in
    /// either. Only deleting them is not: OpenUSD's read of a relationship
    /// with no other opinion then returns `true` with no targets, and
    /// [`Self::is_ok`] does not, so a skeleton binding through it stops
    /// inheritance in OpenUSD and is looked for further up here.
    pub authored: bool,
    /// The target path errors composition met in the relationships read,
    /// in [`Stage::composition_errors`] order for each relationship, the
    /// relationships in the order the read reached them: a root read again
    /// around a cycle reports its errors again, as OpenUSD warns again.
    /// Composition reports an error once for each spec, path and arc, so a
    /// path one list op inserts twice (prepended and appended) is one error
    /// here and two OpenUSD warnings.
    pub errors: Vec<TargetError>,
}

impl RelationshipTargets {
    /// Whether the read succeeded as OpenUSD counts it: the targets are
    /// [`authored`](Self::authored) and no relationship read met a target
    /// path error. This is the `bool` `UsdRelationship::GetTargets` and
    /// `GetForwardedTargets` return.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.authored && self.errors.is_empty()
    }
}

/// A target path error composition met reading a relationship's targets
/// (see [`RelationshipTargets::errors`]).
///
/// OpenUSD reports these while composing the targets
/// (`PcpComposeTargetPaths`, through `UsdProperty::_GetTargets`), and they
/// make the read return `false`:
/// [`CompositionError::InvalidExternalTargetPath`], a path an arc cannot map
/// (outside a reference's or payload's namespace, or a class's own
/// instance), and [`CompositionError::InconsistentPropertyType`], a weaker
/// attribute spec of the relationship. Layerstack also drops a path a class
/// authors to an instance of itself
/// ([`CompositionError::InvalidInstanceTargetPath`], as
/// `PcpCache::ComputeRelationshipTargetPaths` does); `UsdRelationship` in
/// OpenUSD 26.11 does not check that case and keeps the path, so a read
/// that meets it is incomplete here and complete there.
///
/// A spec of the relationship that is an attribute contributes no target,
/// so the paths composition could not map in its connections are not
/// errors of the read; only its kind is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TargetError {
    /// The relationship whose targets met the error: the one read, or one
    /// it forwards through.
    pub relationship: PropertyPath,
    /// The error, as [`Stage::composition_errors`] reports it.
    pub error: CompositionError,
}

/// The property a target path error is reported for, or `None` for an
/// error of another kind (see [`TargetError`]).
pub(super) fn target_error_property(error: &CompositionError) -> Option<PropertyPath> {
    let (prim, property) = match error {
        CompositionError::InvalidExternalTargetPath(e) => (e.prim, e.property),
        CompositionError::InvalidInstanceTargetPath(e) => (e.prim, e.property),
        CompositionError::InconsistentPropertyType(e) => (e.prim, e.property),
        _ => return None,
    };
    Some(PropertyPath::new(prim, property))
}

/// Work performed by one retained forwarded-relationship query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RelationshipQueryWork {
    /// Target resolutions, including missing or incompatible relationships.
    pub evaluations: u64,
    /// Reads reused from unchanged forwarding dependencies.
    pub cache_hits: u64,
}

/// Retained terminal targets and every prim visited during forwarding.
/// Missing property targets are dependencies too: creation as a relationship
/// must invalidate a previously terminal path. Cycles retain all visited prims.
/// Store-local paths must stay with their original interners. No notices are
/// needed; each read checks immutable prim identities. AOUSD Core §12.4.
#[derive(Clone, Debug)]
pub struct RelationshipQuery {
    path: PropertyPath,
    cached: Option<Option<RelationshipTargets>>,
    snapshots: Vec<PrimSnapshot>,
    work: RelationshipQueryWork,
}
impl RelationshipQuery {
    /// Binds a concrete relationship path; resolution happens on first read.
    pub fn new(path: PropertyPath) -> Self {
        Self {
            path,
            cached: None,
            snapshots: Vec::new(),
            work: RelationshipQueryWork::default(),
        }
    }
    /// Whether all visited forwarding prims still have their captured records.
    pub fn is_current(&self, stage: &Stage) -> bool {
        self.cached.is_some() && self.snapshots.iter().all(|s| s.is_current(stage))
    }
    /// Resolves forwarded targets or returns their retained value. `None` means
    /// the root is absent or not a relationship; an empty vector is a relationship
    /// with no terminal targets. Returning a vector copies only the target paths.
    /// Like [`Relationship::forwarded_targets`](crate::Relationship::forwarded_targets),
    /// this ignores target path errors; [`Self::resolve`] reports them.
    pub fn get(&mut self, stage: &Stage) -> Option<Vec<TargetPath>> {
        self.read(stage).map(|read| read.targets.clone())
    }
    /// Resolves the forwarded targets with whether they are authored and
    /// the target path errors met, or returns their retained value, as
    /// [`Relationship::resolve_forwarded_targets`](crate::Relationship::resolve_forwarded_targets)
    /// reads them. `None` means the root is absent or not a relationship.
    /// The errors belong to the visited prims' compositions, so the same
    /// snapshots keep them current.
    pub fn resolve(&mut self, stage: &Stage) -> Option<RelationshipTargets> {
        self.read(stage).cloned()
    }
    /// The retained read, resolved again first unless it is current.
    fn read(&mut self, stage: &Stage) -> Option<&RelationshipTargets> {
        if self.is_current(stage) {
            self.work.cache_hits = self.work.cache_hits.saturating_add(1);
        } else {
            let (read, snapshots) = stage.forwarded_with_snapshots(self.path, true, true);
            self.snapshots = snapshots;
            self.cached = Some(
                (stage.property_kind(self.path) == Some(PropertyKind::Relationship))
                    .then_some(read),
            );
            self.work.evaluations = self.work.evaluations.saturating_add(1);
        }
        self.cached
            .as_ref()
            .expect("resolved relationship query")
            .as_ref()
    }
    /// Drops retained dependencies/targets, preserving cumulative work counters.
    pub fn clear(&mut self) {
        self.cached = None;
        self.snapshots.clear();
    }
    /// Cumulative resolution and reuse work.
    pub fn work(&self) -> RelationshipQueryWork {
        self.work
    }
}
impl Stage {
    /// Composed authored or schema-defined property kind.
    ///
    /// Every handle lookup asks this, so it reads the strongest property
    /// spec's kind without building the whole declaration.
    #[inline]
    pub(crate) fn property_kind(&self, path: PropertyPath) -> Option<PropertyKind> {
        let index = self.prims.shared_index(&path.prim_path())?;
        if let Some(defined) = index
            .type_info
            .as_ref()
            .and_then(|info| info.definition.property(path.property()))
        {
            return Some(defined.kind);
        }
        index
            .strongest_property(path.property())
            .map(|spec| spec.kind)
    }
    /// The targets of the relationship `path`, read directly, with whether
    /// they are authored and the target path errors composition met (see
    /// [`RelationshipTargets`]). OpenUSD: `UsdRelationship::GetTargets`.
    pub(crate) fn relationship_targets(&self, path: PropertyPath) -> RelationshipTargets {
        if self.authored_as_attribute(path) {
            return RelationshipTargets::default();
        }
        let mut read = RelationshipTargets {
            targets: self
                .resolve_target_list_path(path)
                .map(|resolved| resolved.value)
                .unwrap_or_default(),
            authored: self.has_target_opinions(path),
            errors: Vec::new(),
        };
        self.target_errors(path, &mut read.errors);
        read
    }

    /// The targets of the relationship `path`, read directly, without
    /// telling whether they are authored or which errors were met: the
    /// list [`Self::relationship_targets`] reads, for the reads that want
    /// only the paths.
    pub(crate) fn relationship_target_list(&self, path: PropertyPath) -> Vec<TargetPath> {
        if self.authored_as_attribute(path) {
            return Vec::new();
        }
        self.resolve_target_list_path(path)
            .map(|resolved| resolved.value)
            .unwrap_or_default()
    }

    /// Whether the strongest spec of the property at `path` is an
    /// attribute, which a schema can still define as a relationship (a
    /// `PointInstancer`'s `prototypes` authored as `int prototypes.connect`).
    /// OpenUSD reads no targets then: `PcpComposeTargetPaths` raises a
    /// runtime error for a defining spec of the wrong type and composes
    /// nothing, so `UsdRelationship::GetTargets` returns `false` with no
    /// target and no target path error.
    fn authored_as_attribute(&self, path: PropertyPath) -> bool {
        self.prims
            .shared_index(&path.prim_path())
            .and_then(|index| index.strongest_property(path.property()))
            .is_some_and(|spec| spec.kind == PropertyKind::Attribute)
    }

    /// Whether some opinion of the property at `path` authors a target list
    /// op that edits anything, an explicit empty list included. OpenUSD:
    /// `hasTargetOpinions` in `PcpComposeTargetPaths`, which counts each
    /// list op for which `SdfListOp::HasKeys` holds.
    fn has_target_opinions(&self, path: PropertyPath) -> bool {
        self.opinions(path.prim_path(), path.property(), Lookup::Property)
            .is_some_and(|(_, opinions)| {
                opinions
                    .records()
                    .iter()
                    .any(|opinion| opinion.value.targets().is_some_and(|op| !op.is_empty()))
            })
    }

    /// Appends the target path errors composition reported for the
    /// property at `path`, in [`Self::composition_errors`] order. Scans the
    /// errors only for a property that has one.
    fn target_errors(&self, path: PropertyPath, out: &mut Vec<TargetError>) {
        if !self.target_error_properties.contains(&path) {
            return;
        }
        let errors = || {
            self.errors
                .iter()
                .filter(move |error| target_error_property(error) == Some(path))
        };
        // The specs of another kind than the relationship's, whose
        // connections OpenUSD never maps reading its targets: composition
        // maps them before it drops the spec, and reports the paths it
        // cannot map.
        let conflicting = |layer: LayerId, spec: &SpecPath| {
            errors().any(|error| {
                matches!(error, CompositionError::InconsistentPropertyType(error)
                    if error.conflicting_layer == layer && error.conflicting_spec == *spec)
            })
        };
        out.extend(
            errors()
                .filter(|error| match error {
                    CompositionError::InconsistentPropertyType(error) => {
                        self.target_read_meets(error)
                    }
                    CompositionError::InvalidExternalTargetPath(error) => {
                        !conflicting(error.layer, &error.spec)
                    }
                    CompositionError::InvalidInstanceTargetPath(error) => {
                        !conflicting(error.layer, &error.spec)
                    }
                    _ => true,
                })
                .map(|error| TargetError {
                    relationship: path,
                    error: error.clone(),
                }),
        );
    }

    /// Whether reading the relationship's targets meets the conflicting
    /// spec of `error`. OpenUSD gathers the specs node by node, strongest
    /// first, and stops reading a node's layers at its first explicit
    /// target list (the `break` in `PcpComposeTargetPaths`), so a
    /// conflicting spec weaker than an explicit list in its own node is
    /// not read there. The spec's layer can sit in several nodes at its
    /// site (two layer stacks sharing a sublayer): it is met when one of
    /// them reads it. Pcp's property index, which
    /// [`Self::composition_errors`] follows, reports it either way, once.
    fn target_read_meets(&self, error: &InconsistentPropertyType) -> bool {
        let Some(graph) = self.explain_prim_graph(error.prim) else {
            return true;
        };
        let Some((_, opinions)) = self.opinions(error.prim, error.property, Lookup::Property)
        else {
            return true;
        };
        let site = error.conflicting_spec.prim_spec();
        let mut holders = graph
            .nodes()
            .filter(|(_, node)| node.contributes() && *node.site() == site)
            .filter_map(|(_, node)| Some((node, node.layer_strength(error.conflicting_layer)?)))
            .peekable();
        if holders.peek().is_none() {
            return true;
        }
        // A node's explicit list stops the read of the weaker layers of
        // every node at the same site of the same layer stack: they read
        // the same layers.
        holders.any(|(holder, conflicting)| {
            !opinions.iter().any(|opinion| {
                opinion
                    .value()
                    .targets()
                    .is_some_and(|op| op.explicit.is_some())
                    && graph.node(opinion.node()).is_some_and(|node| {
                        *node.site() == site
                            && node.layer_stack_identifier() == holder.layer_stack_identifier()
                            && holder
                                .layer_strength(opinion.layer())
                                .is_some_and(|strength| strength < conflicting)
                    })
            })
        })
    }

    /// The forwarded targets of the relationship `root` (see
    /// [`RelationshipTargets`]); empty and not authored when `root` is not
    /// a relationship. OpenUSD: `UsdRelationship::GetForwardedTargets`.
    pub(crate) fn forwarded_relationship_targets(&self, root: PropertyPath) -> RelationshipTargets {
        self.forwarded_with_snapshots(root, false, true).0
    }

    /// The forwarded targets of the relationship `root`, without telling
    /// whether they are authored or which errors were met: the list
    /// [`Self::forwarded_relationship_targets`] reads, for the reads that
    /// want only the paths.
    pub(crate) fn forwarded_relationship_target_list(&self, root: PropertyPath) -> Vec<TargetPath> {
        self.forwarded_with_snapshots(root, false, false).0.targets
    }

    /// Forwards from `root` as OpenUSD's `_GetForwardedTargetsImpl` does,
    /// depth first, with an explicit stack instead of recursion so that an
    /// adversarial chain cannot exhaust the call stack. A target that names
    /// a relationship is replaced by that relationship's forwarded targets
    /// the first time it is reached, and by nothing after; `root` itself is
    /// not marked visited until a cycle reaches it, as in OpenUSD. A prim
    /// target, a missing property and an attribute are terminal.
    ///
    /// With `retain`, also snapshots every prim a property target names,
    /// for [`RelationshipQuery`]: a missing property that later becomes a
    /// relationship changes the result. Without `diagnose`, reads only the
    /// targets: the result is not authored and has no errors.
    fn forwarded_with_snapshots(
        &self,
        root: PropertyPath,
        retain: bool,
        diagnose: bool,
    ) -> (RelationshipTargets, Vec<PrimSnapshot>) {
        /// One relationship being forwarded: its own targets, the next to
        /// visit, and whether it is authored so far.
        struct Frame {
            targets: Vec<TargetPath>,
            next: usize,
            authored: bool,
        }
        let mut snapshots = if retain {
            vec![self.prim_snapshot(root.prim_path())]
        } else {
            Vec::new()
        };
        let mut read = RelationshipTargets::default();
        if self.property_kind(root) != Some(PropertyKind::Relationship) {
            return (read, snapshots);
        }
        let mut prims = HashSet::new();
        if retain {
            prims.insert(root.prim_path());
        }
        let mut visited = HashSet::new();
        let mut unique = HashSet::new();
        // A relationship without targets is authored when it has target
        // opinions; one with targets only through what it reaches.
        let frame = |path: PropertyPath, errors: &mut Vec<TargetError>| {
            if !diagnose {
                return Frame {
                    targets: self.relationship_target_list(path),
                    next: 0,
                    authored: false,
                };
            }
            let own = self.relationship_targets(path);
            errors.extend(own.errors);
            Frame {
                authored: own.targets.is_empty() && own.authored,
                targets: own.targets,
                next: 0,
            }
        };
        let mut stack = vec![frame(root, &mut read.errors)];
        read.authored = loop {
            let Some(top) = stack.last_mut() else {
                unreachable!("the root frame is popped last");
            };
            let Some(&target) = top.targets.get(top.next) else {
                let done = stack.pop().expect("the frame just read");
                match stack.last_mut() {
                    Some(parent) => {
                        parent.authored |= done.authored;
                        continue;
                    }
                    None => break done.authored,
                }
            };
            top.next += 1;
            if let TargetPath::Property(path) = target {
                if retain && prims.insert(path.prim_path()) {
                    snapshots.push(self.prim_snapshot(path.prim_path()));
                }
                if self.property_kind(path) == Some(PropertyKind::Relationship) {
                    if visited.insert(path) {
                        let next = frame(path, &mut read.errors);
                        stack.push(next);
                    }
                    continue;
                }
            }
            top.authored = true;
            if unique.insert(target) {
                read.targets.push(target);
            }
        };
        (read, snapshots)
    }
}

#[cfg(test)]
mod tests;

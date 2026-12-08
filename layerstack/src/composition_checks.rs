// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validation of composed scene description.
//!
//! These checks find the composition errors that do not stop an arc from
//! being followed, but make some of the scene description it brings in
//! invalid. Each reports a [`CompositionError`] and, where OpenUSD ignores
//! the offending specs, drops them the same way, so a check never changes a
//! resolved value that OpenUSD keeps.
//!
//! Spec: AOUSD Core §10.6 (composition errors).

use alloc::{sync::Arc, vec::Vec};

use hashbrown::{HashMap, HashSet};

use crate::{
    composition_error::{
        CompositionError, InconsistentPropertyType, InvalidExternalTargetPath,
        InvalidInstanceTargetPath,
    },
    doc::{FieldValue, LayerId, LayerStore},
    interner::TokenId,
    path::{Path, PathId, PropertyPath, TargetPath},
    prim_index::{ArcKind, FieldKey, OpinionRef, OpinionValue, PrimIndex, SourceId},
    spec_path::SpecPath,
    target_translation::{PrimMap, is_relational, map_relational},
};

/// The composition errors found, deduplicated and kept in the order found,
/// and the target paths found authored inside the class an inherit maps.
#[derive(Debug, Default)]
pub(crate) struct Findings {
    errors: Vec<CompositionError>,
    seen: HashSet<CompositionError>,
    /// `(composed prim, property, mapped target)` for each target path
    /// authored inside the class an inherit maps: it targets no instance of
    /// the class (see [`drop_instance_targets`]).
    class_internal_targets: HashSet<(PathId, TokenId, TargetPath)>,
}

impl Findings {
    /// Whether nothing is recorded.
    pub(crate) fn is_empty(&self) -> bool {
        self.errors.is_empty() && self.class_internal_targets.is_empty()
    }

    /// Records the findings of `other` after these, as if found in order:
    /// the findings of one prim's index, merged in traversal order.
    pub(crate) fn extend(&mut self, other: Self) {
        for error in other.errors {
            self.report(error);
        }
        self.class_internal_targets
            .extend(other.class_internal_targets);
    }

    /// Records `error` unless it was already recorded.
    pub(crate) fn report(&mut self, error: CompositionError) {
        if self.seen.insert(error.clone()) {
            self.errors.push(error);
        }
    }

    /// Records that the target path `target` of `prim`'s `property` was
    /// authored inside the class an inherit maps.
    pub(crate) fn note_class_internal_target(
        &mut self,
        prim: PathId,
        property: TokenId,
        target: TargetPath,
    ) {
        self.class_internal_targets.insert((prim, property, target));
    }

    /// Whether [`Self::note_class_internal_target`] recorded `target`.
    pub(crate) fn is_class_internal_target(
        &self,
        prim: PathId,
        property: TokenId,
        target: TargetPath,
    ) -> bool {
        self.class_internal_targets
            .contains(&(prim, property, target))
    }

    /// The errors recorded so far, in the order found.
    pub(crate) fn errors(&self) -> &[CompositionError] {
        &self.errors
    }

    /// The recorded errors, in the order found.
    pub(crate) fn into_errors(self) -> Vec<CompositionError> {
        self.errors
    }
}

/// Drops each property spec of `prim`'s index whose kind differs from the
/// kind of the property's strongest spec, reporting
/// [`InconsistentPropertyType`] for each. `index` must be ranked
/// ([`PrimIndex::finalize`]).
///
/// Spec: AOUSD Core §7.6.3, §10.6. OpenUSD: `_GetPrimProperty` in
/// `pxr/usd/pcp/propertyIndex.cpp` ignores a spec whose `SdfSpecType`
/// differs from the first spec's. Attribute type and variability mismatches
/// are not checked: OpenUSD ignores them in USD mode.
pub(crate) fn drop_inconsistent_property_kinds(
    prim: PathId,
    index: &mut PrimIndex,
    findings: &mut Findings,
) {
    if !index.has_stacked_fields() {
        return;
    }
    let mut removed = Vec::new();
    for (field, opinions) in index.field_groups() {
        // One opinion has none to differ from.
        if opinions.len() < 2 {
            continue;
        }
        let FieldKey::Property(property) = field else {
            continue;
        };
        let mut specs = opinions
            .iter()
            .filter_map(|opinion| Some((opinion, opinion.value().as_property()?.kind)));
        let Some((defining, defining_kind)) = specs.next() else {
            continue;
        };
        let conflicting: Vec<OpinionRef<'_>> = specs
            .filter(|(_, kind)| *kind != defining_kind)
            .map(|(opinion, _)| opinion)
            .collect();
        for opinion in &conflicting {
            findings.report(CompositionError::InconsistentPropertyType(
                InconsistentPropertyType {
                    prim,
                    property,
                    defining_layer: defining.layer(),
                    defining_spec: defining.spec_path(),
                    defining_kind,
                    conflicting_layer: opinion.layer(),
                    conflicting_spec: opinion.spec_path(),
                },
            ));
        }
        // A source authors one opinion of a field.
        removed.extend(
            conflicting
                .into_iter()
                .map(|opinion| (field, opinion.opinion().source)),
        );
    }
    if !removed.is_empty() {
        index.retain_opinions(|opinion| {
            !removed
                .iter()
                .any(|(field, source)| *field == FieldKey::of(opinion) && *source == opinion.source)
        });
    }
}

/// How an arc maps the paths its specs author into the stage namespace:
/// through its own map function composed with those of the arcs above it
/// (the node's map to the root, built in `prim_indexing`).
///
/// OpenUSD: a node's map-to-root function (`PcpNodeRef::GetMapToRoot`,
/// `PcpMapExpression` in `pxr/usd/pcp/mapExpression.cpp`).
#[derive(Clone, Copy)]
pub(crate) struct ArcPathMap<'a> {
    /// The arc.
    pub(crate) arc: ArcKind,
    /// The arc's target prim, in the namespace its specs are authored in.
    pub(crate) source: &'a Path,
    /// Maps a path authored in the arc's target namespace to the stage
    /// namespace; `None` when the arcs cannot map it.
    pub(crate) map: &'a dyn Fn(&dyn LayerStore, PathId) -> Option<PathId>,
    /// Whether the arcs map every path outside their pairs to itself
    /// (`PcpMapFunction::HasRootIdentity`), as they map a relative path
    /// in a relational target's bracket.
    pub(crate) root_identity: bool,
}

impl ArcPathMap<'_> {
    /// Maps `path`, or returns `None` when the arcs cannot map it.
    fn map(&self, store: &dyn LayerStore, path: PathId) -> Option<PathId> {
        (self.map)(store, path)
    }

    /// Whether `target` is authored beneath the arc's target.
    fn is_inside(&self, store: &dyn LayerStore, target: TargetPath) -> bool {
        self.source
            .is_prefix_of(store.paths().resolve(target.prim_path()))
    }

    /// Maps `target`; a relational attribute or mapper target maps the
    /// paths in its brackets too, and does not map unless they all do
    /// (`Pcp_TranslatePath`, see [`crate::target_translation`]).
    fn map_target(&self, store: &dyn LayerStore, target: TargetPath) -> Option<TargetPath> {
        match target {
            TargetPath::Prim(path) => self.map(store, path).map(TargetPath::Prim),
            TargetPath::Property(path) if is_relational(store.tokens(), path.property()) => {
                let map = |prim: PathId| self.map(store, prim);
                let map = PrimMap {
                    map: &map,
                    root_identity: self.root_identity,
                };
                map_relational(store.tokens(), store.paths(), path, &map).map(TargetPath::Property)
            }
            TargetPath::Property(path) => self
                .map(store, path.prim_path())
                .map(|prim| TargetPath::Property(PropertyPath::new(prim, path.property()))),
        }
    }
}

/// The property spec a set of target paths is authored on: `property` of
/// the composed prim `prim`, from `layer`.
///
/// It names the spec by its prim's path, borrowed: the spec's own path is
/// built only for an error, which few opinions report. OpenUSD 26.11
/// likewise builds the site of a property indexing error only when it
/// reports one (`Pcp_PropertyIndexer::_GetPropSite`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct TargetOwner<'a> {
    pub(crate) prim: PathId,
    pub(crate) property: TokenId,
    pub(crate) layer: LayerId,
    /// The path, in the property's stack, of the prim spec holding the
    /// property spec.
    pub(crate) prim_spec: &'a SpecPath,
}

/// Maps the relationship targets or attribute connections of `value`, a
/// spec brought in across `map`'s arc, into the arc's destination.
///
/// A path the arc cannot map is removed and reported as
/// [`InvalidExternalTargetPath`], reordered paths included; a deleted path
/// that cannot be mapped is removed silently, since it names nothing
/// mapped. Values other than a property spec's targets are mapped where
/// they can be and otherwise kept.
///
/// Spec: AOUSD Core §10.3.2, §10.6. OpenUSD: `_PathTranslateCallback` in
/// `pxr/usd/pcp/targetIndex.cpp` and `PcpMapFunction`'s bijection check in
/// `pxr/usd/pcp/mapFunction.cpp`.
pub(crate) fn map_arc_targets(
    store: &dyn LayerStore,
    value: &mut OpinionValue,
    map: ArcPathMap<'_>,
    owner: TargetOwner<'_>,
    findings: &mut Findings,
) {
    let list = match value {
        OpinionValue::Property(spec) if spec.targets.is_none() => return,
        OpinionValue::Property(spec) => match Arc::make_mut(spec).targets.as_mut() {
            Some(list) => list,
            None => return,
        },
        OpinionValue::Field(FieldValue::PathListOp(list)) => {
            for items in list.lists_mut() {
                for item in items.iter_mut() {
                    *item = map.map_target(store, *item).unwrap_or(*item);
                }
            }
            return;
        }
        OpinionValue::Field(_) => return,
    };
    // Paths authored inside a class, which name no instance of it.
    let mut internal = Vec::new();
    let mut report = |target: TargetPath| {
        findings.report(CompositionError::InvalidExternalTargetPath(
            InvalidExternalTargetPath {
                prim: owner.prim,
                property: owner.property,
                target,
                spec: owner.prim_spec.with_property(owner.property),
                arc: map.arc,
                layer: owner.layer,
            },
        ));
    };
    for items in list.inserted_lists_mut() {
        *items = items
            .iter()
            .filter_map(|item| {
                let mapped = map.map_target(store, *item);
                match mapped {
                    None => report(*item),
                    Some(mapped) if map.arc == ArcKind::Inherits && map.is_inside(store, *item) => {
                        internal.push(mapped);
                    }
                    Some(_) => {}
                }
                mapped
            })
            .collect();
    }
    // A deleted path that cannot be mapped names nothing mapped, and is
    // dropped silently.
    list.delete = list
        .delete
        .iter()
        .filter_map(|item| map.map_target(store, *item))
        .collect();
    // A reordered one is reported as an inserted one is (OpenUSD
    // `_PathTranslateCallback` reports every operation but a delete); an
    // explicit list applies no reorder, so its reorder is not checked
    // (`SdfListOp::ApplyOperations`).
    let explicit = list.explicit.is_some();
    list.reorder = list
        .reorder
        .iter()
        .filter_map(|item| {
            let mapped = map.map_target(store, *item);
            if mapped.is_none() && !explicit {
                report(*item);
            }
            mapped
        })
        .collect();
    for target in internal {
        findings.note_class_internal_target(owner.prim, owner.property, target);
    }
}

/// The property spec a target path error was found in, or `None` for an
/// error of another kind.
fn target_error_spec(error: &CompositionError) -> Option<&SpecPath> {
    match error {
        CompositionError::InvalidExternalTargetPath(error) => Some(&error.spec),
        CompositionError::InvalidInstanceTargetPath(error) => Some(&error.spec),
        _ => None,
    }
}

/// Whether a target path error applies to the composed property: an
/// explicit target list authored stronger than the spec the error is found
/// in replaces that spec's targets, so its errors are not reported. Other
/// errors always apply.
///
/// `prims` must be ranked. The error applies when the opinion of the spec
/// it was found in ranks no weaker than the property's strongest explicit
/// target list: an error in that list itself applies, and one in any
/// weaker opinion, from the same layer or not, does not.
///
/// Spec: AOUSD Core §12.4 (an explicit list op replaces weaker opinions).
/// OpenUSD: `PcpBuildFilteredTargetIndex` in `pxr/usd/pcp/targetIndex.cpp`
/// clears the target path errors found so far at each explicit list op.
pub(crate) fn target_error_applies(
    error: &CompositionError,
    prims: &HashMap<PathId, PrimIndex>,
) -> bool {
    let (prim, property, layer) = match error {
        CompositionError::InvalidExternalTargetPath(error) => {
            (error.prim, error.property, error.layer)
        }
        CompositionError::InvalidInstanceTargetPath(error) => {
            (error.prim, error.property, error.layer)
        }
        _ => return true,
    };
    let Some(spec) = target_error_spec(error) else {
        return true;
    };
    let Some(opinions) = prims
        .get(&prim)
        .and_then(|index| index.property_opinions(property))
    else {
        return true;
    };
    for opinion in opinions {
        let Some(targets) = opinion.value().targets() else {
            continue;
        };
        if opinion.layer() == layer && opinion.spec_path() == *spec {
            return true;
        }
        if targets.explicit.is_some() {
            return false;
        }
    }
    true
}

/// A target path authored in a class that [`drop_instance_targets`]
/// removes.
struct InstanceTarget {
    prim: PathId,
    property: TokenId,
    /// The source of the opinion authoring the target.
    source: SourceId,
    /// The opinion's layer and spec path.
    layer: LayerId,
    spec: SpecPath,
    target: TargetPath,
}

/// Drops each relationship target or attribute connection authored in an
/// inherited class that targets an instance of that class, reporting
/// [`InvalidInstanceTargetPath`] for each.
///
/// A spec reached through an inherits node authors a path outside the class
/// (one [`map_arc_targets`] maps to itself); when the prim that path names
/// inherits the class too, in the same layer stack, the path is removed.
/// Reverse path translation could not tell which instance it meant.
///
/// Spec: AOUSD Core §10.3.2.4 (inherits), §10.6. OpenUSD:
/// `_TargetInClassAndTargetsInstance` in `pxr/usd/pcp/targetIndex.cpp`,
/// reported as `PcpErrorInvalidInstanceTargetPath`.
pub(crate) fn drop_instance_targets(
    store: &dyn LayerStore,
    prims: &mut HashMap<PathId, PrimIndex>,
    findings: &mut Findings,
) {
    let paths = store.paths();
    let prefix = |path: &Path, depth: usize| Path::root().join(&path.segments()[..depth]);
    let mut found = Vec::new();
    for (&prim, index) in prims.iter() {
        // Only an inherits node's opinions can target an instance.
        if !index
            .graph
            .nodes()
            .any(|(_, node)| node.arc_kind() == ArcKind::Inherits)
        {
            continue;
        }
        let prim_path = paths.resolve(prim);
        for (field, opinions) in index.field_groups() {
            let FieldKey::Property(property) = field else {
                continue;
            };
            for opinion in opinions {
                let Some(targets) = opinion
                    .value()
                    .as_property()
                    .and_then(|s| s.targets.as_ref())
                else {
                    continue;
                };
                let Some(node) = index.graph.node(opinion.node()) else {
                    continue;
                };
                if node.arc_kind() != ArcKind::Inherits {
                    continue;
                }
                // The inherit maps the class `class` onto `dest`, an ancestor
                // of `prim` when the arc is ancestral.
                let depth = usize::from(node.namespace_depth()).min(prim_path.depth());
                let below = prim_path.depth() - depth;
                let dest = prefix(prim_path, depth);
                let site = paths.resolve(node.site().prim_path());
                let class = prefix(site, site.depth().saturating_sub(below));
                for target in targets.inserted_items() {
                    if findings.is_class_internal_target(prim, property, *target) {
                        continue;
                    }
                    let target_prim = paths.resolve(target.prim_path());
                    if dest.is_prefix_of(target_prim) {
                        continue;
                    }
                    let inherits_class = prims.get(&target.prim_path()).is_some_and(|other| {
                        other.graph.nodes().any(|(_, other)| {
                            other.arc_kind() == ArcKind::Inherits
                                && other.layer_stack_identifier() == node.layer_stack_identifier()
                                && class.is_prefix_of(paths.resolve(other.site().prim_path()))
                        })
                    });
                    if inherits_class {
                        found.push(InstanceTarget {
                            prim,
                            property,
                            source: opinion.opinion().source,
                            layer: opinion.layer(),
                            spec: opinion.spec_path(),
                            target: *target,
                        });
                    }
                }
            }
        }
    }
    for InstanceTarget {
        prim,
        property,
        source,
        layer,
        spec: spec_path,
        target,
    } in found
    {
        let Some(opinion) = prims
            .get_mut(&prim)
            .and_then(|index| index.field_opinions_mut(FieldKey::Property(property)))
            .and_then(|opinions| opinions.iter_mut().find(|opinion| opinion.source == source))
        else {
            continue;
        };
        let OpinionValue::Property(spec) = &mut opinion.value else {
            continue;
        };
        let Some(targets) = Arc::make_mut(spec).targets.as_mut() else {
            continue;
        };
        for items in targets.inserted_lists_mut() {
            items.retain(|item| *item != target);
        }
        findings.report(CompositionError::InvalidInstanceTargetPath(
            InvalidInstanceTargetPath {
                prim,
                property,
                target,
                spec: spec_path,
                layer,
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use alloc::{vec, vec::Vec};

    use crate::{
        composition_error::{CompositionError, InconsistentPropertyType, UnresolvedPrimPath},
        doc::{InMemoryStore, Layer, LayerId, PrimSpec, Reference, Value},
        listop::ListOp,
        path::{PropertyPath, TargetPath},
        prim_index::ArcKind,
        property::{PropertyKind, PropertySpec},
        spec_path::SpecPath,
        stage::{Stage, StageOptions},
    };

    const ROOT: LayerId = LayerId(1);
    const ASSET: LayerId = LayerId(2);

    /// Spec: AOUSD Core §10.3.2.1; OpenUSD reports `PcpErrorUnresolvedPrimPath`
    /// on the prim whose composition reaches the arc, and keeps the rest.
    #[test]
    fn arc_to_a_prim_without_specs_is_reported() {
        let mut store = InMemoryStore::default();
        let (stone, pebble, missing, brook, spring, nowhere) = (
            store.path("/Stone"),
            store.path("/Pebble"),
            store.path("/Missing"),
            store.path("/Brook"),
            store.path("/Spring"),
            store.path("/Nowhere"),
        );
        let mut root = Layer::new(ROOT);
        let mut stone_spec = PrimSpec::def();
        stone_spec.payloads = (ListOp::explicit(vec![
            Reference::new(ROOT, pebble),
            Reference::new(ROOT, missing),
        ]))
        .into();
        root.insert_prim(stone, stone_spec);
        root.insert_prim(pebble, PrimSpec::def());
        let mut brook_spec = PrimSpec::def();
        brook_spec.references = (ListOp::explicit(vec![
            Reference::with_asset(ASSET, nowhere, "asset.usda"),
            Reference::with_asset(ASSET, spring, "asset.usda"),
        ]))
        .into();
        root.insert_prim(brook, brook_spec);
        store.insert_layer(root);
        let mut asset = Layer::new(ASSET);
        asset.insert_prim(spring, PrimSpec::def());
        store.insert_layer(asset);

        let stage = Stage::compose(&mut store, ROOT, StageOptions::default());
        let mut errors = stage.composition_errors().to_vec();
        errors.sort_by_key(|error| error.prim());
        let mut expected = vec![
            CompositionError::UnresolvedPrimPath(UnresolvedPrimPath {
                prim: stone,
                arc: ArcKind::Payloads,
                layer: ROOT,
                path: missing,
                introducing_layer: Some(ROOT),
                introducing_spec: SpecPath::from_prim_path(stone),
            }),
            CompositionError::UnresolvedPrimPath(UnresolvedPrimPath {
                prim: brook,
                arc: ArcKind::References,
                layer: ASSET,
                path: nowhere,
                introducing_layer: Some(ROOT),
                introducing_spec: SpecPath::from_prim_path(brook),
            }),
        ];
        expected.sort_by_key(|error| error.prim());
        assert_eq!(errors, expected);
        let sites: Vec<_> = stage
            .explain_prim(stone)
            .expect("composed")
            .iter()
            .map(|source| source.key.lookup_path)
            .collect();
        assert_eq!(sites, [stone, pebble]);
    }

    /// Spec: AOUSD Core §7.6.3, §10.6; OpenUSD ignores a weaker spec of the
    /// other kind and reports `PcpErrorInconsistentPropertyType`.
    #[test]
    fn weaker_spec_of_the_other_kind_is_dropped() {
        let mut store = InMemoryStore::default();
        let (lantern, lamp) = (store.path("/Lantern"), store.path("/Lamp"));
        let (glow, wick) = (store.tokens.intern("glow"), store.tokens.intern("wick"));
        let mut root = Layer::new(ROOT);
        let mut lantern_spec = PrimSpec::def()
            .with_property(glow, PropertySpec::attribute().with_default(Value::Int(1)))
            .with_property(
                wick,
                PropertySpec::relationship()
                    .with_targets(ListOp::explicit(vec![TargetPath::Prim(lamp)])),
            );
        lantern_spec.references =
            ListOp::explicit(vec![Reference::with_asset(ASSET, lamp, "lamp.usda")]).into();
        root.insert_prim(lantern, lantern_spec);
        store.insert_layer(root);
        let mut asset = Layer::new(ASSET);
        asset.insert_prim(
            lamp,
            PrimSpec::def()
                .with_property(glow, PropertySpec::relationship())
                .with_property(wick, PropertySpec::attribute().with_default(Value::Int(4))),
        );
        store.insert_layer(asset);

        let stage = Stage::compose(
            &mut store,
            ROOT,
            StageOptions {
                with_provenance: true,
                ..StageOptions::default()
            },
        );
        let stack = |name| -> Vec<_> {
            stage
                .explain_property_path(PropertyPath::new(lantern, name))
                .expect("composed property")
                .iter()
                .map(|opinion| opinion.layer())
                .collect()
        };
        assert_eq!(stack(glow), [ROOT]);
        assert_eq!(stack(wick), [ROOT]);
        assert_eq!(
            stage
                .resolve_property_declaration(lantern, wick)
                .map(|d| d.kind),
            Some(PropertyKind::Relationship)
        );
        let lantern_spec = |name| SpecPath::from_prim_path(lantern).with_property(name);
        let lamp_spec = |name| SpecPath::from_prim_path(lamp).with_property(name);
        let mut errors = stage.composition_errors().to_vec();
        errors.sort_by_key(|error| match error {
            CompositionError::InconsistentPropertyType(error) => error.defining_kind as u8,
            _ => u8::MAX,
        });
        assert_eq!(
            errors,
            [
                CompositionError::InconsistentPropertyType(InconsistentPropertyType {
                    prim: lantern,
                    property: glow,
                    defining_layer: ROOT,
                    defining_spec: lantern_spec(glow),
                    defining_kind: PropertyKind::Attribute,
                    conflicting_layer: ASSET,
                    conflicting_spec: lamp_spec(glow),
                }),
                CompositionError::InconsistentPropertyType(InconsistentPropertyType {
                    prim: lantern,
                    property: wick,
                    defining_layer: ROOT,
                    defining_spec: lantern_spec(wick),
                    defining_kind: PropertyKind::Relationship,
                    conflicting_layer: ASSET,
                    conflicting_spec: lamp_spec(wick),
                }),
            ]
        );
    }
}

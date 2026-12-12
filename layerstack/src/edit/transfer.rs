// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The transaction that gives a layer another layer's content, spec by spec.

use alloc::{borrow::Cow, boxed::Box, vec::Vec};

use super::{
    apply::{AnimationState, Guarded, Raw},
    same::Same,
    spec::Loc,
    transaction::{Op, Transaction},
};
use crate::{
    doc::{
        FieldEntry, FieldValue, Layer, LayerId, LayerStore, PrimSpec, Reference, SublayerEntry,
        Value, VariantSets,
    },
    interner::TokenId,
    listop::ListOp,
    path::PathId,
    property::PropertySpec,
};

impl Transaction {
    /// The edits that make the layer `layer` of `store` hold the content of
    /// `content`, spec by spec, or `None` when the store holds no layer
    /// `layer`. Applied, the layer's sublayers, relocates, metadata and
    /// prim specs equal `content`'s; its id, generations and history stay
    /// its own. `content` must use `store`'s interners, as a layer read with
    /// them does; its own id is not read.
    ///
    /// An arc or sublayer the layer holds unresolved, which the store binds
    /// to the layer `content`'s resolves to ([`LayerStore::asset_layer`]),
    /// or the reverse, is the same arc: a layer read while its
    /// dependencies were not supplied yet holds its arcs deferred, and the
    /// same file read again once they are holds them resolved.
    ///
    /// Only what differs is edited: a layer field that changed, and the
    /// prim specs (with their variant branches) that were added, removed or
    /// changed. A spec that changed only in its metadata, properties or
    /// child names is edited one field, property or child at a time, unless
    /// those edits would leave them in another order than `content`'s, as
    /// when existing children are only reordered (`[A, B]` becoming
    /// `[B, A]`); that spec, and a spec that changed otherwise, is written
    /// whole. So the changes a
    /// [`LiveStage`](crate::LiveStage) reports for the transaction name only
    /// those specs: a prim whose spec changed only in its properties reports
    /// those properties (field changes info-only, specs added or removed
    /// resynced), a prim added or removed is resynced, and an unchanged
    /// layer gives an empty transaction ([`Self::is_empty`]). Each edit is
    /// guarded by the content it replaces, so the transaction fails with
    /// [`EditError::StaleValue`](super::EditError::StaleValue) and changes
    /// nothing if the layer changes between this call and its application.
    /// Values compare as authored state, as guards do: an unchanged NaN is
    /// unchanged.
    ///
    /// A layer read again from its file is published this way, so that a
    /// reload reports what the file changed rather than resyncing the
    /// stage. How many `subLayerOffsets` the layer was read with is not
    /// carried when its sublayers change ([`Layer::unpaired_sublayer_offsets`]).
    ///
    /// OpenUSD: `SdfLayer::TransferContent`, and the per-spec difference
    /// `SdfLayer::_SetData` applies when `SdfLayer::Reload` reads a changed
    /// file (`pxr/usd/sdf/layer.cpp`), whose change list names each spec it
    /// adds, removes or changes. Spec: AOUSD Core §7 (layers and specs).
    #[doc(alias = "TransferContent")]
    #[must_use]
    pub fn transfer_content(
        store: &dyn LayerStore,
        layer: LayerId,
        content: &Layer,
    ) -> Option<Self> {
        let current = store.layer(layer)?;
        let mut ops = Vec::new();
        let mut guarded = |step: Raw, written: Raw| {
            ops.push(Op::Raw(Box::new(Guarded { step, written })));
        };
        let sublayers = bound_sublayers(store, layer, &current.sublayers, &content.sublayers);
        if current.sublayers != *sublayers {
            guarded(
                Raw::Sublayers {
                    layer,
                    sublayers: sublayers.into_owned(),
                },
                Raw::Sublayers {
                    layer,
                    sublayers: current.sublayers.clone(),
                },
            );
        }
        if current.relocates != content.relocates {
            guarded(
                Raw::LayerRelocates {
                    layer,
                    relocates: content.relocates.clone(),
                },
                Raw::LayerRelocates {
                    layer,
                    relocates: current.relocates.clone(),
                },
            );
        }
        layer_fields(store, layer, current, content, &mut guarded);
        let mut paths: Vec<PathId> = current
            .prims
            .keys()
            .chain(content.prims.keys())
            .chain(current.variant_prims.keys())
            .chain(content.variant_prims.keys())
            .copied()
            .collect();
        crate::sort::sort_unstable(&mut paths);
        paths.dedup();
        for path in paths {
            let (main, branches) = (current.prims.get(&path), current.variant_prims.get(&path));
            let (new_main, new_branches) =
                (content.prims.get(&path), content.variant_prims.get(&path));
            let same_branches = same(branches, new_branches);
            if same_branches && same(main, new_main) {
                continue;
            }
            // A changed resolution may leave all authored opinions identical.
            // Normalize only this spec, including when replacing its branches.
            let normalized = main
                .zip(new_main)
                .and_then(|(old, new)| bound_prim(store, layer, old, new));
            let incoming = normalized.as_ref().or(new_main);
            if same_branches && let (Some(old), Some(new)) = (main, incoming) {
                if normalized.is_some() && old.same(new) {
                    continue;
                }
                if let Some(steps) = spec_steps(layer, path, old, new) {
                    for (step, written) in steps {
                        guarded(step, written);
                    }
                    continue;
                }
            }
            guarded(
                Raw::PrimSlots {
                    layer,
                    path,
                    main: normalized.or_else(|| new_main.cloned()),
                    branches: new_branches.cloned(),
                },
                Raw::PrimSlots {
                    layer,
                    path,
                    main: main.cloned(),
                    branches: branches.cloned(),
                },
            );
        }
        Some(Self {
            preconditions: Vec::new(),
            ops,
        })
    }
}

/// The steps that give the prim spec `old` at `path` the metadata,
/// properties and child names of `new`, one per metadata field, property
/// field, property spec or child name that differs, or `None` when the
/// specs differ otherwise (specifier, type, arcs, variants), or the
/// steps would leave properties or children in another order: the slot is
/// then written whole. A property whose declaration (kind, `custom`,
/// variability, type) changed is written whole.
///
/// OpenUSD records a property field change as an info change of the
/// property's own path, and a property spec added or removed as a resync of
/// that path (`SdfChangeList`, `UsdStage::_HandleLayersDidChange`).
fn spec_steps(
    layer: LayerId,
    path: PathId,
    old: &PrimSpec,
    new: &PrimSpec,
) -> Option<Vec<(Raw, Raw)>> {
    if !old.same_structure(new) {
        return None;
    }
    let loc = Loc::Prim {
        path,
        sites: old.outer_variant_sites().to_vec(),
    };
    let mut steps = Vec::new();
    metadata_steps(layer, &loc, None, &old.fields, &new.fields, &mut steps)?;
    // Most reloads change values in place. Match those properties by slot,
    // retaining the old names and order for the guarded inverse.
    if old
        .properties
        .iter()
        .map(|p| p.name)
        .eq(new.properties.iter().map(|p| p.name))
    {
        for (index, (before, after)) in old.properties.iter().zip(&new.properties).enumerate() {
            changed_property(
                layer,
                &loc,
                index,
                after.name,
                &before.spec,
                &after.spec,
                &mut steps,
            )?;
        }
    } else {
        structural_property_steps(layer, &loc, old, new, &mut steps)?;
    }
    if old.authored_children == new.authored_children {
        return Some(steps);
    }
    // Child names: removed, then added at their places in `new`.
    let mut children = old.authored_children.clone();
    for name in &old.authored_children {
        if !new.authored_children.contains(name) {
            let index = children.iter().position(|n| n == name)?;
            children.remove(index);
            steps.push((
                Raw::Child {
                    layer,
                    parent: loc.clone(),
                    name: *name,
                    index: None,
                },
                Raw::Child {
                    layer,
                    parent: loc.clone(),
                    name: *name,
                    index: Some(index),
                },
            ));
        }
    }
    for (index, name) in new.authored_children.iter().enumerate() {
        if !old.authored_children.contains(name) {
            children.insert(index.min(children.len()), *name);
            steps.push((
                Raw::Child {
                    layer,
                    parent: loc.clone(),
                    name: *name,
                    index: Some(index),
                },
                Raw::Child {
                    layer,
                    parent: loc.clone(),
                    name: *name,
                    index: None,
                },
            ));
        }
    }
    (children == new.authored_children).then_some(steps)
}

/// Match by name when adding, removing or reordering properties. Fall
/// back to replacing the spec if individual edits cannot reproduce the order.
fn structural_property_steps(
    layer: LayerId,
    loc: &Loc,
    old: &PrimSpec,
    new: &PrimSpec,
    steps: &mut Vec<(Raw, Raw)>,
) -> Option<()> {
    fn find(spec: &PrimSpec, name: TokenId) -> Option<(usize, &PropertySpec)> {
        let at = spec
            .properties
            .iter()
            .position(|entry| entry.name == name)?;
        Some((at, &*spec.properties[at].spec))
    }
    let mut names: Vec<TokenId> = old.properties.iter().map(|entry| entry.name).collect();
    for entry in &old.properties {
        if find(new, entry.name).is_none() {
            let index = names.iter().position(|n| *n == entry.name)?;
            names.remove(index);
            steps.push(property_step(
                layer,
                loc,
                entry.name,
                None,
                Some(&entry.spec),
                index,
            ));
        }
    }
    for (index, entry) in new.properties.iter().enumerate() {
        let Some((at, before)) = find(old, entry.name) else {
            names.insert(index.min(names.len()), entry.name);
            steps.push(property_step(
                layer,
                loc,
                entry.name,
                Some(&entry.spec),
                None,
                index,
            ));
            continue;
        };
        changed_property(layer, loc, at, entry.name, before, &entry.spec, steps)?;
    }
    names
        .iter()
        .eq(new.properties.iter().map(|entry| &entry.name))
        .then_some(())
}

/// Preserve field-level changes unless the property declaration itself changed.
fn changed_property(
    layer: LayerId,
    loc: &Loc,
    index: usize,
    name: TokenId,
    before: &PropertySpec,
    after: &PropertySpec,
    steps: &mut Vec<(Raw, Raw)>,
) -> Option<()> {
    if before.same(after) {
        return Some(());
    }
    if (before.kind, before.custom, before.variability)
        != (after.kind, after.custom, after.variability)
        || !before.type_name.same(&after.type_name)
    {
        steps.push(property_step(
            layer,
            loc,
            name,
            Some(after),
            Some(before),
            index,
        ));
        return Some(());
    }
    field_steps(layer, loc, name, before, after, steps)
}

/// The step writing the property `name` whole (`spec`, `None` to remove
/// it) over `before`, inserted at `index` when new.
fn property_step(
    layer: LayerId,
    loc: &Loc,
    name: TokenId,
    spec: Option<&PropertySpec>,
    before: Option<&PropertySpec>,
    index: usize,
) -> (Raw, Raw) {
    (
        Raw::Property {
            layer,
            loc: loc.clone(),
            name,
            spec: spec.cloned(),
            index,
        },
        Raw::Property {
            layer,
            loc: loc.clone(),
            name,
            spec: before.cloned(),
            index,
        },
    )
}

/// The steps that change the fields of the property `name` from `before`'s
/// to `after`'s, whose declarations agree: its default, its animation, its
/// targets and each metadata field that differs. `None` when the metadata
/// fields would end in another order.
fn field_steps(
    layer: LayerId,
    loc: &Loc,
    name: TokenId,
    before: &PropertySpec,
    after: &PropertySpec,
    steps: &mut Vec<(Raw, Raw)>,
) -> Option<()> {
    let loc = || loc.clone();
    if !before.default.same(&after.default) {
        steps.push((
            Raw::Default {
                layer,
                loc: loc(),
                name,
                value: after.default.clone(),
            },
            Raw::Default {
                layer,
                loc: loc(),
                name,
                value: before.default.clone(),
            },
        ));
    }
    if !before.time_samples.same(&after.time_samples) || !before.spline.same(&after.spline) {
        let state = |spec: &PropertySpec| {
            Box::new(AnimationState {
                samples: spec.time_samples.clone(),
                spline: spec.spline.clone(),
            })
        };
        steps.push((
            Raw::Animation {
                layer,
                loc: loc(),
                name,
                state: state(after),
            },
            Raw::Animation {
                layer,
                loc: loc(),
                name,
                state: state(before),
            },
        ));
    }
    if before.targets != after.targets {
        let targets = |spec: &PropertySpec| spec.targets.as_deref().cloned();
        steps.push((
            Raw::Targets {
                layer,
                loc: loc(),
                name,
                targets: targets(after),
            },
            Raw::Targets {
                layer,
                loc: loc(),
                name,
                targets: targets(before),
            },
        ));
    }
    metadata_steps(
        layer,
        &loc(),
        Some(name),
        &before.metadata,
        &after.metadata,
        steps,
    )
}

/// The steps that change the metadata fields `before` of the spec at
/// `loc` (of its property `property`, when given) to `after`: one per field
/// removed, added or changed, or `None` when the fields would end in
/// another order.
fn metadata_steps(
    layer: LayerId,
    loc: &Loc,
    property: Option<TokenId>,
    before: &[FieldEntry],
    after: &[FieldEntry],
    steps: &mut Vec<(Raw, Raw)>,
) -> Option<()> {
    if before.same(after) {
        return Some(());
    }
    let field = |fields: &[FieldEntry], key| fields.iter().position(|f: &FieldEntry| f.name == key);
    let step = |key, value, index| Raw::Field {
        layer,
        loc: loc.clone(),
        property,
        key,
        value,
        index,
    };
    let mut fields: Vec<FieldEntry> = before.to_vec();
    for entry in before {
        if field(after, entry.name).is_none() {
            let index = field(&fields, entry.name)?;
            fields.remove(index);
            steps.push((
                step(entry.name, None, 0),
                step(entry.name, Some(entry.value.clone()), index),
            ));
        }
    }
    for (index, entry) in after.iter().enumerate() {
        let old = field(&fields, entry.name).map(|at| (at, fields[at].value.clone()));
        if old
            .as_ref()
            .is_some_and(|(_, value)| value.same(&entry.value))
        {
            continue;
        }
        match &old {
            Some((at, _)) => fields[*at].value = entry.value.clone(),
            None => fields.insert(index.min(fields.len()), entry.clone()),
        }
        steps.push((
            step(entry.name, Some(entry.value.clone()), index),
            step(entry.name, old.map(|(_, value)| value), 0),
        ));
    }
    fields.as_slice().same(after).then_some(())
}

/// Retain the held form of each sublayer whose binding is unchanged.
/// Only the sublayer list can need a copy here.
fn bound_sublayers<'a>(
    store: &dyn LayerStore,
    layer: LayerId,
    current: &[SublayerEntry],
    content: &'a [SublayerEntry],
) -> Cow<'a, [SublayerEntry]> {
    let mut normalized = Cow::Borrowed(content);
    for (at, (old, new)) in current.iter().zip(content).enumerate() {
        let bound = old.asset_path == new.asset_path
            && old.offset == new.offset
            && old.is_unresolved() != new.is_unresolved()
            && old
                .asset_path
                .as_deref()
                .and_then(|asset| store.asset_layer(layer, asset))
                == Some(if old.is_unresolved() {
                    new.layer
                } else {
                    old.layer
                });
        if bound {
            normalized.to_mut()[at].clone_from(old);
        }
    }
    normalized
}

/// The incoming spec with bound arcs in their held form, if any differ.
/// AOUSD Core §9.4, §10.3. Compare bindings relative to the authoring layer.
fn bound_prim(
    store: &dyn LayerStore,
    layer: LayerId,
    old: &PrimSpec,
    new: &PrimSpec,
) -> Option<PrimSpec> {
    // The same arc: one resolved to the layer the store binds the other's
    // asset to.
    let same = |old: &Reference, new: &Reference| {
        if old.deferred == new.deferred {
            return false;
        }
        let (deferred, resolved) = if old.deferred { (old, new) } else { (new, old) };
        let bound = deferred.layer == layer
            && deferred
                .asset
                .as_deref()
                .and_then(|asset| store.asset_layer(layer, asset))
                == Some(resolved.layer);
        if !bound {
            return false;
        }
        let mut as_old = new.clone();
        as_old.layer = old.layer;
        as_old.deferred = old.deferred;
        *old == as_old
    };
    let pairs = |a: &ListOp<Reference>, b: &ListOp<Reference>| {
        arc_pairs(a, b).any(|(old, new)| same(old, new))
    };
    let references = pairs(&old.references, &new.references);
    let payloads = pairs(&old.payloads, &new.payloads);
    let variants = variant_arcs_differ(old.variant_sets(), new.variant_sets(), &same);
    if !(references || payloads || variants) {
        return None;
    }
    let mut spec = new.clone();
    keep_forms(&old.references, &mut spec.references, &same);
    keep_forms(&old.payloads, &mut spec.payloads, &same);
    if variants && let Some(rare) = spec.authored_rare_mut() {
        keep_variant_forms(old.variant_sets(), &mut rare.variant_sets, &same);
    }
    Some(spec)
}

/// The lists of `op`, in a fixed order, `None` for an explicit list not
/// authored.
fn arc_lists(op: &ListOp<Reference>) -> [Option<&Vec<Reference>>; 6] {
    [
        op.explicit.as_ref(),
        Some(&op.delete),
        Some(&op.add),
        Some(&op.prepend),
        Some(&op.append),
        Some(&op.reorder),
    ]
}

/// Each arc of `old` with the arc of `new` in the same place, list by list,
/// for lists of the same length.
fn arc_pairs<'a>(
    old: &'a ListOp<Reference>,
    new: &'a ListOp<Reference>,
) -> impl Iterator<Item = (&'a Reference, &'a Reference)> {
    arc_lists(old)
        .into_iter()
        .zip(arc_lists(new))
        .filter_map(|(old, new)| old.zip(new))
        .filter(|(old, new)| old.len() == new.len())
        .flat_map(|(old, new)| old.iter().zip(new))
}

/// Puts each arc of `new` that is `same` as the arc in its place in `old`
/// in `old`'s form.
fn keep_forms(
    old: &ListOp<Reference>,
    new: &mut crate::SparseListOp<Reference>,
    same: &impl Fn(&Reference, &Reference) -> bool,
) {
    let Some(new) = new.get_mut() else {
        return;
    };
    let olds = arc_lists(old);
    let explicit = new.explicit.as_mut();
    let lists = [
        explicit,
        Some(&mut new.delete),
        Some(&mut new.add),
        Some(&mut new.prepend),
        Some(&mut new.append),
        Some(&mut new.reorder),
    ];
    for (old, new) in olds.into_iter().zip(lists) {
        let (Some(old), Some(new)) = (old, new) else {
            continue;
        };
        if old.len() != new.len() {
            continue;
        }
        for (old, new) in old.iter().zip(new.iter_mut()) {
            if same(old, new) {
                *new = old.clone();
            }
        }
    }
}

/// Whether an arc of a variant of `new` is `same` as the one in its place in
/// `old`.
fn variant_arcs_differ(
    old: &VariantSets,
    new: &VariantSets,
    same: &impl Fn(&Reference, &Reference) -> bool,
) -> bool {
    old.iter().any(|(name, set)| {
        new.get(name).is_some_and(|new_set| {
            set.variants.iter().any(|(variant, old)| {
                new_set.variants.get(variant).is_some_and(|new| {
                    arc_pairs(&old.references, &new.references).any(|(a, b)| same(a, b))
                        || arc_pairs(&old.payloads, &new.payloads).any(|(a, b)| same(a, b))
                        || variant_arcs_differ(&old.variant_sets, &new.variant_sets, same)
                })
            })
        })
    })
}

/// [`keep_forms`] for every variant of `new` that `old` holds too.
fn keep_variant_forms(
    old: &VariantSets,
    new: &mut VariantSets,
    same: &impl Fn(&Reference, &Reference) -> bool,
) {
    for (name, set) in old.iter() {
        let Some(new_set) = new.get_mut(name) else {
            continue;
        };
        for (variant, old) in set.variants.iter() {
            if let Some(new) = new_set.variants.get_mut(variant) {
                keep_forms(&old.references, &mut new.references, same);
                keep_forms(&old.payloads, &mut new.payloads, same);
                keep_variant_forms(&old.variant_sets, &mut new.variant_sets, same);
            }
        }
    }
}

/// Whether two optional slots hold the same authored state.
fn same<T: Same>(a: Option<&T>, b: Option<&T>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.same(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Adds the steps that give `current` the default prim and metadata of
/// `content`: one per field that differs, so a change of a field that
/// composes nothing stays a change of that field alone, then one writing
/// both whole when the fields would otherwise end in another order.
fn layer_fields(
    store: &dyn LayerStore,
    layer: LayerId,
    current: &Layer,
    content: &Layer,
    guarded: &mut impl FnMut(Raw, Raw),
) {
    if current.default_prim == content.default_prim && current.metadata.same(&content.metadata) {
        return;
    }
    let field = |fields: &[FieldEntry], key| {
        fields
            .iter()
            .position(|entry| entry.name == key)
            .map(|index| (index, fields[index].value.clone()))
    };
    // The order the per-field steps leave the fields in, to check against
    // `content`'s.
    let mut fields = current.metadata.clone();
    for entry in &current.metadata {
        if field(&content.metadata, entry.name).is_none() {
            let index = field(&fields, entry.name).map_or(0, |(index, _)| index);
            fields.remove(index);
            guarded(
                Raw::LayerMetadata {
                    layer,
                    key: entry.name,
                    value: None,
                    index: 0,
                },
                Raw::LayerMetadata {
                    layer,
                    key: entry.name,
                    value: Some(entry.value.clone()),
                    index,
                },
            );
        }
    }
    for (index, entry) in content.metadata.iter().enumerate() {
        let old = field(&fields, entry.name);
        if old
            .as_ref()
            .is_some_and(|(_, value)| value.same(&entry.value))
        {
            continue;
        }
        match &old {
            Some((at, _)) => fields[*at].value = entry.value.clone(),
            None => fields.insert(index.min(fields.len()), entry.clone()),
        }
        guarded(
            Raw::LayerMetadata {
                layer,
                key: entry.name,
                value: Some(entry.value.clone()),
                index,
            },
            Raw::LayerMetadata {
                layer,
                key: entry.name,
                value: old.map(|(_, value)| value),
                index: 0,
            },
        );
    }
    if current.default_prim != content.default_prim {
        let token = |prim: Option<_>| prim.map(|t| FieldValue::Value(Value::Token(t)));
        guarded(
            Raw::LayerMetadata {
                layer,
                key: store.tokens().intern("defaultPrim"),
                value: token(content.default_prim),
                index: 0,
            },
            Raw::LayerMetadata {
                layer,
                key: store.tokens().intern("defaultPrim"),
                value: token(current.default_prim),
                index: 0,
            },
        );
    }
    if !fields.same(&content.metadata) {
        guarded(
            Raw::LayerFields {
                layer,
                default_prim: content.default_prim,
                metadata: content.metadata.clone(),
            },
            Raw::LayerFields {
                layer,
                default_prim: content.default_prim,
                metadata: fields,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        InMemoryStore, Layer, LayerId, LiveStage, PrimSpec, PropertyPath, PropertySpec,
        StageOptions, Transaction, Value,
    };

    /// A layer with `/A.x = x`, and `/S` when `with_s`, built through
    /// `store`'s interners.
    fn scene(store: &InMemoryStore, x: f64, with_s: bool) -> Layer {
        let mut layer = Layer::new(LayerId(1));
        let x_name = store.tokens().intern("x");
        let a = store.path("/A");
        layer.insert_prim(
            a,
            PrimSpec::def().with_property(
                x_name,
                PropertySpec::attribute().with_default(Value::Double(x)),
            ),
        );
        let mut children = alloc::vec![store.tokens().intern("A")];
        if with_s {
            let s = store.path("/S");
            layer.insert_prim(s, PrimSpec::def());
            children.push(store.tokens().intern("S"));
        }
        let root = store.path("/");
        let pseudo = PrimSpec {
            authored_children: children,
            ..PrimSpec::default()
        };
        layer.insert_prim(root, pseudo);
        layer
    }

    fn live(x: f64, with_s: bool) -> (InMemoryStore, LiveStage) {
        let mut store = InMemoryStore::default();
        let layer = scene(&store, x, with_s);
        store.insert_layer(layer);
        let live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
        (store, live)
    }

    #[test]
    fn unchanged_content_transfers_nothing() {
        let (store, _) = live(1.0, true);
        let content = scene(&store, 1.0, true);
        let edit = Transaction::transfer_content(&store, LayerId(1), &content).unwrap();
        assert!(edit.is_empty());
        assert!(Transaction::transfer_content(&store, LayerId(9), &content).is_none());
    }

    #[test]
    fn a_changed_value_is_reported_info_only() {
        let (mut store, mut live) = live(1.0, true);
        let content = scene(&store, 2.0, true);
        let edit = Transaction::transfer_content(&store, LayerId(1), &content).unwrap();
        let applied = live.apply(&mut store, &edit).unwrap();
        let a = store.path("/A");
        let x = store.tokens().intern("x");
        assert_eq!(applied.changes.resynced, []);
        assert_eq!(applied.changes.resynced_properties, []);
        assert_eq!(applied.changes.changed_info_only, []);
        assert_eq!(
            applied.changes.changed_properties,
            [crate::PropertyFieldChange {
                property: PropertyPath::new(a, x),
                field: crate::PropertyField::Default,
            }]
        );
        assert_eq!(store.layer(LayerId(1)).unwrap(), &content);
        let value = live
            .view(&store)
            .attribute(PropertyPath::new(a, x))
            .and_then(|attribute| attribute.value::<f64>(crate::Time::Default));
        assert_eq!(value, Some(2.0));
    }

    #[test]
    fn transfer_preserves_property_order_and_inverse() {
        let mut store = InMemoryStore::default();
        let root = LayerId(1);
        let a = store.path("/A");
        let y = store.tokens().intern("y");
        let z = store.tokens().intern("z");
        let mut original = scene(&store, 1.0, true);
        original
            .prim_mut(a)
            .unwrap()
            .set_property(y, PropertySpec::attribute());
        store.insert_layer(original.clone());
        let mut live = LiveStage::compose(&mut store, root, StageOptions::default());
        for case in ["value", "declaration", "replace", "reorder", "children"] {
            let mut content = original.clone();
            let spec = content.prim_mut(a).unwrap();
            match case {
                "value" => spec.property_mut(y).unwrap().default = Some(Value::Double(2.0)),
                "declaration" => spec.property_mut(y).unwrap().custom = true,
                "replace" => spec.properties[0].name = z,
                "reorder" => spec.properties.reverse(),
                _ => content
                    .prim_mut(store.path("/"))
                    .unwrap()
                    .authored_children
                    .reverse(),
            }
            let txn = Transaction::transfer_content(&store, root, &content).unwrap();
            assert_eq!(txn.len(), if case == "replace" { 2 } else { 1 }, "{case}");
            let applied = live.apply(&mut store, &txn).unwrap();
            assert_eq!(store.layer(root), Some(&content), "{case}");
            assert!(live.apply(&mut store, &txn).is_err(), "stale {case}");
            live.apply(&mut store, &applied.inverse).unwrap();
            assert_eq!(store.layer(root), Some(&original), "undo {case}");
        }
    }

    #[test]
    fn a_reloaded_layer_of_the_stage_changes_the_pseudo_root() {
        let (mut store, mut live) = live(1.0, true);
        let content = scene(&store, 2.0, true);
        let mut edit = Transaction::transfer_content(&store, LayerId(1), &content).unwrap();
        edit.mark_reloaded(LayerId(1));
        let applied = live.apply(&mut store, &edit).unwrap();
        let (root, a) = (store.path("/"), store.path("/A"));
        assert_eq!(applied.changes.resynced, []);
        // The pseudo-root, read again, and `/A.x`, whose value it changed.
        assert_eq!(applied.changes.changed_info_only, [root]);
        assert_eq!(applied.changes.prim_fields, []);
        assert_eq!(
            applied
                .changes
                .properties_of(a, store.paths(), store.tokens())
                .len(),
            1
        );
        // Marked alone, it still is.
        let mut edit = Transaction::new();
        edit.mark_reloaded(LayerId(1));
        let applied = live.apply(&mut store, &edit).unwrap();
        assert_eq!(applied.changes.changed_info_only, [root]);
        assert!(applied.inverse.is_empty());
        let mut edit = Transaction::new();
        edit.mark_reloaded(LayerId(9));
        assert!(live.apply(&mut store, &edit).is_err());
    }

    #[test]
    fn a_changed_prim_field_is_reported_info_only() {
        use crate::{FieldEntry, FieldValue};
        let (mut store, mut live) = live(1.0, true);
        let mut content = scene(&store, 1.0, true);
        let a = store.path("/A");
        let documentation = store.tokens().intern("documentation");
        content.prim_mut(a).unwrap().fields.push(FieldEntry {
            name: documentation,
            value: FieldValue::Value(Value::Double(3.0)),
        });
        let edit = Transaction::transfer_content(&store, LayerId(1), &content).unwrap();
        let applied = live.apply(&mut store, &edit).unwrap();
        assert_eq!(applied.changes.resynced, []);
        assert_eq!(applied.changes.changed_info_only, [a]);
        assert_eq!(
            applied.changes.prim_fields,
            [crate::PrimFieldChange {
                prim: a,
                field: crate::PrimInfoField::Metadata(documentation),
            }]
        );
        assert_eq!(applied.changes.changed_properties, []);
        assert_eq!(store.layer(LayerId(1)).unwrap(), &content);
    }

    /// A layer read while its reference's asset was not supplied holds the
    /// arc deferred, bound once the asset arrived; read again, it holds the
    /// arc resolved. Both are the same arc.
    #[test]
    fn a_deferred_arc_bound_is_the_resolved_one() {
        use crate::{LayerOffset, Reference, ReferenceTarget};
        let mut store = InMemoryStore::default();
        let r = store.path("/R");
        let root = store.path("/");
        let name = store.tokens().intern("R");
        let layer = |reference: Reference| {
            let mut layer = Layer::new(LayerId(1));
            layer.insert_prim(r, PrimSpec::def().with_reference(reference));
            let pseudo = PrimSpec {
                authored_children: alloc::vec![name],
                ..PrimSpec::default()
            };
            layer.insert_prim(root, pseudo);
            layer
        };
        let target = ReferenceTarget::Prim(r);
        let deferred = Reference::deferred(LayerId(1), "ref.usda", target, LayerOffset::IDENTITY);
        store.insert_layer(layer(deferred));
        let mut referenced = Layer::new(LayerId(2));
        referenced.insert_prim(r, PrimSpec::def());
        store.insert_layer(referenced);
        let resolved = layer(Reference::with_asset(LayerId(2), r, "ref.usda"));
        // Unbound, the arcs differ.
        let edit = Transaction::transfer_content(&store, LayerId(1), &resolved).unwrap();
        assert!(!edit.is_empty());
        store.insert_asset_layer(LayerId(1), "ref.usda", LayerId(2));
        let edit = Transaction::transfer_content(&store, LayerId(1), &resolved).unwrap();
        assert!(edit.is_empty());
    }

    #[test]
    fn transfer_retains_bound_arcs_alongside_real_changes() {
        use crate::{
            LayerOffset, Reference, ReferenceTarget, SublayerEntry, VariantSetSpec, VariantSpec,
            Variants,
        };
        let mut store = InMemoryStore::default();
        let root = LayerId(1);
        let part = LayerId(2);
        let sub = LayerId(3);
        let a = store.path("/A");
        let target = store.path("/Part");
        let set = store.tokens().intern("look");
        let variant = store.tokens().intern("green");
        let layer = |arc: Reference, entry: SublayerEntry, value| {
            let mut layer = scene(&store, value, false);
            layer.sublayers.push(entry);
            let spec = layer.prim_mut(a).unwrap();
            spec.add_payload(arc.clone());
            let mut branch = VariantSpec::default();
            branch.references.make_mut().append.push(arc);
            let mut variants = Variants::new();
            variants.insert(variant, branch);
            spec.rare_mut()
                .variant_sets
                .insert(set, VariantSetSpec { variants });
            layer
        };
        let deferred = Reference::deferred(
            root,
            "part.usda",
            ReferenceTarget::Prim(target),
            LayerOffset::IDENTITY,
        );
        let unresolved = SublayerEntry::unresolved("sub.usda", LayerOffset::IDENTITY);
        let original = layer(deferred.clone(), unresolved.clone(), 1.0);
        let expected = layer(deferred, unresolved, 2.0);
        let incoming = layer(
            Reference::with_asset(part, target, "part.usda"),
            SublayerEntry::with_asset(sub, "sub.usda", LayerOffset::IDENTITY),
            2.0,
        );
        store.insert_layer(original.clone());
        let mut referenced = Layer::new(part);
        referenced.insert_prim(target, PrimSpec::def());
        store.insert_layer(referenced);
        store.insert_layer(Layer::new(sub));
        store.insert_asset_layer(root, "part.usda", part);
        store.insert_asset_layer(root, "sub.usda", sub);
        let mut live = LiveStage::compose(&mut store, root, StageOptions::default());
        let txn = Transaction::transfer_content(&store, root, &incoming).unwrap();
        assert_eq!(txn.len(), 1);
        let applied = live.apply(&mut store, &txn).unwrap();
        assert_eq!(store.layer(root), Some(&expected));
        assert_eq!(applied.changes.changed_properties.len(), 1);
        live.apply(&mut store, &applied.inverse).unwrap();
        assert_eq!(store.layer(root), Some(&original));
    }

    #[test]
    fn a_removed_prim_is_resynced_alone() {
        let (mut store, mut live) = live(1.0, true);
        let content = scene(&store, 1.0, false);
        let edit = Transaction::transfer_content(&store, LayerId(1), &content).unwrap();
        let applied = live.apply(&mut store, &edit).unwrap();
        let s = store.path("/S");
        assert_eq!(applied.changes.resynced, [s]);
        assert_eq!(applied.changes.removed, [s]);
        assert_eq!(applied.changes.changed_info_only, []);
        assert_eq!(store.layer(LayerId(1)).unwrap(), &content);
        // Undone, the prim is back.
        let undone = live.apply(&mut store, &applied.inverse).unwrap();
        assert_eq!(undone.changes.created, [s]);
    }

    /// An `over` written whole, with an attribute, for a prim another
    /// layer defines changes that prim's spec stack alone: the prim is
    /// changed info-only, with the metadata the spec brings or takes, and
    /// the attribute resynced, as OpenUSD reports `SdfLayer::TransferContent`
    /// (`layer_reload` replays the same against its records).
    ///
    /// Spec: AOUSD Core §10 (namespace composition: the prim exists either
    /// way). OpenUSD: `didAddInertPrim` and `didAddProperty` entries of
    /// `SdfChangeList`.
    #[test]
    fn an_over_written_whole_changes_its_prim_info_only() {
        use crate::{FieldValue, PrimInfoField, SublayerEntry};
        let mut store = InMemoryStore::default();
        let mut root = scene(&store, 1.0, true);
        root.sublayers = alloc::vec![SublayerEntry::new(LayerId(2))];
        store.insert_layer(root);
        store.insert_layer(Layer::new(LayerId(2)));
        let mut live = LiveStage::compose(&mut store, LayerId(1), StageOptions::default());
        let a = store.path("/A");
        let e = store.tokens().intern("e");
        let documentation = store.tokens().intern("documentation");
        let content = |documented: bool, store: &InMemoryStore| {
            let mut layer = Layer::new(LayerId(2));
            let mut over = PrimSpec::over().with_property(
                e,
                PropertySpec::attribute().with_default(Value::Double(7.0)),
            );
            if documented {
                over = over.with_field(documentation, FieldValue::Value(Value::string("noted")));
            }
            layer.insert_prim(a, over);
            let root = store.path("/");
            let pseudo = PrimSpec {
                authored_children: alloc::vec![store.tokens().intern("A")],
                ..PrimSpec::default()
            };
            layer.insert_prim(root, pseudo);
            layer
        };
        let steps = [
            (content(false, &store), alloc::vec![e], alloc::vec![]),
            (
                content(true, &store),
                alloc::vec![],
                alloc::vec![documentation],
            ),
            (
                Layer::new(LayerId(2)),
                alloc::vec![e],
                alloc::vec![documentation],
            ),
        ];
        for (at, (layer, resynced, fields)) in steps.into_iter().enumerate() {
            let edit = Transaction::transfer_content(&store, LayerId(2), &layer).unwrap();
            let changes = live.apply(&mut store, &edit).unwrap().changes;
            assert_eq!(changes.resynced, [], "step {at}");
            let resynced: alloc::vec::Vec<_> = resynced
                .into_iter()
                .map(|name| PropertyPath::new(a, name))
                .collect();
            assert_eq!(changes.resynced_properties, resynced, "step {at}");
            assert_eq!(changes.changed_info_only, [a], "step {at}");
            let found: alloc::vec::Vec<_> = changes
                .fields_of_prim(a, store.paths(), store.tokens())
                .collect();
            let fields: alloc::vec::Vec<_> =
                fields.into_iter().map(PrimInfoField::Metadata).collect();
            assert_eq!(found, fields, "step {at}");
        }
    }
}

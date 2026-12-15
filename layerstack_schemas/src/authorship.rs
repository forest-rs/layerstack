// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Authorship records the composed prim cannot report: OpenUSD's
//! `UsdMediaAuthorshipAPI::GetShadowed` and `GetDuplicates`.
//!
//! `AuthorshipAPI` is a multiple-apply schema: each instance
//! (`AuthorshipAPI:render`) is one authoring step. Composition keeps one
//! `apiSchemas` list per prim and one opinion per property, so a stronger
//! explicit `apiSchemas` list, or a deletion, can drop an instance a
//! weaker layer applied (shadowed), and an instance applied in two specs
//! keeps only the strongest opinion of each of its fields (duplicated).
//! Both are read from the prim stack: every spec's `apiSchemas` list op,
//! each of its explicit, added, prepended and appended items, once per
//! spec, and a spec reached through two arcs (a reference diamond) twice.
//! Deleted and reordered items name no application.
//!
//! Spec: AOUSD Core §10.4 (prim stacks), §12.4 (list ops), §13.3.2
//! (multiple-apply schemas). OpenUSD: `pxr/usd/usdMedia/authorshipAPI.cpp`.

use crate::usd_media::AuthorshipApi;
use crate::{PrimView, Scene, view::InstanceView};
use alloc::{collections::BTreeMap, vec::Vec};
use layerstack::{FieldValue, PathId, SpecPath, entries};

pub(crate) struct Applications<'a>(BTreeMap<&'a str, usize>);

/// How many prim specs apply each `AuthorshipAPI` instance, by instance
/// name in name order: OpenUSD's `_CountApplicationsInPrimStack`.
pub(crate) fn applications<'a>(scene: &Scene<'a>, path: PathId) -> Applications<'a> {
    let mut counts = BTreeMap::new();
    let store = scene.store();
    let (paths, tokens) = (store.paths(), store.tokens());
    let (Some(prim), Some(key)) = (scene.prim(path), tokens.lookup("apiSchemas")) else {
        return Applications(counts);
    };
    // Every source, a site reached through two arcs (a reference diamond)
    // twice, as `UsdPrim::GetPrimStack` lists it.
    for source in prim.sources() {
        let spec = &source.key.spec_path;
        let Some(layer) = store.layer(source.key.layer) else {
            continue;
        };
        let fields = if spec.variant_chain().is_empty() {
            layer
                .prim_specs(spec.prim_path())
                .find(|candidate| {
                    SpecPath::from_variant_selection_sites(
                        spec.prim_path(),
                        candidate.outer_variant_sites(),
                        paths,
                    ) == *spec
                })
                .map(|candidate| candidate.fields.as_slice())
        } else {
            layer
                .variant_spec_at(spec, paths)
                .map(|variant| variant.fields.as_slice())
        };
        let Some(FieldValue::TokenListOp(list)) = fields.and_then(|f| entries::field(f, key))
        else {
            continue;
        };
        let mut names: Vec<&'a str> = list
            .inserted_items()
            .filter_map(|&item| {
                tokens
                    .resolve(item)
                    .strip_prefix("AuthorshipAPI:")
                    .filter(|instance| !instance.is_empty())
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            *counts.entry(name).or_insert(0) += 1;
        }
    }
    Applications(counts)
}

impl<'a> Applications<'a> {
    pub(crate) fn shadowed(
        &self,
        scene: &Scene<'a>,
        path: PathId,
    ) -> impl Iterator<Item = &'a str> {
        let applied = if self.0.is_empty() {
            Vec::new()
        } else {
            scene.instances(path, AuthorshipApi::SCHEMA)
        };
        self.0
            .keys()
            .copied()
            .filter(move |name| !applied.contains(name))
    }

    pub(crate) fn duplicates(&self) -> impl Iterator<Item = &'a str> {
        self.0
            .iter()
            .filter_map(|(&name, &count)| (count > 1).then_some(name))
    }
}

impl<'a> AuthorshipApi<'a> {
    fn unchecked(scene: &Scene<'a>, path: PathId, instance: &'a str) -> Self {
        Self::from_instance_unchecked(InstanceView::new(PrimView::new(*scene, path), instance))
    }

    /// The instances some spec of the prim at `path` applies that the
    /// composed prim does not have, in name order: applications a
    /// stronger spec drops, with an explicit `apiSchemas` list or by
    /// deleting the instance. Their views read only
    /// what the prim authors, as the instances are not applied. Empty when
    /// no prim is there.
    ///
    /// OpenUSD: `UsdMediaAuthorshipAPI::GetShadowed`.
    #[doc(alias = "GetShadowed")]
    #[must_use]
    pub fn shadowed(scene: &Scene<'a>, path: PathId) -> Vec<Self> {
        applications(scene, path)
            .shadowed(scene, path)
            .map(|name| Self::unchecked(scene, path, name))
            .collect()
    }

    /// The instances more than one spec of the prim at `path` applies, in
    /// name order: composition keeps only the strongest opinion of each of
    /// their fields. Empty when no prim is there.
    ///
    /// OpenUSD: `UsdMediaAuthorshipAPI::GetDuplicates`.
    #[doc(alias = "GetDuplicates")]
    #[must_use]
    pub fn duplicates(scene: &Scene<'a>, path: PathId) -> Vec<Self> {
        applications(scene, path)
            .duplicates()
            .map(|name| Self::unchecked(scene, path, name))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{string::String, sync::Arc, vec};
    use layerstack::{
        InMemoryStore, Layer, LayerId, ListOp, PrimSpec, Stage, StageOptions, SublayerEntry,
        TokenId,
    };

    fn api_schemas(store: &InMemoryStore, list: ListOp<TokenId>) -> PrimSpec {
        PrimSpec::def().with_field(store.tokens().intern("apiSchemas"), list)
    }

    #[test]
    fn shadowed_and_duplicated_applications_come_from_the_prim_stack() {
        let mut store = InMemoryStore::default();
        let prim = store.path("/Asset");
        let name = |text: &str| store.tokens().intern(text);
        let (a, b, c) = (
            name("AuthorshipAPI:a"),
            name("AuthorshipAPI:b"),
            name("AuthorshipAPI:c"),
        );
        let mut strong = Layer::new(LayerId(1));
        strong.sublayers_mut().push(SublayerEntry::new(LayerId(2)));
        strong.insert_prim(
            prim,
            api_schemas(&store, ListOp::default().with_explicit(vec![b, c])),
        );
        let mut weak = Layer::new(LayerId(2));
        weak.insert_prim(
            prim,
            api_schemas(
                &store,
                ListOp::default()
                    .with_prepended(vec![a, b])
                    .with_deleted(vec![c]),
            ),
        );
        store.insert_layer(strong);
        store.insert_layer(weak);
        let schemas = crate::openusd(store.tokens());
        let stage = Stage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(Arc::new(schemas)),
                ..Default::default()
            },
        );
        let scene = Scene::new(&stage, &store);
        let names = |records: Vec<AuthorshipApi<'_>>| -> Vec<String> {
            records.iter().map(|r| r.instance().into()).collect()
        };
        let applied: Vec<String> = AuthorshipApi::instances(&scene, prim)
            .iter()
            .map(|r| r.instance().into())
            .collect();
        assert_eq!(applied, ["b", "c"]);
        assert_eq!(names(AuthorshipApi::shadowed(&scene, prim)), ["a"]);
        assert_eq!(names(AuthorshipApi::duplicates(&scene, prim)), ["b"]);

        use crate::validation::{BuiltinRule, ValidationContext, ValidationScope};
        let report = ValidationContext::new([BuiltinRule::AuthorshipShadowing])
            .validate(
                &scene,
                ValidationScope::Prim(prim),
                &[layerstack::Time::Default],
            )
            .unwrap();
        assert_eq!(report.problems.len(), 2);
        for code in [
            "ShadowedAuthorshipApplication",
            "DuplicateAuthorshipApplication",
        ] {
            assert!(
                report
                    .problems
                    .iter()
                    .any(|p| p.code() == code && p.site.prim == Some(prim))
            );
        }
    }
}

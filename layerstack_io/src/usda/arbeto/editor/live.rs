// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Apply edits in the source layer's namespace, before composition.

use super::{Diagnostic, PrimIndex, Span};
use alloc::{sync::Arc, vec::Vec};
use layerstack::{
    Address, AssetResolver, LayerId, LayerStore, PathId, PropertyEntry, PropertyKind, PropertyPath,
    SpecPath, Transaction,
};

impl PrimIndex<'_> {
    /// Prepare a transaction for attribute defaults and existing sample values in one edited prim and its descendants.
    ///
    /// Pass the original **source** path of region `index` in `id`, using
    /// the same store and resolver as the full import. Relative targets
    /// bind under that path. The host owns the mapping from regions to
    /// source paths and must keep the source and layer in sync.
    ///
    /// Pass the transaction to [`layerstack::LiveStage::apply`] to update
    /// the stage and obtain an inverse for undo. A generation check guards
    /// against intervening layer writes. Trivia edits yield an empty transaction.
    ///
    /// ```rust
    /// use layerstack::{InMemoryStore, LayerId, LiveStage, NoAssets, StageOptions};
    /// use layerstack_io::usda::arbeto::{parse, PrimParser};
    ///
    /// let text = "#usda 1.0\ndef \"Paint\" { float roughness = 0.5; }\n";
    /// let file = parse(text).unwrap();
    /// let parser = PrimParser::default();
    /// let mut index = parser.index(&file);
    /// let id = LayerId(1);
    /// let mut store = InMemoryStore::default();
    /// let source = file.read(id, store.tokens(), store.paths(), &mut NoAssets);
    /// store.insert_layer(source.emitted.layer);
    /// let mut stage = LiveStage::compose(&mut store, id, StageOptions::default());
    ///
    /// let replacement = r#"def "Paint" { float roughness = 0.25; }"#;
    /// index.replace(index.document().revision(), 0, replacement).unwrap();
    /// let path = store.path("/Paint");
    /// let edits = index.attribute_edits(0, id, path, &store, &mut NoAssets).unwrap();
    /// let applied = stage.apply(&mut store, &edits).unwrap();
    /// // Undo the stage edit. The host keeps its source undo in sync.
    /// stage.apply(&mut store, &applied.inverse).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// An invalid edit leaves the last good layer and stage in place. Use
    /// a full import for a change to the prim hierarchy, composition arcs,
    /// metadata, variants, property structure, sample times or resolved layers.
    /// The resolver and interners can be consulted before rejection.
    pub fn attribute_edits(
        &self,
        index: usize,
        id: LayerId,
        path: PathId,
        store: &dyn LayerStore,
        resolver: &mut dyn AssetResolver,
    ) -> Result<Transaction, Diagnostic> {
        let region = self
            .document()
            .region(index)
            .ok_or_else(|| Diagnostic::error(Span::new(0, 0), "unknown prim"))?;
        let range = region.root().span();
        let span = Span::new(range.start as u32, range.end as u32);
        let reload = || Diagnostic::error(span, "this edit requires importing the full layer");
        if store.layer_read_only(id).is_some() {
            return Err(Diagnostic::error(span, "cannot edit a read-only layer"));
        }
        let previous = store.layer(id).ok_or_else(reload)?;
        previous.prim(path).ok_or_else(reload)?;
        let parent = store.paths().parent(path).ok_or_else(reload)?;
        let result = self.read_under(
            index,
            id,
            store.tokens(),
            store.paths(),
            resolver,
            Some(parent),
        )?;
        if let Some(error) = result
            .diagnostics()
            .find(|d| d.severity == crate::usda::diagnostic::Severity::Error)
        {
            return Err(error.clone());
        }
        let fragment = &result.emitted.layer;
        if result.is_rejected()
            || !result.emitted.resolved_layers.is_empty()
            || !fragment.variant_prims().is_empty()
            || fragment.prim(path).is_none()
        {
            return Err(reload());
        }

        // Check the entire region before changing even one property. The
        // synthetic parent describes only this fragment, never its siblings.
        let mut edits = Transaction::new();
        let mut changed: Vec<_> = fragment
            .prims()
            .iter()
            .filter_map(|(&at, new)| (at != parent && previous.prim(at) != Some(new)).then_some(at))
            .collect();
        // Keep the transaction and its inverse independent of hash iteration order.
        store.paths().sort_paths(&mut changed, store.tokens());
        let mut layer = result.emitted.layer;
        for at in changed {
            let old = previous.prim(at).ok_or_else(reload)?;
            let mut new = layer.prims_mut().remove(&at).ok_or_else(reload)?;
            let properties = core::mem::replace(&mut new.properties, old.properties.clone());
            if &new != old
                || !new.outer_variant_sites().is_empty()
                || !old
                    .properties
                    .iter()
                    .map(|p| p.name)
                    .eq(properties.iter().map(|p| p.name))
            {
                return Err(reload());
            }
            for (before, after) in old.properties.iter().zip(properties) {
                if before == &after {
                    continue;
                }
                let key = PropertyPath::new(at, after.name);
                let address = Address::spec(id, SpecPath::from_property_path(key));
                edit_values(&mut edits, address, before, after).ok_or_else(reload)?;
            }
        }
        if !edits.is_empty() {
            edits.expect_generation(id, previous.generation());
        }
        Ok(edits)
    }
}

// After restoring the old values, every remaining field must match.
fn edit_values(
    edits: &mut Transaction,
    address: Address,
    before: &PropertyEntry,
    after: PropertyEntry,
) -> Option<()> {
    let mut spec = Arc::unwrap_or_clone(after.spec);
    let value = core::mem::replace(&mut spec.default, before.spec.default.clone());
    let samples = core::mem::replace(&mut spec.time_samples, before.spec.time_samples.clone());
    if spec.kind != PropertyKind::Attribute || spec != *before.spec {
        return None;
    }
    if value != spec.default {
        if let Some(v) = value {
            edits.set_default(address.clone(), v);
        } else {
            edits.clear_default(address.clone());
        }
    }
    if samples != spec.time_samples {
        let a = spec.time_samples.get()?;
        let b = samples.get()?;
        if a.len() != b.len() {
            return None;
        }
        for ((time, old), (new_time, new)) in a.iter().zip(b) {
            if time != new_time {
                return None;
            }
            if old != new {
                edits.set_time_sample(address.clone(), *time, new.clone());
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usda::{
        arbeto::{PrimParser, parse},
        read_usda,
    };
    use alloc::string::ToString;
    use layerstack::{InMemoryStore, LiveStage, NoAssets, StageOptions, Time, Value};

    const ID: LayerId = LayerId(1);
    const TEXT: &str = r#"#usda 1.0
def "World" {
    def Material "Paint" {
        def Shader "Surface" {
            float inputs:roughness = 0.5
            rel neighbor = <../../Other>
        }
    }
    def "Other" {}
}
"#;

    fn import(text: &str, store: &InMemoryStore) -> layerstack::Layer {
        let result = read_usda(text, ID, store.tokens(), store.paths(), &mut NoAssets);
        assert!(!result.has_errors(), "{:?}", result.diagnostics().next());
        result.emitted.layer
    }

    #[test]
    fn editing_a_shader_preserves_its_namespace_and_only_updates_dependents() {
        let parser = PrimParser::default();
        let mut index = parser
            .index_children(&parse(TEXT).unwrap(), TEXT.find("def ").unwrap())
            .unwrap();
        let mut store = InMemoryStore::default();
        store.insert_layer(import(TEXT, &store));
        let mut live = LiveStage::compose(&mut store, ID, StageOptions::default());
        let material = store.path("/World/Paint");
        let shader = store.path("/World/Paint/Surface");
        let other = store.path("/World/Other");
        let original = index
            .document()
            .region(0)
            .unwrap()
            .root()
            .text()
            .to_string();
        let structure = store.layer(ID).unwrap().structural_generation();
        for (literal, expected) in [("0.125", 0.125), ("0.5", 0.5)] {
            let new = original.replace("0.5", literal);
            index.replace(index.document().revision(), 0, &new).unwrap();
            let changes = index
                .attribute_edits(0, ID, material, &store, &mut NoAssets)
                .unwrap();
            assert_eq!(changes.len(), 1);
            let applied = live.apply(&mut store, &changes).unwrap();
            let updated = applied.recomposed;
            assert!(updated.contains(&shader));
            assert!(!updated.contains(&other));
            let attr = live
                .view(&store)
                .attribute("/World/Paint/Surface.inputs:roughness")
                .unwrap();
            assert_eq!(
                attr.get(Time::Default).unwrap().value,
                Value::Float(expected)
            );
            let fresh = import(&TEXT.replace(&original, &new), &store);
            assert_eq!(store.layer(ID).unwrap(), &fresh);
            assert_eq!(store.layer(ID).unwrap().structural_generation(), structure);
        }
    }

    #[test]
    fn sample_edits_are_guarded_and_reversible() {
        let text = "#usda 1.0\ndef \"A\" { float x.timeSamples = { 1: 2, 3: 4 }; }\n";
        let parser = PrimParser::default();
        let mut index = parser.index(&parse(text).unwrap());
        let mut store = InMemoryStore::default();
        store.insert_layer(import(text, &store));
        let mut live = LiveStage::compose(&mut store, ID, StageOptions::default());
        let path = store.path("/A");
        let original = index
            .document()
            .region(0)
            .unwrap()
            .root()
            .text()
            .to_string();
        let updated = original.replace("3: 4", "3: 5");
        index
            .replace(index.document().revision(), 0, &updated)
            .unwrap();
        let edits = index
            .attribute_edits(0, ID, path, &store, &mut NoAssets)
            .unwrap();
        assert_eq!(edits.len(), 1);
        let applied = live.apply(&mut store, &edits).unwrap();
        assert!(live.apply(&mut store, &edits).is_err());
        assert_eq!(
            store.layer(ID).unwrap(),
            &import(&text.replace(&original, &updated), &store)
        );
        live.apply(&mut store, &applied.inverse).unwrap();
        assert_eq!(store.layer(ID).unwrap(), &import(text, &store));
        let moved = original.replace("3: 4", "5: 4");
        index
            .replace(index.document().revision(), 0, &moved)
            .unwrap();
        assert!(
            index
                .attribute_edits(0, ID, path, &store, &mut NoAssets)
                .is_err()
        );
    }

    #[test]
    fn invalid_or_structural_changes_leave_the_live_layer_untouched() {
        let parser = PrimParser::default();
        let mut index = parser
            .index_children(&parse(TEXT).unwrap(), TEXT.find("def ").unwrap())
            .unwrap();
        let mut store = InMemoryStore::default();
        store.insert_layer(import(TEXT, &store));
        let mut live = LiveStage::compose(&mut store, ID, StageOptions::default());
        let material = store.path("/World/Paint");
        let region = index.document().region(0).unwrap().root();
        let start = region.span().start;
        let original = region.text().to_string();
        let generation = store.layer(ID).unwrap().generation();
        for invalid in [
            original.replace("0.5", "?"),
            original.replace("0.5", "\"string\""),
            original.replace("Paint", "Other"),
            r#"def Material "Paint" {}"#.to_string(),
            original
                .replace("0.5", "0.25")
                .replace("Surface", "Changed"),
            original.replace("float inputs:roughness", "float x"),
        ] {
            index
                .replace(index.document().revision(), 0, &invalid)
                .unwrap();
            let error = index
                .attribute_edits(0, ID, material, &store, &mut NoAssets)
                .unwrap_err();
            assert!(error.span.start as usize >= start);
            assert_eq!(store.layer(ID).unwrap().generation(), generation);
            assert!(live.recompose(&mut store).is_empty());
        }
        let trivia = original.replace("0.5", "/* matte */ 0.5");
        index
            .replace(index.document().revision(), 0, &trivia)
            .unwrap();
        assert!(
            index
                .attribute_edits(0, ID, material, &store, &mut NoAssets)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.layer(ID).unwrap().generation(), generation);
    }
}

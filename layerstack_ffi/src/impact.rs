// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Detached queries over the change rows of a receipt. Mirrors
//! `layerstack::Changes` and OpenUSD's `UsdNotice::ObjectsChanged`.
//! Paths are concrete stage paths (AOUSD Core §7.3.3 and §7.4).

use crate::document::Failure;
use layerstack::{PathInterner, TokenInterner};
use std::sync::OnceLock;

type Row = (&'static str, String, String);

/// The change at one stage path, independent of the current stage.
#[repr(C)]
#[derive(Default, Debug)]
pub struct LsChangeImpact {
    /// This path or an enclosing prim was resynced.
    pub resynced: u32,
    /// This exact path changed info-only.
    pub info_only: u32,
    /// This object or one of the prim's own properties changed.
    pub affected: u32,
    /// This object, its properties or any descendant changed.
    pub subtree_affected: u32,
    /// First field row in the receipt, zero if none.
    pub first_field: usize,
    /// Number of contiguous field rows at this path.
    pub field_count: usize,
}

/// Index row numbers on the first query. Avoid copying path strings or
/// requiring the stage's interners to outlive the receipt.
#[derive(Debug)]
pub(crate) struct Changes {
    pub(crate) rows: Vec<Row>,
    order: OnceLock<Vec<usize>>,
}

impl Changes {
    pub(crate) fn new(
        delta: layerstack::Changes,
        paths: &PathInterner,
        tokens: &TokenInterner,
    ) -> Self {
        let mut changes = Vec::new();
        for (kind, ids) in [
            ("created", delta.created),
            ("removed", delta.removed),
            ("resynced", delta.resynced),
            ("changedInfoOnly", delta.changed_info_only),
        ] {
            for id in ids {
                changes.push((kind, paths.display(id, tokens), String::new()));
            }
        }
        for path in delta.resynced_properties {
            changes.push((
                "resyncedProperty",
                path.display(paths, tokens),
                String::new(),
            ));
        }
        for change in delta.prim_fields {
            changes.push((
                "primField",
                paths.display(change.prim, tokens),
                change.field.name(tokens).to_owned(),
            ));
        }
        for change in delta.changed_properties {
            let (field, key) = layerstack_bindings::property_field(change.field);
            let detail = key.map_or_else(
                || field.to_owned(),
                |key| format!("metadata:{}", tokens.resolve(key)),
            );
            changes.push((
                "propertyField",
                change.property.display(paths, tokens),
                detail,
            ));
        }
        Self {
            rows: changes,
            order: OnceLock::new(),
        }
    }

    pub(crate) fn impact(&self, path: &str) -> Result<LsChangeImpact, Failure> {
        if layerstack_bindings::path_kind(path) == 0 {
            return Err(Failure::argument(
                "expected an absolute prim or property path",
            ));
        }
        let order = self.order.get_or_init(|| {
            // Created and removed prims are already covered by resyncs.
            let mut order: Vec<_> = (0..self.rows.len())
                .filter(|&i| !matches!(self.rows[i].0, "created" | "removed"))
                .collect();
            order.sort_unstable_by_key(|&i| (&self.rows[i].1, i));
            order
        });
        let at = |key: &str| {
            let first = order.partition_point(|&i| self.rows[i].1.as_str() < key);
            &order[first..]
        };
        let mut impact = LsChangeImpact::default();
        let mut exact = at(path);
        while let Some((&i, rest)) = exact.split_first() {
            let (kind, name, _) = &self.rows[i];
            if name != path {
                break;
            }
            match *kind {
                "resynced" | "resyncedProperty" => impact.resynced = 1,
                "changedInfoOnly" => impact.info_only = 1,
                "primField" | "propertyField" => {
                    impact.info_only = 1;
                    if impact.field_count == 0 {
                        impact.first_field = i;
                    }
                    impact.field_count += 1;
                }
                _ => {}
            }
            exact = rest;
        }
        let mut ancestor = path;
        while ancestor != "/" {
            let end = ancestor.rfind(['/', '.']).unwrap_or(0);
            ancestor = &ancestor[..end.max(1)];
            if at(ancestor).first().is_some_and(|&i| {
                let (kind, name, _) = &self.rows[i];
                *kind == "resynced" && name == ancestor
            }) {
                impact.resynced = 1;
                break;
            }
        }
        // In byte order '.' and '/' precede every identifier character.
        // A prim's properties then children immediately follow the prim,
        // before any sibling whose name merely starts the same way.
        let next = exact
            .first()
            .and_then(|&i| self.rows[i].1.strip_prefix(path));
        let property = next.is_some_and(|suffix| suffix.starts_with('.'));
        let child = next.is_some_and(|suffix| path == "/" || suffix.starts_with('/'));
        impact.affected = u32::from(impact.resynced != 0 || impact.info_only != 0 || property);
        impact.subtree_affected = u32::from(impact.affected != 0 || child);
        Ok(impact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layerstack::{Path, PropertyField, PropertyFieldChange, PropertyPath};

    #[test]
    fn detached_index_matches_the_interned_notice() {
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let prim = |s| paths.intern(Path::parse_absolute(s, &tokens).unwrap());
        let prop = |s| PropertyPath::parse(s, &tokens, &paths).unwrap();
        let mut source = layerstack::Changes::default();
        source.resynced.push(prim("/R/Leaf"));
        source.resynced_properties.push(prop("/R/Leaflet.width"));
        source.changed_info_only.push(prim("/Other"));
        source.changed_properties.push(PropertyFieldChange {
            property: prop("/R/Leaflet.primvars:st"),
            field: PropertyField::Metadata(tokens.intern("interpolation")),
        });
        let index = Changes::new(source.clone(), &paths, &tokens);
        for path in [
            "/",
            "/R",
            "/R/Leaf",
            "/R/Leaf/Child",
            "/R/Leaflet",
            "/R/Leaflets",
            "/Other",
            "/Else",
        ] {
            let hit = index.impact(path).unwrap();
            let id = prim(path);
            assert_eq!(hit.resynced != 0, source.is_resynced(id, &paths), "{path}");
            assert_eq!(
                hit.info_only != 0,
                source.prim_info_changed(id, &paths, &tokens),
                "{path}"
            );
            assert_eq!(
                hit.affected != 0,
                source.affects_prim(id, &paths, &tokens),
                "{path}"
            );
            assert_eq!(
                hit.subtree_affected != 0,
                source.affects_subtree(id, &paths),
                "{path}"
            );
        }
        for path in [
            "/R/Leaf/Child.size",
            "/R/Leaflet.width",
            "/R/Leaflet.primvars:st",
            "/R/Leaflet.primvars:st:indices",
        ] {
            let hit = index.impact(path).unwrap();
            let id = prop(path);
            assert_eq!(
                hit.resynced != 0,
                source.is_property_resynced(id, &paths),
                "{path}"
            );
            assert_eq!(
                hit.field_count,
                source.fields_of_property(id, &paths, &tokens).len()
            );
        }
        let hit = index.impact("/R/Leaflet.primvars:st").unwrap();
        assert_eq!(index.rows[hit.first_field].2, "metadata:interpolation");
    }
}

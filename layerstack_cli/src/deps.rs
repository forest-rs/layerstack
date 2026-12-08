// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{
    query::{Arguments, Record},
    stage::{self, Document, QueryError},
};
use layerstack::{
    AssetResolver, LayerStore,
    asset::UdimPattern,
    asset_dependencies::{AssetDependency, AssetDependencyKind, extract_layer_dependencies},
};
use layerstack_io::{OpenOptions, Storage, UdimDiscovery, VariantArcLoading};

pub(super) const HELP: &str = "\
Usage: layerstack deps [--json] [--asset PATH] [--layer ID] [--spec PATH]
                       [--field NAME] STAGE

List authored asset uses across loaded layers, including variant branches.
Each row names the source layer, spec, field, authored identifier and status.
Checks loose files and UDIM tiles without reading image contents.
Missing uses stay in the inventory. Resolver expressions and opaque package
resources are marked unchecked. Filters match exact authored spellings and
authoring sites. Selected records also show the anchored identifier when known.
Exit status 2 means the inventory failed or no authored use matched.
";

pub(super) fn query(args: Arguments) -> Result<Vec<Record>, QueryError> {
    let [root] = args.positional.as_slice() else {
        return Err(QueryError(
            "usage",
            "expected STAGE. See 'deps --help'".into(),
        ));
    };
    let filter = Filter {
        asset: args.option("--asset")?,
        layer: args.option("--layer")?,
        spec: args.option("--spec")?,
        field: args.option("--field")?,
    };
    let rows = inventory(
        &open(root, OpenOptions::default())?,
        root,
        Inventory::All,
        filter,
    )?;
    if filter.active() && rows.is_empty() {
        return Err(QueryError(
            "missing_use",
            "no authored asset use matched the filters".into(),
        ));
    }
    Ok(rows)
}

pub(super) fn open(root: &str, mut options: OpenOptions) -> Result<Document, QueryError> {
    // Discovery visits authored arcs even when a different variant is selected.
    // A missing arc remains a useful row in the inventory (AOUSD Core §9, §10.3).
    options.loading.variant_arcs = VariantArcLoading::All;
    stage::open_document(root, options)
}

#[derive(Clone, Copy, Default)]
pub(super) struct Filter<'a> {
    asset: Option<&'a str>,
    layer: Option<&'a str>,
    spec: Option<&'a str>,
    field: Option<&'a str>,
}

impl Filter<'_> {
    fn active(self) -> bool {
        self.asset.is_some() || self.layer.is_some() || self.spec.is_some() || self.field.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Inventory {
    All,
    Findings,
}

pub(super) fn inventory(
    doc: &Document,
    root: &str,
    mode: Inventory,
    filter: Filter<'_>,
) -> Result<Vec<Record>, QueryError> {
    let mut rows = Vec::new();
    let store = doc.store();
    let mut discovery = UdimDiscovery::default();
    for id in store.layer_ids() {
        let layer = store.layer(id).expect("enumerated layer");
        let identifier = doc.identifier(id).unwrap_or(root);
        if filter.layer.is_some_and(|value| value != identifier) {
            continue;
        }
        for dep in extract_layer_dependencies(layer, store.paths(), store.tokens()) {
            let field = dep.field.map(|field| store.tokens().resolve(field));
            if filter.asset.is_some_and(|value| value != &*dep.identifier)
                || filter.field.is_some_and(|value| field != Some(value))
            {
                continue;
            }
            let spec = dep
                .spec
                .as_ref()
                .map_or_else(|| "/".into(), |p| p.display(store.paths(), store.tokens()));
            if filter.spec.is_some_and(|value| value != spec) {
                continue;
            }
            let kind = match dep.kind {
                AssetDependencyKind::Sublayer => "sublayer",
                AssetDependencyKind::Reference => "reference",
                AssetDependencyKind::Payload => "payload",
                AssetDependencyKind::Value => "value",
                AssetDependencyKind::Identity => "identity",
                AssetDependencyKind::ClipTemplate => "clipTemplate",
                _ => "other",
            };
            let source_fields = || {
                let mut fields = vec![("layer", identifier.into()), ("spec", spec.clone())];
                if let Some(field) = field {
                    fields.push(("field", field.into()));
                }
                fields.push(("asset", dep.identifier.to_string()));
                fields
            };
            match resolve(doc, &dep, &mut discovery) {
                Ok(resolutions) => {
                    for (status, resolved) in resolutions {
                        if mode == Inventory::Findings
                            && !matches!(status, "missing" | "failed" | "unchecked")
                        {
                            continue;
                        }
                        let mut fields = source_fields();
                        fields.push(("status", status.into()));
                        if let Some(path) = resolved {
                            fields.push(("resolved", path));
                        }
                        if filter.active()
                            && dep.kind != AssetDependencyKind::Identity
                            && let Some(anchored) =
                                doc.layer_locations().anchor_asset_path(&dep.identifier, id)
                        {
                            fields.push(("anchored", anchored));
                        }
                        rows.push(Record { kind, fields });
                    }
                }
                Err(error) if mode == Inventory::Findings => {
                    let mut fields = source_fields();
                    fields.push(("status", "failed".into()));
                    fields.push(("message", error.1));
                    rows.push(Record { kind, fields });
                }
                Err(error) => return Err(error),
            }
        }
    }
    if mode == Inventory::All {
        rows.sort_unstable_by(|a, b| a.fields.cmp(&b.fields).then(a.kind.cmp(b.kind)));
    }
    Ok(rows)
}

type Resolution = (&'static str, Option<String>);

fn resolve(
    doc: &Document,
    dep: &AssetDependency,
    discovery: &mut UdimDiscovery,
) -> Result<Vec<Resolution>, QueryError> {
    let asset = dep.identifier.as_ref();
    let anchor = doc.identifier(dep.layer);
    let one = |status, resolved| Ok(vec![(status, resolved)]);
    if dep.kind == AssetDependencyKind::Identity {
        return one("identity", None);
    }
    if let Some(target) = doc
        .store()
        .asset_layer(dep.layer, asset)
        .and_then(|id| doc.identifier(id))
    {
        return one("loaded", Some(target.into()));
    }
    if let Some(failure) = doc
        .load_report()
        .asset_failures
        .iter()
        .find(|f| f.anchor == Some(dep.layer) && f.asset_path == asset)
    {
        return one(
            if failure.is_missing() {
                "missing"
            } else {
                "failed"
            },
            failure.error.identifier.clone(),
        );
    }
    if asset.is_empty() || asset.starts_with('`') || dep.kind == AssetDependencyKind::ClipTemplate {
        return one("unchecked", None);
    }
    if dep.kind == AssetDependencyKind::Value
        && let Some(pattern) = UdimPattern::parse(asset)
    {
        let tiles = doc
            .resolve_udim_tiles(pattern, Some(dep.layer), discovery)
            .map_err(|e| QueryError("asset", format!("{asset}: {e}")))?;
        if tiles.tiles.is_empty() {
            return one("missing", None);
        }
        return Ok(tiles
            .tiles
            .into_iter()
            .map(|tile| ("present", Some(tile.identifier)))
            .collect());
    }
    if anchor.is_some_and(|a| a.contains('[') || a.to_ascii_lowercase().ends_with(".usdz"))
        || asset.contains('[')
        || asset.contains("://")
    {
        return one("unchecked", None);
    }
    let storage = doc.storage();
    let id = storage
        .identify(asset, anchor)
        .map_err(|e| QueryError("asset", format!("{asset}: {e}")))?;
    let exists = storage
        .exists(&id)
        .map_err(|e| QueryError("asset", format!("{id}: {e}")))?;
    one(if exists { "present" } else { "missing" }, Some(id))
}

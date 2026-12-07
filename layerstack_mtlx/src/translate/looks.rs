// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenUSD 26.11 `usdMtlx` translation of `<collection>`, `<look>` (including
//! `inherit="..."` and `<variantassign>`), and `ModelRoot` `LookVariant`.
//!
//! Reference: OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp` (`ReadCollections`,
//! `ReadLook`, `UsdMtlxRead`: lines 2392–2705) and
//! `testUsdMtlxFileFormat.testenv/baseline/Looks.usda`.

use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};
use hashbrown::{HashMap, HashSet};

use layerstack::{
    FieldValue, Layer, LayerId, ListOp, Path, PathId, PathInterner, PrimSpec, PropertyPath,
    PropertySpec, Reference, TargetPath, TokenId, TokenInterner, Value, VariantSpec,
};

use crate::{
    error::{MtlxDiagnostic, MtlxError, MtlxErrorKind},
    model::{Collection, Look, MtlxDocument},
    types::sanitize_usd_identifier,
};

/// Emits `/MaterialX/Collections`, `/MaterialX/Looks`, and `/ModelRoot`
/// (`LookVariant`) matching OpenUSD 26.11 `usdMtlx`.
///
/// # Errors
///
/// Returns [`MtlxErrorKind::CyclicReference`] if `<look inherit="...">` forms
/// a cycle.
pub(super) fn emit_collections_and_looks(
    doc: &MtlxDocument,
    layer_id: LayerId,
    root_path: PathId,
    material_paths: &HashMap<String, PathId>,
    layer: &mut Layer,
    tokens: &TokenInterner,
    paths: &PathInterner,
    diagnostics: &mut Vec<MtlxDiagnostic>,
) -> Result<(), MtlxError> {
    if doc.collections.is_empty() && doc.looks.is_empty() {
        return Ok(());
    }

    // Validate `<look inherit="...">` has no cycles before emitting.
    validate_look_inheritance(&doc.looks)?;

    // Synthesize implicit `geom_N` collections for `<materialassign geom="...">`
    // expressions that are not global wildcards (`/` or `*`), deduplicating
    // identical geom strings as OpenUSD `usdMtlx` does (`reader.cpp:2403-2435`).
    let mut geom_collections: HashMap<String, String> = HashMap::new();
    let mut implicit_collections: Vec<Collection> = Vec::new();
    let mut next_geom_id = 1_usize;
    for look in &doc.looks {
        for assign in &look.material_assigns {
            if assign.collection.is_none()
                && let Some(geom) = assign.geom.as_deref()
                && !is_universal_geom(geom)
                && !geom_collections.contains_key(geom)
            {
                let cname = format!("geom_{next_geom_id}");
                next_geom_id += 1;
                geom_collections.insert(geom.to_string(), cname.clone());
                implicit_collections.push(Collection {
                    name: cname,
                    include_geom: Some(geom.to_string()),
                    exclude_geom: None,
                    include_collection: None,
                    doc: None,
                });
            }
        }
    }

    // Emit `/MaterialX/Collections` with `CollectionAPI:<name>` applied schemas.
    let collections_path = if !doc.collections.is_empty() || !implicit_collections.is_empty() {
        let cpath = intern_child(paths, tokens, root_path, "Collections");
        let mut cspec = PrimSpec::def();
        let mut api_tokens: Vec<TokenId> = Vec::new();

        for coll in doc.collections.iter().chain(implicit_collections.iter()) {
            let cname = sanitize_usd_identifier(&coll.name);
            api_tokens.push(tokens.intern(format!("CollectionAPI:{cname}")));

            let mut inc_targets: Vec<TargetPath> = Vec::new();
            if let Some(inc_coll) = &coll.include_collection {
                for entry in split_mtlx_list(inc_coll) {
                    let target_name = sanitize_usd_identifier(entry);
                    let prop = tokens.intern(format!("collection:{target_name}"));
                    inc_targets.push(TargetPath::Property(PropertyPath::new(cpath, prop)));
                }
            }
            if let Some(inc_geom) = &coll.include_geom {
                for pattern in split_mtlx_list(inc_geom) {
                    if let Some(target) = geom_path_under(paths, tokens, cpath, pattern) {
                        inc_targets.push(TargetPath::Prim(target));
                    } else {
                        diagnostics.push(MtlxDiagnostic::warning(
                            Some(coll.name.clone()),
                            format!("discarded glob geometry pattern `{pattern}` in collection"),
                        ));
                    }
                }
            }

            let mut inc_rel = PropertySpec::relationship();
            if !inc_targets.is_empty() {
                inc_rel = inc_rel.with_targets(ListOp::prepended(inc_targets));
            }
            if let Some(doc_str) = &coll.doc {
                inc_rel.set_metadata(
                    tokens.intern("documentation"),
                    Value::String(Arc::from(doc_str.as_str())),
                );
            }
            cspec.set_property(
                tokens.intern(format!("collection:{cname}:includes")),
                inc_rel,
            );

            if let Some(exc_geom) = &coll.exclude_geom {
                let mut exc_targets: Vec<TargetPath> = Vec::new();
                for pattern in split_mtlx_list(exc_geom) {
                    if let Some(target) = geom_path_under(paths, tokens, cpath, pattern) {
                        exc_targets.push(TargetPath::Prim(target));
                    } else {
                        diagnostics.push(MtlxDiagnostic::warning(
                            Some(coll.name.clone()),
                            format!("discarded glob exclude pattern `{pattern}` in collection"),
                        ));
                    }
                }
                if !exc_targets.is_empty() {
                    let exc_rel =
                        PropertySpec::relationship().with_targets(ListOp::prepended(exc_targets));
                    cspec.set_property(
                        tokens.intern(format!("collection:{cname}:excludes")),
                        exc_rel,
                    );
                }
            }
        }

        if !api_tokens.is_empty() {
            cspec.set_field(
                tokens.intern("apiSchemas"),
                FieldValue::TokenListOp(Arc::new(ListOp::prepended(api_tokens))),
            );
        }
        layer.define_prim(cpath, cspec, paths);
        Some(cpath)
    } else {
        None
    };

    if doc.looks.is_empty() {
        return Ok(());
    }

    // Pre-register look paths so `<look inherit="...">` references resolve
    // regardless of declaration order.
    let looks_scope = intern_child(paths, tokens, root_path, "Looks");
    layer.define_prim(looks_scope, PrimSpec::def(), paths);

    let mut look_paths: HashMap<&str, PathId> = HashMap::new();
    for look in &doc.looks {
        let lp = intern_child(paths, tokens, looks_scope, &look.name);
        look_paths.insert(look.name.as_str(), lp);
    }

    for look in &doc.looks {
        let look_path = look_paths[look.name.as_str()];
        let mut look_spec = PrimSpec::def();
        look_spec.set_field(
            tokens.intern("apiSchemas"),
            FieldValue::TokenListOp(Arc::new(ListOp::prepended(vec![
                tokens.intern("MaterialBindingAPI"),
            ]))),
        );
        if let Some(doc_str) = &look.doc {
            look_spec.set_field(
                tokens.intern("documentation"),
                Value::String(Arc::from(doc_str.as_str())),
            );
        }

        // OpenUSD `Looks.usda:480-483`: prepend references to inherited look
        // (if any) and `/MaterialX/Collections` (if collections exist).
        if let Some(parent_look) = &look.inherit {
            if let Some(&parent_path) = look_paths.get(parent_look.as_str()) {
                look_spec
                    .references
                    .make_mut()
                    .prepend
                    .push(Reference::new(layer_id, parent_path));
            } else {
                diagnostics.push(MtlxDiagnostic::warning(
                    Some(look.name.clone()),
                    format!("`<look>` inherits unknown look `{parent_look}`"),
                ));
            }
        }
        if let Some(cpath) = collections_path {
            look_spec
                .references
                .make_mut()
                .prepend
                .push(Reference::new(layer_id, cpath));
        }

        let look_materials_path = intern_child(paths, tokens, look_path, "Materials");
        let mut assign_prims: Vec<(PathId, PrimSpec)> = Vec::new();
        let mut binding_order: Vec<TokenId> = Vec::new();

        for assign in &look.material_assigns {
            let assign_ident = sanitize_usd_identifier(&assign.name);
            let assign_mat_path = intern_child(paths, tokens, look_materials_path, &assign_ident);

            if let Some(&mat_path) = material_paths.get(&assign.material) {
                let mut mat_ref = PrimSpec::def();
                if let Some(doc_str) = &assign.doc {
                    mat_ref.set_field(
                        tokens.intern("documentation"),
                        Value::String(Arc::from(doc_str.as_str())),
                    );
                }
                mat_ref
                    .references
                    .make_mut()
                    .prepend
                    .push(Reference::new(layer_id, mat_path));

                // Apply `<variantassign variantset="..." variant="..."/>`
                // as USD variant selections on the material reference.
                if !assign.variant_assigns.is_empty() {
                    let rare = mat_ref.rare_mut();
                    for va in &assign.variant_assigns {
                        let set_tok = tokens.intern(sanitize_usd_identifier(&va.variant_set));
                        let var_tok = tokens.intern(sanitize_usd_identifier(&va.variant));
                        rare.variant_selections.insert(set_tok, var_tok);
                    }
                }
                assign_prims.push((assign_mat_path, mat_ref));

                // Determine whether this is a collection-based binding or a
                // direct material binding (`Looks.usda:396-407` vs `:511`).
                let coll_name = assign
                    .collection
                    .as_deref()
                    .map(sanitize_usd_identifier)
                    .or_else(|| {
                        assign
                            .geom
                            .as_deref()
                            .and_then(|g| geom_collections.get(g).cloned())
                    });

                if let Some(cname) = coll_name {
                    let rel_tok =
                        tokens.intern(format!("material:binding:collection:{assign_ident}"));
                    let coll_prop = tokens.intern(format!("collection:{cname}"));
                    let rel = PropertySpec::relationship().with_targets(ListOp::explicit(vec![
                        TargetPath::Property(PropertyPath::new(look_path, coll_prop)),
                        TargetPath::Prim(assign_mat_path),
                    ]));
                    look_spec.set_property(rel_tok, rel);
                    binding_order.push(rel_tok);
                } else {
                    let rel_tok = tokens.intern("material:binding");
                    let rel = PropertySpec::relationship()
                        .with_targets(ListOp::explicit(vec![TargetPath::Prim(assign_mat_path)]));
                    look_spec.set_property(rel_tok, rel);
                }
            } else {
                diagnostics.push(MtlxDiagnostic::warning(
                    Some(format!("{}.{}", look.name, assign.name)),
                    format!(
                        "`<materialassign>` references unknown material `{}`",
                        assign.material
                    ),
                ));
            }
        }

        if !binding_order.is_empty() {
            look_spec.rare_mut().property_order = Some(binding_order);
        }

        layer.define_prim(look_path, look_spec, paths);
        if !assign_prims.is_empty() {
            let mat_scope_spec = if look.inherit.is_some() {
                PrimSpec::over()
            } else {
                PrimSpec::def()
            };
            layer.define_prim(look_materials_path, mat_scope_spec, paths);
            for (p, s) in assign_prims {
                layer.define_prim(p, s, paths);
            }
        }
    }

    // Emit `/ModelRoot` with `variantSet "LookVariant"` selecting each look
    // (`Looks.usda:525-551`).
    let model_root_tok = tokens.intern("ModelRoot");
    let model_root_path = paths.intern(Path::root().join(&[model_root_tok]));
    let look_var_set_tok = tokens.intern("LookVariant");
    let mut model_root_spec = PrimSpec::def();
    {
        let rare = model_root_spec.rare_mut();
        rare.variant_set_names = ListOp::prepended(vec![look_var_set_tok]).into();
        let set_spec = rare.variant_sets.get_or_insert_default(look_var_set_tok);
        for look in &doc.looks {
            let var_tok = tokens.intern(sanitize_usd_identifier(&look.name));
            let mut vspec = VariantSpec::default();
            vspec
                .references
                .make_mut()
                .prepend
                .push(Reference::new(layer_id, look_paths[look.name.as_str()]));
            set_spec.variants.insert(var_tok, vspec);
        }
    }
    layer.define_prim(model_root_path, model_root_spec, paths);

    Ok(())
}

fn validate_look_inheritance(looks: &[Look]) -> Result<(), MtlxError> {
    let by_name: HashMap<&str, Option<&str>> = looks
        .iter()
        .map(|l| (l.name.as_str(), l.inherit.as_deref()))
        .collect();
    for look in looks {
        let mut visited = HashSet::new();
        let mut cursor = Some(look.name.as_str());
        while let Some(name) = cursor {
            if !visited.insert(name) {
                return Err(MtlxError::new(
                    MtlxErrorKind::CyclicReference,
                    format!("cyclic `<look>` inheritance involving `{name}`"),
                )
                .at_element(name));
            }
            cursor = by_name.get(name).copied().flatten();
        }
    }
    Ok(())
}

fn intern_child(
    paths: &PathInterner,
    tokens: &TokenInterner,
    parent: PathId,
    name: &str,
) -> PathId {
    let ident = sanitize_usd_identifier(name);
    paths.intern_child(parent, tokens.intern(&ident))
}

fn is_universal_geom(geom: &str) -> bool {
    let trimmed = geom.trim();
    trimmed.is_empty() || trimmed == "/" || trimmed == "*" || trimmed == "/*"
}

fn split_mtlx_list(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// Converts a `MaterialX` geometry path (e.g. `"/World/Body"` or `"X/Y/a/g3"`)
/// into a USD prim path rooted under `collections_path`, rejecting glob
/// wildcards (`*`, `?`, `[`, `]`) as OpenUSD `usdMtlx` does.
fn geom_path_under(
    paths: &PathInterner,
    tokens: &TokenInterner,
    collections_path: PathId,
    pattern: &str,
) -> Option<PathId> {
    if pattern.contains('*')
        || pattern.contains('?')
        || pattern.contains('[')
        || pattern.contains(']')
    {
        return None;
    }
    let trimmed = pattern.trim().trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut cur = collections_path;
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            continue;
        }
        cur = intern_child(paths, tokens, cur, seg);
    }
    Some(cur)
}

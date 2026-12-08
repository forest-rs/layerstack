// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The validators of OpenUSD's `usdShadeValidators` plugin that check
//! shading networks (`pxr/usdValidation/usdShadeValidators/validators.cpp`).
//!
//! Spec: AOUSD Core §12.4 (shading connections and encapsulation).

use super::*;
use alloc::string::ToString;
use layerstack::TargetPath;

/// Whether the prim at `path` is connectable: OpenUSD's
/// `UsdShadeConnectableAPI(prim)` holds a behavior for it.
pub(super) fn connectable(scene: &Scene<'_>, path: PathId) -> bool {
    scene.connectable_behavior(path).is_some()
}

/// The prim's type name, as `UsdPrim::GetTypeName` writes it in a message.
pub(super) fn type_name<'a>(scene: &Scene<'a>, path: PathId) -> &'a str {
    scene
        .prim(path)
        .and_then(layerstack::Prim::type_name)
        .unwrap_or("")
}

/// The prim's path, as a message writes it.
pub(super) fn path_text(scene: &Scene<'_>, path: PathId) -> String {
    scene.store().paths().display(path, scene.store().tokens())
}

/// The parent of `prim`, unless it is the pseudo-root.
pub(super) fn parent(scene: &Scene<'_>, prim: PathId) -> Option<PathId> {
    scene
        .parent(prim)
        .filter(|&parent| Some(parent) != scene.root())
}

/// OpenUSD's connectable encapsulation rule, as both its shade and its lux
/// `EncapsulationRulesValidator` apply it to a connectable `prim`: a
/// connectable parent must be a container (`ConnectableInNonContainer`),
/// and a prim under a non-connectable parent may have no connectable
/// ancestor above it (`InvalidConnectableHierarchy`).
///
/// Spec: AOUSD Core §12.4 (connectable containers).
pub(super) fn connectable_encapsulation(
    scene: &Scene<'_>,
    prim: PathId,
    parent: PathId,
    findings: &mut Findings<'_>,
) {
    let prim_text = || {
        alloc::format!(
            "Connectable {} <{}>",
            type_name(scene, prim),
            path_text(scene, prim)
        )
    };
    match scene.connectable_behavior(parent) {
        Some(behavior) if !behavior.is_container => {
            findings.error(
                ValidationSite::prim(scene, prim),
                "ConnectableInNonContainer",
                alloc::format!(
                    "{} cannot reside under a non-Container Connectable {}",
                    prim_text(),
                    type_name(scene, parent)
                ),
            );
        }
        Some(_) => {}
        None => {
            let mut ancestor = self::parent(scene, parent);
            while let Some(current) = ancestor {
                if connectable(scene, current) {
                    let parent_name = scene.prim(parent).map_or("", layerstack::Prim::name);
                    findings.error(
                        ValidationSite::prim(scene, prim),
                        "InvalidConnectableHierarchy",
                        alloc::format!(
                            "{} can only have Connectable Container ancestors up to {} \
                             ancestor <{}>, but its parent {} is a {}.",
                            prim_text(),
                            type_name(scene, current),
                            path_text(scene, current),
                            parent_name,
                            type_name(scene, parent)
                        ),
                    );
                    return;
                }
                ancestor = self::parent(scene, current);
            }
        }
    }
}

/// `usdShadeValidators:EncapsulationRulesValidator`.
pub(super) const ENCAPSULATION: RuleSpec = RuleSpec {
    name: "ShadingEncapsulation",
    identifier: "usdShadeValidators:EncapsulationRulesValidator",
    description: "Connectable prims (e.g. Shader, Material, etc) can only be nested inside other \
                  Container-like Connectable prims. Container-like prims include Material, \
                  NodeGraph. Shader is not a Container-like prim.",
    keywords: &["UsdShadeValidators"],
    schema_types: &["Shader", "Material", "NodeGraph"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(encapsulation),
    fixers: &[],
};

/// OpenUSD: `_EncapsulationValidator` of `usdShadeValidators`.
fn encapsulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if !connectable(scene, prim) {
        return;
    }
    if let Some(parent) = parent(scene, prim) {
        connectable_encapsulation(scene, prim, parent, findings);
    }
}

/// `usdShadeValidators:EncapsulationMaterialValidator`.
pub(super) const MATERIAL_ENCAPSULATION: RuleSpec = RuleSpec {
    name: "MaterialEncapsulation",
    identifier: "usdShadeValidators:EncapsulationMaterialValidator",
    description: "UsdShadeNodeGraph derived and UsdShadeShader derived are the only connectable \
                  types found within a UsdShadeMaterial prim, but not UsdShadeMaterial (which is \
                  UsdShadeNodeGraph derived) itself. Additionally no imageable prims should be \
                  found within a UsdShadeMaterial.",
    keywords: &["UsdShadeValidators"],
    schema_types: &["Material"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(material_encapsulation),
    fixers: &[],
};

/// OpenUSD: `_EncapsulationMaterialValidator`. A material's descendants
/// are those `UsdPrim::GetDescendants` visits: the default predicate,
/// without instance proxies.
///
/// Spec: AOUSD Core §11.3 (default traversal predicate).
fn material_encapsulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    // `UsdPrim::GetDescendants` traverses instance proxies beneath a
    // material that is one (`Usd_CreatePredicateForTraversal`).
    let predicate = layerstack::PrimPredicate {
        traverse_instance_proxies: scene
            .prim(prim)
            .is_some_and(|material| material.is_instance_proxy()),
        ..layerstack::PrimPredicate::DEFAULT
    };
    let descendants: Vec<PathId> = scene
        .stage()
        .prim_range(prim, scene.store(), predicate)
        .filter(|&descendant| descendant != prim)
        .collect();
    for descendant in descendants {
        let describe = |what: &str| {
            alloc::format!(
                "{what} <{}> of type {} is not a valid {}descendant of Material <{}>.",
                path_text(scene, descendant),
                type_name(scene, descendant),
                if what == "Imageable" {
                    ""
                } else {
                    "connectable "
                },
                path_text(scene, prim)
            )
        };
        if scene.is_a(descendant, "Imageable") {
            findings
                .error(
                    ValidationSite::prim(scene, prim),
                    "InvalidImageableInMaterial",
                    describe("Imageable"),
                )
                .related
                .push(ValidationSite::prim(scene, descendant));
        }
        if connectable(scene, descendant)
            && (scene.is_a(descendant, "Material")
                || !(scene.is_a(descendant, "Shader") || scene.is_a(descendant, "NodeGraph")))
        {
            findings
                .error(
                    ValidationSite::prim(scene, prim),
                    "InvalidConnectableInMaterial",
                    describe("Connectable"),
                )
                .related
                .push(ValidationSite::prim(scene, descendant));
        }
    }
}

/// `usdShadeValidators:MaterialBindingCollectionValidator`.
pub(super) const MATERIAL_BINDING_COLLECTION: RuleSpec = RuleSpec {
    name: "MaterialBindingCollections",
    identifier: "usdShadeValidators:MaterialBindingCollectionValidator",
    description: "Verify that a collection defining a material binding is well-formed",
    keywords: &["UsdShadeValidators"],
    schema_types: &["MaterialBindingAPI"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(material_binding_collections),
    fixers: &[],
};

/// OpenUSD: `_MaterialBindingCollectionValidator`. Each relationship in
/// the `material:binding` namespace has one target, a material (a direct
/// binding, unless it is named as a collection binding), or two, a
/// material and a collection the collection's prim applies
/// (`CollectionBinding`); the material and collection are read from the
/// forwarded targets, the count from the targets, as OpenUSD reads them.
///
/// Spec: AOUSD Core §12.5 (material bindings), §12.6 (collections).
fn material_binding_collections(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(composed) = scene.prim(prim) else {
        return;
    };
    let paths = scene.store().paths();
    let tokens = scene.store().tokens();
    let target_text = |target: Option<TargetPath>| {
        target.map_or_else(String::new, |target| {
            target.display(paths, tokens).to_string()
        })
    };
    let material = |target: Option<TargetPath>| match target {
        Some(TargetPath::Prim(path)) => scene.is_a(path, "Material"),
        _ => false,
    };
    for property in composed.properties() {
        let Some(relationship) = property
            .as_relationship()
            .filter(|_| property.name().starts_with("material:binding"))
        else {
            continue;
        };
        let rel_path = property.path();
        let rel_text = rel_path.display(paths, tokens).to_string();
        let site = || ValidationSite::property(scene, prim, rel_path.property());
        let forwarded = relationship.forwarded_targets();
        match relationship.targets().len() {
            1 if property.name().starts_with("material:binding:collection") => {
                let target = relationship.targets()[0];
                findings.error(
                    site(),
                    "InvalidMaterialCollection",
                    alloc::format!(
                        "Collection-based material binding on <{}> has 1 target <{}>, needs 2: \
                         a collection path and a UsdShadeMaterial path.",
                        path_text(scene, prim),
                        target_text(Some(target))
                    ),
                );
            }
            1 => {
                let bound = match forwarded.as_slice() {
                    [target @ TargetPath::Prim(_)] => Some(*target),
                    _ => None,
                };
                if !material(bound) {
                    findings.error(
                        site(),
                        "InvalidResourcePath",
                        alloc::format!(
                            "Direct material binding <{rel_text}> targets an invalid material \
                             <{}>.",
                            target_text(bound)
                        ),
                    );
                }
            }
            2 => {
                let (bound, collection) = match forwarded.as_slice() {
                    [m @ TargetPath::Prim(_), c @ TargetPath::Property(_)]
                    | [c @ TargetPath::Property(_), m @ TargetPath::Prim(_)] => {
                        (Some(*m), Some(*c))
                    }
                    _ => (None, None),
                };
                if !material(bound) {
                    findings.error(
                        site(),
                        "InvalidResourcePath",
                        alloc::format!(
                            "Collection-based material binding <{rel_text}> targets an invalid \
                             material <{}>.",
                            target_text(bound)
                        ),
                    );
                }
                let applied = match collection {
                    Some(TargetPath::Property(path)) => {
                        crate::collection::collection_name(tokens.resolve(path.property()))
                            .is_some_and(|name| {
                                scene.has_api(path.prim_path(), "CollectionAPI", Some(name))
                            })
                    }
                    _ => false,
                };
                if !applied {
                    findings.error(
                        site(),
                        "InvalidResourcePath",
                        alloc::format!(
                            "Collection-based material binding <{rel_text}> targets an invalid \
                             collection <{}>.",
                            target_text(collection)
                        ),
                    );
                }
            }
            _ => {
                findings.error(
                    site(),
                    "InvalidMaterialCollection",
                    alloc::format!("Invalid number of targets on material binding <{rel_text}>"),
                );
            }
        }
    }
}

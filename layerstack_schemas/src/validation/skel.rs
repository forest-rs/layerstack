// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The validators of OpenUSD's `usdSkelValidators` plugin
//! (`pxr/usdValidation/usdSkelValidators/validators.cpp`).
//!
//! Spec: AOUSD Core §13.3.2 (applied schemas).

use super::*;

/// The prim's path, as a message writes it.
fn path_text(scene: &Scene<'_>, path: PathId) -> String {
    scene.store().paths().display(path, scene.store().tokens())
}

/// `usdSkelValidators:SkelBindingApiAppliedValidator`.
pub(super) const BINDING_API_APPLIED: RuleSpec = RuleSpec {
    name: "SkelBindingApiApplied",
    identifier: "usdSkelValidators:SkelBindingApiAppliedValidator",
    description: "Verify a prim has the SkelBindingAPI applied if it has a UsdSkelBinding \
                  property.",
    keywords: &["UsdSkelValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(binding_api_applied),
    fixers: &[],
};

/// OpenUSD: `_SkelBindingApiAppliedValidator`: a prim without
/// `SkelBindingAPI` that has one of the properties the schema defines
/// (`skel:skeleton`, `primvars:skel:jointIndices`, ...), the first in
/// name order, as `UsdPrim::GetPropertyNames` lists them.
fn binding_api_applied(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if scene.has_api(prim, "SkelBindingAPI", None) {
        return;
    }
    let tokens = scene.store().tokens();
    let Some(definition) = tokens
        .lookup("SkelBindingAPI")
        .and_then(|name| scene.stage().schemas()?.schema_definition(name))
    else {
        return;
    };
    let Some(composed) = scene.prim(prim) else {
        return;
    };
    let found = composed.property_names().into_iter().find(|&name| {
        tokens
            .lookup(name)
            .is_some_and(|name| definition.property(name).is_some())
    });
    if let Some(name) = found {
        findings.error(
            ValidationSite::prim(scene, prim),
            "MissingSkelBindingAPI",
            alloc::format!(
                "Found a UsdSkelBinding property ({name}), but no SkelBindingAPI applied on the \
                 prim <{}>.",
                path_text(scene, prim)
            ),
        );
    }
}

/// `usdSkelValidators:SkelBindingApiValidator`.
pub(super) const BINDING_API: RuleSpec = RuleSpec {
    name: "SkelBindingApi",
    identifier: "usdSkelValidators:SkelBindingApiValidator",
    description: "Verify that a prim with SkelBindingAPI applied, is either of SkelRoot type or \
                  parented by a SkelRoot prim.",
    keywords: &["UsdSkelValidators"],
    schema_types: &["SkelBindingAPI"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(binding_api),
    fixers: &[],
};

/// OpenUSD: `_SkelBindingApiValidator`: the prim, or an ancestor, is typed
/// `SkelRoot` itself (`GetTypeName`, not `IsA`).
fn binding_api(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let skel_root = |path: PathId| {
        scene
            .prim(path)
            .and_then(layerstack::Prim::type_name)
            .is_some_and(|name| name == "SkelRoot")
    };
    let mut current = Some(prim);
    while let Some(path) = current {
        if skel_root(path) {
            return;
        }
        current = scene
            .parent(path)
            .filter(|&parent| Some(parent) != scene.root());
    }
    findings.error(
        ValidationSite::prim(scene, prim),
        "InvalidSkelBindingAPIApply",
        alloc::format!(
            "UsdSkelBindingAPI applied on prim: <{}>, which is not of type SkelRoot or is not \
             rooted at a prim of type SkelRoot, as required by the UsdSkel schema.",
            path_text(scene, prim)
        ),
    );
}

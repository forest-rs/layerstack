// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The validator of OpenUSD's `usdLuxValidators` plugin
//! (`pxr/usdValidation/usdLuxValidators/validators.cpp`).
//!
//! Spec: AOUSD Core §12.4 (connectable containers).

use super::shade::{connectable, connectable_encapsulation, parent, path_text, type_name};
use super::*;

/// `usdLuxValidators:EncapsulationRulesValidator`.
pub(super) const ENCAPSULATION: RuleSpec = RuleSpec {
    name: "LightEncapsulation",
    identifier: "usdLuxValidators:EncapsulationRulesValidator",
    description: "Connectable prims in UsdLux (e.g. Light, LightFilters) can only be nested \
                  inside other Container-like Connectable prims (UsdShadeNodeGraph, UsdLuxLight \
                  or UsdLuxLightFilter).",
    keywords: &["UsdLuxValidators"],
    schema_types: &["LightAPI", "LightFilter"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(encapsulation),
    fixers: &[],
};

/// OpenUSD: `_EncapsulationValidator` of `usdLuxValidators`. A light may
/// sit under another light (a portal under a dome) but under no other
/// connectable prim; a light filter not under a material; and both obey
/// the connectable encapsulation rule shaders do.
fn encapsulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if !connectable(scene, prim) {
        return;
    }
    let Some(parent) = parent(scene, prim) else {
        return;
    };
    let light = scene.has_api(prim, "LightAPI", None);
    if light && connectable(scene, parent) && !scene.has_api(parent, "LightAPI", None) {
        findings.error(
            ValidationSite::prim(scene, prim),
            "LightUnderConnectable",
            alloc::format!(
                "Light {} <{}> cannot have a connectable parent {} <{}>.",
                type_name(scene, prim),
                path_text(scene, prim),
                type_name(scene, parent),
                path_text(scene, parent)
            ),
        );
    }
    if scene.is_a(prim, "LightFilter") && scene.is_a(parent, "Material") {
        // OpenUSD names the error for a filter under a filter, but reports
        // it for a filter under a material.
        findings.error(
            ValidationSite::prim(scene, prim),
            "LightFilterUnderLightFilter",
            alloc::format!(
                "LightFilter <{}> cannot have a parent <{}> that is a UsdShadeMaterial.",
                path_text(scene, prim),
                path_text(scene, parent)
            ),
        );
    }
    connectable_encapsulation(scene, prim, parent, findings);
}

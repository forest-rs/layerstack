// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenUSD's `usdMediaValidators`: authorship records a reader of the
//! composed prim cannot see whole, and `inputs` that do not hold
//! `(name, value)` pairs.
//!
//! Spec: AOUSD Core §12.2.5 (property metadata), §13.3.2 (multiple-apply
//! schemas); OpenUSD `pxr/usdValidation/usdMediaValidators/validators.cpp`.

use super::*;
use crate::usd_media::AuthorshipApi;
use layerstack::{PropertyPath, ResolvedValue, Value};

const KEYWORD: &str = "UsdMediaValidators";

/// `usdMediaValidators:ShadowedOrDuplicateAuthorship`.
pub(super) const AUTHORSHIP_SHADOWING: RuleSpec = RuleSpec {
    name: "AuthorshipShadowing",
    identifier: "usdMediaValidators:ShadowedOrDuplicateAuthorship",
    description: "Warns about authorship records the composed prim can't report: an \
                  application shadowed by a stronger, explicit apiSchemas list, or an \
                  application authored in more than one prim spec, where composition keeps \
                  only the strongest opinion for each field.",
    keywords: &[KEYWORD],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(authorship_shadowing),
    fixers: &[],
};

/// `usdMediaValidators:AuthorshipInputsPaired`.
pub(super) const AUTHORSHIP_INPUTS: RuleSpec = RuleSpec {
    name: "AuthorshipInputs",
    identifier: "usdMediaValidators:AuthorshipInputsPaired",
    description: "inputs on an authorship record must hold (name, value) pairs: its length \
                  must be a multiple of the tuple-length given by its arraySizeConstraint.",
    keywords: &[KEYWORD],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(authorship_inputs),
    fixers: &[],
};

/// A warning per shadowed record ([`AuthorshipApi::shadowed`]), then one
/// per duplicated record ([`AuthorshipApi::duplicates`]), at the prim.
fn authorship_shadowing(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let at = || scene.store().paths().display(prim, scene.store().tokens());
    let applications = crate::authorship::applications(scene, prim);
    for instance in applications.shadowed(scene, prim) {
        findings.warning(
            ValidationSite::prim(scene, prim),
            "ShadowedAuthorshipApplication",
            alloc::format!(
                "AuthorshipAPI:{instance} on <{}> is shadowed by a stronger, explicit apiSchemas \
                 list and is not applied on the composed prim.",
                at()
            ),
        );
    }
    for instance in applications.duplicates() {
        findings.warning(
            ValidationSite::prim(scene, prim),
            "DuplicateAuthorshipApplication",
            alloc::format!(
                "AuthorshipAPI:{instance} on <{}> is applied in more than one prim spec; only the \
                 strongest opinion for each field survives composition.",
                at()
            ),
        );
    }
}

/// An error at each applied record's authored `inputs` whose length is
/// not a multiple of the tuple length its `arraySizeConstraint` gives
/// (its negation; `-2` from the schema). A constraint that gives no
/// positive tuple length, or a value that does not read as `string[]`,
/// is not checked, as OpenUSD skips them.
fn authorship_inputs(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let tokens = scene.store().tokens();
    for record in AuthorshipApi::instances(scene, prim) {
        let name = alloc::format!("authorship:{}:inputs", record.instance());
        let Some(token) = tokens.lookup(&name) else {
            continue;
        };
        let Some(attribute) = scene.attribute(PropertyPath::new(prim, token)) else {
            continue;
        };
        if !record.has_authored_value(&name) {
            continue;
        }
        let constraint = tokens
            .lookup("arraySizeConstraint")
            .and_then(|key| attribute.metadata(key))
            .and_then(|resolved| match resolved.value {
                ResolvedValue::Scalar(Value::Int64(n)) => Some(n),
                ResolvedValue::Scalar(Value::Int(n)) => Some(i64::from(n)),
                _ => None,
            })
            .unwrap_or(0);
        let Some(tuple) = u64::try_from(-i128::from(constraint))
            .ok()
            .filter(|&tuple| tuple > 0)
        else {
            continue;
        };
        let Some(inputs) = record.inputs() else {
            continue;
        };
        let count = inputs.len() as u64;
        if count.is_multiple_of(tuple) {
            continue;
        }
        findings.error(
            ValidationSite::property(scene, prim, token),
            "UnpairedAuthorshipInputs",
            alloc::format!(
                "<{}> has {count} element(s), which is not a multiple of its tuple-length \
                 {tuple}.",
                PropertyPath::new(prim, token).display(scene.store().paths(), tokens)
            ),
        );
    }
}

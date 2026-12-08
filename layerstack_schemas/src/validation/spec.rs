// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The static declaration of a built-in rule and the sink its check writes
//! findings to.
//!
//! A built-in rule is a [`BuiltinRule`] variant, its entry in
//! [`ValidationContext::builtins`], one arm of `BuiltinRule::spec` and a
//! `const` [`RuleSpec`] beside its check, usually in a module of its
//! domain. The scheduler in `rules.rs` reads the spec: it picks the
//! targets from [`Check`], filters prims by `schema_types`, counts the
//! invocations and attaches the rule to every finding.

use super::*;
use crate::SchemaEdit;

/// A built-in rule's declaration and check.
pub(super) struct RuleSpec {
    /// The variant's name (`DefaultPrim`).
    pub(super) name: &'static str,
    /// OpenUSD's validator name, or `layerstack:<name>` for our own.
    pub(super) identifier: &'static str,
    /// OpenUSD's validator `doc`, or ours.
    pub(super) description: &'static str,
    /// Keywords, the plugin's first, as OpenUSD's `plugInfo.json` lists them.
    pub(super) keywords: &'static [&'static str],
    /// Schema names a prim check is limited to; empty for every prim.
    pub(super) schema_types: &'static [&'static str],
    /// Temporal coverage.
    pub(super) time_domain: RuleTimeDomain,
    /// What the rule runs on, with its check.
    pub(super) check: Check,
    /// The fixes OpenUSD offers for the rule's findings.
    pub(super) fixers: &'static [FixerSpec],
}

/// A built-in check and the targets the scheduler runs it on.
pub(super) enum Check {
    /// Once, for [`ValidationScope::Stage`]: an OpenUSD stage validator.
    Stage(fn(&Scene<'_>, &mut Findings<'_>)),
    /// Once per selected prim, or once per schema type of the spec's that
    /// the prim is or has applied: an OpenUSD prim validator.
    Prim(fn(&Scene<'_>, PathId, &mut Findings<'_>)),
    /// Once per layer the stage uses, for [`ValidationScope::Stage`]: an
    /// OpenUSD layer validator.
    #[allow(dead_code, reason = "no built-in rule checks layers yet")]
    Layer(fn(&Scene<'_>, LayerId, &mut Findings<'_>)),
}

impl Check {
    pub(super) fn domain(&self) -> ValidatorDomain {
        match self {
            Self::Stage(_) => ValidatorDomain::Stage,
            Self::Prim(_) => ValidatorDomain::Prim,
            Self::Layer(_) => ValidatorDomain::Layer,
        }
    }
}

/// A fix a built-in rule offers: OpenUSD's `UsdValidationFixer`.
pub(super) struct FixerSpec {
    /// Unique among the rule's fixers (`ApplyMaterialBindingAPI`).
    pub(super) name: &'static str,
    /// What the fix does, in a sentence.
    pub(super) description: &'static str,
    /// The problem code it fixes; `None` for every finding of the rule.
    pub(super) code: Option<&'static str>,
    /// Keywords, as OpenUSD's fixer declares them.
    pub(super) keywords: &'static [&'static str],
    /// Whether the fix applies to the problem on this scene
    /// (`FixerCanApplyFn`); asked before `fix`.
    pub(super) can_fix: fn(&ValidationProblem, &Scene<'_>) -> bool,
    /// Collects the fix's edits (`FixerImplFn`).
    pub(super) fix: fn(&ValidationProblem, &mut SchemaEdit<'_>) -> Result<(), FixError>,
}

impl FixerSpec {
    pub(super) fn metadata(&self) -> FixerMetadata {
        FixerMetadata {
            name: Arc::from(self.name),
            description: Arc::from(self.description),
            code: self.code.map(Arc::from),
            keywords: self.keywords.iter().map(|&k| Arc::from(k)).collect(),
        }
    }
}

/// What the host supplies a run besides the scene, for the checks that
/// need it.
#[derive(Clone, Copy)]
#[allow(dead_code, reason = "no built-in rule reads them yet")]
pub(super) struct RunInputs<'r> {
    /// The shader nodes shaders are checked against.
    #[cfg(feature = "usd-shade")]
    pub(super) shader_nodes: &'r crate::sdr::ShaderNodeRegistry,
    /// The resolver the scene was composed with, to anchor asset paths.
    pub(super) resolver: Option<&'r dyn layerstack::AssetResolver>,
}

/// Where a built-in check writes its findings; the scheduler attaches the
/// rule to each.
pub(super) struct Findings<'r> {
    pub(super) rule: BuiltinRule,
    pub(super) report: &'r mut ValidationReport,
    #[allow(dead_code, reason = "no built-in rule reads them yet")]
    pub(super) inputs: RunInputs<'r>,
}

#[allow(
    dead_code,
    reason = "for rules whose findings are a code and a message; no current rule's are"
)]
impl Findings<'_> {
    /// The run's requested times, sorted and deduplicated.
    pub(super) fn times(&self) -> &[Time] {
        &self.report.times
    }

    /// The run's work counters.
    pub(super) fn work(&mut self) -> &mut ValidationWork {
        &mut self.report.work
    }

    /// Records a typed finding; returns it to add related sites.
    pub(super) fn push(
        &mut self,
        severity: Severity,
        site: ValidationSite,
        time: Option<Time>,
        kind: ValidationProblemKind,
    ) -> &mut ValidationProblem {
        self.report.problems.push(ValidationProblem {
            rule: ValidatorId::Builtin(self.rule),
            severity,
            site,
            related: Vec::new(),
            time,
            kind,
        });
        self.report.problems.last_mut().expect("just pushed")
    }

    /// Records an error described by its code (OpenUSD's error name) and
    /// message ([`ValidationProblemKind::Finding`]).
    pub(super) fn error(
        &mut self,
        site: ValidationSite,
        code: &str,
        message: impl Into<Arc<str>>,
    ) -> &mut ValidationProblem {
        self.finding(Severity::Error, site, code, message)
    }

    /// Records a warning described by its code and message.
    pub(super) fn warning(
        &mut self,
        site: ValidationSite,
        code: &str,
        message: impl Into<Arc<str>>,
    ) -> &mut ValidationProblem {
        self.finding(Severity::Warning, site, code, message)
    }

    /// Records a finding of `severity` described by its code and message.
    pub(super) fn finding(
        &mut self,
        severity: Severity,
        site: ValidationSite,
        code: &str,
        message: impl Into<Arc<str>>,
    ) -> &mut ValidationProblem {
        self.push(
            severity,
            site,
            None,
            ValidationProblemKind::Finding {
                code: Arc::from(code),
                message: message.into(),
                details: None,
            },
        )
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use crate::SchemaEdit;
use layerstack::Value;

/// Stable identity of a selected check. Built-ins retain their typed identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValidatorId {
    /// A compiled built-in rule.
    Builtin(BuiltinRule),
    /// A caller-registered namespaced identifier, such as `studio:prim-names`.
    Custom(Arc<str>),
}
impl ValidatorId {
    /// The validator's identifier: [`BuiltinRule::identifier`], or the
    /// custom validator's ID.
    #[must_use]
    pub fn identifier(&self) -> &str {
        match self {
            Self::Builtin(rule) => rule.identifier(),
            Self::Custom(id) => id,
        }
    }
}
/// What a validator runs on: OpenUSD's layer, stage and prim validators
/// (`UsdValidateLayerTaskFn`, `UsdValidateStageTaskFn`,
/// `UsdValidatePrimTaskFn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidatorDomain {
    /// Once, only for stage scope.
    Stage,
    /// Once per selected prim of its schema types, in canonical namespace
    /// order.
    Prim,
    /// Once per layer the stage uses, in layer ID order, only for stage
    /// scope.
    Layer,
}
/// A validator's declaration: OpenUSD's `UsdValidationValidatorMetadata`.
/// A context freezes a custom validator's when it registers it.
///
/// Build it as a struct literal that names the fields it sets and takes
/// the rest from [`ValidatorMetadata::new`]:
///
/// ```
/// # extern crate alloc;
/// use alloc::sync::Arc;
/// use layerstack_schemas::validation::{ValidatorDomain, ValidatorMetadata};
/// let metadata = ValidatorMetadata {
///     schema_types: vec![Arc::from("Mesh")],
///     ..ValidatorMetadata::new("studio:MeshNames", "Meshes are named for their part.", ValidatorDomain::Prim)
/// };
/// assert!(metadata.keywords.is_empty());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatorMetadata {
    /// Stable `namespace:name` identifier. Both parts must be nonempty and the
    /// identifier must contain no whitespace. IDs are unique within a context.
    pub id: Arc<str>,
    /// Human-readable purpose; consumers identify rules by `id`.
    pub description: Arc<str>,
    /// Keywords to select validators by, as OpenUSD's `keywords`.
    pub keywords: Vec<Arc<str>>,
    /// Schema names a prim validator is limited to (`Mesh`,
    /// `MaterialBindingAPI`): it runs on a prim that is one of them or has
    /// one applied, as OpenUSD's `schemaTypes` limit it, once for each that
    /// matches. Empty for every prim. These are schema identifiers, as
    /// [`Scene::is_a`] takes them, where OpenUSD's `plugInfo.json` names
    /// C++ classes (`UsdGeomBoundable` is `Boundable` here); a name the
    /// stage's schema registry does not know is reported as
    /// [`ExecutionFailure::UnknownSchemaType`].
    pub schema_types: Vec<Arc<str>>,
    /// Whether the scheduler supplies stage, prim or layer targets.
    pub domain: ValidatorDomain,
    /// Declared temporal coverage. This does not cause repeated invocations:
    /// the callback receives the complete canonical requested-time slice once.
    pub time_domain: RuleTimeDomain,
    /// The fixes the validator offers ([`Validator::fix`]).
    pub fixers: Vec<FixerMetadata>,
}
impl ValidatorMetadata {
    /// A structural validator of `domain`, without keywords, schema types
    /// or fixers.
    #[must_use]
    pub fn new(id: &str, description: &str, domain: ValidatorDomain) -> Self {
        Self {
            id: Arc::from(id),
            description: Arc::from(description),
            keywords: Vec::new(),
            schema_types: Vec::new(),
            domain,
            time_domain: RuleTimeDomain::Structural,
            fixers: Vec::new(),
        }
    }
}
/// One scheduler-selected target, independent of any validator's payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidatorTarget {
    /// The composed stage and root-layer metadata.
    Stage,
    /// One selected composed prim.
    Prim(PathId),
    /// One layer the stage uses.
    Layer(LayerId),
}
/// One custom violated invariant. The producing ID is attached by the context.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct CustomValidationProblem {
    /// How serious the finding is.
    pub severity: Severity,
    /// Exact composed location and authored source, when the rule knows it.
    /// Path and token IDs must belong to the supplied scene.
    pub site: ValidationSite,
    /// Further sites the finding involves ([`ValidationProblem::related`]).
    pub related: Vec<ValidationSite>,
    /// Value-sample time; `None` for structural findings. Numeric times must be finite.
    pub time: Option<Time>,
    /// Stable domain-specific diagnostic code.
    pub code: Arc<str>,
    /// Human-readable explanation of the violation.
    pub message: Arc<str>,
    /// Optional structured USD-value payload, interpreted by the rule's consumer.
    /// This payload is not an erased Rust domain enum.
    pub details: Option<Value>,
}
impl CustomValidationProblem {
    /// A structural finding of `severity` at `site`, without related
    /// sites, time or details.
    #[must_use]
    pub fn new(severity: Severity, site: ValidationSite, code: &str, message: &str) -> Self {
        Self {
            severity,
            site,
            related: Vec::new(),
            time: None,
            code: Arc::from(code),
            message: Arc::from(message),
            details: None,
        }
    }
}
/// A check could not complete; this is distinct from a violated scene invariant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidatorFailure {
    /// Stable execution-failure code defined by the validator.
    pub code: Arc<str>,
    /// Explanation of why the check could not complete.
    pub message: Arc<str>,
}
impl ValidatorFailure {
    /// A failure with its code and explanation.
    #[must_use]
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: Arc::from(code),
            message: Arc::from(message),
        }
    }
}
/// An execution failure with its scheduled rule and target.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidationExecutionFailure {
    /// Producing validator, assigned by the context.
    pub rule: ValidatorId,
    /// Target on which the callback failed.
    pub target: ValidatorTarget,
    /// Why the check did not complete.
    pub failure: ExecutionFailure,
}
/// Why a validator's check did not complete
/// ([`ValidationExecutionFailure::failure`]): the validator said so, or
/// the context refused what it returned. The validator's codes are its
/// own; the context's refusals are variants, so the two never share a
/// code space.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutionFailure {
    /// The validator returned this failure.
    Validator(ValidatorFailure),
    /// The validator reported a finding at a time that is not finite; the
    /// invocation's findings are discarded.
    NonFiniteTime,
    /// A prim validator's schema type names no schema the stage's registry
    /// knows, so it could never run; it runs on no prim.
    UnknownSchemaType(Arc<str>),
}
/// Caller-owned domain checks, registered explicitly into a validation context.
///
/// The context owns namespace/time scheduling and report assembly. Implementors
/// own their checks and source attribution. Each callback runs synchronously
/// once per selected target with sorted, deduplicated requested times. Structural
/// checks may ignore those times; `AuthoredTimes` checks enumerate their own
/// authored samples and report the actual failure times. Implementations must
/// produce deterministic results for identical scene/target/time inputs, without
/// editing the scene. Metadata is read only at registration and retained by the
/// context, even if subsequent calls to `metadata` would differ.
///
/// Nonfinite diagnostic times are rejected as execution failures; findings from
/// that invocation are discarded before report sorting.
///
/// Return `Err` when execution cannot complete. Any findings appended by that
/// invocation are discarded, its failure is recorded, and other checks continue.
/// A validator is `Send + Sync`, as [`crate::extent::ExtentProvider`] is, so a
/// registry of them can be shared with threads and a later release can
/// run checks in parallel; the pipeline runs them in order today.
pub trait Validator: Send + Sync {
    /// Declares stable identity, target domain and temporal coverage.
    fn metadata(&self) -> ValidatorMetadata;
    /// Checks one scheduled target, appending domain-specific violations.
    fn validate(
        &self,
        scene: &Scene<'_>,
        target: ValidatorTarget,
        times: &[Time],
        output: &mut Vec<CustomValidationProblem>,
    ) -> Result<(), ValidatorFailure>;
    /// Whether the declared `fixer` applies to `problem`, one of this
    /// validator's findings of the fixer's code, on `scene` (OpenUSD's
    /// `FixerCanApplyFn`). The default offers none.
    fn can_fix(
        &self,
        fixer: &FixerMetadata,
        problem: &ValidationProblem,
        scene: &Scene<'_>,
    ) -> bool {
        let _ = (fixer, problem, scene);
        false
    }
    /// Collects the declared `fixer`'s edits for `problem` into `edit`
    /// (OpenUSD's `FixerImplFn`), after [`Self::can_fix`] said it applies.
    /// Collect nothing on error.
    ///
    /// # Errors
    ///
    /// Why the fix collected nothing. The default collects nothing and
    /// reports [`FixError::NotApplicable`].
    fn fix(
        &self,
        fixer: &FixerMetadata,
        problem: &ValidationProblem,
        edit: &mut SchemaEdit<'_>,
    ) -> Result<(), FixError> {
        let _ = (fixer, problem, edit);
        Err(FixError::NotApplicable)
    }
}
/// Invalid registration leaves the context unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidatorRegistrationError {
    /// Empty ID, missing namespace/name, or whitespace in an ID.
    InvalidId(Arc<str>),
    /// A built-in rule or another custom validator already has this ID;
    /// OpenUSD's registry keeps one validator per name.
    DuplicateId(Arc<str>),
    /// Two of the validator's fixers have this name; OpenUSD requires a
    /// fixer's name to be unique among its validator's.
    DuplicateFixer(Arc<str>),
}
impl core::fmt::Display for ValidatorRegistrationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidId(id) => write!(
                f,
                "invalid validator registration: the ID `{id}` is not a namespace and a name \
                 without whitespace"
            ),
            Self::DuplicateId(id) => write!(
                f,
                "invalid validator registration: another validator has the ID `{id}`"
            ),
            Self::DuplicateFixer(name) => write!(
                f,
                "invalid validator registration: two of its fixers are named `{name}`"
            ),
        }
    }
}
impl core::error::Error for ValidatorRegistrationError {}
#[derive(Clone)]
pub(super) struct RegisteredValidator {
    pub(super) metadata: ValidatorMetadata,
    pub(super) validator: Arc<dyn Validator>,
}
impl core::fmt::Debug for RegisteredValidator {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.metadata.fmt(f)
    }
}
impl ValidationContext {
    /// Registers a caller-owned validator, freezing its metadata. IDs must be
    /// `namespace:name` and unique among built-in rules (selected or not)
    /// and custom validators; failure leaves existing registration intact.
    /// Registration order does not affect execution or report order. Cloned
    /// contexts share implementations through `Arc` but retain independent sets.
    pub fn add_validator(
        &mut self,
        validator: Arc<dyn Validator>,
    ) -> Result<(), ValidatorRegistrationError> {
        let metadata = validator.metadata();
        if metadata.id.split_once(':').is_none_or(|(namespace, name)| {
            namespace.is_empty() || name.is_empty() || metadata.id.chars().any(char::is_whitespace)
        }) {
            return Err(ValidatorRegistrationError::InvalidId(metadata.id));
        }
        for (at, fixer) in metadata.fixers.iter().enumerate() {
            if metadata.fixers[..at].iter().any(|f| f.name == fixer.name) {
                return Err(ValidatorRegistrationError::DuplicateFixer(
                    fixer.name.clone(),
                ));
            }
        }
        if Self::builtins()
            .iter()
            .any(|rule| rule.identifier() == &*metadata.id)
        {
            return Err(ValidatorRegistrationError::DuplicateId(metadata.id));
        }
        let at = match self
            .custom
            .binary_search_by(|v| v.metadata.id.cmp(&metadata.id))
        {
            Ok(_) => return Err(ValidatorRegistrationError::DuplicateId(metadata.id)),
            Err(at) => at,
        };
        self.custom.insert(
            at,
            RegisteredValidator {
                metadata,
                validator,
            },
        );
        Ok(())
    }
    /// Frozen custom declarations, in canonical ID/execution order. Built-in
    /// declarations remain discoverable through `builtins` and `rules`.
    pub fn registered_validators(&self) -> impl ExactSizeIterator<Item = &ValidatorMetadata> {
        self.custom.iter().map(|v| &v.metadata)
    }
}
pub(super) fn run(
    registered: &RegisteredValidator,
    scene: &Scene<'_>,
    target: ValidatorTarget,
    out: &mut ValidationReport,
) {
    out.work.rule_invocations += 1;
    out.work.custom_invocations += 1;
    let rule = ValidatorId::Custom(registered.metadata.id.clone());
    let mut findings = Vec::new();
    if let Err(failure) = registered
        .validator
        .validate(scene, target, &out.times, &mut findings)
    {
        out.failures.push(ValidationExecutionFailure {
            rule,
            target,
            failure: ExecutionFailure::Validator(failure),
        });
        return;
    }
    if findings
        .iter()
        .any(|p| matches!(p.time, Some(Time::At { code, .. }) if !code.is_finite()))
    {
        out.failures.push(ValidationExecutionFailure {
            rule,
            target,
            failure: ExecutionFailure::NonFiniteTime,
        });
        return;
    }
    out.problems
        .extend(findings.into_iter().map(|finding| ValidationProblem {
            rule: rule.clone(),
            severity: finding.severity,
            site: finding.site,
            spec_context: None,
            related: finding.related,
            time: finding.time,
            kind: ValidationProblemKind::Finding {
                code: finding.code,
                message: finding.message,
                details: finding.details,
            },
        }));
}

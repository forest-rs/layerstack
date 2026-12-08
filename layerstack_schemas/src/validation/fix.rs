// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Fixes for validation problems: OpenUSD's `UsdValidationFixer`
//! (`pxr/usdValidation/usdValidation/fixer.h`).
//!
//! A validator declares its fixers in its metadata; a fixer names the
//! problem code it fixes, or none for every finding of its validator. A
//! run never applies one. A caller lists a problem's fixers
//! ([`ValidationContext::fixers`]), asks whether one applies to the scene
//! ([`ValidationContext::can_fix`], OpenUSD's `CanApplyFix`) and collects
//! its edits into a [`SchemaEdit`] through the edit target of its choice
//! ([`ValidationContext::fix`], `ApplyFix`); nothing changes until the
//! caller applies the finished transaction.

use super::*;
use crate::{ApplySchemaError, SchemaEdit};

/// A fix a validator offers, as its metadata declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixerMetadata {
    /// Unique among its validator's fixers (`ApplyMaterialBindingAPI`).
    pub name: Arc<str>,
    /// What the fix does, in a sentence.
    pub description: Arc<str>,
    /// The problem code it fixes ([`ValidationProblem::code`]); `None`
    /// when it applies to every finding of its validator.
    pub code: Option<Arc<str>>,
    /// Keywords, as OpenUSD's fixers carry them (a department, a show).
    pub keywords: Vec<Arc<str>>,
}

impl FixerMetadata {
    /// A fixer for findings of `code`, or every finding of its validator
    /// with `None`, without keywords.
    #[must_use]
    pub fn new(name: &str, description: &str, code: Option<&str>) -> Self {
        Self {
            name: Arc::from(name),
            description: Arc::from(description),
            code: code.map(Arc::from),
            keywords: Vec::new(),
        }
    }

    /// Whether the fixer is declared for `problem`'s code.
    #[must_use]
    pub fn fixes(&self, problem: &ValidationProblem) -> bool {
        self.code
            .as_deref()
            .is_none_or(|code| code == problem.code())
    }
}

/// Why a fix collected no edits. Nothing is collected.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixError {
    /// The context has no validator that produced the problem, or the
    /// validator has no fixer of this name for the problem's code.
    UnknownFixer(Arc<str>),
    /// The fixer does not apply to this problem on this scene (OpenUSD's
    /// `CanApplyFix` is false): its site is gone, or the fix is not
    /// allowed there.
    NotApplicable,
    /// The fix applies a schema the edit could not apply.
    ApplySchema(ApplySchemaError),
    /// A custom validator's fixer failed for its own reason.
    Fixer(ValidatorFailure),
}

impl From<ApplySchemaError> for FixError {
    fn from(error: ApplySchemaError) -> Self {
        Self::ApplySchema(error)
    }
}

impl FixError {
    /// The error in words, paths written with `store`, the store the stage
    /// was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}

impl Describe for FixError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("cannot fix the problem: ")?;
        match self {
            Self::UnknownFixer(name) => write!(
                f,
                "its validator offers no fixer `{name}` for it in this context"
            ),
            Self::NotApplicable => f.write_str("the fixer does not apply to it on this scene"),
            Self::ApplySchema(error) => error.describe(f, names),
            Self::Fixer(failure) => write!(f, "{}: {}", failure.code, failure.message),
        }
    }
}

impl core::fmt::Display for FixError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}

impl core::error::Error for FixError {}

/// A fixer the context can run: a built-in rule's, or a custom validator's.
enum Fixer<'a> {
    Builtin(&'static FixerSpec),
    Custom(&'a dyn Validator, &'a FixerMetadata),
}

impl ValidationContext {
    /// The fixers `problem`'s validator offers for its code, in declaration
    /// order; none when the validator is not in this context.
    pub fn fixers(&self, problem: &ValidationProblem) -> Vec<FixerMetadata> {
        match &problem.rule {
            ValidatorId::Builtin(rule) if self.rules.contains(rule) => rule
                .spec()
                .fixers
                .iter()
                .map(FixerSpec::metadata)
                .filter(|fixer| fixer.fixes(problem))
                .collect(),
            ValidatorId::Builtin(_) => Vec::new(),
            ValidatorId::Custom(id) => self
                .registered(id)
                .map(|registered| {
                    let fixers = registered.metadata.fixers.iter();
                    fixers.filter(|f| f.fixes(problem)).cloned().collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Whether the fixer `name` applies to `problem` on `scene`: OpenUSD's
    /// `UsdValidationFixer::CanApplyFix`. False for a fixer the problem's
    /// validator does not offer for it.
    #[must_use]
    pub fn can_fix(&self, problem: &ValidationProblem, name: &str, scene: &Scene<'_>) -> bool {
        match self.fixer(problem, name) {
            Some(Fixer::Builtin(spec)) => (spec.can_fix)(problem, scene),
            Some(Fixer::Custom(validator, fixer)) => validator.can_fix(fixer, problem, scene),
            None => false,
        }
    }

    /// Collects the fixer `name`'s edits for `problem` into `edit`, through
    /// its edit target, after [`Self::can_fix`] on the scene `edit` edits:
    /// OpenUSD's `UsdValidationFixer::ApplyFix` on an edit target. Nothing
    /// changes until the caller applies the finished transaction.
    ///
    /// OpenUSD's `ApplyFix` also saves the edit target's layer, and its
    /// `ApplyMaterialBindingAPI` authors through the stage's current edit
    /// target whatever target it is given; here every fix authors through
    /// `edit`'s target, and saving is the caller's.
    ///
    /// # Errors
    ///
    /// [`FixError::UnknownFixer`] when the problem's validator offers no
    /// fixer `name` for it here, [`FixError::NotApplicable`] when
    /// [`Self::can_fix`] is false, else why the fix collected nothing.
    pub fn fix(
        &self,
        problem: &ValidationProblem,
        name: &str,
        edit: &mut SchemaEdit<'_>,
    ) -> Result<(), FixError> {
        match self.fixer(problem, name) {
            None => Err(FixError::UnknownFixer(Arc::from(name))),
            Some(Fixer::Builtin(spec)) if (spec.can_fix)(problem, &edit.scene()) => {
                (spec.fix)(problem, edit)
            }
            Some(Fixer::Custom(validator, fixer))
                if validator.can_fix(fixer, problem, &edit.scene()) =>
            {
                validator.fix(fixer, problem, edit)
            }
            Some(_) => Err(FixError::NotApplicable),
        }
    }

    fn fixer(&self, problem: &ValidationProblem, name: &str) -> Option<Fixer<'_>> {
        match &problem.rule {
            ValidatorId::Builtin(rule) if self.rules.contains(rule) => rule
                .spec()
                .fixers
                .iter()
                .find(|spec| {
                    spec.name == name && spec.code.is_none_or(|code| code == problem.code())
                })
                .map(Fixer::Builtin),
            ValidatorId::Builtin(_) => None,
            ValidatorId::Custom(id) => {
                let registered = self.registered(id)?;
                let fixer = registered
                    .metadata
                    .fixers
                    .iter()
                    .find(|fixer| &*fixer.name == name && fixer.fixes(problem))?;
                Some(Fixer::Custom(&*registered.validator, fixer))
            }
        }
    }

    fn registered(&self, id: &str) -> Option<&custom::RegisteredValidator> {
        self.custom
            .binary_search_by(|v| (*v.metadata.id).cmp(id))
            .ok()
            .map(|at| &self.custom[at])
    }
}

/// `ApplyMaterialBindingAPI`, the fixer of
/// `usdShadeValidators:MaterialBindingApiAppliedValidator`
/// (`pxr/usdValidation/usdShadeValidators/validators.cpp`): applies
/// `MaterialBindingAPI` to the prim the problem's one site names, when
/// the schema may be applied to it (`UsdShadeMaterialBindingAPI::CanApply`).
#[cfg(feature = "usd-shade")]
pub(super) const APPLY_MATERIAL_BINDING_API: FixerSpec = FixerSpec {
    name: "ApplyMaterialBindingAPI",
    description: "Applies the MaterialBindingAPI to the prim.",
    code: Some("MissingMaterialBindingAPI"),
    keywords: &[],
    can_fix: |problem, scene| {
        problem.related.is_empty()
            && problem.site.property.is_none()
            && problem.site.prim.is_some_and(|prim| {
                scene
                    .view()
                    .prim(prim)
                    .is_some_and(|prim| prim.can_apply("MaterialBindingAPI", None).is_ok())
            })
    },
    fix: |problem, edit| {
        let prim = problem.site.prim.ok_or(FixError::NotApplicable)?;
        edit.apply_api(prim, "MaterialBindingAPI", None)?;
        Ok(())
    },
};

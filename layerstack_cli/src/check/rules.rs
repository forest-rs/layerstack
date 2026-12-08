// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{Arguments, QueryError, Record};
use layerstack_io::validation::PackageRule;
use layerstack_schemas::validation::{
    BuiltinRule, RuleTimeDomain, ValidationContext, ValidatorDomain,
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Rule {
    Assets,
    Scene(BuiltinRule),
    Package(PackageRule),
}

impl Rule {
    fn catalog() -> impl Iterator<Item = Self> {
        std::iter::once(Self::Assets)
            .chain(
                ValidationContext::builtins()
                    .iter()
                    .copied()
                    .map(Self::Scene),
            )
            .chain(PackageRule::ALL.into_iter().map(Self::Package))
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Assets => "Assets",
            Self::Scene(rule) => rule.name(),
            Self::Package(rule) => rule.name(),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Assets => "layerstack:Assets",
            Self::Scene(rule) => rule.identifier(),
            Self::Package(rule) => rule.identifier(),
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Assets => &["LayerstackValidators"],
            Self::Scene(rule) => rule.keywords(),
            Self::Package(rule) => rule.keywords(),
        }
    }

    fn default(self) -> bool {
        matches!(
            self,
            Self::Assets | Self::Scene(BuiltinRule::CompositionErrors | BuiltinRule::MeshTopology)
        )
    }

    pub(super) fn prim_scope(self) -> bool {
        matches!(self, Self::Scene(rule) if rule.domain() == ValidatorDomain::Prim)
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        Self::catalog().find(|rule| rule.name() == name || rule.id() == name)
    }

    fn records(self) -> impl Iterator<Item = Record> {
        let (description, domain, time, schemas, fixers) = match self {
            Self::Scene(rule) => (
                rule.description(),
                domain_name(rule.domain()),
                time_domain(rule),
                rule.schema_types(),
                rule.metadata().fixers,
            ),
            Self::Package(rule) => (
                rule.description(),
                "stage",
                "structural",
                &[][..],
                Vec::new(),
            ),
            Self::Assets => (
                "Find missing or unchecked authored asset uses in loaded layers and their variants.",
                "stage",
                "structural",
                &[][..],
                Vec::new(),
            ),
        };
        let record = Record {
            kind: "rule",
            fields: vec![
                ("name", self.name().into()),
                ("timeDomain", time.into()),
                ("default", self.default().to_string()),
                ("identifier", self.id().into()),
                ("domain", domain.into()),
                ("keywords", self.keywords().join(",")),
                ("schemaTypes", schemas.join(",")),
                ("description", description.into()),
            ],
        };
        std::iter::once(record).chain(fixers.into_iter().map(move |fixer| {
            let mut fields = vec![
                ("validator", self.id().into()),
                ("name", fixer.name.to_string()),
                ("description", fixer.description.to_string()),
            ];
            if let Some(code) = fixer.code {
                fields.push(("code", code.to_string()));
            }
            Record {
                kind: "fixer",
                fields,
            }
        }))
    }
}

pub(super) fn select(args: &Arguments, list: bool) -> Result<Vec<Rule>, QueryError> {
    let mut selected = BTreeSet::new();
    for (flag, value) in &args.options {
        match flag.as_str() {
            "--rule" => {
                let rule = Rule::named(value).ok_or_else(|| {
                    QueryError("unknown_rule", format!("{value}: see 'check --list-rules'"))
                })?;
                selected.insert(rule);
            }
            "--keyword" => {
                let mut rules = Rule::catalog()
                    .filter(|rule| rule.keywords().contains(&value.as_str()))
                    .peekable();
                if rules.peek().is_none() {
                    return Err(QueryError(
                        "unknown_keyword",
                        format!("{value}: see 'check --list-rules'"),
                    ));
                }
                selected.extend(rules);
            }
            _ => {}
        }
    }
    if args.switch("--all") && !selected.is_empty() {
        return Err(QueryError(
            "usage",
            "--all cannot be combined with --rule or --keyword".into(),
        ));
    }
    let scoped = args.options.iter().any(|(flag, _)| flag == "--prim");
    if selected.is_empty() {
        selected.extend(Rule::catalog().filter(|rule| {
            (list || args.switch("--all") || rule.default()) && (!scoped || rule.prim_scope())
        }));
    } else if scoped && let Some(rule) = selected.iter().find(|rule| !rule.prim_scope()) {
        return Err(QueryError(
            "invalid_scope",
            format!("{} requires stage scope", rule.name()),
        ));
    }
    Ok(selected.into_iter().collect())
}

pub(super) fn catalog(args: &Arguments) -> Result<Vec<Record>, QueryError> {
    if !args.positional.is_empty()
        || args
            .options
            .iter()
            .any(|(flag, _)| !matches!(flag.as_str(), "--rule" | "--keyword"))
        || args.switches.iter().any(|flag| flag != "--list-rules")
    {
        return Err(QueryError(
            "usage",
            "--list-rules accepts only --rule, --keyword and --json".into(),
        ));
    }
    Ok(select(args, true)?
        .into_iter()
        .flat_map(Rule::records)
        .collect())
}

fn domain_name(domain: ValidatorDomain) -> &'static str {
    match domain {
        ValidatorDomain::Prim => "prim",
        ValidatorDomain::Layer => "layer",
        ValidatorDomain::Stage => "stage",
        _ => "unknown",
    }
}

pub(super) fn time_domain(rule: BuiltinRule) -> &'static str {
    match rule.time_domain() {
        RuleTimeDomain::Structural => "structural",
        RuleTimeDomain::RequestedTimes => "requestedTimes",
        RuleTimeDomain::AllSubsetSamples => "allSubsetSamples",
        RuleTimeDomain::AuthoredTimes => "authoredTimes",
        _ => "unknown",
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
#[cfg(feature = "usd-geom")]
use alloc::collections::BTreeSet;
use alloc::vec;
use layerstack::sort;
use layerstack::{Path, PropertyKind, PropertyPath, PropertyType, Value};

fn time_order(a: &Time, b: &Time) -> core::cmp::Ordering {
    match (a, b) {
        (Time::Default, Time::Default) => core::cmp::Ordering::Equal,
        (Time::Default, _) => core::cmp::Ordering::Less,
        (_, Time::Default) => core::cmp::Ordering::Greater,
        (
            Time::At {
                code: a,
                interpolation: ia,
            },
            Time::At {
                code: b,
                interpolation: ib,
            },
        ) => a
            .partial_cmp(b)
            .expect("finite times")
            .then_with(|| (*ia as u8).cmp(&(*ib as u8))),
    }
}
/// The prims a stage run visits: OpenUSD's `UsdValidationContext::Validate`
/// traverses `UsdTraverseInstanceProxies(UsdPrimDefaultPredicate)`.
///
/// Spec: AOUSD Core §11.3 (active, loaded), §11.5 (defined, abstract),
/// §11.3.3 (instance proxies).
const PRIMS: layerstack::PrimPredicate = layerstack::PrimPredicate {
    traverse_instance_proxies: true,
    ..layerstack::PrimPredicate::DEFAULT
};
/// OpenUSD's `_ShouldRunSchemaTypeValidator` dispatches a check once
/// for each matching type or exact applied name, including repeat matches.
/// Resolve names once per validator and preserve prim-major dispatch order.
fn for_each_prim(
    scene: &Scene<'_>,
    prims: &[PathId],
    names: &[impl AsRef<str>],
    schemas: &mut Vec<(TokenId, bool)>,
    mut run: impl FnMut(PathId),
) {
    if names.is_empty() {
        prims.iter().copied().for_each(run);
        return;
    }
    let tokens = scene.store().tokens();
    schemas.clear();
    schemas.extend(names.iter().filter_map(|name| {
        let name = name.as_ref();
        let id = tokens.lookup(name)?;
        // Token lookup stops at NUL. Applied names must match in full.
        Some((id, tokens.resolve(id) == name))
    }));
    if schemas.is_empty() {
        return;
    }
    for &prim in prims {
        let Some(definition) = scene.definition(prim) else {
            continue;
        };
        for &(id, exact) in schemas.iter() {
            if definition.is_a(id)
                || (exact
                    && definition
                        .applied_schemas()
                        .iter()
                        .any(|api| api.name == id))
            {
                run(prim);
            }
        }
    }
}
pub(super) fn validate(
    rules: &[BuiltinRule],
    custom: &[custom::RegisteredValidator],
    inputs: spec::RunInputs<'_>,
    scene: &Scene<'_>,
    scope: ValidationScope,
    times: &[Time],
) -> Result<ValidationReport, ValidationError> {
    if times.is_empty()
        || times
            .iter()
            .any(|t| matches!(t,Time::At{code,..} if !code.is_finite()))
    {
        return Err(ValidationError::InvalidTimes);
    }
    let stage = scene.stage();
    let paths = scene.store().paths();
    let tokens = scene.store().tokens();
    let root = paths.lookup(&Path::root());
    let scope_root = match scope {
        ValidationScope::Stage => root,
        ValidationScope::Prim(p) | ValidationScope::Subtree(p) => {
            if scene.prim(p).is_none() {
                return Err(ValidationError::MissingScopePrim(p));
            }
            Some(p)
        }
    };
    // Gather prims and layers only when a selected validator visits them.
    let visits = |domain: ValidatorDomain| {
        rules.iter().any(|rule| rule.domain() == domain)
            || custom.iter().any(|v| v.metadata.domain == domain)
    };
    let mut prims: Vec<_> = match (scope, scope_root) {
        _ if !visits(ValidatorDomain::Prim) => Vec::new(),
        (ValidationScope::Prim(p), _) => vec![p],
        (_, Some(p)) => stage
            .prim_range(p, scene.store(), PRIMS)
            .filter(|p| Some(*p) != root && scene.prim(*p).is_some())
            .collect(),
        _ => Vec::new(),
    };
    sort::sort_by(&mut prims, |a, b| {
        paths.resolve(*a).cmp_with_tokens(paths.resolve(*b), tokens)
    });
    prims.dedup();
    // Clip layers too: OpenUSD's `GetUsedLayers()` includes them by default.
    let layers: Vec<LayerId> = if scope == ValidationScope::Stage && visits(ValidatorDomain::Layer)
    {
        stage.used_layers(true).into_iter().collect()
    } else {
        Vec::new()
    };
    let mut times = times.to_vec();
    sort::sort_by(&mut times, time_order);
    times.dedup();
    let mut out = ValidationReport {
        rules: rules
            .iter()
            .copied()
            .map(ValidatorId::Builtin)
            .chain(
                custom
                    .iter()
                    .map(|v| ValidatorId::Custom(v.metadata.id.clone())),
            )
            .collect(),
        scope,
        times,
        problems: Vec::new(),
        failures: Vec::new(),
        work: ValidationWork {
            prims: prims.len(),
            ..Default::default()
        },
    };
    let mut schemas = Vec::new();
    for &rule in rules {
        let spec = rule.spec();
        let mut findings = Findings {
            rule,
            report: &mut out,
            inputs,
        };
        match spec.check {
            Check::Stage(check) => {
                if scope == ValidationScope::Stage {
                    findings.work().rule_invocations += 1;
                    check(scene, &mut findings);
                }
            }
            Check::Prim(check) => {
                for_each_prim(scene, &prims, spec.schema_types, &mut schemas, |prim| {
                    findings.work().rule_invocations += 1;
                    check(scene, prim, &mut findings);
                });
            }
            Check::Layer(check) => {
                for &layer in &layers {
                    findings.work().rule_invocations += 1;
                    check(scene, layer, &mut findings);
                }
            }
        }
    }
    for registered in custom {
        match registered.metadata.domain {
            ValidatorDomain::Stage if scope == ValidationScope::Stage => {
                custom::run(registered, scene, ValidatorTarget::Stage, &mut out);
            }
            ValidatorDomain::Prim => {
                let schema_types = &registered.metadata.schema_types;
                if let Some(registry) = stage.schemas()
                    && let Some(unknown) = schema_types.iter().find(|name| {
                        tokens
                            .lookup(name)
                            .and_then(|name| registry.schema(name))
                            .is_none()
                    })
                {
                    out.failures.push(ValidationExecutionFailure {
                        rule: ValidatorId::Custom(registered.metadata.id.clone()),
                        target: ValidatorTarget::Stage,
                        failure: ExecutionFailure::UnknownSchemaType(unknown.clone()),
                    });
                    continue;
                }
                for_each_prim(scene, &prims, schema_types, &mut schemas, |prim| {
                    custom::run(registered, scene, ValidatorTarget::Prim(prim), &mut out);
                });
            }
            ValidatorDomain::Layer => {
                for &layer in &layers {
                    custom::run(registered, scene, ValidatorTarget::Layer(layer), &mut out);
                }
            }
            ValidatorDomain::Stage => {}
        }
    }
    // The sort is stable: findings a rule emits at one site, time and
    // source with one code keep the order the rule emitted them in.
    sort::sort_by(&mut out.problems, |a, b| {
        a.rule
            .cmp(&b.rule)
            .then_with(|| match (a.site.prim, b.site.prim) {
                (Some(a), Some(b)) => paths.resolve(a).cmp_with_tokens(paths.resolve(b), tokens),
                (a, b) => a.cmp(&b),
            })
            .then_with(|| {
                a.site
                    .property
                    .map(|p| tokens.resolve(p))
                    .cmp(&b.site.property.map(|p| tokens.resolve(p)))
            })
            .then_with(|| match (&a.time, &b.time) {
                (Some(a), Some(b)) => time_order(a, b),
                (a, b) => a.is_some().cmp(&b.is_some()),
            })
            // Spec sites (no composed prim) order by their paths' text.
            .then_with(|| {
                let spec = |p: &ValidationProblem| {
                    p.site
                        .source
                        .as_ref()
                        .and_then(|s| s.spec.as_ref())
                        .map(|s| {
                            (
                                paths.resolve(s.prim_path()),
                                s.property().map(|t| tokens.resolve(t)),
                            )
                        })
                };
                match (spec(a), spec(b)) {
                    (Some((ap, aprop)), Some((bp, bprop))) => ap
                        .cmp_with_tokens(bp, tokens)
                        .then_with(|| aprop.cmp(&bprop)),
                    (a, b) => a.is_some().cmp(&b.is_some()),
                }
            })
            .then_with(|| {
                a.site
                    .source
                    .as_ref()
                    .map(|s| (&s.layer, &s.spec))
                    .cmp(&b.site.source.as_ref().map(|s| (&s.layer, &s.spec)))
            })
            .then_with(|| a.code().cmp(b.code()))
    });
    Ok(out)
}
fn valid_default_prim(scene: &Scene<'_>) -> bool {
    let Some(layer) = scene
        .stage()
        .root_layer()
        .and_then(|id| scene.store().layer(id))
    else {
        return false;
    };
    let Some(name) = layer.default_prim() else {
        return false;
    };
    // Reuse canonical Sdf defaultPrim grammar without mutating the scene's interner.
    let scratch = layerstack::TokenInterner::default();
    let mut probe = layerstack::Layer::new(layer.id());
    probe.set_default_prim(Some(scratch.intern(scene.store().tokens().resolve(name))));
    let Some(path) = probe.default_prim_path(&scratch) else {
        return false;
    };
    let Some(segments) = path
        .segments()
        .iter()
        .map(|s| scene.store().tokens().lookup(scratch.resolve(*s)))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    scene
        .store()
        .paths()
        .lookup(&Path::root().join(&segments))
        .is_some_and(|p| scene.prim(p).is_some())
}
fn type_name(t: Option<&PropertyType>) -> Option<AttributeTypeName> {
    t.map(|t| AttributeTypeName {
        name: t
            .type_name()
            .strip_suffix("[]")
            .unwrap_or(t.type_name())
            .into(),
        is_array: t.is_array(),
    })
}
/// Findings are sorted before publication, so checking properties can use
/// the order of the composed index and skip USD presentation ordering.
fn properties<'a>(
    scene: &Scene<'a>,
    prim: PathId,
) -> impl Iterator<Item = layerstack::Property<'a>> {
    scene
        .prim(prim)
        .into_iter()
        .flat_map(layerstack::Prim::authored_properties_unordered)
}
/// The tokens of a token value, or of a token array value with `true`;
/// `None` for another type.
fn token_elements(value: &Value) -> Option<(Vec<TokenId>, bool)> {
    if let Value::Token(token) = value {
        return Some((vec![*token], false));
    }
    let array = value.array_ref()?;
    if let Some(typed) = array.typed()
        && !matches!(typed.element_kind(), Value::Token(_))
    {
        return None;
    }
    let elements = array
        .iter()
        .map(|item| match *item {
            Value::Token(token) => Some(token),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some((elements, true))
}
/// Checks each authored token attribute of `prim` against its composed
/// `allowedTokens` ([`BuiltinRule::AllowedTokens`]).
///
/// Spec: AOUSD Core §12.2.5 (property metadata), §13.3.2.3–§13.3.2.4
/// (schema property metadata fallbacks).
fn allowed_tokens(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let tokens = scene.store().tokens();
    let Some(key) = tokens.lookup("allowedTokens") else {
        return;
    };
    for handle in properties(scene, prim) {
        let property = handle.path().property();
        // Most properties have no restriction. Only resolve their kind
        // and declaration when there are allowed values to check.
        let allowed = match handle.metadata(key).map(|resolved| resolved.value) {
            Some(layerstack::ResolvedValue::Scalar(value)) => {
                token_elements(&value).map(|(list, _)| list)
            }
            Some(layerstack::ResolvedValue::TokenList(list)) => Some(list),
            _ => None,
        };
        // An empty list restricts nothing, as an absent one.
        let Some(allowed) = allowed.filter(|list| !list.is_empty()) else {
            continue;
        };
        let Some(attribute) = handle.as_attribute() else {
            continue;
        };
        let Some(decl) = handle.declaration() else {
            continue;
        };
        let uniform = handle
            .definition()
            .map_or(decl.variability, |s| s.variability)
            == layerstack::Variability::Uniform;
        let samples = if uniform { 1 } else { findings.times().len() };
        for i in 0..samples {
            let time = if uniform {
                Time::Default
            } else {
                findings.times()[i]
            };
            findings.work().token_values += 1;
            let Some(resolved) = attribute.read_with_provenance(time, token_elements) else {
                continue;
            };
            let (elements, array) = &resolved.value;
            for (index, token) in elements.iter().enumerate() {
                if allowed.contains(token) {
                    continue;
                }
                findings.push(
                    Severity::Error,
                    ValidationSite {
                        prim: Some(prim),
                        property: Some(property),
                        source: resolved.provenance.as_ref().map(|p| ValidationSource {
                            layer: p.layer,
                            spec: Some(p.spec_path.clone()),
                        }),
                    },
                    (!uniform).then_some(time),
                    ValidationProblemKind::DisallowedToken {
                        value: tokens.resolve(*token).into(),
                        index: array.then_some(index),
                        allowed: allowed.iter().map(|t| tokens.resolve(*t).into()).collect(),
                    },
                );
            }
        }
    }
}
/// `usdValidation:CompositionErrorTest`: the stage's composition errors.
/// A stage validator, as in OpenUSD: a prim or subtree run does not
/// report them ([`Stage::composition_errors`] lists them at any time).
///
/// [`Stage::composition_errors`]: layerstack::Stage::composition_errors
pub(super) const COMPOSITION_ERRORS: RuleSpec = RuleSpec {
    name: "CompositionErrors",
    identifier: "usdValidation:CompositionErrorTest",
    description: "Validator aims at providing all composition errors, which were generated \
                  while composing the stage.",
    keywords: &["UsdCoreValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Stage(composition_errors),
    fixers: &[],
};
fn composition_errors(scene: &Scene<'_>, findings: &mut Findings<'_>) {
    for error in scene.stage().composition_errors() {
        findings.push(
            Severity::Error,
            composition_site(error),
            None,
            ValidationProblemKind::Composition(error.clone()),
        );
    }
}
/// `usdValidation:StageMetadataChecker`: the root layer's `defaultPrim`
/// names a composed prim (`UsdStage::GetDefaultPrim` reads the root layer
/// only).
pub(super) const DEFAULT_PRIM: RuleSpec = RuleSpec {
    name: "DefaultPrim",
    identifier: "usdValidation:StageMetadataChecker",
    description: "Stages that can be consumed as referenceable assets must have a valid \
                  'defaultPrim' specified.",
    keywords: &["UsdCoreValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Stage(default_prim),
    fixers: &[],
};
fn default_prim(scene: &Scene<'_>, findings: &mut Findings<'_>) {
    if !valid_default_prim(scene) {
        findings.push(
            Severity::Error,
            ValidationSite::stage(),
            None,
            ValidationProblemKind::InvalidDefaultPrim,
        );
    }
}
/// `usdGeomValidators:StageMetadataChecker`: the stage authors `upAxis`
/// and `metersPerUnit`, on its session layer or its root layer, as
/// `UsdStage::HasAuthoredMetadata` finds them; schema fallbacks do not
/// count.
///
/// Spec: AOUSD Core §12.2 (stage metadata resolves from the session layer,
/// then the root layer).
#[cfg(feature = "usd-geom")]
pub(super) const GEOMETRY_STAGE_METADATA: RuleSpec = RuleSpec {
    name: "GeometryStageMetadata",
    identifier: "usdGeomValidators:StageMetadataChecker",
    description: "All stages must declare their 'upAxis' and 'metersPerUnit'.",
    keywords: &["UsdGeomValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Stage(geometry_stage_metadata),
    fixers: &[],
};
#[cfg(feature = "usd-geom")]
fn geometry_stage_metadata(scene: &Scene<'_>, findings: &mut Findings<'_>) {
    let stage = scene.stage();
    let tokens = scene.store().tokens();
    // A muted session layer contributes no opinions.
    let session = stage
        .session_layer()
        .filter(|layer| !stage.options().muted_layers.contains(layer));
    for name in ["metersPerUnit", "upAxis"] {
        let authored = session.into_iter().chain(stage.root_layer()).any(|id| {
            scene.store().layer(id).is_some_and(|layer| {
                tokens
                    .lookup(name)
                    .is_some_and(|key| layer.metadata_fields().iter().any(|f| f.name == key))
            })
        });
        if !authored {
            findings.push(
                Severity::Error,
                ValidationSite::stage(),
                None,
                ValidationProblemKind::MissingGeometryMetadata(name),
            );
        }
    }
}
/// `usdValidation:AttributeTypeMismatch`.
pub(super) const ATTRIBUTE_TYPES: RuleSpec = RuleSpec {
    name: "AttributeTypes",
    identifier: "usdValidation:AttributeTypeMismatch",
    description: "Validator that checks for attribute type mismatch with the schema definition.",
    keywords: &["UsdCoreValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(attribute_types),
    fixers: &[],
};
fn attribute_types(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    for handle in properties(scene, prim) {
        let Some(decl) = handle.declaration() else {
            continue;
        };
        let schema = handle.definition();
        if handle.kind() != PropertyKind::Attribute {
            continue;
        }
        let declared = decl.type_name.as_ref();
        let schema_type = schema.and_then(|s| s.type_name.as_ref());
        let expected = schema_type.or(declared);
        for op in handle.opinions() {
            if let Some(spec) = op.value().as_property() {
                findings.work().property_specs += 1;
                let authored = spec.type_name.as_ref();
                if authored.map(PropertyType::type_name) != expected.map(PropertyType::type_name) {
                    // Keep OpenUSD's exact offending spec, even when a
                    // stronger opinion masks it. A single spec can appear
                    // at several composed paths through references.
                    let problem = findings.push(
                        Severity::Error,
                        ValidationSite::spec(op.layer(), op.spec_path()),
                        None,
                        ValidationProblemKind::AttributeTypeMismatch {
                            expected: type_name(expected),
                            declared: type_name(declared),
                            schema: type_name(schema_type),
                            authored: type_name(authored),
                        },
                    );
                    problem.spec_context = Some(handle.path());
                }
            }
        }
    }
}
/// Layerstack's `allowedTokens` check ([`BuiltinRule::AllowedTokens`]).
pub(super) const ALLOWED_TOKENS: RuleSpec = RuleSpec {
    name: "AllowedTokens",
    identifier: "layerstack:AllowedTokens",
    description: "A token attribute's value is one of its allowedTokens.",
    keywords: &["LayerstackValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::RequestedTimes,
    check: Check::Prim(allowed_tokens),
    fixers: &[],
};
/// Layerstack's mesh topology check ([`BuiltinRule::MeshTopology`]).
#[cfg(feature = "usd-geom")]
pub(super) const MESH_TOPOLOGY: RuleSpec = RuleSpec {
    name: "MeshTopology",
    identifier: "layerstack:MeshTopology",
    description: "A mesh's points, face vertex counts and indices are consistent \
                  (UsdGeomMesh::ValidateTopology).",
    keywords: &["LayerstackValidators"],
    schema_types: &["Mesh"],
    time_domain: RuleTimeDomain::RequestedTimes,
    check: Check::Prim(mesh_topology),
    fixers: &[],
};
#[cfg(feature = "usd-geom")]
fn mesh_topology(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if let Some(mesh) = crate::usd_geom::Mesh::get(scene, prim) {
        for time in findings.times().to_vec() {
            findings.work().mesh_time_evaluations += 1;
            if let Err(problem) = mesh.validate_topology(time) {
                // The strongest prim spec may only place a reference. Trace
                // the array value at this sample (AOUSD Core §12.3), not the
                // prim or a stronger property declaration with no value.
                use crate::subset::MeshTopologyError;
                let site = |property| {
                    let source = scene
                        .attribute(PropertyPath::new(prim, property))
                        .and_then(|attr| attr.explain(time))
                        .and_then(|why| {
                            if let Some(clip) = why.clip {
                                // Never attribute a blend across layers to just one endpoint.
                                if clip.lower.layer != clip.upper.layer
                                    || clip.lower.spec_path != clip.upper.spec_path
                                {
                                    return None;
                                }
                                return Some(ValidationSource {
                                    layer: clip.lower.layer?,
                                    spec: Some(clip.lower.spec_path),
                                });
                            }
                            let mut contributors = why.opinions.iter().filter(|op| {
                                matches!(
                                    op.role,
                                    layerstack::OpinionRole::Contributed(_)
                                        | layerstack::OpinionRole::Block
                                )
                            });
                            let op = contributors.next()?;
                            // A sparse edit over a base has no unique author.
                            contributors.next().is_none().then(|| ValidationSource {
                                layer: op.layer(),
                                spec: Some(op.spec_path()),
                            })
                        });
                    ValidationSite {
                        prim: Some(prim),
                        property: Some(property),
                        source,
                    }
                };
                let tokens = scene.store().tokens();
                let (primary, related) = match &problem {
                    MeshTopologyError::InvalidFaceCounts => {
                        (tokens.intern("faceVertexCounts"), None)
                    }
                    MeshTopologyError::InvalidVertexIndex(_) => {
                        (tokens.intern("faceVertexIndices"), Some("points"))
                    }
                    MeshTopologyError::SizeMismatch => {
                        (tokens.intern("faceVertexCounts"), Some("faceVertexIndices"))
                    }
                    MeshTopologyError::Decode { property, .. } => (property.property(), None),
                };
                let finding = findings.push(
                    Severity::Error,
                    site(primary),
                    Some(time),
                    ValidationProblemKind::MeshTopology(problem),
                );
                if let Some(other) = related {
                    finding.related.push(site(tokens.intern(other)));
                }
            }
        }
    }
}
/// `usdGeomValidators:SubsetFamilies`.
#[cfg(feature = "usd-geom")]
pub(super) const SUBSET_FAMILIES: RuleSpec = RuleSpec {
    name: "SubsetFamilies",
    identifier: "usdGeomValidators:SubsetFamilies",
    description: "Validates all of the geom subset families authored beneath an Imageable prim.",
    keywords: &["UsdGeomValidators", "UsdGeomSubset"],
    schema_types: &["Imageable"],
    time_domain: RuleTimeDomain::AllSubsetSamples,
    check: Check::Prim(subset_families),
    fixers: &[],
};
#[cfg(feature = "usd-geom")]
fn subset_families(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(imageable) = crate::usd_geom::Imageable::get(scene, prim) else {
        return;
    };
    let families: BTreeSet<_> = imageable
        .geom_subsets(None, None)
        .iter()
        .filter_map(|s| s.family_name().filter(|f| !f.is_empty()).map(String::from))
        .collect();
    for family in families {
        let members = imageable.geom_subsets(None, Some(&family));
        let problems = match members.first().and_then(|s| s.element_type()) {
            Some(element) => {
                findings.work().subset_families += 1;
                imageable.validate_subset_family(&element, &family).problems
            }
            None => vec![crate::subset::SubsetProblem {
                path: prim,
                time: Time::Default,
                kind: crate::subset::SubsetProblemKind::InvalidGeometry,
            }],
        };
        // One finding per family, at the imageable, as OpenUSD reports
        // `ValidateFamily`'s reason; the problems keep their sites and times.
        if !problems.is_empty() {
            findings.push(
                Severity::Error,
                ValidationSite::prim(scene, prim),
                None,
                ValidationProblemKind::SubsetFamily { family, problems },
            );
        }
    }
}
/// `usdGeomValidators:SubsetParentIsImageable`.
#[cfg(feature = "usd-geom")]
pub(super) const SUBSET_PARENT: RuleSpec = RuleSpec {
    name: "SubsetParent",
    identifier: "usdGeomValidators:SubsetParentIsImageable",
    description: "Validates that GeomSubset prims are direct descendants of an Imageable prim.",
    keywords: &["UsdGeomValidators", "UsdGeomSubset"],
    schema_types: &["GeomSubset"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(subset_parent),
    fixers: &[],
};
#[cfg(feature = "usd-geom")]
fn subset_parent(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if !scene
        .parent(prim)
        .is_some_and(|p| scene.is_a(p, "Imageable"))
    {
        findings.push(
            Severity::Error,
            ValidationSite::prim(scene, prim),
            None,
            ValidationProblemKind::SubsetParentNotImageable,
        );
    }
}
/// `usdGeomValidators:EncapsulationChecker`.
#[cfg(feature = "usd-geom")]
pub(super) const GEOMETRY_ENCAPSULATION: RuleSpec = RuleSpec {
    name: "GeometryEncapsulation",
    identifier: "usdGeomValidators:EncapsulationChecker",
    description: "Validates there are no nested Gprims.",
    keywords: &["UsdGeomValidators"],
    schema_types: &["Boundable"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(geometry_encapsulation),
    fixers: &[],
};
#[cfg(feature = "usd-geom")]
fn geometry_encapsulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let mut parent = scene.parent(prim);
    while let Some(p) = parent {
        if scene.is_a(p, "Gprim") {
            findings.push(
                Severity::Error,
                ValidationSite::prim(scene, prim),
                None,
                ValidationProblemKind::GprimAncestor(p),
            );
            break;
        }
        parent = scene.parent(p);
    }
}
/// `usdShadeValidators:MaterialBindingApiAppliedValidator`, with its
/// `ApplyMaterialBindingAPI` fixer.
#[cfg(feature = "usd-shade")]
pub(super) const MATERIAL_BINDING_API: RuleSpec = RuleSpec {
    name: "MaterialBindingApi",
    identifier: "usdShadeValidators:MaterialBindingApiAppliedValidator",
    description: "Verify a prim has the MaterialBindingAPI applied if it has a material binding \
                  relationship.",
    keywords: &["UsdShadeValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(material_binding_api),
    fixers: &[fix::APPLY_MATERIAL_BINDING_API],
};
#[cfg(feature = "usd-shade")]
fn material_binding_api(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let binding_rel = properties(scene, prim).any(|handle| {
        handle.name().starts_with("material:binding")
            && handle
                .declaration()
                .is_some_and(|d| d.kind == PropertyKind::Relationship)
    });
    if binding_rel && !scene.has_api(prim, "MaterialBindingAPI", None) {
        findings.push(
            Severity::Error,
            ValidationSite::prim(scene, prim),
            None,
            ValidationProblemKind::MissingMaterialBindingApi,
        );
    }
}
/// `usdShadeValidators:MaterialBindingRelationships`.
#[cfg(feature = "usd-shade")]
pub(super) const MATERIAL_BINDING_PROPERTY_KINDS: RuleSpec = RuleSpec {
    name: "MaterialBindingPropertyKinds",
    identifier: "usdShadeValidators:MaterialBindingRelationships",
    description: "All properties named 'material:binding' or in that namespace should be \
                  relationships.",
    keywords: &["UsdShadeValidators"],
    schema_types: &[],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(material_binding_property_kinds),
    fixers: &[],
};
#[cfg(feature = "usd-shade")]
fn material_binding_property_kinds(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    for handle in properties(scene, prim).filter(|p| p.name().starts_with("material:binding")) {
        if !handle
            .declaration()
            .is_some_and(|d| d.kind == PropertyKind::Relationship)
        {
            findings.push(
                Severity::Error,
                ValidationSite::property(scene, prim, handle.path().property()),
                None,
                ValidationProblemKind::MaterialBindingNotRelationship,
            );
        }
    }
}
/// Layerstack's shading connection check ([`BuiltinRule::ShadingConnections`]).
#[cfg(feature = "usd-shade")]
pub(super) const SHADING_CONNECTIONS: RuleSpec = RuleSpec {
    name: "ShadingConnections",
    identifier: "layerstack:ShadingConnections",
    description: "A shading input or output connects only to a source its connectability \
                  allows (UsdShadeConnectableAPI::CanConnect).",
    keywords: &["LayerstackValidators"],
    // Only shaders and node graphs (materials among them) have shading
    // ports; `Material` is a `NodeGraph`, so naming it too would run the
    // check twice on a material.
    schema_types: &["Shader", "NodeGraph"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(shading_connections),
    fixers: &[],
};
#[cfg(feature = "usd-shade")]
fn shading_connections(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    for handle in properties(scene, prim) {
        let property = handle.path().property();
        let name = handle.name();
        if !(name.starts_with("inputs:") || name.starts_with("outputs:"))
            || !handle
                .declaration()
                .is_some_and(|d| d.kind == PropertyKind::Attribute)
        {
            continue;
        }
        let destination = PropertyPath::new(prim, property);
        if let Some(attribute) = handle.as_attribute() {
            for source in attribute.connections() {
                findings.work().connections += 1;
                let problem = match source {
                    layerstack::TargetPath::Property(source) => scene
                        .validate_shading_connection(destination, source)
                        .err()
                        .map(ValidationProblemKind::ShadingConnection),
                    target => Some(ValidationProblemKind::ShadingSourceNotProperty(target)),
                };
                if let Some(problem) = problem {
                    findings.push(
                        Severity::Error,
                        ValidationSite::property(scene, prim, property),
                        None,
                        problem,
                    );
                }
            }
        }
    }
}
/// `usdShadeValidators:SubsetMaterialBindFamilyName`.
#[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
pub(super) const SUBSET_MATERIAL_BIND_FAMILY_NAME: RuleSpec = RuleSpec {
    name: "SubsetMaterialBindFamilyName",
    identifier: "usdShadeValidators:SubsetMaterialBindFamilyName",
    description: "Geom subsets with authored material bindings should have the 'materialBind' \
                  family name.",
    keywords: &["UsdShadeValidators", "UsdGeomSubset"],
    schema_types: &["GeomSubset"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(subset_material_bind_family_name),
    fixers: &[],
};
#[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
fn subset_material_bind_family_name(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(subset) = crate::usd_geom::GeomSubset::get(scene, prim) else {
        return;
    };
    let bound = properties(scene, prim).any(|p| {
        p.name().starts_with("material:binding")
            && p.declaration()
                .is_some_and(|d| d.kind == PropertyKind::Relationship)
    });
    // C++ checks authored presence, not equality to materialBind.
    if bound && !subset.has_authored_value("familyName") {
        findings.push(
            Severity::Error,
            ValidationSite::prim(scene, prim),
            None,
            ValidationProblemKind::MissingMaterialSubsetFamilyName,
        );
    }
}
/// `usdShadeValidators:SubsetsMaterialBindFamily`.
#[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
pub(super) const SUBSETS_MATERIAL_BIND_FAMILY: RuleSpec = RuleSpec {
    name: "SubsetsMaterialBindFamily",
    identifier: "usdShadeValidators:SubsetsMaterialBindFamily",
    description: "Geom subsets of the 'materialBind' family should have a restricted family type.",
    keywords: &["UsdShadeValidators", "UsdGeomSubset"],
    schema_types: &["Imageable"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(subsets_material_bind_family),
    fixers: &[],
};
#[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
fn subsets_material_bind_family(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if let Some(imageable) = crate::usd_geom::Imageable::get(scene, prim)
        && !imageable
            .geom_subsets(None, Some("materialBind"))
            .is_empty()
        && imageable.subset_family_type("materialBind") == "unrestricted"
    {
        findings.push(
            Severity::Error,
            ValidationSite::prim(scene, prim),
            None,
            ValidationProblemKind::UnrestrictedMaterialSubsetFamily,
        );
    }
}

fn composition_site(error: &CompositionError) -> ValidationSite {
    let mut site = ValidationSite {
        prim: error.prim(),
        property: None,
        source: None,
    };
    let layer = match error {
        CompositionError::SublayerCycle(e) => Some(e.layer),
        CompositionError::UnresolvedSublayer(e) => Some(e.layer),
        CompositionError::InvalidSublayerAndOffsetCount(e) => Some(e.layer),
        CompositionError::InvalidAuthoredRelocation(e) => Some(e.layer),
        CompositionError::InvalidConflictingRelocation(e) => Some(e.layer),
        CompositionError::VariableExpressionError(e) => Some(e.layer),
        CompositionError::OpinionAtRelocationSource(e) => {
            site.source = Some(ValidationSource {
                layer: e.layer,
                spec: Some(SpecPath::from_prim_path(e.path)),
            });
            None
        }
        CompositionError::InconsistentPropertyType(e) => {
            site.property = Some(e.property);
            site.source = Some(ValidationSource {
                layer: e.conflicting_layer,
                spec: Some(e.conflicting_spec.clone()),
            });
            None
        }
        CompositionError::InvalidExternalTargetPath(e) => {
            site.property = Some(e.property);
            site.source = Some(ValidationSource {
                layer: e.layer,
                spec: Some(e.spec.clone()),
            });
            None
        }
        CompositionError::InvalidInstanceTargetPath(e) => {
            site.property = Some(e.property);
            site.source = Some(ValidationSource {
                layer: e.layer,
                spec: Some(e.spec.clone()),
            });
            None
        }
        _ => None,
    };
    if let Some(layer) = layer {
        site.source = Some(ValidationSource { layer, spec: None });
    }
    site
}

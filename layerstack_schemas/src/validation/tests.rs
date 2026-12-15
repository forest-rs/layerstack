// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;
use alloc::{sync::Arc, vec};
use layerstack::{
    InMemoryStore, Layer, PrimSpec, PropertySpec, PropertyType, Stage, StageOptions, Value,
};

fn setup() -> InMemoryStore {
    InMemoryStore::default()
}
fn stage(store: &mut InMemoryStore) -> Stage {
    let schemas = crate::openusd(store.tokens());
    Stage::compose(
        store,
        LayerId(1),
        StageOptions {
            schemas: Some(Arc::new(schemas)),
            ..Default::default()
        },
    )
}
fn attr(name: &str, value: Value) -> PropertySpec {
    PropertySpec::typed_attribute(PropertyType::parse(name).unwrap()).with_default(value)
}
#[test]
fn attribute_findings_keep_name_order_across_contributing_layers() {
    let mut store = setup();
    let prim = store.path("/Model");
    let mut strong = Layer::new(LayerId(1));
    strong
        .sublayers_mut()
        .push(layerstack::SublayerEntry::new(LayerId(2)));
    let mut weak = Layer::new(LayerId(2));
    let mut definition = PrimSpec::def();
    let mut over = PrimSpec::over();
    for name in ["weight2", "weight10", "weight1"] {
        let name = store.tokens().intern(name);
        definition.set_property(name, attr("float", Value::Float(1.)));
        over.set_property(name, attr("double", Value::Double(2.)));
    }
    strong.insert_prim(prim, definition);
    weak.insert_prim(prim, over);
    store.insert_layer(strong);
    store.insert_layer(weak);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let report = ValidationContext::new([BuiltinRule::AttributeTypes])
        .validate(&scene, ValidationScope::Prim(prim), &[Time::Default])
        .unwrap();
    let sites: Vec<_> = report
        .problems
        .iter()
        .map(|p| {
            let source = p.site.source.as_ref().unwrap();
            (
                store
                    .tokens()
                    .resolve(source.spec.as_ref().unwrap().property().unwrap()),
                source.layer,
            )
        })
        .collect();
    assert_eq!(
        sites,
        [
            ("weight1", LayerId(2)),
            ("weight10", LayerId(2)),
            ("weight2", LayerId(2))
        ]
    );
    assert_eq!(report.work.property_specs, 6);
}

#[test]
fn one_bad_spec_reports_both_referenced_properties_in_a_stage_pass() {
    let mut store = setup();
    let asset = store.path("/Asset");
    let paths = [store.path("/A"), store.path("/B")];
    let weight = store.tokens().intern("weight");
    let mut model = Layer::new(LayerId(2));
    model.insert_prim(
        asset,
        PrimSpec::def().with_property(weight, attr("double", Value::Double(1.))),
    );
    store.insert_layer(model);
    let mut root = Layer::new(LayerId(1));
    for path in paths {
        root.insert_prim(
            path,
            PrimSpec::def()
                .with_reference(layerstack::Reference::new(LayerId(2), asset))
                .with_property(weight, attr("float", Value::Float(1.))),
        );
    }
    store.insert_layer(root);
    let composed = stage(&mut store);
    let report = ValidationContext::new([BuiltinRule::AttributeTypes])
        .validate(
            &Scene::new(&composed, &store),
            ValidationScope::Stage,
            &[Time::Default],
        )
        .unwrap();
    assert_eq!(report.problems.len(), 2);
    for (problem, path) in report.problems.iter().zip(paths) {
        assert_eq!(
            problem.composed_property(),
            Some(layerstack::PropertyPath::new(path, weight))
        );
        assert_eq!(problem.site.prim, None);
        let text = alloc::format!("{}", problem.display(&store));
        assert!(text.contains("/Asset.weight"));
        assert!(text.contains(&store.paths().display(path, store.tokens())));
        let source = problem.site.source.as_ref().unwrap();
        assert_eq!(source.layer, LayerId(2));
        let spec = source.spec.as_ref().unwrap();
        assert_eq!(spec.prim_path(), asset);
        assert_eq!(spec.property(), Some(weight));
    }
}

#[test]
fn core_type_conflicts_include_weaker_source_and_requests_are_deterministic() {
    let mut store = setup();
    let p = store.path("/Model");
    let a = store.tokens().intern("weight");
    let mut strong = Layer::new(LayerId(1));
    strong.set_default_prim(Some(store.tokens().intern("Model")));
    strong
        .sublayers_mut()
        .push(layerstack::SublayerEntry::new(LayerId(2)));
    let mut spec = PrimSpec::def();
    spec.set_property(a, attr("float", Value::Float(1.)));
    strong.insert_prim(p, spec);
    let mut weak = Layer::new(LayerId(2));
    let mut spec = PrimSpec::over();
    spec.set_property(a, attr("double", Value::Double(2.)));
    weak.insert_prim(p, spec);
    store.insert_layer(strong);
    store.insert_layer(weak);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let context = ValidationContext::new([
        BuiltinRule::AttributeTypes,
        BuiltinRule::DefaultPrim,
        BuiltinRule::AttributeTypes,
    ]);
    let report = context
        .validate(
            &scene,
            ValidationScope::Stage,
            &[Time::at(2.), Time::Default, Time::at(2.)],
        )
        .unwrap();
    assert_eq!(report.times, vec![Time::Default, Time::at(2.)]);
    assert_eq!(report.problems.len(), 1);
    let error = &report.problems[0];
    assert_eq!(
        error.composed_property(),
        Some(layerstack::PropertyPath::new(p, a))
    );
    assert_eq!(error.site.prim, None);
    assert_eq!(error.site.property, None);
    assert_eq!(error.site.source.as_ref().unwrap().layer, LayerId(2));
    assert_eq!(
        error
            .site
            .source
            .as_ref()
            .unwrap()
            .spec
            .as_ref()
            .unwrap()
            .property(),
        Some(a)
    );
    assert!(
        matches!(&error.kind,ValidationProblemKind::AttributeTypeMismatch{expected:Some(e),authored:Some(a),..} if &*e.name=="float" && &*a.name=="double")
    );
    assert_eq!(report.work.property_specs, 2);
    assert_eq!(
        report,
        context
            .validate(
                &scene,
                ValidationScope::Stage,
                &[Time::Default, Time::at(2.)]
            )
            .unwrap()
    );
    assert!(
        ValidationContext::new([BuiltinRule::DefaultPrim])
            .validate(&scene, ValidationScope::Stage, &[Time::Default])
            .unwrap()
            .is_valid()
    );
    assert_eq!(
        context.validate(&scene, ValidationScope::Stage, &[]),
        Err(ValidationError::InvalidTimes)
    );
    assert_eq!(
        context.validate(&scene, ValidationScope::Stage, &[Time::at(f64::NAN)]),
        Err(ValidationError::InvalidTimes)
    );
}
/// The `DefaultPrim` rule reads `defaultPrim` as OpenUSD 26.11's
/// `usdValidation:StageMetadataChecker` does, through
/// `UsdStage::GetDefaultPrim`: `.` names the pseudo-root, a valid prim,
/// while `/` and a name that is not an identifier name none.
#[test]
fn default_prim_rule_reads_the_token_as_a_prim_path() {
    for (token, valid) in [
        ("P", true),
        ("/P", true),
        (".", true),
        ("/", false),
        ("Absent", false),
        ("P/😀", false),
    ] {
        let mut store = setup();
        let p = store.path("/P");
        let mut layer = Layer::new(LayerId(1));
        layer.set_default_prim(Some(store.tokens().intern(token)));
        layer.insert_prim(p, PrimSpec::def());
        store.insert_layer(layer);
        let stage = stage(&mut store);
        let scene = Scene::new(&stage, &store);
        let report = ValidationContext::new([BuiltinRule::DefaultPrim])
            .validate(&scene, ValidationScope::Stage, &[Time::Default])
            .unwrap();
        assert_eq!(report.is_valid(), valid, "{token:?}");
    }
}
#[test]
fn stage_errors_and_default_prim_are_scoped_and_preserve_original_details() {
    let mut store = setup();
    let p = store.path("/P");
    let absent = store.path("/Absent");
    let mut layer = Layer::new(LayerId(1));
    layer
        .sublayers_mut()
        .push(layerstack::SublayerEntry::new(LayerId(1)));
    layer.insert_prim(p, PrimSpec::def());
    store.insert_layer(layer);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let context =
        ValidationContext::new([BuiltinRule::CompositionErrors, BuiltinRule::DefaultPrim]);
    let report = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert!(
        report
            .problems
            .iter()
            .any(|p| matches!(p.kind, ValidationProblemKind::InvalidDefaultPrim))
    );
    assert!(report.problems.iter().any(|p|matches!(&p.kind,ValidationProblemKind::Composition(e) if stage.composition_errors().contains(e))));
    let scoped = context
        .validate(&scene, ValidationScope::Subtree(p), &[Time::Default])
        .unwrap();
    assert!(scoped.is_valid());
    assert_eq!(
        context.validate(&scene, ValidationScope::Prim(absent), &[Time::Default]),
        Err(ValidationError::MissingScopePrim(absent))
    );
}
#[cfg(feature = "usd-geom")]
fn mesh(store: &mut InMemoryStore) -> PrimSpec {
    let mut mesh = PrimSpec::def().with_type_name(store.tokens().intern("Mesh"));
    for (name, ty, value) in [
        (
            "points",
            "point3f",
            Value::Array(vec![Value::Vec3f([0.; 3]); 3]),
        ),
        ("faceVertexCounts", "int", Value::Array(vec![Value::Int(3)])),
        (
            "faceVertexIndices",
            "int",
            Value::Array(vec![Value::Int(0), Value::Int(1), Value::Int(2)]),
        ),
    ] {
        mesh.set_property(
            store.tokens().intern(name),
            PropertySpec::typed_attribute(PropertyType::parse(&alloc::format!("{ty}[]")).unwrap())
                .with_default(value),
        );
    }
    mesh
}
#[cfg(feature = "usd-geom")]
#[test]
fn mesh_checks_use_exact_requested_times_and_subtree_scope() {
    let mut store = setup();
    let p = store.path("/World");
    let m = store.path("/World/Mesh");
    let outside = store.path("/Other");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(
        p,
        PrimSpec::def().with_type_name(store.tokens().intern("Xform")),
    );
    let mut good = mesh(&mut store);
    let indices = store.tokens().intern("faceVertexIndices");
    good.set_property(
        indices,
        PropertySpec::typed_attribute(PropertyType::parse("int[]").unwrap())
            .with_default(Value::Array(vec![
                Value::Int(0),
                Value::Int(1),
                Value::Int(2),
            ]))
            .with_time_samples(vec![(
                1.,
                Value::Array(vec![Value::Int(0), Value::Int(1), Value::Int(99)]),
            )]),
    );
    layer.insert_prim(m, good);
    // Faces without points: their indices name points that are not there.
    let mut pointless = mesh(&mut store);
    pointless.remove_property(store.tokens().intern("points"));
    layer.insert_prim(outside, pointless);
    // No topology at all reads as empty arrays, which OpenUSD's
    // `ValidateTopology` accepts.
    layer.insert_prim(
        store.path("/Empty"),
        PrimSpec::def().with_type_name(store.tokens().intern("Mesh")),
    );
    store.insert_layer(layer);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let context = ValidationContext::new([BuiltinRule::MeshTopology]);
    assert!(
        context
            .validate(&scene, ValidationScope::Subtree(p), &[Time::Default])
            .unwrap()
            .is_valid()
    );
    let report = context
        .validate(&scene, ValidationScope::Subtree(p), &[Time::held(1.)])
        .unwrap();
    assert_eq!(report.problems.len(), 1);
    assert_eq!(report.problems[0].site.prim, Some(m));
    assert_eq!(report.problems[0].site.property, Some(indices));
    assert_eq!(
        report.problems[0].related[0].property,
        Some(store.tokens().intern("points"))
    );
    assert_eq!(report.problems[0].time, Some(Time::held(1.)));
    assert!(matches!(
        report.problems[0].kind,
        ValidationProblemKind::MeshTopology(crate::subset::MeshTopologyError::InvalidVertexIndex(
            99
        ))
    ));
    assert_eq!(report.work.mesh_time_evaluations, 1);
    let stage_report = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert_eq!(stage_report.problems.len(), 1);
    assert_eq!(stage_report.problems[0].site.prim, Some(outside));
    assert!(matches!(
        stage_report.problems[0].kind,
        ValidationProblemKind::MeshTopology(crate::subset::MeshTopologyError::InvalidVertexIndex(
            0
        ))
    ));
}
#[cfg(feature = "usd-geom")]
#[test]
fn geometry_metadata_requires_authoring_and_subset_errors_are_structured() {
    let mut store = setup();
    let p = store.path("/Mesh");
    let sub = store.path("/Mesh/Part");
    let orphan = store.path("/Orphan");
    let mut layer = Layer::new(LayerId(1));
    let mut m = mesh(&mut store);
    m.set_property(
        store.tokens().intern("subsetFamily:pieces:familyType"),
        attr("token", Value::Token(store.tokens().intern("partition"))),
    );
    layer.insert_prim(p, m);
    let mut subset = PrimSpec::def().with_type_name(store.tokens().intern("GeomSubset"));
    subset.set_property(
        store.tokens().intern("elementType"),
        attr("token", Value::Token(store.tokens().intern("face"))),
    );
    subset.set_property(
        store.tokens().intern("familyName"),
        attr("token", Value::Token(store.tokens().intern("pieces"))),
    );
    subset.set_property(
        store.tokens().intern("indices"),
        PropertySpec::attribute().with_default(Value::Array(vec![Value::Int(5)])),
    );
    layer.insert_prim(sub, subset);
    layer.insert_prim(
        orphan,
        PrimSpec::def().with_type_name(store.tokens().intern("GeomSubset")),
    );
    store.insert_layer(layer);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let context = ValidationContext::new([
        BuiltinRule::GeometryStageMetadata,
        BuiltinRule::SubsetFamilies,
        BuiltinRule::SubsetParent,
    ]);
    let report = context
        .validate(&scene, ValidationScope::Stage, &[Time::at(100.)])
        .unwrap();
    assert_eq!(
        report
            .problems
            .iter()
            .filter(|p| matches!(p.kind, ValidationProblemKind::MissingGeometryMetadata(_)))
            .count(),
        2
    );
    assert!(report.problems.iter().any(|p| p.site.prim == Some(orphan)
        && matches!(p.kind, ValidationProblemKind::SubsetParentNotImageable)));
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.site.prim == Some(p)
                && matches!(
                    &problem.kind,
                    ValidationProblemKind::SubsetFamily { problems, .. }
                        if problems.iter().any(|p| p.kind
                            == crate::subset::SubsetProblemKind::InvalidIndex(5))
                ))
    );
    assert_eq!(
        BuiltinRule::SubsetFamilies.time_domain(),
        RuleTimeDomain::AllSubsetSamples
    );
    assert_eq!(report.work.subset_families, 1);
}
#[cfg(feature = "usd-shade")]
#[test]
fn binding_rules_distinguish_relationships_and_connection_scope() {
    let mut store = setup();
    let p = store.path("/Bound");
    let shader = store.path("/Material/Shader");
    let outside = store.path("/External");
    let material = store.path("/Material");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(
        material,
        PrimSpec::def().with_type_name(store.tokens().intern("Material")),
    );
    let rel = store.tokens().intern("material:binding");
    let bad = store.tokens().intern("material:binding:preview");
    let mut bound = PrimSpec::def();
    bound.set_property(rel, PropertySpec::relationship());
    bound.set_property(bad, attr("float", Value::Float(1.)));
    layer.insert_prim(p, bound);
    let input = store.tokens().intern("inputs:x");
    let output = store.tokens().intern("outputs:x");
    let mut sh = PrimSpec::def().with_type_name(store.tokens().intern("Shader"));
    sh.set_property(
        input,
        attr("float", Value::Float(0.)).with_targets(layerstack::ListOp::explicit(vec![
            layerstack::TargetPath::Property(layerstack::PropertyPath::new(outside, output)),
        ])),
    );
    layer.insert_prim(shader, sh);
    let mut external = PrimSpec::def().with_type_name(store.tokens().intern("Shader"));
    external.set_property(output, attr("float", Value::Float(0.)));
    layer.insert_prim(outside, external);
    store.insert_layer(layer);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let context = ValidationContext::new([
        BuiltinRule::MaterialBindingApi,
        BuiltinRule::MaterialBindingPropertyKinds,
        BuiltinRule::ShadingConnections,
    ]);
    let report = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert!(
        report
            .problems
            .iter()
            .any(|p| matches!(p.kind, ValidationProblemKind::MissingMaterialBindingApi))
    );
    assert!(report.problems.iter().any(|p| p.site.property == Some(bad)
        && matches!(
            p.kind,
            ValidationProblemKind::MaterialBindingNotRelationship
        )));
    assert!(report.problems.iter().any(|p| matches!(
        p.kind,
        ValidationProblemKind::ShadingConnection(crate::shading::ConnectionError {
            issue: crate::shading::ConnectionIssue::Encapsulation,
            ..
        })
    )));
    assert_eq!(report.work.connections, 1);
    let scoped = context
        .validate(&scene, ValidationScope::Prim(p), &[Time::Default])
        .unwrap();
    assert_eq!(scoped.problems.len(), 2);
    assert_eq!(scoped.work.connections, 0);
}

#[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
#[test]
fn material_subset_policy_matches_authored_presence_and_family_type() {
    let mut store = setup();
    let parent = store.path("/Mesh");
    let part = store.path("/Mesh/Part");
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(parent, mesh(&mut store));
    let mut subset = PrimSpec::def().with_type_name(store.tokens().intern("GeomSubset"));
    subset.set_property(
        store.tokens().intern("material:binding"),
        PropertySpec::relationship(),
    );
    layer.insert_prim(part, subset.clone());
    store.insert_layer(layer.clone());
    let context = ValidationContext::new([
        BuiltinRule::SubsetMaterialBindFamilyName,
        BuiltinRule::SubsetsMaterialBindFamily,
    ]);
    let initial = stage(&mut store);
    let report = context
        .validate(
            &Scene::new(&initial, &store),
            ValidationScope::Stage,
            &[Time::Default],
        )
        .unwrap();
    assert!(matches!(
        report.problems[0].kind,
        ValidationProblemKind::MissingMaterialSubsetFamilyName
    ));
    subset.set_property(
        store.tokens().intern("familyName"),
        attr("token", Value::Token(store.tokens().intern("materialBind"))),
    );
    layer.insert_prim(part, subset.clone());
    store.insert_layer(layer.clone());
    let composed = stage(&mut store);
    let report = context
        .validate(
            &Scene::new(&composed, &store),
            ValidationScope::Stage,
            &[Time::Default],
        )
        .unwrap();
    assert_eq!(report.problems.len(), 1);
    assert!(matches!(
        report.problems[0].kind,
        ValidationProblemKind::UnrestrictedMaterialSubsetFamily
    ));
    let mut geom = mesh(&mut store);
    geom.set_property(
        store
            .tokens()
            .intern("subsetFamily:materialBind:familyType"),
        attr(
            "token",
            Value::Token(store.tokens().intern("nonOverlapping")),
        ),
    );
    layer.insert_prim(parent, geom);
    store.insert_layer(layer.clone());
    let composed = stage(&mut store);
    assert!(
        context
            .validate(
                &Scene::new(&composed, &store),
                ValidationScope::Stage,
                &[Time::Default]
            )
            .unwrap()
            .is_valid()
    );
    // C++ checks familyName's authored presence, not a forced materialBind value.
    subset.set_property(
        store.tokens().intern("familyName"),
        attr("token", Value::Token(store.tokens().intern("customFamily"))),
    );
    layer.insert_prim(part, subset);
    store.insert_layer(layer);
    let composed = stage(&mut store);
    assert!(
        context
            .validate(
                &Scene::new(&composed, &store),
                ValidationScope::Stage,
                &[Time::Default]
            )
            .unwrap()
            .is_valid()
    );
}
#[cfg(feature = "usd-geom")]
#[test]
fn complete_valid_mesh_scene_passes_all_selected_builtins() {
    let mut store = setup();
    let p = store.path("/Mesh");
    let mut layer = Layer::new(LayerId(1));
    layer.set_default_prim(Some(store.tokens().intern("Mesh")));
    layer.set_metadata(store.tokens().intern("metersPerUnit"), Value::Double(1.));
    layer.set_metadata(
        store.tokens().intern("upAxis"),
        Value::Token(store.tokens().intern("Y")),
    );
    layer.insert_prim(p, mesh(&mut store));
    store.insert_layer(layer);
    let composed = stage(&mut store);
    let report = ValidationContext::default()
        .validate(
            &Scene::new(&composed, &store),
            ValidationScope::Stage,
            &[Time::Default, Time::at(1.)],
        )
        .unwrap();
    assert!(report.is_valid(), "{:?}", report.problems);
    assert_eq!(report.work.mesh_time_evaluations, 2);
}

#[cfg(feature = "usd-geom")]
#[test]
fn schema_attribute_type_wins_over_an_incompatible_authored_declaration() {
    let mut store = setup();
    let p = store.path("/Mesh");
    let mut layer = Layer::new(LayerId(1));
    let mut m = mesh(&mut store);
    let points = store.tokens().intern("points");
    m.set_property(
        points,
        PropertySpec::typed_attribute(PropertyType::parse("double[]").unwrap()),
    );
    layer.insert_prim(p, m);
    store.insert_layer(layer);
    let composed = stage(&mut store);
    let report = ValidationContext::new([BuiltinRule::AttributeTypes])
        .validate(
            &Scene::new(&composed, &store),
            ValidationScope::Prim(p),
            &[Time::Default],
        )
        .unwrap();
    assert_eq!(report.problems.len(), 1);
    assert!(
        matches!(&report.problems[0].kind,ValidationProblemKind::AttributeTypeMismatch{expected:Some(expected),authored:Some(authored),..} if &*expected.name=="point3f" && expected.is_array && &*authored.name=="double")
    );
}

// These consumers import only the public validation and scene APIs.
mod third_party {
    use crate::SchemaEdit;
    use crate::validation::{FixError, FixerMetadata, ValidationProblem};
    use crate::{
        Scene,
        validation::{
            BuiltinRule, CustomValidationProblem, ExecutionFailure, RuleTimeDomain, Severity,
            ValidationContext, ValidationProblemKind, ValidationScope, ValidationSite,
            ValidationSource, Validator, ValidatorDomain, ValidatorFailure, ValidatorId,
            ValidatorMetadata, ValidatorRegistrationError, ValidatorTarget,
        },
    };
    use alloc::{sync::Arc, vec, vec::Vec};
    use core::sync::atomic::{AtomicUsize, Ordering};
    use layerstack::edit::EditTarget;
    use layerstack::{
        InMemoryStore, Layer, LayerId, PathId, PrimSpec, Stage, StageOptions, Time, Value,
    };

    struct Naming {
        id: Arc<str>,
        metadata_reads: Arc<AtomicUsize>,
    }
    impl Naming {
        fn new(id: &str) -> Self {
            Self {
                id: Arc::from(id),
                metadata_reads: Arc::new(AtomicUsize::new(0)),
            }
        }
    }
    impl Validator for Naming {
        fn metadata(&self) -> ValidatorMetadata {
            self.metadata_reads.fetch_add(1, Ordering::Relaxed);
            ValidatorMetadata {
                time_domain: RuleTimeDomain::RequestedTimes,
                ..ValidatorMetadata::new(&self.id, "Require good prim names", ValidatorDomain::Prim)
            }
        }
        fn validate(
            &self,
            scene: &Scene<'_>,
            target: ValidatorTarget,
            times: &[Time],
            output: &mut Vec<CustomValidationProblem>,
        ) -> Result<(), ValidatorFailure> {
            let ValidatorTarget::Prim(path) = target else {
                panic!("unexpected stage target")
            };
            let tokens = scene.store().tokens();
            let name = scene
                .store()
                .paths()
                .resolve(path)
                .segments()
                .last()
                .map(|t| tokens.resolve(*t))
                .unwrap();
            if name.starts_with("Bad") {
                let source = scene
                    .prim(path)
                    .unwrap()
                    .prim_stack()
                    .into_iter()
                    .next()
                    .map(|(layer, spec)| ValidationSource {
                        layer,
                        spec: Some(spec),
                    });
                for &time in times {
                    output.push(CustomValidationProblem {
                        severity: Severity::Error,
                        related: Vec::new(),
                        site: ValidationSite {
                            prim: Some(path),
                            property: None,
                            source: source.clone(),
                        },
                        time: Some(time),
                        code: Arc::from("invalid-name"),
                        message: Arc::from("Prim name starts with Bad"),
                        details: Some(Value::String(Arc::from(name))),
                    });
                }
            }
            Ok(())
        }
    }
    struct StageFailure {
        fail: bool,
        invalid_time: bool,
    }
    impl Validator for StageFailure {
        fn metadata(&self) -> ValidatorMetadata {
            ValidatorMetadata::new("studio:stage-check", "Stage check", ValidatorDomain::Stage)
        }
        fn validate(
            &self,
            scene: &Scene<'_>,
            target: ValidatorTarget,
            times: &[Time],
            output: &mut Vec<CustomValidationProblem>,
        ) -> Result<(), ValidatorFailure> {
            assert_eq!(target, ValidatorTarget::Stage);
            assert_eq!(times, [Time::Default, Time::at(2.)]);
            output.push(CustomValidationProblem {
                severity: Severity::Warning,
                related: Vec::new(),
                site: ValidationSite {
                    prim: None,
                    property: None,
                    source: scene
                        .stage()
                        .root_layer()
                        .map(|layer| ValidationSource { layer, spec: None }),
                },
                time: self.invalid_time.then(|| Time::at(f64::NAN)),
                code: Arc::from("stage-invariant"),
                message: Arc::from("Stage invariant failed"),
                details: None,
            });
            if self.fail {
                Err(ValidatorFailure {
                    code: Arc::from("unavailable-engine"),
                    message: Arc::from("Engine unavailable"),
                })
            } else {
                Ok(())
            }
        }
    }
    fn fixture() -> (InMemoryStore, Stage, [PathId; 3]) {
        let mut store = InMemoryStore::default();
        let root = store.path("/Root");
        let bad = store.path("/Root/BadChild");
        let outside = store.path("/BadOutside");
        let mut layer = Layer::new(LayerId(1));
        layer.set_default_prim(Some(store.tokens().intern("Root")));
        for path in [root, bad, outside] {
            layer.insert_prim(path, PrimSpec::def());
        }
        store.insert_layer(layer);
        let schemas = crate::openusd(store.tokens());
        let stage = Stage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(Arc::new(schemas)),
                ..StageOptions::default()
            },
        );
        (store, stage, [root, bad, outside])
    }
    #[test]
    fn public_custom_rule_has_shared_scope_times_source_and_clone() {
        let (store, stage, [root, bad, _]) = fixture();
        let scene = Scene::new(&stage, &store);
        let mut context = ValidationContext::new([BuiltinRule::DefaultPrim]);
        let naming = Arc::new(Naming::new("studio:names"));
        context.add_validator(naming.clone()).unwrap();
        let clone = context.clone();
        let report = context
            .validate(
                &scene,
                ValidationScope::Subtree(root),
                &[Time::at(2.), Time::Default, Time::at(2.)],
            )
            .unwrap();
        assert_eq!(report.times, [Time::Default, Time::at(2.)]);
        assert!(report.is_complete());
        assert!(!report.is_valid());
        assert_eq!(report.work.prims, 2);
        assert_eq!(report.work.custom_invocations, 2);
        assert_eq!(report.work.rule_invocations, 2); // stage check excluded by subtree scope
        assert_eq!(report.problems.len(), 2);
        for finding in &report.problems {
            assert_eq!(finding.rule, ValidatorId::Custom(Arc::from("studio:names")));
            assert_eq!(finding.site.prim, Some(bad));
            assert_eq!(finding.site.source.as_ref().unwrap().layer, LayerId(1));
            assert!(finding.site.source.as_ref().unwrap().spec.is_some());
            assert!(
                matches!(&finding.kind, ValidationProblemKind::Finding { code, details: Some(Value::String(name)), .. }
                if &**code == "invalid-name" && &**name == "BadChild")
            );
        }
        assert_eq!(
            clone
                .validate(&scene, ValidationScope::Subtree(root), &report.times)
                .unwrap(),
            report
        );
        assert_eq!(naming.metadata_reads.load(Ordering::Relaxed), 1);
        assert!(
            context
                .validate(&scene, ValidationScope::Prim(root), &[Time::Default])
                .unwrap()
                .is_valid()
        );
        assert_eq!(
            context.registered_validators().next().unwrap().time_domain,
            RuleTimeDomain::RequestedTimes
        );
    }
    #[test]
    fn registration_is_atomic_and_reports_ignore_registration_order() {
        let (store, stage, [root, _, _]) = fixture();
        let scene = Scene::new(&stage, &store);
        let mut a = ValidationContext::new([]);
        let mut b = ValidationContext::new([]);
        for id in ["studio:z-names", "studio:a-names"] {
            a.add_validator(Arc::new(Naming::new(id))).unwrap();
        }
        for id in ["studio:a-names", "studio:z-names"] {
            b.add_validator(Arc::new(Naming::new(id))).unwrap();
        }
        let before = a.registered_validators().cloned().collect::<Vec<_>>();
        assert_eq!(
            a.add_validator(Arc::new(Naming::new("studio:a-names"))),
            Err(ValidatorRegistrationError::DuplicateId(Arc::from(
                "studio:a-names"
            )))
        );
        for id in ["", "unnamespaced", ":name", "namespace:", "studio:bad name"] {
            assert_eq!(
                a.add_validator(Arc::new(Naming::new(id))),
                Err(ValidatorRegistrationError::InvalidId(Arc::from(id)))
            );
        }
        assert_eq!(
            a.registered_validators().cloned().collect::<Vec<_>>(),
            before
        );
        assert_eq!(
            a.validate(
                &scene,
                ValidationScope::Subtree(root),
                &[Time::at(2.), Time::Default]
            )
            .unwrap(),
            b.validate(
                &scene,
                ValidationScope::Subtree(root),
                &[Time::Default, Time::at(2.)]
            )
            .unwrap()
        );
        let mut clone = a.clone();
        clone
            .add_validator(Arc::new(Naming::new("other:names")))
            .unwrap();
        assert_eq!(a.registered_validators().len(), 2);
        assert_eq!(clone.registered_validators().len(), 3);
    }
    #[test]
    fn failed_callbacks_discard_local_findings_and_continue_other_rules() {
        let (store, stage, [root, _, _]) = fixture();
        let scene = Scene::new(&stage, &store);
        let mut context = ValidationContext::new([BuiltinRule::DefaultPrim]);
        context
            .add_validator(Arc::new(Naming::new("studio:names")))
            .unwrap();
        context
            .add_validator(Arc::new(StageFailure {
                fail: true,
                invalid_time: false,
            }))
            .unwrap();
        let report = context
            .validate(
                &scene,
                ValidationScope::Stage,
                &[Time::Default, Time::at(2.)],
            )
            .unwrap();
        assert!(!report.is_complete());
        assert!(!report.is_valid());
        assert_eq!(report.work.custom_invocations, 4); // three prims and one stage
        assert_eq!(report.work.rule_invocations, 5);
        assert_eq!(report.problems.len(), 4); // only naming, two names at two times
        assert_eq!(report.failures.len(), 1);
        assert_eq!(
            report.failures[0].rule,
            ValidatorId::Custom(Arc::from("studio:stage-check"))
        );
        assert_eq!(report.failures[0].target, ValidatorTarget::Stage);
        assert!(matches!(
            &report.failures[0].failure,
            ExecutionFailure::Validator(failure) if &*failure.code == "unavailable-engine"
        ));
        let scoped = context
            .validate(&scene, ValidationScope::Prim(root), &[Time::Default])
            .unwrap();
        assert!(scoped.is_complete());
        assert!(scoped.is_valid());
        assert_eq!(scoped.work.custom_invocations, 1);
    }
    #[test]
    fn malformed_diagnostic_times_are_execution_failures() {
        let (store, stage, _) = fixture();
        let scene = Scene::new(&stage, &store);
        let mut context = ValidationContext::new([]);
        context
            .add_validator(Arc::new(StageFailure {
                fail: false,
                invalid_time: true,
            }))
            .unwrap();
        let report = context
            .validate(
                &scene,
                ValidationScope::Stage,
                &[Time::Default, Time::at(2.)],
            )
            .unwrap();
        assert!(report.problems.is_empty());
        assert!(!report.is_complete());
        assert!(!report.is_valid());
        assert_eq!(report.failures[0].failure, ExecutionFailure::NonFiniteTime);
        assert_eq!(
            report.rules,
            vec![ValidatorId::Custom(Arc::from("studio:stage-check"))]
        );
    }

    /// A prim check limited to a schema type, a layer check and a fixer,
    /// through the public surface alone.
    struct Scoped {
        metadata: ValidatorMetadata,
    }
    impl Validator for Scoped {
        fn metadata(&self) -> ValidatorMetadata {
            self.metadata.clone()
        }
        fn validate(
            &self,
            scene: &Scene<'_>,
            target: ValidatorTarget,
            _: &[Time],
            output: &mut Vec<CustomValidationProblem>,
        ) -> Result<(), ValidatorFailure> {
            let site = match target {
                ValidatorTarget::Prim(prim) => ValidationSite::prim(scene, prim),
                ValidatorTarget::Layer(layer) => ValidationSite::layer(layer),
                _ => ValidationSite::stage(),
            };
            output.push(CustomValidationProblem::new(
                Severity::Info,
                site,
                "Seen",
                "visited",
            ));
            Ok(())
        }
        fn can_fix(&self, _: &FixerMetadata, problem: &ValidationProblem, _: &Scene<'_>) -> bool {
            problem.site.prim.is_some()
        }
        fn fix(
            &self,
            _: &FixerMetadata,
            problem: &ValidationProblem,
            edit: &mut SchemaEdit<'_>,
        ) -> Result<(), FixError> {
            edit.apply_api(problem.site.prim.unwrap(), "MaterialBindingAPI", None)?;
            Ok(())
        }
    }
    #[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
    #[test]
    fn schema_types_limit_prim_checks_and_layer_checks_visit_used_layers() {
        let mut store = InMemoryStore::default();
        let (mesh, xform) = (store.path("/Mesh"), store.path("/Xform"));
        let mut root = Layer::new(LayerId(1));
        root.sublayers_mut()
            .push(layerstack::SublayerEntry::new(LayerId(2)));
        root.insert_prim(
            mesh,
            PrimSpec::def().with_type_name(store.tokens().intern("Mesh")),
        );
        root.insert_prim(
            xform,
            PrimSpec::def().with_type_name(store.tokens().intern("Xform")),
        );
        store.insert_layer(root);
        store.insert_layer(Layer::new(LayerId(2)));
        let schemas = crate::openusd(store.tokens());
        let stage = Stage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(Arc::new(schemas)),
                ..StageOptions::default()
            },
        );
        let scene = Scene::new(&stage, &store);
        let mut context = ValidationContext::new([]);
        context
            .add_validator(Arc::new(Scoped {
                metadata: ValidatorMetadata {
                    schema_types: vec![Arc::from("Gprim")],
                    fixers: vec![FixerMetadata::new("Bind", "Binds", Some("Seen"))],
                    ..ValidatorMetadata::new("studio:gprims", "Gprims", ValidatorDomain::Prim)
                },
            }))
            .unwrap();
        context
            .add_validator(Arc::new(Scoped {
                metadata: ValidatorMetadata::new("studio:layers", "Layers", ValidatorDomain::Layer),
            }))
            .unwrap();
        let report = context
            .validate(&scene, ValidationScope::Stage, &[Time::Default])
            .unwrap();
        assert!(report.is_valid(), "remarks leave a report valid");
        assert_eq!(report.problems_of(Severity::Info).count(), 3);
        let sites: Vec<_> = report
            .problems
            .iter()
            .map(|p| {
                (
                    p.identifier(),
                    p.site.prim,
                    p.site.source.as_ref().map(|s| s.layer),
                )
            })
            .collect();
        assert_eq!(
            sites,
            [
                ("studio:gprims.Seen".into(), Some(mesh), Some(LayerId(1))),
                ("studio:layers.Seen".into(), None, Some(LayerId(1))),
                ("studio:layers.Seen".into(), None, Some(LayerId(2))),
            ]
        );
        // A subtree run checks no layers.
        let subtree = context
            .validate(&scene, ValidationScope::Subtree(xform), &[Time::Default])
            .unwrap();
        assert_eq!(subtree.work.custom_invocations, 0);
        // The custom fixer is listed for its code and collects its edit.
        let problem = &report.problems[0];
        let fixers = context.fixers(problem);
        assert_eq!(fixers.len(), 1);
        assert!(context.can_fix(problem, "Bind", &scene));
        assert!(!context.can_fix(problem, "Other", &scene));
        assert!(context.fixers(&report.problems[1]).is_empty());
        let mut edit =
            SchemaEdit::new(&stage, &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
        assert_eq!(
            context.fix(problem, "Other", &mut edit),
            Err(FixError::UnknownFixer(Arc::from("Other")))
        );
        context.fix(problem, "Bind", &mut edit).unwrap();
        assert!(!edit.finish().is_empty());
    }
    #[test]
    fn fixer_names_are_unique_per_validator() {
        let mut context = ValidationContext::new([]);
        let fixer = FixerMetadata::new("Same", "Fixes", None);
        assert_eq!(
            context.add_validator(Arc::new(Scoped {
                metadata: ValidatorMetadata {
                    fixers: vec![fixer.clone(), fixer],
                    ..ValidatorMetadata::new("studio:twice", "Twice", ValidatorDomain::Prim)
                },
            })),
            Err(ValidatorRegistrationError::DuplicateFixer(Arc::from(
                "Same"
            )))
        );
    }
    #[test]
    fn built_in_rules_declare_distinct_identifiers_found_by_name() {
        let builtins = ValidationContext::builtins();
        for (at, rule) in builtins.iter().enumerate() {
            assert!(
                builtins[..at]
                    .iter()
                    .all(|other| other.identifier() != rule.identifier()),
                "{rule:?}"
            );
            assert_eq!(ValidationContext::builtin(rule.identifier()), Some(*rule));
            assert_eq!(ValidationContext::builtin(rule.name()), Some(*rule));
            assert!(!rule.keywords().is_empty() && !rule.description().is_empty());
            let metadata = rule.metadata();
            assert_eq!(&*metadata.id, rule.identifier());
            assert_eq!(metadata.domain, rule.domain());
        }
        #[cfg(all(feature = "usd-geom", feature = "usd-shade"))]
        {
            let geometry: Vec<_> = builtins
                .iter()
                .filter(|rule| rule.has_keyword("UsdGeomSubset"))
                .map(|rule| rule.identifier())
                .collect();
            assert_eq!(
                geometry,
                [
                    "usdGeomValidators:SubsetFamilies",
                    "usdGeomValidators:SubsetParentIsImageable",
                    "usdShadeValidators:SubsetMaterialBindFamilyName",
                    "usdShadeValidators:SubsetsMaterialBindFamily",
                ]
            );
        }
    }
    #[test]
    fn custom_validators_may_not_take_a_built_in_identifier() {
        let mut context = ValidationContext::new([BuiltinRule::DefaultPrim]);
        let id = BuiltinRule::DefaultPrim.identifier();
        assert_eq!(
            context.add_validator(Arc::new(Scoped {
                metadata: ValidatorMetadata::new(id, "Again", ValidatorDomain::Stage),
            })),
            Err(ValidatorRegistrationError::DuplicateId(Arc::from(id)))
        );
        assert_eq!(context.registered_validators().len(), 0);
    }
    /// A prim validator runs once for each of its schema types the prim
    /// matches, a multiple-apply schema's bare name matches no applied
    /// instance, and a name no schema has is a failure, as in OpenUSD.
    #[cfg(feature = "usd-geom")]
    #[test]
    fn schema_types_dispatch_as_openusd_does() {
        let mut store = InMemoryStore::default();
        let mesh = store.path("/Mesh");
        let mut root = Layer::new(LayerId(1));
        let collection = store.tokens().intern("CollectionAPI:selection");
        let motion = store.tokens().intern("MotionAPI");
        root.insert_prim(
            mesh,
            PrimSpec::def()
                .with_type_name(store.tokens().intern("Mesh"))
                .with_field(
                    store.tokens().intern("apiSchemas"),
                    layerstack::FieldValue::from(layerstack::ListOp::explicit(vec![
                        collection, motion,
                    ])),
                ),
        );
        store.insert_layer(root);
        let schemas = crate::openusd(store.tokens());
        let stage = Stage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(Arc::new(schemas)),
                ..StageOptions::default()
            },
        );
        let scene = Scene::new(&stage, &store);
        let run = |types: &[&str]| {
            let mut context = ValidationContext::new([]);
            context
                .add_validator(Arc::new(Scoped {
                    metadata: ValidatorMetadata {
                        schema_types: types.iter().map(|&t| Arc::from(t)).collect(),
                        ..ValidatorMetadata::new("studio:typed", "Typed", ValidatorDomain::Prim)
                    },
                }))
                .unwrap();
            context
                .validate(&scene, ValidationScope::Stage, &[Time::Default])
                .unwrap()
        };
        assert!(scene.has_api(mesh, "CollectionAPI", None));
        assert_eq!(run(&["Mesh", "Gprim"]).work.custom_invocations, 2);
        assert_eq!(run(&["Mesh", "Xform"]).work.custom_invocations, 1);
        assert_eq!(run(&["CollectionAPI"]).work.custom_invocations, 0);
        assert_eq!(run(&["MotionAPI"]).work.custom_invocations, 1);
        assert_eq!(run(&["MotionAPI\0suffix"]).work.custom_invocations, 0);
        assert_eq!(
            run(&["Gprim", "MotionAPI", "Mesh"]).work.custom_invocations,
            3
        );
        let unknown = run(&["Mesh", "UsdGeomBoundable"]);
        assert_eq!(unknown.work.custom_invocations, 0);
        assert_eq!(
            unknown.failures[0].failure,
            ExecutionFailure::UnknownSchemaType(Arc::from("UsdGeomBoundable"))
        );
    }
}

/// An overlay declares a schema attribute with another type than the
/// schema's: the finding names the composed declaration and the schema's
/// type apart, and is the overlay's alone.
#[cfg(feature = "usd-geom")]
#[test]
fn overlay_type_conflicts_name_declared_and_schema_types_per_layer() {
    let mut store = setup();
    let sphere = store.path("/Ball");
    let (radius, sphere_type) = (
        store.tokens().intern("radius"),
        store.tokens().intern("Sphere"),
    );
    let mut overlay = Layer::new(LayerId(1));
    overlay
        .sublayers_mut()
        .push(layerstack::SublayerEntry::new(LayerId(2)));
    overlay.insert_prim(
        sphere,
        PrimSpec::over().with_property(radius, attr("float", Value::Float(3.))),
    );
    let mut basis = Layer::new(LayerId(2));
    basis.insert_prim(
        sphere,
        PrimSpec::def()
            .with_type_name(sphere_type)
            .with_property(radius, attr("double", Value::Double(2.))),
    );
    store.insert_layer(overlay);
    store.insert_layer(basis);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let report = ValidationContext::new([BuiltinRule::AttributeTypes])
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    let name = |t: &Option<AttributeTypeName>| t.as_ref().map(|t| String::from(&*t.name));
    let [problem] = report.problems.as_slice() else {
        panic!("one problem: {report:?}")
    };
    let ValidationProblemKind::AttributeTypeMismatch {
        expected,
        declared,
        schema,
        authored,
    } = &problem.kind
    else {
        panic!("a type mismatch: {problem:?}")
    };
    assert_eq!(name(expected).as_deref(), Some("double"));
    assert_eq!(name(schema).as_deref(), Some("double"));
    assert_eq!(
        name(declared).as_deref(),
        Some("float"),
        "the overlay declares the strongest"
    );
    assert_eq!(name(authored).as_deref(), Some("float"));
    assert_eq!(report.problems_authored_in(LayerId(1)).count(), 1);
    assert_eq!(report.problems_authored_in(LayerId(2)).count(), 0);
    // A typed read skips the overlay's value at the default time, as
    // OpenUSD's `Get<double>` does, which is why the finding matters.
    let value = stage
        .view(&store)
        .attribute("/Ball.radius")
        .unwrap()
        .value::<f64>(Time::Default);
    assert_eq!(value, Some(2.));
}
#[cfg(feature = "usd-geom")]
#[test]
fn tokens_outside_allowed_tokens_are_reported_with_the_allowed_set() {
    let mut store = setup();
    let rock = store.path("/Rock");
    let xform = store.tokens().intern("Xform");
    let (purpose, visibility, tags) = (
        store.tokens().intern("purpose"),
        store.tokens().intern("visibility"),
        store.tokens().intern("rock:tags"),
    );
    let allowed_key = store.tokens().intern("allowedTokens");
    let token = |store: &mut InMemoryStore, name: &str| Value::Token(store.tokens().intern(name));
    let tag_set = Value::array_from_iter(
        [token(&mut store, "mossy"), token(&mut store, "smooth")],
        None,
    );
    let tag_values = Value::array_from_iter(
        [token(&mut store, "smooth"), token(&mut store, "crumbly")],
        None,
    );
    let mut spec = PrimSpec::def().with_type_name(xform);
    // The schema's `allowedTokens`: a uniform attribute, checked once.
    spec.set_property(
        purpose,
        attr("token", token(&mut store, "crumbly")).uniform(),
    );
    // A varying one, at each requested time.
    spec.set_property(
        visibility,
        PropertySpec::typed_attribute(PropertyType::parse("token").unwrap())
            .with_default(token(&mut store, "inherited"))
            .with_time_samples(vec![(2.0, token(&mut store, "hidden"))]),
    );
    // Authored `allowedTokens` on a token array with no schema.
    spec.set_property(
        tags,
        PropertySpec::typed_attribute(PropertyType::parse("token[]").unwrap())
            .custom()
            .with_default(tag_values)
            .with_metadata(allowed_key, tag_set),
    );
    let mut layer = Layer::new(LayerId(1));
    layer.insert_prim(rock, spec);
    store.insert_layer(layer);
    let stage = stage(&mut store);
    let scene = Scene::new(&stage, &store);
    let report = ValidationContext::new([BuiltinRule::AllowedTokens])
        .validate(
            &scene,
            ValidationScope::Stage,
            &[Time::Default, Time::at(2.0)],
        )
        .unwrap();
    let found: Vec<_> = report
        .problems
        .iter()
        .map(|problem| {
            let ValidationProblemKind::DisallowedToken {
                value,
                index,
                allowed,
            } = &problem.kind
            else {
                panic!("{problem:?}");
            };
            assert_eq!(problem.site.prim, Some(rock));
            assert_eq!(
                problem.site.source.as_ref().map(|s| s.layer),
                Some(LayerId(1))
            );
            let allowed: Vec<&str> = allowed.iter().map(|t| &**t).collect();
            (
                store.tokens().resolve(problem.site.property.unwrap()),
                problem.time,
                &**value,
                *index,
                allowed,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "purpose",
                None,
                "crumbly",
                None,
                vec!["default", "render", "proxy", "guide"]
            ),
            (
                "rock:tags",
                Some(Time::Default),
                "crumbly",
                Some(1),
                vec!["mossy", "smooth"]
            ),
            (
                "rock:tags",
                Some(Time::at(2.0)),
                "crumbly",
                Some(1),
                vec!["mossy", "smooth"]
            ),
            (
                "visibility",
                Some(Time::at(2.0)),
                "hidden",
                None,
                vec!["inherited", "invisible"]
            ),
        ]
    );
    assert_eq!(report.work.token_values, 5);
    assert_eq!(
        alloc::string::ToString::to_string(&report.problems[1].display(&store)),
        "AllowedTokens: /Rock.rock:tags (authored at /Rock.rock:tags in layer 1) at the \
         default time: the token `crumbly` at index 1 is not one of its `allowedTokens` \
         [\"mossy\", \"smooth\"]"
    );
    // A layer the store names is written by its identifier, as OpenUSD writes it.
    store.set_layer_identifier(LayerId(1), "./rock.usda");
    assert!(
        alloc::string::ToString::to_string(&report.problems[1].display(&store)).starts_with(
            "AllowedTokens: /Rock.rock:tags (authored at /Rock.rock:tags in @./rock.usda@)"
        )
    );
    assert_eq!(
        BuiltinRule::AllowedTokens.time_domain(),
        RuleTimeDomain::RequestedTimes
    );
}

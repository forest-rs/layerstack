// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validators against OpenUSD's `UsdValidation`, case by case.
//!
//! `scripts/validators_oracle.py` composes each case's root layer, and its
//! session layer when it has one, runs OpenUSD's validators by name on the
//! stage, and records every error's identifier, type, sites and the
//! fixers that apply; a case with fixes applies them through the root
//! layer and validates again. The test runs the same built-in rules,
//! chosen by identifier, through `ValidationContext` and compares all of
//! it: the prims a run visits (no classes, overs or inactive prims;
//! instance proxies), `upAxis` and `metersPerUnit` from the session layer
//! as well as the root layer but the default prim from the root layer
//! alone, and `ApplyMaterialBindingAPI` collected through a `SchemaEdit`.
//!
//! A case with files beside its root layer is opened as a document over
//! them and validated with the document's resolver
//! (`validate_with_resolver`), so a rule that asks whether an asset is
//! there is answered as OpenUSD's resolver answers.
//!
//! A validator author adds cases to the script, regenerates the oracle and
//! lists any deliberate difference here, with its reason.

use crate::support::schema_scene as support;

use layerstack::{AssetResolver, EditTarget, FieldValue, LayerId, StageOptions, Time};
use layerstack_io::validation::PackageRule;
use layerstack_io::{
    Filesystem, ImportPolicy, IoError, IoErrorKind, LoadOptions, MemoryStorage, OpenOptions,
    StageDocument, Storage,
};
use layerstack_schemas::sdr::{
    ShaderDefinitionOptions, ShaderImplementation, ShaderNodeRegistry, parse_shader_definition_for,
    shader_source_requests,
};
use layerstack_schemas::validation::{
    CustomValidationProblem, ExecutionFailure, Severity, ValidationContext, ValidationProblem,
    ValidationProblemKind, ValidationScope, ValidationSite, Validator, ValidatorDomain,
    ValidatorFailure, ValidatorMetadata, ValidatorTarget,
};
use layerstack_schemas::{Scene, SchemaEdit};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

const ORACLE: &str = include_str!("../../fixtures/validators/oracle.json");

/// A deliberate difference from OpenUSD, in the case labelled `case`:
/// OpenUSD reports `openusd` and layerstack `layerstack` in its place (an
/// identifier and its sites), for `reason`.
struct Difference {
    case: &'static str,
    openusd: Option<(&'static str, &'static [&'static str])>,
    layerstack: Option<(&'static str, &'static [&'static str])>,
    #[allow(dead_code, reason = "documents the difference")]
    reason: &'static str,
}

/// Why layerstack reports a source no node is registered for.
const UNREGISTERED: &str = "OpenUSD parses a shader's source on its first lookup and reports \
    one it cannot parse; layerstack never parses, and reports that no node is registered for \
    the source, naming the request for the host to parse and register";

const DIFFERENCES: &[Difference] = &[
    Difference {
        case: "shaders against their shader nodes",
        openusd: Some((
            "usdShadeValidators:ShaderSdrCompliance.MissingSourceTypeInRegistry",
            &["/Look/Unparsed.info:glslfx:sourceAsset"],
        )),
        layerstack: Some((
            "usdShadeValidators:ShaderSdrCompliance.UnregisteredShaderSource",
            &["/Look/Unparsed.info:glslfx:sourceAsset"],
        )),
        reason: UNREGISTERED,
    },
    Difference {
        case: "shaders against their shader nodes",
        openusd: Some((
            "usdShadeValidators:ShaderSdrCompliance.MissingSourceTypeInRegistry",
            &["/Look/Code.info:osl:sourceCode"],
        )),
        layerstack: Some((
            "usdShadeValidators:ShaderSdrCompliance.UnregisteredShaderSource",
            &["/Look/Code.info:osl:sourceCode"],
        )),
        reason: UNREGISTERED,
    },
];

/// What layerstack reports in `case`: what OpenUSD reports, with the
/// [`DIFFERENCES`].
fn expected(case: &Case) -> Vec<Error> {
    let differences = || DIFFERENCES.iter().filter(|d| d.case == case.case);
    let mut expected: Vec<Error> = case
        .errors
        .iter()
        .filter(|error| {
            !differences().any(|d| {
                d.openusd
                    .is_some_and(|(id, sites)| id == error.identifier && sites == error.sites)
            })
        })
        .cloned()
        .collect();
    expected.extend(
        differences()
            .filter_map(|d| d.layerstack)
            .map(|(id, sites)| Error {
                identifier: id.into(),
                severity: "Error".into(),
                sites: sites.iter().map(|&site| site.into()).collect(),
                fixers: Vec::new(),
            }),
    );
    expected.sort();
    expected
}

/// The shader nodes a case's shaders are checked against: those OpenUSD
/// installs, and the node each source asset the case's files define
/// parses to, registered under its request's key, anchored by `resolver`
/// as the run anchors it.
fn shader_nodes(
    case: &Case,
    scene: &Scene<'_>,
    resolver: Option<&dyn AssetResolver>,
) -> Arc<ShaderNodeRegistry> {
    let mut registry = ShaderNodeRegistry::openusd();
    for request in shader_source_requests(scene) {
        let ShaderImplementation::SourceAsset(asset) = &request.implementation else {
            continue;
        };
        let name = asset.asset.asset_path.trim_start_matches("./");
        let Some(text) = case.files.get(name).filter(|_| name.ends_with(".usda")) else {
            continue;
        };
        let (store, live) = support::session_scene(text, None);
        let definitions = Scene::new(live.stage(), &store);
        let options = ShaderDefinitionOptions::new().with_definition_uri(name);
        let Some(node) = parse_shader_definition_for(&definitions, asset, &options)
            .nodes
            .pop()
        else {
            continue;
        };
        let key = match resolver {
            Some(resolver) => request.implementation.clone().anchored_by(resolver),
            None => request.implementation.clone(),
        };
        let ShaderImplementation::SourceAsset(key) = key else {
            continue;
        };
        registry.register_source(key.key(), node);
    }
    Arc::new(registry)
}

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    cases: Vec<Case>,
    #[serde(default)]
    package_cases: Vec<PackageCase>,
}

#[derive(Deserialize)]
struct Case {
    case: String,
    validators: Vec<String>,
    root: String,
    session: Option<String>,
    errors: Vec<Error>,
    /// OpenUSD's messages, sorted, for the cases that pin them.
    #[serde(default)]
    messages: Option<Vec<String>>,
    #[serde(default)]
    fixed: Option<BTreeMap<String, Fixed>>,
    #[serde(default)]
    after_fixes: Option<Vec<Error>>,
    /// Files beside the root layer, `root.usda`, by name.
    #[serde(default)]
    files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Error {
    identifier: String,
    #[serde(rename = "type")]
    severity: String,
    sites: Vec<String>,
    fixers: Vec<String>,
}

#[derive(Deserialize)]
struct Fixed {
    fixer: String,
    api_schemas: Vec<String>,
}

/// A site as the oracle writes it: the property or prim path, `/` for the
/// stage; for a layer, `@root` or `@session` and the spec path it names.
fn site(scene: &Scene<'_>, site: &ValidationSite) -> String {
    let (paths, tokens) = (scene.store().paths(), scene.store().tokens());
    match (site.prim, site.property, &site.source) {
        (Some(prim), Some(property), _) => layerstack::PropertyPath::new(prim, property)
            .display(paths, tokens)
            .to_string(),
        (Some(prim), None, _) => paths.display(prim, tokens),
        (None, _, Some(source)) => {
            let layer = if Some(source.layer) == scene.stage().root_layer() {
                "@root"
            } else {
                "@session"
            };
            match &source.spec {
                Some(spec) => format!("{layer}<{}>", spec.display(paths, tokens)),
                None => layer.into(),
            }
        }
        (None, _, None) => "/".into(),
    }
}

fn errors(
    context: &ValidationContext,
    scene: &Scene<'_>,
    resolver: Option<&dyn AssetResolver>,
) -> (Vec<Error>, Vec<ValidationProblem>) {
    let times = [Time::Default];
    let report = match resolver {
        Some(resolver) => {
            context.validate_with_resolver(scene, ValidationScope::Stage, &times, resolver)
        }
        None => context.validate(scene, ValidationScope::Stage, &times),
    }
    .unwrap();
    assert!(report.is_complete(), "{:?}", report.failures);
    let mut errors: Vec<Error> = report
        .problems
        .iter()
        .map(|problem| Error {
            identifier: problem.identifier(),
            severity: match problem.severity {
                Severity::Error => "Error",
                Severity::Warning => "Warn",
                _ => "Info",
            }
            .into(),
            sites: core::iter::once(&problem.site)
                .chain(&problem.related)
                .map(|s| site(scene, s))
                .collect(),
            fixers: context
                .fixers(problem)
                .iter()
                .filter(|fixer| context.can_fix(problem, &fixer.name, scene))
                .map(|fixer| fixer.name.to_string())
                .collect(),
        })
        .collect();
    errors.sort();
    (errors, report.problems)
}

/// A problem's message, as OpenUSD's `UsdValidationError::GetMessage`.
fn message(problem: &ValidationProblem) -> String {
    match &problem.kind {
        ValidationProblemKind::Finding { message, .. } => message.to_string(),
        other => panic!("{other:?}"),
    }
}

/// `case`'s root layer and the files beside it, opened as a document.
fn document(case: &Case) -> StageDocument<MemoryStorage> {
    let mut storage = MemoryStorage::new();
    storage.insert("root.usda", case.root.as_bytes()).unwrap();
    for (name, text) in &case.files {
        storage.insert(name, text.as_bytes()).unwrap();
    }
    let options = OpenOptions::default().with_schemas(layerstack_schemas::openusd);
    StageDocument::open(storage, "root.usda", options).unwrap()
}

#[test]
fn validators_report_what_openusd_reports() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    for case in &oracle.cases {
        let context = |scene: &Scene<'_>, resolver: Option<&dyn AssetResolver>| {
            ValidationContext::new(case.validators.iter().map(|name| {
                ValidationContext::builtin(name).unwrap_or_else(|| panic!("no built-in {name}"))
            }))
            .with_shader_nodes(shader_nodes(case, scene, resolver))
        };
        if !case.files.is_empty() {
            assert!(
                case.session.is_none() && case.fixed.is_none(),
                "{}",
                case.case
            );
            let document = document(case);
            let scene = Scene::new(document.stage().stage(), document.store());
            let locations = document.layer_locations();
            let context = context(&scene, Some(&locations));
            let (found, _) = errors(&context, &scene, Some(&locations));
            assert_eq!(found, expected(case), "{}", case.case);
            continue;
        }
        let (mut store, mut live) = support::session_scene(&case.root, case.session.as_deref());
        let scene = Scene::new(live.stage(), &store);
        let context = context(&scene, None);
        let (found, problems) = errors(&context, &scene, None);
        assert_eq!(found, expected(case), "{}", case.case);
        if let Some(messages) = &case.messages {
            let mut found: Vec<String> = problems.iter().map(message).collect();
            found.sort();
            assert_eq!(&found, messages, "{}", case.case);
        }
        let Some(fixed) = &case.fixed else {
            continue;
        };
        let mut edit =
            SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
        for problem in &problems {
            for fixer in context.fixers(problem) {
                context.fix(problem, &fixer.name, &mut edit).unwrap();
            }
        }
        let transaction = edit.finish();
        assert_eq!(transaction.layers(), [LayerId(1)], "{}", case.case);
        live.apply(&mut store, &transaction).unwrap();
        let scene = Scene::new(live.stage(), &store);
        for (path, fixed) in fixed {
            let prim = store
                .paths()
                .lookup(&layerstack::Path::parse_absolute(path, store.tokens()).unwrap())
                .unwrap();
            assert_eq!(fixed.fixer, "ApplyMaterialBindingAPI");
            // What the fixer authored on the root layer, not only what composes.
            let api_schemas = store.tokens().lookup("apiSchemas").unwrap();
            let authored: Vec<&str> = match store
                .layer(LayerId(1))
                .and_then(|layer| layer.prim(prim))
                .and_then(|spec| spec.field(api_schemas))
            {
                Some(FieldValue::TokenListOp(op)) => op
                    .apply_to(&[])
                    .into_iter()
                    .map(|name| store.tokens().resolve(name))
                    .collect(),
                other => panic!("{}: {path} authors {other:?}", case.case),
            };
            assert_eq!(authored, fixed.api_schemas, "{}: {path}", case.case);
        }
        let (after, _) = errors(&context, &scene, None);
        assert_eq!(Some(&after), case.after_fixes.as_ref(), "{}", case.case);
    }
}

/// `usdValidation:CompositionErrorTest` is a stage validator: a prim run
/// does not report the prim's composition errors, a stage run does.
#[test]
fn composition_errors_are_reported_by_a_stage_run_alone() {
    let root = "#usda 1.0\ndef \"P\" (\n    references = </Missing>\n)\n{\n}\n";
    let (store, live) = support::session_scene(root, None);
    let scene = Scene::new(live.stage(), &store);
    let context =
        ValidationContext::new([
            ValidationContext::builtin("usdValidation:CompositionErrorTest").unwrap(),
        ]);
    let stage = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert_eq!(
        stage.problems.iter().map(|p| p.code()).collect::<Vec<_>>(),
        ["CompositionError"]
    );
    let prim = store
        .paths()
        .lookup(&layerstack::Path::parse_absolute("/P", store.tokens()).unwrap())
        .unwrap();
    for scope in [ValidationScope::Prim(prim), ValidationScope::Subtree(prim)] {
        let report = context.validate(&scene, scope, &[Time::Default]).unwrap();
        assert!(report.problems.is_empty(), "{scope:?}");
    }
}

/// A layer validator visits every layer the stage uses, the value clips it
/// has read among them, as OpenUSD's `GetUsedLayers()` lists them.
#[test]
fn layer_validators_visit_clip_layers() {
    struct Layers;
    impl Validator for Layers {
        fn metadata(&self) -> ValidatorMetadata {
            ValidatorMetadata::new("studio:layers", "Every layer", ValidatorDomain::Layer)
        }
        fn validate(
            &self,
            _: &Scene<'_>,
            target: ValidatorTarget,
            _: &[Time],
            output: &mut Vec<CustomValidationProblem>,
        ) -> Result<(), ValidatorFailure> {
            if let ValidatorTarget::Layer(layer) = target {
                output.push(CustomValidationProblem::new(
                    Severity::Info,
                    ValidationSite::layer(layer),
                    "Seen",
                    "seen",
                ));
            }
            Ok(())
        }
    }
    let mut storage = MemoryStorage::new();
    for (identifier, text) in [
        (
            "root.usda",
            "#usda 1.0\ndef \"Clipped\" (\n    clips = {\n        dictionary default = {\n            \
             double2[] active = [(0, 0)]\n            asset[] assetPaths = [@clip.usda@]\n            \
             string primPath = \"/C\"\n            double2[] times = [(0, 0), (10, 10)]\n        }\n    \
             }\n)\n{\n    double size\n}\n",
        ),
        (
            "clip.usda",
            "#usda 1.0\ndef \"C\"\n{\n    double size.timeSamples = {\n        0: 1,\n        10: 2,\n    }\n}\n",
        ),
    ] {
        storage.insert(identifier, text.as_bytes()).unwrap();
    }
    let mut doc = StageDocument::open(storage, "root.usda", StageOptions::default()).unwrap();
    // Preparing a sample's query reads the clip, which makes it resident.
    let size =
        layerstack::PropertyPath::parse("/Clipped.size", doc.store().tokens(), doc.store().paths())
            .unwrap();
    assert!(
        doc.prepare_clip_query(size, Time::at(5.0), 8, 32)
            .plan
            .is_complete()
    );
    let stage = doc.stage().stage();
    let clip = doc
        .find_layer_named("clip.usda")
        .unwrap()
        .expect("clip read");
    assert!(stage.used_layers(true).contains(&clip));
    assert!(!stage.used_layers(false).contains(&clip));
    let mut context = ValidationContext::new([]);
    context.add_validator(Arc::new(Layers)).unwrap();
    let report = context
        .validate(
            &Scene::new(stage, doc.store()),
            ValidationScope::Stage,
            &[Time::Default],
        )
        .unwrap();
    let seen: Vec<_> = report
        .problems
        .iter()
        .filter_map(|p| p.site.source.as_ref().map(|s| s.layer))
        .collect();
    assert!(seen.contains(&clip), "{seen:?}");
}

/// A stage opened from a file of `fixtures/validators/packages`.
#[derive(Deserialize)]
struct PackageCase {
    case: String,
    validators: Vec<String>,
    root: String,
    errors: Vec<PackageError>,
}

/// One of OpenUSD's errors on a package case, with its message; files
/// are named relative to the package fixtures, and a layer site other
/// than the root by its identifier (`@compressed.usdz`).
#[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct PackageError {
    identifier: String,
    message: String,
    #[serde(rename = "type")]
    severity: String,
    sites: Vec<String>,
}

/// The package fixtures; under WASI, relative to the preopened crate
/// directory.
fn packages() -> std::path::PathBuf {
    if cfg!(target_os = "wasi") {
        return "fixtures/validators/packages".into();
    }
    layerstack_conformance::workspace_root()
        .join("layerstack_conformance/fixtures/validators/packages")
}

/// `message` with each file path relative to the package fixtures, as the
/// oracle writes it. Separators become `/` first, so a Windows checkout's
/// paths match the spelling the oracle recorded.
fn relative(message: &str) -> String {
    const DIRECTORY: &str = "fixtures/validators/packages/";
    message
        .split('\'')
        .map(|part| {
            let part = part.replace('\\', "/");
            part.find(DIRECTORY)
                .map_or(part.clone(), |at| part[at + DIRECTORY.len()..].to_owned())
        })
        .collect::<Vec<_>>()
        .join("'")
}

/// A package case's document, opened with recovery, as OpenUSD opens a
/// stage whose dependency fails to read and a package that breaks a USDZ
/// constraint.
fn open_package_case(root: &str) -> StageDocument<Filesystem> {
    let storage = Filesystem::new(packages(), []).unwrap();
    let options = OpenOptions {
        loading: LoadOptions {
            import_policy: ImportPolicy::AllowRecovery,
            ..LoadOptions::default()
        },
        ..OpenOptions::default()
    };
    StageDocument::open(storage, root, options).unwrap_or_else(|e| panic!("{root}: {e}"))
}

/// The package validators (`layerstack_io::validation`) on stages opened
/// from files, against what OpenUSD reports on the same files: identifier,
/// severity, sites and message.
#[test]
fn package_validators_report_what_openusd_reports() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    assert!(!oracle.package_cases.is_empty());
    for case in &oracle.package_cases {
        let document = open_package_case(&case.root);
        let rules: Vec<PackageRule> = case
            .validators
            .iter()
            .map(|name| PackageRule::named(name).unwrap())
            .collect();
        let checks = document.package_checks(&rules);
        let mut context = ValidationContext::new([]);
        for validator in checks.validators() {
            context.add_validator(validator).unwrap();
        }
        let scene = Scene::new(document.stage().stage(), document.store());
        let report = context
            .validate(&scene, ValidationScope::Stage, &[Time::Default])
            .unwrap();
        assert!(report.is_complete(), "{}: {:?}", case.case, report.failures);
        let mut found: Vec<PackageError> = report
            .problems
            .iter()
            .map(|problem| {
                let layer = problem.site.source.as_ref().map(|source| source.layer);
                let site = if layer == scene.stage().root_layer() {
                    "@root".into()
                } else {
                    format!(
                        "@{}",
                        relative(document.identifier(layer.unwrap()).unwrap())
                    )
                };
                PackageError {
                    identifier: problem.identifier(),
                    message: relative(&message(problem)),
                    severity: match problem.severity {
                        Severity::Error => "Error",
                        _ => "Warn",
                    }
                    .into(),
                    sites: vec![site],
                }
            })
            .collect();
        found.sort_by(|a, b| (&a.identifier, &a.message).cmp(&(&b.identifier, &b.message)));
        assert_eq!(found, case.errors, "{}", case.case);
    }
}

/// Memory storage that has not supplied one source yet.
struct Pending {
    storage: MemoryStorage,
    pending: &'static str,
}

impl Pending {
    fn check(&self, identifier: &str) -> Result<(), IoError> {
        if identifier == self.pending {
            return Err(IoError::new(IoErrorKind::Unavailable, "not supplied yet"));
        }
        Ok(())
    }
}

impl Storage for Pending {
    fn identify(&self, asset: &str, anchor: Option<&str>) -> Result<String, IoError> {
        self.storage.identify(asset, anchor)
    }
    fn read(&self, identifier: &str) -> Result<Vec<u8>, IoError> {
        self.check(identifier)?;
        self.storage.read(identifier)
    }
    fn read_bounded(&self, identifier: &str, max_bytes: u64) -> Result<Vec<u8>, IoError> {
        self.check(identifier)?;
        self.storage.read_bounded(identifier, max_bytes)
    }
    fn exists(&self, identifier: &str) -> Result<bool, IoError> {
        self.check(identifier)?;
        self.storage.exists(identifier)
    }
    fn write(&mut self, identifier: &str, bytes: &[u8]) -> Result<(), IoError> {
        self.storage.write(identifier, bytes)
    }
}

/// The closure rules fail while storage has not supplied a dependency,
/// rather than report it missing; the rules that read only the root's own
/// file still run. A check of another document's stage fails.
#[test]
fn package_checks_fail_rather_than_guess() {
    let mut memory = MemoryStorage::new();
    memory
        .insert(
            "root.usda",
            b"#usda 1.0\ndef \"Root\" (references = @part.usda@) {}\n".to_vec(),
        )
        .unwrap();
    let storage = Pending {
        storage: memory,
        pending: "part.usda",
    };
    let options = OpenOptions {
        loading: LoadOptions {
            import_policy: ImportPolicy::AllowRecovery,
            ..LoadOptions::default()
        },
        ..OpenOptions::default()
    };
    let document = StageDocument::open(storage, "root.usda", options).unwrap();
    let checks = document.package_checks(&PackageRule::ALL);
    let mut context = ValidationContext::new([]);
    for validator in checks.validators() {
        context.add_validator(validator).unwrap();
    }
    let scene = Scene::new(document.stage().stage(), document.store());
    let report = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    let mut failed: Vec<(String, String)> = report
        .failures
        .iter()
        .map(|failure| match &failure.failure {
            ExecutionFailure::Validator(found) => {
                (failure.rule.identifier().into(), found.code.to_string())
            }
            other => panic!("{other:?}"),
        })
        .collect();
    failed.sort_unstable();
    assert_eq!(
        failed,
        [
            PackageRule::MissingReference,
            PackageRule::PackageEncapsulation,
            PackageRule::UsdzPackage,
        ]
        .map(|rule| (rule.identifier().into(), "DependencyUnavailable".into()))
    );
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    // The root's own file is all these two read: nothing is pending.
    let checks = document.package_checks(&[PackageRule::FileExtension, PackageRule::RootPackage]);
    let mut own_file = ValidationContext::new([]);
    for validator in checks.validators() {
        own_file.add_validator(validator).unwrap();
    }
    let report = own_file
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert!(report.is_valid(), "{report:?}");

    let other = open_package_case("loose.usda");
    let scene = Scene::new(other.stage().stage(), other.store());
    let report = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    assert_eq!(report.failures.len(), PackageRule::ALL.len());
    assert!(report.failures.iter().all(|failure| matches!(
        &failure.failure,
        ExecutionFailure::Validator(failure) if &*failure.code == "ForeignStage"
    )));
}

/// A host lists the sources its shaders name, parses each, registers its
/// node under the request's key and validates: anchored by the document's
/// resolver, the request keys the node as the run with that resolver
/// looks it up, while a run without one reports the source as
/// unregistered, naming it.
#[test]
fn a_host_registers_the_sources_its_shaders_name_before_validating() {
    const DEFS: &str = "#usda 1.0\ndef Shader \"Thing\"\n{\n    uniform token \
                        info:implementationSource = \"sourceAsset\"\n    uniform asset \
                        info:glslfx:sourceAsset = @./thing.glslfx@\n    color3f inputs:b = (1, 1, \
                        1)\n}\n";
    let open = |files: &[(&str, &str)], root: &str| {
        let mut storage = MemoryStorage::new();
        for (identifier, text) in files {
            storage.insert(identifier, text.as_bytes()).unwrap();
        }
        let options = OpenOptions::default().with_schemas(layerstack_schemas::openusd);
        StageDocument::open(storage, root, options).unwrap()
    };
    let document = open(
        &[
            (
                "looks/root.usda",
                "#usda 1.0\ndef Shader \"Defined\"\n{\n    uniform token \
                 info:implementationSource = \"sourceAsset\"\n    uniform asset \
                 info:glslfx:sourceAsset = @./defs.usda@\n    uniform token \
                 info:glslfx:sourceAsset:subIdentifier = \"Thing\"\n    float3 inputs:b = (1, \
                 1, 1)\n}\n",
            ),
            ("looks/defs.usda", DEFS),
        ],
        "looks/root.usda",
    );
    let definitions = open(&[("looks/defs.usda", DEFS)], "looks/defs.usda");
    let scene = Scene::new(document.stage().stage(), document.store());
    let locations = document.layer_locations();

    let requests = shader_source_requests(&scene);
    let [request] = requests.as_slice() else {
        panic!("one request: {requests:?}")
    };
    assert_eq!(
        scene
            .store()
            .paths()
            .display(request.shader, scene.store().tokens()),
        "/Defined"
    );
    assert_eq!(&*request.source_type, "glslfx");
    let ShaderImplementation::SourceAsset(asset) =
        request.implementation.clone().anchored_by(&locations)
    else {
        panic!("a source asset: {request:?}")
    };
    assert_eq!(
        asset.anchored_identifier.as_deref(),
        Some("./looks/defs.usda")
    );
    let node = parse_shader_definition_for(
        &Scene::new(definitions.stage().stage(), definitions.store()),
        &asset,
        &ShaderDefinitionOptions::new(),
    )
    .nodes
    .pop()
    .expect("a node for Thing");
    let mut registry = ShaderNodeRegistry::new();
    registry.register_source(asset.key(), node);
    let context = ValidationContext::new([ValidationContext::builtin(
        "usdShadeValidators:ShaderSdrCompliance",
    )
    .unwrap()])
    .with_shader_nodes(Arc::new(registry));

    let codes = |report: layerstack_schemas::validation::ValidationReport| -> Vec<String> {
        report
            .problems
            .iter()
            .map(|p| p.code().to_owned())
            .collect()
    };
    let unanchored = context
        .validate(&scene, ValidationScope::Stage, &[Time::Default])
        .unwrap();
    let shown = unanchored.problems[0].display(document.store()).to_string();
    assert!(
        shown.contains("@./defs.usda@ (`Thing`) it names for `glslfx`"),
        "{shown}"
    );
    assert_eq!(codes(unanchored), ["UnregisteredShaderSource"]);
    let anchored = context
        .validate_with_resolver(&scene, ValidationScope::Stage, &[Time::Default], &locations)
        .unwrap();
    assert_eq!(codes(anchored), ["MismatchedPropertyType"]);
}

/// Two source nodes whose input of one name has a token default and a
/// string default of the same text are incompatible, as OpenUSD's
/// `CheckPropertyCompliance` compares their defaults as `VtValue`s of
/// different types, though both conform to the same token.
#[test]
fn a_token_default_and_a_string_default_are_incompatible() {
    use layerstack_schemas::sdr::{
        DefaultValue, SdrMetadata, ShaderNode, ShaderNodeHeader, ShaderPropertyDef,
        ShaderPropertyType, property_keys,
    };
    let (store, live) = support::session_scene(
        "#usda 1.0\ndef Shader \"Coded\"\n{\n    uniform token info:implementationSource = \
         \"sourceCode\"\n    uniform string info:osl:sourceCode = \"a\"\n    uniform string \
         info:glslfx:sourceCode = \"b\"\n}\n",
        None,
    );
    let scene = Scene::new(live.stage(), &store);
    let node = |identifier: &str, system: &str, default: DefaultValue| {
        let metadata: SdrMetadata = [(property_keys::SDR_USD_DEFINITION_TYPE, "token")]
            .into_iter()
            .collect();
        ShaderNode::new(
            ShaderNodeHeader::new(identifier, system),
            vec![
                ShaderPropertyDef::input("mode", ShaderPropertyType::String)
                    .with_default(default)
                    .with_metadata(metadata),
            ],
            SdrMetadata::new(),
        )
    };
    let run = |second: DefaultValue| {
        let mut registry = ShaderNodeRegistry::new();
        for request in shader_source_requests(&scene) {
            let ShaderImplementation::SourceCode(code) = &request.implementation else {
                panic!("source code: {request:?}");
            };
            let default = if &*request.source_type == "osl" {
                DefaultValue::Token("x".into())
            } else {
                second.clone()
            };
            registry.register_source(
                code.key(),
                node(&request.source_type, &request.source_type, default),
            );
        }
        let context = ValidationContext::new([ValidationContext::builtin(
            "usdShadeValidators:ShaderSdrCompliance",
        )
        .unwrap()])
        .with_shader_nodes(Arc::new(registry));
        let report = context
            .validate(&scene, ValidationScope::Stage, &[Time::Default])
            .unwrap();
        report
            .problems
            .iter()
            .map(|p| p.code().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(run(DefaultValue::Token("x".into())), Vec::<String>::new());
    assert_eq!(
        run(DefaultValue::Value(layerstack::Value::String("x".into()))),
        ["IncompatShaderPropertyWarning"]
    );
}

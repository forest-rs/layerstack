// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenUSD's `usdUtilsValidators`: checks of the files a stage is made of,
//! as `layerstack_schemas` validators.
//!
//! A [`StageDocument`] gathers what the rules it is asked for check, with
//! explicit I/O ([`StageDocument::package_checks`]), and the validators
//! ([`PackageChecks::validators`]) report from that evidence when a
//! [`ValidationContext`] runs them on the document's stage, without I/O.
//! The document is left as it was: gathering reads through its storage
//! but keeps nothing, and releases no source it reads. Gather again after
//! the document or its files change; a context running the checks on
//! another document's stage fails them (`ForeignStage`).
//!
//! [`ValidationContext`]: layerstack_schemas::validation::ValidationContext
//!
//! | Rule | Reports |
//! | --- | --- |
//! | [`PackageRule::FileExtension`] | A member of the root package that is not a layer, image or audio file. |
//! | [`PackageRule::MissingReference`] | A dependency that does not resolve. |
//! | [`PackageRule::PackageEncapsulation`] | A layer or asset outside the root's package. |
//! | [`PackageRule::RootPackage`] | A compressed or misaligned member of the root package. |
//! | [`PackageRule::UsdzPackage`] | A compressed or misaligned member of any package of the closure. |
//!
//! # The closure
//!
//! The last three walk the root layer's dependency closure as
//! `UsdUtilsComputeAllDependencies` does: every sublayer, reference,
//! payload and asset value of every layer reached, in every variant, each
//! anchored to the layer that authors it. An asset path expression is
//! evaluated with the expression variables of its layer stack, as
//! composition evaluates it; a UDIM set stands for its tiles; a value clip
//! template for the clips its directory holds, listed through
//! [`Storage::list_siblings`]; format arguments are set aside to find the
//! layer. Any other text, `#` and `*` included, is a file name. A layer the
//! document holds is read from it; one it does not is read with recovery
//! and dropped. An asset is looked for with [`Storage::exists`] (a storage
//! without existence queries is read). A dependency storage cannot supply
//! yet ([`IoErrorKind::Unavailable`]) is neither found nor missing: the
//! three rules fail with `DependencyUnavailable`, naming it, until it is
//! supplied or confirmed absent.
//!
//! # Packages
//!
//! A package is listed as OpenUSD's `SdfZipFile` lists it, from its local
//! file headers ([`usdz::inspect_directory`]). A document opened with
//! [`ImportPolicy::AllowRecovery`](crate::ImportPolicy) holds a package
//! that breaks a USDZ constraint (AOUSD Core §16.4.1) as OpenUSD does, so
//! these rules report its members; strict import refuses such a package,
//! and a closure read with recovery lists one a layer references.
//!
//! # Sites and messages
//!
//! Problems are at layer sites, as OpenUSD's are: a package member's at
//! the package's layer (the root layer when the document does not hold
//! it), every other at the root layer. Codes, severities and messages are
//! OpenUSD's.
//!
//! Spec: AOUSD Core §9 (asset resolution), §10.3 (composition arcs), §16.4
//! (packages). OpenUSD: `pxr/usdValidation/usdUtilsValidators/validators.cpp`,
//! `pxr/usd/usdUtils/dependencies.cpp`, `assetLocalization.cpp`.

use crate::usdz::{self, DirectoryEntry, snapshot::PackageSnapshot};
use crate::{
    ImportPolicy, IoError, IoErrorKind, Reader, SourceVersion, StageDocument, Storage,
    identifier_format, package::external_package_dependency, package_member_path,
};
use alloc::{collections::BTreeSet, format, string::String, sync::Arc, vec::Vec};
use layerstack::asset::UdimPattern;
use layerstack::asset_dependencies::{AssetDependencyKind, extract_layer_dependencies};
use layerstack::encoded_bytes::EncodedBytes;
use layerstack::variable_expression::{ExpressionVariables, VariableExpression, is_expression};
use layerstack::{InMemoryStore, LayerId, StoreIdentity, Time};
use layerstack_schemas::Scene;
use layerstack_schemas::validation::{
    BuiltinRule, CustomValidationProblem, Severity, ValidationContext, ValidationScope,
    ValidationSite, Validator, ValidatorDomain, ValidatorFailure, ValidatorMetadata,
    ValidatorTarget,
};

/// One of OpenUSD's `usdUtilsValidators`, run on the stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum PackageRule {
    /// `usdUtilsValidators:FileExtensionValidator`: every member of a root
    /// package is a layer (`usd`, `usda`, `usdc`, `usdz`), an image
    /// (`png`, `jpg`, `jpeg`, `exr`, `avif`) or audio (`m4a`, `mp3`,
    /// `wav`); a `pmc` member is warned of once.
    FileExtension,
    /// `usdUtilsValidators:MissingReferenceValidator`: every dependency of
    /// the root layer, in every variant, resolves.
    MissingReference,
    /// `usdUtilsValidators:PackageEncapsulationValidator`: a root package
    /// (or a root inside one) depends on no layer or asset outside it.
    PackageEncapsulation,
    /// `usdUtilsValidators:RootPackageValidator`: the root package's
    /// members are stored uncompressed, with data aligned to 64 bytes.
    RootPackage,
    /// `usdUtilsValidators:UsdzPackageValidator`: so are the members of
    /// every package the root layer depends on.
    UsdzPackage,
}

impl PackageRule {
    /// Every rule, in identifier order.
    pub const ALL: [Self; 5] = [
        Self::FileExtension,
        Self::MissingReference,
        Self::PackageEncapsulation,
        Self::RootPackage,
        Self::UsdzPackage,
    ];

    /// OpenUSD's validator name (`usdUtilsValidators:RootPackageValidator`).
    #[must_use]
    pub fn identifier(self) -> &'static str {
        match self {
            Self::FileExtension => "usdUtilsValidators:FileExtensionValidator",
            Self::MissingReference => "usdUtilsValidators:MissingReferenceValidator",
            Self::PackageEncapsulation => "usdUtilsValidators:PackageEncapsulationValidator",
            Self::RootPackage => "usdUtilsValidators:RootPackageValidator",
            Self::UsdzPackage => "usdUtilsValidators:UsdzPackageValidator",
        }
    }

    /// OpenUSD's validator name without its plugin
    /// (`RootPackageValidator`).
    #[must_use]
    pub fn name(self) -> &'static str {
        let identifier = self.identifier();
        identifier
            .split_once(':')
            .map_or(identifier, |(_, name)| name)
    }

    /// The rule named `name`, by [`Self::identifier`] or [`Self::name`],
    /// as `ValidationContext::builtin` finds a built-in rule.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|rule| rule.identifier() == name || rule.name() == name)
    }

    /// Whether the rule checks the root layer's dependency closure, which
    /// [`StageDocument::package_checks`] then walks; the others read only
    /// the root layer's own file.
    fn walks_closure(self) -> bool {
        matches!(
            self,
            Self::MissingReference | Self::PackageEncapsulation | Self::UsdzPackage
        )
    }

    /// OpenUSD's validator `doc`.
    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::FileExtension => {
                "Only valid core layer extensions (.usd, .usda, .usdc, .usdz), valid core texture \
                 extensions (.exr, .jpg, .jpeg, .png) and embedded audio files (.M4A, .MP3, \
                 .WAV) are allowed in a package."
            }
            Self::MissingReference => {
                "The composed USD stage should not contain any unresolvable asset dependencies \
                 (in every possible variation of the asset), when using the default asset \
                 resolver."
            }
            Self::PackageEncapsulation => {
                "If the root layer is a package, then its recommended for the composed stage to \
                 not contain references to files outside the package. The package should be \
                 self-contained, warn if not."
            }
            Self::RootPackage => {
                "Files within the root layer of a usdz package should not be compressed or \
                 encrypted, and should be aligned to 64 bytes."
            }
            Self::UsdzPackage => {
                "Files within all usdz packages within a stage should not be compressed or \
                 encrypted, and should be aligned to 64 bytes."
            }
        }
    }

    /// The rule's keywords, as OpenUSD's `plugInfo.json` declares them:
    /// `UsdUtilsValidators`, and `UsdzValidators` for all but
    /// [`Self::MissingReference`].
    #[must_use]
    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::MissingReference => &["UsdUtilsValidators"],
            _ => &["UsdUtilsValidators", "UsdzValidators"],
        }
    }

    /// The rule's declaration: a structural stage validator.
    #[must_use]
    pub fn metadata(self) -> ValidatorMetadata {
        ValidatorMetadata {
            keywords: self.keywords().iter().map(|&k| Arc::from(k)).collect(),
            ..ValidatorMetadata::new(
                self.identifier(),
                self.description(),
                ValidatorDomain::Stage,
            )
        }
    }
}

/// A selection of scene and package validators. Resolving names and
/// keywords never reads files. Reuse this selection across runs, and
/// gather fresh package evidence with [`Self::context`] for each run.
#[derive(Clone, Debug)]
pub struct ValidatorSelection {
    rules: Vec<BuiltinRule>,
    packages: Vec<PackageRule>,
}

impl ValidatorSelection {
    /// Select the union of the named validators and those with any given
    /// keyword. Names can be identifiers or short names. Two empty lists
    /// select everything. An unknown keyword matches nothing.
    ///
    /// # Errors
    ///
    /// Returns the first unrecognized validator name.
    pub fn new<'a>(names: &'a [String], keywords: &[String]) -> Result<Self, &'a str> {
        let mut rules = Vec::new();
        let mut packages = Vec::new();
        for name in names {
            if let Some(rule) = PackageRule::named(name) {
                packages.push(rule);
            } else {
                rules.push(ValidationContext::builtin(name).ok_or(name.as_str())?);
            }
        }
        let all = names.is_empty() && keywords.is_empty();
        packages.extend(PackageRule::ALL.into_iter().filter(|rule| {
            all || keywords
                .iter()
                .any(|keyword| rule.keywords().contains(&keyword.as_str()))
        }));
        rules.extend(
            ValidationContext::builtins()
                .iter()
                .copied()
                .filter(|rule| all || keywords.iter().any(|keyword| rule.has_keyword(keyword))),
        );
        Ok(Self { rules, packages })
    }

    /// Build a validation context for this run. A stage run with package
    /// rules reads the document's files through [`StageDocument::package_checks`].
    /// Prim and subtree runs omit the package rules and perform no I/O here.
    /// Callers supply any shader node registry separately.
    #[must_use]
    pub fn context<B: Storage>(
        &self,
        document: &StageDocument<B>,
        scope: ValidationScope,
    ) -> ValidationContext {
        let mut context = ValidationContext::new(self.rules.iter().copied());
        if scope == ValidationScope::Stage && !self.packages.is_empty() {
            for validator in document.package_checks(&self.packages).validators() {
                context
                    .add_validator(validator)
                    .expect("package validators have distinct non-builtin identifiers");
            }
        }
        context
    }
}

/// A package of the closure, listed: OpenUSD's `SdfZipFile` of one
/// layer's file.
#[derive(Debug)]
struct Listing {
    /// The outer file, as messages name the package
    /// (`ArSplitPackageRelativePathOuter`).
    package: Arc<str>,
    /// The package's layer, when the document holds it.
    layer: Option<LayerId>,
    entries: Vec<DirectoryEntry>,
}

/// The root layer's dependency closure.
#[derive(Debug, Default)]
struct Closure {
    /// Every layer reached, the root included, by identifier.
    layers: Vec<Arc<str>>,
    /// Every resolved asset, by identifier.
    assets: BTreeSet<Arc<str>>,
    /// Every dependency that does not resolve, anchored.
    unresolved: BTreeSet<Arc<str>>,
    /// Every dependency storage cannot supply yet, anchored.
    pending: BTreeSet<Arc<str>>,
    /// Every layer of the closure that is a package, listed.
    packages: Vec<Listing>,
}

/// What the package rules check, gathered from a document.
#[derive(Debug)]
struct Evidence {
    stage: Option<StoreIdentity>,
    root: LayerId,
    root_identifier: Arc<str>,
    /// The root's package, for encapsulation: the file the root is, or
    /// the one it is a member of; `None` when the root is neither.
    package: Option<Arc<str>>,
    /// The root layer's own file listed, when it is a package.
    root_listing: Option<Listing>,
    closure: Option<Closure>,
}

/// The package rules gathered from a document, with the evidence they
/// report from ([`StageDocument::package_checks`]).
#[derive(Clone, Debug)]
pub struct PackageChecks {
    rules: Vec<PackageRule>,
    evidence: Arc<Evidence>,
}

impl PackageChecks {
    /// The validators of the rules gathered, in [`PackageRule::ALL`]'s
    /// order, to register with
    /// [`ValidationContext::add_validator`](layerstack_schemas::validation::ValidationContext::add_validator).
    pub fn validators(&self) -> impl Iterator<Item = Arc<dyn Validator>> + '_ {
        self.rules.iter().map(|&rule| {
            Arc::new(PackageValidator {
                rule,
                evidence: self.evidence.clone(),
            }) as Arc<dyn Validator>
        })
    }
}

/// One package rule over gathered evidence.
#[derive(Debug)]
struct PackageValidator {
    rule: PackageRule,
    evidence: Arc<Evidence>,
}

/// The extension of a member path, as `ArResolver::GetExtension` reads it
/// (`TfGetExtension`): the text after the last `.` of its last segment,
/// empty without one and for a dotfile such as `.png`.
fn extension(member: &str) -> &str {
    let leaf = member.rsplit('/').next().unwrap_or(member);
    let leaf = leaf.strip_prefix('.').unwrap_or(leaf);
    leaf.rsplit_once('.').map_or("", |(_, ext)| ext)
}

const EXTENSIONS: [&str; 12] = [
    "usda", "usdc", "usd", "usdz", "png", "jpg", "jpeg", "exr", "avif", "m4a", "mp3", "wav",
];

fn finding(
    severity: Severity,
    layer: LayerId,
    code: &str,
    message: &str,
) -> CustomValidationProblem {
    CustomValidationProblem::new(severity, ValidationSite::layer(layer), code, message)
}

/// The compressed and misaligned members of `listing`: OpenUSD's
/// `_GetUsdzPackageErrors`.
fn package_errors(
    evidence: &Evidence,
    listing: &Listing,
    output: &mut Vec<CustomValidationProblem>,
) {
    let layer = listing.layer.unwrap_or(evidence.root);
    let package = &listing.package;
    for entry in &listing.entries {
        if entry.is_compressed() {
            output.push(finding(
                Severity::Error,
                layer,
                "CompressionDetected",
                &format!(
                    "File '{}' in package '{package}' has compression. Compression method is \
                     '{}', actual size is {}. Uncompressed size is {}.",
                    entry.name, entry.compression_method, entry.size, entry.uncompressed_size
                ),
            ));
        }
        if !entry.is_aligned() {
            output.push(finding(
                Severity::Error,
                layer,
                "ByteMisalignment",
                &format!(
                    "File '{}' in package '{package}' has an invalid offset {}.",
                    entry.name, entry.data_offset
                ),
            ));
        }
    }
}

impl PackageValidator {
    /// The closure, or the failure naming what storage has not supplied.
    fn closure(&self) -> Result<&Closure, ValidatorFailure> {
        let closure = self
            .evidence
            .closure
            .as_ref()
            .expect("a closure rule's evidence walks the closure");
        if closure.pending.is_empty() {
            return Ok(closure);
        }
        let names: Vec<String> = closure
            .pending
            .iter()
            .map(|file| format!("'{file}'"))
            .collect();
        Err(ValidatorFailure::new(
            "DependencyUnavailable",
            &format!(
                "storage has not supplied {} yet; supply them, or confirm them absent, and \
                 gather the checks again",
                names.join(", ")
            ),
        ))
    }
}

impl Validator for PackageValidator {
    fn metadata(&self) -> ValidatorMetadata {
        self.rule.metadata()
    }

    fn validate(
        &self,
        scene: &Scene<'_>,
        target: ValidatorTarget,
        _times: &[Time],
        output: &mut Vec<CustomValidationProblem>,
    ) -> Result<(), ValidatorFailure> {
        if target != ValidatorTarget::Stage {
            return Ok(());
        }
        let evidence = &*self.evidence;
        if scene.stage().store_identity() != evidence.stage.as_ref()
            || scene.stage().root_layer() != Some(evidence.root)
        {
            return Err(ValidatorFailure::new(
                "ForeignStage",
                "these package checks were gathered from another document; gather them from \
                 the document whose stage is validated",
            ));
        }
        let root = evidence.root;
        match self.rule {
            PackageRule::FileExtension => {
                let Some(listing) = &evidence.root_listing else {
                    return Ok(());
                };
                let mut warned = false;
                for entry in &listing.entries {
                    let ext = extension(&entry.name);
                    if ext == "pmc" {
                        if !warned {
                            warned = true;
                            output.push(finding(
                                Severity::Warning,
                                root,
                                "ContainsPmcFile",
                                "This package contains a file with the 'pmc' extension. The \
                                 UsdPmc plugin is required in order to read files of this \
                                 type. This plugin is not part of the default USD build and \
                                 therefore a client may not be able to read it.",
                            ));
                        }
                    } else if !EXTENSIONS.contains(&ext) {
                        output.push(finding(
                            Severity::Error,
                            root,
                            "UnsupportedFileExtensionInPackage",
                            &format!(
                                "File '{}' in package '{}' has an unknown unsupported \
                                 extension '{ext}'.",
                                entry.name, evidence.root_identifier
                            ),
                        ));
                    }
                }
            }
            PackageRule::MissingReference => {
                for missing in &self.closure()?.unresolved {
                    output.push(finding(
                        Severity::Error,
                        root,
                        "UnresolvableDependency",
                        &format!("Found unresolvable external dependency '{missing}'."),
                    ));
                }
            }
            PackageRule::PackageEncapsulation => {
                let closure = self.closure()?;
                let Some(package) = &evidence.package else {
                    return Ok(());
                };
                for layer in closure.layers.iter().filter(|l| !l.starts_with(&**package)) {
                    output.push(finding(
                        Severity::Warning,
                        root,
                        "LayerNotInPackage",
                        &format!(
                            "Found referenced layer '{layer}' that does not belong to the \
                             package '{package}'."
                        ),
                    ));
                }
                for asset in closure.assets.iter().filter(|a| !a.starts_with(&**package)) {
                    output.push(finding(
                        Severity::Warning,
                        root,
                        "AssetNotInPackage",
                        &format!(
                            "Found asset reference '{asset}' that does not belong to the \
                             package '{package}'."
                        ),
                    ));
                }
            }
            PackageRule::RootPackage => {
                if let Some(listing) = &evidence.root_listing {
                    package_errors(evidence, listing, output);
                }
            }
            PackageRule::UsdzPackage => {
                for listing in &self.closure()?.packages {
                    package_errors(evidence, listing, output);
                }
            }
        }
        Ok(())
    }
}

/// The document's storage for a walk that keeps nothing: every read is
/// the storage's, but no source is released after it and nothing is
/// written, so the document later reads what it would have read.
struct Retaining<'a, B>(&'a B);

impl<B: Storage> Storage for Retaining<'_, B> {
    fn identify(&self, asset: &str, anchor: Option<&str>) -> Result<String, IoError> {
        self.0.identify(asset, anchor)
    }
    fn read(&self, identifier: &str) -> Result<Vec<u8>, IoError> {
        self.0.read(identifier)
    }
    fn read_encoded(&self, identifier: &str) -> Result<EncodedBytes, IoError> {
        self.0.read_encoded(identifier)
    }
    fn read_bounded(&self, identifier: &str, max_bytes: u64) -> Result<Vec<u8>, IoError> {
        self.0.read_bounded(identifier, max_bytes)
    }
    fn read_encoded_bounded(
        &self,
        identifier: &str,
        max_bytes: u64,
    ) -> Result<EncodedBytes, IoError> {
        self.0.read_encoded_bounded(identifier, max_bytes)
    }
    fn open_ranges(
        &self,
        identifier: &str,
    ) -> Result<Arc<dyn usdz::range::RangeSource<Error = IoError> + Send + Sync>, IoError> {
        self.0.open_ranges(identifier)
    }
    fn exists(&self, identifier: &str) -> Result<bool, IoError> {
        self.0.exists(identifier)
    }
    fn list_siblings(&self, identifier: &str) -> Result<Option<Vec<String>>, IoError> {
        self.0.list_siblings(identifier)
    }
    fn version(&self, identifier: &str) -> Result<Option<SourceVersion>, IoError> {
        self.0.version(identifier)
    }
    fn release_source(&mut self, _identifier: &str) {}
    fn write(&mut self, _identifier: &str, _bytes: &[u8]) -> Result<(), IoError> {
        Err(IoError::new(
            IoErrorKind::Unsupported,
            "gathering package checks writes nothing",
        ))
    }
}

/// `asset` without format arguments (`layer.usda:SDF_FORMAT_ARGS:a=b`), as
/// `SdfLayer::SplitIdentifier` sets them aside.
fn without_arguments(asset: &str) -> &str {
    asset
        .split_once(":SDF_FORMAT_ARGS:")
        .map_or(asset, |(path, _)| path)
}

/// Whether `identifier`'s file is a package: its innermost path ends in
/// `.usdz`, as `SdfFileFormat::IsPackage` finds by extension.
fn is_package(identifier: &str) -> bool {
    let inner = identifier.trim_end_matches(']');
    let leaf = inner.rsplit('[').next().unwrap_or(inner);
    extension(leaf).eq_ignore_ascii_case("usdz")
}

/// Whether the file name `name` matches a clip template's file name, each
/// `#` standing for any run of characters, as `TfGlob` matches the
/// template with `#` replaced by `*`.
fn matches_template(name: &str, template: &str) -> bool {
    let mut parts = template.split('#');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// One walk of the root layer's dependency closure.
struct Walk<'d, B> {
    document: &'d StageDocument<B>,
    storage: Retaining<'d, B>,
    catalog: crate::Catalog,
    store: InMemoryStore,
    queue: Vec<(LayerId, Arc<ExpressionVariables>)>,
    visited: BTreeSet<LayerId>,
    closure: Closure,
    discovery: crate::UdimDiscovery,
}

impl<B: Storage> Walk<'_, B> {
    /// The identifier `asset`, authored in `layer`, anchors to, as the
    /// document anchors a dependency: inside the layer's package when it
    /// names a member there.
    fn anchored(&self, layer: LayerId, asset: &str) -> Result<String, IoError> {
        external_package_dependency(&self.storage, &self.catalog, layer, asset)
    }

    /// Visits the layer `id` next, with the expression variables of its
    /// layer stack.
    fn enqueue(&mut self, id: LayerId, variables: Arc<ExpressionVariables>) {
        if !self.visited.contains(&id) && !self.queue.iter().any(|(queued, _)| *queued == id) {
            self.queue.push((id, variables));
        }
    }

    /// Places one dependency `asset`, authored in `layer`: OpenUSD's
    /// `PlaceAsset`. A layer is found and walked; anything else is an
    /// asset, found or not.
    fn place(
        &mut self,
        layer: LayerId,
        asset: &str,
        hint: Option<LayerId>,
        variables: &Arc<ExpressionVariables>,
        new_stack: bool,
    ) {
        let path = without_arguments(asset);
        let anchored = match self.anchored(layer, path) {
            Ok(anchored) => Arc::<str>::from(anchored),
            Err(error) if error.kind == IoErrorKind::Unavailable => {
                self.closure.pending.insert(Arc::from(path));
                return;
            }
            Err(_) => {
                self.closure.unresolved.insert(Arc::from(path));
                return;
            }
        };
        if identifier_format(path, &self.document.formats).is_ok() {
            let found = match hint.filter(|id| self.store.layer(*id).is_some()) {
                Some(id) => Ok(id),
                None => self.read_layer(layer, path),
            };
            match found {
                Ok(id) => {
                    let variables = match (new_stack, self.store.layer(id)) {
                        (true, Some(target)) => {
                            let mut composed = target.expression_variables(self.store.tokens());
                            composed.compose_over(variables);
                            Arc::new(composed)
                        }
                        _ => variables.clone(),
                    };
                    self.enqueue(id, variables);
                }
                Err(error) if error.kind == IoErrorKind::NotFound => {
                    self.closure.unresolved.insert(anchored);
                }
                Err(error) if error.kind == IoErrorKind::Unavailable => {
                    self.closure.pending.insert(anchored);
                }
                // OpenUSD warns of a layer that resolves but fails to
                // open, and lists it nowhere.
                Err(_) => {}
            }
            return;
        }
        match self.asset_exists(&anchored) {
            Ok(true) => {
                self.closure.assets.insert(anchored);
            }
            Ok(false) => {
                self.closure.unresolved.insert(anchored);
            }
            Err(error) if error.kind == IoErrorKind::Unavailable => {
                self.closure.pending.insert(anchored);
            }
            Err(_) => {
                self.closure.unresolved.insert(anchored);
            }
        }
    }

    /// Reads the layer `asset`, authored in `layer`, into the walk's
    /// store when the document does not hold it, with recovery, as
    /// OpenUSD opens it.
    fn read_layer(&mut self, layer: LayerId, asset: &str) -> Result<LayerId, IoError> {
        let document = self.document;
        let mut reader = Reader::new(
            &mut self.storage,
            &mut self.catalog,
            ImportPolicy::AllowRecovery,
            document.usdc_options,
            document.package_limits,
            document.stage.options().schemas.clone(),
        );
        reader.formats = document.formats.clone();
        let resolved = reader.load(asset, Some(layer), self.store.tokens(), self.store.paths())?;
        if let Some(read) = resolved.layer {
            reader.pending.push(read);
        }
        reader.commit(&mut self.store);
        Ok(resolved.layer_id)
    }

    /// Whether the asset `identifier` exists: a package member if its
    /// package lists it, any other file as storage answers
    /// ([`Storage::exists`]), or by reading it when storage cannot say.
    fn asset_exists(&self, identifier: &str) -> Result<bool, IoError> {
        if let Some((outer, _)) = identifier.split_once('[') {
            let member = package_member_path(identifier).unwrap_or_default();
            let listed = |snapshot: &PackageSnapshot| match snapshot.member(&member) {
                Ok(_) | Err(usdz::UsdzError::ConstraintViolation { .. }) => true,
                Err(_) => false,
            };
            if let Some(snapshot) = self
                .catalog
                .ids
                .get(outer)
                .and_then(|&id| self.catalog.package_bytes(id))
            {
                return Ok(listed(snapshot));
            }
            let bytes = self.storage.read_encoded(outer)?;
            return Ok(
                PackageSnapshot::recover(bytes, self.document.package_limits)
                    .is_ok_and(|(snapshot, _)| listed(&snapshot)),
            );
        }
        match self.storage.exists(identifier) {
            Err(error) if error.kind == IoErrorKind::Unsupported => {
                match self.storage.read_encoded(identifier) {
                    Ok(_) => Ok(true),
                    Err(error) if error.kind == IoErrorKind::NotFound => Ok(false),
                    Err(error) => Err(error),
                }
            }
            answer => answer,
        }
    }

    /// Places the clips a value clip template authored in `layer` names:
    /// the files of its directory its file name matches, or the template
    /// itself when none does or the directory cannot be listed, unless the
    /// layer is in a package, whose templates OpenUSD does not resolve.
    fn place_template(
        &mut self,
        layer: LayerId,
        template: &str,
        variables: &Arc<ExpressionVariables>,
    ) {
        if self
            .catalog
            .source(layer)
            .is_some_and(|source| source.package.is_some())
        {
            return;
        }
        let (directory, name) = template
            .rsplit_once('/')
            .map_or(("", template), |(directory, name)| (directory, name));
        let clips: Vec<String> = self
            .anchored(layer, template)
            .ok()
            .and_then(|anchored| self.storage.list_siblings(&anchored).ok().flatten())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|sibling| {
                let file = sibling.rsplit(['/', '\\']).next()?;
                matches_template(file, name).then(|| {
                    if directory.is_empty() {
                        String::from(file)
                    } else {
                        format!("{directory}/{file}")
                    }
                })
            })
            .collect();
        if clips.is_empty() {
            match self.anchored(layer, template) {
                Ok(anchored) => self.closure.unresolved.insert(Arc::from(anchored)),
                Err(_) => self.closure.unresolved.insert(Arc::from(template)),
            };
            return;
        }
        for clip in clips {
            self.place(layer, &clip, None, variables, false);
        }
    }

    /// Places the tiles of a UDIM set authored in `layer`, or the set's
    /// path when no tile exists.
    fn place_tiles(&mut self, layer: LayerId, pattern: UdimPattern<'_>, asset: &str) {
        let tiles = crate::udim::Discovery::new(
            &self.storage,
            &self.catalog,
            self.document.package_limits,
            None,
            &mut self.discovery,
        )
        .tiles(pattern, Some(layer));
        match tiles {
            Ok(found) if !found.tiles.is_empty() => {
                for tile in found.tiles {
                    self.closure
                        .assets
                        .insert(Arc::from(tile.identifier.as_str()));
                }
            }
            Err(error) if error.kind == IoErrorKind::Unavailable => {
                self.closure.pending.insert(Arc::from(asset));
            }
            _ => {
                let anchored = self
                    .anchored(layer, asset)
                    .map_or_else(|_| Arc::from(asset), Arc::from);
                self.closure.unresolved.insert(anchored);
            }
        }
    }

    /// Walks every layer reached from the root.
    fn run(&mut self) {
        while let Some((id, variables)) = self.queue.pop() {
            if !self.visited.insert(id) {
                continue;
            }
            if let Some(identifier) = self.catalog.source(id).map(|s| s.identifier.clone()) {
                self.closure.layers.push(identifier);
            }
            let Some(layer) = self.store.layer(id) else {
                continue;
            };
            let dependencies =
                extract_layer_dependencies(layer, self.store.paths(), self.store.tokens());
            for dependency in dependencies {
                let authored = &*dependency.identifier;
                let evaluated;
                let asset = if is_expression(authored) {
                    match VariableExpression::parse(authored)
                        .evaluate(&variables)
                        .into_string()
                    {
                        Ok(Some(path)) if !path.is_empty() => {
                            evaluated = path;
                            evaluated.as_str()
                        }
                        // OpenUSD skips an expression that evaluates to
                        // nothing or fails.
                        _ => continue,
                    }
                } else {
                    authored
                };
                let udim = match dependency.kind {
                    AssetDependencyKind::Value => UdimPattern::parse(asset),
                    _ => None,
                };
                match (dependency.kind, udim) {
                    (AssetDependencyKind::Identity, _) => {}
                    (AssetDependencyKind::ClipTemplate, _) => {
                        self.place_template(id, asset, &variables);
                    }
                    (_, Some(pattern)) => {
                        self.place_tiles(id, pattern, asset);
                    }
                    (kind, None) => {
                        let new_stack = matches!(
                            kind,
                            AssetDependencyKind::Reference | AssetDependencyKind::Payload
                        );
                        self.place(id, asset, dependency.layer_hint, &variables, new_stack);
                    }
                }
            }
        }
    }

    /// The file of the layer `id`, listed when it is a package.
    fn listing(&self, id: LayerId) -> Option<Listing> {
        let source = self.catalog.source(id)?;
        let identifier = &*source.identifier;
        if !is_package(identifier) {
            return None;
        }
        let snapshot = self.catalog.package_bytes(source.package.unwrap_or(id))?;
        let entries = match package_member_path(identifier) {
            Some(member) => usdz::inspect_directory(&snapshot.member(&member).ok()?.bytes),
            None => usdz::inspect_directory(snapshot.bytes()),
        };
        Some(Listing {
            package: Arc::from(
                identifier
                    .split_once('[')
                    .map_or(identifier, |(outer, _)| outer),
            ),
            layer: self.document.store.contains_layer(id).then_some(id),
            entries,
        })
    }
}

impl<B: Storage> StageDocument<B> {
    /// Gathers what `rules` check ([`PackageRule`]), reading the files of
    /// the document's root layer through its storage, for their
    /// validators to report on its stage ([`PackageChecks::validators`]).
    ///
    /// [`PackageRule::FileExtension`] and [`PackageRule::RootPackage`]
    /// read only the root layer's own file; the others walk its
    /// dependency closure (module docs). The document is not changed: a
    /// layer it does not hold is read and dropped, and no source read is
    /// released. What storage cannot answer becomes evidence, not an
    /// error: a dependency it has not supplied fails the rules that need
    /// it when they run.
    ///
    /// OpenUSD: `UsdUtilsComputeAllDependencies`, `SdfZipFile`.
    #[must_use]
    pub fn package_checks(&self, rules: &[PackageRule]) -> PackageChecks {
        let mut rules = rules.to_vec();
        rules.sort_unstable();
        rules.dedup();
        let root = self.root_layer_id();
        let root_identifier: Arc<str> = self
            .catalog
            .source(root)
            .map_or_else(|| Arc::from(""), |s| s.identifier.clone());
        let package = (is_package(&root_identifier) || root_identifier.ends_with(']')).then(|| {
            Arc::from(
                root_identifier
                    .split_once('[')
                    .map_or(&*root_identifier, |(outer, _)| outer),
            )
        });
        let mut walk = Walk {
            document: self,
            storage: Retaining(&self.storage),
            catalog: self.catalog.clone(),
            store: self.store.snapshot(),
            queue: Vec::new(),
            visited: BTreeSet::new(),
            closure: Closure::default(),
            discovery: crate::UdimDiscovery::default(),
        };
        let root_listing = rules
            .iter()
            .any(|rule| matches!(rule, PackageRule::FileExtension | PackageRule::RootPackage))
            .then(|| walk.listing(root))
            .flatten();
        let closure = rules.iter().any(|rule| rule.walks_closure()).then(|| {
            let variables = self
                .store
                .layer(root)
                .map(|layer| layer.expression_variables(self.store.tokens()))
                .unwrap_or_default();
            walk.queue.push((root, Arc::new(variables)));
            walk.run();
            let visited: Vec<LayerId> = walk.visited.iter().copied().collect();
            walk.closure.packages = visited
                .into_iter()
                .filter_map(|id| walk.listing(id))
                .collect();
            core::mem::take(&mut walk.closure)
        });
        PackageChecks {
            rules,
            evidence: Arc::new(Evidence {
                stage: self.stage.stage().store_identity().cloned(),
                root,
                root_identifier,
                package,
                root_listing,
                closure,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_by_short_name_keyword_and_identifier_without_reading_files() {
        let names = [
            String::from("MissingReferenceValidator"),
            String::from("usdUtilsValidators:RootPackageValidator"),
        ];
        let selection =
            ValidatorSelection::new(&names, &[String::from("UsdUtilsValidators")]).unwrap();
        assert!(
            PackageRule::ALL
                .iter()
                .all(|rule| selection.packages.contains(rule))
        );
        assert!(selection.rules.is_empty());
        assert!(
            ValidatorSelection::new(&[], &[]).unwrap().rules.len()
                == ValidationContext::builtins().len()
        );
        let unknown = [String::from("unknown")];
        assert_eq!(
            ValidatorSelection::new(&unknown, &[]).unwrap_err(),
            "unknown"
        );
        let empty = ValidatorSelection::new(&[], &unknown).unwrap();
        assert!(empty.rules.is_empty() && empty.packages.is_empty());
    }

    #[test]
    fn extensions_are_read_as_tf_get_extension_reads_them() {
        assert_eq!(extension("textures/a.b/c.PNG"), "PNG");
        assert_eq!(extension("textures/a.b/c"), "");
        assert_eq!(extension("textures/.png"), "");
        assert_eq!(extension(".hidden.png"), "png");
        assert_eq!(extension("root.usda"), "usda");
        assert!(is_package("/assets/kit.usdz"));
        assert!(is_package("/assets/kit.usdz[inner.usdz]"));
        assert!(!is_package("/assets/kit.usdz[root.usda]"));
        assert_eq!(without_arguments("a.usda:SDF_FORMAT_ARGS:x=y"), "a.usda");
        assert_eq!(
            PackageRule::named("RootPackageValidator"),
            Some(PackageRule::RootPackage)
        );
        assert_eq!(
            PackageRule::named("usdUtilsValidators:UsdzPackageValidator"),
            Some(PackageRule::UsdzPackage)
        );
    }

    #[test]
    fn clip_templates_match_as_globs() {
        assert!(matches_template("frame.1.usda", "frame.#.usda"));
        assert!(matches_template("frame.0010.usda", "frame.#.usda"));
        assert!(!matches_template("frame.usda", "frame.#.x.usda"));
        assert!(!matches_template("other.1.usda", "frame.#.usda"));
    }
}

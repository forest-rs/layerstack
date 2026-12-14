// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Selectable, immutable scene checks with structured diagnostics: the
//! counterpart of OpenUSD's `UsdValidation` framework
//! (`pxr/usdValidation/usdValidation`).
//!
//! A validator is either a [`BuiltinRule`], compiled in with its schema
//! domain, or a caller's [`Validator`], registered explicitly with
//! [`ValidationContext::add_validator`]; clones of a context share their
//! implementations. Both declare the same [`ValidatorMetadata`]: OpenUSD's
//! name (`usdGeomValidators:StageMetadataChecker`), keywords, the schema
//! types whose prims it checks, its target ([`ValidatorDomain`]) and its
//! fixers. There is no plugin discovery or global registry: select rules
//! by name, keyword ([`BuiltinRule::has_keyword`]) or schema type from
//! [`ValidationContext::builtins`].
//!
//! A run ([`ValidationContext::validate`]) visits the prims of its
//! [`ValidationScope`] that OpenUSD's `UsdValidationContext::Validate(stage)`
//! visits: active, loaded, defined, non-abstract prims and the instance
//! proxies beneath instances (`UsdTraverseInstanceProxies` of the default
//! predicate); unloaded and pruned branches are not inspected. A prim
//! validator with schema types runs on a prim once for each of them the
//! prim is (`IsA`) or has applied by that name, as OpenUSD dispatches it.
//! Stage validators run for [`ValidationScope::Stage`] alone, as OpenUSD's
//! `Validate(prims)` runs prim validators alone; layer validators then run
//! on every layer the stage uses, the value clips it has read among them
//! (`UsdStage::GetUsedLayers`).
//!
//! Every [`ValidationProblem`] names its validator, a [`Severity`], a
//! stable code (OpenUSD's error name, [`ValidationProblem::code`]), its
//! site, and its fixers ([`ValidationContext::fixers`]); OpenUSD never
//! applies a fix itself, and neither does a run: a caller applies one
//! through a [`SchemaEdit`](crate::SchemaEdit) with
//! [`ValidationContext::fix`].
//!
//! Mesh topology uses exactly the requested times. Subset-family validation
//! follows `UsdGeomSubset::ValidateFamily`: default time and all authored index
//! samples, independently of requested times (see [`RuleTimeDomain`]).
//!
//! ```
//! # fn check(scene: &layerstack_schemas::Scene<'_>) {
//! use layerstack_schemas::validation::{BuiltinRule, Severity, ValidationContext, ValidationScope};
//! use layerstack::Time;
//! let checks = ValidationContext::new([BuiltinRule::AttributeTypes]);
//! let report = checks.validate(scene, ValidationScope::Stage, &[Time::Default]).unwrap();
//! for problem in &report.problems {
//!     // Typed problems and source sites are suitable for editor navigation.
//!     let _ = (problem.severity == Severity::Error, problem.code(), &problem.site.source);
//! }
//! # }
//! ```
//!
//! Every validator OpenUSD's `usdGeomValidators` plugin registers, chosen by
//! its keyword:
//!
//! ```
//! use layerstack_schemas::validation::ValidationContext;
//! let geometry = ValidationContext::new(
//!     ValidationContext::builtins()
//!         .iter()
//!         .copied()
//!         .filter(|rule| rule.has_keyword("UsdGeomValidators")),
//! );
//! assert!(geometry.rules().iter().all(|rule| rule.identifier().starts_with("usdGeomValidators:")));
//! ```
//!
//! Custom checks use the same run and report:
//!
//! ```
//! # extern crate alloc;
//! # fn check(scene: &layerstack_schemas::Scene<'_>, validator: alloc::sync::Arc<dyn layerstack_schemas::validation::Validator>) {
//! use layerstack_schemas::validation::{ValidationContext, ValidationScope};
//! let mut checks = ValidationContext::new([]);
//! checks.add_validator(validator).unwrap();
//! let registered = checks.registered_validators().next().unwrap();
//! let _ = (&registered.id, registered.domain, registered.time_domain);
//! let report = checks.validate(scene, ValidationScope::Stage, &[layerstack::Time::Default]).unwrap();
//! if !report.is_complete() {
//!     // Execution failures identify the scheduled rule and target.
//!     let _ = &report.failures;
//! }
//! # }
//! ```
//!
//! AOUSD Core §7 (scene description), §10.6 (composition errors), §12
//! (resolution); OpenUSD `pxr/usdValidation/*Validators/validators.cpp` and
//! `usdValidation/coreValidators.cpp`. A run makes no scene edits.

use crate::Scene;
use crate::diagnostic::{Describe, Names, with_store};
use alloc::{string::String, sync::Arc, vec::Vec};
use layerstack::sort;
use layerstack::{CompositionError, LayerId, LayerStore, PathId, SpecPath, Time, TokenId};

mod custom;
pub use custom::{
    CustomValidationProblem, ExecutionFailure, ValidationExecutionFailure, Validator,
    ValidatorDomain, ValidatorFailure, ValidatorId, ValidatorMetadata, ValidatorRegistrationError,
    ValidatorTarget,
};
mod fix;
#[cfg(feature = "usd-media")]
mod media;
#[cfg(feature = "usd-physics")]
mod physics;
pub use fix::{FixError, FixerMetadata};
#[cfg(feature = "usd-lux")]
mod lux;
mod rules;
#[cfg(feature = "usd-shade")]
mod shade;
#[cfg(feature = "usd-skel")]
mod skel;
mod spec;
use spec::{Check, Findings, FixerSpec, RuleSpec};
#[cfg(test)]
mod tests;

/// A built-in rule; variants exist only when their schema domains are enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum BuiltinRule {
    /// Surface composition errors already recorded by the stage.
    CompositionErrors,
    /// The root layer's defaultPrim must identify an existing composed prim.
    DefaultPrim,
    /// Every authored attribute spec must declare the type the attribute
    /// resolves with: the schema's when a schema defines it, else the
    /// strongest declaration. Without a schema, a stronger layer that
    /// redeclares an attribute sets that type, so the weaker specs are the
    /// ones reported; [`ValidationProblemKind::AttributeTypeMismatch`] names
    /// both types so a consumer can tell which side disagrees. Read the
    /// authored spec from `problem.site.source` and the affected attribute
    /// from [`ValidationProblem::composed_property`].
    AttributeTypes,
    /// A token attribute's composed value, and each element of a token
    /// array's, must be one of the attribute's composed `allowedTokens`
    /// (authored or from its schema), when it has any. A uniform attribute
    /// is checked once, at the default time; a varying one at every
    /// requested time. [`ValidationProblemKind::DisallowedToken`] names the
    /// value and the allowed set.
    ///
    /// OpenUSD 26.11 has no such validator: `UsdValidation` registers none
    /// that reads `allowedTokens`, and `UsdAttribute::Get` returns any
    /// authored token, so this rule is layerstack's own.
    AllowedTokens,
    /// The session or root layer must author `metersPerUnit` and `upAxis`
    /// (fallbacks do not count), as `UsdStage::HasAuthoredMetadata` finds them.
    #[cfg(feature = "usd-geom")]
    GeometryStageMetadata,
    /// Mesh point/count/index consistency at the requested times:
    /// [`Mesh::validate_topology`], OpenUSD's `UsdGeomMesh::ValidateTopology`
    /// on the arrays `Get` reads, so an unauthored array reads as empty and
    /// a mesh with no topology is valid. [`ValidationProblemKind::MeshTopology`]
    /// carries the failure.
    ///
    /// OpenUSD 26.11 registers no `UsdValidation` validator that calls
    /// `ValidateTopology`, so running it as a rule is layerstack's own; what
    /// it reports is OpenUSD's check, except that a negative face count is
    /// refused ([`validate_mesh_topology`]) and an undecodable array is
    /// reported.
    ///
    /// [`Mesh::validate_topology`]: crate::usd_geom::Mesh::validate_topology
    /// [`validate_mesh_topology`]: crate::subset::validate_mesh_topology
    #[cfg(feature = "usd-geom")]
    MeshTopology,
    /// All subset families of each selected imageable, at their authored samples.
    #[cfg(feature = "usd-geom")]
    SubsetFamilies,
    /// A subset's direct parent must be imageable.
    #[cfg(feature = "usd-geom")]
    SubsetParent,
    /// Boundable prims must not have a Gprim ancestor.
    #[cfg(feature = "usd-geom")]
    GeometryEncapsulation,
    /// A rigid body must be xformable, not an instance proxy unless
    /// kinematic or disabled, have no scale orientation under a non-uniform
    /// scale, and usable `MassAPI` values.
    #[cfg(feature = "usd-physics")]
    PhysicsRigidBody,
    /// A Gprim collider: a plane may not move with a simulated body,
    /// implicit shapes and points need a uniform scale, points one width
    /// per point, and `MassAPI` values must be usable.
    #[cfg(feature = "usd-physics")]
    PhysicsCollider,
    /// An articulation root may not be nested or on a disabled rigid body.
    #[cfg(feature = "usd-physics")]
    PhysicsArticulation,
    /// A joint's `physics:body0` and `physics:body1` each target at most
    /// one prim, which must exist and be xformable, and at least one of
    /// them must be, or lie beneath, an enabled rigid body.
    #[cfg(feature = "usd-physics")]
    PhysicsJoint,
    /// Warns of authorship records a stronger explicit `apiSchemas` list
    /// drops, or that more than one prim spec applies.
    #[cfg(feature = "usd-media")]
    AuthorshipShadowing,
    /// An authorship record's `inputs` must hold whole `(name, value)`
    /// tuples.
    #[cfg(feature = "usd-media")]
    AuthorshipInputs,
    /// Material-binding relationships require `MaterialBindingAPI`.
    #[cfg(feature = "usd-shade")]
    MaterialBindingApi,
    /// Properties in the material:binding namespace must be relationships.
    #[cfg(feature = "usd-shade")]
    MaterialBindingPropertyKinds,
    /// A subset with a material binding must author `familyName`.
    #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
    SubsetMaterialBindFamilyName,
    /// A prim's `materialBind` subset family must not be `unrestricted`.
    #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
    SubsetsMaterialBindFamily,
    /// Validate authored shading connections with built-in connectability policies.
    #[cfg(feature = "usd-shade")]
    ShadingConnections,
    /// A connectable prim (a shader, node graph or material) is nested only
    /// in a connectable container, through connectable ancestors.
    #[cfg(feature = "usd-shade")]
    ShadingEncapsulation,
    /// A material holds no imageable prims, and no connectable prims but
    /// shaders and node graphs other than materials.
    #[cfg(feature = "usd-shade")]
    MaterialEncapsulation,
    /// Each material binding of a prim with `MaterialBindingAPI` targets a
    /// material, or a material and an applied collection.
    #[cfg(feature = "usd-shade")]
    MaterialBindingCollections,
    /// The texture a `UsdPreviewSurface`'s normal reads is a file and, an
    /// 8-bit one, read raw and scaled to [-1, 1].
    #[cfg(feature = "usd-shade")]
    NormalMapTexture,
    /// A shader's inputs have the types of the inputs of the shader node
    /// it names in the context's registry
    /// ([`ValidationContext::with_shader_nodes`]), which has that node.
    #[cfg(feature = "usd-shade")]
    ShaderSdrCompliance,
    /// A light is nested in no connectable prim but a light, a light
    /// filter in no material, and both only in connectable containers.
    #[cfg(feature = "usd-lux")]
    LightEncapsulation,
    /// A prim with a property `SkelBindingAPI` defines has the API applied.
    #[cfg(feature = "usd-skel")]
    SkelBindingApiApplied,
    /// A prim with `SkelBindingAPI` is a `SkelRoot` or beneath one.
    #[cfg(feature = "usd-skel")]
    SkelBindingApi,
}
/// How a rule uses time. This is inspectable before a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuleTimeDomain {
    /// Structural rule, independent of value sampling.
    Structural,
    /// Every caller-requested default/numeric time.
    RequestedTimes,
    /// Default time and all authored subset-index samples, matching `ValidateFamily`.
    AllSubsetSamples,
    /// Custom check enumerates its own authored samples; the context supplies
    /// canonical requested times but does not gather domain-specific samples.
    AuthoredTimes,
}
impl BuiltinRule {
    /// The rule's name, as a [`ValidationProblem`]'s `display` begins
    /// with it: its variant's name (`DefaultPrim`).
    #[must_use]
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    /// The validator's stable identifier: OpenUSD's validator name
    /// (`usdGeomValidators:StageMetadataChecker`) for a rule OpenUSD
    /// registers, `layerstack:<name>` for layerstack's own.
    #[must_use]
    pub fn identifier(self) -> &'static str {
        self.spec().identifier
    }

    /// What the rule checks, in a sentence (OpenUSD's validator `doc`).
    #[must_use]
    pub fn description(self) -> &'static str {
        self.spec().description
    }

    /// The rule's keywords, its plugin's first (`UsdGeomValidators`), as
    /// OpenUSD's `plugInfo.json` declares them; `LayerstackValidators` for
    /// layerstack's own rules.
    #[must_use]
    pub fn keywords(self) -> &'static [&'static str] {
        self.spec().keywords
    }

    /// Whether `keyword` is one of [`Self::keywords`].
    #[must_use]
    pub fn has_keyword(self, keyword: &str) -> bool {
        self.keywords().contains(&keyword)
    }

    /// The schema types whose prims a prim rule checks, by schema name
    /// (`Boundable`, `MaterialBindingAPI`); empty when it checks every
    /// prim. OpenUSD's `schemaTypes` name the same schemas by their C++
    /// type (`UsdGeomBoundable`).
    #[must_use]
    pub fn schema_types(self) -> &'static [&'static str] {
        self.spec().schema_types
    }

    /// What the rule runs on.
    #[must_use]
    pub fn domain(self) -> ValidatorDomain {
        self.spec().check.domain()
    }

    /// The actual temporal coverage of this rule.
    #[must_use]
    pub fn time_domain(self) -> RuleTimeDomain {
        self.spec().time_domain
    }

    /// The rule's declaration, as a [`Validator`] declares its own.
    #[must_use]
    pub fn metadata(self) -> ValidatorMetadata {
        let spec = self.spec();
        let texts = |list: &[&str]| list.iter().map(|&text| Arc::from(text)).collect();
        ValidatorMetadata {
            keywords: texts(spec.keywords),
            schema_types: texts(spec.schema_types),
            time_domain: spec.time_domain,
            fixers: spec.fixers.iter().map(FixerSpec::metadata).collect(),
            ..ValidatorMetadata::new(spec.identifier, spec.description, spec.check.domain())
        }
    }

    /// The rule's static declaration and check: one arm per rule.
    fn spec(self) -> &'static RuleSpec {
        match self {
            Self::CompositionErrors => &rules::COMPOSITION_ERRORS,
            Self::DefaultPrim => &rules::DEFAULT_PRIM,
            Self::AttributeTypes => &rules::ATTRIBUTE_TYPES,
            Self::AllowedTokens => &rules::ALLOWED_TOKENS,
            #[cfg(feature = "usd-geom")]
            Self::GeometryStageMetadata => &rules::GEOMETRY_STAGE_METADATA,
            #[cfg(feature = "usd-geom")]
            Self::MeshTopology => &rules::MESH_TOPOLOGY,
            #[cfg(feature = "usd-geom")]
            Self::SubsetFamilies => &rules::SUBSET_FAMILIES,
            #[cfg(feature = "usd-geom")]
            Self::SubsetParent => &rules::SUBSET_PARENT,
            #[cfg(feature = "usd-geom")]
            Self::GeometryEncapsulation => &rules::GEOMETRY_ENCAPSULATION,
            #[cfg(feature = "usd-physics")]
            Self::PhysicsRigidBody => &physics::RIGID_BODY,
            #[cfg(feature = "usd-physics")]
            Self::PhysicsCollider => &physics::COLLIDER,
            #[cfg(feature = "usd-physics")]
            Self::PhysicsArticulation => &physics::ARTICULATION,
            #[cfg(feature = "usd-physics")]
            Self::PhysicsJoint => &physics::JOINT,
            #[cfg(feature = "usd-media")]
            Self::AuthorshipShadowing => &media::AUTHORSHIP_SHADOWING,
            #[cfg(feature = "usd-media")]
            Self::AuthorshipInputs => &media::AUTHORSHIP_INPUTS,
            #[cfg(feature = "usd-shade")]
            Self::MaterialBindingApi => &rules::MATERIAL_BINDING_API,
            #[cfg(feature = "usd-shade")]
            Self::MaterialBindingPropertyKinds => &rules::MATERIAL_BINDING_PROPERTY_KINDS,
            #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
            Self::SubsetMaterialBindFamilyName => &rules::SUBSET_MATERIAL_BIND_FAMILY_NAME,
            #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
            Self::SubsetsMaterialBindFamily => &rules::SUBSETS_MATERIAL_BIND_FAMILY,
            #[cfg(feature = "usd-shade")]
            Self::ShadingConnections => &rules::SHADING_CONNECTIONS,
            #[cfg(feature = "usd-shade")]
            Self::ShadingEncapsulation => &shade::ENCAPSULATION,
            #[cfg(feature = "usd-shade")]
            Self::MaterialEncapsulation => &shade::MATERIAL_ENCAPSULATION,
            #[cfg(feature = "usd-shade")]
            Self::MaterialBindingCollections => &shade::MATERIAL_BINDING_COLLECTION,
            #[cfg(feature = "usd-shade")]
            Self::NormalMapTexture => &shade::NORMAL_MAP_TEXTURE,
            #[cfg(feature = "usd-shade")]
            Self::ShaderSdrCompliance => &shade::SHADER_SDR_COMPLIANCE,
            #[cfg(feature = "usd-lux")]
            Self::LightEncapsulation => &lux::ENCAPSULATION,
            #[cfg(feature = "usd-skel")]
            Self::SkelBindingApiApplied => &skel::BINDING_API_APPLIED,
            #[cfg(feature = "usd-skel")]
            Self::SkelBindingApi => &skel::BINDING_API,
        }
    }
}
/// How serious a finding is: OpenUSD's `UsdValidationErrorType`. Only
/// errors make a report invalid ([`ValidationReport::is_valid`]), as
/// `usdchecker` fails on errors and, with `--strict`, on warnings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The scene breaks a rule (`UsdValidationErrorType::Error`).
    Error,
    /// The scene is valid but likely not what was meant
    /// (`UsdValidationErrorType::Warn`).
    Warning,
    /// A remark (`UsdValidationErrorType::Info`).
    Info,
}
impl Severity {
    /// The severity as a word: `error`, `warning` or `info`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}
/// Namespace coverage. A subtree includes its root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidationScope {
    /// Composed stage and root-layer metadata.
    Stage,
    /// Exactly one prim; its relationships may refer outside the scope.
    Prim(PathId),
    /// A prim and its composed descendants.
    Subtree(PathId),
}
/// An authored source for navigation; absent for computed/fallback-only sites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationSource {
    /// Source layer, not necessarily the root layer.
    pub layer: LayerId,
    /// Variant-qualified authored spec; none for layer metadata.
    pub spec: Option<SpecPath>,
}
/// The composed location and, where known, the authored source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationSite {
    /// The composed prim, absent for stage or layer findings and for
    /// spec-only findings without a composed location.
    pub prim: Option<PathId>,
    /// Property token for a property-specific violation.
    pub property: Option<TokenId>,
    /// Authored origin when known without guessing a contributing spec.
    pub source: Option<ValidationSource>,
}
impl ValidationSite {
    /// The stage as a whole, as OpenUSD's `UsdValidationErrorSite(stage,
    /// SdfPath("/"))` names it: no prim, property or layer. A finding
    /// about a layer's metadata names the layer ([`Self::layer`]).
    #[must_use]
    pub fn stage() -> Self {
        Self {
            prim: None,
            property: None,
            source: None,
        }
    }

    /// A layer as a whole, as OpenUSD's `UsdValidationErrorSite(layer,
    /// SdfPath())` names it.
    #[must_use]
    pub fn layer(layer: LayerId) -> Self {
        Self {
            prim: None,
            property: None,
            source: Some(ValidationSource { layer, spec: None }),
        }
    }

    /// A spec in a layer, as OpenUSD's `UsdValidationErrorSite(layer,
    /// specPath)` names it: no composed prim or property.
    #[must_use]
    pub fn spec(layer: LayerId, spec: SpecPath) -> Self {
        Self {
            prim: None,
            property: None,
            source: Some(ValidationSource {
                layer,
                spec: Some(spec),
            }),
        }
    }

    /// A prim, at the strongest spec that authors it.
    #[must_use]
    pub fn prim(scene: &Scene<'_>, prim: PathId) -> Self {
        let source = scene
            .prim(prim)
            .and_then(|prim| prim.prim_stack().into_iter().next())
            .map(|(layer, spec)| ValidationSource {
                layer,
                spec: Some(spec),
            });
        Self {
            prim: Some(prim),
            property: None,
            source,
        }
    }

    /// A property, at the strongest spec that authors it; none for a
    /// property only its schema defines.
    #[must_use]
    pub fn property(scene: &Scene<'_>, prim: PathId, property: TokenId) -> Self {
        let source = scene
            .property(layerstack::PropertyPath::new(prim, property))
            .and_then(|property| property.opinions().first())
            .map(|op| ValidationSource {
                layer: op.layer(),
                spec: Some(op.spec_path()),
            });
        Self {
            prim: Some(prim),
            property: Some(property),
            source,
        }
    }
}
/// A type name, retaining array-ness without incidental default-value storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeTypeName {
    /// Scalar USD type name.
    pub name: Arc<str>,
    /// Whether this is an array declaration.
    pub is_array: bool,
}
/// Typed violated invariants. Built-in diagnostics do not require prose parsing.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ValidationProblemKind {
    /// A finding described by its code and message: what a custom
    /// validator reports, and what a built-in rule reports when the
    /// problem's site, code and message say all a consumer acts on, as an
    /// OpenUSD `UsdValidationError` does.
    Finding {
        /// Stable code within the producing validator: OpenUSD's error
        /// name (`MissingUpAxisMetadata`) for a built-in rule.
        code: Arc<str>,
        /// Human-readable invariant violation.
        message: Arc<str>,
        /// Optional USD-value details; consumers interpret the rule's payload.
        details: Option<layerstack::Value>,
    },
    /// A composition operator was ignored; original structured details are retained.
    Composition(CompositionError),
    /// Root defaultPrim is absent, malformed, or points outside the composed stage.
    InvalidDefaultPrim,
    /// One authored spec declares another type than the attribute resolves
    /// with. Its values are then not what readers of the attribute's type
    /// find: a typed read at the default time skips them for a weaker
    /// opinion of the right type, as OpenUSD's `UsdAttribute::Get<T>` does.
    AttributeTypeMismatch {
        /// The type the attribute resolves with: the schema's when a schema
        /// defines the attribute, else the composed declaration.
        expected: Option<AttributeTypeName>,
        /// The composed declaration: the strongest type name the
        /// attribute's specs author.
        declared: Option<AttributeTypeName>,
        /// The type the prim's schema defines, if it defines the attribute.
        schema: Option<AttributeTypeName>,
        /// This source's authored declaration.
        authored: Option<AttributeTypeName>,
    },
    /// A token attribute resolves to a token, or a token array holds one,
    /// that its `allowedTokens` does not list. The site names the attribute
    /// and the source of the value; the problem's time, a varying
    /// attribute's requested time.
    DisallowedToken {
        /// The token the attribute's value holds.
        value: Arc<str>,
        /// Its index, when the value is a token array.
        index: Option<usize>,
        /// The attribute's composed `allowedTokens`, in their order.
        allowed: Vec<Arc<str>>,
    },
    /// Stage metadata neither the session nor the root layer authors;
    /// schema fallbacks do not satisfy authoring.
    #[cfg(feature = "usd-geom")]
    MissingGeometryMetadata(&'static str),
    /// A mesh topology failure at the diagnostic's time.
    #[cfg(feature = "usd-geom")]
    MeshTopology(crate::subset::MeshTopologyError),
    /// An invalid subset family, reported once at its imageable as OpenUSD's
    /// `SubsetFamilies` reports `UsdGeomSubset::ValidateFamily`'s reason.
    #[cfg(feature = "usd-geom")]
    SubsetFamily {
        /// Family name.
        family: String,
        /// Every violation, each with its subset (or the geometry) and time.
        problems: Vec<crate::subset::SubsetProblem>,
    },
    /// A subset's direct parent is not imageable.
    #[cfg(feature = "usd-geom")]
    SubsetParentNotImageable,
    /// The offending Gprim ancestor of a boundable.
    #[cfg(feature = "usd-geom")]
    GprimAncestor(PathId),
    /// Binding relationships exist without the applied API.
    #[cfg(feature = "usd-shade")]
    MissingMaterialBindingApi,
    /// A binding-namespace property is an attribute.
    #[cfg(feature = "usd-shade")]
    MaterialBindingNotRelationship,
    /// A bound subset has no authored familyName value.
    #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
    MissingMaterialSubsetFamilyName,
    /// A materialBind family has the unrestricted family type.
    #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
    UnrestrictedMaterialSubsetFamily,
    /// A connection rejected by the existing built-in shading policy.
    #[cfg(feature = "usd-shade")]
    ShadingConnection(crate::shading::ConnectionError),
    /// A shading connection points at a prim rather than a property.
    #[cfg(feature = "usd-shade")]
    ShadingSourceNotProperty(layerstack::TargetPath),
    /// A shader names a source asset or source code for a source type
    /// that no node is registered for in the context's shader nodes
    /// ([`ValidationContext::with_shader_nodes`]), so it was not checked
    /// against one. OpenUSD parses the source on its first lookup; here the
    /// host parses it and registers the node under the request's key
    /// ([`ShaderImplementation::source_key`],
    /// [`ShaderNodeRegistry::register_source`]) for the next run to find:
    /// [`shader_source_requests`] lists every source to register.
    ///
    /// [`ShaderImplementation::source_key`]: crate::sdr::ShaderImplementation::source_key
    /// [`ShaderNodeRegistry::register_source`]: crate::sdr::ShaderNodeRegistry::register_source
    /// [`shader_source_requests`]: crate::sdr::shader_source_requests
    #[cfg(feature = "usd-shade")]
    UnregisteredShaderSource(alloc::boxed::Box<crate::sdr::ShaderImplementation>),
}
impl ValidationProblemKind {
    /// The problem's stable code: OpenUSD's error name for what it
    /// reports (`MissingDefaultPrim`, `InvalidNestedGprims`), the
    /// finding's own for [`Self::Finding`].
    #[must_use]
    pub fn code(&self) -> &str {
        match self {
            Self::Finding { code, .. } => code,
            Self::Composition(_) => "CompositionError",
            Self::InvalidDefaultPrim => "MissingDefaultPrim",
            Self::AttributeTypeMismatch { .. } => "AttributeTypeMismatch",
            Self::DisallowedToken { .. } => "DisallowedToken",
            #[cfg(feature = "usd-geom")]
            Self::MissingGeometryMetadata("upAxis") => "MissingUpAxisMetadata",
            #[cfg(feature = "usd-geom")]
            Self::MissingGeometryMetadata(_) => "MissingMetersPerUnitMetadata",
            #[cfg(feature = "usd-geom")]
            Self::MeshTopology(_) => "InvalidMeshTopology",
            #[cfg(feature = "usd-geom")]
            Self::SubsetFamily { .. } => "InvalidSubsetFamily",
            #[cfg(feature = "usd-geom")]
            Self::SubsetParentNotImageable => "NotImageableSubsetParent",
            #[cfg(feature = "usd-geom")]
            Self::GprimAncestor(_) => "InvalidNestedGprims",
            #[cfg(feature = "usd-shade")]
            Self::MissingMaterialBindingApi => "MissingMaterialBindingAPI",
            #[cfg(feature = "usd-shade")]
            Self::MaterialBindingNotRelationship => "MaterialBindingPropNotARel",
            #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
            Self::MissingMaterialSubsetFamilyName => "MissingFamilyNameOnGeomSubset",
            #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
            Self::UnrestrictedMaterialSubsetFamily => "InvalidFamilyType",
            #[cfg(feature = "usd-shade")]
            Self::ShadingConnection(_) => "InvalidShadingConnection",
            #[cfg(feature = "usd-shade")]
            Self::ShadingSourceNotProperty(_) => "ShadingSourceNotProperty",
            #[cfg(feature = "usd-shade")]
            Self::UnregisteredShaderSource(_) => "UnregisteredShaderSource",
        }
    }
}
/// One finding emitted by a selected rule: OpenUSD's `UsdValidationError`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ValidationProblem {
    /// Producing rule.
    pub rule: ValidatorId,
    /// How serious the finding is.
    pub severity: Severity,
    /// Exact location, including authored source when known: OpenUSD's
    /// first error site.
    pub site: ValidationSite,
    // Context for a spec-only OpenUSD site, even behind a reference.
    spec_context: Option<layerstack::PropertyPath>,
    /// Further sites the finding involves, in OpenUSD's order after the
    /// first (a texture that feeds the shader at `site`); usually none.
    pub related: Vec<ValidationSite>,
    /// Some only for value-time-dependent failures.
    pub time: Option<Time>,
    /// Machine-readable error details.
    pub kind: ValidationProblemKind,
}
impl ValidationProblem {
    /// The affected property in the composed namespace, if known.
    ///
    /// For [`BuiltinRule::AttributeTypes`], [`Self::site`] names the exact
    /// offending layer spec, as in OpenUSD. A stage-wide run can report
    /// that same spec through several references. This path distinguishes
    /// each use without a separate validation pass per prim.
    #[must_use]
    pub fn composed_property(&self) -> Option<layerstack::PropertyPath> {
        self.spec_context.or_else(|| {
            Some(layerstack::PropertyPath::new(
                self.site.prim?,
                self.site.property?,
            ))
        })
    }

    /// The problem's stable code within its validator
    /// ([`ValidationProblemKind::code`]): OpenUSD's error name.
    #[must_use]
    pub fn code(&self) -> &str {
        self.kind.code()
    }

    /// The validator's identifier and the code, joined by a dot, as
    /// OpenUSD's `UsdValidationError::GetIdentifier` writes them
    /// (`usdGeomValidators:StageMetadataChecker.MissingUpAxisMetadata`).
    #[must_use]
    pub fn identifier(&self) -> String {
        alloc::format!("{}.{}", self.rule.identifier(), self.code())
    }

    /// The problem in words, its paths and names written as text with
    /// `store`, the store the stage was composed from: the rule, the
    /// prim or property and the spec that authors it, the time, and what
    /// is wrong (that an attribute is authored as `float` but resolves as
    /// `double`).
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl core::fmt::Display + 'a {
        crate::diagnostic::Shown(move |f: &mut core::fmt::Formatter<'_>| {
            let (paths, tokens) = (store.paths(), store.tokens());
            match &self.rule {
                ValidatorId::Builtin(rule) => write!(f, "{}: ", rule.name())?,
                ValidatorId::Custom(id) => write!(f, "{id}: ")?,
            }
            if self.severity != Severity::Error {
                write!(f, "{}: ", self.severity.name())?;
            }
            match (self.site.prim, self.site.property) {
                (Some(prim), Some(property)) => write!(
                    f,
                    "{}",
                    layerstack::PropertyPath::new(prim, property).display(paths, tokens)
                )?,
                (Some(prim), None) => f.write_str(&paths.display(prim, tokens))?,
                (None, _) => match &self.site.source {
                    Some(ValidationSource {
                        layer,
                        spec: Some(spec),
                    }) => write!(
                        f,
                        "{} in {}",
                        spec.display(paths, tokens),
                        Names(Some(store)).layer(*layer)
                    )?,
                    Some(source) => {
                        write!(f, "the layer {}", Names(Some(store)).layer(source.layer))?;
                    }
                    None => f.write_str("the stage")?,
                },
            }
            if let Some(source) = self
                .site
                .source
                .as_ref()
                .filter(|_| self.site.prim.is_some())
            {
                match &source.spec {
                    Some(spec) => write!(
                        f,
                        " (authored at {} in {})",
                        spec.display(paths, tokens),
                        Names(Some(store)).layer(source.layer)
                    )?,
                    None => write!(f, " (in {})", Names(Some(store)).layer(source.layer))?,
                }
            }
            if let Some(property) = self.spec_context
                && self
                    .site
                    .source
                    .as_ref()
                    .and_then(|s| s.spec.as_ref())
                    .is_some_and(|spec| spec.prim_path() != property.prim_path())
            {
                write!(f, " (composed at {})", property.display(paths, tokens))?;
            }
            match self.time {
                Some(Time::At { code, .. }) => write!(f, " at time {code}")?,
                Some(Time::Default) => f.write_str(" at the default time")?,
                None => {}
            }
            f.write_str(": ")?;
            let type_name = |name: &Option<AttributeTypeName>| match name {
                Some(name) if name.is_array => alloc::format!("`{}[]`", name.name),
                Some(name) => alloc::format!("`{}`", name.name),
                None => String::from("no type"),
            };
            match &self.kind {
                ValidationProblemKind::Finding { code, message, .. } => {
                    write!(f, "{code}: {message}")
                }
                ValidationProblemKind::Composition(error) => {
                    write!(f, "{}", error.display(store))
                }
                ValidationProblemKind::InvalidDefaultPrim => f.write_str(
                    "the root layer's `defaultPrim` is absent, malformed or names no composed \
                     root prim",
                ),
                ValidationProblemKind::AttributeTypeMismatch {
                    expected, authored, ..
                } => write!(
                    f,
                    "authored as {}, but it resolves as {}",
                    type_name(authored),
                    type_name(expected)
                ),
                ValidationProblemKind::DisallowedToken {
                    value,
                    index,
                    allowed,
                } => {
                    write!(f, "the token `{value}`")?;
                    if let Some(index) = index {
                        write!(f, " at index {index}")?;
                    }
                    f.write_str(" is not one of its `allowedTokens` [")?;
                    for (index, token) in allowed.iter().enumerate() {
                        let comma = if index == 0 { "" } else { ", " };
                        write!(f, "{comma}\"{token}\"")?;
                    }
                    f.write_str("]")
                }
                #[cfg(feature = "usd-geom")]
                ValidationProblemKind::MissingGeometryMetadata(key) => {
                    write!(f, "neither the session nor the root layer authors `{key}`")
                }
                #[cfg(feature = "usd-geom")]
                ValidationProblemKind::MeshTopology(error) => write!(f, "{}", error.display(store)),
                #[cfg(feature = "usd-geom")]
                ValidationProblemKind::SubsetFamily { family, problems } => {
                    write!(f, "the `{family}` subset family is invalid:")?;
                    for (at, problem) in problems.iter().enumerate() {
                        let separator = if at == 0 { " " } else { "; " };
                        write!(
                            f,
                            "{separator}{} at {}",
                            problem.kind,
                            paths.display(problem.path, tokens)
                        )?;
                        match problem.time {
                            Time::At { code, .. } => write!(f, " at time {code}")?,
                            Time::Default => {}
                        }
                    }
                    Ok(())
                }
                #[cfg(feature = "usd-geom")]
                ValidationProblemKind::SubsetParentNotImageable => {
                    f.write_str("the subset's parent is not imageable")
                }
                #[cfg(feature = "usd-geom")]
                ValidationProblemKind::GprimAncestor(ancestor) => write!(
                    f,
                    "a boundable beneath the Gprim {}",
                    paths.display(*ancestor, tokens)
                ),
                #[cfg(feature = "usd-shade")]
                ValidationProblemKind::MissingMaterialBindingApi => {
                    f.write_str("material binding relationships without `MaterialBindingAPI`")
                }
                #[cfg(feature = "usd-shade")]
                ValidationProblemKind::MaterialBindingNotRelationship => {
                    f.write_str("a `material:binding` property that is an attribute")
                }
                #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
                ValidationProblemKind::MissingMaterialSubsetFamilyName => {
                    f.write_str("a bound subset authors no `familyName`")
                }
                #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
                ValidationProblemKind::UnrestrictedMaterialSubsetFamily => {
                    f.write_str("the `materialBind` subset family is unrestricted")
                }
                #[cfg(feature = "usd-shade")]
                ValidationProblemKind::ShadingConnection(error) => {
                    write!(f, "{}", error.display(store))
                }
                #[cfg(feature = "usd-shade")]
                ValidationProblemKind::ShadingSourceNotProperty(source) => write!(
                    f,
                    "the connection source {} is a prim, not a property",
                    source.display(paths, tokens)
                ),
                #[cfg(feature = "usd-shade")]
                ValidationProblemKind::UnregisteredShaderSource(request) => {
                    use crate::sdr::ShaderImplementation;
                    match &**request {
                        ShaderImplementation::SourceAsset(asset) => {
                            write!(f, "the source asset @{}@", asset.asset.asset_path)?;
                            if let Some(name) = &asset.sub_identifier {
                                write!(f, " (`{name}`)")?;
                            }
                            write!(f, " it names for `{}`", asset.shading_system)?;
                        }
                        ShaderImplementation::SourceCode(code) => {
                            write!(f, "the source code it names for `{}`", code.shading_system)?;
                        }
                        ShaderImplementation::Identifier(id) => write!(f, "`{id}`")?,
                    }
                    f.write_str(
                        " has no node in the shader-node registry, so the shader was not \
                         checked against it; parse the source and register its node under the \
                         request's key (`ShaderNodeRegistry::register_source`)",
                    )
                }
            }
        })
    }
}
/// Work counters count actual explicit operations, not estimated elapsed time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidationWork {
    /// Selected composed prims visited, excluding the pseudo-root.
    pub prims: usize,
    /// All rule invocations, including failed custom callbacks; stage checks
    /// run once, prim checks once per selected prim.
    pub rule_invocations: usize,
    /// Custom callback invocations, including failures.
    pub custom_invocations: usize,
    /// Authored property declarations inspected for type conflicts.
    pub property_specs: usize,
    /// Token attribute values read and checked against `allowedTokens`.
    pub token_values: usize,
    /// Mesh topology evaluations at distinct requested times.
    pub mesh_time_evaluations: usize,
    /// Calls into the subset-family validator; each may read multiple times.
    pub subset_families: usize,
    /// Individual connection targets examined.
    pub connections: usize,
}
/// Result for selected built-in/custom checks, scope and times. Execution
/// failures are separate from scene violations; inspect `is_complete` as well.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ValidationReport {
    /// Rule selection in canonical order.
    pub rules: Vec<ValidatorId>,
    /// Scope used for the run.
    pub scope: ValidationScope,
    /// Requested times, sorted and deduplicated; see each rule's time domain.
    pub times: Vec<Time>,
    /// Deterministic rule/namespace/property/source/sample order.
    pub problems: Vec<ValidationProblem>,
    /// Custom callbacks that could not complete, in rule/target execution order.
    /// Findings from those failed invocations are discarded.
    pub failures: Vec<ValidationExecutionFailure>,
    /// Observable work performed.
    pub work: ValidationWork,
}
impl ValidationReport {
    /// Whether every scheduled check completed successfully.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.failures.is_empty()
    }
    /// Whether every check completed and found no [`Severity::Error`]
    /// in its documented coverage; warnings and remarks leave a report
    /// valid, as `usdchecker` passes them without `--strict`.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.is_complete() && !self.problems.iter().any(|p| p.severity == Severity::Error)
    }
    /// The problems of `severity`, in report order.
    pub fn problems_of(&self, severity: Severity) -> impl Iterator<Item = &ValidationProblem> + '_ {
        self.problems.iter().filter(move |p| p.severity == severity)
    }
    /// The problems whose authored source is in `layer`, in report order: an
    /// overlay validated against the stage it composes into, without
    /// findings its basis already had. Problems with no authored source
    /// (stage metadata, computed sites) are left out.
    pub fn problems_authored_in(
        &self,
        layer: LayerId,
    ) -> impl Iterator<Item = &ValidationProblem> + '_ {
        self.problems
            .iter()
            .filter(move |p| p.site.source.as_ref().is_some_and(|s| s.layer == layer))
    }
}
/// Invalid request; no partial report is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidationError {
    /// The explicit time list is empty or contains a nonfinite numeric time.
    InvalidTimes,
    /// The prim/subtree root is absent from the composed stage.
    MissingScopePrim(PathId),
}
impl ValidationError {
    /// The error in words, the scope's root written as its path with `store`,
    /// the store the stage was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(&'a self, store: &'a dyn LayerStore) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}
impl Describe for ValidationError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("invalid validation request: ")?;
        match self {
            Self::InvalidTimes => {
                f.write_str("the time list is empty or has a time that is not finite")
            }
            Self::MissingScopePrim(path) => write!(
                f,
                "no composed prim is at {}, the root of the requested scope",
                names.path(*path)
            ),
        }
    }
}
impl core::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for ValidationError {}
/// Explicit, reusable built-in selection and caller-owned custom validators,
/// with the inputs a host supplies to the rules that need them: the shader
/// nodes shaders are checked against (`with_shader_nodes`, with the
/// `usd-shade` feature) and,
/// per run, the resolver the scene was composed with
/// ([`Self::validate_with_resolver`]). No hidden registry, dynamic loading
/// or cache.
#[derive(Clone, Debug)]
pub struct ValidationContext {
    rules: Vec<BuiltinRule>,
    custom: Vec<custom::RegisteredValidator>,
    #[cfg(feature = "usd-shade")]
    shader_nodes: Arc<crate::sdr::ShaderNodeRegistry>,
}
impl Default for ValidationContext {
    /// Every built-in rule, checking shaders against the nodes a stock
    /// OpenUSD install registers (`sdr::ShaderNodeRegistry::openusd`), as
    /// `usdchecker` does there.
    fn default() -> Self {
        let context = Self::new(Self::builtins().iter().copied());
        #[cfg(feature = "usd-shade")]
        let context =
            context.with_shader_nodes(Arc::new(crate::sdr::ShaderNodeRegistry::openusd()));
        context
    }
}
impl ValidationContext {
    /// Selects rules; duplicates are removed and declaration order is
    /// canonical. Shaders are checked against an empty shader-node
    /// registry until `with_shader_nodes` gives one.
    #[must_use]
    pub fn new(rules: impl IntoIterator<Item = BuiltinRule>) -> Self {
        let mut rules: Vec<_> = rules.into_iter().collect();
        sort::sort_unstable(&mut rules);
        rules.dedup();
        Self {
            rules,
            custom: Vec::new(),
            #[cfg(feature = "usd-shade")]
            shader_nodes: Arc::new(crate::sdr::ShaderNodeRegistry::new()),
        }
    }
    /// With `registry` as the shader nodes the rules that look shaders up
    /// check them against, as OpenUSD's validators ask its `SdrRegistry`:
    /// the caller's registry, shared, not copied. A host registers in it
    /// the nodes it parses for the sources its shaders name
    /// ([`shader_source_requests`](crate::sdr::shader_source_requests))
    /// before it validates.
    #[cfg(feature = "usd-shade")]
    #[must_use]
    pub fn with_shader_nodes(mut self, registry: Arc<crate::sdr::ShaderNodeRegistry>) -> Self {
        self.shader_nodes = registry;
        self
    }
    /// The shader nodes the rules check shaders against.
    #[cfg(feature = "usd-shade")]
    #[must_use]
    pub fn shader_nodes(&self) -> &Arc<crate::sdr::ShaderNodeRegistry> {
        &self.shader_nodes
    }
    /// Every built-in rule available with the current feature set.
    #[must_use]
    pub const fn builtins() -> &'static [BuiltinRule] {
        &[
            BuiltinRule::CompositionErrors,
            BuiltinRule::DefaultPrim,
            BuiltinRule::AttributeTypes,
            BuiltinRule::AllowedTokens,
            #[cfg(feature = "usd-geom")]
            BuiltinRule::GeometryStageMetadata,
            #[cfg(feature = "usd-geom")]
            BuiltinRule::MeshTopology,
            #[cfg(feature = "usd-geom")]
            BuiltinRule::SubsetFamilies,
            #[cfg(feature = "usd-geom")]
            BuiltinRule::SubsetParent,
            #[cfg(feature = "usd-geom")]
            BuiltinRule::GeometryEncapsulation,
            #[cfg(feature = "usd-physics")]
            BuiltinRule::PhysicsRigidBody,
            #[cfg(feature = "usd-physics")]
            BuiltinRule::PhysicsCollider,
            #[cfg(feature = "usd-physics")]
            BuiltinRule::PhysicsArticulation,
            #[cfg(feature = "usd-physics")]
            BuiltinRule::PhysicsJoint,
            #[cfg(feature = "usd-media")]
            BuiltinRule::AuthorshipShadowing,
            #[cfg(feature = "usd-media")]
            BuiltinRule::AuthorshipInputs,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::MaterialBindingApi,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::MaterialBindingPropertyKinds,
            #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
            BuiltinRule::SubsetMaterialBindFamilyName,
            #[cfg(all(feature = "usd-shade", feature = "usd-geom"))]
            BuiltinRule::SubsetsMaterialBindFamily,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::ShadingConnections,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::ShadingEncapsulation,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::MaterialEncapsulation,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::MaterialBindingCollections,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::NormalMapTexture,
            #[cfg(feature = "usd-shade")]
            BuiltinRule::ShaderSdrCompliance,
            #[cfg(feature = "usd-lux")]
            BuiltinRule::LightEncapsulation,
            #[cfg(feature = "usd-skel")]
            BuiltinRule::SkelBindingApiApplied,
            #[cfg(feature = "usd-skel")]
            BuiltinRule::SkelBindingApi,
        ]
    }
    /// The built-in rule whose [`BuiltinRule::identifier`] or
    /// [`BuiltinRule::name`] is `name`, among those compiled in.
    #[must_use]
    pub fn builtin(name: &str) -> Option<BuiltinRule> {
        Self::builtins()
            .iter()
            .copied()
            .find(|rule| rule.identifier() == name || rule.name() == name)
    }
    /// The selected built-in rules in their execution order.
    #[must_use]
    pub fn rules(&self) -> &[BuiltinRule] {
        &self.rules
    }
    /// Every selected validator, built-in rules first, then custom ones
    /// in identifier order: the order a run executes them in.
    pub fn validators(&self) -> impl Iterator<Item = (ValidatorId, ValidatorMetadata)> + '_ {
        self.rules
            .iter()
            .map(|&rule| (ValidatorId::Builtin(rule), rule.metadata()))
            .chain(self.custom.iter().map(|registered| {
                (
                    ValidatorId::Custom(registered.metadata.id.clone()),
                    registered.metadata.clone(),
                )
            }))
    }
    /// Runs selected checks against an immutable scene snapshot. Numeric times
    /// must be finite; at least one time is required even for structural-only
    /// selections. Empty rule selections are valid and perform no rule work.
    pub fn validate(
        &self,
        scene: &Scene<'_>,
        scope: ValidationScope,
        times: &[Time],
    ) -> Result<ValidationReport, ValidationError> {
        self.run(scene, scope, times, None)
    }
    /// Runs as [`Self::validate`] does, with the asset paths the rules look
    /// up anchored by `resolver`, the resolver the scene was composed with
    /// (`StageDocument::layer_locations` in `layerstack_io`): a shader's
    /// source asset is then looked up by the identifier it anchors to
    /// (`sdr::ShaderImplementation::anchored_by`), the key a host that
    /// anchors registers the node it parses under. Anchoring reads nothing.
    pub fn validate_with_resolver(
        &self,
        scene: &Scene<'_>,
        scope: ValidationScope,
        times: &[Time],
        resolver: &dyn layerstack::AssetResolver,
    ) -> Result<ValidationReport, ValidationError> {
        self.run(scene, scope, times, Some(resolver))
    }
    fn run(
        &self,
        scene: &Scene<'_>,
        scope: ValidationScope,
        times: &[Time],
        resolver: Option<&dyn layerstack::AssetResolver>,
    ) -> Result<ValidationReport, ValidationError> {
        let inputs = spec::RunInputs {
            #[cfg(feature = "usd-shade")]
            shader_nodes: &self.shader_nodes,
            resolver,
        };
        rules::validate(&self.rules, &self.custom, inputs, scene, scope, times)
    }
}

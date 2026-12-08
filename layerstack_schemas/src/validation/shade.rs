// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The validators of OpenUSD's `usdShadeValidators` plugin that check
//! shading networks (`pxr/usdValidation/usdShadeValidators/validators.cpp`).
//!
//! Spec: AOUSD Core §12.4 (shading connections and encapsulation).

use super::*;
use alloc::string::ToString;
use alloc::vec;
use layerstack::{PropertyPath, TargetPath};

/// Whether the prim at `path` is connectable: OpenUSD's
/// `UsdShadeConnectableAPI(prim)` holds a behavior for it.
pub(super) fn connectable(scene: &Scene<'_>, path: PathId) -> bool {
    scene.connectable_behavior(path).is_some()
}

/// The prim's type name, as `UsdPrim::GetTypeName` writes it in a message.
pub(super) fn type_name<'a>(scene: &Scene<'a>, path: PathId) -> &'a str {
    scene
        .prim(path)
        .and_then(layerstack::Prim::type_name)
        .unwrap_or("")
}

/// The prim's path, as a message writes it.
pub(super) fn path_text(scene: &Scene<'_>, path: PathId) -> String {
    scene.store().paths().display(path, scene.store().tokens())
}

/// The parent of `prim`, unless it is the pseudo-root.
pub(super) fn parent(scene: &Scene<'_>, prim: PathId) -> Option<PathId> {
    scene
        .parent(prim)
        .filter(|&parent| Some(parent) != scene.root())
}

/// OpenUSD's connectable encapsulation rule, as both its shade and its lux
/// `EncapsulationRulesValidator` apply it to a connectable `prim`: a
/// connectable parent must be a container (`ConnectableInNonContainer`),
/// and a prim under a non-connectable parent may have no connectable
/// ancestor above it (`InvalidConnectableHierarchy`).
///
/// Spec: AOUSD Core §12.4 (connectable containers).
pub(super) fn connectable_encapsulation(
    scene: &Scene<'_>,
    prim: PathId,
    parent: PathId,
    findings: &mut Findings<'_>,
) {
    let prim_text = || {
        alloc::format!(
            "Connectable {} <{}>",
            type_name(scene, prim),
            path_text(scene, prim)
        )
    };
    match scene.connectable_behavior(parent) {
        Some(behavior) if !behavior.is_container => {
            findings.error(
                ValidationSite::prim(scene, prim),
                "ConnectableInNonContainer",
                alloc::format!(
                    "{} cannot reside under a non-Container Connectable {}",
                    prim_text(),
                    type_name(scene, parent)
                ),
            );
        }
        Some(_) => {}
        None => {
            let mut ancestor = self::parent(scene, parent);
            while let Some(current) = ancestor {
                if connectable(scene, current) {
                    let parent_name = scene.prim(parent).map_or("", layerstack::Prim::name);
                    findings.error(
                        ValidationSite::prim(scene, prim),
                        "InvalidConnectableHierarchy",
                        alloc::format!(
                            "{} can only have Connectable Container ancestors up to {} \
                             ancestor <{}>, but its parent {} is a {}.",
                            prim_text(),
                            type_name(scene, current),
                            path_text(scene, current),
                            parent_name,
                            type_name(scene, parent)
                        ),
                    );
                    return;
                }
                ancestor = self::parent(scene, current);
            }
        }
    }
}

/// `usdShadeValidators:EncapsulationRulesValidator`.
pub(super) const ENCAPSULATION: RuleSpec = RuleSpec {
    name: "ShadingEncapsulation",
    identifier: "usdShadeValidators:EncapsulationRulesValidator",
    description: "Connectable prims (e.g. Shader, Material, etc) can only be nested inside other \
                  Container-like Connectable prims. Container-like prims include Material, \
                  NodeGraph. Shader is not a Container-like prim.",
    keywords: &["UsdShadeValidators"],
    schema_types: &["Shader", "Material", "NodeGraph"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(encapsulation),
    fixers: &[],
};

/// OpenUSD: `_EncapsulationValidator` of `usdShadeValidators`.
fn encapsulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if !connectable(scene, prim) {
        return;
    }
    if let Some(parent) = parent(scene, prim) {
        connectable_encapsulation(scene, prim, parent, findings);
    }
}

/// `usdShadeValidators:EncapsulationMaterialValidator`.
pub(super) const MATERIAL_ENCAPSULATION: RuleSpec = RuleSpec {
    name: "MaterialEncapsulation",
    identifier: "usdShadeValidators:EncapsulationMaterialValidator",
    description: "UsdShadeNodeGraph derived and UsdShadeShader derived are the only connectable \
                  types found within a UsdShadeMaterial prim, but not UsdShadeMaterial (which is \
                  UsdShadeNodeGraph derived) itself. Additionally no imageable prims should be \
                  found within a UsdShadeMaterial.",
    keywords: &["UsdShadeValidators"],
    schema_types: &["Material"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(material_encapsulation),
    fixers: &[],
};

/// OpenUSD: `_EncapsulationMaterialValidator`. A material's descendants
/// are those `UsdPrim::GetDescendants` visits: the default predicate,
/// without instance proxies.
///
/// Spec: AOUSD Core §11.3 (default traversal predicate).
fn material_encapsulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    // `UsdPrim::GetDescendants` traverses instance proxies beneath a
    // material that is one (`Usd_CreatePredicateForTraversal`).
    let predicate = layerstack::PrimPredicate {
        traverse_instance_proxies: scene
            .prim(prim)
            .is_some_and(|material| material.is_instance_proxy()),
        ..layerstack::PrimPredicate::DEFAULT
    };
    let descendants: Vec<PathId> = scene
        .stage()
        .prim_range(prim, scene.store(), predicate)
        .filter(|&descendant| descendant != prim)
        .collect();
    for descendant in descendants {
        let describe = |what: &str| {
            alloc::format!(
                "{what} <{}> of type {} is not a valid {}descendant of Material <{}>.",
                path_text(scene, descendant),
                type_name(scene, descendant),
                if what == "Imageable" {
                    ""
                } else {
                    "connectable "
                },
                path_text(scene, prim)
            )
        };
        if scene.is_a(descendant, "Imageable") {
            findings
                .error(
                    ValidationSite::prim(scene, prim),
                    "InvalidImageableInMaterial",
                    describe("Imageable"),
                )
                .related
                .push(ValidationSite::prim(scene, descendant));
        }
        if connectable(scene, descendant)
            && (scene.is_a(descendant, "Material")
                || !(scene.is_a(descendant, "Shader") || scene.is_a(descendant, "NodeGraph")))
        {
            findings
                .error(
                    ValidationSite::prim(scene, prim),
                    "InvalidConnectableInMaterial",
                    describe("Connectable"),
                )
                .related
                .push(ValidationSite::prim(scene, descendant));
        }
    }
}

/// `usdShadeValidators:MaterialBindingCollectionValidator`.
pub(super) const MATERIAL_BINDING_COLLECTION: RuleSpec = RuleSpec {
    name: "MaterialBindingCollections",
    identifier: "usdShadeValidators:MaterialBindingCollectionValidator",
    description: "Verify that a collection defining a material binding is well-formed",
    keywords: &["UsdShadeValidators"],
    schema_types: &["MaterialBindingAPI"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(material_binding_collections),
    fixers: &[],
};

/// OpenUSD: `_MaterialBindingCollectionValidator`. Each relationship in
/// the `material:binding` namespace has one target, a material (a direct
/// binding, unless it is named as a collection binding), or two, a
/// material and a collection the collection's prim applies
/// (`CollectionBinding`); the material and collection are read from the
/// forwarded targets, the count from the targets, as OpenUSD reads them.
///
/// Spec: AOUSD Core §12.5 (material bindings), §12.6 (collections).
fn material_binding_collections(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(composed) = scene.prim(prim) else {
        return;
    };
    let paths = scene.store().paths();
    let tokens = scene.store().tokens();
    let target_text = |target: Option<TargetPath>| {
        target.map_or_else(String::new, |target| {
            target.display(paths, tokens).to_string()
        })
    };
    let material = |target: Option<TargetPath>| match target {
        Some(TargetPath::Prim(path)) => scene.is_a(path, "Material"),
        _ => false,
    };
    for property in composed.properties() {
        let Some(relationship) = property
            .as_relationship()
            .filter(|_| property.name().starts_with("material:binding"))
        else {
            continue;
        };
        let rel_path = property.path();
        let rel_text = rel_path.display(paths, tokens).to_string();
        let site = || ValidationSite::property(scene, prim, rel_path.property());
        let forwarded = relationship.forwarded_targets();
        match relationship.targets().len() {
            1 if property.name().starts_with("material:binding:collection") => {
                let target = relationship.targets()[0];
                findings.error(
                    site(),
                    "InvalidMaterialCollection",
                    alloc::format!(
                        "Collection-based material binding on <{}> has 1 target <{}>, needs 2: \
                         a collection path and a UsdShadeMaterial path.",
                        path_text(scene, prim),
                        target_text(Some(target))
                    ),
                );
            }
            1 => {
                let bound = match forwarded.as_slice() {
                    [target @ TargetPath::Prim(_)] => Some(*target),
                    _ => None,
                };
                if !material(bound) {
                    findings.error(
                        site(),
                        "InvalidResourcePath",
                        alloc::format!(
                            "Direct material binding <{rel_text}> targets an invalid material \
                             <{}>.",
                            target_text(bound)
                        ),
                    );
                }
            }
            2 => {
                let (bound, collection) = match forwarded.as_slice() {
                    [m @ TargetPath::Prim(_), c @ TargetPath::Property(_)]
                    | [c @ TargetPath::Property(_), m @ TargetPath::Prim(_)] => {
                        (Some(*m), Some(*c))
                    }
                    _ => (None, None),
                };
                if !material(bound) {
                    findings.error(
                        site(),
                        "InvalidResourcePath",
                        alloc::format!(
                            "Collection-based material binding <{rel_text}> targets an invalid \
                             material <{}>.",
                            target_text(bound)
                        ),
                    );
                }
                let applied = match collection {
                    Some(TargetPath::Property(path)) => {
                        crate::collection::collection_name(tokens.resolve(path.property()))
                            .is_some_and(|name| {
                                scene.has_api(path.prim_path(), "CollectionAPI", Some(name))
                            })
                    }
                    _ => false,
                };
                if !applied {
                    findings.error(
                        site(),
                        "InvalidResourcePath",
                        alloc::format!(
                            "Collection-based material binding <{rel_text}> targets an invalid \
                             collection <{}>.",
                            target_text(collection)
                        ),
                    );
                }
            }
            _ => {
                findings.error(
                    site(),
                    "InvalidMaterialCollection",
                    alloc::format!("Invalid number of targets on material binding <{rel_text}>"),
                );
            }
        }
    }
}

/// `usdShadeValidators:NormalMapTextureValidator`.
pub(super) const NORMAL_MAP_TEXTURE: RuleSpec = RuleSpec {
    name: "NormalMapTexture",
    identifier: "usdShadeValidators:NormalMapTextureValidator",
    description: "UsdUVTexture nodes that feed the _inputs:normals_ of a UsdPreviewSurface must \
                  ensure that the data is encoded and scaled properly. Specifically, since \
                  normals are expected to be in the range [(-1,-1,-1), (1,1,1)], the Texture \
                  node must transform 8-bit textures from their [0..1] range by setting its \
                  _inputs:scale_ to (2, 2, 2, 1) and _inputs:bias_ to (-1, -1, -1, 0). Normal map \
                  data is commonly expected to be linearly encoded.  However, many image-writing \
                  tools automatically set the profile of three-channel, 8-bit images to SRGB.  To \
                  prevent an unwanted transformation, the UsdUVTexture's _inputs:sourceColorSpace_ \
                  must be set to raw.",
    keywords: &["UsdShadeValidators"],
    schema_types: &["Shader"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(normal_map_texture),
    fixers: &[],
};

/// The texture extensions OpenUSD takes for 8-bit images.
const EIGHT_BIT_EXTENSIONS: [&str; 6] = ["bmp", "tga", "png", "jpg", "jpeg", "tif"];

/// The lowercase extension of the image `asset_path` names: of the
/// innermost packaged path of a package-relative path (`a.usdz[b.png]`),
/// as `ArResolver::GetExtension` reads it.
fn image_extension(asset_path: &str) -> String {
    let mut path = asset_path;
    while let Some(inner) = path.strip_suffix(']') {
        path = inner.rsplit_once('[').map_or(inner, |(_, inner)| inner);
    }
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.rsplit_once('.')
        .map_or_else(String::new, |(_, extension)| extension.to_lowercase())
}

/// The attribute that produces the texture input `name` of the shader at
/// `texture`, when one input does (its authored value, or an interface
/// input it connects to), with its value at the earliest time; as
/// OpenUSD's `_GetInputValue` reads it.
fn texture_input(
    scene: &Scene<'_>,
    texture: PathId,
    name: &str,
) -> Option<(PropertyPath, layerstack::Value)> {
    let tokens = scene.store().tokens();
    let input = PropertyPath::new(texture, tokens.lookup(&alloc::format!("inputs:{name}"))?);
    scene.attribute(input)?;
    let sources = scene.value_sources(input).sources;
    let [source] = sources.as_slice() else {
        return None;
    };
    if !tokens
        .resolve(source.attribute.property())
        .starts_with("inputs:")
    {
        return None;
    }
    let value = scene.attribute(source.attribute)?.get(EARLIEST)?.value;
    Some((source.attribute, value))
}

/// OpenUSD's `UsdTimeCode::EarliestTime`.
const EARLIEST: Time = Time::At {
    code: f64::MIN,
    interpolation: layerstack::InterpolationType::Linear,
};

/// OpenUSD: `_NormalMapTextureValidator`. A `UsdPreviewSurface` whose
/// `inputs:normal` is produced by a `UsdUVTexture` must read a file; an
/// 8-bit one (by its extension) must read it raw, with `inputs:scale`
/// (2, 2, 2, 1) and `inputs:bias` (-1, -1, -1, 0).
///
/// OpenUSD reports a file whose asset path does not resolve as
/// `InvalidFile`, and checks nothing else of it. Here an asset path that
/// is empty or absent is `InvalidFile`, and so is one the run's resolver
/// ([`ValidationContext::validate_with_resolver`]) finds nothing at
/// ([`AssetResolver::asset_exists`]); one it cannot tell about, or any
/// in a run without a resolver, is taken to resolve. The extension is
/// read from the path as authored, which names the resolved file's.
///
/// [`AssetResolver::asset_exists`]: layerstack::AssetResolver::asset_exists
///
/// Spec: `UsdPreviewSurface` specification (`normal`, `UsdUVTexture`
/// `scale`, `bias`, `sourceColorSpace`).
fn normal_map_texture(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let shader_id = |path: PathId| {
        crate::usd_shade::Shader::get(scene, path)
            .and_then(|shader| shader.node_def_api().shader_id())
    };
    if shader_id(prim) != Some("UsdPreviewSurface") {
        return;
    }
    let tokens = scene.store().tokens();
    let Some(normal) = tokens
        .lookup("inputs:normal")
        .map(|name| PropertyPath::new(prim, name))
        .filter(|&normal| scene.attribute(normal).is_some())
    else {
        return;
    };
    let Some(first) = scene.value_sources(normal).sources.into_iter().next() else {
        return;
    };
    let texture = first.attribute.prim_path();
    if texture == prim {
        return;
    }
    if !scene.is_a(texture, "Shader") {
        if !connectable(scene, texture) {
            findings.error(
                ValidationSite::prim(scene, prim),
                "NonShaderConnection",
                alloc::format!(
                    "UsdPreviewSurface.normal on prim <{}> is connected to a non-Shader prim.",
                    path_text(scene, prim)
                ),
            );
        }
        return;
    }
    if shader_id(texture) != Some("UsdUVTexture") {
        return;
    }
    let (prim_text, texture_text) = (path_text(scene, prim), path_text(scene, texture));
    let resolver = findings.inputs.resolver;
    let mut report = |code: &str, severity: Severity, message: String| {
        findings
            .finding(severity, ValidationSite::prim(scene, prim), code, message)
            .related
            .push(ValidationSite::prim(scene, texture));
    };
    let asset = texture_input(scene, texture, "file")
        .filter(|(_, value)| matches!(value, layerstack::Value::Asset(_)))
        .and_then(|(source, _)| {
            crate::assets::AssetReference::read(scene, source, EARLIEST)
                .ok()
                .flatten()
        });
    let (shown, missing) = match &asset {
        None => ("", true),
        Some(asset) => {
            // `None` from the resolver: it cannot tell, so it resolves.
            let found = resolver
                .zip(asset.source.as_ref())
                .and_then(|(resolver, source)| {
                    resolver.asset_exists(&asset.asset_path, source.layer)
                });
            (
                asset.asset_path.as_str(),
                asset.asset_path.is_empty() || found == Some(false),
            )
        }
    };
    if missing {
        report(
            "InvalidFile",
            Severity::Error,
            alloc::format!(
                "UsdUVTexture prim <{texture_text}> (connected through validating prim \
                 <{prim_text}>) has invalid or unresolvable inputs:file of @{shown}@"
            ),
        );
        return;
    }
    let asset = asset.map(|asset| asset.asset_path).unwrap_or_default();
    if !EIGHT_BIT_EXTENSIONS.contains(&image_extension(&asset).as_str()) {
        return;
    }
    let raw =
        texture_input(scene, texture, "sourceColorSpace").and_then(|(_, value)| match value {
            layerstack::Value::Token(token) => Some(tokens.resolve(token) == "raw"),
            _ => None,
        });
    if raw != Some(true) {
        report(
            "InvalidSourceColorSpace",
            Severity::Error,
            alloc::format!(
                "UsdUVTexture prim <{texture_text}> (connected through validating prim \
                 <{prim_text}>) that reads Normal Map @{asset}@ should set \
                 inputs:sourceColorSpace to 'raw'."
            ),
        );
    }
    let float4 = |name: &str| match texture_input(scene, texture, name) {
        Some((_, layerstack::Value::Vec4f(vector))) => Some(vector),
        _ => None,
    };
    let (bias, scale) = (float4("bias"), float4("scale"));
    let (Some(bias), Some(scale)) = (bias, scale) else {
        report(
            "NonCompliantBiasAndScale",
            Severity::Error,
            alloc::format!(
                "UsdUVTexture prim <{texture_text}> (connected through validating prim \
                 <{prim_text}>) reads 8 bit Normal Map @{asset}@, which requires that \
                 inputs:scale be set to (2, 2, 2, 1) and inputs:bias be set to (-1, -1, -1, 0) \
                 for proper interpretation as per the UsdPreviewSurface and UsdUVTexture docs."
            ),
        );
        return;
    };
    // `%.6g`, as OpenUSD's messages write the components.
    let shown = |v: [f32; 4]| {
        let [x, y, z, w] = v.map(|c| crate::shading::stringify::general(f64::from(c)));
        alloc::format!("({x}, {y}, {z}, {w})")
    };
    #[allow(clippy::float_cmp, reason = "OpenUSD compares the components exactly")]
    let standard_scale = scale[..3] == [2.0; 3];
    #[allow(clippy::float_cmp, reason = "OpenUSD compares the components exactly")]
    let standard_bias = bias[..3] == [-1.0; 3];
    if !standard_scale {
        report(
            "NonCompliantScaleValues",
            Severity::Warning,
            alloc::format!(
                "UsdUVTexture prim <{texture_text}> (connected through validating prim \
                 <{prim_text}>) reads an 8 bit Normal Map, but has non-standard inputs:scale \
                 value of {}. inputs:scale must be set to (2, 2, 2, 1) so as fulfill the \
                 requirements of the normals to be in tangent space of [(-1,-1,-1), (1,1,1)] as \
                 documented in the UsdPreviewSurface and UsdUVTexture docs.",
                shown(scale)
            ),
        );
    } else if !standard_bias {
        report(
            "NonCompliantBiasValues",
            Severity::Warning,
            alloc::format!(
                "UsdUVTexture prim <{texture_text}> (connected through validating prim \
                 <{prim_text}>) reads an 8 bit Normal Map, but has non-standard inputs:bias \
                 value of {}. inputs:bias must be set to [-1,-1,-1,0] so as to fulfill the \
                 requirements of the normals to be in tangent space of [(-1,-1,-1), (1,1,1)] as \
                 documented in the UsdPreviewSurface and UsdUVTexture docs.",
                shown(bias)
            ),
        );
    }
}

/// `usdShadeValidators:ShaderSdrCompliance`.
pub(super) const SHADER_SDR_COMPLIANCE: RuleSpec = RuleSpec {
    name: "ShaderSdrCompliance",
    identifier: "usdShadeValidators:ShaderSdrCompliance",
    description: "Shader prim's input types must be conforming to their appropriate sdf types in \
                  the respective sdr shader.",
    keywords: &["UsdShadeValidators"],
    schema_types: &["Shader"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(shader_sdr_compliance),
    fixers: &[],
};

/// OpenUSD: `_ShaderPropertyTypeConformance`. A shader implemented by
/// `info:id` is checked against the registry's node for the identifier,
/// of any shading system (`GetShaderNodeByIdentifier`); one implemented by
/// sources, against the nodes registered for the source it names for each
/// of its source types, which must agree on the inputs they share
/// (`SdrShaderNode::CheckPropertyCompliance`: the same USD type, and the
/// same defaults of the same value types), the first node in property
/// order giving an input's type. Each input the nodes define must have,
/// composed, the USD type the node maps its input to: a schema's
/// declaration wins over an authored one (`UsdAttribute::GetTypeName`).
///
/// The nodes are the context's ([`ValidationContext::with_shader_nodes`]),
/// and a run with a resolver anchors source assets before it looks them up
/// ([`ValidationContext::validate_with_resolver`]). OpenUSD parses a source
/// on its first lookup and reports one it cannot parse as
/// `MissingSourceTypeInRegistry`; layerstack never parses, so a source no
/// node is registered for is reported as
/// [`ValidationProblemKind::UnregisteredShaderSource`], naming the
/// request. OpenUSD's `InvalidImplementationSrc` is never reported, by
/// either: an unknown `info:implementationSource` reads as `id`.
///
/// Spec: AOUSD Core §12.4 (shaders and their inputs).
fn shader_sdr_compliance(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    use crate::sdr::{ShaderNodeLookup, ShaderProperty};
    use crate::usd_shade::NodeDefApiImplementationSource;
    let Some(shader) = crate::usd_shade::Shader::get(scene, prim) else {
        return;
    };
    let node_def = shader.node_def_api();
    let tokens = scene.store().tokens();
    let registry = findings.inputs.shader_nodes;
    let resolver = findings.inputs.resolver;
    let source_types = node_def.source_types();
    let by_id = node_def.effective_implementation_source() == NodeDefApiImplementationSource::Id;
    if source_types.is_empty() && !by_id {
        findings.error(
            ValidationSite::prim(scene, prim),
            "MissingSourceType",
            alloc::format!("Shader <{}> has no sourceType.", path_text(scene, prim)),
        );
        return;
    }
    // The node inputs by name, the first node's where several define one.
    let mut expected: Vec<(&str, &ShaderProperty)> = Vec::new();
    if by_id {
        if let Some(id) = node_def.shader_id() {
            match registry.node_by_identifier(id, &[]) {
                Some(node) => expected.extend(node.inputs().map(|input| (input.name(), input))),
                None => {
                    let site = tokens.lookup("info:id").map_or_else(
                        || ValidationSite::prim(scene, prim),
                        |name| ValidationSite::property(scene, prim, name),
                    );
                    findings.error(
                        site,
                        "MissingShaderIdInRegistry",
                        alloc::format!(
                            "shaderId '{id}' specified on shader prim <{}> not found in \
                             sdrRegistry.",
                            path_text(scene, prim)
                        ),
                    );
                    return;
                }
            }
        }
    } else {
        let mut nodes = Vec::new();
        for source_type in source_types {
            let lookup = match shader.implementation(source_type) {
                Some(implementation) => registry.node_for_implementation(
                    match resolver {
                        Some(resolver) => implementation.anchored_by(resolver),
                        None => implementation,
                    },
                    source_type,
                ),
                None => ShaderNodeLookup::NoImplementation,
            };
            // The source type's own properties, `info:<type>:...`.
            let namespace = alloc::format!("info:{source_type}:");
            let mut sites: Vec<ValidationSite> = scene
                .prim(prim)
                .map(|composed| {
                    composed
                        .properties()
                        .into_iter()
                        .filter(|property| property.name().starts_with(&namespace))
                        .map(|property| {
                            ValidationSite::property(scene, prim, property.path().property())
                        })
                        .collect()
                })
                .unwrap_or_default();
            if sites.is_empty() {
                sites.push(ValidationSite::prim(scene, prim));
            }
            let related = sites.split_off(1);
            let site = sites.remove(0);
            match lookup {
                ShaderNodeLookup::Found(node) => {
                    for input in node.inputs() {
                        if !expected.iter().any(|(name, _)| *name == input.name()) {
                            expected.push((input.name(), input));
                        }
                    }
                    nodes.push(node);
                }
                ShaderNodeLookup::UnregisteredAsset(request) => {
                    findings
                        .push(
                            Severity::Error,
                            site,
                            None,
                            ValidationProblemKind::UnregisteredShaderSource(
                                alloc::boxed::Box::new(
                                    crate::sdr::ShaderImplementation::SourceAsset(request),
                                ),
                            ),
                        )
                        .related = related;
                }
                ShaderNodeLookup::UnregisteredCode(request) => {
                    findings
                        .push(
                            Severity::Error,
                            site,
                            None,
                            ValidationProblemKind::UnregisteredShaderSource(
                                alloc::boxed::Box::new(
                                    crate::sdr::ShaderImplementation::SourceCode(request),
                                ),
                            ),
                        )
                        .related = related;
                }
                _ => {
                    findings
                        .error(
                            site,
                            "MissingSourceTypeInRegistry",
                            alloc::format!(
                                "sourceType '{source_type}' specified on shader prim <{}> not \
                                 found in sdrRegistry.",
                                path_text(scene, prim)
                            ),
                        )
                        .related = related;
                }
            }
        }
        // `CheckPropertyCompliance`: a later node whose input of a name an
        // earlier node defines differs in type or default.
        let mut seen: Vec<&ShaderProperty> = Vec::new();
        let mut incompatible: Vec<(&str, Vec<&str>)> = Vec::new();
        for node in &nodes {
            for input in node.inputs() {
                match seen.iter().find(|seen| seen.name() == input.name()) {
                    None => seen.push(input),
                    Some(first) => {
                        if first.sdf_type() != input.sdf_type() || !first.same_defaults(input) {
                            match incompatible
                                .iter_mut()
                                .find(|(name, _)| *name == input.name())
                            {
                                Some((_, names)) => names.push(node.identifier()),
                                None => incompatible.push((input.name(), vec![node.identifier()])),
                            }
                        }
                    }
                }
            }
        }
        for (property, names) in incompatible {
            findings.warning(
                ValidationSite::prim(scene, prim),
                "IncompatShaderPropertyWarning",
                alloc::format!(
                    "Shader nodes '{}' have incompatible property '{property}'.",
                    names.join(" ")
                ),
            );
        }
    }
    let Some(composed) = scene.prim(prim) else {
        return;
    };
    for property in composed.properties() {
        let Some(base) = property.name().strip_prefix("inputs:") else {
            continue;
        };
        let Some(attribute) = property.as_attribute() else {
            continue;
        };
        let Some((_, input)) = expected.iter().find(|(name, _)| *name == base) else {
            continue;
        };
        let indicator = input.sdf_type();
        // The composed type: a schema's declaration before any opinion
        // (`UsdAttribute::GetTypeName`).
        let authored = attribute
            .type_name()
            .and_then(|name| layerstack::PropertyType::parse(name).ok());
        if authored.as_ref() != Some(indicator.sdf_type()) {
            let path = property.path();
            findings.error(
                ValidationSite::property(scene, prim, path.property()),
                "MismatchedPropertyType",
                alloc::format!(
                    "Incorrect type for {}. Expected '{}'; got '{}'.",
                    path.display(scene.store().paths(), tokens),
                    indicator.sdf_type().type_name(),
                    authored
                        .as_ref()
                        .map_or("", layerstack::PropertyType::type_name)
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::image_extension;

    #[test]
    fn an_image_extension_is_its_innermost_packaged_path_s() {
        assert_eq!(image_extension("textures/normal.PNG"), "png");
        assert_eq!(image_extension("model.usdz[textures/normal.jpg]"), "jpg");
        assert_eq!(image_extension("a.usdz[b.usdz[c.tga]]"), "tga");
        assert_eq!(image_extension("dir.d/normal"), "");
    }
}

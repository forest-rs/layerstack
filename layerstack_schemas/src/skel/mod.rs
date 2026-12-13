// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Skeleton topology, pose evaluation and CPU deformation, without a renderer.
//!
//! Queries retain definition snapshots and read animation at explicit times.
//! Rebuild snapshots after scene edits, or retain evaluation through [`SkelCache`]
//! and pass explicit edit reports. No global cache or implicit edit observation.
//! Matrices use USD row vectors. OpenUSD: `UsdSkelSkeletonQuery` and
//! `UsdSkelBindingAPI`; composition follows AOUSD Core §12.3–12.4.

use crate::diagnostic::{Describe, Names, with_store};
use crate::{
    PrimView, Scene, gf,
    usd_skel::{SkelAnimation, SkelBindingApi, Skeleton},
};
use layerstack::Time;
mod authoring;
pub use authoring::{DecomposeError, RigidInfluenceError, decompose_joint_transforms};
mod bake;
pub use bake::{
    BakeBinding, BakeDeformations, BakeProblem, BakeProblemReason, BakedPrim, RetypedRoot,
    SkinningBake, SkinningBakeError, SkinningBakeReport,
};
mod bounds;
mod cache;
mod dual_quaternion;
pub(crate) mod extent;
pub use cache::{SkelCache, SkelCacheMemory, SkelCacheStats};
pub use dual_quaternion::DualQuaternionJoint;
mod helpers;
pub use helpers::JointTransformComponents;
mod influences;
pub use influences::{
    InfluenceShapeError, expand_constant_influences, interleave_joint_influences,
    normalize_joint_weights, normalize_joint_weights_with_epsilon, resize_joint_indices,
    resize_joint_weights, sort_joint_influences,
};
mod normals;
pub use normals::{
    rigid_skinning_transform, rigid_skinning_transform_with_method, skin_face_varying_normals,
    skin_face_varying_normals_with_method, skin_normals, skin_normals_in_place,
    skin_normals_in_place_with_method, skin_normals_with_method,
};
mod blend_cache;
pub use blend_cache::{
    BlendShapeCache, BlendShapeCacheMemory, BlendShapeCacheStats, BlendShapeInputs,
};
mod blend_shapes;
pub use blend_shapes::{
    BlendShapeContribution, BlendShapeQuery, BlendShapeSample, apply_blend_shape,
    apply_blend_shape_in_place,
};
mod inputs;
#[cfg(feature = "simd")]
mod simd;
pub use inputs::{
    DeformationInputs, DeformationRevisions, JointInfluenceArrays, NormalSkinningInputs,
    SkinningBindingInputs,
};
mod skinning;
pub use skinning::{
    BindingProperty, InfluenceInterpolation, InterleavedInfluences, JointInfluences,
    PrototypeLocation, SkelBinding, SkelBindings, SkinningInfluences, SkinningMethod,
    SkinningQuery, skin_points, skin_points_in_place, skin_points_in_place_with_method,
    skin_points_with_method,
};

use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use hashbrown::HashMap;
use layerstack::{PathId, PropertyPath, TargetPath, TokenInterner, Value};

/// Invalid skeletal inputs; evaluation returns no partial result.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkelError {
    /// A retained numeric input could not decode; absence fallback is disallowed.
    Decode {
        /// Failed property in composed stage namespace.
        property: PropertyPath,
        /// Adapter failure or exhausted numeric decode budget.
        error: layerstack::ArrayReadError,
    },
    /// A joint is duplicated, malformed or ordered before its parent.
    InvalidTopology {
        /// Offending joint in the supplied order.
        joint: usize,
    },
    /// A required property is missing, blocked or incompatible.
    InvalidInput {
        /// Prim owning the input.
        prim: PathId,
        /// USD property name.
        property: &'static str,
    },
    /// A property has the wrong number of values.
    ArrayLength {
        /// Prim owning the array.
        prim: PathId,
        /// USD property name.
        property: &'static str,
        /// Required length.
        expected: usize,
        /// Resolved length.
        actual: usize,
    },
    /// A binding relationship targets an incompatible or missing prim.
    InvalidTarget {
        /// Prim authoring the relationship.
        prim: PathId,
        /// USD relationship name.
        relationship: &'static str,
        /// Invalid forwarded target.
        target: TargetPath,
    },
    /// Indexed binding data could not be flattened.
    Primvar {
        /// Prim owning the influence primvar.
        prim: PathId,
        /// The precise flattening failure.
        source: crate::primvar::PrimvarError,
    },
    /// A deformation input has the wrong number of values.
    DeformationLength {
        /// The input.
        input: DeformationData,
        /// The number it needs.
        expected: usize,
        /// The number it has.
        actual: usize,
    },
    /// An element of a deformation input names a point or joint that is
    /// out of range, or a point a sparse blend shape names twice.
    DeformationIndex {
        /// The input.
        input: DeformationData,
        /// The offending element.
        element: usize,
    },
    /// A deformation input, or the deformed result, holds a value that is
    /// not finite.
    NonFinite {
        /// The input or result.
        input: DeformationData,
        /// The offending element, if the value is one of an array's.
        element: Option<usize>,
    },
    /// The transform cache passed in is at another time than the
    /// deformation it is asked to place; set its time
    /// ([`XformCache::set_time`](crate::XformCache::set_time)) first.
    TransformCacheTime,
    /// The authored token is neither `classicLinear` nor `dualQuaternion`.
    UnsupportedSkinningMethod {
        /// Bound geometry requesting the unsupported method.
        prim: PathId,
    },
    /// A normal transform has a singular or nonfinite linear component.
    SingularNormalTransform {
        /// Joint index, or `None` for the geometry bind transform.
        joint: Option<usize>,
    },
    /// A joint's bind matrix cannot be inverted.
    SingularBind {
        /// Joint index in skeleton order.
        joint: usize,
    },
    /// Joint influences are not shaped as their element size and
    /// interpolation need: a binding's, or arrays passed to a skinning
    /// function.
    Influences {
        /// The bound geometry; `None` for influences passed in.
        prim: Option<PathId>,
        /// How the influence arrays are misshapen.
        error: InfluenceShapeError,
    },
}

/// The input or result of a deformation an error is about
/// ([`SkelError::DeformationLength`], [`SkelError::DeformationIndex`],
/// [`SkelError::NonFinite`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeformationData {
    /// Joint indices of the influences.
    JointIndices,
    /// Joint weights of the influences.
    JointWeights,
    /// Blend-shape weights.
    BlendShapeWeights,
    /// A blend shape's point or normal offsets.
    BlendShapeOffsets,
    /// A sparse blend shape's point indices.
    BlendShapePointIndices,
    /// A mesh's `faceVertexIndices`, for face-varying normals.
    FaceVertexIndices,
    /// Face-varying normals.
    Normals,
    /// The deformed points.
    DeformedPoints,
    /// The world transform of the deformed bound.
    WorldTransform,
}

impl core::fmt::Display for DeformationData {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::JointIndices => "joint indices",
            Self::JointWeights => "joint weights",
            Self::BlendShapeWeights => "blend-shape weights",
            Self::BlendShapeOffsets => "blend-shape offsets",
            Self::BlendShapePointIndices => "blend-shape point indices",
            Self::FaceVertexIndices => "face vertex indices",
            Self::Normals => "face-varying normals",
            Self::DeformedPoints => "deformed points",
            Self::WorldTransform => "world transform",
        })
    }
}
impl SkelError {
    /// The error in words, its prims, properties and targets written as paths
    /// with `store`, the store the stage was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(
        &'a self,
        store: &'a dyn layerstack::LayerStore,
    ) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }
}
impl Describe for SkelError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("invalid skeleton input: ")?;
        match self {
            Self::Decode { property, error } => {
                write!(f, "cannot decode {}: {error}", names.property(*property))
            }
            Self::InvalidTopology { joint } => write!(
                f,
                "joint {joint} is duplicated, malformed or ordered before its parent"
            ),
            Self::InvalidInput { prim, property } => write!(
                f,
                "{}.{property} is missing, blocked or of an incompatible type",
                names.path(*prim)
            ),
            Self::ArrayLength {
                prim,
                property,
                expected,
                actual,
            } => write!(
                f,
                "{}.{property} has {actual} values where {expected} are needed",
                names.path(*prim)
            ),
            Self::InvalidTarget {
                prim,
                relationship,
                target,
            } => write!(
                f,
                "{}.{relationship} targets {}, which is missing or of an incompatible type",
                names.path(*prim),
                names.target(*target)
            ),
            Self::Primvar { prim, source } => {
                write!(
                    f,
                    "the joint influences of {} cannot be flattened: ",
                    names.path(*prim)
                )?;
                source.reason(f, names)
            }
            Self::DeformationLength {
                input,
                expected,
                actual,
            } => write!(f, "{actual} {input} where {expected} are needed"),
            Self::DeformationIndex { input, element } => write!(
                f,
                "element {element} of the {input} is out of range or repeated"
            ),
            Self::NonFinite {
                input,
                element: Some(element),
            } => write!(f, "element {element} of the {input} is not finite"),
            Self::NonFinite {
                input,
                element: None,
            } => write!(f, "the {input} is not finite"),
            Self::TransformCacheTime => {
                f.write_str("the transform cache is at another time than the deformation")
            }
            Self::UnsupportedSkinningMethod { prim } => write!(
                f,
                "the skinning method of {} is neither `classicLinear` nor `dualQuaternion`",
                names.path(*prim)
            ),
            Self::SingularNormalTransform { joint: Some(joint) } => write!(
                f,
                "the normal transform of joint {joint} is singular or not finite"
            ),
            Self::SingularNormalTransform { joint: None } => f.write_str(
                "the normal transform of the geometry bind transform is singular or not finite",
            ),
            Self::SingularBind { joint } => {
                write!(f, "the bind transform of joint {joint} cannot be inverted")
            }
            Self::Influences {
                prim: Some(prim),
                error,
            } => write!(
                f,
                "the joint influences of {} are misshapen: {error}",
                names.path(*prim)
            ),
            Self::Influences { prim: None, error } => {
                write!(f, "the joint influences are misshapen: {error}")
            }
        }
    }
}
impl core::fmt::Display for SkelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for SkelError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Decode { error, .. } => Some(error),
            Self::Primvar { source, .. } => Some(source),
            Self::Influences { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// A malformed skeletal input that was skipped or left out, where OpenUSD
/// warns and goes on, so one bad input does not hide a whole rig.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SkelProblem {
    /// The prim the input belongs to.
    pub prim: PathId,
    /// The property at fault, when one is.
    pub property: Option<PropertyPath>,
    /// What is wrong, and what was left out.
    pub reason: SkelProblemReason,
}

/// What a [`SkelProblem`] left out.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SkelProblemReason {
    /// An inbetween's `weight` is 0 or 1 (within `1e-6`), not finite, or
    /// repeats another inbetween's of the same shape: the inbetween is
    /// skipped and the shape blends without it.
    /// OpenUSD: `UsdSkelBlendShapeQuery` ("skipping inbetween with invalid
    /// weight").
    InvalidInbetweenWeight(f32),
    /// The prim's joint influences are incomplete or malformed: it is bound
    /// with no joint influences, as C++ `HasJointInfluences` reports false.
    JointInfluences(SkelError),
    /// The prim's blend-shape binding is malformed: it is bound without
    /// blend shapes.
    BlendShapes(SkelError),
    /// The bound skeleton cannot be queried: the prim is bound but cannot be
    /// skinned.
    Skeleton(SkelError),
    /// The prim's `skel:skeleton` target is not a skeleton: the prim is not
    /// bound.
    SkeletonTarget(SkelError),
}

impl SkelProblem {
    /// The problem `error` caused at `prim`, naming the property it names.
    pub(super) fn from_error(
        scene: &Scene<'_>,
        prim: PathId,
        error: SkelError,
        reason: fn(SkelError) -> SkelProblemReason,
    ) -> Self {
        let named = |prim: PathId, name: &str| {
            scene
                .store()
                .tokens()
                .lookup(name)
                .map(|name| PropertyPath::new(prim, name))
        };
        let (prim, property) = match &error {
            SkelError::Decode { property, .. } => (property.prim_path(), Some(*property)),
            SkelError::InvalidInput { prim, property }
            | SkelError::ArrayLength { prim, property, .. } => (*prim, named(*prim, property)),
            SkelError::InvalidTarget {
                prim, relationship, ..
            } => (*prim, named(*prim, relationship)),
            SkelError::Primvar { prim, .. } => (*prim, None),
            _ => (prim, None),
        };
        Self {
            prim,
            property,
            reason: reason(error),
        }
    }
}

/// Validated parent-first forest. Missing intermediate paths attach to the
/// closest listed ancestor, as `UsdSkelTopology` does; multiple roots are valid.
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(alias = "UsdSkelTopology")]
pub struct JointTopology {
    parents: Vec<Option<usize>>,
}
impl JointTopology {
    /// Derives parents from relative joint paths, rejecting duplicates and
    /// parents appearing after children. Uses nearest listed path ancestors.
    pub fn new(joints: &[&str]) -> Result<Self, SkelError> {
        let mut indices = HashMap::new();
        for (joint, path) in joints.iter().enumerate() {
            if path.split('/').any(|s| {
                s.is_empty() || s == "." || s == ".." || s.contains(['.', '{', '}', ':', '[', ']'])
            }) || indices.insert(*path, joint).is_some()
            {
                return Err(SkelError::InvalidTopology { joint });
            }
        }
        let mut parents = Vec::with_capacity(joints.len());
        for (joint, path) in joints.iter().enumerate() {
            let mut parent = *path;
            let index = loop {
                let Some((prefix, _)) = parent.rsplit_once('/') else {
                    break None;
                };
                if let Some(&index) = indices.get(prefix) {
                    break Some(index);
                }
                parent = prefix;
            };
            if index.is_some_and(|parent| parent >= joint) {
                return Err(SkelError::InvalidTopology { joint });
            }
            parents.push(index);
        }
        Ok(Self { parents })
    }
    /// Parent indices in joint order; `None` denotes a root.
    #[must_use]
    pub fn parents(&self) -> &[Option<usize>] {
        &self.parents
    }
    /// Concatenates local joint matrices into skeleton space. Roots remain
    /// local; each child applies its parent's skeleton-space matrix afterwards.
    pub fn concatenate(&self, local: &[[[f64; 4]; 4]]) -> Option<Vec<[[f64; 4]; 4]>> {
        if local.len() != self.parents.len() {
            return None;
        }
        let mut result = Vec::with_capacity(local.len());
        for (matrix, parent) in local.iter().zip(&self.parents) {
            result.push(parent.map_or(*matrix, |parent| gf::mul(matrix, &result[parent])));
        }
        Some(result)
    }
}

pub(super) fn read<'a, T>(
    prim: &PrimView<'a>,
    name: &str,
    time: Time,
    decode: impl Fn(&Value, &'a TokenInterner) -> Option<T>,
) -> Result<Option<T>, SkelError> {
    // Keep failures in typed source selection instead of untyped preflight:
    // default time can skip incompatible stronger values (AOUSD Core §12.3).
    prim.try_read_value(name, time, decode)
        .map_err(|error| SkelError::Decode {
            property: PropertyPath::new(
                prim.path(),
                prim.scene()
                    .store()
                    .tokens()
                    .lookup(name)
                    .expect("decoded input token"),
            ),
            error,
        })
}
pub(super) fn tokens(prim: &PrimView<'_>, name: &str) -> Option<Vec<String>> {
    prim.read_value(name, |v, t| {
        crate::value::read_array(v, t, crate::value::read_token)
            .map(|v| v.into_iter().map(ToString::to_string).collect())
    })
}
pub(super) fn invalid(prim: PathId, property: &'static str) -> SkelError {
    SkelError::InvalidInput { prim, property }
}
pub(super) fn length(
    prim: PathId,
    property: &'static str,
    expected: usize,
    actual: usize,
) -> Result<(), SkelError> {
    if actual == expected {
        Ok(())
    } else {
        Err(SkelError::ArrayLength {
            prim,
            property,
            expected,
            actual,
        })
    }
}

// Authored empty relationships stop inheritance. Forward relationship chains
// through the ordinary resolver (AOUSD Core §12.4), not a second composition.
fn inherited_target(
    scene: &Scene<'_>,
    path: PathId,
    name: &'static str,
    schema: &str,
) -> Result<Option<PathId>, SkelError> {
    inherited_target_with_root(scene, path, name, schema, None)
}

// Cache population starts with empty binding state at its traversal root.
// Standalone inherited relationship queries continue through all ancestors.
fn inherited_target_with_root(
    scene: &Scene<'_>,
    mut path: PathId,
    name: &'static str,
    schema: &str,
    root: Option<PathId>,
) -> Result<Option<PathId>, SkelError> {
    loop {
        if scene.has_api(path, "SkelBindingAPI", None)
            && let Some(token) = scene.store().tokens().lookup(name)
        {
            // OpenUSD's `GetSkeleton` and `GetAnimationSource` bind only when
            // `GetForwardedTargets` returns `true` and the targets are not
            // empty or the relationship authors targets; `true` implies the
            // latter (`RelationshipTargets::authored`). Otherwise the
            // binding is looked for further up.
            if let Some(targets) =
                crate::view::checked_forwarded_targets(scene, PropertyPath::new(path, token))
            {
                return match targets.first() {
                    None => Ok(None),
                    Some(&TargetPath::Prim(target)) if scene.is_a(target, schema) => {
                        Ok(Some(target))
                    }
                    Some(&target) => Err(SkelError::InvalidTarget {
                        prim: path,
                        relationship: name,
                        target,
                    }),
                };
            }
        }
        if Some(path) == root {
            return Ok(None);
        }
        let Some(parent) = scene.parent(path) else {
            return Ok(None);
        };
        path = parent;
    }
}
impl<'a> SkelBindingApi<'a> {
    /// Closest authored skeleton binding, including an explicit empty binding
    /// that stops inheritance. Only prims applying `SkelBindingAPI` contribute.
    pub fn inherited_skeleton(&self) -> Result<Option<Skeleton<'a>>, SkelError> {
        inherited_target(&self.scene(), self.path(), "skel:skeleton", "Skeleton")
            .map(|path| path.and_then(|p| Skeleton::get(&self.scene(), p)))
    }
    /// Closest authored animation binding; an empty relationship stops lookup.
    pub fn inherited_animation_source(&self) -> Result<Option<SkelAnimation<'a>>, SkelError> {
        inherited_target(
            &self.scene(),
            self.path(),
            "skel:animationSource",
            "SkelAnimation",
        )
        .map(|path| path.and_then(|p| SkelAnimation::get(&self.scene(), p)))
    }
}

/// A skeleton definition snapshot with retained topology and rest/bind arrays.
/// Animation values resolve at each requested time. Rebuild after scene edits.
#[derive(Clone, Debug)]
#[doc(alias = "UsdSkelSkeletonQuery")]
pub struct SkeletonQuery<'a> {
    skeleton: Skeleton<'a>,
    definition: Arc<SkeletonDefinition>,
    animation: Option<SkelAnimation<'a>>,
}
#[derive(Clone, Debug)]
struct SkeletonDefinition {
    path: PathId,
    joints: Vec<String>,
    topology: JointTopology,
    rest: Option<Vec<gf::Matrix4>>,
    bind: Option<Vec<gf::Matrix4>>,
    animation_path: Option<PathId>,
    animation_joints: Vec<String>,
    blend_shapes: Vec<String>,
    mapping: Vec<Option<usize>>,
}
impl SkeletonDefinition {
    fn query<'a>(self: &Arc<Self>, scene: &Scene<'a>) -> Result<SkeletonQuery<'a>, SkelError> {
        let skeleton =
            Skeleton::get(scene, self.path).ok_or_else(|| invalid(self.path, "joints"))?;
        Ok(SkeletonQuery {
            skeleton,
            definition: Arc::clone(self),
            animation: self
                .animation_path
                .and_then(|p| SkelAnimation::get(scene, p)),
        })
    }
    fn validated_bind_transforms(&self) -> Result<&[gf::Matrix4], SkelError> {
        let bind = self
            .bind
            .as_ref()
            .ok_or_else(|| invalid(self.path, "bindTransforms"))?;
        length(self.path, "bindTransforms", self.joints.len(), bind.len())?;
        Ok(bind)
    }
    fn inverse_bind_transforms(&self) -> Result<Vec<gf::Matrix4>, SkelError> {
        let bind = self.validated_bind_transforms()?;
        bind.iter()
            .enumerate()
            .map(|(joint, m)| {
                let (inverse, determinant) = gf::inverse(m);
                if determinant == 0. {
                    Err(SkelError::SingularBind { joint })
                } else {
                    Ok(inverse)
                }
            })
            .collect()
    }
}
impl<'a> Skeleton<'a> {
    /// Prepares validated topology and a sparse animation-to-skeleton mapping.
    pub fn query(&self) -> Result<SkeletonQuery<'a>, SkelError> {
        SkeletonQuery::new(*self)
    }
}
impl<'a> SkeletonQuery<'a> {
    /// Captures uniform definition inputs and the inherited animation source.
    pub fn new(skeleton: Skeleton<'a>) -> Result<Self, SkelError> {
        let joints =
            tokens(&skeleton, "joints").ok_or_else(|| invalid(skeleton.path(), "joints"))?;
        let topology = JointTopology::new(&joints.iter().map(String::as_str).collect::<Vec<_>>())?;
        let animation = inherited_target(
            &skeleton.scene(),
            skeleton.path(),
            "skel:animationSource",
            "SkelAnimation",
        )?
        .and_then(|p| SkelAnimation::get(&skeleton.scene(), p));
        let animation_joints = animation
            .as_ref()
            .and_then(|a| tokens(a, "joints"))
            .unwrap_or_default();
        // Animation order may differ from hierarchy order; only uniqueness is
        // required. Unmapped animation joints do not affect this skeleton.
        let mut indices = HashMap::new();
        for (i, joint) in animation_joints.iter().enumerate() {
            if indices.insert(joint, i).is_some() {
                return Err(SkelError::InvalidTopology { joint: i });
            }
        }
        let mapping = joints.iter().map(|j| indices.get(j).copied()).collect();
        drop(indices);
        Ok(Self {
            skeleton,
            animation,
            definition: Arc::new(SkeletonDefinition {
                path: skeleton.path(),
                topology,
                joints,
                rest: read(
                    &skeleton,
                    "restTransforms",
                    Time::Default,
                    crate::value::read_matrix4d_array,
                )?,
                bind: read(
                    &skeleton,
                    "bindTransforms",
                    Time::Default,
                    crate::value::read_matrix4d_array,
                )?,
                animation_path: animation.map(|a| a.path()),
                animation_joints,
                blend_shapes: animation
                    .as_ref()
                    .and_then(|a| tokens(a, "blendShapes"))
                    .unwrap_or_default(),
                mapping,
            }),
        })
    }
    /// Skeleton joint names in stable definition order.
    #[must_use]
    pub fn joints(&self) -> &[String] {
        &self.definition.joints
    }
    /// Validated joint hierarchy.
    #[must_use]
    pub fn topology(&self) -> &JointTopology {
        &self.definition.topology
    }
    /// Skeleton path represented by this query.
    #[must_use]
    pub fn skeleton_path(&self) -> PathId {
        self.skeleton.path()
    }
    /// Animation source, when bound; useful for routing external scene edits.
    #[must_use]
    pub fn animation_path(&self) -> Option<PathId> {
        self.animation.map(|a| a.path())
    }
    /// Joint-local rest transforms, validating the required array length.
    pub fn rest_transforms(&self) -> Result<Vec<gf::Matrix4>, SkelError> {
        let rest = self
            .definition
            .rest
            .as_ref()
            .ok_or_else(|| invalid(self.skeleton.path(), "restTransforms"))?;
        length(
            self.skeleton.path(),
            "restTransforms",
            self.definition.joints.len(),
            rest.len(),
        )?;
        Ok(rest.clone())
    }
    /// Joint-local animation with rest fallback and sparse/reordered mapping.
    /// As `UsdSkelSkeletonQuery`, absent or incompatible TRS arrays fall back to
    /// rest. Retained decode failures and inconsistent lengths are rejected.
    #[doc(alias = "UsdSkelSkeletonQuery::ComputeJointLocalTransforms")]
    #[doc(alias = "ComputeJointLocalTransforms")]
    pub fn local_transforms(&self, time: Time) -> Result<Vec<gf::Matrix4>, SkelError> {
        let Some(animation) = self
            .animation
            .filter(|_| self.definition.mapping.iter().any(Option::is_some))
        else {
            return self.rest_transforms();
        };
        let translations = read(
            &animation,
            "translations",
            time,
            crate::value::read_float3_array,
        )?;
        let rotations = read(
            &animation,
            "rotations",
            time,
            crate::value::read_quatf_array,
        )?;
        let scales = read(&animation, "scales", time, crate::value::read_half3_array)?;
        let (Some(t), Some(r), Some(s)) = (translations, rotations, scales) else {
            return self.rest_transforms();
        };
        for (property, actual) in [
            ("translations", t.len()),
            ("rotations", r.len()),
            ("scales", s.len()),
        ] {
            length(
                animation.path(),
                property,
                self.definition.animation_joints.len(),
                actual,
            )?;
        }
        let mut result = if self.definition.mapping.iter().any(Option::is_none) {
            self.rest_transforms()?
        } else {
            alloc::vec![gf::IDENTITY; self.definition.joints.len()]
        };
        for (out, mapped) in result.iter_mut().zip(&self.definition.mapping) {
            if let Some(i) = *mapped {
                *out = compose(t[i], r[i], s[i]);
            }
        }
        Ok(result)
    }
    /// Animated joint transforms in skeleton space, excluding skeleton Xforms.
    #[doc(alias = "UsdSkelSkeletonQuery::ComputeJointSkelTransforms")]
    #[doc(alias = "ComputeJointSkelTransforms")]
    pub fn skeleton_transforms(&self, time: Time) -> Result<Vec<gf::Matrix4>, SkelError> {
        Ok(self
            .definition
            .topology
            .concatenate(&self.local_transforms(time)?)
            .expect("validated joint count"))
    }
    /// Inverse bind followed by animated skeleton-space transforms, in joint
    /// order. Singular bind matrices return an error before producing output.
    #[doc(alias = "UsdSkelSkeletonQuery::ComputeSkinningTransforms")]
    #[doc(alias = "ComputeSkinningTransforms")]
    pub fn skinning_transforms(&self, time: Time) -> Result<Vec<gf::Matrix4>, SkelError> {
        let bind = self
            .definition
            .bind
            .as_ref()
            .ok_or_else(|| invalid(self.skeleton.path(), "bindTransforms"))?;
        length(
            self.skeleton.path(),
            "bindTransforms",
            self.definition.joints.len(),
            bind.len(),
        )?;
        let animated = self.skeleton_transforms(time)?;
        bind.iter()
            .zip(animated)
            .enumerate()
            .map(|(joint, (bind, animated))| {
                let (inverse, determinant) = gf::inverse(bind);
                if determinant == 0. {
                    Err(SkelError::SingularBind { joint })
                } else {
                    Ok(gf::mul(&inverse, &animated))
                }
            })
            .collect()
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "UsdSkelMakeTransform uses float rotations and half scales"
)]
fn compose(t: [f32; 3], r: [f32; 4], s: [f32; 3]) -> gf::Matrix4 {
    // GfMatrix3f rounds each quaternion product/sum before double constants,
    // then rounds each rotation entry before multiplying the half scale.
    let [x, y, z, r] = r;
    let rotation = [
        [
            (1. - 2. * f64::from(y * y + z * z)) as f32,
            (2. * f64::from(x * y + z * r)) as f32,
            (2. * f64::from(z * x - y * r)) as f32,
        ],
        [
            (2. * f64::from(x * y - z * r)) as f32,
            (1. - 2. * f64::from(z * z + x * x)) as f32,
            (2. * f64::from(y * z + x * r)) as f32,
        ],
        [
            (2. * f64::from(z * x + y * r)) as f32,
            (2. * f64::from(y * z - x * r)) as f32,
            (1. - 2. * f64::from(y * y + x * x)) as f32,
        ],
    ];
    let mut result = gf::IDENTITY;
    for (row, rotation) in result.iter_mut().take(3).zip(rotation) {
        row[..3].copy_from_slice(&rotation.map(f64::from));
    }
    for (row, scale) in result.iter_mut().take(3).zip(s) {
        for cell in row.iter_mut().take(3) {
            *cell = f64::from(*cell as f32 * scale);
        }
    }
    result[3][..3].copy_from_slice(&t.map(f64::from));
    result
}

impl SkelError {
    /// Stable diagnostic code shared by the native and Wasm bindings.
    #[must_use]
    pub fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Decode { .. } => "value.decode",
            Self::InvalidTopology { .. } => "skel.topology",
            Self::InvalidInput { .. } => "skel.input",
            Self::ArrayLength { .. } => "skel.array_length",
            Self::InvalidTarget { .. } => "skel.target",
            Self::Primvar { .. } => "skel.primvar",
            Self::DeformationLength { .. } => "skel.deformation_length",
            Self::DeformationIndex { .. } => "skel.deformation_index",
            Self::NonFinite { .. } => "skel.non_finite",
            Self::TransformCacheTime => "skel.transform_cache_time",
            Self::UnsupportedSkinningMethod { .. } => "skel.method",
            Self::SingularNormalTransform { .. } | Self::SingularBind { .. } => "skel.singular",
            Self::Influences { .. } => "skel.influences",
        }
    }
}

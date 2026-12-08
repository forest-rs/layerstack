// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenUSD's `usdPhysicsValidators`: rigid bodies, colliders,
//! articulation roots and joints, checked as a simulation reads them.
//!
//! Each check reads values at the default time, as OpenUSD's do, and
//! reports at the prim with OpenUSD's error name as its code. Transforms
//! are the prim's local-to-world transform factored as `GfTransform`
//! factors it (`GfMatrix4d::Factor`, Jacobi eigenvectors of `M Mᵀ`).
//!
//! Spec: AOUSD Core §12.3 (value resolution), §13.3 (schemas); OpenUSD
//! `pxr/usdValidation/usdPhysicsValidators/validators.cpp`.

use super::*;
use crate::XformCache;
use crate::gf::decomposition::{self as math, Matrix3};
use crate::primvar::Primvar;
use crate::usd_geom::Points;
use crate::usd_physics::{PhysicsJoint, PhysicsMassApi, PhysicsRigidBodyApi};
use layerstack::TargetPath;

const KEYWORD: &str = "UsdPhysicsValidators";

/// `usdPhysicsValidators:RigidBodyChecker`.
pub(super) const RIGID_BODY: RuleSpec = RuleSpec {
    name: "PhysicsRigidBody",
    identifier: "usdPhysicsValidators:RigidBodyChecker",
    description: "Validates all of the UsdPhysicsRigidBodyAPIs applied to a prim.",
    keywords: &[KEYWORD, "UsdPhysicsRigidBodyAPI"],
    schema_types: &["PhysicsRigidBodyAPI"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(rigid_body),
    fixers: &[],
};

/// `usdPhysicsValidators:ColliderChecker`.
pub(super) const COLLIDER: RuleSpec = RuleSpec {
    name: "PhysicsCollider",
    identifier: "usdPhysicsValidators:ColliderChecker",
    description: "Validates all of the UsdPhysicsCollisionAPIs applied to a prim.",
    keywords: &[KEYWORD, "UsdPhysicsCollisionAPI"],
    schema_types: &["PhysicsCollisionAPI"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(collider),
    fixers: &[],
};

/// `usdPhysicsValidators:ArticulationChecker`.
pub(super) const ARTICULATION: RuleSpec = RuleSpec {
    name: "PhysicsArticulation",
    identifier: "usdPhysicsValidators:ArticulationChecker",
    description: "Validates all of the UsdPhysicsArticulationRootAPIs applied to a prim.",
    keywords: &[KEYWORD, "UsdPhysicsArticulationRootAPI"],
    schema_types: &["PhysicsArticulationRootAPI"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(articulation),
    fixers: &[],
};

/// `usdPhysicsValidators:PhysicsJointChecker`.
pub(super) const JOINT: RuleSpec = RuleSpec {
    name: "PhysicsJoint",
    identifier: "usdPhysicsValidators:PhysicsJointChecker",
    description: "Validates all of the UsdPhysicsJoint prims.",
    keywords: &[KEYWORD, "UsdPhysicsJoint"],
    schema_types: &["PhysicsJoint"],
    time_domain: RuleTimeDomain::Structural,
    check: Check::Prim(joint),
    fixers: &[],
};

/// The path of `prim` as text, for messages that name it as OpenUSD's do.
fn path_text(scene: &Scene<'_>, prim: PathId) -> String {
    scene.store().paths().display(prim, scene.store().tokens())
}

/// Whether a scale is uniform within a relative `1e-5`, its three
/// components of one sign: OpenUSD's `ScaleIsUniform`, operation for
/// operation.
fn scale_is_uniform(scale: [f64; 3]) -> bool {
    const EPSILON: f64 = 1.0e-5;
    let (mut lo, mut hi) = if scale[0] < scale[1] {
        (scale[0], scale[1])
    } else {
        (scale[1], scale[0])
    };
    if scale[2] < lo {
        lo = scale[2];
    } else if scale[2] > hi {
        hi = scale[2];
    }
    if lo * hi < 0.0 {
        return false;
    }
    if hi > 0.0 {
        hi - lo <= EPSILON * lo
    } else {
        lo - hi >= EPSILON * hi
    }
}

/// The scale and scale orientation `GfTransform` factors a local-to-world
/// matrix into; `None` when the prim has no computable transform.
struct Factored {
    scale: [f64; 3],
    /// Whether `GfTransform::GetScaleOrientation` is the identity rotation.
    identity_orientation: bool,
}

/// Factors the prim's local-to-world transform at the default time as
/// `GfTransform::SetMatrix` does: `Factor`'s scale, and a scale
/// orientation of the transposed stretch axes, left at the identity for
/// a unit scale. `GfRotation` keeps a quaternion whose imaginary part is
/// at most `GfMIN_VECTOR_LENGTH` (`1e-10`), or whose real part is 1, as
/// the identity.
fn factored(scene: &Scene<'_>, prim: PathId) -> Option<Factored> {
    let matrix = XformCache::new(Time::Default).local_to_world(scene, prim)?;
    let linear: Matrix3 = core::array::from_fn(|i| core::array::from_fn(|j| matrix[i][j]));
    // `GfMatrix4d::Factor` factors a non-finite matrix too, and its scale
    // is non-finite, which `ScaleIsUniform` finds non-uniform; OpenUSD
    // 26.11 reports such a collider and leaves a rigid body's scale
    // orientation at the identity.
    if !linear.iter().flatten().all(|v| v.is_finite()) {
        return Some(Factored {
            scale: [f64::NAN; 3],
            identity_orientation: true,
        });
    }
    let (orientation, scale, _, _) = math::factor(&linear, 1e-10);
    let identity_orientation = scale == [1.0; 3] || {
        let q = math::quaternion(&math::transpose(&orientation));
        let imaginary = libm::sqrt(q[1] * q[1] + q[2] * q[2] + q[3] * q[3]);
        imaginary <= 1e-10 || q[0] >= 1.0
    };
    Some(Factored {
        scale,
        identity_orientation,
    })
}

/// Whether the prim's `RigidBodyAPI` is enabled
/// (`physics:rigidBodyEnabled`); `None` without one: OpenUSD's
/// `IsDynamicBody`.
fn body(scene: &Scene<'_>, prim: PathId) -> Option<bool> {
    let api = PhysicsRigidBodyApi::get(scene, prim)?;
    Some(api.rigid_body_enabled().unwrap_or(true))
}

/// The nearest prim at or above `prim` with an enabled rigid body, else
/// the nearest with a disabled one, and whether it is enabled: OpenUSD's
/// `HasDynamicBodyParent`.
fn body_at_or_above(scene: &Scene<'_>, prim: PathId) -> Option<(PathId, bool)> {
    let mut disabled = None;
    let mut at = Some(prim);
    while let Some(path) = at.filter(|&path| Some(path) != scene.root()) {
        match body(scene, path) {
            Some(true) => return Some((path, true)),
            Some(false) if disabled.is_none() => disabled = Some(path),
            _ => {}
        }
        at = scene.parent(path);
    }
    disabled.map(|path| (path, false))
}

/// `MassAPI` values a simulation cannot use: OpenUSD's `CheckMassAPI`.
fn mass(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(api) = PhysicsMassApi::get(scene, prim) else {
        return;
    };
    let at = path_text(scene, prim);
    let site = || ValidationSite::prim(scene, prim);
    if api.mass().unwrap_or(0.0) < 0.0 {
        findings.error(
            site(),
            "MassInvalidValues",
            alloc::format!("Mass is negative, prim path: {at}"),
        );
    }
    if api.density().unwrap_or(0.0) < 0.0 {
        findings.error(
            site(),
            "DensityInvalidValues",
            alloc::format!("Density is negative, prim path: {at}"),
        );
    }
    let axes_authored = api.has_authored_value(PhysicsMassApi::PRINCIPAL_AXES);
    let inertia_authored = api.has_authored_value(PhysicsMassApi::DIAGONAL_INERTIA);
    if axes_authored != inertia_authored {
        findings.error(
            site(),
            "InertiaInvalidValues",
            alloc::format!(
                "principalAxes and diagonalInertia must both be authored or neither \
                 authored, prim path: {at}"
            ),
        );
    }
    if !(axes_authored && inertia_authored) {
        return;
    }
    let axes = api.principal_axes().unwrap_or([0.0; 4]);
    let inertia = api.diagonal_inertia().unwrap_or([0.0; 3]);
    let axes_fallback = axes == [0.0; 4];
    let inertia_fallback = inertia == [0.0; 3];
    if axes_fallback != inertia_fallback {
        findings.error(
            site(),
            "InertiaInvalidValues",
            alloc::format!(
                "principalAxes and diagonalInertia must both be authored in the valid range \
                 or neither authored, prim path: {at}"
            ),
        );
    }
    if axes_fallback || inertia_fallback {
        return;
    }
    // `GfQuatf::GetLength`, in single precision.
    let [a, b, c, d] = axes;
    let length = libm::sqrtf(a * a + (b * b + c * c + d * d));
    if (length - 1.0).abs() > 1e-5 {
        findings.error(
            site(),
            "InertiaInvalidValues",
            alloc::format!("principalAxes must be a valid unit quaternion, prim path: {at}"),
        );
    }
    if inertia.iter().any(|&v| v <= 0.0) {
        findings.error(
            site(),
            "InertiaInvalidValues",
            alloc::format!("diagonalInertia elements must be positive, prim path: {at}"),
        );
    }
}

/// OpenUSD's `_GetRigidBodyErrors`: a rigid body must be xformable, may
/// not be an instance proxy unless kinematic or disabled, and may not have
/// a scale orientation under a non-uniform scale; its `MassAPI` values
/// must be usable.
fn rigid_body(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(api) = PhysicsRigidBodyApi::get(scene, prim) else {
        return;
    };
    let at = path_text(scene, prim);
    if !scene.is_a(prim, "Xformable") {
        findings.error(
            ValidationSite::prim(scene, prim),
            "RigidBodyNonXformable",
            alloc::format!("Rigid body API has to be applied to a xformable prim, prim path: {at}"),
        );
    }
    if scene
        .prim(prim)
        .is_some_and(layerstack::Prim::is_instance_proxy)
        && !api.kinematic_enabled().unwrap_or(false)
        && api.rigid_body_enabled().unwrap_or(false)
    {
        findings.error(
            ValidationSite::prim(scene, prim),
            "RigidBodyNonInstanceable",
            alloc::format!("RigidBodyAPI on an instance proxy is not supported, prim path: {at}"),
        );
    }
    if factored(scene, prim).is_some_and(|f| !scale_is_uniform(f.scale) && !f.identity_orientation)
    {
        findings.error(
            ValidationSite::prim(scene, prim),
            "RigidBodyOrientationScale",
            alloc::format!("ScaleOrientation is not supported for rigid bodies, prim path: {at}"),
        );
    }
    mass(scene, prim, findings);
}

/// The number of widths a points collider has: its authored
/// `primvars:widths` (the indices of an indexed one), else `widths`, with
/// the property it counted.
fn widths(points: &Points<'_>) -> (usize, &'static str) {
    if let Some(primvar) =
        Primvar::new(&points.scene(), points.path(), "widths").filter(Primvar::has_authored_value)
    {
        if primvar.is_indexed() {
            let count = primvar.indices(Time::Default).map_or(0, |i| i.len());
            return (count, "primvars:widths:indices");
        }
        let count = points
            .read_value("primvars:widths", crate::value::read_float_array_shared)
            .map_or(0, |w| w.len());
        return (count, "primvars:widths");
    }
    (points.widths().map_or(0, |w| w.len()), "widths")
}

/// OpenUSD's `_GetColliderErrors`, for a Gprim collider: a plane may not
/// move with an enabled, non-kinematic rigid body; spheres, capsules,
/// cylinders, cones and points need a uniform scale; points need one
/// width per point; its `MassAPI` values must be usable.
fn collider(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if !scene.has_api(prim, "PhysicsCollisionAPI", None) || !scene.is_a(prim, "Gprim") {
        return;
    }
    let at = path_text(scene, prim);
    if scene.is_a(prim, "Plane")
        && let Some((body, true)) = body_at_or_above(scene, prim)
        && !PhysicsRigidBodyApi::get(scene, body)
            .and_then(|api| api.kinematic_enabled())
            .unwrap_or(false)
    {
        findings.error(
            ValidationSite::prim(scene, prim),
            "ColliderPlaneDynamic",
            alloc::format!(
                "UsdGeomPlane collider cannot be attached to a simulated rigid body, prim \
                 path: {at}"
            ),
        );
    }
    let uniform_scale_shapes = [
        "Sphere",
        "Capsule",
        "Capsule_1",
        "Cylinder",
        "Cylinder_1",
        "Cone",
        "Points",
    ];
    if uniform_scale_shapes
        .iter()
        .any(|&shape| scene.is_a(prim, shape))
        && factored(scene, prim).is_some_and(|f| !scale_is_uniform(f.scale))
    {
        let type_name = scene.prim(prim).and_then(|p| p.type_name()).unwrap_or("");
        findings.error(
            ValidationSite::prim(scene, prim),
            "ColliderNonUniformScale",
            alloc::format!(
                "Non-uniform scale is not supported for {type_name} geometry, prim path: {at}"
            ),
        );
    }
    if let Some(points) = Points::get(scene, prim) {
        let positions = points.points().map_or(0, |p| p.len());
        let (count, source) = widths(&points);
        if count == 0 || positions == 0 || count != positions {
            findings.error(
                ValidationSite::prim(scene, prim),
                "ColliderSpherePointsDataMissing",
                alloc::format!(
                    "UsdGeomPoints {source} array has {count} elements but points has \
                     {positions} elements, prim path: {at}"
                ),
            );
        }
    }
    mass(scene, prim, findings);
}

/// OpenUSD's `_GetArticulationErrors`: an articulation root may not be
/// beneath another, nor on a disabled (static) rigid body.
fn articulation(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    if !scene.has_api(prim, "PhysicsArticulationRootAPI", None) {
        return;
    }
    let at = path_text(scene, prim);
    let mut parent = scene.parent(prim);
    while let Some(path) = parent.filter(|&path| Some(path) != scene.root()) {
        if scene.has_api(path, "PhysicsArticulationRootAPI", None) {
            findings.error(
                ValidationSite::prim(scene, prim),
                "NestedArticulation",
                alloc::format!("Nested ArticulationRootAPI not supported, prim {at}."),
            );
            break;
        }
        parent = scene.parent(path);
    }
    if PhysicsRigidBodyApi::get(scene, prim)
        .is_some_and(|api| !api.rigid_body_enabled().unwrap_or(false))
    {
        findings.error(
            ValidationSite::prim(scene, prim),
            "ArticulationOnStaticBody",
            alloc::format!(
                "ArticulationRootAPI definition on a static rigid body is not allowed. Prim: \
                 {at}"
            ),
        );
    }
}

/// What a joint's body relationship's first target is: OpenUSD's
/// `JointRelStatus`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyTarget {
    Valid,
    Empty,
    InvalidPrim,
    NotXformable,
}

/// The first target of a body relationship, as `GetRel` and
/// `CheckJointRel` read it: a property target names no prim.
fn body_target(scene: &Scene<'_>, targets: &[TargetPath]) -> BodyTarget {
    match targets.first() {
        None => BodyTarget::Empty,
        Some(TargetPath::Prim(path)) if scene.prim(*path).is_some() => {
            if scene.is_a(*path, "Xformable") {
                BodyTarget::Valid
            } else {
                BodyTarget::NotXformable
            }
        }
        Some(_) => BodyTarget::InvalidPrim,
    }
}

/// OpenUSD's `_GetPhysicsJointErrors`: each body relationship's first
/// target must be an existing xformable prim, at least one must be or be
/// beneath an enabled rigid body, and neither may have more than one
/// target.
fn joint(scene: &Scene<'_>, prim: PathId, findings: &mut Findings<'_>) {
    let Some(joint) = PhysicsJoint::get(scene, prim) else {
        return;
    };
    let at = path_text(scene, prim);
    let (targets0, targets1) = (joint.body0(), joint.body1());
    let first_prim = |targets: &[TargetPath]| match targets.first() {
        Some(TargetPath::Prim(path)) if scene.prim(*path).is_some() => Some(*path),
        _ => None,
    };
    let (status0, status1) = (body_target(scene, &targets0), body_target(scene, &targets1));
    if status0 == BodyTarget::InvalidPrim || status1 == BodyTarget::InvalidPrim {
        findings.error(
            ValidationSite::prim(scene, prim),
            "JointInvalidPrimRel",
            alloc::format!(
                "Joint ({at}) body relationship points to a non existent prim, joint will not \
                 be parsed."
            ),
        );
    }
    if status0 == BodyTarget::NotXformable || status1 == BodyTarget::NotXformable {
        findings.error(
            ValidationSite::prim(scene, prim),
            "JointRelNotXformable",
            alloc::format!("Joint ({at}) body relationship must point to an Xformable prim."),
        );
    }
    let enabled = |targets: &[TargetPath]| {
        first_prim(targets)
            .is_some_and(|path| body_at_or_above(scene, path).is_some_and(|(_, on)| on))
    };
    if !enabled(&targets0) && !enabled(&targets1) {
        findings.error(
            ValidationSite::prim(scene, prim),
            "JointNoEnabledRigidBody",
            alloc::format!(
                "Joint ({at}) must have at least one body relationship pointing to a prim \
                 with an enabled RigidBodyAPI."
            ),
        );
    }
    if targets0.len() > 1 || targets1.len() > 1 {
        findings.error(
            ValidationSite::prim(scene, prim),
            "JointMultiplePrimsRel",
            alloc::format!(
                "Joint prim does have relationship to multiple bodies this is not supported, \
                 jointPrim {at}"
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::scale_is_uniform;

    #[test]
    fn uniform_scales_agree_in_sign_and_within_a_relative_epsilon() {
        assert!(scale_is_uniform([2.0, 2.0, 2.0]));
        assert!(scale_is_uniform([-1.0, -1.0, -1.0]));
        assert!(scale_is_uniform([1.0, 1.0 + 1e-6, 1.0]));
        assert!(!scale_is_uniform([1.0, 2.0, 3.0]));
        assert!(!scale_is_uniform([1.0, -1.0, 1.0]));
    }
}

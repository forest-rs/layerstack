// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The physics scene parse against OpenUSD's `LoadUsdPhysicsFromRange`.
//!
//! `scripts/physics_parse_oracle.py` parses each scene in
//! `fixtures/physics_parse` with C++ 26.11 and records rigid bodies, shapes
//! (kind, custom token, body, collision groups, materials), joints and
//! collision groups (merged groups, filters, inversion), and each joint's
//! bodies and local positions. `disabled_bodies.usda` covers OpenUSD 26.11
//! passing over a rigid body whose `physics:rigidBodyEnabled` is false, for
//! collider ownership and joint bodies alike. `custom.usda` is
//! parsed twice, the second time with custom tokens for a shape API, a
//! shape type and an instancer type, as `CustomPhysicsTypes` takes them.
//! The test captures each scene with `PhysicsSceneSnapshot::capture` and
//! compares. Each body's mass, from a unit-volume collider callback, pins
//! how the mass computation reads a collider's physics material: through
//! any binding, where the parse reports a material only for a collider or
//! face subset with `MaterialBindingAPI` applied, as C++ does both. Records
//! layerstack keeps as explicit errors where C++ drops the prim (a collider
//! of a type with no physics geometry) are compared as absent.

use std::collections::BTreeMap;
use std::sync::Arc;

use layerstack::{Stage, StageOptions, TargetPath};
use layerstack_conformance::{usda_real::load_entry_usda, workspace_root};
use layerstack_schemas::{
    Scene,
    mass::CollisionMassInformation,
    physics_scene::{
        CustomPhysicsTypes, JointKind, PhysicsSceneError, PhysicsSceneOptions,
        PhysicsSceneSnapshot, ShapeGeometry,
    },
    usd_physics::PhysicsRigidBodyApi,
};
use serde::Deserialize;
use serde_json::{Value, json};

const ORACLE: &str = include_str!("../../fixtures/physics_parse/oracle.json");

#[derive(Deserialize)]
struct Oracle {
    openusd_version: String,
    scenes: BTreeMap<String, BTreeMap<String, BTreeMap<String, Value>>>,
}

fn kind(geometry: &ShapeGeometry) -> (String, Option<String>) {
    match geometry {
        ShapeGeometry::Sphere { .. } => ("sphere".into(), None),
        ShapeGeometry::Box { .. } => ("cube".into(), None),
        ShapeGeometry::Axial { kind, .. } => (kind.to_lowercase(), None),
        ShapeGeometry::Plane { .. } => ("plane".into(), None),
        ShapeGeometry::Mesh { .. } => ("mesh".into(), None),
        ShapeGeometry::SpherePoints { .. } => ("sphere_points".into(), None),
        ShapeGeometry::Custom { token } => ("custom".into(), Some(token.to_string())),
        other => panic!("no oracle kind for {other:?}"),
    }
}

/// The snapshot in the oracle's form.
fn parse(scene_name: &str) -> BTreeMap<String, BTreeMap<String, Value>> {
    let file = scene_name.split('+').next().unwrap();
    let mut loaded = load_entry_usda(&workspace_root().join(format!(
        "layerstack_conformance/fixtures/physics_parse/{file}"
    )));
    assert!(loaded.invalid.is_empty(), "{:?}", loaded.invalid);
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(loaded.store.tokens()))),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut loaded.store, loaded.root_layer, options);
    let store = &loaded.store;
    let scene = Scene::new(&stage, store);
    let snapshot = PhysicsSceneSnapshot::capture(
        &scene,
        PhysicsSceneOptions {
            includes: &[store.path("/")],
            excludes: &[],
            simulation_owners: None,
            // As the oracle's `CustomUsdPhysicsTokens` for `+tokens`.
            custom: if scene_name.ends_with("+tokens") {
                CustomPhysicsTypes {
                    shapes: &["MyConvexAPI", "MyShape"],
                    joints: &[],
                    instancers: &["MyInstancer"],
                }
            } else {
                CustomPhysicsTypes::default()
            },
        },
    )
    .unwrap();
    let text = |path| store.paths().display(path, store.tokens()).to_string();
    let sorted = |mut values: Vec<String>| {
        values.sort();
        values
    };
    let target = |target: &TargetPath| target.display(store.paths(), store.tokens()).to_string();
    let mut out: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    for key in ["rigid_bodies", "shapes", "joints", "collision_groups"] {
        out.insert(key.into(), BTreeMap::new());
    }
    for body in &snapshot.rigid_bodies {
        let body_desc = body.descriptor.as_ref().unwrap();
        // Every collider of unit volume: the mass is the density its
        // bound physics material gives, as the oracle's callback.
        let mass = PhysicsRigidBodyApi::get(&scene, body.path)
            .unwrap()
            .compute_mass_properties(|_| {
                Ok(CollisionMassInformation {
                    volume: 1.,
                    inertia: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                    center_of_mass: [0.; 3],
                    local_position: [0.; 3],
                    local_orientation: [0., 0., 0., 1.],
                })
            })
            .unwrap()
            .mass;
        out.get_mut("rigid_bodies").unwrap().insert(
            text(body.path),
            json!({
                "collisions": sorted(body_desc.collisions.iter().map(|&p| text(p)).collect()),
                "mass": (f64::from(mass) * 1000.).round() / 1000.,
            }),
        );
    }
    for shape in &snapshot.shapes {
        let desc = match &shape.descriptor {
            Ok(desc) => desc,
            Err(PhysicsSceneError::UnsupportedShape) => continue,
            Err(error) => panic!("{}: {error:?}", text(shape.path)),
        };
        let (kind, token) = kind(&desc.geometry);
        out.get_mut("shapes").unwrap().insert(
            text(shape.path),
            json!({
                "kind": kind,
                "token": token,
                "rigid_body": desc.rigid_body.map(text),
                "collision_groups": sorted(desc.collision_groups.iter().map(|&p| text(p)).collect()),
                "materials": desc.materials.as_ref().unwrap().iter().map(|&p| text(p)).collect::<Vec<_>>(),
            }),
        );
    }
    for group in &snapshot.collision_groups {
        let desc = group.descriptor.as_ref().unwrap();
        out.get_mut("collision_groups").unwrap().insert(
            text(group.path),
            json!({
                "merged_groups": sorted(desc.merged_groups.iter().map(|&p| text(p)).collect()),
                "filtered_groups": sorted(desc.filtered_groups.iter().map(target).collect()),
                "invert": desc.invert_filtered_groups,
            }),
        );
    }
    for joint in &snapshot.joints {
        let desc = joint.descriptor.as_ref().unwrap();
        let kind = match &desc.kind {
            JointKind::Fixed => "fixed",
            JointKind::Revolute { .. } => "revolute",
            JointKind::Prismatic { .. } => "prismatic",
            JointKind::Spherical { .. } => "spherical",
            JointKind::Distance { .. } => "distance",
            JointKind::Custom => "custom",
            JointKind::D6 { .. } => "d6",
            other => panic!("no oracle kind for {other:?}"),
        };
        let rounded = |p: [f32; 3]| p.map(|v| (f64::from(v) * 1000.).round() / 1000.);
        out.get_mut("joints").unwrap().insert(
            text(joint.path),
            json!({
                "kind": kind,
                "bodies": desc.bodies.map(|b| b.map(text)),
                "local_positions": desc.local_poses.map(|pose| rounded(pose.position)),
            }),
        );
    }
    out
}

/// Where the oracle's `invert` is null, C++ leaves
/// `UsdPhysicsCollisionGroupDesc::invertFilteredGroups` uninitialized: the
/// group (a merge's lead) has no `physics:invertFilteredGroups` value and the
/// schema declares no fallback (see `scripts/physics_parse_oracle.py`). There
/// layerstack reports false, the schema's "filter is not inverted unless
/// set", and the record is compared without it.
fn undefined_inversions(
    expected: &BTreeMap<String, Value>,
    actual: &mut BTreeMap<String, Value>,
    scene: &str,
) {
    for (path, record) in expected {
        if record["invert"].is_null()
            && let Some(ours) = actual.get_mut(path)
        {
            assert_eq!(ours["invert"], json!(false), "{scene} {path}");
            ours["invert"] = Value::Null;
        }
    }
}

#[test]
fn physics_parse_matches_openusd() {
    let oracle: Oracle = serde_json::from_str(ORACLE).unwrap();
    assert_eq!(oracle.openusd_version, layerstack_schemas::OPENUSD_VERSION);
    for (name, expected) in &oracle.scenes {
        let mut actual = parse(name);
        if let Some(groups) = expected.get("collision_groups") {
            undefined_inversions(groups, actual.get_mut("collision_groups").unwrap(), name);
        }
        for (key, records) in expected {
            assert_eq!(&actual[key], records, "{name} {key}");
        }
    }
}

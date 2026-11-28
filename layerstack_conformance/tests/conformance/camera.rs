// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Sampled camera math against GfCamera/GfFrustum, plus explicit invalid inputs.
use crate::support::schema_scene as support;
use layerstack::Time;
use layerstack::{
    LayerId, PropertyPath, Value,
    edit::{EditTarget, Transaction},
};
use layerstack_schemas::{
    Scene, XformCache,
    bounds::{BoundingBox, Range3d},
    camera::{CameraError, ComputedCamera, ConformWindowPolicy},
    usd_geom::Camera,
};
use serde::Deserialize;
type Matrix = [[f64; 4]; 4];
#[derive(Deserialize)]
struct Oracle {
    version: String,
    rows: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    path: String,
    time: Option<f64>,
    interpolation: String,
    transform: Matrix,
    view: Matrix,
    projection: Matrix,
    corners: [[f64; 3]; 8],
    window: [f64; 4],
    clipping_range: [f64; 2],
    aperture: [f32; 2],
    aperture_offset: [f32; 2],
    focal_length: f32,
    f_stop: f32,
    focus_distance: f32,
    clipping_planes: Vec<[f32; 4]>,
    shutter: [f64; 2],
    points: Vec<Point>,
    boxes: Vec<BoxRow>,
}
#[derive(Deserialize)]
struct Point {
    point: [f64; 3],
    inside: bool,
}
#[derive(Deserialize)]
struct BoxRow {
    min: [f64; 3],
    max: [f64; 3],
    matrix: Matrix,
    intersects: bool,
}
fn close(actual: impl IntoIterator<Item = f64>, expected: impl IntoIterator<Item = f64>) {
    let actual: Vec<_> = actual.into_iter().collect();
    let expected: Vec<_> = expected.into_iter().collect();
    assert_eq!(
        actual.len(),
        expected.len(),
        "camera component counts agree with OpenUSD"
    );
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() < 2e-10 * b.abs().max(1.),
            "element {i}: {a} != {b}"
        );
    }
}
#[test]
fn sampled_cameras_match_openusd_including_conformed_transforms_and_culling() {
    let oracle: Oracle = serde_json::from_str(include_str!("../../fixtures/camera.json")).unwrap();
    assert_eq!(oracle.version, layerstack_schemas::OPENUSD_VERSION);
    let (store, live) = support::scene(include_str!("../../fixtures/camera.usda"));
    for row in oracle.rows {
        let path = store.path(&row.path);
        let scene = Scene::new(live.stage(), &store);
        let time = row.time.map_or(Time::Default, |t| {
            if row.interpolation == "held" {
                Time::held(t)
            } else {
                Time::at(t)
            }
        });
        let camera = Camera::get(&scene, path)
            .unwrap()
            .compute_camera(&mut XformCache::new(time))
            .unwrap();
        let frustum = camera.prepare_frustum();
        assert_eq!(frustum.planes(), &camera.frustum_planes());
        eprintln!("{} {time:?}", row.path);
        close(
            camera.camera_to_world().iter().flatten().copied(),
            row.transform.into_iter().flatten(),
        );
        close(
            camera.view_matrix().iter().flatten().copied(),
            row.view.into_iter().flatten(),
        );
        close(
            camera.projection_matrix().iter().flatten().copied(),
            row.projection.into_iter().flatten(),
        );
        close(
            camera.frustum_corners().into_iter().flatten(),
            row.corners.into_iter().flatten(),
        );
        close(camera.window(), row.window);
        assert_eq!(camera.clipping_range(), row.clipping_range);
        assert_eq!(camera.aperture(), row.aperture);
        assert_eq!(camera.aperture_offset(), row.aperture_offset);
        assert_eq!(camera.focal_length(), row.focal_length);
        assert_eq!(camera.f_stop(), row.f_stop);
        assert_eq!(camera.focus_distance(), row.focus_distance);
        assert_eq!(camera.clipping_planes(), row.clipping_planes);
        assert_eq!(camera.shutter_offsets(), row.shutter);
        assert_eq!(
            camera.shutter_interval(24.).unwrap(),
            row.shutter.map(|v| v + 24.)
        );
        for p in row.points {
            assert_eq!(
                camera.contains_world_point(p.point),
                p.inside,
                "{} {:?}",
                row.path,
                p.point
            );
            assert_eq!(frustum.contains_world_point(p.point), p.inside);
        }
        for b in row.boxes {
            let bound = BoundingBox {
                range: Range3d {
                    min: b.min,
                    max: b.max,
                },
                matrix: b.matrix,
            };
            assert_eq!(camera.intersects_world_bound(&bound), b.intersects);
            assert_eq!(frustum.intersects_world_bound(&bound), b.intersects);
        }
        assert!(!camera.intersects_world_bound(&BoundingBox::default()));
        assert!(!frustum.intersects_world_bound(&BoundingBox::default()));
        for p in camera.frustum_planes() {
            close([p[0] * p[0] + p[1] * p[1] + p[2] * p[2]], [1.]);
        }
    }
}
fn compute(attributes: &str, time: Time) -> Result<ComputedCamera, CameraError> {
    let source = format!("#usda 1.0\ndef Camera \"C\" {{\n{attributes}\n}}");
    let (store, live) = support::scene(&source);
    let path = store.path("/C");
    Camera::get(&Scene::new(live.stage(), &store), path)
        .unwrap()
        .compute_camera(&mut XformCache::new(time))
}

#[test]
fn prepared_frusta_own_planes_and_preserve_degenerate_and_nonfinite_query_policy() {
    for projection in ["perspective", "orthographic"] {
        let camera = compute(&format!("token projection = \"{projection}\"\nfloat2 clippingRange = (1,100)\nfloat4[] clippingPlanes = [(0,0,0,-1)]"), Time::Default).unwrap();
        let frustum = camera.prepare_frustum();
        let planes = camera.frustum_planes();
        drop(camera);
        assert_eq!(frustum.planes(), &planes);
        // Additional authored planes would reject every point; primary-frustum
        // queries intentionally leave their execution to consumers.
        assert!(frustum.contains_world_point([0., 0., -5.]));
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for axis in 0..3 {
                let mut point = [0., 0., -5.];
                point[axis] = value;
                assert!(!frustum.contains_world_point(point));
            }
        }
        let identity = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., -5., 1.],
        ];
        let point = BoundingBox {
            range: Range3d {
                min: [0.; 3],
                max: [0.; 3],
            },
            matrix: identity,
        };
        assert!(frustum.intersects_world_bound(&point));
        for scale in [-1., 0., 1.] {
            let mut matrix = identity;
            matrix[0][0] = scale;
            matrix[0][1] = 0.25;
            let mut bound = BoundingBox {
                range: Range3d {
                    min: [-0.25; 3],
                    max: [0.25; 3],
                },
                matrix,
            };
            assert!(frustum.intersects_world_bound(&bound));
            bound.matrix[3][0] = 100.;
            assert!(!frustum.intersects_world_bound(&bound));
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut bound = point;
            bound.matrix[0][0] = value;
            assert!(!frustum.intersects_world_bound(&bound));
        }
        assert!(!frustum.intersects_world_bound(&BoundingBox::default()));
    }
}
#[test]
fn invalid_parameters_error_instead_of_returning_partial_frusta() {
    for (text, error) in [
        (
            "token projection = \"fisheye\"",
            CameraError::UnsupportedProjection,
        ),
        (
            "float horizontalAperture = 0",
            CameraError::InvalidAttribute("aperture"),
        ),
        (
            "float verticalAperture = nan",
            CameraError::InvalidAttribute("verticalAperture"),
        ),
        (
            "float focalLength = -1",
            CameraError::InvalidAttribute("focalLength"),
        ),
        (
            "float2 clippingRange = (1,1)",
            CameraError::InvalidAttribute("clippingRange"),
        ),
        (
            "float2 clippingRange = (-1,100)",
            CameraError::InvalidAttribute("clippingRange"),
        ),
        (
            "float2 clippingRange = (1,inf)",
            CameraError::InvalidAttribute("clippingRange"),
        ),
        (
            "double shutter:close = nan",
            CameraError::InvalidAttribute("shutter:close"),
        ),
        (
            "float3 xformOp:scale = (1,0,1)\nuniform token[] xformOpOrder = [\"xformOp:scale\"]",
            CameraError::InvalidTransform,
        ),
        (
            "double3 xformOp:translate = (nan,0,0)\nuniform token[] xformOpOrder = [\"xformOp:translate\"]",
            CameraError::InvalidTransform,
        ),
    ] {
        assert!(
            matches!(compute(text, Time::Default), Err(actual) if actual == error),
            "{text}: expected {error:?}"
        );
    }
    assert_eq!(
        compute("", Time::at(f64::INFINITY)).unwrap_err(),
        CameraError::InvalidTime
    );
}
#[test]
fn distant_far_planes_remain_finite_and_orthographic_near_can_be_negative() {
    let camera = compute("float2 clippingRange = (1,1e30)", Time::Default).unwrap();
    assert!(
        camera
            .frustum_planes()
            .iter()
            .flatten()
            .all(|v| v.is_finite())
    );
    assert!(camera.contains_world_point([0., 0., -1e20]));
    assert!(!camera.contains_world_point([0., 0., -2e30]));
    assert!(!camera.contains_world_point([0., 0., 0.]));
    let ortho = compute(
        "token projection = \"orthographic\"\nfloat2 clippingRange = (-2,10)",
        Time::Default,
    )
    .unwrap();
    assert!(ortho.contains_world_point([0., 0., 1.]));
    assert!(!ortho.contains_world_point([0., 0., 3.]));
}
#[test]
fn edits_and_undo_refresh_lens_and_shared_ancestor_transforms() {
    let (mut store, mut live) = support::scene(include_str!("../../fixtures/camera.usda"));
    let path = store.path("/Rig/Perspective");
    let rig = store.path("/Rig");
    let mut xforms = XformCache::new(Time::Default);
    let before = Camera::get(&Scene::new(live.stage(), &store), path)
        .unwrap()
        .compute_camera(&mut xforms)
        .unwrap();
    let before_frustum = before.prepare_frustum();
    let before_planes = *before_frustum.planes();
    let mut t = Transaction::new();
    for (path, name, value) in [
        (path, "horizontalAperture", Value::Float(72.)),
        (rig, "xformOp:rotateXYZ", Value::Vec3f([0., 0., 0.])),
    ] {
        let p = PropertyPath::new(path, store.tokens().intern(name));
        t.set_default(EditTarget::for_layer(LayerId(1)).property(p), value);
    }
    let edit = live.apply(&mut store, &t).unwrap();
    let scene = Scene::new(live.stage(), &store);
    xforms.apply_changes(&scene, &edit.changes);
    let changed = Camera::get(&scene, path)
        .unwrap()
        .compute_camera(&mut xforms)
        .unwrap();
    assert_ne!(before.view_matrix(), changed.view_matrix());
    assert_eq!(changed.aperture()[0], 72.);
    assert_ne!(before.projection_matrix(), changed.projection_matrix());
    assert_eq!(before_frustum.planes(), &before_planes);
    assert_ne!(changed.prepare_frustum().planes(), before_frustum.planes());
    let undo = live.apply(&mut store, &edit.inverse).unwrap();
    let scene = Scene::new(live.stage(), &store);
    xforms.apply_changes(&scene, &undo.changes);
    let restored = Camera::get(&scene, path)
        .unwrap()
        .compute_camera(&mut xforms)
        .unwrap();
    assert_eq!(restored.view_matrix(), before.view_matrix());
    assert_eq!(restored.projection_matrix(), before.projection_matrix());
    assert_eq!(restored.prepare_frustum().planes(), before_frustum.planes());
}
#[test]
fn shutter_intervals_preserve_sampling_policy_and_reversed_exposure() {
    let source = "double shutter:open.timeSamples = {0: -0.5, 2: 0.5}\ndouble shutter:close.timeSamples = {0: 0.5, 2: -0.5}";
    let linear = compute(source, Time::at(1.)).unwrap();
    assert_eq!(linear.shutter_interval(24.).unwrap(), [24., 24.]);
    let held = compute(source, Time::held(1.)).unwrap();
    assert_eq!(held.shutter_interval(24.).unwrap(), [23.5, 24.5]);
    let reversed = compute(source, Time::at(2.)).unwrap();
    assert_eq!(reversed.shutter_interval(24.).unwrap(), [24.5, 23.5]);
    assert_eq!(
        held.shutter_interval(f64::NAN),
        Err(CameraError::InvalidTime)
    );
    assert!(!held.contains_world_point([f64::NAN, 0., 0.]));
}
#[test]
fn pinned_camera_oracle_matches_configured_openusd() {
    let Ok(python) = std::env::var("LAYERSTACK_USD_PYTHON") else {
        return;
    };
    let output = std::process::Command::new(python)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/camera_oracle.py"
        ))
        .arg("--check")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[derive(Deserialize)]
struct ConformOracle {
    version: String,
    rows: Vec<ConformRow>,
}
#[derive(Deserialize)]
struct ConformRow {
    path: String,
    time: Option<f64>,
    policy: String,
    aspect: f64,
    aperture: [f32; 2],
    window: [f64; 4],
    view: Matrix,
    projection: Matrix,
}

/// `CameraUtilConformWindow` on a `GfCamera`, every policy at five target
/// aspects, through the C++ tool `camera_conform_oracle.cpp`.
#[test]
fn conformed_windows_match_openusd_for_every_policy() {
    let oracle: ConformOracle =
        serde_json::from_str(include_str!("../../fixtures/camera_conform.json")).unwrap();
    assert_eq!(oracle.version, layerstack_schemas::OPENUSD_VERSION);
    assert_eq!(oracle.rows.len(), 150);
    let (store, live) = support::scene(include_str!("../../fixtures/camera.usda"));
    let scene = Scene::new(live.stage(), &store);
    for row in oracle.rows {
        let time = row.time.map_or(Time::Default, Time::at);
        let camera = Camera::get(&scene, store.path(&row.path))
            .unwrap()
            .compute_camera(&mut XformCache::new(time))
            .unwrap();
        let policy = match row.policy.as_str() {
            "matchVertically" => ConformWindowPolicy::MatchVertically,
            "matchHorizontally" => ConformWindowPolicy::MatchHorizontally,
            "fit" => ConformWindowPolicy::Fit,
            "crop" => ConformWindowPolicy::Crop,
            _ => ConformWindowPolicy::DontConform,
        };
        let conformed = camera.conform_window(policy, row.aspect);
        eprintln!("{} {time:?} {} {}", row.path, row.policy, row.aspect);
        assert_eq!(conformed.aperture(), row.aperture);
        assert_eq!(conformed.aperture_offset(), camera.aperture_offset());
        close(conformed.window(), row.window);
        close(
            conformed.view_matrix().iter().flatten().copied(),
            row.view.into_iter().flatten(),
        );
        close(
            conformed.projection_matrix().iter().flatten().copied(),
            row.projection.into_iter().flatten(),
        );
    }
}

#[derive(Deserialize)]
struct ExposureOracle {
    version: String,
    rows: Vec<ExposureRow>,
}
#[derive(Deserialize)]
struct ExposureRow {
    path: String,
    time: Option<f64>,
    exposure: Option<f32>,
    f_stop: Option<f32>,
    iso: Option<f32>,
    responsivity: Option<f32>,
    exposure_time: Option<f32>,
    linear_exposure_scale: f32,
}

/// The exposure controls and `UsdGeomCamera::ComputeLinearExposureScale`;
/// a control `Get` cannot read keeps the constant OpenUSD starts from.
#[test]
fn camera_exposure_matches_openusd() {
    let oracle: ExposureOracle =
        serde_json::from_str(include_str!("../../fixtures/camera_exposure.json")).unwrap();
    assert_eq!(oracle.version, layerstack_schemas::OPENUSD_VERSION);
    let (store, live) = support::scene(include_str!("../../fixtures/camera_exposure.usda"));
    let scene = Scene::new(live.stage(), &store);
    for row in oracle.rows {
        let time = row.time.map_or(Time::Default, Time::at);
        let camera = Camera::get(&scene, store.path(&row.path))
            .unwrap()
            .compute_camera(&mut XformCache::new(time))
            .unwrap();
        let exposure = camera.exposure();
        let at = format!("{} {time:?}", row.path);
        assert_eq!(exposure.exposure, row.exposure.unwrap_or(0.), "{at}");
        assert_eq!(exposure.f_stop, row.f_stop.unwrap_or(1.), "{at}");
        assert_eq!(exposure.iso, row.iso.unwrap_or(100.), "{at}");
        assert_eq!(
            exposure.responsivity,
            row.responsivity.unwrap_or(1.),
            "{at}"
        );
        assert_eq!(exposure.time, row.exposure_time.unwrap_or(1.), "{at}");
        assert_eq!(exposure.linear_scale(), row.linear_exposure_scale, "{at}");
    }
}

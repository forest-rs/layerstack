// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{LodError, LodExtent, LodMatrix, empty, point};
use crate::frustum::{FrustumProjection, PreparedFrustum};
use crate::gf;
use alloc::vec::Vec;
use layerstack::sort;

/// Metric approximation selected by a screen-size heuristic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionMethod {
    /// Area of the projected diagonal-derived bounding sphere, as OpenUSD.
    Sphere,
    /// Area of the projected box's near-plane-clipped convex hull.
    Extent,
}
/// The six normalized inward eye-space planes of `frustum` (left, right,
/// bottom, top, near, far), as `GfFrustum::Intersects` tests them.
fn eye_planes(frustum: &PreparedFrustum) -> [[f64; 4]; 6] {
    let [l, b, r, t] = frustum.window();
    let [n, f] = frustum.clipping_range();
    let planes = if frustum.projection() == FrustumProjection::Perspective {
        [
            [1., 0., l, 0.],
            [-1., 0., -r, 0.],
            [0., 1., b, 0.],
            [0., -1., -t, 0.],
            [0., 0., -1., -n],
            [0., 0., 1., f],
        ]
    } else {
        [
            [1., 0., 0., -l],
            [-1., 0., 0., r],
            [0., 1., 0., -b],
            [0., -1., 0., t],
            [0., 0., -1., -n],
            [0., 0., 1., f],
        ]
    };
    planes.map(|p| {
        let norm = libm::sqrt(p[0] * p[0] + p[1] * p[1] + p[2] * p[2]);
        p.map(|v| v / norm)
    })
}
fn corner(extent: &LodExtent, i: usize) -> [f64; 3] {
    core::array::from_fn(|j| extent[usize::from(i & (1 << j) != 0)][j])
}
fn signed(p: [f64; 3], plane: &[f64; 4]) -> f64 {
    (0..3).map(|i| p[i] * plane[i]).sum::<f64>() + plane[3]
}

pub(super) fn size(
    extent: LodExtent,
    method: ProjectionMethod,
    frustum: &PreparedFrustum,
    transform: &LodMatrix,
) -> Result<f64, LodError> {
    if empty(&extent) {
        return Ok(0.);
    }
    let view_transform = gf::mul(transform, frustum.view_matrix());
    let planes = eye_planes(frustum);
    if method == ProjectionMethod::Sphere {
        // OpenUSD usdLod/screenSizeHeuristicQuery.cpp: diagonal-derived radius,
        // deliberately approximate under shear; Euclidean distance, not eye Z.
        let min = point(extent[0], transform);
        let max = point(extent[1], transform);
        let radius = libm::sqrt(
            (0..3)
                .map(|i| {
                    let delta = max[i] - min[i];
                    delta * delta
                })
                .sum(),
        ) / 2.;
        let center = point(
            core::array::from_fn(|i| (extent[0][i] + extent[1][i]) / 2.),
            &view_transform,
        );
        if planes.iter().any(|p| signed(center, p) < -radius) {
            return Ok(0.);
        }
        let radius = if frustum.projection() == FrustumProjection::Perspective {
            let distance = libm::sqrt(center.iter().map(|v| v * v).sum());
            if distance == 0. {
                return Ok(f64::MAX);
            }
            radius / distance
        } else {
            radius
        };
        let area = core::f64::consts::PI * radius * radius;
        let [l, b, r, t] = frustum.window();
        return Ok(area / ((r - l) * (t - b)));
    }
    // GfFrustum::Intersects(GfBBox3d) rejects boxes wholly outside any plane.
    let corners: [[f64; 3]; 8] =
        core::array::from_fn(|i| point(corner(&extent, i), &view_transform));
    if planes
        .iter()
        .any(|p| corners.iter().all(|&v| signed(v, p) < 0.))
    {
        return Ok(0.);
    }
    let clip_transform = gf::mul(&view_transform, &frustum.projection_matrix());
    let clips: [[f64; 4]; 8] = core::array::from_fn(|i| {
        let p = corner(&extent, i);
        core::array::from_fn(|j| {
            p[0] * clip_transform[0][j]
                + p[1] * clip_transform[1][j]
                + p[2] * clip_transform[2][j]
                + clip_transform[3][j]
        })
    });
    let edges = [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let mut points = Vec::with_capacity(24);
    for (a, b) in edges {
        let (p0, p1) = (clips[a], clips[b]);
        let (d0, d1) = (p0[2] + p0[3], p1[2] + p1[3]);
        if d0 < 0. && d1 < 0. {
            continue;
        }
        let (mut lo, mut hi) = (0., 1.);
        if d0 < 0. || d1 < 0. {
            let t = d0 / (d0 - d1);
            if d0 < 0. {
                lo = t;
            } else {
                hi = t;
            }
        }
        for t in [lo, hi] {
            // Match GfLerp's (1-t)*a + t*b evaluation order.
            let p: [f64; 4] = core::array::from_fn(|j| (1. - t) * p0[j] + t * p1[j]);
            if p[3] == 0. {
                return Err(LodError::InvalidProjection);
            }
            let xy = [p[0] / p[3], p[1] / p[3]];
            if xy.iter().any(|v| !v.is_finite()) {
                return Err(LodError::InvalidProjection);
            }
            points.push(xy);
        }
    }
    sort::sort_by(&mut points, |a, b| {
        a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))
    });
    points.dedup_by(|a, b| (a[0] - b[0]).abs() <= 1e-6 && (a[1] - b[1]).abs() <= 1e-6);
    if points.len() < 3 {
        return Ok(0.);
    }
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(points.len() + 1);
    for &p in &points {
        push_hull(&mut hull, p, 2);
    }
    let upper_min = hull.len() + 1;
    for &p in points[..points.len() - 1].iter().rev() {
        push_hull(&mut hull, p, upper_min);
    }
    Ok(hull
        .windows(2)
        .map(|p| p[0][0] * p[1][1] - p[0][1] * p[1][0])
        .sum::<f64>()
        / 8.)
}
fn push_hull(hull: &mut Vec<[f64; 2]>, p: [f64; 2], min: usize) {
    while hull.len() >= min {
        let a = hull[hull.len() - 2];
        let b = hull[hull.len() - 1];
        if (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0. {
            break;
        }
        hull.pop();
    }
    hull.push(p);
}

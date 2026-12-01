// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Point motion for meshes, curves and points; simulation and rendering belong to callers.
//! OpenUSD: `UsdGeomPointBased::ComputePointsAtTime(s)` and `samplingUtils.cpp`.
//! Source selection and interpolation follow AOUSD Core §12.3–12.5.
use crate::diagnostic::{Describe, Names, with_store};
use crate::{
    motion_sampling::{aligned, anchor, rate},
    usd_geom::PointBased,
};
use alloc::vec::Vec;
use layerstack::Time;

/// Invalid required point data or query configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PointMotionError {
    /// The required `points` array cannot be read.
    MissingPoints,
    /// Retained numeric storage failed to decode; no fallback motion is returned.
    Decode {
        /// The failed attribute in stage namespace.
        property: layerstack::PropertyPath,
        /// The original decoder error.
        error: layerstack::ArrayReadError,
    },
    /// A time passed in is not finite, the time and the base time are not
    /// both the default time or both time codes, or velocities are to be
    /// integrated to the default time.
    InvalidTime,
    /// The stage's `timeCodesPerSecond` is not finite and positive, so
    /// velocities in units per second cannot be scaled to time codes.
    InvalidTimeCodesPerSecond,
    /// Velocities are given without a finite time they were sampled at
    /// (`velocity_sample` is `None` or not finite), so there is no time to
    /// integrate them from.
    MissingVelocitySample,
    /// A nonempty motion array has a different length from points.
    LengthMismatch,
    /// An array motion source cannot be anchored as discrete samples.
    UnsupportedSource(&'static str),
}
impl PointMotionError {
    /// The error in words, an undecodable attribute written as its path with
    /// `store`, the store the stage was composed from. `Display` writes the same with ids.
    #[must_use]
    pub fn display<'a>(
        &'a self,
        store: &'a dyn layerstack::LayerStore,
    ) -> impl core::fmt::Display + 'a {
        with_store(self, store)
    }

    /// Why, without the operation: shared with the errors that wrap this one.
    pub(crate) fn reason(
        &self,
        f: &mut core::fmt::Formatter<'_>,
        names: Names<'_>,
    ) -> core::fmt::Result {
        match self {
            Self::MissingPoints => f.write_str("`points` cannot be read"),
            Self::Decode { property, error } => {
                write!(f, "cannot decode {}: {error}", names.property(*property))
            }
            Self::InvalidTime => {
                f.write_str("the times are not finite, or not both default or both time codes")
            }
            Self::InvalidTimeCodesPerSecond => {
                f.write_str("the stage's `timeCodesPerSecond` is not finite and positive")
            }
            Self::MissingVelocitySample => {
                f.write_str("the velocities have no finite sample time to integrate from")
            }
            Self::LengthMismatch => {
                f.write_str("a nonempty motion array differs in length from `points`")
            }
            Self::UnsupportedSource(name) => {
                write!(f, "`{name}` cannot be anchored as discrete samples")
            }
        }
    }
}
impl Describe for PointMotionError {
    fn describe(&self, f: &mut core::fmt::Formatter<'_>, names: Names<'_>) -> core::fmt::Result {
        f.write_str("invalid point motion: ")?;
        self.reason(f, names)
    }
}
impl core::fmt::Display for PointMotionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.describe(f, Names(None))
    }
}
impl core::error::Error for PointMotionError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Decode { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// Caller-owned motion inputs anchored to one base time.
///
/// Motion arrays use distance units per second and per second squared. Schema
/// gathering ignores misaligned or incorrectly sized optional motion arrays,
/// as OpenUSD does. `evaluate` integrates these inputs without scene reads.
/// Without velocities it returns these points; the schema computation performs
/// ordinary interpolation separately. Keep inputs only while their source
/// scene snapshot remains valid, or gather again after edits.
#[derive(Clone, Debug, PartialEq)]
pub struct PointMotionInputs {
    /// Points at the base time's lower sample, or default if unsampled.
    pub points: Vec<[f32; 3]>,
    /// Aligned velocities; empty disables integration.
    pub velocities: Vec<[f32; 3]>,
    /// Aligned accelerations; empty disables the quadratic term.
    pub accelerations: Vec<[f32; 3]>,
    /// The base time used to gather the inputs.
    pub base_time: Time,
    /// Numeric velocity sample time, if velocities are enabled.
    pub velocity_sample: Option<f64>,
    /// Stage time codes per second.
    pub time_codes_per_second: f64,
}
fn vectors(
    prim: &crate::PrimView<'_>,
    name: &str,
    time: Time,
) -> Result<Option<Vec<[f32; 3]>>, PointMotionError> {
    crate::motion_sampling::vectors(prim, name, time).map_err(|error| PointMotionError::Decode {
        property: prim.property_path(name).expect("failed attribute exists"),
        error,
    })
}
fn compatible(time: Time, base: Time) -> bool {
    match (time, base) {
        (Time::Default, Time::Default) => true,
        (Time::At { code, .. }, Time::At { code: base, .. }) => {
            code.is_finite() && base.is_finite()
        }
        _ => false,
    }
}
impl PointMotionInputs {
    /// Evaluates these arrays at `time`, retaining float32 vector rounding as in Gf.
    ///
    /// OpenUSD 26.11 ignores the deprecated velocity-scale argument; inherited
    /// motion settings do not multiply this computation implicitly.
    /// Returns an error for incompatible times, array lengths or sample anchors.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "GfVec3f vector operations round to float32"
    )]
    pub fn evaluate(&self, time: Time) -> Result<Vec<[f32; 3]>, PointMotionError> {
        if !compatible(time, self.base_time) {
            return Err(PointMotionError::InvalidTime);
        }
        if !self.time_codes_per_second.is_finite() || self.time_codes_per_second <= 0. {
            return Err(PointMotionError::InvalidTimeCodesPerSecond);
        }
        let n = self.points.len();
        if (!self.velocities.is_empty() && self.velocities.len() != n)
            || (!self.accelerations.is_empty()
                && (self.accelerations.len() != n || self.velocities.is_empty()))
        {
            return Err(PointMotionError::LengthMismatch);
        }
        if self.velocities.is_empty() {
            return Ok(self.points.clone());
        }
        let delta = match (time, self.velocity_sample) {
            (Time::At { code, .. }, Some(sample)) if sample.is_finite() => {
                (code - sample) / self.time_codes_per_second
            }
            (Time::At { .. }, _) => return Err(PointMotionError::MissingVelocitySample),
            // The default time is no time to integrate velocities to.
            (Time::Default, _) => return Err(PointMotionError::InvalidTime),
        };
        let mut points = self.points.clone();
        for (i, point) in points.iter_mut().enumerate() {
            for (axis, coordinate) in point.iter_mut().enumerate() {
                let mut velocity = self.velocities[i][axis];
                if !self.accelerations.is_empty() {
                    velocity += ((delta * f64::from(self.accelerations[i][axis])) as f32) * 0.5;
                }
                *coordinate += (delta * f64::from(velocity)) as f32;
            }
        }
        Ok(points)
    }
}
impl PointBased<'_> {
    /// Gathers point and aligned motion arrays once at `base_time`.
    /// Returns errors for decode failures, unreadable points, unsupported sample sources or invalid times.
    pub fn motion_inputs(&self, base_time: Time) -> Result<PointMotionInputs, PointMotionError> {
        if !compatible(base_time, base_time) {
            return Err(PointMotionError::InvalidTime);
        }
        let p = anchor(self, "points", base_time).map_err(PointMotionError::UnsupportedSource)?;
        let points = vectors(self, "points", p.time)?.ok_or(PointMotionError::MissingPoints)?;
        let v =
            anchor(self, "velocities", base_time).map_err(PointMotionError::UnsupportedSource)?;
        let velocities = vectors(self, "velocities", v.time)?
            .filter(|data| data.len() == points.len() && aligned(p, v))
            .unwrap_or_default();
        let a = anchor(self, "accelerations", base_time)
            .map_err(PointMotionError::UnsupportedSource)?;
        let accelerations = vectors(self, "accelerations", a.time)?
            .filter(|data| !velocities.is_empty() && data.len() == points.len() && aligned(v, a))
            .unwrap_or_default();
        Ok(PointMotionInputs {
            points,
            velocities,
            accelerations,
            base_time,
            velocity_sample: v.sample,
            time_codes_per_second: rate(&self.scene()),
        })
    }
    /// Computes points at one time using `base_time` for motion sample anchoring.
    /// Without valid velocities, interpolates points with the requested time's
    /// interpolation mode; mismatched topology falls back to the anchored points.
    /// Returns errors for invalid times or missing required data.
    #[doc(alias = "UsdGeomPointBased::ComputePointsAtTime")]
    #[doc(alias = "ComputePointsAtTime")]
    pub fn compute_points_at_time(
        &self,
        time: Time,
        base_time: Time,
    ) -> Result<Vec<[f32; 3]>, PointMotionError> {
        Ok(self
            .compute_points_at_times(&[time], base_time)?
            .pop()
            .expect("one requested sample"))
    }
    /// Computes ordered shutter samples from one fixed base time, gathering
    /// motion arrays once. Duplicate and unsorted times are supported.
    ///
    /// In the interpolation fallback, a successful sample becomes the fallback
    /// for later samples whose topology differs, matching OpenUSD's batch method.
    /// No partial outputs are returned on error.
    #[doc(alias = "UsdGeomPointBased::ComputePointsAtTimes")]
    #[doc(alias = "ComputePointsAtTimes")]
    pub fn compute_points_at_times(
        &self,
        times: &[Time],
        base_time: Time,
    ) -> Result<Vec<Vec<[f32; 3]>>, PointMotionError> {
        if times.iter().any(|&time| !compatible(time, base_time)) {
            return Err(PointMotionError::InvalidTime);
        }
        let mut inputs = self.motion_inputs(base_time)?;
        let count = inputs.points.len();
        let mut outputs = Vec::with_capacity(times.len());
        for &time in times {
            if inputs.velocities.is_empty()
                && count != 0
                && let Some(points) =
                    vectors(self, "points", time)?.filter(|data| data.len() == count)
            {
                inputs.points = points;
            }
            outputs.push(inputs.evaluate(time)?);
        }
        Ok(outputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn inputs(velocity_sample: Option<f64>) -> PointMotionInputs {
        PointMotionInputs {
            points: vec![[0.; 3]],
            velocities: vec![[1., 0., 0.]],
            accelerations: Vec::new(),
            base_time: Time::at(0.),
            velocity_sample,
            time_codes_per_second: 24.,
        }
    }

    /// Velocities without a finite sample time to integrate from are
    /// refused for that, not for the query times, which are valid.
    #[test]
    fn velocities_without_a_sample_time_are_refused_for_it() {
        assert_eq!(
            inputs(Some(0.)).evaluate(Time::at(24.)),
            Ok(vec![[1., 0., 0.]])
        );
        for sample in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(
                inputs(sample).evaluate(Time::at(24.)),
                Err(PointMotionError::MissingVelocitySample),
                "{sample:?}"
            );
        }
        let mut rate = inputs(None);
        rate.time_codes_per_second = 0.;
        assert_eq!(
            rate.evaluate(Time::at(24.)),
            Err(PointMotionError::InvalidTimeCodesPerSecond)
        );
        assert_eq!(
            inputs(Some(0.)).evaluate(Time::Default),
            Err(PointMotionError::InvalidTime)
        );
        let mut unsampled = inputs(None);
        unsampled.base_time = Time::Default;
        assert_eq!(
            unsampled.evaluate(Time::Default),
            Err(PointMotionError::InvalidTime),
            "no time to integrate to"
        );
    }
}

// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Spline data model and evaluation for time-varying attribute resolution.
//!
//! Splines provide smooth interpolation between knots using Bézier or Hermite
//! curves. They sit between `TimeSamples` and default values in the resolution
//! priority order (§12.3).
//!
//! Spec: AOUSD Core §12.3.3 (spline opinions), §12.5 (interpolation methods),
//! §16.3.10.33 (binary encoding).

use crate::doc::FieldValue;
use alloc::{sync::Arc, vec::Vec};
use core::fmt;

mod loops;
mod queries;
pub use queries::{SplineChangeInterval, SplinePolyline, SplineQueryError, SplineSample};

// ---------------------------------------------------------------------------
// Enumerations
// ---------------------------------------------------------------------------

/// Curve type for a spline segment (§16.3.10.33).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CurveType {
    /// Cubic Bézier curve.
    Bezier = 0,
    /// Cubic Hermite curve.
    Hermite = 1,
}

/// Per-knot interpolation mode for the segment *following* a knot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum KnotInterp {
    /// No value in this segment.
    Block = 0,
    /// Step function: hold the knot value.
    Held = 1,
    /// Linear interpolation to the next knot.
    Linear = 2,
    /// Smooth curve interpolation (Bézier or Hermite).
    Curve = 3,
}

/// Extrapolation mode outside the knot range (§12.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extrapolation {
    /// No value outside the range.
    Block,
    /// Hold the nearest knot value.
    Held,
    /// Extend with a linear tangent from the nearest knot.
    Linear,
    /// Extend with an explicit slope.
    Sloped(f64),
    /// Loop: repeat the prototype region.
    LoopRepeat,
    /// Loop: reset value at each period boundary.
    LoopReset,
    /// Loop: oscillate (ping-pong).
    LoopOscillate,
}

/// Numeric precision of knot values in the binary encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SplineDataType {
    /// Timecode values; values retime with the timeline, slopes remain unchanged.
    TimeCode = 4,
    /// Not specified (empty spline).
    Unspecified = 0,
    /// 64-bit double.
    Double = 1,
    /// 32-bit float.
    Float = 2,
    /// 16-bit half.
    Half = 3,
    /// Duration values (OpenUSD 26.11 `GfDuration`): lengths of time, so
    /// a layer offset scales them without shifting them and their slopes
    /// remain unchanged.
    Duration = 5,
}

impl SplineDataType {
    /// Whether the spline's values are times or lengths of time
    /// ([`Self::TimeCode`] or [`Self::Duration`]), whose slopes, in time
    /// per time, a layer offset leaves unchanged.
    #[must_use]
    pub fn is_time_valued(self) -> bool {
        matches!(self, Self::TimeCode | Self::Duration)
    }
}

// ---------------------------------------------------------------------------
// Loop parameters
// ---------------------------------------------------------------------------

/// Authored inner-loop parameters (§12.5). These are independent of
/// extrapolation loops. Evaluation uses virtual echoes; baking is explicitly bounded.
///
/// OpenUSD 26.11 deprecates inner looping (`TsLoopParams` is
/// `[[deprecated]]`, `pxr/base/ts/types.h:179`) and warns, once per
/// process, when its API sets, reads or bakes them (`pxr/base/ts/spline.cpp`).
/// Layerstack still reads, evaluates and writes them as authored; to stop
/// depending on them, [`SplineData::bake_inner_loops`] replaces them with
/// the knots they echo.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(alias = "TsLoopParams")]
pub struct LoopParams {
    /// Start of the prototype region (in time).
    pub proto_start: f64,
    /// End of the prototype region (in time).
    pub proto_end: f64,
    /// Number of pre-loops (before the prototype region).
    pub num_pre_loops: i32,
    /// Number of post-loops (after the prototype region).
    pub num_post_loops: i32,
    /// Value offset applied per loop iteration.
    pub value_offset: f64,
}

// ---------------------------------------------------------------------------
// Knot
// ---------------------------------------------------------------------------

/// Authored tangent generation algorithm (OpenUSD `TsTangentAlgorithm`).
/// Evaluation uses the stored tangent; changing an algorithm alone does not
/// regenerate it. AOUSD Core §12.3.3.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum TangentAlgorithm {
    /// No algorithm was authored.
    #[default]
    None = 0,
    /// Manually authored tangent.
    Custom = 1,
    /// OpenUSD automatic ease tangent, with its computed tangent stored.
    AutoEase = 2,
}

/// A single knot on a spline curve.
///
/// Each knot specifies a time/value pair plus tangent information that
/// controls the shape of the curve segment to the *next* knot.
#[derive(Clone, Debug, PartialEq)]
#[doc(alias = "TsKnot")]
pub struct Knot {
    /// Authored knot metadata; it does not affect numerical evaluation.
    pub custom_data: Vec<(Arc<str>, FieldValue)>,
    /// Authored incoming tangent algorithm.
    pub pre_tan_algorithm: TangentAlgorithm,
    /// Authored outgoing tangent algorithm.
    pub post_tan_algorithm: TangentAlgorithm,
    /// Time position of this knot.
    pub time: f64,
    /// Value at this knot (approaching from the right, or single-valued).
    pub value: f64,
    /// Value approaching from the left (dual-valued knots only).
    pub pre_value: Option<f64>,
    /// How the segment *after* this knot is interpolated.
    pub next_interp: KnotInterp,
    /// The knot's own curve type, which USDC stores. OpenUSD deprecates it
    /// (`TsKnot::GetCurveType`) and evaluates every segment with the
    /// spline's [`SplineData::default_curve_type`], as
    /// [`SplineData::evaluate`] does; it is kept as stored data only.
    pub curve_type: CurveType,
    /// Whether the pre-tangent uses Maya form.
    pub pre_tan_maya_form: bool,
    /// Whether the post-tangent uses Maya form.
    pub post_tan_maya_form: bool,
    /// Width of the incoming tangent (Bézier only; 0 for Hermite).
    pub pre_tan_width: f64,
    /// Width of the outgoing tangent (Bézier only; 0 for Hermite).
    pub post_tan_width: f64,
    /// Slope of the incoming tangent.
    pub pre_tan_slope: f64,
    /// Slope of the outgoing tangent.
    pub post_tan_slope: f64,
}

// ---------------------------------------------------------------------------
// SplineData
// ---------------------------------------------------------------------------

/// Complete spline data for a single attribute (§16.3.10.33).
///
/// A spline consists of an ordered set of [`Knot`]s with tangent information,
/// plus extrapolation behavior outside the knot range.
#[derive(Clone, Debug, PartialEq)]
#[doc(alias = "TsSpline")]
pub struct SplineData {
    /// Optional knot time ending the pre-extrapolation loop prototype.
    pub pre_loop_boundary: Option<f64>,
    /// Optional knot time starting the post-extrapolation loop prototype.
    pub post_loop_boundary: Option<f64>,
    /// Numeric precision of knot values.
    pub data_type: SplineDataType,
    /// Default curve type for segments.
    pub default_curve_type: CurveType,
    /// Extrapolation mode before the first knot.
    pub pre_extrapolation: Extrapolation,
    /// Extrapolation mode after the last knot.
    pub post_extrapolation: Extrapolation,
    /// Optional finite inner-loop parameters, evaluated without expanding every echo.
    pub loop_params: Option<LoopParams>,
    /// Knots sorted by time.
    pub knots: Vec<Knot>,
}

pub(super) struct LoopMapping {
    pub time: f64,
    pub pre: bool,
    pub offset: f64,
    pub sign: f64,
    pub held: bool,
}
impl LoopMapping {
    fn identity(time: f64, pre: bool) -> Self {
        Self {
            time,
            pre,
            offset: 0.,
            sign: 1.,
            held: false,
        }
    }
}

impl SplineData {
    /// The spline moved from a layer's timeline into the stage's through
    /// `offset`: what the spline is at stage time `t * scale + offset` is
    /// the retimed spline at that time. Knot times and inner-loop
    /// prototype times are mapped; tangent widths scale; slopes, of the
    /// knots and of sloped extrapolation, divide by the scale. Values are
    /// unchanged, except that `TimeCode` values also scale and shift and
    /// `Duration` values scale; the slopes of both do not change. Metadata
    /// and tangent algorithms remain authored. `None` for a scale that is not
    /// positive, which would reverse the spline.
    ///
    /// OpenUSD 26.11: `Ts_TypedSplineData::ApplyOffsetAndScale`
    /// (`pxr/base/ts/splineData.h:715`), which OpenUSD's flatten applies to
    /// a spline read through a layer offset.
    ///
    /// Spec: AOUSD Core §12.3.2.1 (layer offset and scale), §12.3.3
    /// (splines).
    #[must_use]
    pub fn retimed(&self, offset: crate::doc::LayerOffset) -> Option<Self> {
        let (shift, scale) = (offset.offset, offset.scale);
        if scale <= 0.0 || !scale.is_finite() || !shift.is_finite() {
            return None;
        }
        let time = |t: f64| t * scale + shift;
        let time_valued = self.data_type.is_time_valued();
        // A knot value: a time code maps as a time, a duration scales as a
        // length of time, and anything else is unchanged.
        let value = |v: f64| match self.data_type {
            SplineDataType::TimeCode => time(v),
            SplineDataType::Duration => v * scale,
            _ => v,
        };
        let slope = |e: Extrapolation| match e {
            Extrapolation::Sloped(s) if !time_valued => Extrapolation::Sloped(s / scale),
            other => other,
        };
        let loop_params = self.loop_params.map(|mut lp| {
            if lp.proto_end > lp.proto_start {
                lp.proto_start = time(lp.proto_start);
                lp.proto_end = time(lp.proto_end);
                if time_valued {
                    lp.value_offset *= scale;
                }
            }
            lp
        });
        let knots = self
            .knots
            .iter()
            .map(|knot| Knot {
                time: time(knot.time),
                pre_tan_width: knot.pre_tan_width * scale,
                post_tan_width: knot.post_tan_width * scale,
                value: value(knot.value),
                pre_value: knot.pre_value.map(value),
                pre_tan_slope: if time_valued {
                    knot.pre_tan_slope
                } else {
                    knot.pre_tan_slope / scale
                },
                post_tan_slope: if time_valued {
                    knot.post_tan_slope
                } else {
                    knot.post_tan_slope / scale
                },
                ..knot.clone()
            })
            .collect();
        Some(Self {
            pre_loop_boundary: self.pre_loop_boundary.map(time),
            post_loop_boundary: self.post_loop_boundary.map(time),
            pre_extrapolation: slope(self.pre_extrapolation),
            post_extrapolation: slope(self.post_extrapolation),
            loop_params,
            knots,
            ..self.clone()
        })
    }

    /// Evaluate the spline at the given time, returning the interpolated value.
    ///
    /// Returns `None` for empty/blocked regions, invalid loops, regressive Bézier
    /// segments, nonfinite queries, or 2^53 or more extrapolation periods.
    /// Use [`Self::evaluate_checked`] for errors.
    ///
    /// Spec: §12.5 (interpolation methods).
    #[must_use]
    pub fn evaluate(&self, time: f64) -> Option<f64> {
        if self.active_inner_loops().ok()? {
            return self.evaluate_inner_loops(time, false, false).ok().flatten();
        }
        if self.knots.is_empty() || !time.is_finite() {
            return None;
        }
        let mapping = self.map_extrapolation(time, false).ok()??;
        self.evaluate_mapped(mapping)
    }

    pub(super) fn evaluate_mapped(&self, mapping: LoopMapping) -> Option<f64> {
        let value = if mapping.held {
            Some(if mapping.pre {
                self.knots[0].pre_value.unwrap_or(self.knots[0].value)
            } else {
                self.knots.last()?.value
            })
        } else if mapping.pre {
            self.pre_value_unlooped(mapping.time)
        } else {
            self.evaluate_unlooped(mapping.time)
        };
        value.map(|v| v + mapping.offset)
    }

    pub(super) fn evaluate_unlooped(&self, time: f64) -> Option<f64> {
        if self.knots.is_empty() {
            return None;
        }
        let first = &self.knots[0];
        let last = &self.knots[self.knots.len() - 1];

        // Before first knot → pre-extrapolation.
        if time < first.time {
            return self.extrapolate_pre(time);
        }

        // After last knot → post-extrapolation.
        if time > last.time {
            return self.extrapolate_post(time);
        }

        // Find the segment containing `time`.
        self.evaluate_inner(time)
    }

    /// Evaluate within the knot range (first.time <= time <= last.time).
    fn evaluate_inner(&self, time: f64) -> Option<f64> {
        // Binary search for the knot at or just before `time`.
        let idx = match self.knots.binary_search_by(|k| {
            k.time
                .partial_cmp(&time)
                .unwrap_or(core::cmp::Ordering::Equal)
        }) {
            Ok(i) => {
                // AOUSD §12.5; Ts evaluation uses the right-hand segment at a
                // knot, including its value block, or post-extrapolation at last.
                if (i + 1 == self.knots.len() && self.post_extrapolation == Extrapolation::Block)
                    || (i + 1 < self.knots.len() && self.knots[i].next_interp == KnotInterp::Block)
                {
                    return None;
                }
                return Some(self.knots[i].value);
            }
            Err(i) => i,
        };

        // `idx` is the insertion point: knots[idx-1].time < time < knots[idx].time.
        if idx == 0 {
            return Some(self.knots[0].value);
        }
        if idx >= self.knots.len() {
            return Some(self.knots[self.knots.len() - 1].value);
        }

        let k0 = &self.knots[idx - 1];
        let k1 = &self.knots[idx];

        match k0.next_interp {
            KnotInterp::Block => None,
            KnotInterp::Held => Some(k0.value),
            KnotInterp::Linear => {
                let alpha = (time - k0.time) / (k1.time - k0.time);
                // Use pre_value of k1 if it's dual-valued.
                let v1 = k1.pre_value.unwrap_or(k1.value);
                Some(k0.value + (v1 - k0.value) * alpha)
            }
            // OpenUSD evaluates every segment with the spline's curve type
            // (`_Interpolate` in `pxr/base/ts/eval.cpp`); a knot's own curve
            // type is deprecated and never read.
            KnotInterp::Curve
                if self.default_curve_type == CurveType::Bezier && queries::regressive(k0, k1) =>
            {
                None
            }
            KnotInterp::Curve => match self.default_curve_type {
                CurveType::Bezier => self.eval_bezier(k0, k1, time),
                CurveType::Hermite => Some(self.eval_hermite(k0, k1, time)),
            },
        }
    }

    /// Evaluate a cubic Bézier segment between two knots.
    ///
    /// The tangent (width, slope) representation is converted to control points:
    /// - `P0 = (t0, v0)`
    /// - `P1 = (t0 + post_width, v0 + post_width * post_slope)`
    /// - `P2 = (t1 - pre_width, v1 - pre_width * pre_slope)`
    /// - `P3 = (t1, v1)`
    ///
    /// We solve for the Bézier parameter `u` such that `B_x(u) = time`
    /// using Newton-Raphson, then evaluate `B_y(u)`.
    fn eval_bezier(&self, k0: &Knot, k1: &Knot, time: f64) -> Option<f64> {
        let t0 = k0.time;
        let t1 = k1.time;
        let v0 = k0.value;
        let v1 = k1.pre_value.unwrap_or(k1.value);

        // Control points in time.
        let tx0 = t0;
        let tx1 = t0 + k0.post_tan_width;
        let tx2 = t1 - k1.pre_tan_width;
        let tx3 = t1;

        // Control points in value.
        let vy0 = v0;
        let vy1 = v0 + k0.post_tan_width * k0.post_tan_slope;
        let vy2 = v1 - k1.pre_tan_width * k1.pre_tan_slope;
        let vy3 = v1;

        // Find parameter u where B_x(u) = time using Newton-Raphson.
        let u = self.solve_bezier_time(tx0, tx1, tx2, tx3, time)?;

        // Evaluate B_y(u).
        Some(cubic_bezier(vy0, vy1, vy2, vy3, u))
    }

    /// Find the Bézier parameter `u` such that the time-axis cubic
    /// `B_x(u) = target` using Newton-Raphson iteration.
    fn solve_bezier_time(
        &self,
        tx0: f64,
        tx1: f64,
        tx2: f64,
        tx3: f64,
        target: f64,
    ) -> Option<f64> {
        // Initial guess: linear proportion.
        let span = tx3 - tx0;
        if span == 0.0 || !span.is_finite() {
            return None;
        }
        // Solve in normalized time so sub-frame intervals and large timeline
        // offsets use the same relative accuracy. AOUSD §12.5 Bézier inversion.
        let (tx1, tx2, target) = (
            (tx1 - tx0) / span,
            (tx2 - tx0) / span,
            (target - tx0) / span,
        );
        let (tx0, tx3) = (0.0, 1.0);
        let mut u = target;
        u = u.clamp(0.0, 1.0);

        // Newton-Raphson iterations.
        const MAX_ITER: usize = 20;
        const TOLERANCE: f64 = 1e-12;

        for _ in 0..MAX_ITER {
            let bx = cubic_bezier(tx0, tx1, tx2, tx3, u);
            let err = bx - target;
            if err.abs() < TOLERANCE {
                return Some(u);
            }

            let dbx = cubic_bezier_deriv(tx0, tx1, tx2, tx3, u);
            if dbx.abs() < f64::EPSILON {
                // Derivative too small — fall back to bisection.
                return Some(bisect_bezier_time(tx0, tx1, tx2, tx3, target));
            }

            u -= err / dbx;
            u = u.clamp(0.0, 1.0);
        }

        // If Newton didn't converge, fall back to bisection.
        Some(bisect_bezier_time(tx0, tx1, tx2, tx3, target))
    }

    /// Evaluate a cubic Hermite segment between two knots.
    ///
    /// Uses standard Hermite basis functions with the knot slopes.
    fn eval_hermite(&self, k0: &Knot, k1: &Knot, time: f64) -> f64 {
        let dt = k1.time - k0.time;
        if dt == 0.0 {
            return k0.value;
        }

        let t = (time - k0.time) / dt;
        let v0 = k0.value;
        let v1 = k1.pre_value.unwrap_or(k1.value);
        let m0 = k0.post_tan_slope * dt;
        let m1 = k1.pre_tan_slope * dt;

        // Hermite basis functions.
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;

        h00 * v0 + h10 * m0 + h01 * v1 + h11 * m1
    }

    /// Pre-extrapolation: evaluate before the first knot.
    fn extrapolate_pre(&self, time: f64) -> Option<f64> {
        let first = &self.knots[0];
        match &self.pre_extrapolation {
            Extrapolation::Block => None,
            Extrapolation::Held => Some(first.pre_value.unwrap_or(first.value)),
            Extrapolation::Linear => {
                let slope = self.linear_extrapolation_slope(true);
                let dt = time - first.time;
                Some(first.pre_value.unwrap_or(first.value) + slope * dt)
            }
            Extrapolation::Sloped(slope) => {
                let dt = time - first.time;
                Some(first.pre_value.unwrap_or(first.value) + slope * dt)
            }
            Extrapolation::LoopRepeat | Extrapolation::LoopReset | Extrapolation::LoopOscillate => {
                None // Mapping is resolved before unlooped evaluation.
            }
        }
    }

    /// Post-extrapolation: evaluate after the last knot.
    fn extrapolate_post(&self, time: f64) -> Option<f64> {
        let last = &self.knots[self.knots.len() - 1];
        match &self.post_extrapolation {
            Extrapolation::Block => None,
            Extrapolation::Held => Some(last.value),
            Extrapolation::Linear => {
                let slope = self.linear_extrapolation_slope(false);
                let dt = time - last.time;
                Some(last.value + slope * dt)
            }
            Extrapolation::Sloped(slope) => {
                let dt = time - last.time;
                Some(last.value + slope * dt)
            }
            Extrapolation::LoopRepeat | Extrapolation::LoopReset | Extrapolation::LoopOscillate => {
                None // Mapping is resolved before unlooped evaluation.
            }
        }
    }

    /// Resolves an extrapolation loop without copying knots or expanding loops.
    /// AOUSD Core §12.5; OpenUSD `ts/eval.cpp::_LoopResolver::_DoExtrap`.
    pub(super) fn map_extrapolation(
        &self,
        time: f64,
        pre: bool,
    ) -> Result<Option<LoopMapping>, SplineQueryError> {
        let Some(first) = self.knots.first() else {
            return Ok(None);
        };
        let last = self.knots.last().expect("nonempty");
        let is_pre = time < first.time || (time == first.time && pre);
        let is_post = time > last.time || (time == last.time && !pre);
        let (mode, boundary) = if is_pre {
            (self.pre_extrapolation, self.pre_loop_boundary)
        } else if is_post {
            (self.post_extrapolation, self.post_loop_boundary)
        } else {
            return Ok(Some(LoopMapping::identity(time, pre)));
        };
        if !matches!(
            mode,
            Extrapolation::LoopRepeat | Extrapolation::LoopReset | Extrapolation::LoopOscillate
        ) {
            return Ok(Some(LoopMapping::identity(time, pre)));
        }
        let boundary_index = match boundary
            .map(|b| self.knots.binary_search_by(|k| k.time.total_cmp(&b)))
            .transpose()
        {
            Ok(index) => index,
            Err(_) => return Ok(None),
        };
        let (start, end) = if is_pre {
            (first, boundary_index.map_or(last, |i| &self.knots[i]))
        } else {
            (boundary_index.map_or(first, |i| &self.knots[i]), last)
        };
        let period = end.time - start.time;
        if period == 0. {
            return Ok(Some(LoopMapping {
                time: if is_pre { first.time } else { last.time },
                pre: is_pre,
                held: true,
                offset: 0.,
                sign: 1.,
            }));
        }
        if period < 0. || !period.is_finite() {
            return Err(SplineQueryError::InvalidSpline);
        }
        let distance = if is_pre {
            first.time - time
        } else {
            time - last.time
        };
        let ratio = distance / period;
        if !ratio.is_finite() || ratio >= 9_007_199_254_740_992. {
            // f64 cannot distinguish adjacent cycles beyond this range.
            return Err(SplineQueryError::UnsupportedLoopRange);
        }
        let rounded = ceil_f64(ratio);
        let boundary = rounded == ratio;
        let short = boundary && ((is_pre && !pre) || (is_post && pre));
        let iterations = if short {
            rounded
        } else if boundary {
            rounded + 1.
        } else {
            rounded
        };
        let hop = if is_pre { iterations } else { -iterations };
        let mut mapped = time + hop * period;
        let mut location_pre = pre;
        let mut sign = 1.;
        let mut offset = 0.;
        if mode == Extrapolation::LoopRepeat {
            let value = |k: &Knot| {
                if is_pre {
                    k.pre_value.unwrap_or(k.value)
                } else {
                    k.value
                }
            };
            offset = -hop * (value(end) - value(start));
        } else if mode == Extrapolation::LoopOscillate && iterations % 2. != 0. {
            mapped = start.time + (end.time - mapped);
            location_pre = !pre;
            sign = -1.;
        }
        Ok(Some(LoopMapping {
            time: mapped.clamp(start.time, end.time),
            pre: location_pre,
            offset,
            sign,
            held: false,
        }))
    }
}

impl fmt::Display for CurveType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bezier => f.write_str("Bezier"),
            Self::Hermite => f.write_str("Hermite"),
        }
    }
}

impl fmt::Display for SplineDataType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unspecified => f.write_str("Unspecified"),
            Self::Double => f.write_str("Double"),
            Self::Float => f.write_str("Float"),
            Self::Half => f.write_str("Half"),
            Self::TimeCode => f.write_str("TimeCode"),
            Self::Duration => f.write_str("Duration"),
        }
    }
}

// ---------------------------------------------------------------------------
// no_std float helpers
// ---------------------------------------------------------------------------

/// Ceiling function for `f64` (`no_std`-compatible).
#[allow(
    clippy::cast_possible_truncation,
    reason = "intentional f64→i64 for integer part extraction"
)]
fn ceil_f64(x: f64) -> f64 {
    let i = x as i64 as f64;
    if x > i { i + 1.0 } else { i }
}

// ---------------------------------------------------------------------------
// Cubic Bézier math
// ---------------------------------------------------------------------------

/// Evaluate a cubic Bézier at parameter `t ∈ [0, 1]`.
fn cubic_bezier(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let mt = 1.0 - t;
    let mt2 = mt * mt;
    let t2 = t * t;
    mt2 * mt * p0 + 3.0 * mt2 * t * p1 + 3.0 * mt * t2 * p2 + t2 * t * p3
}

/// Derivative of a cubic Bézier at parameter `t`.
fn cubic_bezier_deriv(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let mt = 1.0 - t;
    3.0 * mt * mt * (p1 - p0) + 6.0 * mt * t * (p2 - p1) + 3.0 * t * t * (p3 - p2)
}

/// Bisection fallback for finding `u` such that `B_x(u) = target`.
fn bisect_bezier_time(tx0: f64, tx1: f64, tx2: f64, tx3: f64, target: f64) -> f64 {
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    const MAX_ITER: usize = 64;
    const TOLERANCE: f64 = 1e-12;

    for _ in 0..MAX_ITER {
        let mid = (lo + hi) * 0.5;
        let val = cubic_bezier(tx0, tx1, tx2, tx3, mid);
        if (val - target).abs() < TOLERANCE {
            return mid;
        }
        if val < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) * 0.5
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    #[test]
    fn retimed_splines_evaluate_at_mapped_times() {
        let spline = SplineData {
            pre_loop_boundary: None,
            post_loop_boundary: None,

            data_type: SplineDataType::Double,
            default_curve_type: CurveType::Bezier,
            pre_extrapolation: Extrapolation::Sloped(0.5),
            post_extrapolation: Extrapolation::Linear,
            loop_params: None,
            knots: vec![
                Knot {
                    custom_data: Vec::new(),
                    pre_tan_algorithm: TangentAlgorithm::None,
                    post_tan_algorithm: TangentAlgorithm::None,

                    time: 0.0,
                    value: 1.0,
                    pre_value: None,
                    next_interp: KnotInterp::Curve,
                    curve_type: CurveType::Bezier,
                    pre_tan_maya_form: false,
                    post_tan_maya_form: false,
                    pre_tan_width: 1.0,
                    post_tan_width: 2.0,
                    pre_tan_slope: 0.5,
                    post_tan_slope: 1.0,
                },
                Knot {
                    custom_data: Vec::new(),
                    pre_tan_algorithm: TangentAlgorithm::None,
                    post_tan_algorithm: TangentAlgorithm::None,

                    time: 8.0,
                    value: 3.0,
                    pre_value: None,
                    next_interp: KnotInterp::Linear,
                    curve_type: CurveType::Bezier,
                    pre_tan_maya_form: false,
                    post_tan_maya_form: false,
                    pre_tan_width: 2.0,
                    post_tan_width: 0.0,
                    pre_tan_slope: -1.0,
                    post_tan_slope: 0.0,
                },
            ],
        };
        let offset = crate::doc::LayerOffset {
            offset: 4.0,
            scale: 2.0,
        };
        let retimed = spline.retimed(offset).expect("a positive scale");
        assert_eq!(retimed.knots[1].time, 20.0);
        assert_eq!(retimed.knots[0].post_tan_width, 4.0);
        assert_eq!(retimed.knots[0].post_tan_slope, 0.5);
        assert_eq!(retimed.pre_extrapolation, Extrapolation::Sloped(0.25));
        for t in [-4.0, 0.0, 2.5, 4.0, 8.0, 13.0, 20.0, 31.0] {
            let (want, got) = (spline.evaluate(offset.map_time(t)), retimed.evaluate(t));
            let close = match (want, got) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                (a, b) => a == b,
            };
            assert!(close, "at {t}: {want:?} / {got:?}");
        }
        assert_eq!(
            spline.retimed(crate::doc::LayerOffset {
                offset: 0.0,
                scale: -1.0
            }),
            None
        );
    }

    /// Helper to build a simple spline with given knots.
    fn simple_spline(knots: Vec<Knot>) -> SplineData {
        SplineData {
            pre_loop_boundary: None,
            post_loop_boundary: None,

            data_type: SplineDataType::Double,
            default_curve_type: CurveType::Bezier,
            pre_extrapolation: Extrapolation::Held,
            post_extrapolation: Extrapolation::Held,
            loop_params: None,
            knots,
        }
    }

    fn linear_knot(time: f64, value: f64) -> Knot {
        Knot {
            custom_data: Vec::new(),
            pre_tan_algorithm: TangentAlgorithm::None,
            post_tan_algorithm: TangentAlgorithm::None,

            time,
            value,
            pre_value: None,
            next_interp: KnotInterp::Linear,
            curve_type: CurveType::Bezier,
            pre_tan_maya_form: false,
            post_tan_maya_form: false,
            pre_tan_width: 0.0,
            post_tan_width: 0.0,
            pre_tan_slope: 0.0,
            post_tan_slope: 0.0,
        }
    }

    fn held_knot(time: f64, value: f64) -> Knot {
        Knot {
            custom_data: Vec::new(),
            pre_tan_algorithm: TangentAlgorithm::None,
            post_tan_algorithm: TangentAlgorithm::None,

            time,
            value,
            pre_value: None,
            next_interp: KnotInterp::Held,
            curve_type: CurveType::Bezier,
            pre_tan_maya_form: false,
            post_tan_maya_form: false,
            pre_tan_width: 0.0,
            post_tan_width: 0.0,
            pre_tan_slope: 0.0,
            post_tan_slope: 0.0,
        }
    }

    #[test]
    fn empty_spline_returns_none() {
        let s = simple_spline(vec![]);
        assert_eq!(s.evaluate(0.0), None);
    }

    #[test]
    fn single_knot_held() {
        let s = simple_spline(vec![held_knot(5.0, 42.0)]);
        assert_eq!(s.evaluate(5.0), Some(42.0));
        // Before and after: held extrapolation.
        assert_eq!(s.evaluate(0.0), Some(42.0));
        assert_eq!(s.evaluate(10.0), Some(42.0));
    }

    #[test]
    fn exact_knot_values() {
        let s = simple_spline(vec![linear_knot(0.0, 0.0), linear_knot(10.0, 100.0)]);
        assert_eq!(s.evaluate(0.0), Some(0.0));
        assert_eq!(s.evaluate(10.0), Some(100.0));
    }

    #[test]
    fn linear_interpolation_midpoint() {
        let s = simple_spline(vec![linear_knot(0.0, 0.0), linear_knot(10.0, 100.0)]);
        assert_eq!(s.evaluate(5.0), Some(50.0));
    }

    #[test]
    fn linear_interpolation_quarter() {
        let s = simple_spline(vec![linear_knot(0.0, 0.0), linear_knot(10.0, 100.0)]);
        let v = s.evaluate(2.5).unwrap();
        assert!((v - 25.0).abs() < 1e-10);
    }

    #[test]
    fn held_interpolation() {
        let s = simple_spline(vec![held_knot(0.0, 10.0), held_knot(10.0, 20.0)]);
        assert_eq!(s.evaluate(5.0), Some(10.0));
        assert_eq!(s.evaluate(9.999), Some(10.0));
    }

    #[test]
    fn held_extrapolation() {
        let s = simple_spline(vec![linear_knot(5.0, 50.0), linear_knot(15.0, 150.0)]);
        // Before first → held.
        assert_eq!(s.evaluate(0.0), Some(50.0));
        // After last → held.
        assert_eq!(s.evaluate(20.0), Some(150.0));
    }

    #[test]
    fn linear_extrapolation() {
        let mut s = simple_spline(vec![linear_knot(0.0, 0.0), linear_knot(10.0, 100.0)]);
        // Give the first knot a pre-slope of 10 and last knot a post-slope of 10.
        s.knots[0].pre_tan_slope = 10.0;
        s.knots[1].post_tan_slope = 10.0;
        s.pre_extrapolation = Extrapolation::Linear;
        s.post_extrapolation = Extrapolation::Linear;

        let pre = s.evaluate(-5.0).unwrap();
        assert!((pre - (-50.0)).abs() < 1e-10);

        let post = s.evaluate(15.0).unwrap();
        assert!((post - 150.0).abs() < 1e-10);
    }

    #[test]
    fn sloped_extrapolation() {
        let mut s = simple_spline(vec![linear_knot(0.0, 100.0), linear_knot(10.0, 200.0)]);
        s.pre_extrapolation = Extrapolation::Sloped(5.0);
        s.post_extrapolation = Extrapolation::Sloped(-3.0);

        let pre = s.evaluate(-10.0).unwrap();
        assert!((pre - 50.0).abs() < 1e-10); // 100 + 5 * (-10)

        let post = s.evaluate(20.0).unwrap();
        assert!((post - 170.0).abs() < 1e-10); // 200 + (-3) * 10
    }

    #[test]
    fn block_extrapolation() {
        let mut s = simple_spline(vec![linear_knot(0.0, 0.0), linear_knot(10.0, 100.0)]);
        s.pre_extrapolation = Extrapolation::Block;
        s.post_extrapolation = Extrapolation::Block;

        assert_eq!(s.evaluate(-5.0), None);
        assert_eq!(s.evaluate(15.0), None);
        // Inside range should still work.
        assert_eq!(s.evaluate(5.0), Some(50.0));
    }

    #[test]
    fn hermite_straight_line() {
        // Hermite with zero slopes → should still interpolate linearly
        // when slopes are set to match the linear slope.
        let k0 = Knot {
            custom_data: Vec::new(),
            pre_tan_algorithm: TangentAlgorithm::None,
            post_tan_algorithm: TangentAlgorithm::None,

            time: 0.0,
            value: 0.0,
            pre_value: None,
            next_interp: KnotInterp::Curve,
            curve_type: CurveType::Hermite,
            pre_tan_maya_form: false,
            post_tan_maya_form: false,
            pre_tan_width: 0.0,
            post_tan_width: 0.0,
            pre_tan_slope: 1.0,
            post_tan_slope: 1.0,
        };
        let k1 = Knot {
            custom_data: Vec::new(),
            pre_tan_algorithm: TangentAlgorithm::None,
            post_tan_algorithm: TangentAlgorithm::None,

            time: 10.0,
            value: 10.0,
            pre_value: None,
            next_interp: KnotInterp::Held,
            curve_type: CurveType::Hermite,
            pre_tan_maya_form: false,
            post_tan_maya_form: false,
            pre_tan_width: 0.0,
            post_tan_width: 0.0,
            pre_tan_slope: 1.0,
            post_tan_slope: 1.0,
        };
        let s = simple_spline(vec![k0, k1]);
        let v = s.evaluate(5.0).unwrap();
        assert!((v - 5.0).abs() < 1e-10, "hermite linear: got {v}");
    }

    #[test]
    fn bezier_straight_line() {
        // Bézier with tangent widths set to 1/3 of the span and slope=1
        // should produce a straight line y=x.
        let k0 = Knot {
            custom_data: Vec::new(),
            pre_tan_algorithm: TangentAlgorithm::None,
            post_tan_algorithm: TangentAlgorithm::None,

            time: 0.0,
            value: 0.0,
            pre_value: None,
            next_interp: KnotInterp::Curve,
            curve_type: CurveType::Bezier,
            pre_tan_maya_form: false,
            post_tan_maya_form: false,
            pre_tan_width: 10.0 / 3.0,
            post_tan_width: 10.0 / 3.0,
            pre_tan_slope: 1.0,
            post_tan_slope: 1.0,
        };
        let k1 = Knot {
            custom_data: Vec::new(),
            pre_tan_algorithm: TangentAlgorithm::None,
            post_tan_algorithm: TangentAlgorithm::None,

            time: 10.0,
            value: 10.0,
            pre_value: None,
            next_interp: KnotInterp::Held,
            curve_type: CurveType::Bezier,
            pre_tan_maya_form: false,
            post_tan_maya_form: false,
            pre_tan_width: 10.0 / 3.0,
            post_tan_width: 10.0 / 3.0,
            pre_tan_slope: 1.0,
            post_tan_slope: 1.0,
        };
        let s = simple_spline(vec![k0, k1]);
        for i in 0..=10 {
            let t = i as f64;
            let v = s.evaluate(t).unwrap();
            assert!((v - t).abs() < 1e-6, "bezier linear at t={t}: got {v}");
        }
    }

    #[test]
    fn dual_valued_knot() {
        // Knot at t=5 has value=10 (right limit) and pre_value=5 (left limit).
        // Linear segments approaching and leaving should use the appropriate values.
        let s = simple_spline(vec![
            linear_knot(0.0, 0.0),
            Knot {
                custom_data: Vec::new(),
                pre_tan_algorithm: TangentAlgorithm::None,
                post_tan_algorithm: TangentAlgorithm::None,

                time: 5.0,
                value: 10.0,
                pre_value: Some(5.0),
                next_interp: KnotInterp::Linear,
                curve_type: CurveType::Bezier,
                pre_tan_maya_form: false,
                post_tan_maya_form: false,
                pre_tan_width: 0.0,
                post_tan_width: 0.0,
                pre_tan_slope: 0.0,
                post_tan_slope: 0.0,
            },
            linear_knot(10.0, 20.0),
        ]);

        // At t=5, the knot value is 10 (approaching from right / at the knot).
        assert_eq!(s.evaluate(5.0), Some(10.0));

        // Approaching t=5 from the left: linear from (0,0) to (5, pre_value=5).
        let v = s.evaluate(2.5).unwrap();
        assert!((v - 2.5).abs() < 1e-10, "pre-value approach: got {v}");

        // Leaving t=5: linear from (5, 10) to (10, pre_value_of_10=20).
        let v = s.evaluate(7.5).unwrap();
        assert!((v - 15.0).abs() < 1e-10, "post-value approach: got {v}");
    }

    #[test]
    fn multiple_segments() {
        let s = simple_spline(vec![
            linear_knot(0.0, 0.0),
            linear_knot(10.0, 100.0),
            linear_knot(20.0, 50.0),
        ]);
        // First segment.
        assert_eq!(s.evaluate(5.0), Some(50.0));
        // Second segment.
        let v = s.evaluate(15.0).unwrap();
        assert!((v - 75.0).abs() < 1e-10);
    }
}

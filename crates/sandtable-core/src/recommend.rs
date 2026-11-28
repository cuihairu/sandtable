//! Balance recommendation (doc ch. 15): produces "recommended intervals"
//! from Sweep + constraint verdicts + sensitivity. No automatic optimization.
//!
//! The MVP covers single parameter axes only (doc ch. 15 red line): for the
//! swept axis it takes the feasible segment of each hard constraint
//! (per-grid-point verdicts + linear interpolation at segment ends), then
//! intersects all hard-constraint feasible segments. Interval endpoints are
//! flagged as interpolated or not — a continuous interval like "96~101"
//! cannot be read straight off grid points. A joint multi-parameter feasible
//! region needs a surrogate model or optimizer and belongs to a later phase.
//!
//! Confidence is a criterion, not an adjective (doc ch. 15):
//! - High: a feasible interval exists, no BORDERLINE on the axis, and every
//!   hard metric's elasticity is significant;
//! - Medium: feasible, but some constraint is BORDERLINE or endpoint
//!   elasticity is not significant;
//! - Low: no feasible point or empty intersection.

use serde::Serialize;

use crate::config::SimConfig;
use crate::registry::read_numeric;
use crate::sensitivity::{baseline_slice, oat_elasticity, stat_at, DEFAULT_DELTA};
use crate::sweep::{judge, CandidateResult, ConstraintVerdict, SweepSpec, Target, TargetKind};

/// Confidence criterion (doc ch. 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Confidence::High => "High",
            Confidence::Medium => "Medium",
            Confidence::Low => "Low",
        }
    }
}

/// Single-axis recommendation result. Interval endpoints are traceable:
/// [`Recommendation::interpolated`] flags whether each endpoint was
/// interpolated, and the reasons list the grid-point pairs behind them.
#[derive(Debug, Clone, Serialize)]
pub struct Recommendation {
    /// Recommended parameter axis (registry path)
    pub param: String,
    /// Baseline value (current config reading)
    pub baseline: f64,
    /// Feasible interval (endpoints may be interpolated); None = some hard
    /// constraint has no feasible point or the intersection is empty
    pub interval: Option<(f64, f64)>,
    /// Whether [lower endpoint, upper endpoint] was interpolated (false when
    /// a grid point lands exactly on the boundary / at the axis edge)
    pub interpolated: [bool; 2],
    pub confidence: Confidence,
    /// Human-readable reasons (endpoint ↔ grid-point correspondence included)
    pub reasons: Vec<String>,
}

/// One constraint's feasible segment: a continuous run of pass points on the
/// axis, taking the run closest to the baseline.
#[derive(Debug, Clone)]
struct Segment {
    /// No feasible point
    empty: bool,
    lo: f64,
    hi: f64,
    interpolated: [bool; 2],
    /// Number of BORDERLINE grid points on the axis (input to the confidence
    /// criterion)
    borderline: usize,
}

/// Interpolated recommendation for sweep axis `axis` (doc ch. 15). Soft
/// targets do not join the feasible region; they are only noted in reasons.
pub fn recommend_axis(
    spec: &SweepSpec,
    base: &SimConfig,
    results: &[CandidateResult],
    axis: usize,
) -> Recommendation {
    let path = &spec.parameters[axis].path;
    let baseline = read_numeric(base, path).unwrap_or(f64::NAN);
    let mut reasons = Vec::new();
    let hard: Vec<&Target> = spec
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Hard)
        .collect();
    let soft_n = spec.targets.len() - hard.len();
    if soft_n > 0 {
        reasons.push(format!(
            "{soft_n} 条 soft 目标不参与可行域(加权排序属后续阶段)"
        ));
    }
    let none = |reasons: Vec<String>| Recommendation {
        param: path.clone(),
        baseline,
        interval: None,
        interpolated: [false, false],
        confidence: Confidence::Low,
        reasons,
    };

    if hard.is_empty() {
        return none(reasons);
    }
    let axis_vals = baseline_slice(spec, base, results, axis);
    if axis_vals.is_empty() {
        reasons.push("轴上没有基线切片候选(其他维不在基线值上)".into());
        return none(reasons);
    }

    // Feasible segment of each hard constraint
    let mut segments = Vec::new();
    for t in &hard {
        let seg = feasible_segment(spec, base, results, axis, t, &axis_vals, baseline);
        let bounds = match (t.min, t.max) {
            (Some(min), Some(max)) => format!("[{min}, {max}]"),
            (Some(min), None) => format!("≥ {min}"),
            (None, Some(max)) => format!("≤ {max}"),
            (None, None) => "无界".into(),
        };
        if seg.empty {
            reasons.push(format!(
                "「{}」目标 {}:轴范围内无可行点(CI 均不完全在界内)",
                t.metric.name(),
                bounds
            ));
        } else {
            let end = |b: bool| if b { "插值所得" } else { "格点" };
            reasons.push(format!(
                "「{}」目标 {}:可行段 [{:.6}, {:.6}](下端{},上端{})",
                t.metric.name(),
                bounds,
                seg.lo,
                seg.hi,
                end(seg.interpolated[0]),
                end(seg.interpolated[1])
            ));
        }
        if seg.borderline > 0 {
            reasons.push(format!(
                "「{}」在 {borderline} 个格点上 BORDERLINE(CI 与边界相交,建议加 replicates 收窄)",
                t.metric.name(),
                borderline = seg.borderline
            ));
        }
        segments.push(seg);
    }

    // Intersect the hard constraints' feasible segments
    let mut interval = Some((f64::NEG_INFINITY, f64::INFINITY));
    let mut interpolated = [false, false];
    for seg in &segments {
        if seg.empty {
            interval = None;
            break;
        }
        let (ilo, ihi) = interval.unwrap();
        let (nlo, nhi) = (ilo.max(seg.lo), ihi.min(seg.hi));
        // Track which segment provided each endpoint; interpolation flags follow
        if seg.lo >= ilo {
            interpolated[0] = seg.interpolated[0];
        }
        if seg.hi <= ihi {
            interpolated[1] = seg.interpolated[1];
        }
        interval = Some((nlo, nhi));
    }
    if let Some((lo, hi)) = interval {
        if lo > hi {
            reasons.push(format!(
                "各约束可行段交集为空(下界最大 {:.6} > 上界最小 {:.6})",
                lo, hi
            ));
            interval = None;
        }
    }
    let interval = match interval {
        Some((lo, hi)) if hi >= lo => Some((lo, hi)),
        _ => {
            return none(reasons);
        }
    };

    // Confidence criterion (doc ch. 15)
    let any_borderline = segments.iter().any(|s| s.borderline > 0);
    let elas = oat_elasticity(spec, base, results, DEFAULT_DELTA);
    let mut support_missing: Vec<&str> = Vec::new();
    for t in &hard {
        let ok = elas.iter().any(|e| {
            e.param == **path_for(t, spec, axis)
                && e.metric == t.metric
                && e.is_usable()
                && e.significant
        });
        if !ok {
            support_missing.push(t.metric.name());
        }
    }
    let confidence = if !any_borderline && support_missing.is_empty() {
        Confidence::High
    } else {
        if !support_missing.is_empty() {
            reasons.push(format!(
                "弹性不显著或缺失:{}(区间端点支撑不足)",
                support_missing.join("、")
            ));
        }
        Confidence::Medium
    };

    Recommendation {
        param: path.clone(),
        baseline,
        interval,
        interpolated,
        confidence,
        reasons,
    }
}

/// Which sweep axis the elasticity of this constraint's target metric should
/// come from (currently always the axis being recommended).
fn path_for<'a>(_t: &Target, spec: &'a SweepSpec, axis: usize) -> &'a String {
    &spec.parameters[axis].path
}

/// Feasible segment of a single constraint: the pass run on the axis closest
/// to the baseline; segment ends are linearly interpolated between adjacent
/// pass / non-pass grid points (the interpolated object is the statistic
/// series on the out-of-bounds side).
fn feasible_segment(
    spec: &SweepSpec,
    base: &SimConfig,
    results: &[CandidateResult],
    axis: usize,
    t: &Target,
    axis_vals: &[f64],
    baseline: f64,
) -> Segment {
    let judged: Vec<Option<ConstraintVerdict>> = axis_vals
        .iter()
        .map(|v| stat_at(spec, base, results, axis, *v, t.metric).map(|s| judge(t, s)))
        .collect();
    let borderline = judged
        .iter()
        .filter(|v| **v == Some(ConstraintVerdict::Borderline))
        .count();
    let empty = Segment {
        empty: true,
        lo: f64::NAN,
        hi: f64::NAN,
        interpolated: [false, false],
        borderline,
    };
    // Anchor: the pass grid point closest to the baseline
    let Some(anchor) = judged
        .iter()
        .enumerate()
        .filter(|(_, v)| **v == Some(ConstraintVerdict::Pass))
        .min_by(|(i, _a), (j, _b)| {
            axis_vals[*i]
                .abs_sub_to(baseline)
                .total_cmp(&axis_vals[*j].abs_sub_to(baseline))
                .then(i.cmp(j))
        })
        .map(|(i, _)| i)
    else {
        return empty;
    };
    // Expand both ways to the ends of the pass run
    let mut l = anchor;
    while l > 0 && judged[l - 1] == Some(ConstraintVerdict::Pass) {
        l -= 1;
    }
    let mut r = anchor;
    while r + 1 < judged.len() && judged[r + 1] == Some(ConstraintVerdict::Pass) {
        r += 1;
    }
    // Lower endpoint: interpolate the boundary crossing of the out-of-bounds
    // side statistic between the grid point left of the run and the one inside
    let lo = if l == 0 {
        (axis_vals[0], false)
    } else {
        (
            crossing(
                &CrossingCtx {
                    spec,
                    base,
                    results,
                    axis,
                    t,
                },
                axis_vals[l - 1],
                axis_vals[l],
                t.min.map(|m| (Side::Lo, m)),
            ),
            true,
        )
    };
    let hi = if r + 1 == judged.len() {
        (axis_vals[axis_vals.len() - 1], false)
    } else {
        (
            crossing(
                &CrossingCtx {
                    spec,
                    base,
                    results,
                    axis,
                    t,
                },
                axis_vals[r + 1],
                axis_vals[r],
                t.max.map(|m| (Side::Hi, m)),
            ),
            true,
        )
    };
    Segment {
        empty: false,
        lo: lo.0,
        hi: hi.0,
        interpolated: [lo.1, hi.1],
        borderline,
    }
}

#[derive(Clone, Copy)]
enum Side {
    /// ci95_lo crossing target.min
    Lo,
    /// ci95_hi crossing target.max
    Hi,
}

/// Context for interpolation crossings (sweep / base config / results /
/// axis / target).
struct CrossingCtx<'a> {
    spec: &'a SweepSpec,
    base: &'a SimConfig,
    results: &'a [CandidateResult],
    axis: usize,
    t: &'a Target,
}

/// Between grid points p_out (infeasible side) and p_in (feasible side),
/// linearly interpolate where the statistic series (ci95_lo or ci95_hi)
/// crosses the boundary value. On a degenerate line (equal statistics at
/// both ends) fall back to the feasible-side grid point (flagged as not
/// interpolated).
fn crossing(ctx: &CrossingCtx, p_out: f64, p_in: f64, probe: Option<(Side, f64)>) -> f64 {
    let Some((side, bound)) = probe else {
        // One-sided unbounded bound: end at the grid point (any infeasibility
        // on this side can only come from the other side; MVP takes the grid point)
        return p_in;
    };
    let get = |p: f64| {
        stat_at(ctx.spec, ctx.base, ctx.results, ctx.axis, p, ctx.t.metric)
            .map(|s| match side {
                Side::Lo => s.ci95_lo,
                Side::Hi => s.ci95_hi,
            })
            .unwrap_or(f64::NAN)
    };
    let v_out = get(p_out);
    let v_in = get(p_in);
    if !v_out.is_finite() || !v_in.is_finite() || (v_out - v_in).abs() < 1e-15 {
        return p_in;
    }
    let frac = (bound - v_out) / (v_in - v_out);
    // Clamp between the grid points (numerical noise guard)
    let frac = frac.clamp(0.0, 1.0);
    p_out + frac * (p_in - p_out)
}

trait AbsSubTo {
    fn abs_sub_to(self, t: f64) -> f64;
}

impl AbsSubTo for f64 {
    fn abs_sub_to(self, t: f64) -> f64 {
        (self - t).abs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experiment::{MetricKey, SampleStats};
    use crate::sweep::{CandidateStatus, ParamRange, SweepMode};
    use std::collections::BTreeMap;

    /// Axis 90..110 step 5; win_rate mean = 0.45 + 0.005·(p − 90),
    /// CI half-width 1e-4. Baseline 100.
    fn setup() -> (SweepSpec, SimConfig, Vec<CandidateResult>) {
        let spec = SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![ParamRange {
                path: "model.warrior.attack".into(),
                min: 90.0,
                max: 110.0,
                step: 5.0,
            }],
            replicates: 4,
            samples: 0,
            targets: vec![],
        };
        let base = SimConfig::default();
        let results: Vec<CandidateResult> = [90.0, 95.0, 100.0, 105.0, 110.0]
            .iter()
            .map(|p| {
                let mean = 0.45 + 0.005 * (p - 90.0);
                let mut m = BTreeMap::new();
                m.insert("model.warrior.attack".to_string(), *p);
                CandidateResult {
                    values: m,
                    status: CandidateStatus::Ok,
                    metric_stats: vec![(
                        MetricKey::WinRate,
                        SampleStats {
                            n: 4,
                            mean,
                            sd: 1e-4,
                            ci95_lo: mean - 1e-4,
                            ci95_hi: mean + 1e-4,
                        },
                    )],
                    target_outcomes: vec![],
                }
            })
            .collect();
        (spec, base, results)
    }

    fn target(min: f64, max: f64) -> Target {
        Target {
            metric: MetricKey::WinRate,
            min: Some(min),
            max: Some(max),
            kind: TargetKind::Hard,
        }
    }

    /// Linear feasible segment interpolation: target [0.46, 0.54] → interval
    /// (92.02, 107.98), both endpoints interpolated, elasticity significant
    /// and no BORDERLINE → High.
    #[test]
    fn recommend_linear_endpoints_high_confidence() {
        let (mut spec, base, results) = setup();
        spec.targets = vec![target(0.46, 0.54)];
        let rec = recommend_axis(&spec, &base, &results, 0);
        assert_eq!(rec.confidence, Confidence::High, "{:?}", rec.reasons);
        let (lo, hi) = rec.interval.expect("应有可行区间");
        assert!((lo - 92.02).abs() < 1e-6, "lo = {lo}");
        assert!((hi - 107.98).abs() < 1e-6, "hi = {hi}");
        assert_eq!(rec.interpolated, [true, true]);
        assert!((rec.baseline - 100.0).abs() < 1e-12);
        // Endpoints are traceable: the reasons carry the interpolation flags
        assert!(rec
            .reasons
            .iter()
            .any(|r| r.contains("插值所得") && r.contains("可行段")));
    }

    /// No feasible point → interval None + Low.
    #[test]
    fn recommend_no_feasible_low_confidence() {
        let (mut spec, base, results) = setup();
        spec.targets = vec![target(0.9, 1.0)];
        let rec = recommend_axis(&spec, &base, &results, 0);
        assert!(rec.interval.is_none());
        assert_eq!(rec.confidence, Confidence::Low);
        assert!(rec.reasons.iter().any(|r| r.contains("无可行点")));
    }

    /// BORDERLINE grid points present → Medium (interval still feasible).
    #[test]
    fn recommend_borderline_medium_confidence() {
        let (mut spec, base, results) = setup();
        // min = 0.47505: grid point 95's CI [0.4749, 0.4751] intersects the
        // lower bound → BORDERLINE
        spec.targets = vec![target(0.47505, 0.6)];
        let rec = recommend_axis(&spec, &base, &results, 0);
        let (lo, hi) = rec.interval.expect("100/105/110 应可行");
        assert!((lo - 95.03).abs() < 1e-6, "lo = {lo}");
        assert!((hi - 110.0).abs() < 1e-12, "hi = {hi}(轴边缘,格点)");
        assert_eq!(rec.interpolated, [true, false]);
        assert_eq!(rec.confidence, Confidence::Medium, "{:?}", rec.reasons);
        assert!(rec.reasons.iter().any(|r| r.contains("BORDERLINE")));
    }

    /// Soft targets do not join the feasible region (even when infeasible
    /// everywhere).
    #[test]
    fn recommend_soft_constraints_excluded() {
        let (mut spec, base, results) = setup();
        let mut soft = target(0.9, 1.0);
        soft.kind = TargetKind::Soft;
        spec.targets = vec![target(0.46, 0.54), soft];
        let rec = recommend_axis(&spec, &base, &results, 0);
        assert!(rec.interval.is_some());
        assert!(rec.reasons.iter().any(|r| r.contains("soft")));
    }

    /// Two hard constraints with disjoint feasible segments → empty
    /// intersection → Low.
    #[test]
    fn recommend_empty_intersection_low_confidence() {
        let (mut spec, base, results) = setup();
        // t1 feasible segment ≈ [90, 95.98], t2 feasible segment ≈ [104.02, 110]
        spec.targets = vec![target(0.0, 0.48), target(0.52, 1.0)];
        let rec = recommend_axis(&spec, &base, &results, 0);
        assert!(rec.interval.is_none());
        assert_eq!(rec.confidence, Confidence::Low);
        assert!(rec.reasons.iter().any(|r| r.contains("交集为空")));
    }

    /// One-sided constraint (max side) interpolation: target [no lower bound,
    /// 0.48] → upper end interpolated, lower end at the axis edge.
    #[test]
    fn recommend_one_sided_constraints_mixed() {
        let (mut spec, base, results) = setup();
        spec.targets = vec![Target {
            metric: MetricKey::WinRate,
            min: None,
            max: Some(0.48),
            kind: TargetKind::Hard,
        }];
        let rec = recommend_axis(&spec, &base, &results, 0);
        let (lo, hi) = rec.interval.expect("应有可行区间");
        assert!((lo - 90.0).abs() < 1e-12, "lo = {lo}(轴边缘)");
        // ci95_hi crosses 0.48: 0.4751 (at 95) → 0.5001 (at 100), p* = 95.98
        assert!((hi - 95.98).abs() < 1e-6, "hi = {hi}");
        assert_eq!(rec.interpolated, [false, true]);
    }
}

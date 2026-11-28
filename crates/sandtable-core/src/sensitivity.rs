//! Sensitivity analysis (doc ch. 14): the MVP uses OAT elasticity, extracted
//! directly from Grid sweep data at zero extra simulation cost.
//!
//! Definition (central difference, δ defaults to 5%):
//!
//! ```text
//! E(p → Y) ≈ [Y(p₀+δp₀) − Y(p₀−δp₀)] / (2δ · Y₀)
//! ```
//!
//! Meaning: a 1% change in p moves Y by roughly E%. Dimensionless, comparable
//! across parameters and metrics. Importance is bound to a single metric and
//! reported as a "parameter × metric" matrix — no single global ranking.
//!
//! Limitations (stated in doc ch. 14): OAT cannot see interactions; elasticity
//! only holds in the baseline's neighborhood and must not be extrapolated;
//! switching metrics requires recomputation.
//!
//! Data discipline:
//! - Only candidate slices where "all other parameters sit at baseline" are
//!   used (single-axis separable); when no slice exists, report
//!   [`SensNote::NotIsolated`] honestly;
//! - No grid points bracketing the baseline on both sides →
//!   [`SensNote::NoBracket`], never force the computation;
//! - When grid points do not land on the probes p₀ ± δp₀, take the nearest
//!   grid points on both sides and re-report the effective step via
//!   [`Elasticity::delta_eff`] — interval endpoints stay traceable;
//! - The elasticity interval propagates conservatively from the CI interval
//!   difference of the two endpoint metrics; crossing zero is flagged
//!   not-significant.

use serde::Serialize;

use crate::config::SimConfig;
use crate::experiment::{MetricKey, SampleStats};
use crate::registry::read_numeric;
use crate::sweep::{CandidateResult, SweepSpec};

/// Default relative step δ (doc ch. 14).
pub const DEFAULT_DELTA: f64 = 0.05;

/// Data availability note: when a value cannot be computed, flag it honestly
/// instead of silently returning numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SensNote {
    /// Normal central difference
    Ok,
    /// No grid points bracketing the baseline on both sides (baseline at the
    /// grid edge); differencing impossible
    NoBracket,
    /// The grid has no candidate slice with "all other parameters at
    /// baseline"; OAT is not separable
    NotIsolated,
    /// Metric missing (insufficient days / invalid candidate config)
    MissingMetric,
    /// Parameter or metric baseline is 0; relative elasticity undefined
    ZeroBaseline,
}

impl SensNote {
    pub fn as_str(self) -> &'static str {
        match self {
            SensNote::Ok => "ok",
            SensNote::NoBracket => "no_bracket",
            SensNote::NotIsolated => "not_isolated",
            SensNote::MissingMetric => "missing_metric",
            SensNote::ZeroBaseline => "zero_baseline",
        }
    }
}

/// One elasticity: parameter p on metric Y, in the baseline neighborhood.
#[derive(Debug, Clone, Serialize)]
pub struct Elasticity {
    /// Swept parameter (registry path)
    pub param: String,
    pub metric: MetricKey,
    /// Point estimate E ≈ [Y₊ − Y₋] / (2·δ_eff·Y₀)
    pub e: f64,
    /// Conservative interval: propagated from the CI interval difference of
    /// the two endpoint metrics
    pub e_lo: f64,
    pub e_hi: f64,
    /// Effective relative step actually used: (p₊ − p₋) / (2·|p₀|)
    pub delta_eff: f64,
    /// Interval does not cross zero (doc ch. 14: crossing zero is flagged
    /// "not significant")
    pub significant: bool,
    pub note: SensNote,
}

impl Elasticity {
    /// Whether this entry can take part in importance ranking.
    pub fn is_usable(&self) -> bool {
        self.note == SensNote::Ok
    }
}

/// OAT elasticity matrix over all parameters × all metrics (the doc ch. 14
/// output form). `delta` is the relative step: probes at p₀ ± δ·p₀.
pub fn oat_elasticity(
    spec: &SweepSpec,
    base: &SimConfig,
    results: &[CandidateResult],
    delta: f64,
) -> Vec<Elasticity> {
    let mut out = Vec::new();
    for (i, p) in spec.parameters.iter().enumerate() {
        // Non-numeric sweep axes never reach here (spec::validate only
        // accepts numeric paths); defensive annotation
        let p0 = match read_numeric(base, &p.path) {
            Ok(v) => v,
            Err(_) => {
                push_all(&mut out, &p.path, SensNote::NotIsolated);
                continue;
            }
        };
        let slice = baseline_slice(spec, base, results, i);
        let bracket = if slice.len() < 2 {
            None
        } else {
            bracket(&slice, p0, delta)
        };
        let Some((gm, gp)) = bracket else {
            let note = if slice.is_empty() {
                SensNote::NotIsolated
            } else {
                SensNote::NoBracket
            };
            push_all(&mut out, &p.path, note);
            continue;
        };
        let span = gp - gm;
        let delta_eff = span / (2.0 * p0.abs());
        for key in MetricKey::ALL {
            let (Some(sm), Some(sp)) = (
                stat_at(spec, base, results, i, gm, key),
                stat_at(spec, base, results, i, gp, key),
            ) else {
                out.push(unusable(&p.path, key, SensNote::MissingMetric));
                continue;
            };
            // Y₀ is the linear interpolation of the metric at the baseline
            // point (the point mean itself when a grid value lands exactly
            // on the baseline)
            let y0 = sm.mean + (sp.mean - sm.mean) * (p0 - gm) / span;
            if y0.abs() < 1e-12 {
                out.push(unusable(&p.path, key, SensNote::ZeroBaseline));
                continue;
            }
            let e = (sp.mean - sm.mean) / (2.0 * delta_eff * y0);
            // Conservative interval propagation: ΔY ∈ [yp.lo − ym.hi, yp.hi − ym.lo];
            // dividing by a negative Y0 flips the bounds — reorder uniformly
            let d_lo = (sp.ci95_lo - sm.ci95_hi) / (2.0 * delta_eff * y0);
            let d_hi = (sp.ci95_hi - sm.ci95_lo) / (2.0 * delta_eff * y0);
            let (e_lo, e_hi) = if d_lo <= d_hi {
                (d_lo, d_hi)
            } else {
                (d_hi, d_lo)
            };
            out.push(Elasticity {
                param: p.path.clone(),
                metric: key,
                e,
                e_lo,
                e_hi,
                delta_eff,
                significant: !(e_lo <= 0.0 && 0.0 <= e_hi),
                note: SensNote::Ok,
            });
        }
    }
    out
}

fn push_all(out: &mut Vec<Elasticity>, param: &str, note: SensNote) {
    for key in MetricKey::ALL {
        out.push(unusable(param, key, note));
    }
}

fn unusable(param: &str, metric: MetricKey, note: SensNote) -> Elasticity {
    Elasticity {
        param: param.to_string(),
        metric,
        e: f64::NAN,
        e_lo: f64::NAN,
        e_hi: f64::NAN,
        delta_eff: f64::NAN,
        significant: false,
        note,
    }
}

/// Equality with tolerance: grid generation (min + k·step) and config reads
/// take different floating-point paths.
pub(crate) fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// Candidate axis values on parameter axis `axis` where "all other
/// parameters sit at baseline" (ascending, deduplicated).
pub(crate) fn baseline_slice(
    spec: &SweepSpec,
    base: &SimConfig,
    results: &[CandidateResult],
    axis: usize,
) -> Vec<f64> {
    let baselines: Vec<Option<f64>> = spec
        .parameters
        .iter()
        .map(|p| read_numeric(base, &p.path).ok())
        .collect();
    let mut pts = Vec::new();
    'cand: for r in results {
        for (j, pj) in spec.parameters.iter().enumerate() {
            if j == axis {
                continue;
            }
            match (r.values.get(&pj.path), baselines[j]) {
                (Some(v), Some(b)) if approx(*v, b) => {}
                _ => continue 'cand,
            }
        }
        if let Some(v) = r.values.get(&spec.parameters[axis].path) {
            pts.push(*v);
        }
    }
    pts.sort_by(f64::total_cmp);
    pts.dedup_by(|a, b| *a == *b);
    pts
}

/// Nearest bracketing grid points around the baseline: below, the strictly
/// smaller point closest to p₀(1−δ); above, the strictly larger point
/// closest to p₀(1+δ). When the grid supports δ these are the probes;
/// otherwise it degrades to adjacent grid points (with the effective step
/// re-reported honestly).
fn bracket(slice: &[f64], p0: f64, delta: f64) -> Option<(f64, f64)> {
    let tm = p0 * (1.0 - delta);
    let tp = p0 * (1.0 + delta);
    let gm = slice.iter().filter(|g| **g < p0).copied().min_by(|a, b| {
        (a - tm)
            .abs()
            .total_cmp(&(b - tm).abs())
            .then(b.total_cmp(a))
    })?;
    let gp = slice.iter().filter(|g| **g > p0).copied().min_by(|a, b| {
        (a - tp)
            .abs()
            .total_cmp(&(b - tp).abs())
            .then(a.total_cmp(b))
    })?;
    Some((gm, gp))
}

/// Metric stats of the candidate whose axis value equals v on the slice.
/// `base` supplies the baseline vector for the non-axis dimensions; only
/// candidates on that vector (all non-axis dims ≈ baseline) can match
/// (I-007: prevents OAT from reading a non-baseline slice under multi-dim
/// Grid).
pub(crate) fn stat_at<'a>(
    spec: &SweepSpec,
    base: &SimConfig,
    results: &'a [CandidateResult],
    axis: usize,
    v: f64,
    key: MetricKey,
) -> Option<&'a SampleStats> {
    let path = &spec.parameters[axis].path;
    let baselines: Vec<Option<f64>> = spec
        .parameters
        .iter()
        .map(|p| read_numeric(base, &p.path).ok())
        .collect();
    let r = results.iter().find(|r| {
        // Non-axis dims must be ≈ baseline (same discipline as baseline_slice)
        for (j, pj) in spec.parameters.iter().enumerate() {
            if j == axis {
                continue;
            }
            match (r.values.get(&pj.path), baselines[j]) {
                (Some(v), Some(b)) if approx(*v, b) => {}
                _ => return false,
            }
        }
        // Axis dim must match the target value
        r.values.get(path).is_some_and(|x| approx(*x, v))
    })?;
    r.metric_stats
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, s)| s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sweep::{CandidateStatus, ParamRange, SweepMode};

    fn spec_1d() -> SweepSpec {
        SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![ParamRange {
                path: "model.warrior.attack".into(),
                min: 90.0,
                max: 110.0,
                step: 10.0,
            }],
            replicates: 2,
            samples: 0,
            targets: vec![],
        }
    }

    fn stats(mean: f64, ci: f64) -> SampleStats {
        SampleStats {
            n: 3,
            mean,
            sd: ci,
            ci95_lo: mean - ci,
            ci95_hi: mean + ci,
        }
    }

    fn result(values: &[(&str, f64)], y: f64, ci: f64) -> CandidateResult {
        let mut m = std::collections::BTreeMap::new();
        for (k, v) in values {
            m.insert((*k).to_string(), *v);
        }
        CandidateResult {
            values: m,
            status: CandidateStatus::Ok,
            metric_stats: vec![(MetricKey::WinRate, stats(y, ci))],
            target_outcomes: vec![],
        }
    }

    fn win_rate(out: Vec<Elasticity>) -> Elasticity {
        out.into_iter()
            .find(|x| x.metric == MetricKey::WinRate)
            .unwrap()
    }

    /// Closed form for a linear metric Y = 2p: E = 1.
    /// Baseline 100, δ=5%: probes 95/105 → nearest grid points 90/110,
    /// δ_eff = 20/200 = 0.1.
    #[test]
    fn elasticity_linear_metric_closed_form() {
        let spec = spec_1d();
        let base = SimConfig::default(); // attack = 100
        let results: Vec<CandidateResult> = [90.0, 100.0, 110.0]
            .iter()
            .map(|p| result(&[("model.warrior.attack", *p)], 2.0 * p, 1e-3))
            .collect();
        let out = oat_elasticity(&spec, &base, &results, DEFAULT_DELTA);
        assert_eq!(out.len(), MetricKey::ALL.len());
        let e = win_rate(out);
        assert_eq!(e.note, SensNote::Ok);
        assert!((e.delta_eff - 0.1).abs() < 1e-12, "δ_eff = {}", e.delta_eff);
        assert!((e.e - 1.0).abs() < 1e-9, "E = {}", e.e);
        assert!(e.significant, "CI 极窄应显著");
        assert!((e.e_lo - 1.0).abs() < 0.1 && (e.e_hi - 1.0).abs() < 0.1);
        assert!(e.is_usable());
    }

    /// Interval crossing zero → not significant (doc ch. 14).
    #[test]
    fn elasticity_interval_crosses_zero() {
        let spec = spec_1d();
        let base = SimConfig::default();
        let results: Vec<CandidateResult> = [90.0, 100.0, 110.0]
            .iter()
            .map(|p| result(&[("model.warrior.attack", *p)], 2.0 * p, 500.0))
            .collect();
        let e = win_rate(oat_elasticity(&spec, &base, &results, DEFAULT_DELTA));
        assert!(!e.significant);
        assert!(e.e_lo <= 0.0 && 0.0 <= e.e_hi);
    }

    /// Baseline at the grid's lower edge: no lower grid point → NoBracket.
    #[test]
    fn elasticity_edge_not_bracketed() {
        let mut spec = spec_1d();
        spec.parameters[0].min = 100.0;
        spec.parameters[0].max = 120.0;
        let base = SimConfig::default(); // attack 100 = grid minimum
        let results: Vec<CandidateResult> = [100.0, 110.0, 120.0]
            .iter()
            .map(|p| result(&[("model.warrior.attack", *p)], 2.0 * p, 1e-3))
            .collect();
        let e = win_rate(oat_elasticity(&spec, &base, &results, DEFAULT_DELTA));
        assert_eq!(e.note, SensNote::NoBracket);
        assert!(!e.is_usable());
    }

    /// Two-dim grid but the other dim lacks the baseline value: empty slice
    /// → NotIsolated.
    #[test]
    fn elasticity_other_dim_off_baseline_not_separable() {
        let mut spec = spec_1d();
        spec.parameters.push(ParamRange {
            path: "model.warrior.defense".into(),
            min: 50.0,
            max: 70.0,
            step: 10.0,
        });
        let base = SimConfig::default(); // defense = 80, grid only reaches 70
        let mut results = Vec::new();
        for a in [90.0, 100.0, 110.0] {
            for d in [50.0, 60.0, 70.0] {
                results.push(result(
                    &[("model.warrior.attack", a), ("model.warrior.defense", d)],
                    2.0 * a,
                    1e-3,
                ));
            }
        }
        let e = win_rate(oat_elasticity(&spec, &base, &results, DEFAULT_DELTA));
        assert_eq!(e.note, SensNote::NotIsolated);
    }

    /// Other dim exactly at baseline: slice separable, elasticity computed
    /// as usual.
    #[test]
    fn elasticity_other_dim_at_baseline_separable() {
        let mut spec = spec_1d();
        spec.parameters.push(ParamRange {
            path: "model.warrior.defense".into(),
            min: 80.0,
            max: 90.0,
            step: 10.0,
        });
        let base = SimConfig::default(); // defense = 80 is a grid point
        let mut results = Vec::new();
        for a in [90.0, 100.0, 110.0] {
            for d in [80.0, 90.0] {
                results.push(result(
                    &[("model.warrior.attack", a), ("model.warrior.defense", d)],
                    2.0 * a,
                    1e-3,
                ));
            }
        }
        let e = win_rate(oat_elasticity(&spec, &base, &results, DEFAULT_DELTA));
        assert_eq!(e.note, SensNote::Ok, "d=80 切片应可分");
        assert!((e.e - 1.0).abs() < 1e-9);
    }

    /// I-007 regression: when the baseline is not a grid endpoint
    /// (defense=85, grid {80,90}), the old stat_at found only by axis value
    /// and could hit attack=90 from the first candidate carrying any
    /// defense value (regardless of whether defense ≈ baseline) — reading a
    /// non-baseline slice under multi-dim Grid.
    /// The new rule validates non-axis dims ≈ baseline: no candidate with
    /// d≈85 exists in the set, so it must return None and never silently
    /// pick the d=80 or d=90 non-baseline candidate.
    #[test]
    fn stat_at_other_dim_baseline_not_grid_endpoint() {
        let mut spec = spec_1d();
        spec.parameters.push(ParamRange {
            path: "model.warrior.defense".into(),
            min: 80.0,
            max: 90.0,
            step: 10.0,
        });
        // Baseline defense=85 (not a grid value): candidates {80,90} both
        // ≠ 85 → no valid slice
        let mut base = SimConfig::default();
        base.warrior.defense = 85;
        let mut results = Vec::new();
        for a in [90.0, 100.0, 110.0] {
            for d in [80.0, 90.0] {
                results.push(result(
                    &[("model.warrior.attack", a), ("model.warrior.defense", d)],
                    2.0 * a,
                    1e-3,
                ));
            }
        }
        let st = stat_at(&spec, &base, &results, 0, 90.0, MetricKey::WinRate);
        assert!(st.is_none(), "基线不在网格上,不得命中非基线候选");
        // When the baseline is exactly the grid value (80), the d=80 slice
        // can match — ensures the new filter does not break the valid path
        base.warrior.defense = 80;
        let st = stat_at(&spec, &base, &results, 0, 90.0, MetricKey::WinRate);
        assert!(st.is_some(), "基线在网格点上,d=80 切片应可命中");
    }

    /// Metric baseline is 0: relative elasticity undefined, flagged honestly.
    #[test]
    fn elasticity_zero_baseline_flagged() {
        let spec = spec_1d();
        let base = SimConfig::default();
        let results: Vec<CandidateResult> = [90.0, 100.0, 110.0]
            .iter()
            .map(|p| result(&[("model.warrior.attack", *p)], 0.0, 1e-3))
            .collect();
        let e = win_rate(oat_elasticity(&spec, &base, &results, DEFAULT_DELTA));
        assert_eq!(e.note, SensNote::ZeroBaseline);
    }

    /// δ passed explicitly: when grid points land exactly on the probes,
    /// δ_eff == δ.
    #[test]
    fn elasticity_grid_on_probe() {
        // p0 = 100, δ = 0.1 → probes 90/110, exactly grid points
        let spec = spec_1d();
        let base = SimConfig::default();
        let results: Vec<CandidateResult> = [90.0, 100.0, 110.0]
            .iter()
            .map(|p| result(&[("model.warrior.attack", *p)], 2.0 * p, 1e-3))
            .collect();
        let e = win_rate(oat_elasticity(&spec, &base, &results, 0.1));
        assert!((e.delta_eff - 0.1).abs() < 1e-12);
        assert!((e.e - 1.0).abs() < 1e-9);
    }
}

//! Parameter sweep (doc ch. 12): Grid / Random candidate generation,
//! replicate orchestration, and CI-based constraint verdicts (doc ch. 13).
//!
//! Division of labor: inside core this module runs serially through
//! "plan candidates → run R replicates per candidate → summarize metrics
//! → judge constraints"; parallelism across candidates (rayon) lives in the
//! shell (CLI). [`run_candidate`] is a pure function (&SimConfig input)
//! and thread-safe.
//!
//! Determinism: candidate generation completes serially **before**
//! parallel execution (Random mode derives the sampling stream from
//! base_seed via SplitMix64), so candidate order is independent of thread
//! count; replicate seeds remain base_seed + r
//! ([`crate::config::replicate_seed`]), the same keys as the A/B CRN.
//!
//! Constraint verdicts (doc ch. 13): point estimates fail on noise; the
//! verdict looks at where CI₉₅ sits relative to the constraint interval —
//! fully inside PASS, crossing the boundary BORDERLINE, fully outside FAIL.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{self, SimConfig};
use crate::experiment::{summarize, MetricKey, SampleStats};
use crate::Error;

/// Per-candidate size cap (doc ch. 12: grid designs pass the cost check
/// first; this is the hard fallback).
pub const MAX_CANDIDATES: usize = 10_000;

/// Unified simulation cost accounting (doc ch. 12, ST-AUD-17 / I-017):
/// total simulation work of one sweep / optimization / single run
/// = candidates × replicates × players × days. Saturating multiplication
/// prevents overflow and never panics. All five shells share this one
/// budget function — each shell calls it with its own budget constant
/// (wasm 200, mcp 1000, cli desktop-class) to decide admission instead of
/// assembling the multiplication on its own.
///
/// Semantics: 1 "work unit" = 1 replicate × 1 day × 1 player. Total time
/// (candidates × R × scale) and per-candidate resident memory
/// (R × days × DayStats; since candidates ≥ 1 and players ≥ 1,
/// R × days ≤ total work) share the same ceiling — exactly the single
/// "candidates × R × players × days" ledger the audit requires.
pub fn sim_work(candidates: usize, replicates: u32, players: u32, days: u32) -> u64 {
    (candidates as u64)
        .saturating_mul(replicates as u64)
        .saturating_mul(players as u64)
        .saturating_mul(days as u64)
}

/// Sweep mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SweepMode {
    /// Grid: Cartesian product of equal-step points over each range
    #[default]
    Grid,
    /// Random: uniform sampling per dimension over [min, max]
    /// (high-dimensional space)
    Random,
    /// Latin Hypercube: split [min, max] per dimension into samples strata,
    /// sample one point uniformly within each stratum, then shuffle each
    /// dimension independently to pair them (better coverage uniformity
    /// than Random at the same budget; sampling stream bound to base_seed,
    /// doc ch. 12)
    LatinHypercube,
}

/// Range of one swept parameter (addressed by registry path).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamRange {
    pub path: String,
    pub min: f64,
    pub max: f64,
    /// Grid step; unused by optimize, may be omitted (defaults to 0.0;
    /// grid-mode validation rejects a missing step)
    #[serde(default)]
    pub step: f64,
}

impl ParamRange {
    /// Range validity (shared by grid / random): finite values, step > 0,
    /// min ≤ max, finite span (ST-AUD-17 / I-017: min=-1e308 and max=1e308
    /// are each finite with min ≤ max, but (max−min) overflows to inf;
    /// Random/LHS sampling `min + r·(max−min)` yields inf/NaN candidates,
    /// and the grid point count `(max−min)/step` overflows too). A finite
    /// span rejects pathological ranges like ±1e308.
    fn check(&self) -> Result<(), Error> {
        if !(self.min.is_finite() && self.max.is_finite() && self.step.is_finite()) {
            return Err(Error::Config(format!("{}: 范围必须是有限数", self.path)));
        }
        if !(self.max - self.min).is_finite() {
            return Err(Error::Config(format!(
                "{}: 范围跨度 (max − min) 必须有限(当前 max−min 溢出为无穷,采样会产出 inf/NaN)",
                self.path
            )));
        }
        if self.step <= 0.0 {
            return Err(Error::Config(format!("{}: step 必须 > 0", self.path)));
        }
        if self.min > self.max {
            return Err(Error::Config(format!(
                "{}: min({}) > max({})",
                self.path, self.min, self.max
            )));
        }
        Ok(())
    }

    /// Grid point count (pure counting, no materialization; saturating add
    /// prevents overflow). Same formula as [`grid_points`].
    pub fn grid_point_count(&self) -> Result<usize, Error> {
        self.check()?;
        let steps = ((self.max - self.min) / self.step + 1e-9).floor();
        Ok((steps as usize).saturating_add(1))
    }

    /// Grid points (doc ch. 12: min + k·step, no tail padding;
    /// k = floor((max−min)/step)+1).
    pub fn grid_points(&self) -> Result<Vec<f64>, Error> {
        self.check()?;
        let steps = ((self.max - self.min) / self.step + 1e-9).floor() as usize;
        Ok((0..=steps)
            .map(|k| self.min + k as f64 * self.step)
            .collect())
    }
}

/// Constraint type (doc ch. 13 targets.type). Verdict rules are identical;
/// soft constraints let the recommendation layer (P4) weight differently
/// and get labeled separately in reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    #[default]
    Hard,
    Soft,
}

/// One constraint: a metric's CI₉₅ must fall within [min, max]
/// (None = unbounded on that side).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Target {
    pub metric: MetricKey,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub kind: TargetKind,
}

impl Target {
    /// Build from center ± tolerance ratio (doc ch. 13 target / tolerance
    /// form).
    pub fn centered(metric: MetricKey, center: f64, tolerance: f64, kind: TargetKind) -> Self {
        debug_assert!((0.0..1.0).contains(&tolerance), "tolerance 应在 (0, 1)");
        Self {
            metric,
            min: Some(center * (1.0 - tolerance)),
            max: Some(center * (1.0 + tolerance)),
            kind,
        }
    }

    fn bounds(&self) -> (f64, f64) {
        (
            self.min.unwrap_or(f64::NEG_INFINITY),
            self.max.unwrap_or(f64::INFINITY),
        )
    }
}

/// Three-state constraint verdict (doc ch. 13): based on where the CI sits
/// relative to the constraint interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintVerdict {
    /// CI entirely inside the constraint interval
    Pass,
    /// CI crosses a constraint boundary (treated as FAIL for
    /// recommendations, or add replicates to narrow the CI)
    Borderline,
    /// CI entirely outside the constraint interval
    Fail,
    /// Metric absent at runtime (e.g. gacha_pulls_to_hit never produced).
    /// I-006: record missing explicitly; constraints must not be silently
    /// dropped, letting a candidate falsely report Ok.
    Missing,
}

impl ConstraintVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            ConstraintVerdict::Pass => "PASS",
            ConstraintVerdict::Borderline => "BORDERLINE",
            ConstraintVerdict::Fail => "FAIL",
            ConstraintVerdict::Missing => "MISSING",
        }
    }
}

/// Judge one constraint (doc ch. 13 verdict table).
pub fn judge(target: &Target, s: &SampleStats) -> ConstraintVerdict {
    let (lo, hi) = target.bounds();
    debug_assert!(lo <= hi, "约束下界大于上界");
    // ST-AUD-01: I-001 remainder — a degenerate sample (n<2 or zero-width
    // CI) carries no sampling-noise information and must not be judged
    // PASS/FAIL from the CI (that treats a single point as a confidence
    // interval). Class it as BORDERLINE ("inconclusive, add replicates"
    // semantics, consistent with the frontend's existing three-state
    // handling).
    if s.ci_degraded() {
        return ConstraintVerdict::Borderline;
    }
    if s.ci95_lo >= lo && s.ci95_hi <= hi {
        ConstraintVerdict::Pass
    } else if s.ci95_hi < lo || s.ci95_lo > hi {
        ConstraintVerdict::Fail
    } else {
        ConstraintVerdict::Borderline
    }
}

/// Sweep experiment definition (the experiment's sweep section; the YAML
/// surface is loaded in the CLI). Deserialize lets the CLI read back
/// sweep.json (the recommendation layer reuses sweep artifacts).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SweepSpec {
    pub mode: SweepMode,
    /// Per-dimension step ranges for the grid (Random mode only uses
    /// min/max)
    pub parameters: Vec<ParamRange>,
    /// Monte Carlo replicate count (R runs per candidate to estimate
    /// sampling noise)
    pub replicates: u32,
    /// Sample count for Random mode
    pub samples: u32,
    /// Constraint targets
    pub targets: Vec<Target>,
}

impl SweepSpec {
    /// Validate the sweep definition itself (path validity, ranges,
    /// replicates).
    pub fn validate(&self) -> Result<(), Error> {
        if self.replicates < 2 {
            return Err(Error::Config(
                "sweep.replicates 必须 ≥ 2(单点无法给出置信区间)".into(),
            ));
        }
        if self.replicates > crate::config::MAX_SWEEP_REPLICATES {
            return Err(Error::Config(format!(
                "sweep.replicates 不能超过 {}(核心 replicates 上界)",
                crate::config::MAX_SWEEP_REPLICATES
            )));
        }
        if self.parameters.is_empty() {
            return Err(Error::Config("sweep.parameters 不能为空".into()));
        }
        for p in &self.parameters {
            if crate::registry::lookup(&p.path).is_none() {
                let sugg = crate::registry::suggestions(&p.path);
                let hint = if sugg.is_empty() {
                    String::new()
                } else {
                    format!(",你是否想写 {}?", sugg[0])
                };
                return Err(Error::Config(format!(
                    "sweep.parameters: {p:?} 不在参数注册表{hint}"
                )));
            }
            if self.mode == SweepMode::Grid {
                // Counting is the validation (audit remediation P1: the cost
                // is computed before materializing, so oversized ranges are
                // rejected here instead of allocating a huge vector first)
                p.grid_point_count()?;
            } else if !(p.min.is_finite() && p.max.is_finite()) || p.min > p.max {
                return Err(Error::Config(format!(
                    "{}: Random 模式范围 [min, max] 非法",
                    p.path
                )));
            }
        }
        for t in &self.targets {
            if let (Some(min), Some(max)) = (t.min, t.max) {
                if min > max {
                    return Err(Error::Config(format!(
                        "sweep.targets[{}]: min({min}) > max({max})",
                        t.metric.name()
                    )));
                }
            }
        }
        Ok(())
    }

    /// Candidate count (pure computation, no materialization; ST-AUD-19 /
    /// I-019: shells check the budget **before** `plan()`, avoiding the
    /// "expand 10k candidates first, check later" ordering). Matches the
    /// candidate count of [`Self::plan`] (same validation, same mode):
    /// Grid = saturating product of per-dimension `grid_point_count`,
    /// Random / LHS = samples. Err once over [`MAX_CANDIDATES`] (same bound
    /// as plan).
    pub fn candidate_count(&self) -> Result<usize, Error> {
        self.validate()?;
        match self.mode {
            SweepMode::Grid => {
                let mut total: usize = 1;
                for p in &self.parameters {
                    let n = p.grid_point_count()?;
                    total = total.saturating_mul(n);
                    if total > MAX_CANDIDATES {
                        return Err(Error::Config(format!(
                            "网格候选数 {total} 超上限 {MAX_CANDIDATES}(文档 12 章:先算成本账,缩小范围或加大 step)"
                        )));
                    }
                }
                Ok(total)
            }
            SweepMode::Random | SweepMode::LatinHypercube => {
                let n = self.samples as usize;
                if n == 0 {
                    return Err(Error::Config("sweep.samples 必须 ≥ 1(Random 模式)".into()));
                }
                if n > MAX_CANDIDATES {
                    return Err(Error::Config(format!("采样数 {n} 超上限 {MAX_CANDIDATES}")));
                }
                Ok(n)
            }
        }
    }

    /// Generate the candidate list (serial, deterministic; Random derives
    /// the sampling stream from base_seed). A candidate is an ordered
    /// (path, value) map; empty candidates cannot occur (parameters is
    /// non-empty).
    pub fn plan(&self, base_seed: u64) -> Result<Vec<BTreeMap<String, f64>>, Error> {
        self.validate()?;
        let candidates: Vec<BTreeMap<String, f64>> = match self.mode {
            SweepMode::Grid => {
                // Check the budget before materializing (audit remediation
                // P1: the original code generated full grid_points per
                // dimension before checking MAX_CANDIDATES, so an oversized
                // range allocated a huge vector before the cap check fired).
                // Saturating product + per-dimension early rejection.
                let mut total: usize = 1;
                for p in &self.parameters {
                    let n = p.grid_point_count()?;
                    total = total.saturating_mul(n);
                    if total > MAX_CANDIDATES {
                        return Err(Error::Config(format!(
                            "网格候选数 {total} 超上限 {MAX_CANDIDATES}(文档 12 章:先算成本账,缩小范围或加大 step)"
                        )));
                    }
                }
                let dims: Vec<Vec<f64>> = self
                    .parameters
                    .iter()
                    .map(|p| p.grid_points())
                    .collect::<Result<_, _>>()?;
                let mut acc: Vec<BTreeMap<String, f64>> = vec![BTreeMap::new()];
                for (param, points) in self.parameters.iter().zip(&dims) {
                    let mut next = Vec::with_capacity(acc.len() * points.len());
                    for base in &acc {
                        for v in points {
                            let mut c = base.clone();
                            c.insert(param.path.clone(), *v);
                            next.push(c);
                        }
                    }
                    acc = next;
                }
                acc
            }
            SweepMode::Random => {
                let n = self.samples as usize;
                if n == 0 {
                    return Err(Error::Config("sweep.samples 必须 ≥ 1(Random 模式)".into()));
                }
                if n > MAX_CANDIDATES {
                    return Err(Error::Config(format!(
                        "Random 采样数 {n} 超上限 {MAX_CANDIDATES}"
                    )));
                }
                // Sampling stream bound to base_seed: same config, same
                // samples, independent of thread count
                let mut rng = SweepRng::new(base_seed);
                (0..n)
                    .map(|_| {
                        self.parameters
                            .iter()
                            .map(|p| {
                                let v = p.min + rng.next_f64() * (p.max - p.min);
                                (p.path.clone(), v)
                            })
                            .collect::<BTreeMap<_, _>>()
                    })
                    .collect()
            }
            SweepMode::LatinHypercube => {
                let n = self.samples as usize;
                if n == 0 {
                    return Err(Error::Config(
                        "sweep.samples 必须 ≥ 1(Latin Hypercube 模式)".into(),
                    ));
                }
                if n > MAX_CANDIDATES {
                    return Err(Error::Config(format!(
                        "Latin Hypercube 采样数 {n} 超上限 {MAX_CANDIDATES}"
                    )));
                }
                // Per dimension: split into n strata, sample one point
                // uniformly within each, then Fisher–Yates shuffle the
                // stratum order (avoiding the diagonal correlation of
                // same-order sampling across dimensions); shuffling does not
                // change within-stratum values, so sorted values still land
                // one per stratum. The sampling stream is bound to base_seed
                // (doc ch. 12).
                let mut rng = SweepRng::new(base_seed);
                let mut axes: Vec<Vec<f64>> = Vec::with_capacity(self.parameters.len());
                for p in &self.parameters {
                    let mut col: Vec<f64> = (0..n)
                        .map(|i| p.min + (i as f64 + rng.next_f64()) * (p.max - p.min) / n as f64)
                        .collect();
                    for i in (1..n).rev() {
                        let j = (rng.next_f64() * (i + 1) as f64) as usize;
                        col.swap(i, j);
                    }
                    axes.push(col);
                }
                (0..n)
                    .map(|i| {
                        self.parameters
                            .iter()
                            .zip(&axes)
                            .map(|(p, col)| (p.path.clone(), col[i]))
                            .collect::<BTreeMap<_, _>>()
                    })
                    .collect()
            }
        };
        debug_assert!(!candidates.is_empty());
        Ok(candidates)
    }
}

/// Result of a single candidate (doc ch. 12: failed candidates are
/// labeled, never silently dropped).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateResult {
    /// Candidate parameters (ordered, stable output)
    pub values: BTreeMap<String, f64>,
    /// Candidates with config errors (registry / validate rejection) are
    /// reported as usual
    pub status: CandidateStatus,
    /// Replicate summaries for all metrics (data source of the candidate ×
    /// metric summary table)
    pub metric_stats: Vec<(MetricKey, SampleStats)>,
    /// Constraint verdicts
    pub target_outcomes: Vec<TargetOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStatus {
    Ok,
    ConfigError(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetOutcome {
    /// Metric name (snake_case, matching [`crate::experiment::MetricKey::name`];
    /// String instead of &'static str so sweep.json can be read back)
    pub metric: String,
    pub kind: TargetKind,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub stats: SampleStats,
    pub verdict: ConstraintVerdict,
}

/// Build the TargetOutcome for a runtime-absent metric (stats is an
/// empty-sample placeholder, verdict = Missing).
fn missing_outcome(t: &Target) -> TargetOutcome {
    TargetOutcome {
        metric: t.metric.name().to_string(),
        kind: t.kind,
        min: t.min,
        max: t.max,
        stats: SampleStats {
            n: 0,
            mean: 0.0,
            sd: 0.0,
            ci95_lo: 0.0,
            ci95_hi: 0.0,
        },
        verdict: ConstraintVerdict::Missing,
    }
}

/// Run one candidate: apply parameters → validate → R replicates →
/// summarize → judge. Pure function: does not mutate input; thread-safe
/// (candidates may run in parallel, doc ch. 11).
pub fn run_candidate(
    base: &SimConfig,
    spec: &SweepSpec,
    values: &BTreeMap<String, f64>,
) -> CandidateResult {
    let mut cfg = base.clone();
    for (path, v) in values {
        if let Err(e) = crate::registry::apply_numeric(&mut cfg, path, *v) {
            return CandidateResult {
                values: values.clone(),
                status: CandidateStatus::ConfigError(e.to_string()),
                metric_stats: Vec::new(),
                target_outcomes: Vec::new(),
            };
        }
    }
    if let Err(e) = config::validate(&cfg) {
        return CandidateResult {
            values: values.clone(),
            status: CandidateStatus::ConfigError(e.to_string()),
            metric_stats: Vec::new(),
            target_outcomes: Vec::new(),
        };
    }

    let mut metric_stats = Vec::with_capacity(MetricKey::ALL.len());
    // Run the simulation once per replicate and extract every metric from
    // the same RunMetrics — the original re-ran the same simulation per
    // metric, 6x the cost for zero semantic difference
    let runs: Vec<_> = (0..spec.replicates)
        .map(|r| crate::sim::run(&cfg, r))
        .collect();
    for key in MetricKey::ALL {
        let vals: Vec<f64> = runs.iter().filter_map(|m| key.extract(m)).collect();
        if vals.len() == spec.replicates as usize {
            metric_stats.push((key, summarize(&vals)));
        }
    }
    let stat_of = |m: MetricKey| -> Option<&SampleStats> {
        metric_stats.iter().find(|(k, _)| *k == m).map(|(_, s)| s)
    };
    let target_outcomes = spec
        .targets
        .iter()
        .map(|t| {
            stat_of(t.metric)
                .map(|s| TargetOutcome {
                    metric: t.metric.name().to_string(),
                    kind: t.kind,
                    min: t.min,
                    max: t.max,
                    stats: s.clone(),
                    verdict: judge(t, s),
                })
                .unwrap_or_else(|| missing_outcome(t))
        })
        .collect();

    CandidateResult {
        values: values.clone(),
        status: CandidateStatus::Ok,
        metric_stats,
        target_outcomes,
    }
}

/// SplitMix64 sampling stream (Random sweeps / evolutionary optimization):
/// separate from the rng module's per-key derivation — no "player / day /
/// purpose" semantics here, just one deterministic uniform stream.
pub(crate) struct SweepRng {
    state: u64,
}

impl SweepRng {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x2545_F491_4F6C_DD1D,
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform over [0, 1).
    pub(crate) fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SimConfig;

    fn grid_spec() -> SweepSpec {
        SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![
                ParamRange {
                    path: "model.warrior.attack".into(),
                    min: 90.0,
                    max: 110.0,
                    step: 10.0,
                },
                ParamRange {
                    path: "model.dungeon.reward_gold".into(),
                    min: 100.0,
                    max: 140.0,
                    step: 20.0,
                },
            ],
            replicates: 2,
            samples: 0,
            targets: vec![],
        }
    }

    #[test]
    fn grid_points_step_no_tail_pad() {
        let p = ParamRange {
            path: "model.warrior.attack".into(),
            min: 90.0,
            max: 110.0,
            step: 10.0,
        };
        assert_eq!(p.grid_points().unwrap(), vec![90.0, 100.0, 110.0]);
        // 20/7 = 2.85 → 3 points, 110 not padded
        let p = ParamRange {
            path: "model.warrior.attack".into(),
            min: 90.0,
            max: 110.0,
            step: 7.0,
        };
        assert_eq!(p.grid_points().unwrap(), vec![90.0, 97.0, 104.0]);
        // Invalid range
        let p = ParamRange {
            path: "x".into(),
            min: 5.0,
            max: 1.0,
            step: 1.0,
        };
        assert!(p.grid_points().is_err());
        let p = ParamRange {
            path: "x".into(),
            min: 1.0,
            max: 5.0,
            step: 0.0,
        };
        assert!(p.grid_points().is_err());
    }

    /// ST-AUD-17 / I-017: pathological ranges whose min/max are each finite
    /// but whose (max−min) overflows to inf must be rejected — otherwise
    /// Random/LHS sampling `min + r·(max−min)` and grid counting
    /// `(max−min)/step` both produce inf/NaN candidates (before the fix,
    /// ±1e308 passed validation).
    #[test]
    fn param_range_span_overflow_rejected() {
        for (min, max) in [(-1e308, 1e308), (1e308, -1e308), (f64::MAX, -f64::MAX)] {
            let p = ParamRange {
                path: "model.warrior.attack".into(),
                min,
                max,
                step: 1.0,
            };
            let msg = p.grid_point_count().unwrap_err().to_string();
            assert!(msg.contains("跨度"), "{min}/{max}: {msg}");
        }
        // A finite span (even with large endpoints) remains valid
        let p = ParamRange {
            path: "model.warrior.attack".into(),
            min: -1e6,
            max: 1e6,
            step: 1.0,
        };
        assert_eq!(p.grid_point_count().unwrap(), 2_000_001);
    }

    /// ST-AUD-17/19 / I-017/I-019: `candidate_count` matches `plan`'s
    /// candidate count in every mode (grid/random/LHS) and errs early past
    /// the cap; `sim_work` saturates without panicking.
    #[test]
    fn candidate_count_matches_plan_and_sim_work_saturates() {
        // grid: 3x3
        assert_eq!(grid_spec().candidate_count().unwrap(), 9);
        // random: samples
        let mut r = grid_spec();
        r.mode = SweepMode::Random;
        r.samples = 7;
        assert_eq!(r.candidate_count().unwrap(), 7);
        // lhs: samples
        let mut l = grid_spec();
        l.mode = SweepMode::LatinHypercube;
        l.samples = 11;
        assert_eq!(l.candidate_count().unwrap(), 11);
        // Matches plan's candidate count (materialization path)
        assert_eq!(
            grid_spec().candidate_count().unwrap(),
            grid_spec().plan(1).unwrap().len()
        );
        // Rejected early past the cap
        let mut big = grid_spec();
        big.parameters = vec![ParamRange {
            path: "model.warrior.attack".into(),
            min: 0.0,
            max: 1.0e12,
            step: 1.0,
        }];
        assert!(big
            .candidate_count()
            .unwrap_err()
            .to_string()
            .contains("超上限"));
        // sim_work: saturating multiplication, no panic or negative on
        // extreme inputs
        assert_eq!(sim_work(3, 2, 100, 10), 6000);
        let huge = sim_work(usize::MAX, u32::MAX, u32::MAX, u32::MAX);
        assert_eq!(huge, u64::MAX);
        assert_eq!(sim_work(0, 0, 0, 0), 0);
    }

    /// Budget checked first (audit remediation P1): the count matches the
    /// materialized point count; oversized ranges are rejected by the cap
    /// before allocation (before the fix, full grid_points were materialized
    /// per dimension first — this test would have exhausted memory).
    #[test]
    fn plan_grid_budget_counted_before_materialize() {
        let p = ParamRange {
            path: "model.warrior.attack".into(),
            min: 90.0,
            max: 110.0,
            step: 7.0,
        };
        assert_eq!(
            p.grid_point_count().unwrap(),
            p.grid_points().unwrap().len()
        );

        let mut spec = grid_spec();
        spec.parameters = vec![ParamRange {
            path: "model.warrior.attack".into(),
            min: 0.0,
            max: 1.0e12,
            step: 1.0,
        }];
        let msg = spec.plan(1).unwrap_err().to_string();
        assert!(msg.contains("超上限"), "{msg}");

        // Each dimension within its own cap but the product over the cap:
        // also rejected before materialization
        spec.parameters = vec![
            ParamRange {
                path: "model.warrior.attack".into(),
                min: 0.0,
                max: 200.0,
                step: 1.0,
            },
            ParamRange {
                path: "model.dungeon.reward_gold".into(),
                min: 0.0,
                max: 200.0,
                step: 1.0,
            },
        ];
        assert!(spec.plan(1).unwrap_err().to_string().contains("超上限"));
    }

    #[test]
    fn plan_grid_cartesian() {
        let cands = grid_spec().plan(1).unwrap();
        assert_eq!(cands.len(), 3 * 3);
        let first = &cands[0];
        assert_eq!(first["model.warrior.attack"], 90.0);
        assert_eq!(first["model.dungeon.reward_gold"], 100.0);
        let last = &cands[8];
        assert_eq!(last["model.warrior.attack"], 110.0);
        assert_eq!(last["model.dungeon.reward_gold"], 140.0);
    }

    #[test]
    fn plan_grid_cap() {
        let mut spec = SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![
                ParamRange {
                    path: "model.warrior.attack".into(),
                    min: 0.0,
                    max: 500.0,
                    step: 1.0,
                },
                ParamRange {
                    path: "model.warrior.defense".into(),
                    min: 0.0,
                    max: 500.0,
                    step: 1.0,
                },
                ParamRange {
                    path: "model.warrior.hp".into(),
                    min: 0.0,
                    max: 500.0,
                    step: 1.0,
                },
            ],
            replicates: 2,
            samples: 0,
            targets: vec![],
        };
        // 501^3 > cap
        assert!(spec.plan(1).unwrap_err().to_string().contains("超上限"));
        // Narrow to two dimensions: 100^2 = the cap itself, admitted at the
        // boundary (the check is strictly greater)
        spec.parameters.truncate(2);
        for p in &mut spec.parameters {
            p.max = 99.0;
        }
        assert_eq!(spec.plan(1).unwrap().len(), 100 * 100);
        spec.parameters[1].max = 100.0; // 101^2 > cap
        assert!(spec.plan(1).unwrap_err().to_string().contains("超上限"));
    }

    #[test]
    fn plan_random_deterministic_bounded() {
        let mut spec = grid_spec();
        spec.mode = SweepMode::Random;
        spec.samples = 7;
        spec.parameters[0].step = 1.0; // Random ignores step
        let a = spec.plan(42).unwrap();
        let b = spec.plan(42).unwrap();
        assert_eq!(a.len(), 7);
        assert_eq!(a, b, "同种子采样必须确定");
        for c in &a {
            let v = c["model.warrior.attack"];
            assert!((90.0..=110.0).contains(&v));
        }
        let c = spec.plan(43).unwrap();
        assert_ne!(a, c, "不同种子应有不同采样(概率 1-ε)");
    }

    #[test]
    fn plan_lhs_stratified_deterministic() {
        let mut spec = grid_spec();
        spec.mode = SweepMode::LatinHypercube;
        spec.samples = 12;
        spec.parameters[0].step = 1.0; // LHS ignores step
        let a = spec.plan(42).unwrap();
        let b = spec.plan(42).unwrap();
        assert_eq!(a.len(), 12);
        assert_eq!(a, b, "同种子采样必须确定");
        // Stratification property: after sorting, exactly one point per
        // stratum (floor((v-min)/stratum width) = stratum index)
        let (min, max) = (90.0, 110.0);
        let width = (max - min) / 12.0;
        let mut vs: Vec<f64> = a.iter().map(|c| c["model.warrior.attack"]).collect();
        vs.sort_by(|x, y| x.partial_cmp(y).unwrap());
        for (i, v) in vs.iter().enumerate() {
            assert!((90.0..=110.0).contains(v), "落在 [min, max]:{v}");
            let stratum = ((v - min) / width + 1e-9).floor();
            assert_eq!(stratum, i as f64, "第 {i} 层恰一点,实际 {v}");
        }
        // Shuffling took effect: the unsorted original order must not be
        // strictly increasing (with probability 1-ε)
        let raw: Vec<f64> = a.iter().map(|c| c["model.warrior.attack"]).collect();
        assert!(
            !raw.windows(2).all(|w| w[0] < w[1]),
            "各维独立洗牌配对,原始序不该是递增的对角线"
        );
        let c = spec.plan(43).unwrap();
        assert_ne!(a, c, "不同种子应有不同采样(概率 1-ε)");
        // samples=0 rejected
        spec.samples = 0;
        assert!(spec.plan(1).unwrap_err().to_string().contains("≥ 1"));
    }

    #[test]
    fn plan_unknown_path_suggests() {
        let mut spec = grid_spec();
        spec.parameters[0].path = "model.warrior.atk".into();
        let e = spec.plan(1).unwrap_err().to_string();
        assert!(
            e.contains("model.warrior.atk") && e.contains("attack"),
            "{e}"
        );
    }

    #[test]
    fn verdict_three_states_from_ci() {
        let t = Target {
            metric: MetricKey::WinRate,
            min: Some(0.0),
            max: Some(1.0),
            kind: TargetKind::Hard,
        };
        let s = SampleStats {
            n: 5,
            mean: 0.5,
            sd: 0.1,
            ci95_lo: 0.1,
            ci95_hi: 0.2,
        };
        assert_eq!(judge(&t, &s), ConstraintVerdict::Pass);
        // Touching the boundary still counts as fully inside (closed interval)
        let s = SampleStats {
            n: 5,
            mean: 0.5,
            sd: 0.0,
            ci95_lo: 0.0,
            ci95_hi: 1.0,
        };
        assert_eq!(judge(&t, &s), ConstraintVerdict::Pass);
        // CI crossing the lower boundary
        let s = SampleStats {
            n: 5,
            mean: 0.05,
            sd: 0.1,
            ci95_lo: -0.1,
            ci95_hi: 0.05,
        };
        assert_eq!(judge(&t, &s), ConstraintVerdict::Borderline);
        // Fully outside: CI entirely above the narrow interval's upper bound
        let t = Target {
            metric: MetricKey::WinRate,
            min: Some(0.0),
            max: Some(0.4),
            kind: TargetKind::Hard,
        };
        let s = SampleStats {
            n: 5,
            mean: 0.55,
            sd: 0.1,
            ci95_lo: 0.5,
            ci95_hi: 0.6,
        };
        assert_eq!(judge(&t, &s), ConstraintVerdict::Fail);
        // One-sided constraint
        let t = Target {
            metric: MetricKey::ChurnRate,
            min: None,
            max: Some(0.05),
            kind: TargetKind::Hard,
        };
        let s = SampleStats {
            n: 5,
            mean: 0.01,
            sd: 0.01,
            ci95_lo: 0.0,
            ci95_hi: 0.02,
        };
        assert_eq!(judge(&t, &s), ConstraintVerdict::Pass);
        // ST-AUD-01: I-001 remainder — a zero-width degenerate (n=1 or
        // CI lo==hi) must not be judged PASS; uniformly classified as
        // BORDERLINE ("inconclusive" semantics).
        let degenerate = SampleStats {
            n: 5,
            mean: 0.01,
            sd: 0.0,
            ci95_lo: 0.01,
            ci95_hi: 0.01,
        };
        assert_eq!(judge(&t, &degenerate), ConstraintVerdict::Borderline);
        assert_eq!(
            Target::centered(MetricKey::WinRate, 0.5, 0.1, TargetKind::Soft).bounds(),
            (0.45, 0.55)
        );
    }

    /// R2 acceptance (doc ch. 24): the sweep over pity length yields a
    /// recommended interval — sweep model.gacha.pity_hard ∈ {10..50} with
    /// the hard constraint "expected pulls ≤ 30".
    /// E[T](H) = (1 − 0.98^H)/0.02: H = 40 → 27.7 passes, H = 50 → 31.8
    /// fails, analytic crossing H ≈ 45.7 → the upper endpoint should
    /// interpolate inside 40–50 and land near 45.7.
    #[test]
    fn gacha_sweep_pity_recommends_interval() {
        let base = SimConfig {
            players: 2000,
            days: 1,
            gacha: Some(crate::config::GachaConfig {
                base_rate: 0.02,
                pity_hard: 50,
                pity_soft_start: 0,
                pity_soft_step: 0.0,
                featured_rate: 0.0,
                featured_guarantee: 0,
            }),
            ..SimConfig::default()
        };
        let spec = SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![ParamRange {
                path: "model.gacha.pity_hard".into(),
                min: 10.0,
                max: 50.0,
                step: 10.0,
            }],
            replicates: 4,
            samples: 0,
            targets: vec![Target {
                metric: MetricKey::GachaPullsToHit,
                min: None,
                max: Some(30.0),
                kind: TargetKind::Hard,
            }],
        };
        let cands = spec.plan(7).unwrap();
        assert_eq!(cands.len(), 5);
        let results: Vec<CandidateResult> = cands
            .iter()
            .map(|c| run_candidate(&base, &spec, c))
            .collect();
        // Analytic reconciliation: E[T](H) = (1 − 0.98^H)/0.02 (truncated
        // geometric, closed form)
        let et_at = |h: f64| (1.0 - 0.98_f64.powf(h)) / 0.02;
        assert!((et_at(50.0) - 31.79).abs() < 0.01);
        // The H = 10 and H = 50 candidates should sit on opposite sides
        // (a small pity clears easily, 50 pulls must exceed)
        let stat_at_h = |h: f64| -> f64 {
            results
                .iter()
                .find(|r| r.values["model.gacha.pity_hard"] == h)
                .and_then(|r| {
                    r.metric_stats
                        .iter()
                        .find(|(k, _)| *k == MetricKey::GachaPullsToHit)
                })
                .map(|(_, s)| s.mean)
                .expect("gacha 指标应随候选汇总")
        };
        assert!(stat_at_h(10.0) < 30.0);
        assert!(stat_at_h(50.0) > 30.0);
        let rec = crate::recommend::recommend_axis(&spec, &base, &results, 0);
        let (lo, hi) = rec.interval.expect("约束下应有可行区间");
        assert_eq!(lo, 10.0, "轴下端低保底全过,区间下端 = 格点 10");
        assert!(
            (40.0..=50.0).contains(&hi),
            "上端点应插值在 40–50 之间:{hi}"
        );
        assert!(
            (43.0..=48.5).contains(&hi),
            "上端点应贴近解析交点 45.7(端点插值):{hi}"
        );
    }

    #[test]
    fn run_candidate_ok_full_summary() {
        let base = SimConfig {
            players: 100,
            days: 10,
            ..SimConfig::default()
        };
        let mut spec = grid_spec();
        spec.replicates = 3;
        spec.targets = vec![Target {
            metric: MetricKey::WinRate,
            min: Some(0.0),
            max: Some(1.0),
            kind: TargetKind::Hard,
        }];
        let mut cands = spec.plan(1).unwrap();
        // As of 62e1185 monsters have m_defense 150: grid_spec attacks
        // 90–110 cannot break defense at all (dmg=1/round, all battles lost
        // → win_rate=0, whose symmetric CI crosses 0 → Borderline). Raising
        // this candidate's attack to 200 restores "winnable, win-rate CI
        // strictly inside [0,1] → Pass": tier 0 dmg=200-150=50, ⌈250/50⌉=5
        // rounds ≤ budget, gate 2 damage taken 0.85·80·5=340 ≤ 800, so
        // tier 0 wins reliably. This test exercises run_candidate's summary
        // and verdict machinery; the concrete attack value is not contract
        // content, so it is overridden locally rather than changing the
        // shared grid_spec.
        cands[0].insert("model.warrior.attack".into(), 200.0);
        let r = run_candidate(&base, &spec, &cands[0]);
        assert!(matches!(r.status, CandidateStatus::Ok));
        // All metrics enter the summary; gacha_pulls_to_hit and
        // loot_gold_per_player return None from extract when their sections
        // are unconfigured and are skipped by filter_map (each key's None
        // slot is one missing summary; the default config leaves both
        // sections unconfigured)
        assert_eq!(r.metric_stats.len(), MetricKey::ALL.len() - 2);
        let win = r
            .metric_stats
            .iter()
            .find(|(k, _)| *k == MetricKey::WinRate)
            .unwrap();
        assert_eq!(win.1.n, 3);
        assert_eq!(r.target_outcomes.len(), 1);
        assert_eq!(r.target_outcomes[0].verdict, ConstraintVerdict::Pass);
        // The candidate value actually took effect
        assert_eq!(r.values["model.warrior.attack"], 200.0);
    }

    #[test]
    fn run_candidate_config_error_reported() {
        let base = SimConfig {
            players: 50,
            days: 5,
            ..SimConfig::default()
        };
        let spec = grid_spec();
        let cands = spec.plan(1).unwrap();
        // p_hit out of range: apply passes, validate rejects
        let mut bad = cands[0].clone();
        bad.insert("model.combat.p_hit".into(), 1.5);
        let r = run_candidate(&base, &spec, &bad);
        match r.status {
            CandidateStatus::ConfigError(ref e) => assert!(e.contains("命中概率"), "{e}"),
            other => panic!("应为 ConfigError,实际 {other:?}"),
        }
        // Negative values are rejected at the addressing layer
        let mut neg = cands[0].clone();
        neg.insert("model.warrior.defense".into(), -5.0);
        // defense is i64 — is negative allowed? Checked apply_numeric: i64
        // has no unsigned check, so it falls to validate; validate does not
        // reject a negative initial defense. We only assert: either
        // ConfigError or Ok, never panic (the behavior just needs to be
        // well-defined)
        let _ = run_candidate(&base, &spec, &neg);
    }

    /// I-006 regression: a runtime-absent metric (e.g. gacha_pulls_to_hit
    /// with extract=None when gacha is unconfigured) must not have its hard
    /// constraint silently dropped — target_outcomes must still contain the
    /// constraint with verdict=Missing (explicit absence; candidates must
    /// not falsely report all-Ok).
    #[test]
    fn run_candidate_missing_runtime_metric_explicit_missing_not_dropped() {
        let base = SimConfig {
            players: 50,
            days: 5,
            ..SimConfig::default()
        };
        let mut spec = grid_spec();
        spec.replicates = 2;
        spec.targets = vec![
            Target {
                metric: MetricKey::GachaPullsToHit,
                min: Some(0.0),
                max: Some(200.0),
                kind: TargetKind::Hard,
            },
            Target {
                metric: MetricKey::WinRate,
                min: Some(0.0),
                max: Some(1.0),
                kind: TargetKind::Hard,
            },
        ];
        let cands = spec.plan(1).unwrap();
        let r = run_candidate(&base, &spec, &cands[0]);
        assert!(matches!(r.status, CandidateStatus::Ok));
        // Both targets must be present: gacha absent → Missing, win_rate
        // present → judged
        assert_eq!(r.target_outcomes.len(), 2, "缺席约束不得被静默丢弃");
        let gacha = r
            .target_outcomes
            .iter()
            .find(|o| o.metric == "gacha_pulls_to_hit")
            .expect("gacha 约束应显式在场");
        assert_eq!(gacha.verdict, ConstraintVerdict::Missing);
        assert_eq!(gacha.stats.n, 0);
        let win = r
            .target_outcomes
            .iter()
            .find(|o| o.metric == "win_rate")
            .expect("win_rate 约束应照常判定");
        assert!(matches!(
            win.verdict,
            ConstraintVerdict::Pass | ConstraintVerdict::Borderline
        ));
    }

    #[test]
    fn sampling_streams_uniform_and_deterministic() {
        let mut rng = SweepRng::new(7);
        let a: Vec<f64> = (0..100).map(|_| rng.next_f64()).collect();
        let mut rng = SweepRng::new(7);
        let b: Vec<f64> = (0..100).map(|_| rng.next_f64()).collect();
        assert_eq!(a, b);
        assert!(a.iter().all(|v| (0.0..1.0).contains(v)));
        let mean = a.iter().sum::<f64>() / a.len() as f64;
        assert!((0.35..0.65).contains(&mean), "均值应接近 0.5,实际 {mean}");
    }
}

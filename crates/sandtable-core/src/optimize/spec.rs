//! Optimization definitions surface (doc ch. 12): Direction / Objective /
//! OptimMode / OptimSpec plus the spec's own validation (path legality, ranges,
//! budget accounting, mode/objective shape).

use crate::experiment::MetricKey;
use crate::sweep::{ParamRange, SweepMode, SweepSpec, Target, TargetKind, MAX_CANDIDATES};
use crate::Error;
use serde::{Deserialize, Serialize};

/// Sort direction ([`Objective::direction`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Maximize,
    Minimize,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Maximize => "maximize",
            Direction::Minimize => "minimize",
        }
    }
}

/// Ranking objective within feasible points (optional; when omitted any
/// feasible point passes, ties at equal fitness go first-come-first-served).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Objective {
    pub metric: MetricKey,
    #[serde(default)]
    pub direction: Direction,
}

/// Optimization mode. evolutionary = lexicographic fitness; pareto =
/// constraint-aware non-dominated sorting
/// (ruled 2026-10-10, doc ch. 12 non-objective section).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimMode {
    #[default]
    Evolutionary,
    Pareto,
}

/// Optimization experiment definition (the `optimize` section of an
/// Experiment file; YAML surface loaded in scenario).
/// Serialize enables writing opt.json and reading it back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimSpec {
    pub mode: OptimMode,
    pub parameters: Vec<ParamRange>,
    /// Hard constraints define the feasible region (soft objectives do not
    /// participate in optimization — weighted ranking is a recommendation-layer
    /// semantic)
    pub targets: Vec<Target>,
    /// Monte Carlo repeat count (R runs per candidate, same semantics as
    /// sweeps)
    pub replicates: u32,
    /// Population size
    pub population: u32,
    /// Number of generations
    pub generations: u32,
    /// Elite retention count (carried unchanged into the next generation,
    /// not re-evaluated)
    pub elite: u32,
    /// Per-dimension mutation probability
    pub mutation_rate: f64,
    /// Mutation magnitude (relative to each dimension's [min, max] width)
    pub mutation_scale: f64,
    pub objective: Option<Objective>,
    /// Pareto multiple objectives (mode = pareto; ≥2; mutually exclusive with
    /// objective)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objectives: Vec<Objective>,
}

impl OptimSpec {
    /// Validate the optimization definition itself (path legality, ranges,
    /// budget accounting, mode/objective shape).
    pub fn validate(&self) -> Result<(), Error> {
        if self.replicates < 2 {
            return Err(Error::Config(
                "optimize.replicates 必须 ≥ 2(单点无法给出置信区间)".into(),
            ));
        }
        if self.replicates > crate::config::MAX_SWEEP_REPLICATES {
            return Err(Error::Config(format!(
                "optimize.replicates 不能超过 {}(核心 replicates 上界)",
                crate::config::MAX_SWEEP_REPLICATES
            )));
        }
        if self.parameters.is_empty() {
            return Err(Error::Config("optimize.parameters 不能为空".into()));
        }
        match self.mode {
            OptimMode::Evolutionary if !self.objectives.is_empty() => {
                return Err(Error::Config(
                    "optimize.objectives 仅 pareto 模式可用(evolutionary 用 objective)".into(),
                ));
            }
            OptimMode::Pareto if self.objective.is_some() => {
                return Err(Error::Config(
                    "optimize.objective 仅 evolutionary 模式可用(pareto 用 objectives)".into(),
                ));
            }
            OptimMode::Pareto if self.objectives.len() < 2 => {
                return Err(Error::Config(
                    "optimize.objectives:pareto 模式至少 2 个目标(单目标请用 evolutionary)".into(),
                ));
            }
            _ => {}
        }
        if self.targets.is_empty() && self.objective.is_none() && self.objectives.is_empty() {
            return Err(Error::Config(
                "optimize.targets 与排序目标不能同时为空(至少给出 hard 约束或 objective/objectives)"
                    .into(),
            ));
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
                    "optimize.parameters: {p:?} 不在参数注册表{hint}"
                )));
            }
            // step takes no part in optimization (same as Random / LHS;
            // kept only as range metadata)
            if !(p.min.is_finite() && p.max.is_finite()) || p.min > p.max {
                return Err(Error::Config(format!(
                    "{}: 寻优范围 [min, max] 非法",
                    p.path
                )));
            }
        }
        for t in &self.targets {
            if t.kind == TargetKind::Soft {
                return Err(Error::Config(format!(
                    "optimize.targets: soft 目标不参与寻优({});寻优的可行域只由 hard 约束定义",
                    t.metric.name()
                )));
            }
            if let (Some(min), Some(max)) = (t.min, t.max) {
                if min > max {
                    return Err(Error::Config(format!(
                        "optimize.targets[{}]: min({min}) > max({max})",
                        t.metric.name()
                    )));
                }
            }
        }
        if self.population < 2 {
            return Err(Error::Config(
                "optimize.population 必须 ≥ 2(锦标赛选择需要对手)".into(),
            ));
        }
        if self.generations == 0 {
            return Err(Error::Config("optimize.generations 必须 ≥ 1".into()));
        }
        if self.elite >= self.population {
            return Err(Error::Config(format!(
                "optimize.elite({}) 必须 < population({})(精英占满种群则无子代产生)",
                self.elite, self.population
            )));
        }
        if !(0.0..=1.0).contains(&self.mutation_rate) {
            return Err(Error::Config("optimize.mutation_rate 必须在 [0, 1]".into()));
        }
        if !(0.0..=1.0).contains(&self.mutation_scale) || self.mutation_scale == 0.0 {
            return Err(Error::Config(
                "optimize.mutation_scale 必须在 (0, 1](相对维宽的比例)".into(),
            ));
        }
        // Cost accounting (doc ch. 12): initial population + per-generation
        // offspring, elites not re-evaluated. The candidate count
        // itself ≤ MAX_CANDIDATES; ST-AUD-17 / I-017 add the **total
        // simulation work** account ×replicates (the original implementation
        // only capped the candidate count without multiplying by R — wasm did,
        // core did not).
        // The core cap is the composition of the two existing caps (candidates
        // ≤ MAX_CANDIDATES ∧ R ≤ MAX_SWEEP_REPLICATES → total simulations ≤
        // the composite), a conservative always-reachable bound;
        // effective tightening is judged per shell via
        // [`crate::sweep::sim_work`] against its own budget constant.
        let total_candidates = self.population as usize * (self.generations as usize + 1);
        if total_candidates > MAX_CANDIDATES {
            return Err(Error::Config(format!(
                "寻优候选数 {total_candidates}(population × (generations + 1))超上限 {MAX_CANDIDATES}(文档 12 章:先算成本账)"
            )));
        }
        let total_sims = (total_candidates as u64).saturating_mul(self.replicates as u64);
        let core_sims_cap =
            (MAX_CANDIDATES as u64).saturating_mul(crate::config::MAX_SWEEP_REPLICATES as u64);
        if total_sims > core_sims_cap {
            return Err(Error::Config(format!(
                "寻优总仿真 {total_sims}(候选 × replicates)超核心上界 {core_sims_cap}(文档 12 章:先算成本账)"
            )));
        }
        Ok(())
    }

    /// Sweep spec for evaluation (the reuse surface of run_candidate):
    /// parameters and constraints carried over verbatim.
    pub(super) fn eval_spec(&self) -> SweepSpec {
        SweepSpec {
            mode: SweepMode::Grid,
            parameters: self.parameters.clone(),
            replicates: self.replicates,
            samples: 0,
            targets: self.targets.clone(),
        }
    }
}

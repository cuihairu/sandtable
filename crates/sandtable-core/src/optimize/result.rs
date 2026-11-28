//! Result surface: per-generation GenerationStats and the overall
//! OptimResult (including the front representative point).

use super::fitness::Fitness;
use super::spec::OptimSpec;
use crate::sweep::CandidateResult;
use serde::Serialize;

/// Per-generation statistics (convergence signal; population level, not the
/// offspring batch).
#[derive(Debug, Clone, Serialize)]
pub struct GenerationStats {
    /// 0 = initial population
    pub generation: u32,
    /// Candidates actually newly evaluated this generation (initial =
    /// population, afterwards = population − elite)
    pub evaluated: usize,
    /// Individuals in the current population passing all hard constraints
    pub feasible: usize,
    /// Best fitness in the current population
    pub best: Fitness,
    /// Front-0 size of the best stratum (largest hard_pass); always 0 in
    /// evolutionary mode
    pub front0: usize,
}

/// Optimization result: all-history best + per-generation statistics + cost
/// accounting.
#[derive(Debug, Clone, Serialize)]
pub struct OptimResult {
    pub spec: OptimSpec,
    /// All-history best candidate (ties on fitness keep the first found);
    /// None only when every candidate is a config error.
    /// Pareto mode = the point with the largest crowding distance on front 0
    /// (the representative point)
    pub best: Option<CandidateResult>,
    pub best_fitness: Option<Fitness>,
    pub history: Vec<GenerationStats>,
    /// All evaluated candidates in evaluation order (initial population +
    /// each generation's offspring; elites not re-evaluated or duplicated)
    pub all: Vec<CandidateResult>,
    /// Candidates actually evaluated (= population + generations ×
    /// (population − elite))
    pub evaluated: usize,
    /// Total simulations = evaluated × replicates (cost-accounting echo)
    pub total_sims: usize,
    /// Front 0 of the best stratum in the final generation (all non-dominated
    /// solutions, descending by crowding distance); empty in evolutionary mode
    pub front0: Vec<CandidateResult>,
}

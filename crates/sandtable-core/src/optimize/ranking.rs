//! Ranking surface: constraint-aware ordering (the Ranking enum, hard_pass
//! tiers + intra-tier Pareto).

use super::fitness::{rank_and_crowd, Fitness, ParetoFit};
use super::result::GenerationStats;
use super::spec::{OptimMode, OptimSpec};
use crate::sweep::{CandidateResult, SweepRng};

/// The two fitness shapes of a population: one copy in the main loop; elite
/// order / tournament / statistics branch on the shape.
#[derive(Debug, Clone)]
pub(super) enum Ranking {
    /// Lexicographic fitness (evolutionary)
    Evo(Vec<Fitness>),
    /// Strata + crowding distance (pareto)
    Pareto(Vec<ParetoFit>),
}

/// ParetoFit total order: hard_pass descending → rank ascending → crowding
/// descending (ties keep evaluation order).
pub(super) fn cmp_pareto(a: &ParetoFit, b: &ParetoFit) -> std::cmp::Ordering {
    b.hard_pass
        .cmp(&a.hard_pass)
        .then(a.rank.cmp(&b.rank))
        .then(
            b.crowding
                .partial_cmp(&a.crowding)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
}

impl Ranking {
    pub(super) fn compute(
        mode: OptimMode,
        results: &[CandidateResult],
        spec: &OptimSpec,
    ) -> Ranking {
        match mode {
            OptimMode::Evolutionary => Ranking::Evo(
                results
                    .iter()
                    .map(|r| Fitness::of(r, spec.objective.as_ref()))
                    .collect(),
            ),
            OptimMode::Pareto => Ranking::Pareto(rank_and_crowd(results, &spec.objectives)),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Ranking::Evo(f) => f.len(),
            Ranking::Pareto(f) => f.len(),
        }
    }

    /// Elite indices: the top elite by descending fitness (stable sort; ties
    /// keep evaluation order).
    pub(super) fn elite_order(&self, elite: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.len()).collect();
        match self {
            Ranking::Evo(fits) => {
                order.sort_by(|&a, &b| {
                    fits[b]
                        .partial_cmp(&fits[a])
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            Ranking::Pareto(fits) => {
                order.sort_by(|&a, &b| cmp_pareto(&fits[a], &fits[b]));
            }
        }
        order.truncate(elite);
        order
    }

    /// Tournament selection (size 2): draw two random indices; higher fitness
    /// wins.
    pub(super) fn tournament(&self, rng: &mut SweepRng) -> usize {
        let n = self.len();
        let a = (rng.next_f64() * n as f64) as usize % n;
        let b = (rng.next_f64() * n as f64) as usize % n;
        match self {
            Ranking::Evo(fits) => {
                if fits[b].better(fits[a]) {
                    b
                } else {
                    a
                }
            }
            Ranking::Pareto(fits) => {
                if cmp_pareto(&fits[b], &fits[a]) == std::cmp::Ordering::Less {
                    b
                } else {
                    a
                }
            }
        }
    }

    /// Per-generation statistics (convergence signal; population level, not the
    /// offspring batch).
    pub(super) fn gen_stats(
        &self,
        generation: u32,
        results: &[CandidateResult],
        spec: &OptimSpec,
        hard_total: u32,
        evaluated: usize,
    ) -> GenerationStats {
        let feasible = match self {
            Ranking::Evo(f) => f.iter().filter(|x| x.hard_pass == hard_total).count(),
            Ranking::Pareto(f) => f.iter().filter(|x| x.hard_pass == hard_total).count(),
        };
        match self {
            Ranking::Evo(fits) => GenerationStats {
                generation,
                evaluated,
                feasible,
                best: fits
                    .iter()
                    .copied()
                    .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(Fitness {
                        hard_pass: 0,
                        score: f64::NEG_INFINITY,
                    }),
                front0: 0,
            },
            Ranking::Pareto(fits) => {
                // Best stratum = the one with the largest hard_pass; best
                // records the representative point's (front 0's largest
                // crowding distance) first folded objective value, front0
                // records the front size
                let max_pass = fits
                    .iter()
                    .filter(|f| f.rank != u32::MAX)
                    .map(|f| f.hard_pass)
                    .max()
                    .unwrap_or(0);
                let mut front: Vec<usize> = (0..fits.len())
                    .filter(|&i| fits[i].hard_pass == max_pass && fits[i].rank == 0)
                    .collect();
                if front.is_empty() {
                    return GenerationStats {
                        generation,
                        evaluated,
                        feasible,
                        best: Fitness {
                            hard_pass: max_pass,
                            score: f64::NEG_INFINITY,
                        },
                        front0: 0,
                    };
                }
                front.sort_by(|&a, &b| {
                    fits[b]
                        .crowding
                        .partial_cmp(&fits[a].crowding)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(a.cmp(&b))
                });
                let rep = front[0];
                let score = ParetoFit::objective_values(&results[rep], &spec.objectives)
                    .first()
                    .copied()
                    .unwrap_or(f64::NEG_INFINITY);
                GenerationStats {
                    generation,
                    evaluated,
                    feasible,
                    best: Fitness {
                        hard_pass: max_pass,
                        score,
                    },
                    front0: front.len(),
                }
            }
        }
    }

    /// Best-stratum info for the final generation (pareto use): returns
    /// (max_pass, front-0 indices sorted by descending crowding distance).
    pub(super) fn pareto_front(&self) -> Option<(u32, Vec<usize>)> {
        let fits = match self {
            Ranking::Pareto(f) => f,
            Ranking::Evo(_) => return None,
        };
        let max_pass = fits
            .iter()
            .filter(|f| f.rank != u32::MAX)
            .map(|f| f.hard_pass)
            .max()?;
        let mut front: Vec<usize> = (0..fits.len())
            .filter(|&i| fits[i].hard_pass == max_pass && fits[i].rank == 0)
            .collect();
        front.sort_by(|&a, &b| {
            fits[b]
                .crowding
                .partial_cmp(&fits[a].crowding)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.cmp(&b))
        });
        Some((max_pass, front))
    }
}

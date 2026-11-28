//! Fitness surface (doc ch. 12/15): lexicographic Fitness (hard-constraint
//! pass count as primary key) and constraint-aware non-dominated ParetoFit,
//! plus NSGA-II-style stratification helpers.

use super::spec::{Direction, Objective};
use crate::sweep::{CandidateResult, CandidateStatus, ConstraintVerdict, TargetKind};
use serde::Serialize;

/// Fitness (lexicographic, doc ch. 12): hard-constraint pass count as the
/// primary key, objective as the secondary key
/// (direction already folded to larger-is-better). Config-error candidates
/// get hard_pass 0 and score −∞, sinking to the bottom
/// — not silent, not crashing, but bad configs never enter selection.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize)]
pub struct Fitness {
    pub hard_pass: u32,
    pub score: f64,
}

impl Fitness {
    pub(super) fn of(r: &CandidateResult, objective: Option<&Objective>) -> Fitness {
        if matches!(r.status, CandidateStatus::ConfigError(_)) {
            return Fitness {
                hard_pass: 0,
                score: f64::NEG_INFINITY,
            };
        }
        let hard_pass = r
            .target_outcomes
            .iter()
            .filter(|o| o.kind == TargetKind::Hard && o.verdict == ConstraintVerdict::Pass)
            .count() as u32;
        let score = match objective {
            None => 0.0,
            Some(obj) => {
                match r
                    .metric_stats
                    .iter()
                    .find(|(k, _)| *k == obj.metric)
                    .map(|(_, s)| s.mean)
                {
                    Some(v) => match obj.direction {
                        Direction::Maximize => v,
                        Direction::Minimize => -v,
                    },
                    // Metric unavailable (missing from run_metrics): treated
                    // like a config error, sinks to the bottom
                    None => f64::NEG_INFINITY,
                }
            }
        };
        Fitness { hard_pass, score }
    }

    pub(super) fn better(self, other: Fitness) -> bool {
        // Lexicographic: primary key strictly larger, or equal primary key
        // with strictly larger secondary key (no NaN involved; scores are
        // all finite)
        self.hard_pass > other.hard_pass
            || (self.hard_pass == other.hard_pass && self.score > other.score)
    }
}

/// Pareto fitness (lexicographic, doc ch. 12): hard_pass tiers → non-domination
/// rank within a tier (lower rank wins) → crowding distance (larger wins,
/// preserving diversity). Config-error candidates get rank u32::MAX and
/// crowding −∞, sinking to the bottom — same handling as evolutionary mode,
/// not silent, not crashing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParetoFit {
    pub hard_pass: u32,
    pub rank: u32,
    pub crowding: f64,
}

impl ParetoFit {
    /// The individual layer only computes hard_pass; rank / crowding are
    /// computed by [`rank_and_crowd`] at the population level
    /// (rank and crowding are both population-relative quantities).
    pub(super) fn of(r: &CandidateResult, _objectives: &[Objective]) -> ParetoFit {
        if matches!(r.status, CandidateStatus::ConfigError(_)) {
            return ParetoFit {
                hard_pass: 0,
                rank: u32::MAX,
                crowding: f64::NEG_INFINITY,
            };
        }
        let hard_pass = r
            .target_outcomes
            .iter()
            .filter(|o| o.kind == TargetKind::Hard && o.verdict == ConstraintVerdict::Pass)
            .count() as u32;
        ParetoFit {
            hard_pass,
            rank: 0,
            crowding: 0.0,
        }
    }

    /// Objective values (direction already folded to larger-is-better; a
    /// metric that cannot be extracted is recorded as −∞, same as
    /// evolutionary mode).
    pub(super) fn objective_values(r: &CandidateResult, objectives: &[Objective]) -> Vec<f64> {
        objectives
            .iter()
            .map(|obj| {
                match r
                    .metric_stats
                    .iter()
                    .find(|(k, _)| *k == obj.metric)
                    .map(|(_, s)| s.mean)
                {
                    Some(v) => match obj.direction {
                        Direction::Maximize => v,
                        Direction::Minimize => -v,
                    },
                    None => f64::NEG_INFINITY,
                }
            })
            .collect()
    }
}

/// Non-dominated sorting (O(n²), sufficient at population scale): returns the
/// stratum of each candidate (0 = front 0).
/// Domination: not worse on every objective and strictly better on at least
/// one (−∞ participates in comparison; equal values are not strictly better).
fn pareto_ranks(values: &[Vec<f64>]) -> Vec<u32> {
    let n = values.len();
    let mut ranks = vec![0u32; n];
    let mut remaining: Vec<usize> = (0..n).collect();
    let mut front = 0u32;
    while !remaining.is_empty() {
        let mut next = Vec::new();
        for &i in &remaining {
            let dominated = remaining
                .iter()
                .any(|&j| j != i && dominates(&values[j], &values[i]));
            if !dominated {
                next.push(i);
            }
        }
        for &i in &next {
            ranks[i] = front;
        }
        remaining.retain(|i| !next.contains(i));
        front += 1;
    }
    ranks
}

pub(super) fn dominates(a: &[f64], b: &[f64]) -> bool {
    let not_worse = a.iter().zip(b).all(|(x, y)| x >= y);
    let strictly = a.iter().zip(b).any(|(x, y)| x > y);
    not_worse && strictly
}

/// Crowding distance (NSGA-II style, grouped by stratum): after sorting per
/// objective, boundary points are ∞ and interior points accumulate
/// normalized spacings; a single-point stratum is ∞. Used only as a
/// tie-breaking key within a stratum, never affects strata.
fn crowding_distances(values: &[Vec<f64>], ranks: &[u32]) -> Vec<f64> {
    let n = values.len();
    let mut crowd = vec![0.0f64; n];
    let mut by_front: Vec<usize> = Vec::new();
    let mut front = 0u32;
    loop {
        by_front.clear();
        for (i, &r) in ranks.iter().enumerate() {
            if r == front {
                by_front.push(i);
            }
        }
        if by_front.is_empty() {
            break;
        }
        if by_front.len() == 1 {
            crowd[by_front[0]] = f64::INFINITY;
        } else {
            for &i in &by_front {
                crowd[i] = 0.0;
            }
            for (m, _) in values[by_front[0]].iter().enumerate() {
                by_front.sort_by(|&a, &b| {
                    values[a][m]
                        .partial_cmp(&values[b][m])
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let lo = values[by_front[0]][m];
                let hi = values[by_front[by_front.len() - 1]][m];
                crowd[by_front[0]] = f64::INFINITY;
                crowd[by_front[by_front.len() - 1]] = f64::INFINITY;
                let range = hi - lo;
                if range > 0.0 {
                    for w in 1..by_front.len() - 1 {
                        crowd[by_front[w]] +=
                            (values[by_front[w + 1]][m] - values[by_front[w - 1]][m]) / range;
                    }
                }
            }
        }
        front += 1;
    }
    crowd
}

/// Population-level Pareto evaluation: hard_pass tiers → rank + crowding
/// within a tier.
/// Config-error candidates (rank u32::MAX) sink straight to the bottom and
/// do not participate in sorting.
/// Sorting is population-relative: O(n²) per tier (populations are typically
/// dozens; simulation cost dominates).
pub(super) fn rank_and_crowd(
    results: &[CandidateResult],
    objectives: &[Objective],
) -> Vec<ParetoFit> {
    let mut fits: Vec<ParetoFit> = results
        .iter()
        .map(|r| ParetoFit::of(r, objectives))
        .collect();
    let max_pass = fits
        .iter()
        .filter(|f| f.rank != u32::MAX)
        .map(|f| f.hard_pass)
        .max()
        .unwrap_or(0);
    for pass in 0..=max_pass {
        let strata: Vec<usize> = fits
            .iter()
            .enumerate()
            .filter(|(_, f)| f.hard_pass == pass && f.rank != u32::MAX)
            .map(|(i, _)| i)
            .collect();
        if strata.is_empty() {
            continue;
        }
        let values: Vec<Vec<f64>> = strata
            .iter()
            .map(|&i| ParetoFit::objective_values(&results[i], objectives))
            .collect();
        let ranks = pareto_ranks(&values);
        let crowd = crowding_distances(&values, &ranks);
        for (k, &i) in strata.iter().enumerate() {
            fits[i].rank = ranks[k];
            fits[i].crowding = crowd[k];
        }
    }
    fits
}

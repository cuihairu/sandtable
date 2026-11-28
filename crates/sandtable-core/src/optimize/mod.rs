//! Parameter optimization (doc ch. 12 auto-optimization section, Phase 8
//! ignition): upgrades sweeps from "human picks a direction, machine
//! verifies" to "machine finds feasible points in a multidimensional space"
//! — picking up the balance-recommendation leftover that "joint multi-parameter
//! feasible regions need a surrogate or optimizer".
//!
//! Two modes (ruled 2026-10-10, see doc ch. 12 non-objective section):
//!
//! - **Evolutionary algorithm**: initial population sampled uniformly →
//!   tournament selection × per-dimension uniform crossover × uniform mutation
//!   × elite retention. Fitness is **lexicographic** (hard-constraint pass
//!   count as primary key, objective metric as secondary key), not a weighted
//!   score — interpretability first (the same discipline as ranking and
//!   scoring in doc ch. 15);
//! - **Pareto multi-objective** (ruled = constraint-aware non-dominated
//!   sorting): hard_pass tiers → non-domination stratum within a tier
//!   (NSGA-II style) → crowding distance for tie-breaking. Weighted sums were
//!   rejected; the front itself is the answer; "optimal" = the point with
//!   the largest crowding distance on front 0 (the representative point),
//!   with the whole front in [`OptimResult::front0`].
//!
//! Determinism: sampling / selection / crossover / mutation all bind to a
//! stream derived from `base_seed`; same config, same result, independent of
//! thread count (doc ch. 12 discipline). Serial generations are algorithm
//! semantics, not a performance debt; mutation uses uniform perturbation
//! rather than Gaussian — normal randomness belongs to random-function R3
//! staging, and optimization does not reach past its dependency boundary.
//!
//! The Bayesian surrogate has been ruled to be a random forest (GP deferred;
//! doc ch. 12 non-objective section), implemented separately.

mod engine;
mod fitness;
mod ranking;
mod result;
mod spec;

pub use engine::optimize;
pub use fitness::{Fitness, ParetoFit};
pub use result::{GenerationStats, OptimResult};
pub use spec::{Direction, Objective, OptimMode, OptimSpec};

#[cfg(test)]
mod tests;

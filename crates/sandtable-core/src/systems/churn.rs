//! Churn system (doc ch. 13): progression stall → higher churn probability.
//!
//! Phase 1 uses behavioral churn: one Bernoulli verdict per active day, with
//! a raised probability on stall days. The doc's statistical convention —
//! "churn after K consecutive inactive days" — applies to scenarios with no
//! behavior model; here the behavioral flag is authoritative (the report
//! distinguishes the two).

use crate::config::ChurnConfig;

/// Churn probability under the current stall state.
pub fn churn_probability(idle_streak: u32, c: &ChurnConfig) -> f64 {
    if idle_streak >= c.stall_days {
        c.p_stall
    } else {
        c.p_base
    }
}

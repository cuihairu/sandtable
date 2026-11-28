//! Progression and retention config domain: level-up curve, formula slots,
//! churn parameters, training payouts.

use serde::{Deserialize, Serialize};

/// Progression constants.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProgressionConfig {
    /// Xp needed to reach level+1: floor(xp_base * level^xp_pow)
    pub xp_base: i64,
    pub xp_pow: f64,
    /// Per-level-up increments: attack / defense / hp
    pub level_attack_gain: i64,
    pub level_defense_gain: i64,
    pub level_hp_gain: i64,
    /// Gold cost of the first upgrade; thereafter cost *= cost_num / cost_den
    /// (integer chain, deterministic)
    pub upgrade_cost_base: i64,
    pub upgrade_cost_num: i64,
    pub upgrade_cost_den: i64,
    /// Attack increment per upgrade
    pub upgrade_attack_gain: i64,
}

impl Default for ProgressionConfig {
    fn default() -> Self {
        Self {
            xp_base: 60,
            xp_pow: 1.3,
            level_attack_gain: 8,
            level_defense_gain: 3,
            level_hp_gain: 50,
            upgrade_cost_base: 50,
            upgrade_cost_num: 5,
            upgrade_cost_den: 4,
            upgrade_attack_gain: 2,
        }
    }
}

/// Formula slots (doc ch. 07: controlled expressions, compiled at load
/// time).
///
/// Each slot is a bounded expression; see
/// [`crate::formula::XP_NEEDED_VARS`] for the variable whitelist and
/// evaluation order. The defaults reproduce the closed-form implementation
/// of the hard-coded era bit-for-bit in the metrics; validate compiles all
/// slots at load time, exposing syntax / whitelist errors here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FormulaConfig {
    /// Xp needed to reach level+1 (truncated to i64).
    /// Variables: level, xp_base, xp_pow; default `xp_base * level ^ xp_pow`.
    pub xp_needed: String,
}

impl Default for FormulaConfig {
    fn default() -> Self {
        Self {
            xp_needed: "xp_base * level ^ xp_pow".into(),
        }
    }
}

/// Churn mechanics (doc ch. 13: stall → rising churn probability).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChurnConfig {
    /// Normal daily churn probability
    pub p_base: f64,
    /// Stalled-day churn probability (> p_base)
    pub p_stall: f64,
    /// Consecutive active days without power growth before judged stalled
    pub stall_days: u32,
}

impl Default for ChurnConfig {
    fn default() -> Self {
        Self {
            p_base: 0.003,
            p_stall: 0.05,
            stall_days: 2,
        }
    }
}

/// Training payout surface (doc ch. 21 friction #4): the action payout of
/// the `p_training` band per behavior cohort — a growth channel with no
/// combat risk, a stand-in for the "wild-monster grinding loop" for a player
/// who starts at a real low level. Default None = no training loop (old
/// config semantics unchanged); interlocks with p_training, and
/// providing only one side is an error from validate.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TrainingConfig {
    /// Xp payout per training session
    pub xp: i64,
    /// Gold payout per training session
    pub gold: i64,
}

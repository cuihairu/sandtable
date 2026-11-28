//! Gacha config domain (doc ch. 24 R2): pity state machine parameters
//! (soft / hard pity + featured path).

use serde::{Deserialize, Serialize};

/// Gacha pity config surface (doc ch. 24 R2). State machine semantics:
/// the per-pull success rate is
/// `p' = min(1, base_rate + max(0, n − pity_soft_start + 1)·pity_soft_step)`,
/// and when `n ≥ pity_hard > 0`, `p' = 1` (n = pull number, 1-based).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GachaConfig {
    /// Per-pull base hit rate, in (0, 1]
    pub base_rate: f64,
    /// Hard pity: pull pity_hard is guaranteed to hit (0 = none)
    pub pity_hard: u64,
    /// Soft pity start: the first pull number granted a probability bonus
    /// (1-based; pull n's increment = max(0, n − start + 1)·step; matches the
    /// official published "soft pity from pull N onward"; with
    /// pity_soft_step ≤ 0 soft pity is entirely inactive)
    pub pity_soft_start: u64,
    /// Per-pull probability increment after the start point (0 = no soft
    /// pity)
    pub pity_soft_step: f64,
    /// Probability that a 5★ hit is "the chosen target / UP card"
    /// (0 = no target concept, e.g. the standard pool).
    /// - Character banner 0.5 (50/50, one UP card); weapon banner 0.375
    ///   (dual UP at 37.5% each, one chosen weapon), so dual-UP total =
    ///   2 × featured_rate = 0.75 (no 50/50); standard pool 0.
    /// - Affects only the "hit-then-is-it-the-target" stratification, not
    ///   the 5★ rate surface (the featured path does not move CRN keys;
    ///   under the same key streams the 5★ pull-count distribution is
    ///   identical to no featured path).
    #[serde(default, skip_serializing_if = "featured_rate_is_default")]
    pub featured_rate: f64,
    /// Featured path: once this many consecutive "off-target" 5★ pulls
    /// accumulate, the next 5★ is guaranteed to be the chosen target
    /// (0 = no featured path). Character banner 1 (UP guaranteed after
    /// losing the 50/50); weapon banner 1 since Version 5.0 (previously 2,
    /// worst case 240 pulls); standard pool 0. Only takes effect together
    /// with featured_rate > 0.
    #[serde(default, skip_serializing_if = "featured_guarantee_is_default")]
    pub featured_guarantee: u64,
}

/// The featured_rate default 0.0 stays out of canonical JSON (so old
/// configs keep their config_hash).
fn featured_rate_is_default(v: &f64) -> bool {
    *v == 0.0
}

/// The featured_guarantee default 0 stays out of canonical JSON (so old
/// configs keep their config_hash).
fn featured_guarantee_is_default(v: &u64) -> bool {
    *v == 0
}

impl Default for GachaConfig {
    fn default() -> Self {
        Self {
            base_rate: 0.02,
            pity_hard: 0,
            pity_soft_start: 0,
            pity_soft_step: 0.0,
            featured_rate: 0.0,
            featured_guarantee: 0,
        }
    }
}

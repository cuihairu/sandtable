//! Simulation config (doc ch. 03/07: Model and Scenario are separated; the
//! YAML surface lives in [`crate::scenario`]).
//!
//! Partial-override semantics: each config section has container-level
//! `#[serde(default)]`, and missing fields fall back to that struct's
//! `Default` (domain defaults, non-zero values); defaults are therefore
//! centralized in each `impl Default`, and any section / field omitted from
//! YAML still yields consistent domain defaults.
//!
//! Modules are split by domain: limits (cohorts and shared caps) / combat /
//! loot / gacha / behavior / progression / validate (per-domain validation);
//! this file keeps only the compiled artifact SimConfig and config_hash. All
//! public types are re-exported through here via `pub use`, keeping the
//! `core::config::*` paths unchanged.

mod behavior;
mod combat;
mod gacha;
mod limits;
mod loot;
mod progression;
mod validate;

#[cfg(test)]
#[path = "tests.rs"]
mod config_tests;

pub use behavior::{ActorBehaviorConfig, BehaviorConfig};
pub use combat::{CombatConfig, DamageModel, DungeonConfig, TierRow, WarriorConfig};
pub use gacha::GachaConfig;
pub use limits::{
    Cohort, COHORT_COUNT, MAX_ECONOMY_VALUE, MAX_GACHA_PULLS, MAX_SESSIONS_PER_DAY, MAX_SIM_DIM,
    MAX_SIM_SCALE, MAX_SWEEP_REPLICATES, MIN_GACHA_BASE_RATE, MIN_GACHA_TARGET_RATE,
};
pub use loot::{LootConfig, LootReward, LootTableConfig};
pub use progression::{ChurnConfig, FormulaConfig, ProgressionConfig, TrainingConfig};
pub use validate::validate;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Simulation config (internal compiled artifact). Both the scenario and
/// model sections of YAML map here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    // ---- scenario section (doc ch. 03: experiment environment) ----
    pub players: u32,
    pub days: u32,
    /// Base seed (seed of replicate r = base_seed + r)
    pub base_seed: u64,
    /// Cohort weights (casual/core/whale in order; derived from
    /// population_mix)
    pub cohort_weights: [f64; COHORT_COUNT],
    // ---- model section (doc ch. 03: the game itself) ----
    pub warrior: WarriorConfig,
    /// Whale growth multiplier (gold / xp gain ×N); no monetization
    /// semantics (doc ch. 13)
    pub whale_gain_mult: i64,
    pub combat: CombatConfig,
    pub dungeon: DungeonConfig,
    pub behavior: BehaviorConfig,
    /// Training payout surface (default None = no training loop)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub training: Option<TrainingConfig>,
    pub progression: ProgressionConfig,
    pub formulas: FormulaConfig,
    pub churn: ChurnConfig,
    /// Loot weighted tables (doc ch. 24 R1; default None = no loot table
    /// configured)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loot: Option<LootConfig>,
    /// Gacha pity (doc ch. 24 R2; default None = no gacha system)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gacha: Option<GachaConfig>,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            players: 10_000,
            days: 30,
            base_seed: 12345,
            cohort_weights: [0.60, 0.30, 0.10],
            warrior: WarriorConfig::default(),
            whale_gain_mult: 2,
            combat: CombatConfig::default(),
            dungeon: DungeonConfig::default(),
            behavior: BehaviorConfig::default(),
            training: Some(TrainingConfig { xp: 400, gold: 150 }),
            progression: ProgressionConfig::default(),
            formulas: FormulaConfig::default(),
            churn: ChurnConfig::default(),
            loot: None,
            gacha: None,
        }
    }
}

/// Canonicalized config_hash: serde's stable field ordering in the
/// serialized form → SHA-256 hex. The same config (including key-order-
/// independent semantics) yields the same hash; YAML key-order / comment
/// differences are eliminated when deserializing into the struct
/// (doc ch. 07).
pub fn config_hash(cfg: &SimConfig) -> String {
    let json = serde_json::to_string(cfg).expect("SimConfig 序列化不会失败");
    let digest = Sha256::digest(json.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

/// Seed of replicate r (0-based).
pub fn replicate_seed(base_seed: u64, replicate: u32) -> u64 {
    base_seed.wrapping_add(replicate as u64)
}

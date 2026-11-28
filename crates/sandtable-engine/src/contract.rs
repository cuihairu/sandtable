//! Engine-agnostic JSON contract: structure definitions and exporter.
//!
//! The contract surface carries only the sandtable's **semantic layer**
//! (design doc §3.1: numeric tables, formulas / curves, loot tables, gacha
//! config, behavior config); engine-side concepts such as UI / layout /
//! animation are not exported.
//!
//! Export disciplines:
//! - **Effective values exported**: scalars with unambiguous defaults are
//!   always exported as their effective values (e.g. `damage_model` default →
//!   `"difference"`, `ratio_k` default → `1.0`), so consumers need not copy
//!   the sandtable default table;
//! - **Inline rewards fall back to geometry**: when a tier-table row's
//!   `gold / xp` is absent, export the rounded value of
//!   `reward_gold · reward_gold_growth^tier` (same formula as core's
//!   `monster_of`); the engine side receives integers with no formula to copy;
//! - **Determinism**: field order = struct declaration order, BTreeMap key
//!   order fixed — consistent with core's determinism discipline.

use std::collections::BTreeMap;

use sandtable_core::config::{SimConfig, TierRow};
use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Contract semantic version (design doc §3.2: semantic changes are
/// additive; removals / meaning changes require a major bump).
pub const SCHEMA_VERSION: &str = "0.1.0";

/// Contract file kind marker (distinguishes it from backflow files).
pub const KIND_CONTRACT: &str = "sandtable-engine-contract";

/// Backflow file kind marker.
pub const KIND_BACKFLOW: &str = "sandtable-engine-backflow";

/// Contract / backflow file extension (`.engine.json`).
pub const FILE_EXTENSION: &str = "engine.json";

/// Contract top level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineContract {
    /// File kind marker, always [`KIND_CONTRACT`].
    pub kind: String,
    /// Contract semantic version, currently [`SCHEMA_VERSION`].
    pub schema_version: String,
    /// Sandtable config hash (full scenario + model), letting the engine side
    /// point back to the sandtable run result.
    pub config_hash: String,
    /// Semantic-layer model.
    pub model: ModelContract,
}

/// Semantic-layer model (corresponds to the model section of `SimConfig`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelContract {
    /// Player starting values.
    pub warrior: WarriorContract,
    /// Whale cohort gain multiplier (gold / XP earned ×N).
    pub whale_gain_mult: i64,
    /// Combat values.
    pub combat: CombatContract,
    /// Dungeon / monster tiers.
    pub dungeon: DungeonContract,
    /// Behavior probabilities (per cohort).
    pub behavior: BehaviorContract,
    /// Training reward surface (None default = no training loop).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub training: Option<TrainingContract>,
    /// Progression / upgrade values.
    pub progression: ProgressionContract,
    /// Formula slots (controlled expression text).
    pub formula: FormulaContract,
    /// Churn mechanics.
    pub churn: ChurnContract,
    /// Weighted loot tables (None default = no loot table configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loot: Option<LootContract>,
    /// Gacha pity (None default = no gacha system).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gacha: Option<GachaContract>,
}

/// Player starting values.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WarriorContract {
    pub attack: i64,
    pub defense: i64,
    pub hp: i64,
}

/// Combat values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CombatContract {
    /// Player hit probability.
    pub p_hit: f64,
    /// Monster hit probability.
    pub p_hit_monster: f64,
    /// Damage variation half-width.
    pub dmg_var: i64,
    /// Maximum rounds.
    pub max_rounds: u32,
    /// Damage model convention (effective value: `"difference"` | `"ratio"`).
    pub damage_model: String,
    /// Ratio-model scale parameter (effective value; defaults to 1.0 when
    /// the convention is not ratio).
    pub ratio_k: f64,
}

/// Dungeon / monster tiers (geometry parameters always exported; when a
/// tier table exists, rows with effective values are attached).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DungeonContract {
    /// Number of tiers (0-based).
    pub tiers: u32,
    /// Tier-0 monster hp.
    pub m_hp: i64,
    /// Tier-0 monster attack.
    pub m_attack: i64,
    /// Tier-0 monster defense.
    pub m_defense: i64,
    /// Per-tier growth multiplier.
    pub tier_growth: f64,
    /// Tier-0 gold reward.
    pub reward_gold: i64,
    /// Tier-0 XP reward.
    pub reward_xp: i64,
    /// Per-tier gold growth rate.
    pub reward_gold_growth: f64,
    /// Per-tier XP growth rate.
    pub reward_xp_growth: f64,
    /// Explicit tier table (row gold / xp already rounded to effective
    /// values via the geometric fallback).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier_table: Option<Vec<TierRowContract>>,
}

/// One row of per-tier monster values (effective values).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TierRowContract {
    pub hp: i64,
    pub attack: i64,
    pub defense: i64,
    /// Gold reward for this tier (effective value).
    pub gold: i64,
    /// XP reward for this tier (effective value).
    pub xp: i64,
}

/// Behavior probabilities (per cohort).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviorContract {
    pub casual: ActorBehaviorContract,
    pub core: ActorBehaviorContract,
    pub whale: ActorBehaviorContract,
}

/// Behavior probabilities for a single cohort.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorBehaviorContract {
    pub sessions_int: u32,
    pub sessions_frac: f64,
    pub p_dungeon: f64,
    pub p_upgrade: f64,
    pub p_training: f64,
}

/// Training reward surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrainingContract {
    pub xp: i64,
    pub gold: i64,
}

/// Progression / upgrade values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressionContract {
    pub xp_base: i64,
    pub xp_pow: f64,
    pub level_attack_gain: i64,
    pub level_defense_gain: i64,
    pub level_hp_gain: i64,
    pub upgrade_cost_base: i64,
    pub upgrade_cost_num: i64,
    pub upgrade_cost_den: i64,
    pub upgrade_attack_gain: i64,
}

/// Formula slots (controlled expression text; variable whitelist is in the
/// sandtable's formula section).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormulaContract {
    pub xp_needed: String,
}

/// Churn mechanics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChurnContract {
    pub p_base: f64,
    pub p_stall: f64,
    pub stall_days: u32,
}

/// Loot settlement config (tables + victory binding + item amounts; key
/// order fixed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LootContract {
    pub rate_mult: f64,
    pub on_victory: String,
    pub tables: BTreeMap<String, LootTableContract>,
    pub rewards: BTreeMap<String, LootRewardContract>,
}

/// Item weights for one loot table (item name → weight; key order fixed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LootTableContract {
    pub weights: BTreeMap<String, f64>,
}

/// Reward amounts for one loot item (table entry → amount; key order fixed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LootRewardContract {
    pub gold: i64,
    pub xp: i64,
}

/// Gacha pity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GachaContract {
    pub base_rate: f64,
    pub pity_hard: u64,
    pub pity_soft_start: u64,
    pub pity_soft_step: f64,
}

/// Geometric fallback with truncation (same formula as core's `monster_of`:
/// `base · growth^tier`, truncated).
fn tier_reward(base: i64, growth: f64, tier: usize) -> i64 {
    (base as f64 * growth.powi(tier as i32)) as i64
}

/// Export the contract (design doc §3.4: run the same `validate_config`
/// validation before exporting).
///
/// Never produce a contract the sandtable itself could not run; validation
/// failures are forwarded as `core::Error`.
pub fn export(cfg: &SimConfig) -> Result<EngineContract> {
    sandtable_core::config::validate(cfg)?;
    Ok(EngineContract {
        kind: KIND_CONTRACT.into(),
        schema_version: SCHEMA_VERSION.into(),
        config_hash: sandtable_core::config::config_hash(cfg),
        model: ModelContract::export(cfg),
    })
}

impl ModelContract {
    fn export(cfg: &SimConfig) -> Self {
        Self {
            warrior: WarriorContract {
                attack: cfg.warrior.attack,
                defense: cfg.warrior.defense,
                hp: cfg.warrior.hp,
            },
            whale_gain_mult: cfg.whale_gain_mult,
            combat: CombatContract {
                p_hit: cfg.combat.p_hit,
                p_hit_monster: cfg.combat.p_hit_monster,
                dmg_var: cfg.combat.dmg_var,
                max_rounds: cfg.combat.max_rounds,
                damage_model: match cfg.combat.damage_model {
                    Some(sandtable_core::config::DamageModel::Ratio) => "ratio",
                    _ => "difference",
                }
                .into(),
                ratio_k: cfg.combat.ratio_k,
            },
            dungeon: DungeonContract::export(cfg),
            behavior: BehaviorContract {
                casual: ActorBehaviorContract::export(&cfg.behavior.casual),
                core: ActorBehaviorContract::export(&cfg.behavior.core),
                whale: ActorBehaviorContract::export(&cfg.behavior.whale),
            },
            training: cfg.training.map(|t| TrainingContract {
                xp: t.xp,
                gold: t.gold,
            }),
            progression: ProgressionContract {
                xp_base: cfg.progression.xp_base,
                xp_pow: cfg.progression.xp_pow,
                level_attack_gain: cfg.progression.level_attack_gain,
                level_defense_gain: cfg.progression.level_defense_gain,
                level_hp_gain: cfg.progression.level_hp_gain,
                upgrade_cost_base: cfg.progression.upgrade_cost_base,
                upgrade_cost_num: cfg.progression.upgrade_cost_num,
                upgrade_cost_den: cfg.progression.upgrade_cost_den,
                upgrade_attack_gain: cfg.progression.upgrade_attack_gain,
            },
            formula: FormulaContract {
                xp_needed: cfg.formulas.xp_needed.clone(),
            },
            churn: ChurnContract {
                p_base: cfg.churn.p_base,
                p_stall: cfg.churn.p_stall,
                stall_days: cfg.churn.stall_days,
            },
            loot: cfg.loot.as_ref().map(|l| LootContract {
                rate_mult: l.rate_mult,
                on_victory: l.on_victory.clone(),
                tables: l
                    .tables
                    .iter()
                    .map(|(name, table)| {
                        (
                            name.clone(),
                            LootTableContract {
                                weights: table.weights.clone(),
                            },
                        )
                    })
                    .collect(),
                rewards: l
                    .rewards
                    .iter()
                    .map(|(name, r)| {
                        (
                            name.clone(),
                            LootRewardContract {
                                gold: r.gold,
                                xp: r.xp,
                            },
                        )
                    })
                    .collect(),
            }),
            gacha: cfg.gacha.as_ref().map(|g| GachaContract {
                base_rate: g.base_rate,
                pity_hard: g.pity_hard,
                pity_soft_start: g.pity_soft_start,
                pity_soft_step: g.pity_soft_step,
            }),
        }
    }
}

impl DungeonContract {
    fn export(cfg: &SimConfig) -> Self {
        let d = &cfg.dungeon;
        // Inline gold / xp fall back to geometry when absent, truncated to
        // effective values (same formula as core monster_of)
        let tier_table = d.tier_table.as_ref().map(|rows| {
            rows.iter()
                .enumerate()
                .map(
                    |(
                        tier,
                        TierRow {
                            hp,
                            attack,
                            defense,
                            gold,
                            xp,
                        },
                    )| TierRowContract {
                        hp: *hp,
                        attack: *attack,
                        defense: *defense,
                        gold: gold.unwrap_or_else(|| {
                            tier_reward(d.reward_gold, d.reward_gold_growth, tier)
                        }),
                        xp: xp
                            .unwrap_or_else(|| tier_reward(d.reward_xp, d.reward_xp_growth, tier)),
                    },
                )
                .collect()
        });
        Self {
            tiers: d.tiers,
            m_hp: d.m_hp,
            m_attack: d.m_attack,
            m_defense: d.m_defense,
            tier_growth: d.tier_growth,
            reward_gold: d.reward_gold,
            reward_xp: d.reward_xp,
            reward_gold_growth: d.reward_gold_growth,
            reward_xp_growth: d.reward_xp_growth,
            tier_table,
        }
    }
}

impl ActorBehaviorContract {
    fn export(cfg: &sandtable_core::config::ActorBehaviorConfig) -> Self {
        Self {
            sessions_int: cfg.sessions_int,
            sessions_frac: cfg.sessions_frac,
            p_dungeon: cfg.p_dungeon,
            p_upgrade: cfg.p_upgrade,
            p_training: cfg.p_training,
        }
    }
}

/// Contract serialization (stable field order; for consumers writing files).
impl EngineContract {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("契约为纯数据结构,序列化不会失败")
    }
}

/// Convenience entry point for tests and scripts.
pub fn export_json(cfg: &SimConfig) -> Result<String> {
    Ok(export(cfg)?.to_json())
}

/// YAML scenario → contract (loaded through `core::scenario::load_str` for
/// the same loading semantics).
pub fn export_from_yaml(yaml: &str) -> Result<EngineContract> {
    let cfg = sandtable_core::scenario::load_str(yaml)?;
    export(&cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_reward_matches_core_formula() {
        // core monster_of: reward_gold · reward_gold_growth^tier, truncated
        assert_eq!(tier_reward(1400, 1.26, 0), 1400);
        assert_eq!(
            tier_reward(1400, 1.26, 7),
            (1400.0 * 1.26f64.powi(7)) as i64
        );
        assert_eq!(
            tier_reward(1080, 1.31, 7),
            (1080.0 * 1.31f64.powi(7)) as i64
        );
    }
}

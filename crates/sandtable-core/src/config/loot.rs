//! Loot config domain (doc ch. 24 R1): weighted tables + payout amounts,
//! two-way reconciliation at load time.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::SimConfig;

/// Loot weighted table (doc ch. 24 R1): item name → weight.
///
/// Weights are shape parameters: compiled at load time into a CDF prefix
/// sum (`crate::rng::WeightedTable`), not fed into the numeric channel
/// (same precedent as [`DungeonConfig::tier_table`]; shape changes go
/// through YAML edits). Table and item names use `BTreeMap` — key order is
/// deterministic, config_hash stays stable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootTableConfig {
    pub weights: BTreeMap<String, f64>,
}

/// Loot item payout amounts (docs/loot-settlement-design.md): item name →
/// gold / xp produced, floored to integers after multiplying by
/// `rate_mult`. Structural parameter (tier_table precedent), not fed into
/// the numeric channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootReward {
    #[serde(default)]
    pub gold: i64,
    #[serde(default)]
    pub xp: i64,
}

/// Loot config surface (doc ch. 24 R1; settlement semantics in
/// docs/loot-settlement-design.md).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LootConfig {
    /// Global drop-rate multiplier: **multiplies the amount of loot output**
    /// (gold / xp amounts), never changes table shape, so distribution
    /// tests do not involve it; numeric slot, sweepable
    pub rate_mult: f64,
    /// Name of the table drawn on each battle victory (must point at an
    /// existing table in `tables`)
    pub on_victory: String,
    /// Table name → weighted table
    pub tables: BTreeMap<String, LootTableConfig>,
    /// Item name → payout amounts; every weight entry of every table must
    /// have a definition, and dead entries are rejected
    pub rewards: BTreeMap<String, LootReward>,
}

impl Default for LootConfig {
    fn default() -> Self {
        Self {
            rate_mult: 1.0,
            on_victory: String::new(),
            tables: BTreeMap::new(),
            rewards: BTreeMap::new(),
        }
    }
}

impl LootConfig {
    /// Whether there is a **drawable** gold-type loot reward.
    /// `loot_gold_per_player` measures only the gold slice: 0 is a measured
    /// value when gold rewards exist; the convention is unavailable for
    /// pure-xp / unconfigured loot. Only the `on_victory`-named table is
    /// counted — loot is drawn only from that table (sim.rs), so a gold
    /// reward on a non-victory table (never drawn) is not a measurable
    /// convention, and a pure structural zero must never masquerade as a
    /// measured value.
    pub fn has_gold_reward(&self) -> bool {
        self.tables.get(&self.on_victory).is_some_and(|table| {
            table.weights.iter().any(|(name, w)| {
                // A weight-0 entry is never drawable (the draw layer
                // samples by weight): a gold reward hung on a weight-0
                // entry never produces anything, so it is not a measurable
                // convention (2026-11-05 audit).
                *w > 0.0 && self.rewards.get(name).is_some_and(|r| r.gold > 0)
            })
        })
    }
}

impl SimConfig {
    /// Whether `loot_gold_per_player` is measurable: a gold-type loot reward
    /// exists (not just whether the loot section is present — with pure-xp
    /// drops the gold values are all 0 and this KPI has no gold convention).
    pub fn loot_gold_measurable(&self) -> bool {
        self.loot.as_ref().is_some_and(LootConfig::has_gold_reward)
    }
}

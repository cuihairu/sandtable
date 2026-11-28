//! Combat and dungeon config domain: the three character stats, the damage
//! convention (difference / ratio), and the monster tier table.

use serde::{Deserialize, Serialize};

/// Initial character stats (the warrior entity from the doc ch. 03 Model
/// example; attack is the parameter swept in A/B).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WarriorConfig {
    pub attack: i64,
    pub defense: i64,
    pub hp: i64,
}

impl Default for WarriorConfig {
    /// Must share its source of truth with `SimConfig::default()`.
    /// derive(Default) gives all zeros, but this section loads under the
    /// "partial override section, remaining fields fall back to defaults"
    /// contract — all zeros would silently zero defense / hp when YAML only
    /// sets `model.warrior.attack` (one-point invincibility).
    fn default() -> Self {
        Self {
            attack: 100,
            defense: 80,
            hp: 1000,
        }
    }
}

/// Combat damage convention (doc ch. 21 friction #1).
///
/// `difference` (default): `dmg = attack − defense + var`, floored at 1 —
/// clamped to 1 when attack is far below defense; `ratio`:
/// `dmg = ratio_k·attack/(attack + defense) + var`, where a weaker attacker
/// against a stronger defender sees damage taper proportionally with no
/// floor (an external ratio formula can be copied verbatim, with no
/// equivalent conversion needed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DamageModel {
    Difference,
    Ratio,
}

/// Combat numeric constants (not swept in this profile).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CombatConfig {
    /// Player hit probability
    pub p_hit: f64,
    /// Monster hit probability
    pub p_hit_monster: f64,
    /// Damage jitter half-width: damage ± dmg_var
    pub dmg_var: i64,
    /// Max rounds (over this is a loss; corresponds to rng::MAX_ROUND_SLOTS)
    pub max_rounds: u32,
    /// Damage convention: defaults to difference (old configs never change
    /// semantics silently; an explicit value is required to switch)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage_model: Option<DamageModel>,
    /// Ratio-convention proportionality parameter:
    /// dmg = ratio_k·attack/(attack+defense).
    /// Registry numeric parameter (sweepable); only takes effect under the
    /// ratio convention, and validate errors when it is provided without
    /// switching the convention (guards against sweeping a dead parameter)
    #[serde(skip_serializing_if = "ratio_k_is_default")]
    pub ratio_k: f64,
}

/// The ratio_k default 1.0 stays out of canonical JSON (so old configs keep
/// their config_hash).
fn ratio_k_is_default(v: &f64) -> bool {
    *v == 1.0
}

impl Default for CombatConfig {
    fn default() -> Self {
        Self {
            p_hit: 0.85,
            p_hit_monster: 0.85,
            dmg_var: 10,
            max_rounds: crate::rng::MAX_ROUND_SLOTS,
            damage_model: None,
            ratio_k: 1.0,
        }
    }
}

/// One row of per-tier monster stats (`tier_table` mode, doc ch. 21:
/// explicit per-tier array).
///
/// When `gold / xp` are missing, that tier's output falls back to the
/// geometric ladder (tier 0 × the respective growth rate) — convenient for
/// expressing just the three-dimensional stat shapes while output still
/// follows the anchor geometry.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TierRow {
    pub hp: i64,
    pub attack: i64,
    pub defense: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gold: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xp: Option<i64>,
}

/// Monster / dungeon tier constants.
///
/// The stat shape is one of two: an explicit per-tier table (`tier_table`,
/// which overrides the geometric derivation when given) or a geometric
/// derivation of tier 0 × growth rate; the payout (gold / xp) growth rates
/// are independent (doc ch. 21 friction #2/#3: reward and xp curves grow at
/// different rates, and the three-dimensional shape is rotatable).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "DungeonConfigRaw")]
pub struct DungeonConfig {
    /// Tier count (starting at 0)
    pub tiers: u32,
    /// Tier-0 monster: hp / attack / defense
    pub m_hp: i64,
    pub m_attack: i64,
    pub m_defense: i64,
    /// Per-tier growth multiplier (same multiplier for hp / attack / defense)
    pub tier_growth: f64,
    /// Tier-0 payout: gold / xp (grows per tier by its own growth rate)
    pub reward_gold: i64,
    pub reward_xp: i64,
    /// Gold per-tier growth rate
    pub reward_gold_growth: f64,
    /// Xp per-tier growth rate
    pub reward_xp_growth: f64,
    /// Explicit per-tier table (length must equal tiers; enforced by
    /// `validate`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier_table: Option<Vec<TierRow>>,
}

impl Default for DungeonConfig {
    fn default() -> Self {
        Self {
            tiers: 8,
            m_hp: 250,
            // Monster attack/defense noticeably above the player's initial
            // values: low progression cannot clear it, and tiers unlock one
            // by one as the player levels up — win rate vs initial attack
            // forms a "rise → plateau → saturation" gradient, not a 0/100
            // bimodal split
            m_attack: 160,
            m_defense: 150,
            tier_growth: 1.3,
            reward_gold: 40,
            reward_xp: 45,
            reward_gold_growth: 1.4,
            reward_xp_growth: 1.4,
            tier_table: None,
        }
    }
}

/// Deserialization intermediate: carries the legacy field `reward_growth`
/// (before the split, gold / xp shared one growth rate). Old configs load
/// with unchanged semantics (applied to both new fields); explicit new
/// fields take precedence over the legacy field.
#[derive(Debug, Deserialize)]
#[serde(default)]
struct DungeonConfigRaw {
    tiers: u32,
    m_hp: i64,
    m_attack: i64,
    m_defense: i64,
    tier_growth: f64,
    reward_gold: i64,
    reward_xp: i64,
    reward_gold_growth: Option<f64>,
    reward_xp_growth: Option<f64>,
    reward_growth: Option<f64>,
    tier_table: Option<Vec<TierRow>>,
}

impl Default for DungeonConfigRaw {
    fn default() -> Self {
        let d = DungeonConfig::default();
        Self {
            tiers: d.tiers,
            m_hp: d.m_hp,
            m_attack: d.m_attack,
            m_defense: d.m_defense,
            tier_growth: d.tier_growth,
            reward_gold: d.reward_gold,
            reward_xp: d.reward_xp,
            reward_gold_growth: None,
            reward_xp_growth: None,
            reward_growth: None,
            tier_table: None,
        }
    }
}

impl From<DungeonConfigRaw> for DungeonConfig {
    fn from(r: DungeonConfigRaw) -> Self {
        let legacy = r.reward_growth;
        Self {
            tiers: r.tiers,
            m_hp: r.m_hp,
            m_attack: r.m_attack,
            m_defense: r.m_defense,
            tier_growth: r.tier_growth,
            reward_gold: r.reward_gold,
            reward_xp: r.reward_xp,
            reward_gold_growth: r.reward_gold_growth.or(legacy).unwrap_or(1.4),
            reward_xp_growth: r.reward_xp_growth.or(legacy).unwrap_or(1.4),
            tier_table: r.tier_table,
        }
    }
}

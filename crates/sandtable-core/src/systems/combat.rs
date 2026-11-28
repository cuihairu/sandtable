//! Combat system: resolved settlement (doc ch. 05).
//!
//! One battle is one event: internally it advances by rounds, but it is not
//! a fixed tick — there is no timeline, only a round index. The MVP needs no
//! frame-level mechanics; one settlement yields win/loss and rewards.
//!
//! Keyed-random convention: in battle k (k = battle_index), round r, the
//! player-side key is `k * ROUND_STRIDE + r`, the monster-side key is
//! `k * ROUND_STRIDE + MAX_ROUND_SLOTS + r` (hit and damage are different
//! purposes). Therefore a change in earlier battles' round counts cannot
//! shift later battles' random paths, and player / monster key spaces stay
//! disjoint (doc ch. 06).

use crate::config::{DamageModel, SimConfig};
use crate::rng::{DayRng, Purpose, MAX_ROUND_SLOTS};

/// Key space occupied by one battle: MAX_ROUND_SLOTS each for player and
/// monster.
const ROUND_STRIDE: u32 = 2 * MAX_ROUND_SLOTS;

/// Per-strike damage (doc ch. 21 friction #1, both conventions): difference
/// = attack − defense + var; ratio = ratio_k·attack/(attack + defense) + var.
/// Both floor at 1 with variance added at the same point; the ratio
/// convention composes in f64 and only then truncates (two truncations would
/// systematically bias damage low).
fn strike_damage(cfg: &SimConfig, attack: i64, defense: i64, var: i64) -> i64 {
    let c = &cfg.combat;
    match c.damage_model {
        Some(DamageModel::Ratio) => {
            // Keep the addition in the f64 domain: extreme derived values
            // (attack approaching i64::MAX) would overflow an i64 addition;
            // f64 does not overflow and the convention stays unchanged
            // (ST-AUD-15)
            ((c.ratio_k * attack as f64 / (attack as f64 + defense as f64) + var as f64) as i64)
                .max(1)
        }
        // Saturating arithmetic for the difference convention too: both the
        // subtraction and the addition can hit a boundary
        _ => attack.saturating_sub(defense).saturating_add(var).max(1),
    }
}

/// Tier-t monster stats (derived from config; t starts at 0).
#[derive(Debug, Clone)]
pub struct Monster {
    pub tier: u32,
    pub hp: i64,
    pub attack: i64,
    pub defense: i64,
    pub gold: i64,
    pub xp: i64,
}

/// Compute the tier-th monster from config.
///
/// Two numeric shapes (doc ch. 21): when `tier_table` is given, values are
/// read per tier and missing in-row rewards fall back to the geometric
/// series; otherwise stats derive geometrically from tier 0 × growth rate.
/// In table mode an out-of-range tier (tier ≥ table length) also falls back
/// to the geometric derivation, as a safety net for callers outside
/// `validate`.
pub fn monster_of(cfg: &SimConfig, tier: u32) -> Monster {
    let d = &cfg.dungeon;
    if let Some(rows) = &d.tier_table {
        if let Some(r) = rows.get(tier as usize) {
            let rg = d.reward_gold_growth.powi(tier as i32);
            let rx = d.reward_xp_growth.powi(tier as i32);
            return Monster {
                tier,
                hp: r.hp,
                attack: r.attack,
                defense: r.defense,
                gold: r.gold.unwrap_or((d.reward_gold as f64 * rg) as i64),
                xp: r.xp.unwrap_or((d.reward_xp as f64 * rx) as i64),
            };
        }
    }
    let g = d.tier_growth.powi(tier as i32);
    let rg = d.reward_gold_growth.powi(tier as i32);
    let rx = d.reward_xp_growth.powi(tier as i32);
    Monster {
        tier,
        hp: (d.m_hp as f64 * g) as i64,
        attack: (d.m_attack as f64 * g) as i64,
        defense: (d.m_defense as f64 * g) as i64,
        gold: (d.reward_gold as f64 * rg) as i64,
        xp: (d.reward_xp as f64 * rx) as i64,
    }
}

/// Monster composite power (same convention as Actor::power_of; for tests
/// and future systems' reference).
pub fn monster_power(m: &Monster) -> i64 {
    m.attack * 2 + m.defense + m.hp / 10
}

/// Player tier pick: from the highest tier downward, take the first tier
/// satisfying two deterministic estimate conditions:
/// ① expected clear rounds (guaranteed-hit convention) ≤
///    [`CLEAR_BUDGET_ROUNDS`] (no timeout grind);
/// ② expected incoming damage (factoring monster hit rate) ≤ 80% of hp
///    (no suicide run).
/// If none qualify, fall back to tier 0. Estimates use expected values and
/// consume no random numbers, preserving determinism.
pub fn pick_tier(attack: i64, defense: i64, hp: i64, cfg: &SimConfig) -> u32 {
    let ratio = matches!(cfg.combat.damage_model, Some(DamageModel::Ratio));
    for t in (0..cfg.dungeon.tiers).rev() {
        let m = monster_of(cfg, t);
        // Expected-value convention (guaranteed hit, zero variance) matches
        // settle_battle: the ratio convention also floors at 1 (a weak
        // attacker still deals some damage, rounds stay finite); the
        // difference convention floors incoming damage at 0 (cannot pierce
        // = zero incoming damage)
        let dmg_out = if ratio {
            // The denominator follows the same convention as strike_damage
            // (2026-11-15 review): both add in f64 before dividing. Level-up
            // gains can push attack/defense to the i64 boundary; the intake
            // gate does not include level_*_gain. If this site switched to
            // saturating i64 addition, huge values would be clamped to
            // i64::MAX while the f64 side kept growing, so estimated damage
            // would diverge systematically from actual damage
            // (attack=i64::MAX, defense≈1e15, ratio_k=10: estimated 10 vs
            // actual 9 — a 200-hp monster looks clearable in 20 rounds
            // instead of 23, letting tier pick break the round budget)
            ((cfg.combat.ratio_k * attack as f64 / (attack as f64 + m.defense as f64)) as i64)
                .max(1)
        } else {
            attack.saturating_sub(m.defense).max(1)
        };
        let rounds = ceil_div(m.hp, dmg_out);
        if rounds > CLEAR_BUDGET_ROUNDS {
            continue;
        }
        let dmg_in = if ratio {
            // Same convention as dmg_out: denominator sums in f64, see above
            // (2026-11-15)
            ((cfg.combat.ratio_k * m.attack as f64 / (m.attack as f64 + defense as f64)) as i64)
                .max(1)
        } else {
            m.attack.saturating_sub(defense).max(0)
        };
        if dmg_in > 0 {
            let incoming = (rounds as f64 * cfg.combat.p_hit_monster * dmg_in as f64) as i64;
            // "80% of hp" uses an exact integer formula: divide first, then
            // add the remainder — the product never enters the i64 domain.
            // hp can reach the i64 boundary (saturating level hp gains);
            // saturating multiplication would truncate the product first:
            // at hp=i64::MAX the threshold becomes 922337203685477580
            // instead of 7378697629483820645, making the incoming-damage
            // guard systematically too strict and judging a legal top-tier
            // pick suicidal (2026-11-15)
            let threshold = hp / 10 * 8 + (hp % 10) * 8 / 10;
            if incoming > threshold {
                continue;
            }
        }
        return t;
    }
    0
}

/// Clear-round budget for tier selection (well below max_rounds to leave
/// headroom for hit variance).
pub const CLEAR_BUDGET_ROUNDS: u32 = 20;

/// Ceiling division. Divide first, then add the remainder (not `a + b - 1`:
/// for huge a/b the sum overflows i64); saturate when the quotient exceeds
/// u32::MAX — the caller treats this as "too many rounds → discard tier",
/// rather than wrapping into a small round count that would distort tier
/// selection (2026-11-12 audit-remediation batch P1).
fn ceil_div(a: i64, b: i64) -> u32 {
    debug_assert!(b > 0);
    let q = a / b;
    if q >= u32::MAX as i64 {
        u32::MAX
    } else {
        (q + (a % b > 0) as i64) as u32
    }
}

/// Battle settlement result.
#[derive(Debug, Clone, Copy)]
pub struct BattleOutcome {
    pub win: bool,
    pub rounds: u32,
    /// Total damage dealt by the player
    pub damage_dealt: i64,
    pub gold: i64,
    pub xp: i64,
}

/// Resolve one battle. Attacker-side stats are supplied by the caller (the
/// player, or a test fixture).
pub fn settle_battle(
    attack: i64,
    defense: i64,
    hp: i64,
    monster: &Monster,
    rng: &mut DayRng,
    battle_index: u32,
    cfg: &SimConfig,
) -> BattleOutcome {
    let c = &cfg.combat;
    debug_assert!(c.max_rounds <= MAX_ROUND_SLOTS, "轮数超出键槽位");
    let mut m_hp = monster.hp;
    let mut a_hp = hp;
    let mut dealt = 0;
    let key_base = battle_index * ROUND_STRIDE;
    let m_base = key_base + MAX_ROUND_SLOTS;

    for r in 0..c.max_rounds {
        // Player strikes first
        if rng
            .draw_indexed(Purpose::CombatHit, key_base + r)
            .chance(c.p_hit)
        {
            let var = rng
                .draw_indexed(Purpose::CombatDamage, key_base + r)
                .range_i64(-c.dmg_var, c.dmg_var);
            let dmg = strike_damage(cfg, attack, monster.defense, var);
            m_hp -= dmg;
            dealt += dmg;
        }
        if m_hp <= 0 {
            return BattleOutcome {
                win: true,
                rounds: r + 1,
                damage_dealt: dealt,
                gold: monster.gold,
                xp: monster.xp,
            };
        }
        // Monster counterattacks (key space offset from the player's by
        // MAX_ROUND_SLOTS)
        if rng
            .draw_indexed(Purpose::CombatHit, m_base + r)
            .chance(c.p_hit_monster)
        {
            let var = rng
                .draw_indexed(Purpose::CombatDamage, m_base + r)
                .range_i64(-c.dmg_var, c.dmg_var);
            // Incoming damage is saturating too: the intake gate excludes
            // level_*_gain, so a negative gain can push hp negative; a
            // negative a_hp minus positive damage would overflow i64 (debug
            // panic / release wraparound)
            a_hp = a_hp.saturating_sub(strike_damage(cfg, monster.attack, defense, var));
        }
        if a_hp <= 0 {
            return BattleOutcome {
                win: false,
                rounds: r + 1,
                damage_dealt: dealt,
                gold: 0,
                xp: 0,
            };
        }
    }
    // Timeout = defeat (the monster could not be ground down)
    BattleOutcome {
        win: false,
        rounds: c.max_rounds,
        damage_dealt: dealt,
        gold: 0,
        xp: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        CombatConfig, DamageModel, DungeonConfig, SimConfig, TierRow, MAX_ECONOMY_VALUE,
    };

    /// 2026-11-12 audit-remediation batch P1: ceil_div divides first and
    /// adds the remainder, so huge numerators no longer overflow i64 via
    /// `a + b - 1` (debug panic); the quotient saturates above u32::MAX and
    /// the caller treats that as "too many rounds → discard tier", rather
    /// than wrapping into a small count that would distort tier selection.
    #[test]
    fn ceil_div_saturates_instead_of_overflowing() {
        assert_eq!(ceil_div(10, 3), 4);
        assert_eq!(ceil_div(9, 3), 3);
        assert_eq!(ceil_div(0, 1), 0);
        // The old implementation (i64::MAX + 0) overflowed outright: debug
        // panic / release wrap to negative
        assert_eq!(ceil_div(i64::MAX, 1), u32::MAX);
        assert_eq!(ceil_div(MAX_ECONOMY_VALUE, 1), u32::MAX);
    }

    /// A huge-hp top tier enters tier selection: the estimated round count
    /// saturates → the tier is discarded and selection falls back to a
    /// reachable tier, same result in debug/release (tier-table magnitudes
    /// in real cases such as pokemon are unaffected).
    #[test]
    fn pick_tier_skips_overflow_sized_tier() {
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 2,
                tier_table: Some(vec![
                    TierRow {
                        hp: 10,
                        attack: 1,
                        defense: 1,
                        gold: None,
                        xp: None,
                    },
                    TierRow {
                        hp: MAX_ECONOMY_VALUE,
                        attack: 1,
                        defense: 1,
                        gold: None,
                        xp: None,
                    },
                ]),
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        let w = &cfg.warrior;
        assert_eq!(pick_tier(w.attack, w.defense, w.hp, &cfg), 0);
    }

    /// 2026-11-12 audit review: after level-up gains accumulate with
    /// saturation (`level_*_gain` has no intake gate), attack/defense/hp can
    /// reach i64 boundaries; the tier-estimate formulas previously did raw
    /// i64 sums/products — `hp * 8` panicked in debug and wrapped negative
    /// in release, making the incoming-damage guard always false (wrongly
    /// discarding the top tier), while the ratio formula overflowed at
    /// `attack + m.defense`.
    #[test]
    fn pick_tier_tolerates_saturated_actor_stats() {
        let mk = |model: Option<DamageModel>| SimConfig {
            dungeon: DungeonConfig {
                tiers: 2,
                tier_table: Some(vec![
                    TierRow {
                        hp: 10,
                        attack: 1,
                        defense: 1,
                        gold: None,
                        xp: None,
                    },
                    TierRow {
                        hp: 1_000_000,
                        attack: 2,
                        defense: 2,
                        gold: None,
                        xp: None,
                    },
                ]),
                ..DungeonConfig::default()
            },
            combat: CombatConfig {
                damage_model: model,
                ..CombatConfig::default()
            },
            ..SimConfig::default()
        };
        // hp saturates to the i64 upper bound (due to saturating level hp
        // gains): the incoming-damage guard `hp * 8 / 10` must judge it the
        // same as an ordinary large hp — no panic, no wrap to negative
        let diff = mk(None);
        assert_eq!(
            pick_tier(100, 1, i64::MAX, &diff),
            pick_tier(100, 1, 1_000_000, &diff)
        );
        // Ratio convention: both estimate formulas previously did raw i64
        // addition in the denominator, overflowing as soon as attack/defense
        // hit a boundary
        let ratio = mk(Some(DamageModel::Ratio));
        assert!(pick_tier(i64::MAX, i64::MAX, i64::MAX, &ratio) < ratio.dungeon.tiers);
        // Same boundary values for the difference convention
        assert!(pick_tier(i64::MAX, i64::MIN, i64::MAX, &diff) < diff.dungeon.tiers);
    }

    /// 2026-11-15 audit review (2026-11-13 deep-review Critical): level-up
    /// gains have no positive-only gate; `level_hp_gain` can be negative and,
    /// via saturating accumulation, push hp negative; a negative a_hp minus
    /// positive damage overflows i64 (debug panic / release wraps positive,
    /// missing the defeat verdict).
    #[test]
    fn settle_battle_tolerates_negative_hp_from_level_gains() {
        // p_hit=0 means the player never hits and incoming damage happens
        // every round — the shortest path, with no random branching
        let cfg = SimConfig {
            combat: CombatConfig {
                p_hit: 0.0,
                ..CombatConfig::default()
            },
            ..SimConfig::default()
        };
        let m = Monster {
            tier: 0,
            hp: 10,
            attack: 100,
            defense: 1,
            gold: 5,
            xp: 1,
        };
        let out = settle_battle(
            100,
            1,
            i64::MIN,
            &m,
            &mut crate::rng::DayRng::new(7, 1, 1),
            0,
            &cfg,
        );
        assert!(!out.win);
        assert_eq!(out.gold, 0);
        assert_eq!(out.xp, 0);
    }

    /// 2026-11-15 audit review (2026-11-13 deep-review Major): the estimate
    /// denominator diverged from the live formula — the estimate did
    /// saturating i64 addition, strike_damage did f64 addition, differing by
    /// one damage point at huge values. With attack=i64::MAX, defense=1e15,
    /// ratio_k=10: estimated 10, actual 9 — a 200-hp monster looked clearable
    /// in 20 rounds (actually 23), letting tier pick break the clear budget.
    #[test]
    fn pick_tier_denominator_matches_strike_damage_at_bounds() {
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 2,
                tier_table: Some(vec![
                    TierRow {
                        hp: 10,
                        attack: 1,
                        defense: 1,
                        gold: None,
                        xp: None,
                    },
                    TierRow {
                        hp: 200,
                        attack: 1,
                        defense: 1_000_000_000_000_000,
                        gold: None,
                        xp: None,
                    },
                ]),
                ..DungeonConfig::default()
            },
            combat: CombatConfig {
                damage_model: Some(DamageModel::Ratio),
                ratio_k: 10.0,
                ..CombatConfig::default()
            },
            ..SimConfig::default()
        };
        let w = &cfg.warrior;
        assert_eq!(pick_tier(i64::MAX, w.defense, w.hp, &cfg), 0);
    }

    /// 2026-11-15 audit review (2026-11-13 deep-review Major): when "80% of
    /// hp" used saturating multiplication, the product was first clamped at
    /// i64::MAX; at hp=i64::MAX the effective threshold was 922337203685477580
    /// (exact value 7378697629483820645), making the incoming-damage guard
    /// systematically too strict. Expected incoming damage of 2e18 should
    /// allow the top tier, but the old formula fell back to a lower one.
    #[test]
    fn pick_tier_threshold_is_exact_eight_tenths_of_hp() {
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 2,
                tier_table: Some(vec![
                    TierRow {
                        hp: 10,
                        attack: 1,
                        defense: 1,
                        gold: None,
                        xp: None,
                    },
                    TierRow {
                        hp: 1,
                        attack: 1,
                        defense: 1,
                        gold: Some(100),
                        xp: None,
                    },
                ]),
                ..DungeonConfig::default()
            },
            combat: CombatConfig {
                damage_model: Some(DamageModel::Ratio),
                ratio_k: 4.0e18,
                p_hit_monster: 1.0,
                ..CombatConfig::default()
            },
            ..SimConfig::default()
        };
        assert_eq!(pick_tier(1, 1, i64::MAX, &cfg), 1);
    }
}

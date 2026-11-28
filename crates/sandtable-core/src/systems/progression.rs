//! Progression system: xp / level-ups / upgrades / power (the growth link of
//! the closed loop in doc ch. 16).

use crate::config::ProgressionConfig;
use crate::formula::Formula;
use crate::world::Actor;

/// XP required to reach level+1: the formula slot `formulas.xp_needed`
/// evaluated and truncated to i64. The default formula
/// `xp_base * level ^ xp_pow` matches the hardcoded-era closed form
/// bit-for-bit.
pub fn xp_needed(level: u32, p: &ProgressionConfig, f: &Formula) -> i64 {
    let env = [level as f64, p.xp_base as f64, p.xp_pow];
    f.eval(&env) as i64
}

/// Grant xp and settle level-ups (multi-level jumps allowed). Returns the
/// number of level-ups.
pub fn gain_xp(actor: &mut Actor, amount: i64, p: &ProgressionConfig, f: &Formula) -> u32 {
    // Output convention matches battle gold: saturating. Large xp output
    // (× whale multiplier) can hit the i64 upper bound (ST-AUD-15)
    actor.xp_into_level = actor.xp_into_level.saturating_add(amount);
    let mut levelups = 0u32;
    loop {
        let need = xp_needed(actor.level, p, f);
        // Runtime guard (audit remediation P1): when the formula degenerates
        // to ≤ 0 outside the probe range, stop leveling to guarantee finite
        // termination. validate already rejects this level by level over
        // 1..=512; this backstops callers that construct Formula directly
        // (python bindings / future systems).
        if need <= 0 || actor.xp_into_level < need {
            break;
        }
        // Level u32 upper-bound guard: with need ≥ 1 the level-up count is
        // bounded by the xp amount, but xp can reach i64::MAX > u32::MAX —
        // without the guard, debug builds panic (ST-AUD-15)
        if actor.level == u32::MAX {
            break;
        }
        actor.xp_into_level -= need;
        actor.level += 1;
        // Stat gains accumulate with saturation (leveling can retrigger;
        // accumulated values are not covered by any intake gate)
        actor.attack = actor.attack.saturating_add(p.level_attack_gain);
        actor.defense = actor.defense.saturating_add(p.level_defense_gain);
        actor.hp = actor.hp.saturating_add(p.level_hp_gain);
        // The level upper-bound guard bounds this loop to ≤ u32::MAX
        // iterations, so levelups cannot overflow
        levelups += 1;
    }
    levelups
}

/// Apply one upgrade: deduct the cost, add attack, advance the integer
/// cost chain cost = cost * num / den. Check `can_afford` before calling.
pub fn upgrade_cost(actor: &Actor) -> i64 {
    actor.upgrade_cost_next
}

pub fn can_afford(actor: &Actor) -> bool {
    actor.gold >= actor.upgrade_cost_next
}

pub fn apply_upgrade(actor: &mut Actor, p: &ProgressionConfig) {
    // The caller checks can_afford first (gold ≥ cost), so the subtraction
    // never goes negative; stat accumulation and the cost-chain multiplication
    // are saturating: cost × num — two legal values (each ≤
    // MAX_ECONOMY_VALUE) — can exceed i64, and overflow would panic debug
    // builds (ST-AUD-15)
    actor.gold -= actor.upgrade_cost_next;
    actor.attack = actor.attack.saturating_add(p.upgrade_attack_gain);
    actor.upgrades += 1;
    actor.upgrade_cost_next =
        actor.upgrade_cost_next.saturating_mul(p.upgrade_cost_num) / p.upgrade_cost_den;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Cohort, SimConfig};
    use crate::formula;

    fn actor() -> Actor {
        let cfg = SimConfig::default();
        let mut a = Actor {
            id: 0,
            cohort: Cohort::Casual,
            attack: 100,
            defense: 80,
            hp: 1000,
            level: 1,
            xp_into_level: 0,
            upgrades: 0,
            upgrade_cost_next: cfg.progression.upgrade_cost_base,
            gold: 0,
            power: 0,
            active: false,
            churned: false,
            in_day1_cohort: false,
            idle_streak: 0,
            gacha_since_hit: 0,
            gacha_pulls: 0,
            gacha_hits: 0,
            gacha_off_featured: 0,
        };
        a.recompute_power();
        a
    }

    /// Golden line: the default formula must reproduce the hardcoded-era
    /// closed form (formalizing changed no results).
    #[test]
    fn default_formula_matches_closed_form() {
        let cfg = SimConfig::default();
        let f = formula::compile(&cfg.formulas.xp_needed, formula::XP_NEEDED_VARS).unwrap();
        for level in 1..200u32 {
            let want = (cfg.progression.xp_base as f64
                * (level as f64).powf(cfg.progression.xp_pow)) as i64;
            assert_eq!(
                xp_needed(level, &cfg.progression, &f),
                want,
                "level={level}"
            );
        }
    }

    /// Changing the formula, not the code, changes the progression pace
    /// (the motivation for the formula engine, doc ch. 07).
    #[test]
    fn custom_formula_changes_upgrade_pace() {
        let cfg = SimConfig::default();
        let f = formula::compile("level * 10", formula::XP_NEEDED_VARS).unwrap();
        let mut a = actor();
        // need chain 10+20+30+40 = 100 → 4 consecutive level-ups
        let ups = gain_xp(&mut a, 100, &cfg.progression, &f);
        assert_eq!(ups, 4);
        assert_eq!(a.level, 5);
        assert_eq!(a.xp_into_level, 0);

        // Under the default formula need(1)=60 and need(2)=147, so the same
        // xp yields only 1 level-up
        let fd = formula::compile(&cfg.formulas.xp_needed, formula::XP_NEEDED_VARS).unwrap();
        let mut b = actor();
        let ups2 = gain_xp(&mut b, 100, &cfg.progression, &fd);
        assert_eq!(ups2, 1);
        assert_eq!(b.level, 2);
        assert_eq!(b.xp_into_level, 40);
    }

    /// Runtime guard (audit remediation P1): when the formula degenerates to
    /// ≤ 0 (a direct construction bypassing validate's probe range), gain_xp
    /// must terminate in finitely many steps, with no level-ups and no stat
    /// changes. Before the fix this case looped forever.
    #[test]
    fn gain_xp_saturates_xp_budget() {
        // i64::MAX-scale xp output (from saturating × whale multiplier,
        // ST-AUD-15): crediting goes through saturating_add. Crediting on an
        // already-full budget overflows → saturates and stays at MAX, no
        // panic, no wraparound; the degenerate formula (need ≤ 0) stops the
        // level-up loop, and this unit test checks only the crediting
        // convention.
        let cfg = SimConfig::default();
        let zero = formula::compile("0", formula::XP_NEEDED_VARS).unwrap();
        let mut a = actor();
        a.xp_into_level = i64::MAX;
        assert_eq!(gain_xp(&mut a, i64::MAX, &cfg.progression, &zero), 0);
        assert_eq!(a.xp_into_level, i64::MAX, "预算饱和,不回绕");
        assert_eq!(a.level, 1);
    }

    #[test]
    fn gain_xp_terminates_on_degenerate_formula() {
        let cfg = SimConfig::default();
        let zero = formula::compile("0", formula::XP_NEEDED_VARS).unwrap();
        let mut a = actor();
        assert_eq!(gain_xp(&mut a, 100, &cfg.progression, &zero), 0);
        assert_eq!(a.level, 1);
        assert_eq!(a.xp_into_level, 100);
        assert_eq!(a.attack, 100);

        // (0, 1) evaluates and truncates to 0 — terminates too
        let frac = formula::compile("0.5", formula::XP_NEEDED_VARS).unwrap();
        let mut a = actor();
        assert_eq!(gain_xp(&mut a, 100, &cfg.progression, &frac), 0);

        // Control: the normal formula path is unaffected by the guard
        // (default 60·level^2; level 1 needs 60)
        let normal = formula::compile("xp_base * level ^ xp_pow", formula::XP_NEEDED_VARS).unwrap();
        let mut a = actor();
        assert_eq!(gain_xp(&mut a, 65, &cfg.progression, &normal), 1);
        assert_eq!(a.level, 2);
        assert_eq!(a.xp_into_level, 5);
    }
}

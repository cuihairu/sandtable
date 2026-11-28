//! ST-AUD-15 / I-015: arithmetic-result overflow under legal configs. Entry
//! values each have an upper-bound gate, but multiplied composite results are
//! not inside any gate: measured (2026-11-09, debug build) two panics in
//! `sim.rs` ("attempt to multiply with overflow") under the whale multiplier ×
//! loot `rate_mult` combination. After the fix, output multiplication and
//! economic accumulation all saturate: no panic, no wraparound, saturated
//! values booked as-is (release builds share the semantics, not relying on
//! overflow-checks).

use sandtable_core::config::{
    LootConfig, LootReward, LootTableConfig, SimConfig, WarriorConfig, MAX_ECONOMY_VALUE,
};
use std::collections::BTreeMap;

/// All-whale + guaranteed-win config: both the whale multiplier (mult) and
/// the battle output path are exercised.
/// Default attack cannot pierce m_defense (loss → gold=0, so no overflow from
/// multiplication); maxing attack guarantees victory.
fn whale_cfg() -> SimConfig {
    let base = SimConfig::default();
    let mut cfg = SimConfig {
        players: 2,
        days: 3,
        cohort_weights: [0.0, 0.0, 1.0],
        warrior: WarriorConfig {
            attack: MAX_ECONOMY_VALUE,
            ..base.warrior.clone()
        },
        ..base.clone()
    };
    cfg.behavior.whale.p_dungeon = 1.0;
    cfg.behavior.whale.p_upgrade = 0.0;
    cfg.behavior.whale.p_training = 0.0;
    cfg.behavior.whale.sessions_int = 2;
    cfg.behavior.whale.sessions_frac = 0.0;
    cfg
}

/// Battle output × whale multiplier: both factors are legal (at the
/// MAX_ECONOMY_VALUE boundary),
/// product 1e30 > i64::MAX. Before the fix the debug build panicked at
/// `out.gold × mult`;
/// after the fix the per-battle output saturates and the total stays positive
/// without wraparound.
#[test]
fn battle_gold_times_whale_mult_saturates() {
    let mut cfg = whale_cfg();
    cfg.whale_gain_mult = MAX_ECONOMY_VALUE;
    cfg.dungeon.reward_gold = MAX_ECONOMY_VALUE;
    let m = sandtable_core::sim::run(&cfg, 1);
    assert!(m.gold_earned_total > 0, "胜利产出应入账:{m:?}");
    assert!(m.churn_rate_total.is_finite(), "指标应有限");
}

/// Loot rate_mult has no upper-bound gate (only checks finite positive):
/// 1e300 × gold → inf → saturated to i64::MAX → multiplied by the whale
/// multiplier again. Before the fix the debug build panicked at loot `× mult`;
/// after the fix the value saturates into the books and the loot slice stays
/// finite.
#[test]
fn loot_rate_mult_saturation_does_not_panic() {
    let mut cfg = whale_cfg();
    let mut weights = BTreeMap::new();
    weights.insert("r".to_string(), 1.0_f64);
    let mut tables = BTreeMap::new();
    tables.insert("t".to_string(), LootTableConfig { weights });
    let mut rewards = BTreeMap::new();
    rewards.insert("r".to_string(), LootReward { gold: 1, xp: 0 });
    cfg.loot = Some(LootConfig {
        rate_mult: 1e300,
        on_victory: "t".to_string(),
        tables,
        rewards,
    });
    let m = sandtable_core::sim::run(&cfg, 1);
    let loot = m.loot_gold_per_player.expect("掉落应入账");
    assert!(loot.is_finite(), "掉落切片应有限:{loot}");
    assert!(m.gold_earned_total > 0, "全额产出应入账");
}

/// Training output × whale multiplier: the gold path 1e15 × 1e6 = 1e21 >
/// i64::MAX (before the fix the debug build panicked at `t.gold × mult`);
/// the xp path takes small values — i64::MAX-scale xp would run the level-up
/// loop ~1e9 times (minutes of wall time), so xp-budget saturation is proven
/// directly by the progression unit tests instead.
#[test]
fn training_gain_times_whale_mult_saturates() {
    let mut cfg = whale_cfg();
    cfg.whale_gain_mult = 1_000_000;
    cfg.training = Some(sandtable_core::config::TrainingConfig {
        xp: 100,
        gold: MAX_ECONOMY_VALUE,
    });
    cfg.behavior.whale.p_dungeon = 0.0;
    cfg.behavior.whale.p_training = 1.0;
    let m = sandtable_core::sim::run(&cfg, 1);
    assert!(m.gold_earned_total > 0, "练级产出应入账:{m:?}");
}

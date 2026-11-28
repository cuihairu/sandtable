use super::event::ALL_EVENT_KINDS;
use super::*;
use crate::config::SimConfig;
use crate::rng::DayRng;
use crate::systems::combat::{monster_of, settle_battle};
use crate::world::World;

/// Day-granularity observation hook (phase 3 channel): collects per-day
/// {alive count, non-churned gold supply, churned count} and reconciles
/// against DayClose bookkeeping.
struct CollectHook {
    days: Vec<(u64, i64, u64)>,
}

impl DayHook for CollectHook {
    fn on_day(&mut self, world: &World, day: u32) {
        let mut alive = 0u64;
        let mut gold = 0i64;
        let mut churned = 0u64;
        for a in &world.actors {
            if a.churned {
                churned += 1;
            } else {
                alive += 1;
                gold += a.gold;
            }
        }
        self.days.push((u64::from(day), gold, churned));
        let _ = alive;
    }
}

/// Hooks are read-only: with-hook vs without-hook runs of the same config
/// and seed are bit-identical (zero behavior change); the per-day observed
/// gold supply shares its source with DayClose's gold_supply bookkeeping;
/// days come in order 1..=days.
#[test]
fn day_hook_readonly_and_matches_day_stats() {
    let cfg = SimConfig {
        players: 60,
        days: 8,
        ..SimConfig::default()
    };
    let baseline = run(&cfg, 3);
    let mut hook = CollectHook { days: Vec::new() };
    let with_hook = run_with_day_hook(&cfg, 3, &mut hook);
    assert_eq!(
        serde_json::to_string(&baseline).unwrap(),
        serde_json::to_string(&with_hook).unwrap(),
        "只读钩子不得改变任何结果"
    );
    assert_eq!(hook.days.len(), usize::try_from(cfg.days).unwrap());
    for (i, d) in with_hook.day_stats.iter().enumerate() {
        let (day, gold, _churned) = hook.days[i];
        assert_eq!(day, u64::from(d.day), "钩子按天序 1..=days 回调");
        assert_eq!(
            gold, d.gold_supply,
            "day {}: 钩子看到的非流失金币存量应与 DayClose 记账同源",
            d.day
        );
    }
}

/// With fixed damage, guaranteed hits, and a monster that never fights
/// back, the resolved battle has a closed form:
/// rounds = ceil(hp / (attack − defense)), damage = rounds × (attack − defense).
#[test]
fn analytic_battle_closed_form() {
    let mut cfg = SimConfig::default();
    cfg.combat.p_hit = 1.0;
    cfg.combat.p_hit_monster = 0.0;
    cfg.combat.dmg_var = 0;
    cfg.combat.max_rounds = 32;
    // Since 62e1185 the defaults are m_hp 300→250, m_defense 20→150: the old
    // attack 120 can no longer break defense (dmg = max(120-150,1) = 1/round,
    // 250 rounds > 32 → timeout loss), so attack is raised to 175 making the
    // damage a clean divisor of hp — the closed form still holds:
    let m = monster_of(&cfg, 0); // hp 250, defense 150
    let mut rng = DayRng::new(1, 1, 1);
    let out = settle_battle(175, 80, 1000, &m, &mut rng, 0, &cfg);
    // dmg = 175 - 150 = 25/round → 250/25 = 10 rounds to clear 250
    assert!(out.win);
    assert_eq!(out.rounds, 10);
    assert_eq!(out.damage_dealt, 250);
    assert_eq!(out.gold, cfg.dungeon.reward_gold);
    assert_eq!(out.xp, cfg.dungeon.reward_xp);
}

/// Timeout means defeat: unable to grind the monster down = a loss.
#[test]
fn analytic_battle_timeout_losses() {
    let mut cfg = SimConfig::default();
    cfg.combat.p_hit = 1.0;
    cfg.combat.p_hit_monster = 0.0;
    cfg.combat.dmg_var = 0;
    cfg.combat.max_rounds = 4;
    let m = monster_of(&cfg, 0); // hp 300
    let mut rng = DayRng::new(1, 1, 1);
    // Only 1 damage per round (attack cannot break defense; max(1, ...) floor)
    let out = settle_battle(10, 80, 1000, &m, &mut rng, 0, &cfg);
    assert!(!out.win);
    assert_eq!(out.rounds, 4);
    assert_eq!(out.damage_dealt, 4);
}

/// Closed form for the ratio convention (doc ch. 21 friction #1): with
/// guaranteed hits and zero variance,
/// dmg = floor(k·attack/(attack+defense)), rounds = ceil(hp / dmg).
#[test]
fn ratio_battle_closed_form() {
    let mut cfg = SimConfig::default();
    cfg.combat.p_hit = 1.0;
    cfg.combat.p_hit_monster = 0.0;
    cfg.combat.dmg_var = 0;
    cfg.combat.max_rounds = 32;
    cfg.combat.damage_model = Some(crate::config::DamageModel::Ratio);
    cfg.combat.ratio_k = 200.0;
    let m = monster_of(&cfg, 0); // hp 250, defense 150
    let mut rng = DayRng::new(1, 1, 1);
    // dmg = floor(200·120/(120+150)) = floor(88.89) = 88/round → ceil(250/88) = 3 rounds
    let out = settle_battle(120, 80, 1000, &m, &mut rng, 0, &cfg);
    assert!(out.win);
    assert_eq!(out.rounds, 3);
    assert_eq!(out.damage_dealt, 264);
}

/// Smoothness of the ratio convention (root cause of friction #1): when
/// attack ≪ defense the difference convention clamps to 1 and can never
/// grind the monster down (see the timeout-loss test), while the ratio
/// convention still deals proportional damage and can win within finite
/// rounds.
#[test]
fn ratio_battle_no_floor_clamp() {
    let mut cfg = SimConfig::default();
    cfg.combat.p_hit = 1.0;
    cfg.combat.p_hit_monster = 0.0;
    cfg.combat.dmg_var = 0;
    cfg.combat.max_rounds = 32;
    cfg.combat.damage_model = Some(crate::config::DamageModel::Ratio);
    cfg.combat.ratio_k = 200.0;
    let m = monster_of(&cfg, 0); // hp 250, defense 150
    let mut rng = DayRng::new(1, 1, 1);
    // dmg = floor(200·10/(10+150)) = floor(12.5) = 12/round → ceil(250/12) = 21 rounds
    // (the difference convention with the same inputs deals 1/round and times out at 250 rounds)
    let out = settle_battle(10, 80, 1000, &m, &mut rng, 0, &cfg);
    assert!(out.win);
    assert_eq!(out.rounds, 21);
}

/// Training income surface (friction #4): at full p_training all cohorts
/// only train — gold and XP are booked and levels advance; battle counts and
/// win rate stay untouched (training is not combat and must not inflate the
/// win rate).
#[test]
fn training_income_booked_not_in_battle() {
    let mut cfg = SimConfig {
        players: 1,
        days: 1,
        base_seed: 7,
        ..SimConfig::default()
    };
    cfg.cohort_weights = [1.0, 0.0, 0.0]; // all casual, no whale output multiplier, hand-computable
    cfg.training = Some(crate::config::TrainingConfig { xp: 200, gold: 30 });
    for c in crate::config::Cohort::ALL {
        let b = cfg.behavior.for_cohort_mut(c);
        b.sessions_int = 1;
        b.sessions_frac = 0.0;
        b.p_dungeon = 0.0;
        b.p_upgrade = 0.0;
        b.p_training = 1.0;
    }
    let m = run(&cfg, 0);
    let day1 = &m.day_stats[0];
    assert_eq!(day1.battles, 0);
    assert_eq!(day1.win_rate, 0.0);
    assert_eq!(day1.gold_earned, 30);
    // 200 xp: one level-up (60) leaves 140 < xp_needed(2) = floor(60·2^1.3) = 147
    assert_eq!(day1.levelups, 1);
}

/// Deterministic income: guaranteed hits, zero variance, all cohorts run
/// dungeons only — single-day gold income = session count × that stratum's
/// output, independent of the seed (with randomness switched off every
/// player is hand-computable).
#[test]
fn deterministic_income_single_day() {
    let mut cfg = SimConfig {
        players: 1,
        days: 1,
        base_seed: 7,
        combat: crate::config::CombatConfig {
            p_hit: 1.0,
            p_hit_monster: 0.0,
            dmg_var: 0,
            ..SimConfig::default().combat
        },
        ..SimConfig::default()
    };
    // Since 62e1185 the monster surface was raised substantially
    // (m_hp 250 / m_defense 150 / tier_growth 1.3): the default warrior
    // attack 100 at any stratum deals dmg = max(100-150·1.3^t,1) = 1/round,
    // far beyond the round budget, and even falling back to stratum 0 cannot
    // grind the monster down (timeout loss, zero income). Raising warrior
    // attack to 300 restores the deterministic-income scenario where
    // "randomness off means every player is hand-computable":
    // tier pick: stratum 3 dmg = 300-⌊150·1.3³⌋ = 300-329 < 0 → 1/round
    // (549 rounds > 20 budget) so it is skipped; stratum 2 dmg = 300-253 = 47,
    // ⌈422/47⌉ = 9 rounds ≤ budget → stratum 2 is picked.
    cfg.warrior.attack = 300;
    // All cohorts run dungeons only, session count fixed at 1 (randomness
    // off means every player is hand-computable)
    for c in crate::config::Cohort::ALL {
        let b = cfg.behavior.for_cohort_mut(c);
        b.sessions_int = 1;
        b.sessions_frac = 0.0;
        b.p_dungeon = 1.0;
        b.p_upgrade = 0.0;
    }
    let m = run(&cfg, 0);
    assert_eq!(m.day1_cohort, 1);
    // Tier pick (attack 300): stratum 2 at 9 rounds ≤ budget; stratum 3 and
    // above cannot break defense and are skipped
    let day1 = &m.day_stats[0];
    assert_eq!(day1.battles, 1);
    assert_eq!(day1.gold_earned, 78); // 40 * 1.4^2 = 78.4 → 78 (truncated)
    assert_eq!(day1.win_rate, 1.0);
    assert_eq!(m.win_rate, 1.0);
}

/// Churn mechanics: with churn probability maxed out, everyone is active on
/// day 1 and everyone churns on day 2.
#[test]
fn churn_max_probability() {
    let cfg = SimConfig {
        players: 50,
        days: 5,
        churn: crate::config::ChurnConfig {
            p_base: 1.0,
            p_stall: 1.0,
            ..SimConfig::default().churn
        },
        ..SimConfig::default()
    };
    let m = run(&cfg, 0);
    assert_eq!(m.day1_cohort, 50);
    assert_eq!(m.churn_total, 50);
    assert_eq!(m.retention_d1, Some(1.0));
    assert_eq!(m.retention_d3, Some(0.0));
}

/// Determinism: two runs of the same config and replicate produce fully
/// identical metrics.
#[test]
fn determinism_two_runs_identical() {
    let cfg = SimConfig {
        players: 200,
        days: 10,
        ..SimConfig::default()
    };
    let a = run(&cfg, 0);
    let b = run(&cfg, 0);
    assert_eq!(a.config_hash, b.config_hash);
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
}

/// CRN: both A/B arms at the same replicate share seed and cohorts (the
/// precondition for paired comparison).
#[test]
fn crn_both_arms_same_keys() {
    let base = SimConfig {
        players: 100,
        days: 5,
        ..SimConfig::default()
    };
    let mut arm_b = base.clone();
    arm_b.warrior.attack = 105;
    let a = run(&base, 3);
    let b = run(&arm_b, 3);
    assert_eq!(a.seed, b.seed);
    assert_eq!(a.day1_cohort, b.day1_cohort);
    assert_ne!(a.config_hash, b.config_hash);
}

/// Gacha KPI (doc ch. 24 R2): under the 2%/50 hard pity, E[T] aligns with
/// the analytic solution
/// Σ t·0.98^(t−1)·0.02 + 50·0.98^49 ≈ 31.79; with gacha unconfigured,
/// gacha_pulls_to_hit is None (kept out of JSON, golden snapshots unchanged).
#[test]
fn gacha_pulls_match_closed_form() {
    let cfg = SimConfig {
        players: 2000,
        days: 1,
        gacha: Some(crate::config::GachaConfig {
            base_rate: 0.02,
            pity_hard: 50,
            pity_soft_start: 0,
            pity_soft_step: 0.0,
            featured_rate: 0.0,
            featured_guarantee: 0,
        }),
        ..SimConfig::default()
    };
    let m = run(&cfg, 0);
    let et = m.gacha_pulls_to_hit.expect("配置了 gacha 应有 E[T]");
    let p: f64 = 0.02;
    let analytic: f64 = (1..=49)
        .map(|t| t as f64 * (1.0 - p).powi(t - 1) * p)
        .sum::<f64>()
        + 50.0 * (1.0 - p).powi(49);
    assert!(
        (et - analytic).abs() < 1.0,
        "E[T] 解析 {analytic} vs 实测 {et}"
    );

    let plain = SimConfig {
        players: 10,
        days: 1,
        ..SimConfig::default()
    };
    assert!(run(&plain, 0).gacha_pulls_to_hit.is_none());
}

/// Hard pity direction: the nearer the pity, the smaller E[T]
/// (10-pull pity ≈ 9.15 < 50-pull pity ≈ 31.79).
#[test]
fn gacha_hard_pity_reduces_pulls() {
    let base = SimConfig {
        players: 2000,
        days: 1,
        gacha: Some(crate::config::GachaConfig {
            base_rate: 0.02,
            pity_hard: 50,
            pity_soft_start: 0,
            pity_soft_step: 0.0,
            featured_rate: 0.0,
            featured_guarantee: 0,
        }),
        ..SimConfig::default()
    };
    let mut near = base.clone();
    near.gacha.as_mut().unwrap().pity_hard = 10;
    let a = run(&base, 0);
    let b = run(&near, 0);
    let ea = a.gacha_pulls_to_hit.unwrap();
    let eb = b.gacha_pulls_to_hit.unwrap();
    assert!(eb < ea, "10 抽保底 E[T]={eb} 应 < 50 抽保底 E[T]={ea}");
    assert!((eb - 9.15).abs() < 1.0, "10 抽保底 E[T] ≈ 9.15,实测 {eb}");
}

/// Pity parameters do not enter RNG keys (CRN): an A/B arm changing only
/// pity_hard has bit-identical day stats and cohorts (keys unmoved); only
/// the gacha KPI differs.
#[test]
fn gacha_pity_change_keeps_keys() {
    let base = SimConfig {
        players: 300,
        days: 5,
        gacha: Some(crate::config::GachaConfig {
            base_rate: 0.02,
            pity_hard: 50,
            pity_soft_start: 0,
            pity_soft_step: 0.0,
            featured_rate: 0.0,
            featured_guarantee: 0,
        }),
        ..SimConfig::default()
    };
    let mut arm_b = base.clone();
    arm_b.gacha.as_mut().unwrap().pity_hard = 10;
    let a = run(&base, 2);
    let b = run(&arm_b, 2);
    assert_eq!(a.seed, b.seed);
    assert_eq!(a.day1_cohort, b.day1_cohort);
    assert_eq!(
        serde_json::to_string(&a.day_stats).unwrap(),
        serde_json::to_string(&b.day_stats).unwrap(),
        "保底参数不挪键:日统计应逐位一致"
    );
    assert_ne!(a.config_hash, b.config_hash);
    assert!(
        b.gacha_pulls_to_hit.unwrap() < a.gacha_pulls_to_hit.unwrap(),
        "B 臂保底更近,E[T] 应更小"
    );
}

/// Featured-path semantics wired into the main simulation: featured sessions
/// end on "hitting the chosen target"; at 50/50 with guarantee=1 each session
/// averages about 2 5★ (E[#5★] = 1/0.5), so per-capita pulls and per-capita
/// 5★ hits both scale ×1.5 relative to the non-featured arm (E[#5★] = 0.5×1 +
/// 0.5×2 = 1.5); the featured arm's worst case is 2×50 = 100 pulls.
#[test]
fn gacha_featured_layer_controls_main_sim() {
    struct Probe {
        pulls: u64,
        hits: u64,
    }
    impl DayHook for Probe {
        fn on_day(&mut self, world: &World, day: u32) {
            if day == 1 {
                self.pulls = world.actors.iter().map(|a| a.gacha_pulls).sum();
                self.hits = world.actors.iter().map(|a| a.gacha_hits).sum();
            }
        }
    }

    let base = SimConfig {
        players: 2000,
        days: 1,
        gacha: Some(crate::config::GachaConfig {
            base_rate: 0.02,
            pity_hard: 50,
            pity_soft_start: 0,
            pity_soft_step: 0.0,
            featured_rate: 0.0,
            featured_guarantee: 0,
        }),
        ..SimConfig::default()
    };
    let mut featured = base.clone();
    featured.gacha.as_mut().unwrap().featured_rate = 0.5;
    featured.gacha.as_mut().unwrap().featured_guarantee = 1;

    let mut plain_probe = Probe { pulls: 0, hits: 0 };
    run_with_day_hook(&base, 7, &mut plain_probe);
    let mut feat_probe = Probe { pulls: 0, hits: 0 };
    run_with_day_hook(&featured, 7, &mut feat_probe);

    // Non-featured arm: exactly one 5★ per session.
    assert_eq!(plain_probe.hits, 2000, "无定轨每会话恰 1 次 5★");

    // Featured arm 50/50 + guarantee=1: E[#5★] = 0.5×1 + 0.5×2 = 1.5 (session
    // ends on the first target hit; otherwise the next 5★ is guaranteed to be
    // the target), so pulls and hits are both ≈1.5× the non-featured arm.
    let hit_ratio = feat_probe.hits as f64 / plain_probe.hits as f64;
    assert!(
        (hit_ratio - 1.5).abs() < 0.1,
        "定轨臂 5★ 次数应为 1.5 倍,实测 {hit_ratio}"
    );
    let pull_ratio = feat_probe.pulls as f64 / plain_probe.pulls as f64;
    assert!(
        (pull_ratio - 1.5).abs() < 0.1,
        "定轨臂抽数应为 1.5 倍,实测 {pull_ratio}"
    );
    assert!(
        feat_probe.pulls <= 2000 * 100,
        "定轨最坏每玩家 2×50=100,总抽应 ≤ 200k,实测 {}",
        feat_probe.pulls
    );
}

/// A/B direction: a large attack boost → gold income strictly increases
/// (per-replicate same direction under CRN pairing).
#[test]
fn ab_attack_up_income_up() {
    let base = SimConfig {
        players: 300,
        days: 10,
        ..SimConfig::default()
    };
    let mut arm_b = base.clone();
    arm_b.warrior.attack = 400;
    for r in 0..3 {
        let a = run(&base, r);
        let b = run(&arm_b, r);
        assert!(
            b.gold_earned_total > a.gold_earned_total,
            "replicate {r}: B 产出 {} 应大于 A 产出 {}",
            b.gold_earned_total,
            a.gold_earned_total
        );
    }
}

/// Formula slots wired into the execution loop (doc ch. 07): changing only
/// the config's formula, no code, changes experiment behavior — a cheaper
/// upgrade formula → strictly more level-ups and a higher final level.
#[test]
fn custom_formula_changes_behavior() {
    let base = SimConfig {
        players: 200,
        days: 10,
        ..SimConfig::default()
    };
    let mut fast = base.clone();
    fast.formulas.xp_needed = "level * 5".into();
    let a = run(&base, 0);
    let b = run(&fast, 0);
    let total_levelups =
        |m: &crate::metrics::RunMetrics| m.day_stats.iter().map(|d| d.levelups).sum::<u64>();
    assert_ne!(a.config_hash, b.config_hash);
    assert!(
        total_levelups(&b) > total_levelups(&a),
        "更便宜的升级公式应产生更多升级:{} vs {}",
        total_levelups(&b),
        total_levelups(&a)
    );
    let mean_level = |m: &crate::metrics::RunMetrics| {
        m.cohort_stats
            .iter()
            .map(|c| c.mean_level * c.count as f64)
            .sum::<f64>()
            / m.cohort_stats.iter().map(|c| c.count as f64).sum::<f64>()
    };
    assert!(mean_level(&b) > mean_level(&a));
}

/// Gold conservation (doc ch. 19 test-surface hardening): the economy has
/// exactly three flows — combat output, training output, upgrade spending —
/// and every booking shares its source with actor.gold changes (world
/// initialization gold = 0, opening supply 0). With zero churn it closes
/// daily:
/// supply(d) − supply(d−1) = earned(d) − spent(d).
/// Churned actors leave with their gold unbooked, so the conservation
/// identity assumes new_churned == 0; if churned gold must enter the books
/// later, add a DayStat field first, then loosen this test.
#[test]
fn gold_conservation_zero_churn_daily() {
    let mut cfg = SimConfig {
        players: 200,
        days: 10,
        ..SimConfig::default()
    };
    cfg.churn.p_base = 0.0;
    cfg.churn.p_stall = 0.0;
    let m = run(&cfg, 0);

    let mut prev = 0i64; // opening supply
    for d in &m.day_stats {
        assert_eq!(d.new_churned, 0, "day {}: 前提是零流失", d.day);
        assert_eq!(
            d.gold_supply - prev,
            d.gold_earned as i64 - d.gold_spent as i64,
            "day {}: 期末 {} − 前日 {} 应等于产出 {} − 消耗 {}",
            d.day,
            d.gold_supply,
            prev,
            d.gold_earned,
            d.gold_spent
        );
        prev = d.gold_supply;
    }
    // The aggregate surface closes the same way
    let earned: u64 = m.day_stats.iter().map(|d| d.gold_earned).sum();
    let spent: u64 = m.day_stats.iter().map(|d| d.gold_spent).sum();
    assert_eq!(earned, m.gold_earned_total);
    assert_eq!(spent, m.gold_spent_total);
    // Both directions must actually happen, so the identity cannot pass
    // vacuously on all zeros
    assert!(m.gold_earned_total > 0);
    assert!(m.gold_spent_total > 0);
}

/// Scheduling-surface snapshot contract (code-side anchor for option A of
/// draft §2 in the direction-items definition): exactly one subscribing
/// system per event kind, and no event kind left uncovered (the sim.rs:102
/// dispatch invariant).
#[test]
fn system_registry_matches_dispatch_contract() {
    let reg = system_registry(&SimConfig::default(), 0);
    let names: Vec<&str> = reg.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec!["day_open", "player_day", "day_close", "gacha_roll"]
    );
    for (name, events) in &reg {
        assert_eq!(
            events.len(),
            1,
            "MVP 中每类事件恰好有一个订阅系统:{name} 订阅了 {events:?}"
        );
    }
    // The event set is covered exactly once: a missing registration or a
    // duplicate subscription turns this red
    let mut subscribed: Vec<&str> = reg.iter().flat_map(|(_, e)| e.iter().copied()).collect();
    subscribed.sort_unstable();
    subscribed.dedup();
    assert_eq!(
        subscribed.len(),
        ALL_EVENT_KINDS.len(),
        "事件与订阅矩阵不再双射:{subscribed:?} vs {ALL_EVENT_KINDS:?}"
    );
}

/// Loot settlement (docs/loot-settlement-design.md): `Purpose::Loot` is an
/// independent key dimension — A/B arms differing only in loot config have
/// bit-identical gold / combat paths (XP-type loot only raises power);
/// gold-type loot raises income as expected and provides the
/// `loot_gold_per_player` slice metric, which is absent when unconfigured
/// and whose availability precheck reports "not configured".
#[test]
fn loot_settlement_crn_isolation() {
    fn loot_cfg(gold: i64, xp: i64) -> crate::config::LootConfig {
        crate::config::LootConfig {
            rate_mult: 1.0,
            on_victory: "chest".to_string(),
            tables: [(
                "chest".to_string(),
                crate::config::LootTableConfig {
                    weights: [("drop".to_string(), 1.0)].into_iter().collect(),
                },
            )]
            .into_iter()
            .collect(),
            rewards: [("drop".to_string(), crate::config::LootReward { gold, xp })]
                .into_iter()
                .collect(),
        }
    }
    // Since 62e1185 the monster surface was raised substantially
    // (m_hp 250 / m_defense 150 / tier_growth 1.3): the default warrior
    // attack 100 at any stratum deals dmg = max(100-150·1.3^t,1) = 1/round,
    // far beyond the round budget, and even falling back to stratum 0 times
    // out — every battle lost → loot never settles, and the XP arm would be
    // bit-identical to the baseline (breaking the "XP loot should raise
    // power" assertion). Raising warrior attack to 250 puts the baseline in
    // the "winnable, loot settles" band: tier 1 dmg = 250-195 = 55,
    // ⌈325/55⌉ = 6 rounds ≤ budget, gate ② damage-taken 0.85·128·6 ≈ 653
    // ≤ 800 passes; tier 2 gate ② 0.85·190·9 ≈ 1454 > 800 is blocked, so the
    // baseline picks tier 1; the +50xp arm gains power and picks a higher
    // stratum (win rate dips slightly on this seed, 0.9841 vs 0.9861), and
    // the whole group of directional assertions holds.
    let base = SimConfig {
        players: 200,
        days: 5,
        warrior: crate::config::WarriorConfig {
            attack: 250,
            ..SimConfig::default().warrior
        },
        ..SimConfig::default()
    };
    let a = run(&base, 0);

    // Key-dimension isolation (rng layer, bit-exact): inserting a
    // Purpose::Loot draw must not disturb any other purpose's value
    // sequence — counters are separate per purpose (the counters array),
    // which is the very mechanism CRN rests on. The end-to-end surface is
    // allowed to legitimately diverge: XP raises power → with the same keyed
    // random values the win thresholds shift → gold follows — a gameplay
    // feedback loop, not crosstalk.
    {
        let mut r0 = crate::rng::DayRng::new(7, 1, 1);
        let combat_before: Vec<u64> = (0..3)
            .map(|_| r0.draw(crate::rng::Purpose::CombatHit).u64())
            .collect();
        let churn_before = r0.draw(crate::rng::Purpose::Churn).u64();
        let mut r1 = crate::rng::DayRng::new(7, 1, 1);
        let _ = r1.draw(crate::rng::Purpose::Loot).u64();
        let combat_after: Vec<u64> = (0..3)
            .map(|_| r1.draw(crate::rng::Purpose::CombatHit).u64())
            .collect();
        let churn_after = r1.draw(crate::rng::Purpose::Churn).u64();
        assert_eq!(combat_before, combat_after, "Loot 抽取不得扰动战斗流");
        assert_eq!(churn_before, churn_after, "Loot 抽取不得扰动流失流");
    }

    // XP-type loot: power rises, level-ups and income move in the same
    // direction (holds always on a deterministic seed)
    let mut armed_xp = base.clone();
    armed_xp.loot = Some(loot_cfg(0, 50));
    let b = run(&armed_xp, 0);
    assert!(
        b.power_snapshots.last().unwrap().p50 > a.power_snapshots.last().unwrap().p50,
        "经验掉落应抬升期末战力"
    );
    // Direct mechanical effect: more XP → strictly more level-ups (holds
    // always on a deterministic seed)
    let levelups =
        |m: &crate::metrics::RunMetrics| m.day_stats.iter().map(|d| d.levelups).sum::<u64>();
    assert!(levelups(&b) > levelups(&a), "经验掉落应产生更多升级");
    // No directional assertion on win rate: pick_tier self-selects higher
    // strata as power grows, so stronger players fight harder monsters and
    // win rate can go either way (slightly down on this seed); per-capita
    // income does not drop since per-win gold scales with the stratum
    assert!(
        b.gold_earned_total >= a.gold_earned_total,
        "更高层的胜利金币不应降低产出"
    );
    // The gold slice counts gold drops only: with pure-XP rewards the metric
    // must not appear (the slice's convention is not the combat one)
    assert!(
        b.loot_gold_per_player.is_none(),
        "纯经验掉落不得产生金币切片:{:?}",
        b.loot_gold_per_player
    );

    // Gold-type loot: income rises + the slice metric carries a value
    let mut armed_gold = base.clone();
    armed_gold.loot = Some(loot_cfg(10, 0));
    let c = run(&armed_gold, 0);
    assert!(
        c.gold_earned_total > a.gold_earned_total,
        "金币掉落应抬高产出"
    );
    let per_player = c.loot_gold_per_player.expect("配置了 loot 应有切片指标");
    assert!(per_player > 0.0, "人均掉落金币应非负:{per_player}");
    assert!(a.loot_gold_per_player.is_none(), "未配置不得有该指标");

    // Metric availability precheck (audit-remediation P1-5 mechanism) +
    // extract chain
    let key = crate::experiment::MetricKey::LootGoldPerPlayer;
    assert!(key.unavailable_reason(&armed_gold).is_none());
    assert!(
        key.unavailable_reason(&base).is_some(),
        "未配置时预检应报不可用"
    );
    assert!(key.extract(&c).is_some());
    assert!(key.extract(&a).is_none());
}

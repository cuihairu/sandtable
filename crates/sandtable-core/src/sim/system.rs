//! Built-in system implementations (doc ch. 05): four systems — day-open /
//! player-day / gacha / day-close — plus the schedule-registration constructor
//! [`build_systems`] (shared by run_impl and system_registry).
use crate::config::{Cohort, SimConfig};
use crate::kernel::System;
use crate::metrics::{cohort_slice, SNAPSHOT_DAYS};
use crate::rng::{DayRng, Purpose};
use crate::systems::{
    behavior::{self, Action},
    churn, combat, gacha, progression,
};
use crate::world::World;

use super::event::SimEvent;

/// Schedule registration (run_impl and [`system_registry`] share this one
/// constructor, so the snapshot can never drift from the live path).
pub(super) fn build_systems<'a>(
    cfg: &'a SimConfig,
    seed: u64,
    xp_formula: &'a crate::formula::Formula,
) -> Vec<Box<dyn System<World, SimEvent> + 'a>> {
    vec![
        Box::new(DayOpenSystem),
        Box::new(PlayerDaySystem {
            cfg,
            seed,
            xp_formula,
            loot_table: cfg.loot.as_ref().map(|loot| {
                let t = &loot.tables[&loot.on_victory];
                let weights: Vec<(String, f64)> =
                    t.weights.iter().map(|(k, v)| (k.clone(), *v)).collect();
                crate::rng::WeightedTable::from_weights(&weights)
                    .expect("validate 已保证 on_victory 表可编译")
            }),
        }),
        Box::new(DayCloseSystem { cfg }),
        Box::new(GachaRollSystem { cfg, seed }),
    ]
}

/// Day-open system: records the alive-at-start count, used as the churn_rate
/// denominator at day close.
struct DayOpenSystem;

impl System<World, SimEvent> for DayOpenSystem {
    fn name(&self) -> &'static str {
        "day_open"
    }

    fn subscribed(&self, event: &SimEvent) -> bool {
        matches!(event, SimEvent::DayOpen { .. })
    }

    fn update(&mut self, world: &mut World, _tick: u64, event: SimEvent) {
        let SimEvent::DayOpen { day } = event else {
            unreachable!("subscribed 已过滤非 DayOpen 事件")
        };
        let alive = world.actors.iter().filter(|a| !a.churned).count() as u64;
        world.alive_at_start[day as usize] = alive;
    }
}

/// Player-day system: all of one player's behavior for one day
/// (sessions → actions → battles → growth → churn).
struct PlayerDaySystem<'a> {
    cfg: &'a SimConfig,
    seed: u64,
    xp_formula: &'a crate::formula::Formula,
    /// Loot settlement (docs/loot-settlement-design.md): the load-time
    /// compiled product of the table named by on_victory; validate already
    /// guarantees the table exists and compiles, so no error handling here
    loot_table: Option<crate::rng::WeightedTable>,
}

impl System<World, SimEvent> for PlayerDaySystem<'_> {
    fn name(&self) -> &'static str {
        "player_day"
    }

    fn subscribed(&self, event: &SimEvent) -> bool {
        matches!(event, SimEvent::PlayerDay { .. })
    }

    fn update(&mut self, world: &mut World, _tick: u64, event: SimEvent) {
        let SimEvent::PlayerDay { actor_id, day } = event else {
            unreachable!("subscribed 已过滤非 PlayerDay 事件")
        };
        let cfg = self.cfg;
        let actor = &mut world.actors[actor_id as usize];
        if actor.churned {
            return;
        }
        let mut rng = DayRng::new(self.seed, actor.id, day);
        let sessions = behavior::n_sessions(&mut rng, actor.cohort, cfg);
        if sessions == 0 {
            // Inactive day: no retention credit, idle streak does not advance
            // (stall requires consecutive "active days" without growth)
            actor.active = false;
            return;
        }
        actor.active = true;
        let is_whale = actor.cohort == Cohort::Whale;
        let mult = if is_whale { cfg.whale_gain_mult } else { 1 };
        let agg = &mut world.agg;
        agg.mark_active(day, actor.in_day1_cohort);
        if day == 1 {
            actor.in_day1_cohort = true;
        }

        let power_before = actor.power;
        let mut battle_index = 0u32;
        for _ in 0..sessions {
            let affordable = progression::can_afford(actor);
            match behavior::choose_action(&mut rng, actor.cohort, cfg, affordable) {
                Action::Upgrade => {
                    let cost = progression::upgrade_cost(actor);
                    progression::apply_upgrade(actor, &cfg.progression);
                    agg.record_upgrade(cost);
                }
                Action::Training => {
                    // Training income surface (friction #4): gold/xp credited,
                    // level-ups advanced; not counted in battle statistics
                    if let Some(t) = cfg.training {
                        // Output × whale multiplier can exceed i64 (each factor ≤
                        // MAX_ECONOMY_VALUE but the product reaches 1e30):
                        // saturating arithmetic as the backstop — no panic in
                        // debug / release, no wraparound (ST-AUD-15)
                        let gold_gain = t.gold.saturating_mul(mult);
                        let xp_gain = t.xp.saturating_mul(mult);
                        actor.gold = actor.gold.saturating_add(gold_gain);
                        let levelups =
                            progression::gain_xp(actor, xp_gain, &cfg.progression, self.xp_formula);
                        agg.record_levelup(levelups);
                        agg.record_training(gold_gain as u64);
                    }
                }
                action @ (Action::Dungeon | Action::Explore) => {
                    let mut tier = combat::pick_tier(actor.attack, actor.defense, actor.hp, cfg);
                    if action == Action::Explore {
                        tier = tier.saturating_sub(1);
                    }
                    let monster = combat::monster_of(cfg, tier);
                    let out = combat::settle_battle(
                        actor.attack,
                        actor.defense,
                        actor.hp,
                        &monster,
                        &mut rng,
                        battle_index,
                        cfg,
                    );
                    battle_index += 1;
                    if out.win {
                        // Battle output × whale multiplier, same as above:
                        // saturating (ST-AUD-15 measured debug builds panic at
                        // 1e15 × 1e15)
                        let mut gold_gain = out.gold.saturating_mul(mult);
                        let mut xp_gain = out.xp.saturating_mul(mult);
                        // Loot settlement (docs/loot-settlement-design.md): on
                        // victory, draw once from the bound table — a separate
                        // key dimension Purpose::Loot that does not disturb the
                        // battle stream; amounts × rate_mult rounded, gold uses
                        // the same convention as battle gold (× whale
                        // multiplier), xp goes through the gain_xp cascade
                        if let (Some(wt), Some(loot)) = (&self.loot_table, &cfg.loot) {
                            let idx = rng.weighted(crate::rng::Purpose::Loot, wt);
                            if let Some(name) = wt.names().get(idx) {
                                if let Some(r) = loot.rewards.get(name) {
                                    // rate_mult has only a "finite positive" gate,
                                    // no upper bound: the product can be inf
                                    // (NaN → as i64 = 0, inf → saturating cast
                                    // to i64::MAX), then saturating_mul
                                    // backstops (ST-AUD-15)
                                    let g = ((r.gold as f64) * loot.rate_mult).round() as i64;
                                    let x = ((r.xp as f64) * loot.rate_mult).round() as i64;
                                    let g = g.saturating_mul(mult);
                                    let x = x.saturating_mul(mult);
                                    gold_gain = gold_gain.saturating_add(g);
                                    xp_gain = xp_gain.saturating_add(x);
                                    if g > 0 {
                                        agg.record_loot(g as u64);
                                    }
                                }
                            }
                        }
                        actor.gold = actor.gold.saturating_add(gold_gain);
                        let levelups =
                            progression::gain_xp(actor, xp_gain, &cfg.progression, self.xp_formula);
                        agg.record_levelup(levelups);
                        agg.record_battle(true, gold_gain as u64, is_whale);
                    } else {
                        agg.record_battle(false, 0, is_whale);
                    }
                }
            }
        }
        actor.recompute_power();

        // Idle streak: +1 on an active day with no power growth, cleared on growth
        if actor.power > power_before {
            actor.idle_streak = 0;
        } else {
            actor.idle_streak += 1;
        }

        // Churn verdict: one Bernoulli draw per day, stall raises the probability
        let p_churn = churn::churn_probability(actor.idle_streak, &cfg.churn);
        if rng.chance(Purpose::Churn, p_churn) {
            actor.churned = true;
            agg.record_churn();
        }
    }
}

/// Gacha session system (doc ch. 24 R2, featured layer added 2026-11-01): one
/// "pull until featured target" session per player (`pull_until_featured`) —
/// each pull consumes Purpose::Gacha until a 5★ hits, then Purpose::GachaFeatured
/// decides whether it is the featured target; after featured_guarantee
/// consecutive off-target results the next 5★ is guaranteed to be the target,
/// possibly taking several 5★s. Hit counts enter the E[T] denominator via the
/// gacha_hits difference across the session.
struct GachaRollSystem<'a> {
    cfg: &'a SimConfig,
    seed: u64,
}

impl System<World, SimEvent> for GachaRollSystem<'_> {
    fn name(&self) -> &'static str {
        "gacha_roll"
    }

    fn subscribed(&self, event: &SimEvent) -> bool {
        matches!(event, SimEvent::GachaRoll { .. })
    }

    fn update(&mut self, world: &mut World, _tick: u64, event: SimEvent) {
        let SimEvent::GachaRoll { actor_id } = event else {
            unreachable!("subscribed 已过滤非 GachaRoll 事件")
        };
        let Some(gc) = self.cfg.gacha.as_ref() else {
            return; // gacha not configured — this event is never scheduled; defensive skip
        };
        let seed = self.seed;
        let actor = &mut world.actors[actor_id as usize];
        let mut rng = DayRng::new(seed, actor_id, 0);
        let hits_before = actor.gacha_hits;
        // validate already guarantees a base_rate floor / pity, so normal configs
        // never reach MAX_GACHA_PULLS; if an anomalous config (defense in depth)
        // still reaches it, record the session as capped and a miss for this player
        // without aborting the whole run (the opposite of "silently swallowing config
        // errors": this is an impossible-at-runtime path).
        match gacha::pull_until_featured(&mut rng, actor, gc) {
            Ok(pulls) => {
                world
                    .agg
                    .record_gacha(pulls, actor.gacha_hits - hits_before);
            }
            Err(e) => {
                // Defense: record one capped session and end this player's session,
                // so a single player cannot drag down the whole run.
                world.agg.record_gacha(
                    crate::config::MAX_GACHA_PULLS,
                    actor.gacha_hits - hits_before,
                );
                debug_assert!(false, "抽卡会话超限(应为 validate 前置拦截): {e}");
            }
        }
    }
}

/// Day-close system: surviving players' stock G(d), Power observations,
/// snapshot-day distribution, and end-of-run cohort slices.
struct DayCloseSystem<'a> {
    cfg: &'a SimConfig,
}

impl System<World, SimEvent> for DayCloseSystem<'_> {
    fn name(&self) -> &'static str {
        "day_close"
    }

    fn subscribed(&self, event: &SimEvent) -> bool {
        matches!(event, SimEvent::DayClose { .. })
    }

    fn update(&mut self, world: &mut World, _tick: u64, event: SimEvent) {
        let SimEvent::DayClose { day } = event else {
            unreachable!("subscribed 已过滤非 DayClose 事件")
        };
        let is_snapshot = SNAPSHOT_DAYS.contains(&day);
        let alive_at_start = world.alive_at_start[day as usize];
        let mut supply = 0i64;
        let mut snapshot_powers = Vec::new();
        let agg = &mut world.agg;
        for a in &world.actors {
            if a.churned {
                continue;
            }
            // Per-player gold stock can reach i64::MAX (saturating output,
            // ST-AUD-15); saturate the sum too
            supply = supply.saturating_add(a.gold);
            agg.observe_power(a.power);
            if is_snapshot {
                snapshot_powers.push(a.power);
            }
        }
        let cohort_final = if day == self.cfg.days {
            Some(cohort_slice(&world.actors))
        } else {
            None
        };
        agg.end_day(
            day,
            alive_at_start,
            supply,
            &snapshot_powers,
            cohort_final.as_deref(),
        );
    }
}

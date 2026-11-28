//! Online metric aggregation (doc ch. 13).
//!
//! Statistical definitions:
//! - Retention: retention_Dn = |{a : active(a,n)}| / |{a : active(a,1)}|;
//!   the denominator is players active on day 1 (the day-1 cohort). D1 is
//!   always 1; D3+ is where the information is.
//! - Inflation (primary definition): inflation(d) = (G(d) − G(d−1)) /
//!   max(G(d−1), 1), where G is the gold supply of surviving players;
//!   supplemented by sink_ratio(d) = sink(d) / max(faucet(d), 1).
//! - churn_rate(d) = new churned (d) / active at day start (d).
//! - Distribution: Power takes exact sorted quantiles on snapshot days
//!   (1/3/7/14/30); the daily mean is an exact sum. Bounded structures like
//!   histograms / t-digest are replacements for larger scales; Phase 1 does
//!   not need them.
//!
//! Aggregation uses only integer counters and integer sums; floating point
//! appears only at final ratios.

use serde::{Deserialize, Serialize};

use crate::config::{Cohort, SimConfig};

/// One day's aggregation (a point on the time series).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DayStat {
    pub day: u32,
    /// Players active that day (at least one session)
    pub active: u64,
    /// Players alive at day start
    pub alive_at_start: u64,
    /// Newly churned that day
    pub new_churned: u64,
    /// New churned / active at day start
    pub churn_rate: f64,
    pub battles: u64,
    pub wins: u64,
    /// Wins / total battles
    pub win_rate: f64,
    /// Total gold earned by all players that day
    pub gold_earned: u64,
    /// Total gold spent that day (upgrades)
    pub gold_spent: u64,
    /// Sink / faucet (doc ch. 13 auxiliary definition)
    pub sink_ratio: f64,
    /// G(d): total gold supply of surviving players at day end
    pub gold_supply: i64,
    /// (G(d) − G(d−1)) / max(G(d−1), 1). Day 1 has no G(d−1); undefined is
    /// recorded explicitly as `None` (I-008: never fill in a pseudo value
    /// like the absolute stock 4800).
    pub inflation: Option<f64>,
    /// Per-capita faucet (by that day's active players)
    pub income_per_active: f64,
    /// Per-capita sink (by that day's active players)
    pub spending_per_active: f64,
    /// Mean Power of players alive at day end
    pub mean_power: f64,
    pub levelups: u64,
    pub upgrades: u64,
}

/// Power distribution on a snapshot day (exact quantiles).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerSnapshot {
    pub day: u32,
    pub n: u64,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
}

/// End-of-run cohort slice (minimal implementation of doc ch. 13 "slice
/// output by cohort"). String fields: the serialized JSON shape is unchanged
/// (&str serializes the same); owning is for reading results JSON back
/// (Deserialize — the A/B bridge feeds a finished run into the kernel for
/// comparison).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CohortStat {
    pub cohort: String,
    pub count: u64,
    pub churned: u64,
    pub mean_power: f64,
    pub mean_gold: f64,
    pub mean_level: f64,
}

/// All metric output of one replicate.
/// String fields (schema/model/cohort) serialize to JSON byte-for-byte the
/// same as &str; owning exists only for Deserialize: results JSON can be
/// read back into the kernel as-is (A/B bridge, WB-03.10) — no second,
/// partially-mirrored struct.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunMetrics {
    pub schema_version: String,
    pub model_version: String,
    pub config_hash: String,
    pub replicate: u32,
    pub seed: u64,
    pub players: u32,
    pub days: u32,
    /// Players active on day 1 (retention denominator)
    pub day1_cohort: u64,
    pub retention_d1: Option<f64>,
    pub retention_d3: Option<f64>,
    pub retention_d7: Option<f64>,
    pub retention_d14: Option<f64>,
    pub retention_d30: Option<f64>,
    /// Cumulative churn count and churn rate at run end
    pub churn_total: u64,
    pub churn_rate_total: f64,
    /// Win rate accumulated over the whole run
    pub win_rate: f64,
    pub gold_earned_total: u64,
    pub gold_spent_total: u64,
    /// Share of gold earned by the whale cohort (no payment semantics,
    /// doc ch. 13)
    pub whale_gold_share: f64,
    /// Mean of the daily inflation series (d ≥ 2)
    pub inflation_daily_mean: f64,
    /// inflation on the last day; days==1 has no G(d−1), undefined → `None`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inflation_last: Option<f64>,
    /// Mean of the daily sink_ratio series
    pub sink_ratio_mean: f64,
    /// Gacha KPI (doc ch. 24 R2): expected pulls E[T] = total pulls / total
    /// hits (per actor, one "stop at first hit" session); None and excluded
    /// from JSON when gacha is unconfigured (golden snapshots unchanged)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gacha_pulls_to_hit: Option<f64>,
    /// Loot gold slice (per capita, docs/loot-settlement-design.md): gold
    /// settled by loot / player count; None and excluded from JSON when
    /// loot is unconfigured (golden snapshots unchanged). The full amount is
    /// also counted into gold_earned_total
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loot_gold_per_player: Option<f64>,
    pub power_snapshots: Vec<PowerSnapshot>,
    pub cohort_stats: Vec<CohortStat>,
    pub day_stats: Vec<DayStat>,
}

/// Linearly interpolated quantile. `sorted` must be ascending; p ∈ [0, 100].
pub fn percentile(sorted: &[i64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0] as f64;
    }
    let p = p.clamp(0.0, 100.0);
    let idx = p / 100.0 * (sorted.len() - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - lo as f64;
    sorted[lo] as f64 * (1.0 - frac) + sorted[hi] as f64 * frac
}

/// Snapshot days (when the Power distribution takes exact quantiles).
pub const SNAPSHOT_DAYS: [u32; 5] = [1, 3, 7, 14, 30];

#[derive(Default)]
struct DayAcc {
    active: u64,
    new_churned: u64,
    battles: u64,
    wins: u64,
    gold_earned: u64,
    gold_spent: u64,
    whale_gold: u64,
    levelups: u64,
    upgrades: u64,
    power_sum: i128,
    power_count: u64,
}

/// Incremental aggregator within a single run.
pub struct RunAggregator {
    players: u32,
    days: u32,
    day1_cohort: u64,
    /// Per day, "actives within the day-1 cohort" (indices 1..=days)
    active_in_cohort: Vec<u64>,
    cur: DayAcc,
    day_stats: Vec<DayStat>,
    power_snapshots: Vec<PowerSnapshot>,
    final_cohort_stats: Option<Vec<CohortStat>>,
    gold_earned_total: u64,
    gold_spent_total: u64,
    whale_gold_total: u64,
    battles_total: u64,
    wins_total: u64,
    churn_total: u64,
    prev_supply: i64,
    sink_ratio_sum: f64,
    inflation_sum: f64,
    inflation_days: u64,
    inflation_last: Option<f64>,
    gacha_pulls_total: u64,
    gacha_hits_total: u64,
    loot_gold_total: u64,
    /// Whether the config has gold-type loot rewards (decides whether
    /// loot_gold_per_player is measurable: with gold rewards, 0 is still a
    /// measured value and must be reported; pure-xp / unconfigured means the
    /// slice has no definition)
    loot_gold_capable: bool,
}

impl RunAggregator {
    pub fn new(cfg: &SimConfig) -> Self {
        Self {
            players: cfg.players,
            days: cfg.days,
            day1_cohort: 0,
            active_in_cohort: vec![0; cfg.days as usize + 1],
            cur: DayAcc::default(),
            day_stats: Vec::with_capacity(cfg.days as usize),
            power_snapshots: Vec::new(),
            final_cohort_stats: None,
            gold_earned_total: 0,
            gold_spent_total: 0,
            whale_gold_total: 0,
            battles_total: 0,
            wins_total: 0,
            churn_total: 0,
            prev_supply: 0,
            sink_ratio_sum: 0.0,
            inflation_sum: 0.0,
            inflation_days: 0,
            inflation_last: None,
            gacha_pulls_total: 0,
            gacha_hits_total: 0,
            loot_gold_total: 0,
            loot_gold_capable: cfg.loot_gold_measurable(),
        }
    }

    /// Player active that day (at least one session). Day 1 enters the
    /// retention denominator.
    pub fn mark_active(&mut self, day: u32, in_day1_cohort: bool) {
        self.cur.active += 1;
        if day == 1 {
            self.day1_cohort += 1;
            self.active_in_cohort[1] += 1;
        } else if in_day1_cohort {
            self.active_in_cohort[day as usize] += 1;
        }
    }

    /// One battle settlement (win or lose). `gold_gain` is the amount
    /// actually credited (whale multiplier included).
    ///
    /// Gold accumulation saturates: a single battle's yield can saturate to
    /// i64::MAX (ST-AUD-15); a plain `+=` on the total would panic in debug
    /// builds and wrap in release.
    pub fn record_battle(&mut self, win: bool, gold_gain: u64, is_whale: bool) {
        self.cur.battles += 1;
        self.battles_total += 1;
        if win {
            self.cur.wins += 1;
            self.wins_total += 1;
        }
        self.cur.gold_earned = self.cur.gold_earned.saturating_add(gold_gain);
        self.gold_earned_total = self.gold_earned_total.saturating_add(gold_gain);
        if is_whale {
            self.cur.whale_gold = self.cur.whale_gold.saturating_add(gold_gain);
            self.whale_gold_total = self.whale_gold_total.saturating_add(gold_gain);
        }
    }

    /// Output of one training session (friction #4): gold enters the economy
    /// but not combat stats (training is not combat; the win-rate denominator
    /// excludes it).
    pub fn record_training(&mut self, gold_gain: u64) {
        self.cur.gold_earned = self.cur.gold_earned.saturating_add(gold_gain);
        self.gold_earned_total = self.gold_earned_total.saturating_add(gold_gain);
    }

    pub fn record_upgrade(&mut self, cost: i64) {
        let spent = u64::try_from(cost).unwrap_or_else(|_| {
            panic!("record_upgrade 收到负成本 {cost}(validate 已前置拦截,运行时不可能)")
        });
        self.cur.gold_spent = self.cur.gold_spent.saturating_add(spent);
        self.gold_spent_total = self.gold_spent_total.saturating_add(spent);
        self.cur.upgrades += 1;
    }

    pub fn record_levelup(&mut self, n: u32) {
        self.cur.levelups += n as u64;
    }

    /// Player churns that day (already active earlier that day; day-1 cohort
    /// accounting is unaffected).
    pub fn record_churn(&mut self) {
        self.cur.new_churned += 1;
        self.churn_total += 1;
    }

    /// Gacha session settlement (doc ch. 24 R2): accumulates pulls and hits,
    /// kept out of daily stats (gacha runs in the tick-0 account-opening
    /// session, belonging to no day).
    pub fn record_gacha(&mut self, pulls: u64, hits: u64) {
        self.gacha_pulls_total += pulls;
        self.gacha_hits_total += hits;
    }

    /// Loot gold slice: records only the loot's own amount (the full yield
    /// is already credited to `gold_earned_total` via `record_battle`; this
    /// is the slice definition, avoiding double counting)
    pub fn record_loot(&mut self, gold: u64) {
        self.loot_gold_total = self.loot_gold_total.saturating_add(gold);
    }

    pub fn observe_power(&mut self, power: i64) {
        self.cur.power_sum += power as i128;
        self.cur.power_count += 1;
    }

    /// Close the day. `supply` is the total gold stock G(d) of surviving
    /// players; `snapshot_powers` carries alive players' Power on snapshot
    /// days (empty slice otherwise); pass `cohort_final` on the last day.
    pub fn end_day(
        &mut self,
        day: u32,
        alive_at_start: u64,
        supply: i64,
        snapshot_powers: &[i64],
        cohort_final: Option<&[CohortStat]>,
    ) {
        // I-008 / ST-AUD-08: day==1 has no G(d−1), inflation undefined.
        // The old formula prev_supply.max(1) treated the absolute stock as a
        // growth rate (supply/1); golden snapshots measured 4800.0. Now
        // explicitly None; the aggregation layer treats it as absent on
        // day==1.
        let inflation = if day == 1 {
            None
        } else {
            Some((supply - self.prev_supply) as f64 / self.prev_supply.max(1) as f64)
        };
        let sink_ratio = self.cur.gold_spent as f64 / self.cur.gold_earned.max(1) as f64;
        let stat = DayStat {
            day,
            active: self.cur.active,
            alive_at_start,
            new_churned: self.cur.new_churned,
            churn_rate: self.cur.new_churned as f64 / alive_at_start.max(1) as f64,
            battles: self.cur.battles,
            wins: self.cur.wins,
            // Defensive clamp [0,1]: record_battle guarantees wins ≤ battles,
            // but if aggregation or future call sites introduce double
            // counting, the win rate must not leak an impossible value
            // (>100% / negative)
            win_rate: (self.cur.wins as f64 / self.cur.battles.max(1) as f64).clamp(0.0, 1.0),
            gold_earned: self.cur.gold_earned,
            gold_spent: self.cur.gold_spent,
            sink_ratio,
            gold_supply: supply,
            inflation,
            income_per_active: self.cur.gold_earned as f64 / self.cur.active.max(1) as f64,
            spending_per_active: self.cur.gold_spent as f64 / self.cur.active.max(1) as f64,
            mean_power: if self.cur.power_count > 0 {
                self.cur.power_sum as f64 / self.cur.power_count as f64
            } else {
                0.0
            },
            levelups: self.cur.levelups,
            upgrades: self.cur.upgrades,
        };
        if day >= 2 {
            self.inflation_sum += inflation.unwrap_or(0.0);
            self.inflation_days += 1;
        }
        self.inflation_last = inflation;
        self.sink_ratio_sum += sink_ratio;
        self.prev_supply = supply;

        if SNAPSHOT_DAYS.contains(&day) {
            let mut sorted = snapshot_powers.to_vec();
            sorted.sort_unstable();
            self.power_snapshots.push(PowerSnapshot {
                day,
                n: sorted.len() as u64,
                p50: percentile(&sorted, 50.0),
                p90: percentile(&sorted, 90.0),
                p99: percentile(&sorted, 99.0),
            });
        }
        if let Some(cs) = cohort_final {
            self.final_cohort_stats = Some(cs.to_vec());
        }
        self.day_stats.push(stat);
        self.cur = DayAcc::default();
    }

    /// Summarize into RunMetrics.
    pub fn finish(self, cfg: &SimConfig, replicate: u32, seed: u64) -> RunMetrics {
        let last_day = self.days;
        let ret = |n: u32| -> Option<f64> {
            if n > last_day || self.day1_cohort == 0 {
                return None;
            }
            Some(self.active_in_cohort[n as usize] as f64 / self.day1_cohort as f64)
        };
        RunMetrics {
            schema_version: crate::SCHEMA_VERSION.to_string(),
            model_version: crate::MODEL_VERSION.to_string(),
            config_hash: crate::config::config_hash(cfg),
            replicate,
            seed,
            players: self.players,
            days: self.days,
            day1_cohort: self.day1_cohort,
            retention_d1: ret(1),
            retention_d3: ret(3),
            retention_d7: ret(7),
            retention_d14: ret(14),
            retention_d30: ret(30),
            churn_total: self.churn_total,
            churn_rate_total: self.churn_total as f64 / self.players.max(1) as f64,
            // Defensive clamp [0,1] (as above: definition unchanged, only
            // guaranteeing it stays in bounds)
            win_rate: (self.wins_total as f64 / self.battles_total.max(1) as f64).clamp(0.0, 1.0),
            gold_earned_total: self.gold_earned_total,
            gold_spent_total: self.gold_spent_total,
            whale_gold_share: self.whale_gold_total as f64 / self.gold_earned_total.max(1) as f64,
            inflation_daily_mean: if self.inflation_days > 0 {
                self.inflation_sum / self.inflation_days as f64
            } else {
                0.0
            },
            inflation_last: self.inflation_last,
            sink_ratio_mean: self.sink_ratio_sum / self.days.max(1) as f64,
            gacha_pulls_to_hit: if self.gacha_hits_total > 0 {
                Some(self.gacha_pulls_total as f64 / self.gacha_hits_total as f64)
            } else {
                None
            },
            // Slice definition = "gold-type loot rewards exist": if so, 0 is
            // still a measured value (zero wins → 0.0 must still be
            // reported); pure-xp / unconfigured has no gold definition and
            // the key is absent
            loot_gold_per_player: if self.loot_gold_capable {
                Some(self.loot_gold_total as f64 / self.players.max(1) as f64)
            } else {
                None
            },
            power_snapshots: self.power_snapshots,
            cohort_stats: self.final_cohort_stats.unwrap_or_default(),
            day_stats: self.day_stats,
        }
    }
}

/// End-of-run cohort slice stats (passed to `end_day` only on the last
/// day's close).
pub fn cohort_slice(actors: &[crate::world::Actor]) -> Vec<CohortStat> {
    let mut stats = Cohort::ALL.map(|c| CohortStat {
        cohort: c.name().to_string(),
        count: 0,
        churned: 0,
        mean_power: 0.0,
        mean_gold: 0.0,
        mean_level: 0.0,
    });
    for a in actors {
        let s = &mut stats[a.cohort.index()];
        s.count += 1;
        if a.churned {
            s.churned += 1;
        }
        s.mean_power += a.power as f64;
        s.mean_gold += a.gold as f64;
        s.mean_level += a.level as f64;
    }
    for s in &mut stats {
        let n = s.count.max(1) as f64;
        s.mean_power /= n;
        s.mean_gold /= n;
        s.mean_level /= n;
    }
    stats.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_interpolation() {
        let v = vec![10, 20, 30, 40];
        assert_eq!(percentile(&v, 0.0), 10.0);
        assert_eq!(percentile(&v, 100.0), 40.0);
        assert_eq!(percentile(&v, 50.0), 25.0); // (20+30)/2
        assert_eq!(percentile(&v, 75.0), 32.5); // 30 + 0.5*(40-30)
    }

    #[test]
    fn percentile_empty_and_single() {
        assert_eq!(percentile(&[], 50.0), 0.0);
        assert_eq!(percentile(&[7], 99.0), 7.0);
    }

    #[test]
    fn summary_retention_denominator_day1_cohort() {
        let cfg = SimConfig {
            players: 4,
            days: 7,
            ..SimConfig::default()
        };
        let mut agg = RunAggregator::new(&cfg);
        // day1: all 4 players active
        for _ in 0..4 {
            agg.mark_active(1, false);
        }
        // day2: 3 of the day-1 cohort active
        for _ in 0..3 {
            agg.mark_active(2, true);
        }
        agg.end_day(1, 4, 0, &[100, 100, 100, 100], None);
        agg.end_day(2, 4, 0, &[100, 100, 100], None);
        for d in 3..=7 {
            agg.end_day(d, 3, 0, &[], None);
        }
        let m = agg.finish(&cfg, 0, cfg.base_seed);
        assert_eq!(m.day1_cohort, 4);
        assert_eq!(m.retention_d1, Some(1.0));
        assert_eq!(m.retention_d3, Some(0.0));
        assert_eq!(m.retention_d7, Some(0.0));
        assert!(m.retention_d14.is_none()); // beyond the run's day span
        assert_eq!(m.power_snapshots.len(), 3); // snapshot days 1/3/7 ⊆ run window
    }

    /// 2026-11-06 audit finding: inflation_last is undefined for a
    /// single-day run (days==1); the old path recorded 0 and exported it in
    /// the summary, so consumers would mistake the last-day inflation rate
    /// as zero. Now explicitly None when days==1 (same definition as the
    /// day==1 inflation; excluded from JSON).
    #[test]
    fn inflation_last_undefined_when_single_day() {
        let cfg = SimConfig {
            players: 4,
            days: 1,
            ..SimConfig::default()
        };
        let mut agg = RunAggregator::new(&cfg);
        for _ in 0..4 {
            agg.mark_active(1, false);
        }
        agg.end_day(1, 4, 0, &[], None);
        let m = agg.finish(&cfg, 0, cfg.base_seed);
        assert_eq!(m.inflation_last, None, "days==1 时 inflation_last 无定义");
    }

    /// Audit finding 2026-11-04: for pure-xp loot (all gold 0, xp>0, valid
    /// per validate), `loot_gold_capable` must be false and
    /// loot_gold_per_player absent — this KPI measures gold-type rewards
    /// only; the mere presence of a loot section does not make it measurable.
    #[test]
    fn pure_xp_loot_not_gold_capable() {
        use crate::config::{LootConfig, LootReward, LootTableConfig};
        let mut tables = std::collections::BTreeMap::new();
        tables.insert(
            "chest".to_string(),
            LootTableConfig {
                weights: [("potion".to_string(), 1.0)].into(),
            },
        );
        let mut rewards = std::collections::BTreeMap::new();
        rewards.insert("potion".to_string(), LootReward { gold: 0, xp: 10 });
        let cfg = SimConfig {
            players: 4,
            days: 7,
            loot: Some(LootConfig {
                rate_mult: 1.0,
                on_victory: "chest".to_string(),
                tables,
                rewards,
            }),
            ..SimConfig::default()
        };
        assert!(!cfg.loot_gold_measurable(), "纯经验掉落无金币口径");
        let mut agg = RunAggregator::new(&cfg);
        for _ in 0..4 {
            agg.mark_active(1, false);
        }
        for d in 1..=7 {
            agg.end_day(d, 4, 0, &[], None);
        }
        let m = agg.finish(&cfg, 0, cfg.base_seed);
        assert!(
            m.loot_gold_per_player.is_none(),
            "纯经验掉落不应产出金币切片"
        );
    }

    /// With gold-type rewards, loot_gold_per_player reports the measured 0.0
    /// even at zero wins.
    #[test]
    fn gold_loot_capable_even_when_zero_wins() {
        use crate::config::{LootConfig, LootReward, LootTableConfig};
        let mut tables = std::collections::BTreeMap::new();
        tables.insert(
            "chest".to_string(),
            LootTableConfig {
                weights: [("pouch".to_string(), 1.0)].into(),
            },
        );
        let mut rewards = std::collections::BTreeMap::new();
        rewards.insert("pouch".to_string(), LootReward { gold: 5, xp: 0 });
        let cfg = SimConfig {
            players: 4,
            days: 7,
            loot: Some(LootConfig {
                rate_mult: 1.0,
                on_victory: "chest".to_string(),
                tables,
                rewards,
            }),
            ..SimConfig::default()
        };
        assert!(cfg.loot_gold_measurable(), "金币型奖励应可测");
        let mut agg = RunAggregator::new(&cfg);
        for _ in 0..4 {
            agg.mark_active(1, false);
        }
        for d in 1..=7 {
            agg.end_day(d, 4, 0, &[], None);
        }
        let m = agg.finish(&cfg, 0, cfg.base_seed);
        assert_eq!(
            m.loot_gold_per_player,
            Some(0.0),
            "金币口径下 0 胜利 = 实测 0.0"
        );
    }
}

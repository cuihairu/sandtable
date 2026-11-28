//! Gacha pity system (doc ch. 24 R2): pity state machine + pull-count KPI.
//!
//! State machine semantics (config surface [`crate::config::GachaConfig`]):
//! - Single-pull success rate `p' = min(1, base_rate + max(0, n − pity_soft_start + 1)·pity_soft_step)`,
//!   where n = pulls since the last hit (1-based, = since_hit + 1); `pity_soft_start` is the first
//!   pull that receives a rate bonus (1-based, matching the official "soft pity starts at pull N" disclosure;
//!   the 2026-10-31 calibration corrected a +2-pull offset in the old implementation: the old
//!   `max(0, k − soft_start)` made soft pity actually start at pull soft_start+2);
//! - Hard pity: when `n ≥ pity_hard > 0`, `p' = 1` (pull pity_hard is a guaranteed hit);
//! - Soft pity applies only when `pity_soft_step > 0` (zero bonus before the start point, so it degrades naturally).
//! - Featured layer (2026-11-01 calibration, `featured_rate` / `featured_guarantee`): after a 5★ hit, independently decide
//!   whether it is the featured target (keyed [`Purpose::GachaFeatured`]); after `featured_guarantee` consecutive
//!   off-target results, the next 5★ is guaranteed to be the target. This layer does not change the 5★ rate surface
//!   and uses a separate RNG stream — with no featured config, the 5★ stream is byte-identical (CRN-comparable).
//!
//! Determinism: each pull consumes a keyed [`Purpose::Gacha`] event; the pity counters are actor
//! deterministic state and **do not enter the RNG key** — changing pity parameters changes only the rate
//! surface, not the key (CRN preserved, so A/B arms stay comparable with the same per-player keys).

use crate::config::GachaConfig;
use crate::rng::{DayRng, Purpose};
use crate::world::Actor;

/// Hit rate for the next pull: base rate + soft-pity bonus, clamped to 1 by hard pity.
/// `since_hit` is the consecutive misses since the last hit, so this pull is number `since_hit + 1`.
pub fn hit_rate(cfg: &GachaConfig, since_hit: u64) -> f64 {
    let mut p = cfg.base_rate;
    if cfg.pity_soft_step > 0.0 {
        // Bonus for pull n = since_hit + 1 is max(0, n − pity_soft_start + 1)·step.
        // Use i128 to avoid u64 underflow (when soft_start < 2, n − soft_start + 1 can be zero or positive).
        let n = since_hit as i128 + 1;
        let bonus = (n - cfg.pity_soft_start as i128 + 1).max(0) as f64 * cfg.pity_soft_step;
        p += bonus;
    }
    if cfg.pity_hard > 0 && since_hit + 1 >= cfg.pity_hard {
        p = 1.0;
    }
    p.min(1.0)
}

/// One gacha session: pull until the first hit (session semantics: the pull-count KPI is the
/// expected pulls E[T] under "pull until hit"), updating the actor's counters and returning the pulls
/// consumed. Exceeding [`crate::config::MAX_GACHA_PULLS`] returns a structured error (defense in depth;
/// validate already guarantees a base_rate floor / pity, so normal configs never reach it).
pub fn pull_until_hit(
    rng: &mut DayRng,
    actor: &mut Actor,
    cfg: &GachaConfig,
) -> crate::Result<u64> {
    let before = actor.gacha_pulls;
    loop {
        let p = hit_rate(cfg, actor.gacha_since_hit);
        actor.gacha_pulls += 1;
        if rng.chance(Purpose::Gacha, p) {
            actor.gacha_hits += 1;
            actor.gacha_since_hit = 0;
            return Ok(actor.gacha_pulls - before);
        }
        actor.gacha_since_hit += 1;
        if actor.gacha_pulls - before > crate::config::MAX_GACHA_PULLS {
            return Err(crate::Error::Config(format!(
                "抽卡会话超过最大抽数 {}",
                crate::config::MAX_GACHA_PULLS
            )));
        }
    }
}

/// Featured verdict: whether the next 5★ is forced to the featured target after consecutive
/// off-target results reach the threshold. Holds only when `featured_rate > 0` (a target concept
/// exists) and `featured_guarantee > 0`.
pub fn featured_is_guaranteed(cfg: &GachaConfig, off_featured: u64) -> bool {
    cfg.featured_rate > 0.0 && cfg.featured_guarantee > 0 && off_featured >= cfg.featured_guarantee
}

/// Session semantics for pulling the "featured target": repeat 5★ hits until the featured target
/// is hit; off-target 5★s accumulate the featured counter (`actor.gacha_off_featured`), which resets on
/// a target hit. With `featured_rate <= 0` (no target concept, e.g. the standard pool) this degrades to
/// [`pull_until_hit`].
///
/// Featured semantics (2026-11-01 calibration, provenance in `data/public/genshin/sources.md`):
/// character pool `featured_rate = 0.5` / `featured_guarantee = 1` (50/50, UP guaranteed after a loss);
/// weapon pool from Version 5.0: `0.375` / `1` (two UP items at 37.5% each, one chosen target,
/// 160 pulls worst case; previously 240 with two guarantee points); standard pool `0` / `0` (no featured layer).
pub fn pull_until_featured(
    rng: &mut DayRng,
    actor: &mut Actor,
    cfg: &GachaConfig,
) -> crate::Result<u64> {
    if cfg.featured_rate <= 0.0 {
        return pull_until_hit(rng, actor, cfg);
    }
    let before = actor.gacha_pulls;
    loop {
        // The 5★ rate surface is independent of the featured layer: first run a separate 5★ hit
        // session, then decide whether it is the target.
        pull_until_hit(rng, actor, cfg)?;
        let p = if featured_is_guaranteed(cfg, actor.gacha_off_featured) {
            1.0
        } else {
            cfg.featured_rate
        };
        if rng.chance(Purpose::GachaFeatured, p) {
            actor.gacha_off_featured = 0;
            return Ok(actor.gacha_pulls - before);
        }
        actor.gacha_off_featured += 1;
        if actor.gacha_pulls - before > crate::config::MAX_GACHA_PULLS {
            return Err(crate::Error::Config(format!(
                "抽卡会话超过最大抽数 {}",
                crate::config::MAX_GACHA_PULLS
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(base_rate: f64, pity_hard: u64, soft_start: u64, soft_step: f64) -> GachaConfig {
        GachaConfig {
            base_rate,
            pity_hard,
            pity_soft_start: soft_start,
            pity_soft_step: soft_step,
            featured_rate: 0.0,
            featured_guarantee: 0,
        }
    }

    /// State machine pointwise: with no pity the rate is always the base rate; hard pity clamps to 1
    /// at pull pity_hard; soft pity ramps linearly from its start point and clamps to 1; when both
    /// apply, hard wins (= 1); with step = 0 the soft-pity layer has no effect at all.
    #[test]
    fn hit_rate_state_machine_points() {
        let c = cfg(0.02, 0, 0, 0.0);
        for k in [0u64, 5, 100, 1000] {
            assert_eq!(hit_rate(&c, k), 0.02, "无保底 k={k}");
        }

        let hard = cfg(0.02, 50, 0, 0.0);
        assert_eq!(hit_rate(&hard, 0), 0.02);
        assert_eq!(hit_rate(&hard, 47), 0.02); // k+1 = 48 < 50
        assert_eq!(hit_rate(&hard, 48), 0.02); // k+1 = 49 < 50
        assert_eq!(hit_rate(&hard, 49), 1.0); // k+1 = 50 → guaranteed hit

        let soft = cfg(0.02, 0, 40, 0.05);
        assert_eq!(hit_rate(&soft, 0), 0.02); // pull 1: no bonus before the start point
        assert_eq!(hit_rate(&soft, 38), 0.02); // pull 39: no bonus before the start point (40)
        assert_eq!(hit_rate(&soft, 39), 0.02 + 0.05); // pull 40 = start point, bonus 1·0.05
        assert_eq!(hit_rate(&soft, 40), 0.02 + 2.0 * 0.05); // pull 41: bonus 2·0.05
        assert_eq!(hit_rate(&soft, 60), 1.0); // bonus 22·0.05 → clamped to 1

        let both = cfg(0.02, 50, 40, 0.05);
        assert_eq!(hit_rate(&both, 45), 0.02 + 7.0 * 0.05); // pull 46: soft-pity ramp 0.02 + 7·0.05
        assert_eq!(hit_rate(&both, 49), 1.0); // hard pity overrides soft pity

        // step = 0 → soft pity has no effect at all (even with the start point at 0)
        let no_soft = cfg(0.02, 0, 0, 0.0);
        assert_eq!(hit_rate(&no_soft, 100), 0.02);
    }

    /// Session semantics: pull_until_hit yields exactly one hit and keeps counters self-consistent
    /// (pulls = accumulated since_hit + 1; a hit clears since_hit).
    #[test]
    fn session_exactly_one_hit() {
        for i in 0..50u64 {
            let mut rng = DayRng::new(7, i, 0);
            let mut a = new_actor(i);
            pull_until_hit(&mut rng, &mut a, &cfg(0.02, 80, 0, 0.0)).unwrap();
            assert_eq!(a.gacha_hits, 1);
            assert!(
                a.gacha_pulls <= 80,
                "硬保底 80 内必中:pulls={}",
                a.gacha_pulls
            );
            assert_eq!(a.gacha_since_hit, 0);
            // pulls − 1 = consecutive misses before the hit; the hit clears them, so we can only
            // verify from the pulls side: the next session starts from scratch (covered by the
            // counter handoff test below)
        }
    }

    /// Pity counter handoff across sessions: a hit clears since_hit and the next session ramps up
    /// from the base rate again (the same actor reuses the same RNG stream, with Gacha counters
    /// advancing sequentially).
    #[test]
    fn session_counter_resets_after_hit() {
        let c = cfg(0.02, 60, 0, 0.0);
        let mut rng = DayRng::new(7, 3, 0);
        let mut a = new_actor(3);
        for _ in 0..3 {
            pull_until_hit(&mut rng, &mut a, &c).unwrap();
            assert_eq!(a.gacha_since_hit, 0);
        }
        assert_eq!(a.gacha_hits, 3);
        assert!(
            a.gacha_pulls <= 180,
            "三次会话各 ≤ 60 抽:pulls={}",
            a.gacha_pulls
        );
    }

    /// Soft-pity direction (CRN): under the same keyed stream, the ramped rate surface gives a
    /// strictly lower mean pull count than the no-pity baseline.
    #[test]
    fn soft_pity_reduces_pulls() {
        let base = cfg(0.02, 0, 0, 0.0);
        let soft = cfg(0.02, 0, 10, 0.05);
        let mean = |c: &GachaConfig| -> f64 {
            let n = 500u64;
            (0..n)
                .map(|i| {
                    let mut rng = DayRng::new(7, i, 0);
                    let mut a = new_actor(i);
                    pull_until_hit(&mut rng, &mut a, c).unwrap();
                    a.gacha_pulls as f64
                })
                .sum::<f64>()
                / n as f64
        };
        let mb = mean(&base);
        let ms = mean(&soft);
        assert!(ms < mb, "软保底应降抽数:soft={ms} 应 < base={mb}");
    }

    /// No-pity geometric expectation: E[T] = 1/p. Baseline p=0.02 → 50 pulls, checked against the CI.
    #[test]
    fn no_pity_pulls_match_closed_form() {
        let c = cfg(0.02, 0, 0, 0.0);
        let n = 2000u64;
        let mean: f64 = (0..n)
            .map(|i| {
                let mut rng = DayRng::new(42, i, 0);
                let mut a = new_actor(i);
                pull_until_hit(&mut rng, &mut a, &c).unwrap();
                a.gacha_pulls as f64
            })
            .sum::<f64>()
            / n as f64;
        // Geometric σ = √(1−p)/p ≈ 49.5 → with n=2000, SE ≈ 1.1; allow 4.0 headroom
        assert!((mean - 50.0).abs() < 4.0, "E[T] = 1/p = 50,实测 {mean}");
    }

    /// Hard-pity closed form: E[T] = Σ_{t=1..H-1} t·(1−p)^{t−1}·p + H·(1−p)^{H−1}.
    /// p=0.02, H=50 → ≈ 31.79 (doc ch. 24 R2 acceptance figure).
    #[test]
    fn hard_pity_pulls_match_closed_form() {
        let c = cfg(0.02, 50, 0, 0.0);
        let n = 2000u64;
        let mean: f64 = (0..n)
            .map(|i| {
                let mut rng = DayRng::new(42, i, 0);
                let mut a = new_actor(i);
                pull_until_hit(&mut rng, &mut a, &c).unwrap();
                a.gacha_pulls as f64
            })
            .sum::<f64>()
            / n as f64;
        let p: f64 = 0.02;
        let analytic: f64 = (1..=49)
            .map(|t| t as f64 * (1.0 - p).powi(t - 1) * p)
            .sum::<f64>()
            + 50.0 * (1.0 - p).powi(49);
        // σ ≈ 22 → SE ≈ 0.5; allow 1.0 headroom
        assert!(
            (mean - analytic).abs() < 1.0,
            "E[T] 解析 {analytic} vs 实测 {mean}"
        );
    }

    /// Featured layer: featured_rate ≤ 0 degrades to a single-layer 5★ session (identical pull
    /// counts pointwise); the verdict is true at the featured threshold; with featured enabled the
    /// session hits the target within finitely many 5★s and clears the counter; with no guarantee
    /// (featured_guarantee=0) each 5★ is judged independently.
    #[test]
    fn featured_layer_semantics() {
        // No target concept → pull_until_featured and pull_until_hit give identical pull counts pointwise
        let plain = cfg(0.02, 50, 0, 0.0);
        for i in 0..30u64 {
            let mut r1 = DayRng::new(7, i, 0);
            let mut r2 = DayRng::new(7, i, 0);
            let mut a1 = new_actor(i);
            let mut a2 = new_actor(i);
            assert_eq!(
                pull_until_featured(&mut r1, &mut a1, &plain).unwrap(),
                pull_until_hit(&mut r2, &mut a2, &plain).unwrap()
            );
            assert_eq!(a1.gacha_off_featured, 0);
        }

        // Featured threshold verdict: featured_guarantee=1 → after 1 consecutive off-target
        // result, the target is guaranteed
        let mut c = cfg(0.02, 50, 0, 0.0);
        c.featured_rate = 0.5;
        c.featured_guarantee = 1;
        assert!(!featured_is_guaranteed(&c, 0));
        assert!(featured_is_guaranteed(&c, 1));
        assert!(featured_is_guaranteed(&c, 5));

        // With featured: the session hits the target, clears the counter on hit, and uses ≤ 2
        // 5★s worst case × hard pity 50 pulls
        for i in 0..200u64 {
            let mut rng = DayRng::new(11, i, 0);
            let mut a = new_actor(i);
            pull_until_featured(&mut rng, &mut a, &c).unwrap();
            assert!(
                a.gacha_hits >= 1 && a.gacha_hits <= 2,
                "hits={}",
                a.gacha_hits
            );
            assert_eq!(a.gacha_off_featured, 0, "命中目标后定轨计数清零");
            assert!(
                a.gacha_pulls <= 100,
                "最坏 2×50=100:pulls={}",
                a.gacha_pulls
            );
        }
    }

    /// No guarantee (featured_guarantee=0): each 5★ is judged independently, and the number of
    /// 5★s per target-hit session is geometric (mean 2 5★s).
    #[test]
    fn featured_without_guarantee_is_geometric() {
        let mut c = cfg(0.02, 50, 0, 0.0);
        c.featured_rate = 0.5;
        c.featured_guarantee = 0;
        let n = 2000u64;
        let mean_hits: f64 = (0..n)
            .map(|i| {
                let mut rng = DayRng::new(42, i, 0);
                let mut a = new_actor(i);
                pull_until_featured(&mut rng, &mut a, &c).unwrap();
                a.gacha_hits as f64
            })
            .sum::<f64>()
            / n as f64;
        // E[#5★] = 1/0.5 = 2, σ=√2 → SE≈0.03; allow 0.25 headroom
        assert!((mean_hits - 2.0).abs() < 0.25, "E[#5★]=2,实测 {mean_hits}");
    }

    /// ST-AUD-03: with an extremely low base_rate (no pity), a single session exceeding
    /// `MAX_GACHA_PULLS` returns a structured error rather than looping forever — defense in depth
    /// works.
    #[test]
    fn session_capped_at_max_pulls() {
        // Deliberately construct no pity + a base_rate below the validate floor (call the function
        // directly, bypassing validate to exercise the function's own defense).
        let c = cfg(1e-9, 0, 0, 0.0);
        let mut rng = DayRng::new(7, 0, 0);
        let mut a = new_actor(0);
        let err = pull_until_hit(&mut rng, &mut a, &c).unwrap_err();
        assert!(err.to_string().contains("最大抽数"), "应报超限错误: {err}");
        assert!(a.gacha_pulls <= crate::config::MAX_GACHA_PULLS + 1);
    }

    fn new_actor(id: u64) -> Actor {
        Actor {
            id,
            cohort: crate::config::Cohort::Core,
            attack: 0,
            defense: 0,
            hp: 0,
            level: 1,
            xp_into_level: 0,
            upgrades: 0,
            upgrade_cost_next: 0,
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
        }
    }
}

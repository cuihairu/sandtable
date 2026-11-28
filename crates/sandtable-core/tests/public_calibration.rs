//! Public-benchmark calibration tests (2026-10-31, pool expanded 2026-11-01):
//! the sandtable gacha-pity model vs public data.
//!
//! Benchmarks:
//! - Official published figures (Genshin Impact 5★ character/standard):
//!   base 0.600%, consolidated (with pity) 1.600%, guaranteed within 90
//!   pulls, soft pity from pull 74 adding roughly +6% per pull; weapon
//!   banner: 0.700%/1.850%/80 hard/63 soft/+4.3% (back-solved from the
//!   official consolidated rate).
//! - Community full-population samples (data/public/genshin/
//!   {character-event,weapon_event,standard,chronicled_wish}-pity.json,
//!   MsExcel85/genshin-drop-rate, HoYolab 2025-06-10).
//!
//! Assertions:
//! - Character/standard model under official parameters (0.006/90/74/0.06)
//!   reproduces the exact distribution: guaranteed within the 90 hard pity,
//!   pulls 1..73 flat at 0.6%, consolidated 1/mean within 0.1pp of the
//!   official 1.6%, mean vs 1/0.016=62.5;
//! - Weapon model (0.007/80/63/0.043): 80 hard pity, pulls 1..62 flat at
//!   0.7%, consolidated within 0.1pp of the official 1.85%, pull-79 rate
//!   surface < 100% (no premature saturation);
//! - The model's soft-pity segment (character 74..=83, the monotonic
//!   trustworthy segment of the community rates) matches the community
//!   empirical per-pull conditional rates within 1.5pp; for pulls 84..=89
//!   the community rates fall back non-monotonically (judged a high-pull
//!   data artifact, see sources.md); the canary rate[87] < rate[84] locks
//!   that artifact in, so no 84..=89 model-diff assertions are made;
//! - The standard-banner data does show soft pity (ramp from 74) and a 90
//!   hard boundary — refuting the "standard has no soft pity" assumption;
//!   calibrated with the same structure;
//! - Featured-path layer (featured_rate/featured_guarantee): weapon
//!   0.375/1 → E[#5★]=1.625, worst 160; character 0.5/1 → worst 180; the
//!   featured layer does not alter the 5★ rate surface (CRN);
//! - HSR character event warps share Genshin's structure (0.6%/1.6%/90/74)
//!   — cross-game generalization;
//! - MC simulation (pull_until_hit / pull_until_featured) means are checked
//!   against the analytic distributions (tolerance at the level of
//!   statistical noise).
//!
//! Run: cargo test -p sandtable-core --test public_calibration

use sandtable_core::config::{Cohort, GachaConfig};
use sandtable_core::rng::DayRng;
use sandtable_core::systems::gacha::{hit_rate, pull_until_featured, pull_until_hit};
use sandtable_core::world::Actor;
use std::path::PathBuf;

/// Official Genshin character banner parameters: 0.6% base, 90 hard pity,
/// soft pity from pull 74, +6%/pull; featured-path layer 50/50 (0.5, one
/// off-banner then guaranteed UP) — the featured layer does not alter the
/// 5★ rate surface, so the 5★-rate tests below are unaffected.
fn genshin_cfg() -> GachaConfig {
    GachaConfig {
        base_rate: 0.006,
        pity_hard: 90,
        pity_soft_start: 74,
        pity_soft_step: 0.06,
        featured_rate: 0.5,
        featured_guarantee: 1,
    }
}

/// Official Genshin weapon banner parameters: 0.7% base, 80 hard pity, soft
/// pity from pull 63. The soft-pity step 0.043 (≈+4.3%/pull) is the solution
/// **consistent with the official consolidated 1.85%** (0.04304); the
/// community data's 63–71 empirical slope of +6.9%/pull is inflated by
/// player over-reporting, and extrapolating linearly at +6.9% would saturate
/// at pull 77, contradicting the official 80 hard pity (see sources.md §1b);
/// hence the empirical slope is rejected and the step is back-solved from
/// the official consolidated rate. At that step the pull-79 rate surface is
/// 73.8% < 100%: no premature saturation and the 80 hard-pity clamp engages.
/// Featured layer since v5.0: 0.375 (each of two UPs at 37.5%, for the
/// single chosen weapon) with 1-point hard guarantee (worst 160).
fn weapon_cfg() -> GachaConfig {
    GachaConfig {
        base_rate: 0.007,
        pity_hard: 80,
        pity_soft_start: 63,
        pity_soft_step: 0.043,
        featured_rate: 0.375,
        featured_guarantee: 1,
    }
}

/// Genshin standard banner: officially isomorphic to the character banner
/// (0.6%/90/74/+6%, no featured layer).
/// The data has confirmed the standard banner does have soft pity (from 74,
/// see sources.md §1b "standard refutes the assumption"); calibrated with
/// the same structure.
fn standard_cfg() -> GachaConfig {
    GachaConfig {
        base_rate: 0.006,
        pity_hard: 90,
        pity_soft_start: 74,
        pity_soft_step: 0.06,
        featured_rate: 0.0,
        featured_guarantee: 0,
    }
}

/// Honkai: Star Rail (HSR) character event warp official parameters:
/// isomorphic to Genshin characters (0.6%/1.6%/90 hard/74 soft/50-50) —
/// cross-game structure validation; official parameters cross-checked
/// against multiple sources (provenance in sources.md §3). No HSR community
/// distribution dataset exists, so Genshin numbers are not substituted in.
fn hsr_character_cfg() -> GachaConfig {
    genshin_cfg()
}

/// Exact model distribution (per-pull conditional rates via hit_rate):
/// dist[n] = P(hit on pull n), n = 1..=90.
fn model_distribution(cfg: &GachaConfig) -> Vec<f64> {
    let mut dist = vec![0.0; 91];
    let mut surv = 1.0;
    for n in 1..=90u64 {
        let p = hit_rate(cfg, n - 1);
        dist[n as usize] = surv * p;
        surv *= 1.0 - p;
    }
    dist
}

fn mean_of(dist: &[f64]) -> f64 {
    (1..=90).map(|n| n as f64 * dist[n]).sum()
}

fn data_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/public/genshin/character-event-pity.json")
}

fn new_actor(id: u64) -> Actor {
    Actor {
        id,
        cohort: Cohort::Core,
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

/// Exact model distribution (per-pull conditional rates via hit_rate):
/// dist[n] = P(hit on pull n), n = 1..=hard.
fn model_distribution_to_hard(cfg: &GachaConfig) -> Vec<f64> {
    let hard = cfg.pity_hard as usize;
    let mut dist = vec![0.0; hard + 1];
    let mut surv = 1.0;
    for n in 1..=hard as u64 {
        let p = hit_rate(cfg, n - 1);
        dist[n as usize] = surv * p;
        surv *= 1.0 - p;
    }
    dist
}

fn mean_of_to_hard(dist: &[f64]) -> f64 {
    (1..dist.len()).map(|n| n as f64 * dist[n]).sum()
}

/// 5★ count distribution until the featured target hits: the target lands on
/// the k-th 5★ (k = 1..=g) with probability (1−fr)^(k−1)·fr; after g
/// consecutive misses the (g+1)-th is forced.
fn featured_star_count_expectation(fr: f64, g: u64) -> f64 {
    if fr <= 0.0 {
        return 1.0;
    }
    let mut e = 0.0f64;
    let mut pnot = 1.0f64;
    for k in 1..=g {
        e += k as f64 * pnot * fr;
        pnot *= 1.0 - fr;
    }
    e += (g + 1) as f64 * pnot; // after g consecutive misses the (g+1)-th is forced
    e
}

#[test]
fn model_reproduces_official_genshin_rates() {
    let cfg = genshin_cfg();
    let dist = model_distribution(&cfg);
    let tail: f64 = dist.iter().skip(1).sum::<f64>();
    assert!(tail > 0.9999, "总质量 {tail}");
    // Hard pity: guaranteed within 90 pulls (no mass past pull 90)
    assert!(dist[90] > 0.0 && dist[90] <= 1.0);
    let mass_after_90 = 1.0 - tail;
    assert!(mass_after_90.abs() < 1e-9, "P(T>90) = {mass_after_90}");
    // Base rate: pulls 1..=73 flat at 0.6%
    for n in 1..=73u64 {
        assert!(
            (hit_rate(&cfg, n - 1) - 0.006).abs() < 1e-12,
            "抽 {n} 基础率"
        );
    }
    // Consolidated probability: 1/mean vs the official 1.6% (error < 0.1pp)
    let mean = mean_of(&dist);
    let consolidated = 1.0 / mean;
    assert!(
        (consolidated - 0.016).abs() < 0.001,
        "综合 {consolidated:.5} vs 官方 0.016(均值 {mean:.3})"
    );
    // Mean vs the official 1/0.016 = 62.5
    assert!((mean - 62.5).abs() < 1.0, "均值 {mean:.3} vs 官方 62.5");
    // Soft-pity onset: pull 74 jumps (0.6% → 6.6%), pull 75 → 12.6%
    assert!((hit_rate(&cfg, 73) - 0.066).abs() < 1e-9, "抽 74 = 6.6%");
    assert!((hit_rate(&cfg, 74) - 0.126).abs() < 1e-9, "抽 75 = 12.6%");
}

#[test]
fn model_matches_community_pity_curve() {
    let raw = std::fs::read_to_string(data_path())
        .expect("读 data/public/genshin/character-event-pity.json");
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let counts: Vec<u64> = serde_json::from_value(v["per_pity_counts"].clone()).unwrap();
    assert_eq!(counts.len(), 90, "per_pity_counts 应含 90 项");
    let total: u64 = counts.iter().sum();
    assert!(total > 1_000_000, "社区样本过小:{total}");
    // Community empirical conditional rates: rate[n] = count[n] / survivors
    // reaching pull n
    let mut rate = [0.0f64; 91];
    let mut surv = 0.0f64;
    for n in (1..=90usize).rev() {
        surv += counts[n - 1] as f64;
        rate[n] = counts[n - 1] as f64 / surv;
    }
    let cfg = genshin_cfg();
    // Soft-pity monotonic trustworthy segment (74..=83): model per-pull
    // conditional rates vs community empirical rates, diff < 1.5pp
    for n in 74..=83u64 {
        let model_p = hit_rate(&cfg, n - 1);
        let diff = (model_p - rate[n as usize]).abs();
        assert!(
            diff < 0.015,
            "抽 {n}:模型 {model_p:.4} vs 社区 {:.4}(差 {diff:.4})",
            rate[n as usize]
        );
    }
    // Hard pity: the data only contains 90 pull positions
    // (counts.len()==90, asserted above), i.e. the community sample closes
    // at pull 90 — no hit records at 91 or beyond, matching the "90-pull
    // hard pity" structure.
    // Note: rate[90], as constructed by reverse accumulation, always equals
    // count[90]/count[90] = 1.0 (the first reverse step already makes surv
    // = count[90]), so it is data-independent and cannot serve as a data
    // assertion; what is genuinely checkable is the boundary sample count
    // count[90] and the pull-89 empirical rate (about 52%) — the
    // truncation/selection artifacts of player data near the 90 hard pity
    // are locked in by the rate[87] < rate[84] canary below.
    assert!(counts[89] > 0, "社区无 90 抽边界样本(硬保底数据缺失)");
    assert!(
        rate[89] < 0.999,
        "社区抽 89 经验率应显著低于 100%: {:.4}",
        rate[89]
    );
    // Canary: the community high-pull segment (84..=89) is non-monotonic
    // (rate[87] < rate[84]), locking in the data-artifact interpretation —
    // if a future dataset fixes the artifact this assertion turns red, at
    // which point widen the trustworthy segment back to 84..=89
    assert!(
        rate[87] < rate[84],
        "社区 84..=89 应非单调回落(84:{} 87:{})——伪影被修?扩回可信段",
        rate[84],
        rate[87]
    );
    // Community base segment (pulls 1..=70): the model's flat 0.6% is taken
    // as ground truth; the community sits slightly higher (~0.7%) from
    // player over-reporting — registered only, not hard-asserted
    let comm_base: f64 = (1..=70).map(|n| rate[n]).sum::<f64>() / 70.0;
    assert!(comm_base > 0.005, "社区基础段异常低 {comm_base:.4}");
}

#[test]
fn model_mc_simulation_matches_analytic() {
    // MC simulation (pull_until_hit, the real RNG path): mean vs the
    // analytic distribution mean (tolerance at statistical-noise level)
    let cfg = genshin_cfg();
    let dist = model_distribution(&cfg);
    let analytic_mean = mean_of(&dist);
    let n = 20_000u64;
    let mut sim_mean = 0.0f64;
    for i in 0..n {
        let mut rng = DayRng::new(20261031, i, 0);
        let mut a = new_actor(i);
        sim_mean += pull_until_hit(&mut rng, &mut a, &cfg).unwrap() as f64;
    }
    sim_mean /= n as f64;
    // σ ≈ √E[T²]−E[T]² ≈ 23 → SE ≈ 23/√20000 ≈ 0.16, allow 0.6 headroom
    assert!(
        (sim_mean - analytic_mean).abs() < 0.6,
        "MC 均值 {sim_mean:.3} vs 解析 {analytic_mean:.3}"
    );
}

/// Per-pull empirical conditional rates (reverse accumulation):
/// rate[n] = count[n] / survivors reaching pull n.
fn empirical_rates(counts: &[u64]) -> Vec<f64> {
    let n = counts.len();
    let mut rate = vec![0.0f64; n + 1];
    let mut surv = 0.0f64;
    for i in (0..n).rev() {
        surv += counts[i] as f64;
        rate[i + 1] = counts[i] as f64 / surv;
    }
    rate
}

fn read_counts(name: &str) -> Vec<u64> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../data/public/genshin/{name}-pity.json"));
    let raw = std::fs::read_to_string(&p).expect("读 data/public/genshin/...-pity.json");
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    serde_json::from_value(v["per_pity_counts"].clone()).unwrap()
}

/// All four public aggregate files carry a `source` provenance object
/// (§1b claims "one source dataset dataset.json split by banner_type", so
/// the files themselves must reproduce that provenance): repo /
/// dataset_file / banners / publication are all checked; `banners` must
/// match the file's top-level `banners`.
#[test]
fn public_pools_carry_source_provenance() {
    let cases = [
        ("character-event", 74),
        ("weapon_event", 75),
        ("standard", 1),
        ("chronicled_wish", 2),
    ];
    for (name, banners) in cases {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../data/public/genshin/{name}-pity.json"));
        let raw = std::fs::read_to_string(&p).expect("读 data/public/genshin/...-pity.json");
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let src = &v["source"];
        assert_eq!(src["repo"], "MsExcel85/genshin-drop-rate", "{name} repo");
        assert_eq!(src["dataset_file"], "dataset.json", "{name} dataset_file");
        assert_eq!(src["banners"], banners, "{name} source.banners");
        assert_eq!(
            src["publication"], "HoYolab 2025-06-10 post 39248513",
            "{name} publication"
        );
        let top = v
            .get("banners")
            .unwrap_or_else(|| panic!("{name} 顶层缺少 banners"));
        assert_eq!(top, banners, "{name} 顶层 banners 与 source 一致");
    }
}

/// Weapon banner 5★ rates: official 0.7% base / 1.85% consolidated / 80
/// hard pity / soft pity from pull 63.
#[test]
fn weapon_model_reproduces_official_rates() {
    let cfg = weapon_cfg();
    let dist = model_distribution_to_hard(&cfg);
    let tail: f64 = dist.iter().skip(1).sum();
    assert!(tail > 0.9999, "总质量 {tail}");
    // Hard pity: guaranteed within 80 pulls (pull-80 rate surface = 1, no
    // mass after)
    assert!(dist[80] > 0.0);
    assert!(dist.len() == 81, "dist 只到 80(硬保底后无质量)");
    // Base rate: pulls 1..=62 flat at 0.7%
    for n in 1..=62u64 {
        assert!(
            (hit_rate(&cfg, n - 1) - 0.007).abs() < 1e-12,
            "抽 {n} 基础率"
        );
    }
    // Soft-pity onset: pull 63 jumps (0.7% → 0.7%+4.3% = 5.0%); pull-79 rate
    // surface 73.8% < 100% (no premature saturation, the 80 hard-pity clamp
    // engages — consistent with the official 80 hard pity)
    assert!((hit_rate(&cfg, 62) - 0.05).abs() < 1e-9, "抽 63 = 5.0%");
    assert!(
        hit_rate(&cfg, 78) < 1.0,
        "抽 79 不应饱和:{}",
        hit_rate(&cfg, 78)
    );
    // Consolidated probability vs the official 1.85% (< 0.1pp), mean vs
    // 1/0.0185 ≈ 54.05
    let mean = mean_of_to_hard(&dist);
    let consolidated = 1.0 / mean;
    assert!(
        (consolidated - 0.0185).abs() < 0.001,
        "武器综合 {consolidated:.5} vs 官方 0.0185(均值 {mean:.3})"
    );
}

/// Standard banner 5★ rates: isomorphic to the character banner
/// (0.6%/1.6%/90/74/+6%).
#[test]
fn standard_model_reproduces_official_rates() {
    let cfg = standard_cfg();
    let dist = model_distribution_to_hard(&cfg);
    let mean = mean_of_to_hard(&dist);
    let consolidated = 1.0 / mean;
    assert!(
        (consolidated - 0.016).abs() < 0.001,
        "常驻综合 {consolidated:.5} vs 官方 0.016(均值 {mean:.3})"
    );
    assert!((mean - 62.5).abs() < 1.0, "常驻均值 {mean:.3} vs 官方 62.5");
    // The standard banner does have soft pity: pull 74 jumps
    assert!(
        (hit_rate(&cfg, 73) - 0.066).abs() < 1e-9,
        "常驻抽 74 = 6.6%"
    );
}

/// The standard-banner data refutes the "no soft pity" assumption (honest
/// correction): standard-pity.json empirical rates clearly ramp from pull
/// 74, and the 90-pull hard boundary has samples.
#[test]
fn standard_data_shows_soft_pity() {
    let counts = read_counts("standard");
    assert_eq!(counts.len(), 90, "standard per_pity_counts 应含 90 项");
    let total: u64 = counts.iter().sum();
    assert!(total > 1_000_000, "standard 样本过小:{total}");
    let rate = empirical_rates(&counts);
    // Base segment (1..=70): mean sits at the community over-reported level
    // of the official 0.6% (about 1.2%) — registered only
    let base_zone: f64 = (1..=70).map(|n| rate[n]).sum::<f64>() / 70.0;
    // Soft-pity structure: from 74 the empirical rate jumps to more than 3×
    // the base segment (community over-reporting does not move the location)
    assert!(
        rate[74] > 3.0 * base_zone,
        "常驻 74 抽起跳:rate[74]={:.4} vs 基础段均值 {base_zone:.4}",
        rate[74]
    );
    assert!(
        rate[74] > rate[73] * 2.0,
        "常驻软保底在 74:rate[73]={:.4} rate[74]={:.4}",
        rate[73],
        rate[74]
    );
    // Hard boundary: pull position 90 has samples (consistent with the 90
    // hard-pity structure)
    assert!(counts[89] > 0, "常驻 90 抽边界样本缺失");
    // Canary: the standard banner's high-pull segment is non-monotonic (same
    // artifact signature as the character pool), locking in the data-artifact
    // interpretation
    assert!(
        rate[87] < rate[84],
        "常驻 84..=89 非单调回落(84:{:.4} 87:{:.4})",
        rate[84],
        rate[87]
    );
}

/// Weapon banner data structure: soft pity at 63, hard boundary at 80 (no
/// samples at pull positions 81–90, consistent with the official 80 hard
/// pity).
#[test]
fn weapon_data_structure() {
    let counts = read_counts("weapon_event");
    assert_eq!(counts.len(), 90, "weapon per_pity_counts 应含 90 项");
    let rate = empirical_rates(&counts);
    let base_zone: f64 = (1..=45).map(|n| rate[n]).sum::<f64>() / 45.0;
    assert!(
        rate[63] > 3.0 * base_zone && rate[62] <= 3.0 * base_zone,
        "武器软保底在 63:rate[62]={:.4} rate[63]={:.4} 基础段 {base_zone:.4}",
        rate[62],
        rate[63]
    );
    // Hard boundary at 80: no samples at pull positions 81–90
    assert!(counts[79] > 0, "武器 80 抽边界样本缺失");
    for (i, c) in counts.iter().enumerate().take(90).skip(80) {
        assert_eq!(*c, 0, "武器 {} 抽位应无样本(80 硬保底)", i + 1);
    }
}

/// Epitomized Path: 5★ count distribution analytic vs simulated; expected
/// pull count and the worst-case 160 bound.
#[test]
fn weapon_epitomized_path_featured() {
    let cfg = weapon_cfg();
    // Analytic E[#5★] = 0.375·1 + 0.625·2 = 1.625 (v5.0: 1-point hard
    // guarantee, worst 2 five-stars)
    let e_stars = featured_star_count_expectation(cfg.featured_rate, cfg.featured_guarantee);
    assert!(
        (e_stars - 1.625).abs() < 1e-9,
        "E[#5★] = 1.625,实测 {e_stars}"
    );
    // Simulation: mean 5★ count, mean pulls, worst pulls ≤ 160
    let n = 40_000u64;
    let mut sum_stars = 0.0f64;
    let mut sum_pulls = 0.0f64;
    let mut worst = 0u64;
    for i in 0..n {
        let mut rng = DayRng::new(20261101, i, 0);
        let mut a = new_actor(i);
        let pulls = pull_until_featured(&mut rng, &mut a, &cfg).unwrap();
        sum_stars += a.gacha_hits as f64;
        sum_pulls += pulls as f64;
        worst = worst.max(pulls);
    }
    let mean_stars = sum_stars / n as f64;
    let mean_pulls = sum_pulls / n as f64;
    assert!(
        (mean_stars - e_stars).abs() < 0.02,
        "仿真平均 5★ 数 {mean_stars:.4} vs 解析 {e_stars:.4}"
    );
    // E[pulls] ≈ E[#5★] × mean pulls per 5★ (54.05) → ≈ 87.8
    assert!(
        (mean_pulls - e_stars * 54.05).abs() < 1.5,
        "仿真均值 {mean_pulls:.2} vs 解析 {:.2}",
        e_stars * 54.05
    );
    assert!(worst <= 160, "定轨最坏 {worst} 应 ≤ 160(2×80)");
}

/// Character banner 50/50: E[#5★] = 1.5, worst 180 (2×90).
#[test]
fn character_fifty_fifty_guarantee() {
    let cfg = genshin_cfg();
    let e_stars = featured_star_count_expectation(cfg.featured_rate, cfg.featured_guarantee);
    assert!(
        (e_stars - 1.5).abs() < 1e-9,
        "角色 E[#5★] = 1.5,实测 {e_stars}"
    );
    let n = 20_000u64;
    let mut worst = 0u64;
    for i in 0..n {
        let mut rng = DayRng::new(20261031, i, 0);
        let mut a = new_actor(i);
        worst = worst.max(pull_until_featured(&mut rng, &mut a, &cfg).unwrap());
    }
    assert!(worst <= 180, "角色 50/50 最坏 {worst} 应 ≤ 180(2×90)");
}

/// The featured layer does not perturb the 5★ rate path (CRN): on the same
/// rate surface (weapon banner rates), with or without the featured layer,
/// pull_until_hit pull counts agree point by point on the same key stream —
/// the featured layer is only judged after a hit and never changes the 5★
/// rate surface.
#[test]
fn featured_layer_does_not_perturb_5star_path() {
    let mut plain = weapon_cfg();
    plain.featured_rate = 0.0;
    plain.featured_guarantee = 0;
    let featured = weapon_cfg();
    for i in 0..300u64 {
        let mut r1 = DayRng::new(9, i, 0);
        let mut r2 = DayRng::new(9, i, 0);
        let mut a1 = new_actor(i);
        let mut a2 = new_actor(i);
        let p1 = pull_until_hit(&mut r1, &mut a1, &plain).unwrap();
        let p2 = pull_until_hit(&mut r2, &mut a2, &featured).unwrap();
        assert_eq!(p1, p2, "定轨层不应改 5★ 抽数路径:i={i}");
        assert_eq!(a1.gacha_pulls, a2.gacha_pulls);
        assert_eq!(a1.gacha_hits, a2.gacha_hits);
    }
}

/// Cross-game isomorphism (HSR): HSR character event warp official
/// parameters (0.6%/1.6%/90 hard/74 soft/50-50) are isomorphic to the
/// Genshin character banner; the model reproduces the official 1.6%
/// consolidated rate under the same parameters — validating cross-game
/// generalization (not HSR-specific distribution data; provenance in
/// sources.md §3).
#[test]
fn hsr_character_warp_matches_genshin_structure() {
    let cfg = hsr_character_cfg();
    let dist = model_distribution_to_hard(&cfg);
    let mean = mean_of_to_hard(&dist);
    let consolidated = 1.0 / mean;
    assert!(
        (consolidated - 0.016).abs() < 0.001,
        "HSR 角色跃迁综合 {consolidated:.5} vs 官方 0.016"
    );
    assert!(
        (hit_rate(&cfg, 73) - 0.066).abs() < 1e-9,
        "HSR 抽 74 = 6.6%(软保底同构)"
    );
}

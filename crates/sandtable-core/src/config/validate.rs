//! Per-domain validation (doc ch. 10): reject illegal / dead configs at
//! load time; all failures return structured ConfigError; sim::run assumes
//! this function has passed.

use crate::Error;

use super::*;

/// Validation (doc ch. 10: config errors return the concrete reason, exit
/// code 2).
pub fn validate(cfg: &SimConfig) -> crate::Result<()> {
    if cfg.players == 0 {
        return Err(Error::Config("players 必须大于 0".into()));
    }
    if cfg.days == 0 {
        return Err(Error::Config("days 必须大于 0".into()));
    }
    if cfg.players > MAX_SIM_DIM {
        return Err(Error::Config(format!(
            "players 不能超过 {MAX_SIM_DIM}(仿真规模预算 {MAX_SIM_SCALE} 的上界)"
        )));
    }
    if cfg.days > MAX_SIM_DIM {
        return Err(Error::Config(format!(
            "days 不能超过 {MAX_SIM_DIM}(仿真规模预算 {MAX_SIM_SCALE} 的上界)"
        )));
    }
    let scale = cfg.players as u64 * cfg.days as u64;
    if scale > MAX_SIM_SCALE {
        return Err(Error::Config(format!(
            "players × days = {scale} 超出仿真规模预算 {MAX_SIM_SCALE}(调小 population / duration)"
        )));
    }
    if cfg.combat.max_rounds > crate::rng::MAX_ROUND_SLOTS {
        return Err(Error::Config(format!(
            "max_rounds 不能超过 {}(战斗键的槽位约束)",
            crate::rng::MAX_ROUND_SLOTS
        )));
    }
    if cfg.combat.max_rounds == 0 {
        return Err(Error::Config(
            "combat.max_rounds 不能为 0(0 会让全部战斗判负)".into(),
        ));
    }
    if !cfg.combat.ratio_k.is_finite() || cfg.combat.ratio_k <= 0.0 {
        return Err(Error::Config(
            "combat.ratio_k 必须为有限正数(仅 ratio 口径生效)".into(),
        ));
    }
    if cfg.churn.stall_days == 0 {
        return Err(Error::Config(
            "churn.stall_days 不能为 0(0 会让 idle_streak >= 0 恒真,流失率失真)".into(),
        ));
    }
    if cfg.warrior.attack <= 0 || cfg.warrior.defense <= 0 || cfg.warrior.hp <= 0 {
        return Err(Error::Config(
            "warrior.attack/defense/hp 必须为正(战力与存活需正数)".into(),
        ));
    }
    if cfg.warrior.attack > MAX_ECONOMY_VALUE
        || cfg.warrior.defense > MAX_ECONOMY_VALUE
        || cfg.warrior.hp > MAX_ECONOMY_VALUE
    {
        return Err(Error::Config(format!(
            "warrior.attack/defense/hp 不能超过 {MAX_ECONOMY_VALUE}(战力运算上界)"
        )));
    }
    if cfg.dungeon.tiers == 0 || cfg.dungeon.tiers > 64 {
        return Err(Error::Config("tiers 必须在 1..=64".into()));
    }
    if cfg.dungeon.reward_gold < 0 || cfg.dungeon.reward_xp < 0 {
        return Err(Error::Config(
            "reward_gold / reward_xp 不能为负(负奖励会让经济面 u64 回绕)".into(),
        ));
    }
    // I-014: monster stats and growth multipliers must be finite and
    // positive, otherwise powi/products collapse to NaN/Inf and then get
    // laundered back into finite values by `as i64` (power/loot/quantiles all
    // wrong). Explicit per-field interception.
    let d = &cfg.dungeon;
    for (name, v) in [
        ("m_hp", d.m_hp),
        ("m_attack", d.m_attack),
        ("m_defense", d.m_defense),
    ] {
        if v <= 0 || v > MAX_ECONOMY_VALUE {
            return Err(Error::Config(format!(
                "dungeon.{name} 必须在 (0, {MAX_ECONOMY_VALUE}] 区间(正数且有上界)"
            )));
        }
    }
    for (name, v) in [
        ("tier_growth", d.tier_growth),
        ("reward_gold_growth", d.reward_gold_growth),
        ("reward_xp_growth", d.reward_xp_growth),
    ] {
        if !v.is_finite() || v <= 0.0 {
            return Err(Error::Config(format!(
                "dungeon.{name} 必须为有限正数(负/零/NaN 会让逐层数值塌陷)"
            )));
        }
    }
    // 2026-11-06 audit finding: a finite positive growth rate alone is not
    // enough — `1e308.powi(63)` overflows to Inf, which then saturates to
    // `i64::MAX` via `as i64`. Validate the derived value at the highest used
    // tier so the geometric curve itself stays within the economy value cap,
    // instead of only inspecting the growth-rate literal.
    let highest_tier = cfg.dungeon.tiers - 1;
    if cfg.dungeon.tier_table.is_none() {
        for (name, base) in [
            ("m_hp", d.m_hp),
            ("m_attack", d.m_attack),
            ("m_defense", d.m_defense),
        ] {
            let highest = base as f64 * d.tier_growth.powi(highest_tier as i32);
            if !highest.is_finite() || highest > MAX_ECONOMY_VALUE as f64 {
                return Err(Error::Config(format!(
                    "dungeon.{name} × tier_growth^{highest_tier} 必须不超过 {MAX_ECONOMY_VALUE}(最高层派生值溢出会饱和为 i64::MAX)"
                )));
            }
        }
    }
    // 2026-11-07 re-review remediation: when the explicit tier table gives
    // gold/xp for every row, the geometric fallback values are unused
    // (combat::monster_of reads the per-row explicit values), so do not
    // reject on derived values in that case — the fallback only serves
    // out-of-table overrun tiers and is outside this guard's scope. When some
    // rows are missing, the fallback still participates in behavior and is
    // validated as usual.
    let explicit_rewards = cfg.dungeon.tier_table.as_ref().is_some_and(|rows| {
        !rows.is_empty() && rows.iter().all(|r| r.gold.is_some() && r.xp.is_some())
    });
    if !explicit_rewards {
        for (name, base, growth) in [
            ("reward_gold", d.reward_gold, d.reward_gold_growth),
            ("reward_xp", d.reward_xp, d.reward_xp_growth),
        ] {
            if base == 0 {
                continue;
            }
            let highest = base as f64 * growth.powi(highest_tier as i32);
            if !highest.is_finite() || highest > MAX_ECONOMY_VALUE as f64 {
                return Err(Error::Config(format!(
                    "dungeon.{name} × {}_growth^{highest_tier} 必须不超过 {MAX_ECONOMY_VALUE}(最高层派生值溢出会饱和为 i64::MAX)",
                    name
                )));
            }
        }
    }
    if cfg.whale_gain_mult <= 0 || cfg.whale_gain_mult > MAX_ECONOMY_VALUE {
        return Err(Error::Config(format!(
            "model.whale_gain_mult 必须在 (0, {MAX_ECONOMY_VALUE}] 区间(负数或溢出量级会污染经济指标)"
        )));
    }
    if let Some(training) = &cfg.training {
        if training.xp < 0 || training.gold < 0 {
            return Err(Error::Config(
                "training.xp / training.gold 不能为负(负产出会让经济面 u64 回绕)".into(),
            ));
        }
    }
    if let Some(rows) = &cfg.dungeon.tier_table {
        if rows.is_empty() || rows.len() > 64 {
            return Err(Error::Config("tier_table 长度必须在 1..=64".into()));
        }
        if rows.len() != cfg.dungeon.tiers as usize {
            return Err(Error::Config(format!(
                "tier_table 长度 {} 与 tiers {} 不一致(表模式下层数由数组长度决定)",
                rows.len(),
                cfg.dungeon.tiers
            )));
        }
        if rows.iter().any(|r| r.hp <= 0) {
            return Err(Error::Config("tier_table 每层 hp 必须为正".into()));
        }
        // Per-row combat-surface validation (2026-11-12 audit fix batch P1):
        // attack/defense previously had no guard even for sign; huge values
        // fed into combat's ceil_div/attack*2 overflow i64 and distort tier
        // selection. Same surface and bounds as the warrior trio (unified
        // economy cap).
        for (i, r) in rows.iter().enumerate() {
            if r.attack <= 0 || r.defense <= 0 {
                return Err(Error::Config(format!(
                    "tier_table[{i}]: attack/defense 必须为正(逐层怪物数值需正数)"
                )));
            }
            if r.hp > MAX_ECONOMY_VALUE
                || r.attack > MAX_ECONOMY_VALUE
                || r.defense > MAX_ECONOMY_VALUE
            {
                return Err(Error::Config(format!(
                    "tier_table[{i}]: hp/attack/defense 不能超过 {MAX_ECONOMY_VALUE}(战斗运算上界)"
                )));
            }
            if let Some(g) = r.gold {
                if !(0..=MAX_ECONOMY_VALUE).contains(&g) {
                    return Err(Error::Config(format!(
                        "tier_table[{i}]: gold 必须在 [0, {MAX_ECONOMY_VALUE}] 内"
                    )));
                }
            }
            if let Some(x) = r.xp {
                if !(0..=MAX_ECONOMY_VALUE).contains(&x) {
                    return Err(Error::Config(format!(
                        "tier_table[{i}]: xp 必须在 [0, {MAX_ECONOMY_VALUE}] 内"
                    )));
                }
            }
        }
    }
    // Loot weighted tables: weights non-negative, at least one positive,
    // table names non-empty (compile-time validation is handled by
    // rng::WeightedTable; here we give path-annotated errors)
    if let Some(loot) = &cfg.loot {
        if !loot.rate_mult.is_finite() || loot.rate_mult <= 0.0 {
            return Err(Error::Config(
                "model.loot.rate_mult 必须为正(≤ 0 会让全部权重失效)".into(),
            ));
        }
        for (name, table) in &loot.tables {
            if name.is_empty() {
                return Err(Error::Config("model.loot: 表名不能为空".into()));
            }
            if table.weights.is_empty() {
                return Err(Error::Config(format!(
                    "model.loot.tables.{name}: 权重表不能为空"
                )));
            }
            let path = format!("model.loot.tables.{name}");
            let weights: Vec<(String, f64)> =
                table.weights.iter().map(|(k, v)| (k.clone(), *v)).collect();
            if crate::rng::WeightedTable::from_weights(&weights).is_err() {
                return Err(Error::Config(format!(
                    "{path}: 权重必须为有限非负数且至少一项为正"
                )));
            }
        }
        // Victory binding: must name an existing table (explicitness — never
        // guess a default; a missing config is an error)
        if loot.on_victory.is_empty() {
            return Err(Error::Config(
                "model.loot.on_victory: 必须指名掉落表名(tables 中的键)".into(),
            ));
        }
        if !loot.tables.contains_key(&loot.on_victory) {
            return Err(Error::Config(format!(
                "model.loot.on_victory: 表 {} 不存在(tables 中无此键)",
                loot.on_victory
            )));
        }
        // Payout amounts: non-negative, never all zero (an all-zero entry
        // produces nothing when drawn — dead config)
        for (name, r) in &loot.rewards {
            if r.gold < 0 || r.xp < 0 {
                return Err(Error::Config(format!(
                    "model.loot.rewards.{name}: 数额不能为负"
                )));
            }
            if r.gold == 0 && r.xp == 0 {
                return Err(Error::Config(format!(
                    "model.loot.rewards.{name}: 数额不能全为零(至少一项 > 0)"
                )));
            }
        }
        // Table entries ↔ rewards two-way reconciliation: drawn but with no
        // payout is a dead drop, defined but never drawn is dead config —
        // reject both at load (same explicitness convention as ratio_k)
        for (name, table) in &loot.tables {
            for item in table.weights.keys() {
                if !loot.rewards.contains_key(item) {
                    return Err(Error::Config(format!(
                        "model.loot.tables.{name}: 条目 {item} 缺少 rewards 定义"
                    )));
                }
            }
        }
        for item in loot.rewards.keys() {
            if !loot.tables.values().any(|t| t.weights.contains_key(item)) {
                return Err(Error::Config(format!(
                    "model.loot.rewards.{item}: 无表引用(死配置)"
                )));
            }
        }
    }
    if let Some(gacha) = &cfg.gacha {
        if !gacha.base_rate.is_finite()
            || gacha.base_rate < MIN_GACHA_BASE_RATE
            || gacha.base_rate > 1.0
        {
            return Err(Error::Config(
                format!(
                    "model.gacha.base_rate 必须在 [{MIN_GACHA_BASE_RATE}, 1] 区间(低于下限会让抽卡会话期望抽数失控)"
                ),
            ));
        }
        if gacha.pity_hard > MAX_GACHA_PULLS {
            return Err(Error::Config(format!(
                "model.gacha.pity_hard 不能超过 {MAX_GACHA_PULLS}(抽卡会话最大抽数)"
            )));
        }
        if !gacha.pity_soft_step.is_finite() || gacha.pity_soft_step < 0.0 {
            return Err(Error::Config(
                "model.gacha.pity_soft_step 必须为非负有限数".into(),
            ));
        }
        if !gacha.featured_rate.is_finite() || !(0.0..=1.0).contains(&gacha.featured_rate) {
            return Err(Error::Config(
                "model.gacha.featured_rate 必须在 [0, 1] 内的有限数".into(),
            ));
        }
        // Featured-hit tail bound (2026-11-07 fourth-round re-review
        // remediation; per-branch provable bounds): a passing config requires
        // the per-session probability of hitting the pull cap to be ≤ e^{-100},
        // keeping the sim-layer overrun handling (record the player as a miss
        // and continue; defense in depth in `sim.rs`) consistent with its
        // "runtime-impossible path" comment; validate does not change sim's
        // truncation semantics. Within a session off_featured starts at 0 (a
        // session only ends on a hit). Branches:
        // - Hard pity: the session's 5★ count is the deterministic value
        //   N = MAX/pity_hard (soft pity only increases it). With the featured
        //   path (g ≥ 1) and N ≥ g+1, the first g+1 5★ pulls must contain a
        //   hit (if the first g all miss, the g+1-th is guaranteed by the
        //   featured path), so overflow is impossible; otherwise the overflow
        //   probability is (1-featured_rate)^N ≤ e^{-featured_rate·N},
        //   requiring featured_rate × N ≥ MAX × MIN_GACHA_TARGET_RATE.
        // - No hard pity: the 5★ count X ~ Bin(MAX, base_rate) (soft pity only
        //   increases it); μ = MAX × base_rate is an expectation, not a lower
        //   bound, and cannot be treated as deterministic (counterexample:
        //   g=1, base=1e-4, f=1e-100 passed the boundary under the third-round
        //   convention while the actual overflow probability is
        //   ≈ 101·e^{-100} > e^{-100}). No featured path (g=0): overflow =
        //   no hit in the whole session, P = (1-base×f)^MAX ≤ e^{-μ·f},
        //   requiring μ × featured_rate ≥ MAX × MIN_GACHA_TARGET_RATE
        //   (original motivation of the 2026-11-06 audit finding: with both
        //   factors at their 1e-4 floors the product is 1e-8 and the
        //   cap-hitting probability tends to 1; checking one side alone does
        //   not stop it). With the featured path: overflow ⊆ {X ≤ g} (the
        //   first g+1 5★ pulls must contain a hit); when g+1 ≤ μ/2,
        //   P(X ≤ μ/2) ≤ e^{-μ/8} (multiplicative Chernoff), requiring
        //   μ ≥ 2(g+1) and μ ≥ 800.
        let threshold = MAX_GACHA_PULLS as f64 * MIN_GACHA_TARGET_RATE;
        if gacha.featured_rate > 0.0 {
            let ok = if let Some(n_stars) = MAX_GACHA_PULLS.checked_div(gacha.pity_hard) {
                let n_stars = n_stars as f64;
                // g+1 uses saturating: with g = u64::MAX plain addition
                // overflows (debug panic / release wraps to 0), making
                // "featured path must trigger" trivially true and letting the
                // config pass (fifth-round re-review).
                let g_plus_1 = gacha.featured_guarantee.saturating_add(1) as f64;
                (gacha.featured_guarantee >= 1 && n_stars >= g_plus_1)
                    || gacha.featured_rate * n_stars >= threshold
            } else {
                let mu = MAX_GACHA_PULLS as f64 * gacha.base_rate;
                if gacha.featured_guarantee == 0 {
                    mu * gacha.featured_rate >= threshold
                } else {
                    let g_plus_1 = gacha.featured_guarantee as f64 + 1.0;
                    mu >= 2.0 * g_plus_1 && mu >= 800.0
                }
            };
            if !ok {
                return Err(Error::Config(format!(
                    "model.gacha 目标命中率过低:单会话触限概率无法压到 e^-100 以下(无硬保底无定轨要求 base_rate × featured_rate ≥ MIN_GACHA_TARGET_RATE;有硬保底按确定 5★ 数 {MAX_GACHA_PULLS}/pity_hard 估,定轨必触发或 featured_rate × 5★ 数 ≥ {threshold};无硬保底有定轨按 Chernoff 要求 μ ≥ max(2(g+1), 800))"
                )));
            }
        }
    }
    // Unified finiteness and range validation for probability fields (audit
    // remediation P1): NaN and out-of-range probabilities silently rewrite
    // behavior — NaN comparisons are always false and slip past the range
    // checks below, a churn probability > 1 becomes always-triggers, a
    // negative one never-triggers. Explicit per-field interception, same
    // convention as the hit probabilities.
    if !(cfg.churn.p_base.is_finite() && (0.0..=1.0).contains(&cfg.churn.p_base)) {
        return Err(Error::Config(
            "churn.p_base 必须为 [0, 1] 内的有限数".into(),
        ));
    }
    if !(cfg.churn.p_stall.is_finite() && (0.0..=1.0).contains(&cfg.churn.p_stall)) {
        return Err(Error::Config(
            "churn.p_stall 必须为 [0, 1] 内的有限数".into(),
        ));
    }
    if cfg.churn.p_stall < cfg.churn.p_base {
        return Err(Error::Config("p_stall 必须不小于 p_base".into()));
    }
    if cfg.progression.upgrade_cost_num == 0 || cfg.progression.upgrade_cost_den == 0 {
        return Err(Error::Config("强化成本比率不能为 0".into()));
    }
    if cfg.progression.upgrade_cost_base <= 0
        || cfg.progression.upgrade_cost_num <= 0
        || cfg.progression.upgrade_cost_den <= 0
    {
        return Err(Error::Config(
            "progression.upgrade_cost_base/num/den 必须为正(负成本会把扣费变成加钱并回绕 u64)"
                .into(),
        ));
    }
    if cfg.cohort_weights.iter().any(|&w| !(w.is_finite())) {
        return Err(Error::Config("cohort_weights 含非有限值".into()));
    }
    if cfg.cohort_weights.iter().any(|&w| w < 0.0) {
        return Err(Error::Config(
            "cohort_weights 不能为负(负占比会反向分群)".into(),
        ));
    }
    let cohort_sum = cfg.cohort_weights.iter().sum::<f64>();
    if cohort_sum <= 0.0 {
        return Err(Error::Config("cohort_weights 之和必须大于 0".into()));
    }
    // 2026-11-06 audit finding: cohort weights must be normalized.
    // world::new splits three ways by `roll < w0` / `roll < w0+w1` / else,
    // with `roll ∈ [0,1)`; when the sum > 1 the whale bucket
    // `roll ≥ w0+w1` may be empty (e.g. [0.5,0.5,0.5] sums to 1.5 and whale
    // always gets 0 players), and when the sum < 1 the tail segment is empty
    // — the weights do not match the simulation. Require the sum = 1
    // explicitly (tolerance 1e-9, absorbing the f64 summation error 1.1e-16
    // of the default [0.60,0.30,0.10]).
    if (cohort_sum - 1.0).abs() > 1e-9 {
        return Err(Error::Config(
            "cohort_weights 之和必须等于 1(归一化占比,当前和 != 1 会令分群桶失真)".into(),
        ));
    }
    for c in Cohort::ALL {
        let b = cfg.behavior.for_cohort(c);
        if !(b.p_dungeon.is_finite() && b.p_upgrade.is_finite() && b.p_training.is_finite()) {
            return Err(Error::Config(format!(
                "behavior.{}: 行为概率必须为有限数",
                c.name()
            )));
        }
        if !(b.sessions_frac.is_finite() && (0.0..=1.0).contains(&b.sessions_frac)) {
            return Err(Error::Config(format!(
                "behavior.{}.sessions_frac 必须为 [0, 1] 内的有限数",
                c.name()
            )));
        }
        if b.p_dungeon < 0.0
            || b.p_upgrade < 0.0
            || b.p_training < 0.0
            || b.p_dungeon + b.p_upgrade + b.p_training > 1.0
        {
            return Err(Error::Config(format!(
                "behavior.{}: p_dungeon + p_upgrade + p_training 必须在 [0, 1]",
                c.name()
            )));
        }
        // Daily session cap (2026-11-12 audit fix batch P1): the players ×
        // days budget does not bound per-player daily workload; a huge
        // session count is effectively an infinite loop and makes the battle
        // key `battle_index × 64` wrap, breaking CRN
        if b.sessions_int > MAX_SESSIONS_PER_DAY {
            return Err(Error::Config(format!(
                "behavior.{}.sessions_int 不能超过 {MAX_SESSIONS_PER_DAY}(每日会话数上界)",
                c.name()
            )));
        }
    }
    // Training-loop explicitness (friction #4): the payout surface and the
    // behavior band interlock; providing only one side is a config
    // contradiction.
    let any_training_band = Cohort::ALL
        .iter()
        .any(|c| cfg.behavior.for_cohort(*c).p_training > 0.0);
    match cfg.training {
        Some(t) => {
            if t.xp < 0 || t.gold < 0 {
                return Err(Error::Config("training.xp / training.gold 不能为负".into()));
            }
            // Zero payout ({xp:0,gold:0}) is legal and inert: reverse-derived
            // parameter templates produce it, and behaviorally it equals no
            // training band (sessions are still consumed but no stat
            // changes)
            if !any_training_band && (t.xp > 0 || t.gold > 0) {
                return Err(Error::Config(
                    "model.training 产出已配置但各分群 p_training 均为 0(练级带永不触发)".into(),
                ));
            }
        }
        None if any_training_band => {
            return Err(Error::Config(
                "behavior.*.p_training > 0 需要 model.training 配置练级产出(xp / gold)".into(),
            ));
        }
        None => {}
    }
    if !(0.0..=1.0).contains(&cfg.combat.p_hit) || !(0.0..=1.0).contains(&cfg.combat.p_hit_monster)
    {
        return Err(Error::Config("命中概率必须在 [0, 1]".into()));
    }
    // Convention explicitness (friction #1, same precedent as the
    // reward_growth split): ratio_k only takes effect under
    // damage_model: ratio; providing it while the convention is not switched
    // is a config contradiction (sweeping it sweeps a dead parameter).
    let ratio = matches!(cfg.combat.damage_model, Some(DamageModel::Ratio));
    if !ratio && cfg.combat.ratio_k != 1.0 {
        return Err(Error::Config(
            "combat.ratio_k 只在 damage_model: ratio 下生效(damage_model 缺省为 difference)".into(),
        ));
    }
    if ratio && !(cfg.combat.ratio_k > 0.0 && cfg.combat.ratio_k.is_finite()) {
        return Err(Error::Config(
            "combat.ratio_k 必须为正的有限值(比值口径的分母含 defense,比例参数给出量纲)".into(),
        ));
    }
    // Formula slots compiled at load time (doc ch. 07): syntax / whitelist /
    // boundedness are exposed here; sim::run assumes compilation passed.
    let xp_needed_formula =
        crate::formula::compile(&cfg.formulas.xp_needed, crate::formula::XP_NEEDED_VARS)
            .map_err(|e| Error::Config(format!("formulas.xp_needed: {e}")))?;
    // Formula evaluation safety boundary (audit remediation P1): compilation
    // passing ≠ safe evaluation; an xp_needed evaluation ≤ 0 (including
    // values in (0,1) truncated to 0) makes the level-up loop in
    // progression::gain_xp unable to terminate. Evaluate per level over
    // 1..=512 at load time (far beyond the reachable levels of a 30-day
    // simulation; degenerate behavior outside the probe range is covered by
    // gain_xp's runtime guard).
    for level in 1..=512u32 {
        let v = xp_needed_formula.eval(&[
            f64::from(level),
            cfg.progression.xp_base as f64,
            cfg.progression.xp_pow,
        ]);
        if !v.is_finite() || v as i64 <= 0 {
            return Err(Error::Config(format!(
                "formulas.xp_needed 在 level={level} 求值为 {v},必须始终为正的有限值(求值 ≤ 0 会让升级环不终止)"
            )));
        }
    }
    Ok(())
}

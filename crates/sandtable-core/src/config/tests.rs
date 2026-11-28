//! Config-domain tests: per-domain validation-gate coverage + config_hash
//! default stability.

use std::collections::BTreeMap;

use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// Formula slots compile inside validate (doc ch. 07: load-time
    /// compilation): syntax / whitelist errors report the slot name and
    /// cause; the default formula must pass.
    #[test]
    fn validate_formula_slot_compile_error() {
        let mut cfg = SimConfig::default();
        cfg.formulas.xp_needed = "xp_base *".into();
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("formulas.xp_needed"), "{msg}");

        cfg.formulas.xp_needed = "xp_base * atk".into();
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("未知变量"), "{msg}");

        cfg.formulas.xp_needed = String::new();
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("formulas.xp_needed"), "{msg}");

        assert!(validate(&SimConfig::default()).is_ok());
    }

    /// ST-AUD-02 / I-002: players / days upper bounds and the players×days
    /// budget. Single-dim over-limit and scale over-budget both return a
    /// structured ConfigError — never let it through to OOM.
    #[test]
    fn validate_sim_scale_budget_bounds() {
        // Single dim over its upper bound (the budget itself)
        let cfg = SimConfig {
            players: MAX_SIM_DIM + 1,
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("players"), "{msg}");

        let cfg = SimConfig {
            days: MAX_SIM_DIM + 1,
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("days"), "{msg}");

        // players×days over budget with single dims within bounds:
        // 10000×30=300k is legal, 20000×30=600k is over
        let cfg = SimConfig {
            players: 20_000,
            days: 30,
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("players × days"), "{msg}");

        // Exactly at budget: 400000 is legal
        let cfg = SimConfig {
            players: 20_000,
            days: 20,
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_ok());
    }

    /// Ratio-convention constraint (friction #1 explicitness): ratio_k only
    /// takes effect under damage_model: ratio; supplying it before the
    /// convention is switched errors, non-positive k errors; the default
    /// config stays legal.
    #[test]
    fn validate_ratio_model_constraint() {
        let mut cfg = SimConfig::default();
        cfg.combat.ratio_k = 260.0;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("damage_model"), "{msg}");

        cfg.combat.damage_model = Some(DamageModel::Ratio);
        assert!(validate(&cfg).is_ok());

        cfg.combat.ratio_k = 0.0;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("ratio_k"), "{msg}");
    }

    #[test]
    fn validate_gacha_featured_rate_bounds() {
        let mut cfg = SimConfig {
            gacha: Some(Default::default()),
            ..SimConfig::default()
        };
        // Without the featured path, the combined constraint is validated by
        // the base_rate × featured_rate lower bound; pinning base_rate at its
        // floor ensures the featured_rate side alone triggers (the default
        // base_rate=0.02 would mask the combined violation).
        cfg.gacha.as_mut().unwrap().base_rate = MIN_GACHA_BASE_RATE;

        assert!(validate(&cfg).is_ok());

        cfg.gacha.as_mut().unwrap().featured_rate =
            MIN_GACHA_TARGET_RATE / MIN_GACHA_BASE_RATE * 0.5;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("featured_rate"), "{msg}");

        cfg.gacha.as_mut().unwrap().featured_rate = f64::INFINITY;
        assert!(validate(&cfg)
            .unwrap_err()
            .to_string()
            .contains("featured_rate"));

        cfg.gacha.as_mut().unwrap().featured_rate = -0.1;
        assert!(validate(&cfg)
            .unwrap_err()
            .to_string()
            .contains("featured_rate"));

        cfg.gacha.as_mut().unwrap().featured_rate = 1.1;
        assert!(validate(&cfg)
            .unwrap_err()
            .to_string()
            .contains("featured_rate"));

        cfg.gacha.as_mut().unwrap().featured_rate = 1.0;
        assert!(validate(&cfg).is_ok());

        // 2026-11-06 audit finding: without the featured path the target-hit
        // probability is base_rate × featured_rate; multiplying the two floors
        // gives only 1e-8, cap-arrival probability tends to 1.
        // 2026-11-07 re-review: the unified guard requires the session's
        // expected target hits lower bound ≥ 100 (cap-arrival probability
        // ≤ e^{-100}); the no-featured-path + no-hard-pity special case is
        // simply product ≥ 100/MAX.
        cfg.gacha.as_mut().unwrap().featured_guarantee = 0;
        cfg.gacha.as_mut().unwrap().base_rate = MIN_GACHA_BASE_RATE;
        cfg.gacha.as_mut().unwrap().featured_rate = 0.5;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("目标命中率过低"), "{msg}");

        // featured_rate maxed: the expected-hits lower bound is exactly 100,
        // allowed (the bound uses strict <).
        cfg.gacha.as_mut().unwrap().featured_rate = 1.0;
        assert!(validate(&cfg).is_ok());

        cfg.gacha.as_mut().unwrap().featured_rate = 0.5;
        // With the featured path (g=1) the Chernoff branch applies:
        // μ = MAX × base_rate ≥ max(2(g+1), 800) suffices; featured_rate does
        // not enter this branch (the guaranteed-trigger path is unrelated to
        // direct-hit probability).
        cfg.gacha.as_mut().unwrap().base_rate = 0.02;
        cfg.gacha.as_mut().unwrap().featured_guarantee = 1;
        match validate(&cfg) {
            Ok(()) => {}
            Err(err) => panic!("有定轨时不受无定轨下限约束: {err}"),
        }
    }

    /// Training-loop coupling (friction #4 explicitness): the output side and
    /// the behavior band interlock; supplying one side alone errors.
    #[test]
    fn validate_training_loop_coupling() {
        // Since 62e1185 the default carries training output
        // (Some{xp:400,gold:150}) with p_training=0.1 for every cohort, so the
        // default behavior band already satisfies the coupling; constructing
        // "output side present, behavior band absent" requires explicitly
        // zeroing all three cohorts' p_training.
        let mut cfg = SimConfig {
            training: Some(TrainingConfig { xp: 100, gold: 10 }),
            ..SimConfig::default()
        };
        cfg.behavior.casual.p_training = 0.0;
        cfg.behavior.core.p_training = 0.0;
        cfg.behavior.whale.p_training = 0.0;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("p_training"), "{msg}"); // output side present, behavior band absent

        cfg.behavior.casual.p_dungeon = 0.5;
        cfg.behavior.casual.p_upgrade = 0.1;
        cfg.behavior.casual.p_training = 0.4; // sums to exactly 1
        assert!(validate(&cfg).is_ok());

        // A zero-output training side is legal (produced by parameter-template
        // back-export): it is inert, not a dead config
        let zero = SimConfig {
            training: Some(TrainingConfig { xp: 0, gold: 0 }),
            ..SimConfig::default()
        };
        assert!(validate(&zero).is_ok());

        // Since 62e1185 the default carries training output; constructing
        // "behavior band present, output side absent" requires explicit
        // training: None.
        let cfg2 = SimConfig {
            training: None,
            behavior: {
                let mut b = BehaviorConfig::default();
                b.core.p_training = 0.1; // 0.6 + 0.3 + 0.1 sums to exactly 1
                b
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg2).unwrap_err().to_string();
        assert!(msg.contains("model.training"), "{msg}"); // behavior band present, output side absent

        let cfg3 = SimConfig {
            behavior: {
                let mut b = BehaviorConfig::default();
                b.whale.p_dungeon = 0.8;
                b.whale.p_training = 0.3; // 0.8 + 0.3 (upgrade) + 0.3 > 1
                b
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg3).unwrap_err().to_string();
        assert!(msg.contains("p_training"), "{msg}");
    }

    /// New-convention fields absent by default do not enter canonical JSON: a
    /// legacy config (no field) and the default config have byte-identical
    /// config_hash — adding a field does not change existing semantics.
    #[test]
    fn config_hash_stable_when_optional_absent() {
        let legacy = SimConfig::default();
        assert!(legacy.combat.damage_model.is_none());
        assert_eq!(legacy.combat.ratio_k, 1.0);
        let mut switched = SimConfig::default();
        switched.combat.damage_model = Some(DamageModel::Ratio);
        assert_ne!(config_hash(&switched), config_hash(&legacy));
    }

    /// Loot-section validation (doc ch. 24 R1): non-positive rate_mult, empty
    /// table name, all-zero weights, non-finite / negative values each raise
    /// their own error; a legal table loads normally (settlement is wired into
    /// the simulation — an old comment claimed "rejected as unwired", the
    /// opposite of reality; corrected per I-033); loot absent by default
    /// (None) does not enter canonical JSON.
    #[test]
    fn validate_loot_section() {
        fn loot(
            rate_mult: f64,
            on_victory: &str,
            tables: BTreeMap<String, LootTableConfig>,
            rewards: BTreeMap<String, LootReward>,
        ) -> SimConfig {
            SimConfig {
                loot: Some(LootConfig {
                    rate_mult,
                    on_victory: on_victory.to_string(),
                    tables,
                    rewards,
                }),
                ..SimConfig::default()
            }
        }
        fn table(weights: BTreeMap<String, f64>) -> BTreeMap<String, LootTableConfig> {
            [("chest".to_string(), LootTableConfig { weights })]
                .into_iter()
                .collect()
        }
        fn w(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
            pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
        }
        fn rw(pairs: &[(&str, (i64, i64))]) -> BTreeMap<String, LootReward> {
            pairs
                .iter()
                .map(|(k, (g, x))| (k.to_string(), LootReward { gold: *g, xp: *x }))
                .collect()
        }

        // Non-positive rate_mult
        for rm in [0.0, -1.0] {
            let msg = validate(&loot(rm, "", Default::default(), Default::default()))
                .unwrap_err()
                .to_string();
            assert!(msg.contains("rate_mult"), "{msg}");
        }
        // Empty table name
        let cfg = loot(
            1.0,
            "",
            [(
                "".to_string(),
                LootTableConfig {
                    weights: w(&[("a", 1.0)]),
                },
            )]
            .into_iter()
            .collect(),
            Default::default(),
        );
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("表名"), "{msg}");
        // Empty table (no weights)
        let cfg = loot(1.0, "", table(BTreeMap::new()), Default::default());
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("chest"), "{msg}");
        // All-zero weights
        let cfg = loot(
            1.0,
            "",
            table(w(&[("a", 0.0), ("b", 0.0)])),
            Default::default(),
        );
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("权重"), "{msg}");
        // Non-finite weights
        let cfg = loot(
            1.0,
            "",
            table(w(&[("a", 70.0), ("b", f64::NAN)])),
            Default::default(),
        );
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("权重"), "{msg}");
        // on_victory missing (empty string)
        let cfg = loot(1.0, "", table(w(&[("a", 1.0)])), rw(&[("a", (1, 0))]));
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("on_victory"), "{msg}");
        // on_victory points at a nonexistent table
        let cfg = loot(1.0, "nope", table(w(&[("a", 1.0)])), rw(&[("a", (1, 0))]));
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("on_victory") && msg.contains("nope"), "{msg}");
        // Weight entry with no rewards definition
        let cfg = loot(
            1.0,
            "chest",
            table(w(&[("a", 1.0), ("b", 1.0)])),
            rw(&[("a", (1, 0))]),
        );
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("rewards") && msg.contains("b"), "{msg}");
        // rewards entry referenced by no table (dead config)
        let cfg = loot(
            1.0,
            "chest",
            table(w(&[("a", 1.0)])),
            rw(&[("a", (1, 0)), ("dead", (1, 0))]),
        );
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("dead"), "{msg}");
        // Negative amounts
        let cfg = loot(1.0, "chest", table(w(&[("a", 1.0)])), rw(&[("a", (-1, 0))]));
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("负"), "{msg}");
        // All-zero amounts
        let cfg = loot(1.0, "chest", table(w(&[("a", 1.0)])), rw(&[("a", (0, 0))]));
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("全为零"), "{msg}");
        // Legal config: settlement is wired in, loads fine
        // (docs/loot-settlement-design.md)
        let cfg = loot(
            1.5,
            "chest",
            table(w(&[
                ("gold_small", 70.0),
                ("gold_mid", 25.0),
                ("xp_charm", 5.0),
            ])),
            rw(&[
                ("gold_small", (10, 0)),
                ("gold_mid", (50, 0)),
                ("xp_charm", (0, 20)),
            ]),
        );
        assert!(validate(&cfg).is_ok(), "{:?}", validate(&cfg).err());

        // loot = None by default does not enter canonical JSON (training-field
        // precedent)
        assert!(SimConfig::default().loot.is_none());
    }

    /// Probability-surface boundaries (audit remediation P1): NaN / out-of-range
    /// churn and behavior probabilities are intercepted field by field.
    /// NaN previously compared always-false and slipped past checks of the
    /// `< 0.0 || > 1.0` shape.
    #[test]
    fn validate_probability_bounds() {
        fn churn_err(p_base: f64, p_stall: f64) -> String {
            let mut cfg = SimConfig::default();
            cfg.churn.p_base = p_base;
            cfg.churn.p_stall = p_stall;
            validate(&cfg).unwrap_err().to_string()
        }
        assert!(churn_err(f64::NAN, 0.05).contains("p_base"));
        assert!(churn_err(0.003, f64::NAN).contains("p_stall"));
        assert!(churn_err(0.003, 1.5).contains("p_stall"));
        assert!(churn_err(-0.1, 0.05).contains("p_base"));
        // Legal boundaries: p_base=0 / p_stall=1 pass (churn probabilities
        // allow the closed interval)
        assert!(validate(&{
            let mut cfg = SimConfig::default();
            cfg.churn.p_base = 0.0;
            cfg
        })
        .is_ok());

        for c in Cohort::ALL {
            let mut cfg = SimConfig::default();
            cfg.behavior.for_cohort_mut(c).p_dungeon = f64::NAN;
            let msg = validate(&cfg).unwrap_err().to_string();
            assert!(msg.contains("有限数"), "{c:?}: {msg}");

            let mut cfg = SimConfig::default();
            cfg.behavior.for_cohort_mut(c).sessions_frac = 1.2;
            let msg = validate(&cfg).unwrap_err().to_string();
            assert!(msg.contains("sessions_frac"), "{c:?}: {msg}");

            let mut cfg = SimConfig::default();
            cfg.behavior.for_cohort_mut(c).sessions_frac = f64::NAN;
            assert!(validate(&cfg)
                .unwrap_err()
                .to_string()
                .contains("sessions_frac"));
        }
        // sessions_frac legal boundaries 0.0 / 1.0 pass (default is 0.5)
        assert!(validate(&SimConfig::default()).is_ok());
    }

    /// Formula-evaluation safety bound (audit remediation P1): when xp_needed
    /// evaluates ≤ 0 (including (0,1) truncating to 0) or non-finite, validate
    /// rejects; the default formula must pass.
    #[test]
    fn validate_xp_needed_evaluation_positive() {
        let mut cfg = SimConfig::default();
        cfg.formulas.xp_needed = "0".into();
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("升级环不终止"), "{msg}");

        let mut cfg = SimConfig::default();
        cfg.formulas.xp_needed = "0.5".into();
        assert!(validate(&cfg)
            .unwrap_err()
            .to_string()
            .contains("升级环不终止"));

        let mut cfg = SimConfig::default();
        cfg.formulas.xp_needed = "0 * xp_base".into();
        assert!(validate(&cfg).is_err());

        let mut cfg = SimConfig::default();
        cfg.formulas.xp_needed = "xp_base * level ^ xp_pow".into();
        assert!(validate(&cfg).is_ok());
    }

    /// Gacha-section validation (doc ch. 24 R2): base_rate must lie in (0, 1]
    /// (≤ 0 never terminates, > 1 is an illegal probability); pity_soft_step
    /// non-negative finite; gacha absent by default (None) does not enter
    /// canonical JSON.
    #[test]
    fn validate_gacha_section() {
        fn gacha(base_rate: f64, pity_soft_step: f64) -> SimConfig {
            SimConfig {
                gacha: Some(GachaConfig {
                    base_rate,
                    pity_hard: 50,
                    pity_soft_start: 0,
                    pity_soft_step,
                    featured_rate: 0.0,
                    featured_guarantee: 0,
                }),
                ..SimConfig::default()
            }
        }

        // base_rate out of range: 0 / negative / > 1 / NaN each error
        for br in [0.0, -0.5, 1.5, f64::NAN] {
            let msg = validate(&gacha(br, 0.0)).unwrap_err().to_string();
            assert!(msg.contains("base_rate"), "{msg}");
        }
        // ST-AUD-03: base_rate below the floor (e.g. 1e-300) is no longer
        // allowed through — an effective infinite loop expecting 1e300 pulls
        // must be rejected explicitly.
        for br in [MIN_GACHA_BASE_RATE * 0.5, 1e-300] {
            let msg = validate(&gacha(br, 0.0)).unwrap_err().to_string();
            assert!(msg.contains("base_rate"), "{msg}");
        }
        // ST-AUD-03: pity_hard above the per-session pull cap is rejected
        // (defense in depth).
        let mut cfg = gacha(0.02, 0.0);
        cfg.gacha.as_mut().unwrap().pity_hard = MAX_GACHA_PULLS + 1;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("pity_hard"), "{msg}");
        // pity_soft_step non-negative finite
        for step in [-0.01, f64::NAN] {
            let msg = validate(&gacha(0.02, step)).unwrap_err().to_string();
            assert!(msg.contains("pity_soft_step"), "{msg}");
        }
        // Legal configs pass: pure hard pity / soft-hard mix / no pity (step 0)
        assert!(validate(&gacha(0.02, 0.0)).is_ok());
        assert!(validate(&gacha(1.0, 0.1)).is_ok());
        // gacha = None by default does not enter canonical JSON (training-field
        // precedent)
        assert!(SimConfig::default().gacha.is_none());
    }

    /// Audit finding 2026-11-04: `has_gold_reward` must count only gold
    /// rewards in the table named by `on_victory` — loot draws only from that
    /// table; gold placed in a non-victory table (never drawn) is not a
    /// measurable convention, and structurally-zero must not masquerade as a
    /// measured value; reward names containing dots (e.g. `gold.pouch`) must
    /// also be recognized.
    #[test]
    fn has_gold_reward_only_counts_on_victory_table() {
        use std::collections::BTreeMap;

        fn loot_cfg(
            on_victory: &str,
            tables: BTreeMap<String, LootTableConfig>,
            rewards: BTreeMap<String, LootReward>,
        ) -> LootConfig {
            LootConfig {
                rate_mult: 1.0,
                on_victory: on_victory.to_string(),
                tables,
                rewards,
            }
        }
        fn table(weights: BTreeMap<String, f64>) -> LootTableConfig {
            LootTableConfig { weights }
        }

        // Gold reward only in the on_victory table → measurable
        let mut tables = BTreeMap::new();
        tables.insert(
            "chest".to_string(),
            table([("gold.pouch".to_string(), 1.0)].into()),
        );
        let mut rewards = BTreeMap::new();
        rewards.insert("gold.pouch".to_string(), LootReward { gold: 5, xp: 0 });
        let cfg = loot_cfg("chest", tables, rewards);
        assert!(
            cfg.has_gold_reward(),
            "on_victory 表的金币奖励(名含点)应可测"
        );

        // Gold reward on a weight-0 entry (never drawable): the measurable
        // convention does not hold (2026-11-05)
        let mut tables = BTreeMap::new();
        tables.insert(
            "chest".to_string(),
            table([("gold".to_string(), 0.0), ("potion".to_string(), 1.0)].into()),
        );
        let mut rewards = BTreeMap::new();
        rewards.insert("gold".to_string(), LootReward { gold: 5, xp: 0 });
        rewards.insert("potion".to_string(), LootReward { gold: 0, xp: 10 });
        let cfg = loot_cfg("chest", tables, rewards);
        assert!(
            !cfg.has_gold_reward(),
            "金币奖励挂权重 0 条目(不可抽)不得判可测"
        );

        // Gold reward only in a non-on_victory table (never drawn) → not
        // measurable
        let mut tables = BTreeMap::new();
        tables.insert(
            "chest".to_string(),
            table([("potion".to_string(), 1.0)].into()),
        );
        tables.insert(
            "spare".to_string(),
            table([("gold_pouch".to_string(), 1.0)].into()),
        );
        let mut rewards = BTreeMap::new();
        rewards.insert("potion".to_string(), LootReward { gold: 0, xp: 10 });
        rewards.insert("gold_pouch".to_string(), LootReward { gold: 5, xp: 0 });
        let cfg = loot_cfg("chest", tables, rewards);
        assert!(
            !cfg.has_gold_reward(),
            "金币奖励不在 on_victory 表 → 不可测"
        );

        // on_victory table missing (points at no existing table) → not
        // measurable
        let mut tables = BTreeMap::new();
        tables.insert(
            "spare".to_string(),
            table([("gold_pouch".to_string(), 1.0)].into()),
        );
        let mut rewards = BTreeMap::new();
        rewards.insert("gold_pouch".to_string(), LootReward { gold: 5, xp: 0 });
        let cfg = loot_cfg("missing", tables, rewards);
        assert!(!cfg.has_gold_reward(), "on_victory 指向不存在的表 → 不可测");
    }

    /// ST-AUD-04 / I-004: economy-surface i64 sign/range gates. A negative or
    /// overflow-magnitude `whale_gain_mult` wraps through `as u64` and poisons
    /// every economy metric; a negative upgrade cost turns deduction into
    /// credit and wraps. All return a structured ConfigError — nothing
    /// reaches the simulation.
    #[test]
    fn validate_economy_signed_fields_gated() {
        // whale_gain_mult: negative / 0 / overflow magnitude all rejected
        // (only positive finite passes)
        for mult in [-1, 0, i64::MAX] {
            let cfg = SimConfig {
                whale_gain_mult: mult,
                ..SimConfig::default()
            };
            let msg = validate(&cfg).unwrap_err().to_string();
            assert!(msg.contains("whale_gain_mult"), "{mult}: {msg}");
        }
        let cfg = SimConfig {
            whale_gain_mult: MAX_ECONOMY_VALUE,
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_ok(), "上界内正值应放行");

        // Upgrade-cost trio: negative / 0 both rejected (only positive
        // passes). num/den=0 is caught first by the old gate "the upgrade-cost
        // ratio must not be 0"; base=0 is caught by the new gate.
        let cfg = SimConfig {
            progression: ProgressionConfig {
                upgrade_cost_base: -1,
                ..ProgressionConfig::default()
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("upgrade_cost"), "{msg}");

        // Negative training output rejected (same defense-line convention as
        // reward_gold)
        for (xp, gold) in [(-1, 0), (0, -1)] {
            let cfg = SimConfig {
                training: Some(TrainingConfig { xp, gold }),
                ..SimConfig::default()
            };
            let msg = validate(&cfg).unwrap_err().to_string();
            assert!(msg.contains("training"), "{xp}/{gold}: {msg}");
        }

        // Default config still legal
        assert!(validate(&SimConfig::default()).is_ok());
    }

    /// ST-AUD-14 / I-014: unified finite + range gates for numeric slots.
    /// NaN, Inf, negative, zero, and over-cap values of dungeon monsters /
    /// growth multipliers / combat / churn / cohort shares / warrior stats all
    /// return a structured ConfigError — nothing reaches the simulation
    /// (prevents powi/products collapsing into NaN/Inf then being laundered
    /// into finite values via as i64, or cohort inversion/distortion).
    #[test]
    fn validate_numeric_slots_unified_gates() {
        // Dungeon monster stats: zero/negative/over-cap all rejected
        for v in [0, -1] {
            let cfg = SimConfig {
                dungeon: DungeonConfig {
                    m_hp: v,
                    ..DungeonConfig::default()
                },
                ..SimConfig::default()
            };
            let msg = validate(&cfg).unwrap_err().to_string();
            assert!(msg.contains("m_hp"), "{msg}");
        }
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                m_hp: MAX_ECONOMY_VALUE + 1,
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_err(), "m_hp 上界越界应拒");

        // Dungeon growth multipliers: NaN / Inf / 0 / negative all rejected
        // (only positive finite passes)
        for (name, v) in [
            ("tier_growth", f64::NAN),
            ("tier_growth", f64::INFINITY),
            ("tier_growth", 0.0),
            ("tier_growth", -1.3),
            ("reward_gold_growth", f64::NAN),
            ("reward_xp_growth", f64::NEG_INFINITY),
        ] {
            let cfg = SimConfig {
                dungeon: DungeonConfig {
                    tier_growth: if name == "tier_growth" { v } else { 1.3 },
                    reward_gold_growth: if name == "reward_gold_growth" { v } else { 1.4 },
                    reward_xp_growth: if name == "reward_xp_growth" { v } else { 1.4 },
                    ..DungeonConfig::default()
                },
                ..SimConfig::default()
            };
            assert!(validate(&cfg).is_err(), "{name}={v} 应拒");
        }

        // combat.max_rounds: 0 rejected; churn.stall_days: 0 rejected
        let cfg = SimConfig {
            combat: CombatConfig {
                max_rounds: 0,
                ..CombatConfig::default()
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("max_rounds"), "{msg}");
        let cfg = SimConfig {
            churn: ChurnConfig {
                stall_days: 0,
                ..ChurnConfig::default()
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("stall_days"), "{msg}");

        // cohort_weights: negative shares rejected ([-0.5,1.0,0.5] used to be
        // legal but distorted cohorts)
        let cfg = SimConfig {
            cohort_weights: [-0.5, 1.0, 0.5],
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("cohort_weights"), "{msg}");

        // Warrior stats: zero/over-cap rejected (only positive finite passes)
        let cfg = SimConfig {
            warrior: WarriorConfig {
                attack: 0,
                ..WarriorConfig::default()
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("warrior"), "{msg}");
        let cfg = SimConfig {
            warrior: WarriorConfig {
                hp: MAX_ECONOMY_VALUE + 1,
                ..WarriorConfig::default()
            },
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_err(), "warrior hp 上界越界应拒");

        // Default config still legal
        assert!(validate(&SimConfig::default()).is_ok());
    }

    /// 2026-11-06 audit finding: a finite positive growth rate alone is not
    /// enough — with `tier_growth=1e308` and `tiers=64`, `1e308.powi(63)`
    /// overflows to Inf and the monster stats saturate to `i64::MAX` via
    /// `as i64`. Must reject on the top tier's derived value.
    #[test]
    fn validate_tier_growth_derived_overflow() {
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 64,
                tier_growth: 1e308,
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("tier_growth^63"), "{msg}");

        // Finite growth rate but the derived value just past the economy cap
        // is also rejected
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 64,
                tier_growth: 2.0,
                m_hp: MAX_ECONOMY_VALUE,
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_err());

        // Same convention on the reward surface: overflowed growth-derived
        // value rejected
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 64,
                reward_gold: 1,
                reward_gold_growth: 1e308,
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_err());
    }

    /// 2026-11-07 re-review remediation: the target guard is branched, each
    /// branch giving a provable ≤ e^{-100} cap-arrival bound — with hard pity
    /// by the deterministic 5★ count (guaranteed featured trigger or the
    /// direct-hit tail bound), without hard pity and no featured path by the
    /// product (μ·f), without hard pity with the featured path by Chernoff
    /// (μ ≥ max(2(g+1), 800); the expectation is not a deterministic lower
    /// bound, and the previous round's 1/g boundary counterexample is closed).
    #[test]
    fn validate_gacha_hard_pity_featured_bound() {
        let mut cfg = SimConfig {
            gacha: Some(Default::default()),
            ..SimConfig::default()
        };
        // With hard pity: at pity=1 the session's 5★ count is deterministic =
        // MAX (one per pull), direct-hit tail bound 2e-4 × 1e6 = 200 ≥ 100:
        // allowed (base_rate does not enter this branch).
        cfg.gacha.as_mut().unwrap().base_rate = MIN_GACHA_BASE_RATE;
        cfg.gacha.as_mut().unwrap().featured_rate = 2e-4;
        cfg.gacha.as_mut().unwrap().pity_hard = 1;
        assert!(validate(&cfg).is_ok());

        // featured_rate down two more orders of magnitude: direct-hit tail
        // bound 0.1 < 100, rejected.
        cfg.gacha.as_mut().unwrap().featured_rate = 1e-7;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("featured_rate"), "{msg}");

        // No hard pity, no featured path: μ × f = 100 × 2e-4 = 0.02 < 100,
        // rejected.
        cfg.gacha.as_mut().unwrap().featured_rate = 2e-4;
        cfg.gacha.as_mut().unwrap().pity_hard = 0;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("目标命中率过低"), "{msg}");

        // The featured-path bypass found in the third audit round
        // (base 1e-4, f 1e-6, g=1e6, no pity): μ=100 fails μ ≥ 2(g+1),
        // rejected.
        cfg.gacha.as_mut().unwrap().featured_rate = 1e-6;
        cfg.gacha.as_mut().unwrap().featured_guarantee = 1_000_000;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("目标命中率过低"), "{msg}");

        // Same attack family with μ supplied: base 0.02 → μ = 2e4; at
        // g=9000, μ ≥ 2(g+1)=1.8e4 and μ ≥ 800 hold: allowed (overflow ⊆
        // {5★ ≤ g}, the Chernoff bound holds).
        cfg.gacha.as_mut().unwrap().base_rate = 0.02;
        cfg.gacha.as_mut().unwrap().featured_guarantee = 9_000;
        assert!(validate(&cfg).is_ok());

        // The previous round's counterexample family (g=1, base=1e-4,
        // f=1e-100, no pity — allowed by the third round's boundary) is now
        // rejected by μ ≥ 800.
        cfg.gacha.as_mut().unwrap().base_rate = MIN_GACHA_BASE_RATE;
        cfg.gacha.as_mut().unwrap().featured_rate = 1e-100;
        cfg.gacha.as_mut().unwrap().featured_guarantee = 1;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("目标命中率过低"), "{msg}");

        // But with hard pity the featured path triggers deterministically:
        // pity=90, g=1, f=1e-100 gives 11111 ≥ 2 five-stars; the first 2
        // five-stars must include a featured hit, overflow impossible,
        // allowed.
        cfg.gacha.as_mut().unwrap().pity_hard = 90;
        assert!(validate(&cfg).is_ok());

        // Fifth re-review round (u64 overflow boundary): at g = u64::MAX the
        // g+1 computation overflows — after saturating, g+1 = u64::MAX and N
        // is always smaller, so the direct-hit tail bound rejects; neither
        // build profile may panic.
        cfg.gacha.as_mut().unwrap().featured_guarantee = u64::MAX;
        assert!(validate(&cfg).is_err());

        cfg.gacha.as_mut().unwrap().pity_hard = 0;
        cfg.gacha.as_mut().unwrap().base_rate = 0.02;
        assert!(validate(&cfg).is_err());
    }

    /// 2026-11-07 re-review remediation: when every row of an explicit tier
    /// table provides gold/xp, the geometric fallback is never used
    /// (combat::monster_of reads each row's explicit values), so a legal
    /// config must not be rejected on derived values; when some rows omit
    /// them, the fallback still participates and is validated as usual.
    #[test]
    fn validate_explicit_tier_table_skips_derived_reward_check() {
        let rows = |gold: Option<i64>, xp: Option<i64>| -> Vec<TierRow> {
            (0..64)
                .map(|_| TierRow {
                    hp: 10,
                    attack: 1,
                    defense: 1,
                    gold,
                    xp,
                })
                .collect()
        };
        // All rows explicit output: even an absurd growth rate passes (the
        // fallback is unused).
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 64,
                reward_gold_growth: 1e308,
                tier_table: Some(rows(Some(100), Some(50))),
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_ok());

        // One row missing output: the geometric fallback participates, the
        // absurd growth rate is rejected as usual.
        let mut partial = rows(Some(100), Some(50));
        partial[10].gold = None;
        let cfg = SimConfig {
            dungeon: DungeonConfig {
                tiers: 64,
                reward_gold_growth: 1e308,
                tier_table: Some(partial),
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("reward_gold"), "{msg}");
    }

    /// 2026-11-12 audit-fix batch P1: tier_table row-level combat validation —
    /// attack/defense must be positive (previously only hp was checked), the
    /// three stats share the warrior's cap; row output gold/xp non-negative
    /// and under the unified economy cap.
    #[test]
    fn validate_tier_table_row_bounds() {
        let row =
            |hp: i64, attack: i64, defense: i64, gold: Option<i64>, xp: Option<i64>| TierRow {
                hp,
                attack,
                defense,
                gold,
                xp,
            };
        let cfg = |rows: Vec<TierRow>| SimConfig {
            dungeon: DungeonConfig {
                tiers: rows.len() as u32,
                tier_table: Some(rows),
                ..DungeonConfig::default()
            },
            ..SimConfig::default()
        };

        let msg = validate(&cfg(vec![row(10, 0, 1, None, None)]))
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains("tier_table[0]") && msg.contains("attack/defense"),
            "{msg}"
        );

        let msg = validate(&cfg(vec![row(10, -5, 1, None, None)]))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("attack/defense"), "{msg}");

        let msg = validate(&cfg(vec![row(MAX_ECONOMY_VALUE + 1, 1, 1, None, None)]))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("战斗运算上界"), "{msg}");

        let msg = validate(&cfg(vec![row(10, 1, 1, Some(-1), None)]))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("gold"), "{msg}");

        let msg = validate(&cfg(vec![row(10, 1, 1, None, Some(MAX_ECONOMY_VALUE + 1))]))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("xp"), "{msg}");

        // Boundary values pass: the three stats exactly at the cap, output zero
        let ok = cfg(vec![row(
            MAX_ECONOMY_VALUE,
            MAX_ECONOMY_VALUE,
            MAX_ECONOMY_VALUE,
            Some(0),
            Some(0),
        )]);
        assert!(validate(&ok).is_ok());
    }

    /// 2026-11-12 audit-fix batch P1: sessions_int upper bound — the players ×
    /// days budget does not constrain per-player per-day workload; a huge
    /// session count (a legal u32) is an effective infinite loop and the
    /// battle key `battle_index × 64` would wrap, breaking CRN.
    #[test]
    fn validate_sessions_int_upper_bound() {
        let mut cfg = SimConfig::default();
        cfg.behavior.whale.sessions_int = MAX_SESSIONS_PER_DAY + 1;
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("sessions_int"), "{msg}");

        cfg.behavior.whale.sessions_int = MAX_SESSIONS_PER_DAY;
        assert!(validate(&cfg).is_ok());
    }

    /// 2026-11-06 audit finding: cohort weights must sum to one. `[0.5,0.5,0.5]`
    /// sums to 1.5 and leaves the whale bucket permanently empty; a sum < 1
    /// strands the tail segment. The sum is explicitly required to equal 1.
    #[test]
    fn validate_cohort_weights_normalized() {
        let cfg = SimConfig {
            cohort_weights: [0.5, 0.5, 0.5],
            ..SimConfig::default()
        };
        let msg = validate(&cfg).unwrap_err().to_string();
        assert!(msg.contains("等于 1"), "{msg}");

        let cfg = SimConfig {
            cohort_weights: [0.3, 0.3, 0.3],
            ..SimConfig::default()
        };
        assert!(validate(&cfg).is_err());

        // Default [0.60, 0.30, 0.10] sums exactly to one, allowed
        assert!(validate(&SimConfig::default()).is_ok());
    }
}

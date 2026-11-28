//! WebAssembly thin bindings (doc ch. 08/18: Phase 6).
//!
//! Discipline: **no simulation logic here** — pure forwarding to
//! sandtable-core (load → validate → run). The output is isomorphic to the
//! CLI `simulate` report.json (`{meta, results}`, plus `days_csv` which is
//! byte-identical to the CLI's on-disk artifact, doc ch. 09); statistical
//! equivalence is pinned down by the CLI-side equivalence tests. meta only
//! carries version fields; `generated_at_unix`/`git_sha` are environment
//! fields injected by the frontend build, never fabricated in the binding
//! layer.
//!
//! The web targets small-to-mid simulations (doc ch. 09: 4 GB WASM memory
//! ceiling, single-threaded), replicates capped at 64; larger experiment
//! drives go through the CLI / desktop.
//!
//! Parameter sweeps (doc ch. 12/14/15) are likewise thin forwarding:
//! sweep_plan / sweep_candidate / sweep_recommend share the same source as
//! the CLI sweep / recommend. Single-threaded means candidate parallelism is
//! unavailable — JS drives candidates one by one and yields the main thread
//! between candidates (see the sweep section comments).

mod compare;
mod kpi;
mod optimize;
mod params;
mod run;
mod sweep;
mod validate;

pub use compare::*;
pub use kpi::*;
pub use optimize::*;
pub use params::*;
pub use run::*;
pub use sweep::*;
pub use validate::{validate_config, validate_config_native};

#[cfg(test)]
mod tests {
    use super::*;
    // Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
    use sandtable_core as core;
    use serde_json::json;

    const YAML: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 40, duration: '3d', seed: 7}\n",
    );

    #[test]
    fn validate_valid_and_invalid() {
        let v = validate_config_native(YAML).unwrap();
        assert_eq!(v["players"], 40);
        assert_eq!(v["days"], 3);
        assert!(
            v["config_hash"].as_str().unwrap().len() == 64,
            "SHA-256 hex"
        );

        let err = validate_config_native(
            "schema_version: '1'\nscenario: {population: 40, duration: '3d'}\nmodel:\n  dungeon:\n    tiers: 0\n",
        )
        .unwrap_err();
        assert!(err.starts_with("配置错误"), "{err}");
    }

    #[test]
    fn validate_accepts_experiment_yaml_executors_do_not() {
        // Frontend submission discipline: the delivered input snapshot
        // (including the sweep section) goes through the validation channel
        // in full. With the sweep section stripped, config_hash matches the
        // version computed from the base config alone.
        let base = validate_config_native(YAML).unwrap();
        let experiment = YAML.to_string()
            + "sweep:\n  mode: grid\n  replicates: 2\n  parameters:\n"
            + "    model.warrior.attack: {min: 90, max: 110, step: 10}\n"
            + "  targets:\n    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n";
        let v = validate_config_native(&experiment).unwrap();
        assert_eq!(v["players"], 40);
        assert_eq!(v["days"], 3);
        assert_eq!(
            v["config_hash"], base["config_hash"],
            "sweep 节不进配置身份"
        );
        // Execution entry unchanged: run_simulation only accepts scenario YAML; the experiment section is still rejected
        let err = run_simulation_native(&experiment, 2).unwrap_err();
        assert!(err.contains("未知参数"), "执行入口不吞实验节:{err}");
    }

    #[test]
    fn param_registry_is_full_static_table() {
        let defs = param_registry_native();
        let n = defs.as_array().unwrap().len();
        assert_eq!(n, 66, "注册表全量 66 项");
        let first = &defs[0];
        assert_eq!(first["path"], "scenario.population");
        assert_eq!(first["kind"], "u32", "kind serde 小写串");
        assert_eq!(
            first.as_object().unwrap().len(),
            4,
            "恰四字段,可选元信息不出场"
        );
    }

    #[test]
    fn param_apply_uses_kernel_addressing_and_revalidates() {
        // Normal apply: read-back value = applied value; hash is 64 hex chars
        let ok = param_apply_native(YAML, "model.warrior.attack", 250.0).unwrap();
        assert_eq!(ok["value"].as_f64(), Some(250.0));
        assert_eq!(ok["path"], "model.warrior.attack");
        assert_eq!(ok["config_hash"].as_str().unwrap().len(), 64, "SHA-256 hex");
        // Re-applying the same value keeps the hash (apply is an idempotent write)
        let replay = param_apply_native(YAML, "model.warrior.attack", 100.0).unwrap();
        assert_ne!(
            replay["config_hash"], ok["config_hash"],
            "不同值必不同 hash"
        );
        // Unknown path: carries a near-miss suggestion, config-error prefix
        let e = param_apply_native(YAML, "model.warrior.atk", 1.0).unwrap_err();
        assert!(e.starts_with("配置错误") && e.contains("未知参数"), "{e}");
        // Non-numeric slot: not numeric-sweepable
        let e2 = param_apply_native(YAML, "scenario.duration", 30.0).unwrap_err();
        assert!(e2.contains("该参数不是数值"), "{e2}");
        // Invalid type/range: negative u32
        let e3 = param_apply_native(YAML, "scenario.population", -1.0).unwrap_err();
        assert!(e3.contains("不能为负"), "{e3}");
        // Explicitness contract: with loot unconfigured, applying rate_mult materializes a half-configured loot; revalidation then errors at edit time
        let e4 = param_apply_native(YAML, "model.loot.rate_mult", 2.0).unwrap_err();
        assert!(e4.contains("on_victory"), "{e4}");
    }

    #[test]
    fn ab_compare_pairs_kernel_run_arms() {
        let cand_yaml = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 7}\n",
            "model:\n  warrior: {attack: 250}\n",
        );
        let a = run_simulation_native(YAML, 6).unwrap();
        let b = run_simulation_native(cand_yaml, 6).unwrap();
        let out = ab_compare_native(
            YAML,
            cand_yaml,
            "win_rate",
            &a["results"].to_string(),
            &b["results"].to_string(),
        )
        .unwrap();
        assert_eq!(out["metric"], "win_rate");
        assert_eq!(out["arm_a"]["n"], 6);
        assert_eq!(out["arm_b"]["n"], 6);
        // Paired diff mean = B mean − A mean (kernel-computed; the frontend never recomputes)
        let mean = |v: &serde_json::Value| -> f64 {
            v["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["win_rate"].as_f64().unwrap())
                .sum::<f64>()
                / 6.0
        };
        let expected = mean(&b) - mean(&a);
        assert!((out["diff_mean"].as_f64().unwrap() - expected).abs() < 1e-9);
        // verdict is one of the kernel's three values (serialized as the enum name)
        assert!(
            ["BHigher", "AHigher", "NoDifference"].contains(&out["verdict"].as_str().unwrap()),
            "{out}"
        );
    }

    #[test]
    fn ab_compare_rejects_bad_inputs_explicitly() {
        let cand_yaml = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 9}\n",
        );
        let a = run_simulation_native(YAML, 4).unwrap();
        let b = run_simulation_native(cand_yaml, 4).unwrap();
        let a_json = &a["results"].to_string();
        let b_json = &b["results"].to_string();
        // Unknown metric → param error + available list
        let e = ab_compare_native(YAML, YAML, "winrate", a_json, a_json).unwrap_err();
        assert!(e.starts_with("参数错误") && e.contains("win_rate"), "{e}");
        // Seed mismatch → CRN pairing precondition broken; config error
        let e = ab_compare_native(YAML, cand_yaml, "win_rate", a_json, b_json).unwrap_err();
        assert!(
            e.starts_with("配置错误") && e.contains("base_seed 不一致"),
            "{e}"
        );
        // results JSON parse failure → param error
        let e = ab_compare_native(YAML, YAML, "win_rate", "[{\"win_rate\":", a_json).unwrap_err();
        assert!(
            e.starts_with("参数错误") && e.contains("base 臂结果解析失败"),
            "{e}"
        );
        // Metric unavailable in one arm (a 3d config has no retention_d7) → config error, never silently skipped
        let e = ab_compare_native(YAML, YAML, "retention_d7", a_json, a_json).unwrap_err();
        assert!(e.starts_with("配置错误") && e.contains("不可用"), "{e}");
        // Unequal replicate counts → config error
        let two = run_simulation_native(YAML, 2).unwrap();
        let e = ab_compare_native(YAML, YAML, "win_rate", a_json, &two["results"].to_string())
            .unwrap_err();
        assert!(e.contains("replicate 数不一致或为 0"), "{e}");
    }

    #[test]
    fn param_values_reads_effective_not_registry_default() {
        let yaml = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 99}\n",
            "model:\n  warrior: {attack: 250}\n",
        );
        let vals = param_values_native(yaml).unwrap();
        assert_eq!(
            vals["scenario.seed"].as_f64(),
            Some(99.0),
            "当前生效值,不是注册表 default"
        );
        assert_eq!(vals["model.warrior.attack"].as_f64(), Some(250.0));
        // Unconfigured loot → the kernel's effective default 1.0 (read_numeric unwrap_or)
        assert_eq!(vals["model.loot.rate_mult"].as_f64(), Some(1.0));
        // Non-numeric slots: missing key ≠ 0
        assert!(vals.get("scenario.duration").is_none());
        assert!(vals.get("model.loot.tables").is_none());
        assert!(vals.get("model.formulas.xp_needed").is_none());
        // Full coverage of numeric registry paths: 66 − 7 non-numeric = 59
        assert_eq!(vals.as_object().unwrap().len(), 59);
        // Invalid config reports a config error (same prefix as validate_config)
        let err =
            param_values_native("schema_version: '1'\nscenario: {population: -5}\n").unwrap_err();
        assert!(err.starts_with("配置错误"), "{err}");
    }

    #[test]
    fn u64_beyond_safe_integer_is_lossless_or_rejected() {
        // Read: a seed beyond 2^53−1 is expressed losslessly as a decimal string, no f64 rounding
        let big = 9_007_199_254_740_993u64; // 2^53 + 1
        let yaml = format!(
            "schema_version: '1'\nscenario: {{population: 40, duration: '3d', seed: {big}}}\n"
        );
        let vals = param_values_native(&yaml).unwrap();
        assert_eq!(
            vals["scenario.seed"],
            json!(big.to_string()),
            "越界 u64 读 = 字符串无损表达"
        );
        // Read: an in-range seed stays a number
        let small = param_values_native(YAML).unwrap();
        assert_eq!(small["scenario.seed"], json!(7), "范围内 u64 读 = 数字");
        // Write: out-of-range values are rejected explicitly, never silently rounded
        let e = param_apply_native(YAML, "scenario.seed", big as f64).unwrap_err();
        assert!(e.contains("2^53−1") && e.contains("不静默舍入"), "{e}");
        // Write: pity_hard passes the same gate (with gacha unconfigured, get_or_insert still must clear the safe-integer gate first)
        let e2 =
            param_apply_native(YAML, "model.gacha.pity_hard", 9_100_000_000_000_000.0).unwrap_err();
        assert!(e2.contains("2^53−1"), "{e2}");
    }

    #[test]
    fn kpi_availability_comes_from_kernel_rules() {
        // 3 days + no gacha/loot: d3 available (requires ≥3; days=3 satisfies d3) —
        // d7, gacha and loot are the three unavailable items; reason is verbatim kernel text
        let yaml = "schema_version: '1'\nscenario: {population: 40, duration: '3d', seed: 7}\n";
        let out = kpi_availability_native(yaml).unwrap();
        let items = out.as_array().unwrap();
        assert_eq!(items.len(), 3, "d7/gacha/loot 三项不可用");
        for it in items {
            assert!(
                it["reason"].as_str().unwrap().starts_with("retention_d7")
                    || it["reason"]
                        .as_str()
                        .unwrap()
                        .starts_with("gacha_pulls_to_hit")
                    || it["reason"]
                        .as_str()
                        .unwrap()
                        .starts_with("loot_gold_per_player"),
                "reason 带内核 ID 前缀: {}",
                it["reason"]
            );
        }
        // 7 days + gacha + loot all present → empty array = everything available
        let full = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '7d', seed: 7}\n",
            "model:\n",
            "  gacha: {base_rate: 0.05}\n",
            "  loot:\n",
            "    on_victory: chest\n",
            "    tables:\n",
            "      chest:\n",
            "        weights: { gold_small: 100 }\n",
            "    rewards:\n",
            "      gold_small: { gold: 5, xp: 0 }\n",
        );
        assert!(kpi_availability_native(full)
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn kpi_validate_and_eval_bridge_shape_and_red_lines() {
        // Validation compiles only: returns the full whitelist plus the variables the expression actually references (deduped in declaration order)
        let v = kpi_validate_native("max(win_rate, win_rate) * retention_d7").unwrap();
        assert_eq!(v["used_vars"], json!(["retention_d7", "win_rate"]));
        assert_eq!(
            v["vars"],
            json!(core::kpi_custom::kpi_var_names()),
            "白名单 = 内置指标名全集(与 CSV 列名同口径)"
        );
        // Validation failure takes the config-error channel and names the variable; constant expressions have no runtime metric semantics
        let e = kpi_validate_native("win_rates * 2").unwrap_err();
        assert!(e.contains("配置错误") && e.contains("win_rates"), "{e}");
        assert!(
            kpi_validate_native("0.5")
                .unwrap_err()
                .contains("常量表达式"),
            "常量表达式必须拒绝"
        );

        // Eval: on a 7-day config d7 has values; the same-named expression must match the built-in metric value for value
        let week = "schema_version: '1'\nscenario: {population: 40, duration: '7d', seed: 7}\n";
        let sim = run_simulation_native(week, 3).unwrap();
        let out = kpi_eval_native("retention_d7", &sim["results"].to_string()).unwrap();
        let got: Vec<Option<f64>> = serde_json::from_value(out["per_replicate"].clone()).unwrap();
        let want: Vec<Option<f64>> = sim["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let m: core::metrics::RunMetrics = serde_json::from_value(r.clone()).unwrap();
                core::experiment::MetricKey::RetentionD7.extract(&m)
            })
            .collect();
        assert_eq!(got, want, "同名表达式必须与内置指标逐值一致");
        assert_eq!(out["n_used"], 3);
        assert_eq!(out["stats"]["n"], 3);
        assert!(
            out["stats"]["ci95_lo"].as_f64().unwrap() <= out["stats"]["mean"].as_f64().unwrap(),
            "聚合走 n−1 口径,区间包住均值"
        );
        assert_eq!(out["schema_version"], core::kpi_custom::KPI_SCHEMA_VERSION);
        assert_eq!(out["sd_method"], core::experiment::DAILY_SD_METHOD);

        // Hard rule 1: a single run must never get a statistical interval
        let single = serde_json::to_string(&[sim["results"][0].clone()]).unwrap();
        let one = kpi_eval_native("retention_d7", &single).unwrap();
        assert_eq!(one["n_used"], 1);
        assert!(one["stats"].is_null(), "n < 2 不给置信带");
        assert!(
            one.as_object().unwrap().get("stats").is_none(),
            "整组统计缺席时不输出该键(缺席 ≠ 0)"
        );
        assert_eq!(one["per_replicate"][0].as_f64(), got[0]);

        // Hard rule 2: an absent metric records None, never 0 (d7 undefined on a 3-day config)
        let short = run_simulation_native(YAML, 2).unwrap();
        let s2 = kpi_eval_native("retention_d7", &short["results"].to_string()).unwrap();
        assert_eq!(s2["n_used"], 0);
        assert!(s2["stats"].is_null());
        assert!(s2.as_object().unwrap().get("stats").is_none());
        assert!(s2["per_replicate"][0].is_null());
    }

    #[test]
    fn metric_dictionary_native_shape_and_thresholds() {
        let v = metric_dictionary_native().unwrap();
        assert_eq!(v["dict_version"], core::kpi_dict::METRIC_DICT_VERSION);
        let metrics = v["metrics"].as_array().unwrap();
        assert_eq!(metrics.len(), core::experiment::MetricKey::ALL.len());
        let ids: Vec<&str> = metrics.iter().map(|m| m["id"].as_str().unwrap()).collect();
        let want: Vec<&str> = core::experiment::MetricKey::ALL
            .iter()
            .map(|k| k.name())
            .collect();
        assert_eq!(
            ids, want,
            "字典顺序 = MetricKey::ALL 声明序(与 CSV 列序同序)"
        );
        let get = |id: &str| metrics.iter().find(|m| m["id"] == id).unwrap();
        // Availability thresholds map branch-for-branch to the kernel's unavailable_reason
        assert_eq!(get("retention_d7")["days_required"], 7);
        assert_eq!(get("retention_d3")["days_required"], 3);
        assert_eq!(get("win_rate")["days_required"], 0);
        assert_eq!(get("gacha_pulls_to_hit")["requires_gacha"], true);
        assert_eq!(get("loot_gold_per_player")["requires_loot"], true);
        // Units and nullability conventions (the sole basis for display-layer conversions)
        assert_eq!(get("win_rate")["kind"].as_str(), Some("ratio"));
        assert_eq!(get("churn_rate")["kind"].as_str(), Some("ratio"));
        assert_eq!(get("gold_per_player")["kind"].as_str(), Some("value"));
        assert_eq!(get("gacha_pulls_to_hit")["kind"].as_str(), Some("value"));
        assert_eq!(get("retention_d7")["optional"], true);
        assert_eq!(get("power_p50")["optional"], false);
        assert_eq!(get("win_rate")["decimals"], 1);
    }

    #[test]
    fn run_matches_core_values() {
        let cfg = core::scenario::load_str(YAML).unwrap();
        let v = run_simulation_native(YAML, 2).unwrap();
        let want: Vec<serde_json::Value> = (0..2u32)
            .map(|r| serde_json::to_value(core::sim::run(&cfg, r)).unwrap())
            .collect();
        assert_eq!(
            v["results"],
            serde_json::Value::Array(want),
            "results 与 core::sim::run 直序列化逐值一致"
        );
        assert_eq!(v["results"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn run_days_csv_byte_identical() {
        let cfg = core::scenario::load_str(YAML).unwrap();
        let v = run_simulation_native(YAML, 2).unwrap();
        let want = core::export::day_csv(&core::sim::run(&cfg, 0));
        assert_eq!(
            v["days_csv"].as_str().unwrap(),
            want,
            "与 CLI simulate --out 写盘的 days.csv 同源同字节"
        );
        assert!(want.starts_with("day,active,"), "首列天索引(文档 09 契约)");
    }

    #[test]
    fn run_rejects_param_bounds() {
        assert!(run_simulation_native(YAML, 0).is_err());
        let e = run_simulation_native(YAML, MAX_REPLICATES + 1).unwrap_err();
        assert!(e.contains("上限"), "{e}");
    }

    // —— Parameter sweep (doc ch. 12/14/15) ——
    // Single-axis attack grid 90..=110 step 10 (3 candidates); the win_rate hard constraint is always feasible on [0,1].
    const EXP_YAML: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 40, duration: '3d', seed: 7}\n",
        "sweep:\n",
        "  replicates: 2\n",
        "  parameters:\n",
        "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
        "  targets:\n",
        "    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n",
    );

    #[test]
    fn sweep_plan_candidates_and_replicates() {
        let v = sweep_plan_native(EXP_YAML, 0).unwrap();
        assert_eq!(v["candidates"].as_array().unwrap().len(), 3);
        assert_eq!(v["sims"], 6);
        assert_eq!(v["replicates"], 2);
        assert_eq!(v["axes"][0]["path"], "model.warrior.attack");
        assert_eq!(v["candidates"][0]["model.warrior.attack"], 90.0);
        assert_eq!(v["targets"][0]["metric"], "win_rate");

        // ST-AUD-01: R=1 is a single point and cannot yield a confidence interval; covering down to 1 must be rejected (R≥2 at every entry).
        let e = sweep_plan_native(EXP_YAML, 1).unwrap_err();
        assert!(e.contains("replicates 必须 ≥ 2"), "{e}");

        let e = sweep_plan_native(
            "schema_version: '1'\nscenario: {population: 40, duration: '3d', seed: 7}\n",
            0,
        )
        .unwrap_err();
        assert!(e.contains("sweep 节"), "{e}");
    }

    #[test]
    fn sweep_plan_budget_rejected() {
        let big = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 7}\n",
            "sweep:\n",
            "  replicates: 64\n",
            "  parameters:\n",
            "    model.warrior.attack: {min: 90, max: 110, step: 1}\n",
        );
        let e = sweep_plan_native(big, 0).unwrap_err();
        assert!(e.contains("预算"), "{e}");
    }

    // Random mode (doc ch. 12): sample count = samples; the sampling stream is
    // bound to base_seed — same config, same samples (sweep_plan output reproducible).
    const EXP_YAML_RANDOM: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 40, duration: '3d', seed: 7}\n",
        "sweep:\n",
        "  mode: random\n",
        "  samples: 5\n",
        "  replicates: 2\n",
        "  parameters:\n",
        "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
        "  targets:\n",
        "    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n",
    );

    #[test]
    fn sweep_plan_random_count_reproducible() {
        let v = sweep_plan_native(EXP_YAML_RANDOM, 0).unwrap();
        assert_eq!(v["mode"], "random");
        let cands = v["candidates"].as_array().unwrap();
        assert_eq!(cands.len(), 5, "samples 决定候选数");
        for c in cands {
            let x = c["model.warrior.attack"].as_f64().unwrap();
            assert!((90.0..=110.0).contains(&x), "采样落在 [min, max]:{x}");
        }
        assert_eq!(v["sims"], 10);
        // Same config, same samples: two plans produce value-identical candidates
        let v2 = sweep_plan_native(EXP_YAML_RANDOM, 0).unwrap();
        assert_eq!(v["candidates"], v2["candidates"]);
        // samples absent (grid YAML has no samples key) takes the grid branch, unaffected
        let g = sweep_plan_native(EXP_YAML, 0).unwrap();
        assert_eq!(g["mode"], "grid");
    }

    // Two-axis grid: Cartesian product = 3×3 = 9 candidates (data source for
    // the web joint-feasibility matrix; a follow-up docs 22 item).
    #[test]
    fn sweep_plan_two_axis_cartesian() {
        let yaml2 = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 7}\n",
            "sweep:\n",
            "  replicates: 4\n",
            "  parameters:\n",
            "    model.warrior.attack: {min: 100, max: 260, step: 80}\n",
            "    model.combat.p_hit: {min: 0.9, max: 1.0, step: 0.05}\n",
            "  targets:\n",
            "    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n",
        );
        let v = sweep_plan_native(yaml2, 0).unwrap();
        assert_eq!(v["axes"].as_array().unwrap().len(), 2);
        let cands = v["candidates"].as_array().unwrap();
        assert_eq!(cands.len(), 9, "3 × 3 笛卡尔积");
        assert_eq!(v["sims"], 36);
        // Both axis keys appear in every candidate; the value sets are exactly the grid points
        let mut attacks: Vec<f64> = cands
            .iter()
            .map(|c| c["model.warrior.attack"].as_f64().unwrap())
            .collect();
        attacks.sort_by(|a, b| a.partial_cmp(b).unwrap());
        attacks.dedup();
        assert_eq!(attacks, vec![100.0, 180.0, 260.0]);
        let mut hits: Vec<f64> = cands
            .iter()
            .map(|c| c["model.combat.p_hit"].as_f64().unwrap())
            .collect();
        hits.sort_by(|a, b| a.partial_cmp(b).unwrap());
        hits.dedup();
        // min + k·step has inherent float drift (0.9 + 0.05); compare approximately
        assert_eq!(hits.len(), 3);
        for (got, want) in hits.iter().zip([0.9, 0.95, 1.0]) {
            assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        }
    }

    // Latin Hypercube (doc ch. 12): serde name latin_hypercube; sample count =
    // samples, taking the same wasm passthrough as Random (plan is pure
    // forwarding and never rewrites candidates).
    #[test]
    fn sweep_plan_lhs_passthrough() {
        let yaml = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 7}\n",
            "sweep:\n",
            "  mode: latin_hypercube\n",
            "  samples: 6\n",
            "  replicates: 2\n",
            "  parameters:\n",
            "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
            "  targets:\n",
            "    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n",
        );
        let v = sweep_plan_native(yaml, 0).unwrap();
        assert_eq!(v["mode"], "latin_hypercube");
        let cands = v["candidates"].as_array().unwrap();
        assert_eq!(cands.len(), 6, "候选数 = samples");
        assert_eq!(v["sims"], 12);
        for c in cands {
            let x = c["model.warrior.attack"].as_f64().unwrap();
            assert!((90.0..=110.0).contains(&x), "采样落在 [min, max]:{x}");
        }
        // Same config, same samples: reproducible
        let v2 = sweep_plan_native(yaml, 0).unwrap();
        assert_eq!(v["candidates"], v2["candidates"]);
    }

    #[test]
    fn sweep_candidate_matches_core() {
        let values = r#"{"model.warrior.attack": 100.0}"#;
        let v = sweep_candidate_native(EXP_YAML, 2, values).unwrap();
        let (cfg, spec) = core::scenario::load_experiment_str(EXP_YAML).unwrap();
        let want = core::sweep::run_candidate(
            &cfg,
            &spec,
            &std::collections::BTreeMap::from([("model.warrior.attack".into(), 100.0)]),
        );
        assert_eq!(v, serde_json::to_value(want).unwrap(), "与 core 直跑一致");
        assert!(v["status"] == "ok");
        // A 3-day window cannot produce d14/d30 → fewer metrics than ALL; every listed one must have n = replicates
        let stats = v["metric_stats"].as_array().unwrap();
        assert!(stats.len() < core::experiment::MetricKey::ALL.len());
        assert!(stats.iter().all(|s| s[1]["n"] == 2));

        // Config-error candidates are reported as-is, never silently dropped (doc ch. 12)
        let bad = sweep_candidate_native(EXP_YAML, 2, r#"{"no.such.path": 1.0}"#).unwrap();
        assert!(bad["status"]["config_error"].as_str().is_some());

        assert!(sweep_candidate_native(EXP_YAML, 0, values).is_err());
        assert!(sweep_candidate_native(EXP_YAML, MAX_REPLICATES + 1, values).is_err());
    }

    #[test]
    fn sweep_recommend_sensitivity_and_interval() {
        let mut results = Vec::new();
        let (cfg, spec) = core::scenario::load_experiment_str(EXP_YAML).unwrap();
        for values in spec.plan(cfg.base_seed).unwrap() {
            results.push(core::sweep::run_candidate(&cfg, &spec, &values));
        }
        let results_json = serde_json::to_string(&results).unwrap();
        let v = sweep_recommend_native(EXP_YAML, &results_json).unwrap();
        let rec = &v["recommendation"];
        assert_eq!(rec["param"], "model.warrior.attack");
        assert_eq!(rec["baseline"], 100.0, "默认 attack 基线");
        // R=2 + a 3-day toy config gives wide CIs → every grid point BORDERLINE,
        // no recommendable interval (ST-AUD-01: degenerate/wide CIs no longer
        // pose as PASS). The interval may be null, but a reason must be given.
        if rec["interval"].is_array() {
            assert!(rec["interval"].as_array().unwrap().len() == 2, "{rec}");
        } else {
            assert!(rec["interval"].is_null(), "{rec}");
        }
        assert!(rec["confidence"].is_string());
        assert!(!rec["reasons"].as_array().unwrap().is_empty());
        assert_eq!(
            v["elasticities"].as_array().unwrap().len(),
            core::experiment::MetricKey::ALL.len()
        );

        // MVP hard rule: recommendation is single-parameter-axis only (same-source rejection as the CLI recommend)
        let two_axis = EXP_YAML.replace(
            "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
            "    model.warrior.attack: {min: 90, max: 110, step: 10}\n    model.warrior.defense: {min: 60, max: 80, step: 10}\n",
        );
        let e = sweep_recommend_native(&two_axis, &results_json).unwrap_err();
        assert!(e.contains("单参数轴"), "{e}");
    }

    // —— Evolutionary optimization + surrogate (doc ch. 12 auto-optimization increment) ——
    // Tiny budget: population 4 × (generations 2 + 1) × replicates 1 ≤ 200.
    const OPT_YAML: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 20, duration: '3d', seed: 42}\n",
        "optimize:\n",
        "  mode: evolutionary\n",
        "  population: 4\n",
        "  generations: 2\n",
        "  elite: 1\n",
        "  mutation_rate: 0.3\n",
        "  mutation_scale: 0.2\n",
        "  replicates: 2\n",
        "  parameters:\n",
        "    model.warrior.attack: {min: 20, max: 200}\n",
        "  targets:\n",
        "    - {metric: churn_rate, min: 0.0, max: 1.0, kind: hard}\n",
        "  objective:\n",
        "    metric: win_rate\n",
        "    direction: maximize\n",
    );

    #[test]
    fn optimize_evolutionary_shape_and_budget() {
        let v = optimize_native(OPT_YAML).unwrap();
        assert_eq!(v["spec"]["mode"], "evolutionary");
        // Evaluation accounting: population + generations × (population − elite)
        // = 4 + 2×3 = 10 candidates; total_sims = evaluated × replicates (2) = 20.
        assert_eq!(v["evaluated"], 10);
        assert_eq!(v["total_sims"], 20);
        assert_eq!(v["all"].as_array().unwrap().len(), 10);
        // Per-generation stats: initial population + one entry per generation (generations + 1 = 3 total)
        assert_eq!(v["history"].as_array().unwrap().len(), 3);
        assert!(v["best"]["values"].is_object());
        assert!(v["best_fitness"]["hard_pass"].is_u64());
        // evolutionary mode produces no front (front0 always empty), mutually exclusive with pareto mode
        assert!(v["front0"].as_array().unwrap().is_empty());

        // Over-budget rejection: population × (generations+1) × replicates far exceeds the web budget
        let big = OPT_YAML.replace(
            "  population: 4\n  generations: 2\n",
            "  population: 200\n  generations: 10\n",
        );
        let e = optimize_native(&big).unwrap_err();
        assert!(e.contains("Web 预算"), "{e}");

        // Mutually exclusive with sweep: the two experiment forms cannot share a file
        let dual = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 20, duration: '3d', seed: 42}\n",
            "sweep:\n  replicates: 2\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n  targets:\n    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n",
            "optimize:\n  mode: evolutionary\n  population: 4\n  generations: 2\n  replicates: 2\n",
        );
        assert!(
            optimize_native(dual).is_err(),
            "sweep 与 optimize 同文件必须拒绝"
        );

        // A sweep experiment file fed to optimize: the kernel rejects it faithfully by the exclusivity rule (never silently runs it as an optimization)
        let e = optimize_native(EXP_YAML).unwrap_err();
        assert!(e.contains("不能同时含"), "{e}");
        // A pure scenario file (no sweep, no optimize section): names the missing optimize section
        let e = optimize_native(YAML).unwrap_err();
        assert!(e.contains("缺少 optimize 节"), "{e}");
    }

    #[test]
    fn optimize_pareto_front_distinct_from_best() {
        let yaml = OPT_YAML.replace("mode: evolutionary", "mode: pareto");
        let yaml = yaml.replace(
            "  objective:\n    metric: win_rate\n    direction: maximize\n",
            "  objectives:\n    - {metric: win_rate, direction: maximize}\n    - {metric: gold_per_player, direction: minimize}\n",
        );
        let v = optimize_native(&yaml).unwrap();
        assert_eq!(v["spec"]["mode"], "pareto");
        let front = v["front0"].as_array().unwrap();
        assert!(!front.is_empty(), "pareto 模式前沿 0 非空");
        // Front members must produce both objectives (otherwise they never enter the comparison)
        for point in front {
            let stats = point["metric_stats"].as_array().unwrap();
            let names: Vec<&str> = stats.iter().map(|s| s[0].as_str().unwrap()).collect();
            assert!(
                names.contains(&"win_rate") && names.contains(&"gold_per_player"),
                "{names:?}"
            );
        }
        // best = the largest-crowding-distance member of front 0 (the representative point); it must lie on the front
        assert!(v["best"].is_object());
    }

    #[test]
    fn surrogate_train_and_predict_report_tree_disagreement_not_ci() {
        // Training set = real sweep artifacts (the surrogate only reads sweep output, zero extra simulations)
        let (cfg, spec) = core::scenario::load_experiment_str(EXP_YAML).unwrap();
        let results: Vec<_> = spec
            .plan(cfg.base_seed)
            .unwrap()
            .iter()
            .map(|values| core::sweep::run_candidate(&cfg, &spec, values))
            .collect();
        let results_json = serde_json::to_string(&results).unwrap();

        let v = surrogate_train_native(&results_json, "win_rate", 20, 6, 2, 7).unwrap();
        assert_eq!(v["metric"], "win_rate");
        assert_eq!(v["features"][0], "model.warrior.attack");
        assert_eq!(v["trained"], 3, "3 个可行候选全入训练");
        assert_eq!(v["excluded"], 0);
        assert!(v["importance"].as_array().unwrap().len() == 1);
        assert!(v["spec"]["trees"] == 20 && v["spec"]["seed"] == 7);
        assert!(v["model"]["forest"].as_array().unwrap().len() == 20);

        let model_json = serde_json::to_string(&v["model"]).unwrap();
        let p =
            surrogate_predict_native(&model_json, r#"{"model.warrior.attack": 100.0}"#).unwrap();
        let mean = p["mean"].as_f64().unwrap();
        let lo = p["spread_min"].as_f64().unwrap();
        let hi = p["spread_max"].as_f64().unwrap();
        assert!(
            lo <= mean && mean <= hi,
            "树间分歧包络必须包住均值:{lo} {mean} {hi}"
        );
        assert_eq!(p["trees"], 20);
        assert_eq!(p["metric"], "win_rate");
        // Hard rule: surrogate predictions must not carry confidence-interval-semantic fields (downstream would draw confidence bands from them)
        let text = serde_json::to_string(&p).unwrap();
        for bad in ["\"ci", "ci95", "confidence", "interval", "band"] {
            assert!(!text.contains(bad), "树间分歧不得标成置信区间:{text}");
        }

        // Missing feature: kernel errors out, never silently fills 0
        let e = surrogate_predict_native(&model_json, "{}").unwrap_err();
        assert!(e.contains("缺少特征"), "{e}");
        // Unknown metric / invalid hyperparameters / empty training set: faithfully returned through the config- and param-error channels
        assert!(
            surrogate_train_native(&results_json, "not_a_metric", 20, 6, 2, 7)
                .unwrap_err()
                .contains("未知指标")
        );
        assert!(surrogate_train_native(&results_json, "win_rate", 0, 6, 2, 7).is_err());
        let empty = serde_json::to_string(&Vec::<core::sweep::CandidateResult>::new()).unwrap();
        assert!(surrogate_train_native(&empty, "win_rate", 20, 6, 2, 7).is_err());

        // Config-error candidates stay out of training; the exclusion accounting is returned as-is
        let with_bad = {
            let mut rows = results.clone();
            rows.push(core::sweep::CandidateResult {
                values: std::collections::BTreeMap::from([("model.warrior.attack".into(), 1.0)]),
                status: core::sweep::CandidateStatus::ConfigError("测试配置错误".into()),
                metric_stats: Vec::new(),
                target_outcomes: Vec::new(),
            });
            serde_json::to_string(&rows).unwrap()
        };
        let v2 = surrogate_train_native(&with_bad, "win_rate", 20, 6, 2, 7).unwrap();
        assert_eq!(v2["trained"], 3);
        assert_eq!(v2["excluded"], 1, "配置错误候选被内核过滤并计入排除账");
    }

    // —— Per-day cross-replicate aggregation (native bridge, P2 kernel export surface) ——

    /// Dual error channels: results JSON parse failure takes the param error;
    /// replicates < 2 takes config error (a single run must not get a
    /// confidence band; kernel text passed through verbatim).
    #[test]
    fn daily_aggregate_rejects_bad_json_and_single_replicate() {
        let e = daily_aggregate_native("not-json").unwrap_err();
        assert!(
            e.starts_with("参数错误") && e.contains("逐日聚合结果解析失败"),
            "{e}"
        );
        let one = run_simulation_native(YAML, 1).unwrap();
        let e = daily_aggregate_native(&one["results"].to_string()).unwrap_err();
        assert!(
            e.starts_with("配置错误") && e.contains("至少需要 2 份"),
            "{e}"
        );
    }

    /// Bridge output matches the kernel's direct output value for value (pure
    /// forwarding discipline, same source as run_matches_core_values);
    /// shape hard rule: day 1 inflation is absent as a whole key (absent ≠ 0),
    /// n = replicates.
    #[test]
    fn daily_aggregate_matches_core_and_day0_has_no_inflation() {
        let sim = run_simulation_native(YAML, 3).unwrap();
        let results_json = sim["results"].to_string();
        let parsed: Vec<core::metrics::RunMetrics> = serde_json::from_str(&results_json).unwrap();
        let want =
            serde_json::to_value(core::experiment::daily_aggregate_metrics(&parsed).unwrap())
                .unwrap();
        let got = daily_aggregate_native(&results_json).unwrap();
        assert_eq!(got, want, "桥输出与内核直出逐值一致");
        let first = &got["day_stats"][0];
        assert_eq!(first["day"], 1, "day 索引 1 基");
        assert_eq!(first["active"]["n"], 3);
        assert!(
            first.as_object().unwrap().get("inflation").is_none(),
            "第 1 天 inflation 必须整键缺席:{first}"
        );
        assert!(
            got["trim_warning"].as_str().unwrap().is_empty(),
            "等长日集无裁剪警告"
        );
    }

    /// Day-set intersection: a replicate missing its final day → trim to the
    /// common days; days outside the intersection go into trimmed_days +
    /// trim_warning as-is, never silently padded (bridge passthrough of the
    /// kernel contract).
    #[test]
    fn daily_aggregate_trims_to_common_days_with_warning() {
        let sim = run_simulation_native(YAML, 3).unwrap();
        let mut rows = sim["results"].as_array().unwrap().clone();
        rows[0]["day_stats"].as_array_mut().unwrap().pop();
        let out = daily_aggregate_native(&serde_json::Value::Array(rows).to_string()).unwrap();
        let days: Vec<u64> = out["day_stats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["day"].as_u64().unwrap())
            .collect();
        assert_eq!(days, vec![1, 2], "公共天数取交");
        assert_eq!(
            out["trimmed_days"],
            serde_json::json!([3]),
            "交外天数如实列出"
        );
        let warn = out["trim_warning"].as_str().unwrap();
        assert!(warn.contains("取交") && warn.contains("3"), "{warn}");
    }

    // —— KPI domain guard branches (native error channels) ——

    /// Load arm of the availability entry: invalid YAML takes the config-error
    /// channel, same prefix as validate_config (the frontend's
    /// classifyWasmError depends on this channel convention).
    #[test]
    fn kpi_availability_load_error_uses_config_channel() {
        let e = kpi_availability_native("schema_version: '1'\nscenario: {population: -5}\n")
            .unwrap_err();
        assert!(e.starts_with("配置错误"), "{e}");
    }

    /// Parse arm of the eval entry: invalid results JSON takes the param-error
    /// channel, naming the per-replicate parse failure (shares the same native
    /// body as kpi_eval's JsValue wrapper).
    #[test]
    fn kpi_eval_rejects_bad_results_json_as_param_error() {
        let e = kpi_eval_native("win_rate", "not-json").unwrap_err();
        assert!(
            e.starts_with("参数错误") && e.contains("逐 replicate 结果解析失败"),
            "{e}"
        );
    }

    /// Compile arm of the eval entry: unknown variables are rejected at the
    /// kernel's compile_checked, taking the config-error channel and naming
    /// the variable (compiled before eval; unknown names are never silently
    /// treated as 0).
    #[test]
    fn kpi_eval_rejects_unknown_variable_as_config_error() {
        let sim = run_simulation_native(YAML, 2).unwrap();
        let e = kpi_eval_native("win_rates * 2", &sim["results"].to_string()).unwrap_err();
        assert!(e.starts_with("配置错误") && e.contains("win_rates"), "{e}");
    }
}

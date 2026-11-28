//! Web parity acceptance (doc ch. 18 Phase 6): same config, same seed, the
//! wasm binding `run_simulation_native`'s results match the CLI `simulate`
//! report.json value-for-value — browser and CLI are two frontends of one
//! kernel.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// Per-test scratch temp dir (not shared; parallel tests never clobber each
/// other).
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Whether two JSON values are equal: numbers use a relative tolerance
/// (to absorb serde round-trip noise), everything else bit-exact.
fn same(a: &serde_json::Value, b: &serde_json::Value, what: &str) {
    match (a, b) {
        (serde_json::Value::Number(x), serde_json::Value::Number(y)) => {
            let (ax, ay) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            assert!(
                (ax - ay).abs() <= 1e-9 * (1.0 + ax.abs().max(ay.abs())),
                "{what}: {ax} != {ay}"
            );
        }
        _ => assert_eq!(a, b, "{what}"),
    }
}

#[test]
fn web_binding_matches_cli_values() {
    let dir = scratch("st-parity");

    // Use the pokemon case config (non-default values, covering the real
    // dungeon/progression shapes)
    let yaml = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/pokemon.yaml");

    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "simulate",
            yaml,
            "--replicates",
            "2",
            "--out",
            dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let cli: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("report.json")).unwrap()).unwrap();
    let web = sandtable_wasm::run_simulation_native(&fs::read_to_string(yaml).unwrap(), 2).unwrap();

    assert_eq!(cli["results"], web["results"], "results 逐值一致");
    assert_eq!(
        cli["results"][0]["config_hash"], web["config_hash"],
        "config_hash 一致"
    );

    // Doc ch. 09 contract: the days_csv shipped with the binding output and
    // the CLI --out written artifact are byte-identical — the days.csv a
    // browser downloads can be fed straight into sandtable report / query
    // for further analysis
    let cli_days = fs::read_to_string(dir.join("days.csv")).unwrap();
    assert_eq!(
        cli_days,
        web["days_csv"].as_str().unwrap(),
        "days.csv 与 CLI --out 产物逐字节一致"
    );
}

/// A/B end-to-end comparison (WB-10.03): CLI `compare` derives two candidates
/// from one baseline by changing only warrior.attack; on the wasm side, two
/// candidate YAMLs written from the same baseline go through the same kernel
/// chain. config_hash proves both sides really are the two candidates derived
/// from that one baseline; the comparison matches field-for-field (paired
/// diff, confidence interval, effect size, verdict).
#[test]
fn ab_compare_matches_cli_compare() {
    let dir = scratch("st-ab-cli");

    // The baseline has no model section: the CLI overrides attack on the
    // baseline, wasm writes attack into the candidate YAML — the two routes'
    // cfg should be fully equivalent (config_hash is the evidence for this
    // very assertion)
    let base = concat!(
        "schema_version: \"1\"\n",
        "scenario: {population: 400, duration: \"14d\", seed: 42}\n",
    );
    let base_yaml = dir.join("base.yaml");
    fs::write(&base_yaml, base).unwrap();

    // CLI's compare treats only warrior.attack as the changed parameter;
    // power_p50 is the only metric that moves with it (retention/win_rate
    // don't at this level), so it's used for the end-to-end comparison
    let ab_out = dir.join("ab");
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "compare",
            base_yaml.to_str().unwrap(),
            "--attack-a",
            "90",
            "--attack-b",
            "150",
            "--replicates",
            "8",
            "--metric",
            "power_p50",
            "--out",
            ab_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cli: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(ab_out.join("comparison.json")).unwrap()).unwrap();

    const R: u32 = 8;
    let arm_yaml = |attack: i64| format!("{base}model:\n  warrior:\n    attack: {attack}\n");
    let ya = arm_yaml(90);
    let yb = arm_yaml(150);
    let ra = sandtable_wasm::run_simulation_native(&ya, R).unwrap();
    let rb = sandtable_wasm::run_simulation_native(&yb, R).unwrap();

    // Same baseline derives two candidates: hashes match on both sides, and
    // the two candidates are not the same config
    same(&cli["attack_a"], &serde_json::json!(90), "attack_a");
    same(&cli["attack_b"], &serde_json::json!(150), "attack_b");
    assert_eq!(
        ra["config_hash"], cli["hash_a"],
        "base 臂 YAML 与 CLI 派生的 cfg_a 哈希一致"
    );
    assert_eq!(
        rb["config_hash"], cli["hash_b"],
        "cand 臂 YAML 与 CLI 派生的 cfg_b 哈希一致"
    );
    assert_ne!(cli["hash_a"], cli["hash_b"], "两个候选不是同一个配置");

    // The binding returns the Comparison body directly; the CLI nests it
    // under the comparison key of comparison.json
    let wc = &sandtable_wasm::ab_compare_native(
        &ya,
        &yb,
        "power_p50",
        &ra["results"].to_string(),
        &rb["results"].to_string(),
    )
    .unwrap();
    let cc = &cli["comparison"];

    // Both frontends field-for-field equal: metric name/verdict exact,
    // numbers and per-arm stats within tolerance
    for k in ["metric", "verdict"] {
        assert_eq!(wc[k], cc[k], "{k}");
    }
    for k in ["diff_mean", "diff_ci95_lo", "diff_ci95_hi", "effect_size_d"] {
        same(&wc[k], &cc[k], k);
    }
    for arm in ["arm_a", "arm_b"] {
        for k in ["n", "mean", "sd", "ci95_lo", "ci95_hi"] {
            same(&wc[arm][k], &cc[arm][k], &format!("{arm}.{k}"));
        }
    }
    assert_eq!(wc["metric"], "power_p50");
    assert_eq!(wc["arm_a"]["n"], 8);
}

/// A/B paired-statistic comparison (WB-10.03): from one baseline, change
/// model.dungeon.m_defense to derive two candidates; the CLI really runs 12
/// replicates each. Three-way equality — the CLI's report.json ≡ wasm
/// `run_simulation`'s results ≡ the kernel `compare` fed directly the CLI's
/// own raw per-replicate values; the latter proves `compare_arms` metric
/// extraction loses no values and misorders none.
/// Uses the retention metric (which really moves with dungeon monster
/// defense = how far the player can clear) to cover the paired t interval,
/// not a degenerate point estimate. Note (this working point, not a
/// universal causal): under the full retune, dungeon monster attack/defense
/// both start above the player's initial values, and pick_tier gate ②
/// (incoming=rounds·p_hit_monster·dmg_in, dmg_in includes m_attack) picks a
/// clearable tier by power — yet in practice the per-replicate retention_d7
/// for m_attack 10 vs 120 is bit-identical (retention is dominated by
/// defense/clear-difficulty), so this test perturbs via m_defense for real
/// variance; at a different working point (e.g. weak monsters) m_attack can
/// re-enter the retention driver, so this must not be read as a universal
/// "attack doesn't affect retention" causal claim.
#[test]
fn ab_compare_matches_kernel_on_cli_arms() {
    let dir = scratch("st-ab-retention");
    let base = concat!(
        "schema_version: \"1\"\n",
        "scenario: {population: 400, duration: \"14d\", seed: 42}\n",
    );
    let arm_yaml =
        |m_defense: i64| format!("{base}model:\n  dungeon:\n    m_defense: {m_defense}\n");
    const R: u32 = 12;

    // CLI side: really run both candidate YAMLs once, leaving the raw
    // per-replicate values
    let mut cli = Vec::new();
    for (name, defense) in [("a", 50i64), ("b", 120i64)] {
        let y = arm_yaml(defense);
        let yaml_path = dir.join(format!("arm{name}.yaml"));
        let out_dir = dir.join(format!("arm{name}"));
        fs::write(&yaml_path, &y).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
            .arg("simulate")
            .arg(&yaml_path)
            .arg("--replicates")
            .arg(R.to_string().as_str())
            .arg("--out")
            .arg(&out_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "arm{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let rep: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("report.json")).unwrap())
                .unwrap();
        cli.push((y, rep));
    }

    // wasm side: the same candidate YAMLs run themselves, per-replicate
    // equal to the CLI (including config_hash)
    let (ra_cli, rb_cli) = (&cli[0].1, &cli[1].1);
    let ra_web = sandtable_wasm::run_simulation_native(&cli[0].0, R).unwrap();
    let rb_web = sandtable_wasm::run_simulation_native(&cli[1].0, R).unwrap();
    assert_eq!(
        ra_cli["results"], ra_web["results"],
        "arm_a 逐 replicate 一致"
    );
    assert_eq!(
        rb_cli["results"], rb_web["results"],
        "arm_b 逐 replicate 一致"
    );

    // Three-way equality: the wasm bridge ≡ kernel compare fed the CLI's
    // raw values directly
    let web = sandtable_wasm::ab_compare_native(
        &cli[0].0,
        &cli[1].0,
        "retention_d7",
        &ra_web["results"].to_string(),
        &rb_web["results"].to_string(),
    )
    .unwrap();
    let metric_vals = |rep: &serde_json::Value| {
        rep["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["retention_d7"].as_f64().unwrap())
            .collect::<Vec<_>>()
    };
    let kernel = serde_json::to_value(sandtable_core::experiment::compare(
        "retention_d7",
        &metric_vals(ra_cli),
        &metric_vals(rb_cli),
    ))
    .unwrap();
    for k in ["metric", "verdict"] {
        assert_eq!(web[k], kernel[k], "{k}");
    }
    for k in ["diff_mean", "diff_ci95_lo", "diff_ci95_hi", "effect_size_d"] {
        same(&web[k], &kernel[k], k);
    }
    for arm in ["arm_a", "arm_b"] {
        for k in ["n", "mean", "sd", "ci95_lo", "ci95_hi"] {
            same(&web[arm][k], &kernel[arm][k], &format!("{arm}.{k}"));
        }
    }

    // This really went through the paired t interval, not a degenerate point
    // estimate: interval width > 0 and within-arm variance present
    let lo = web["diff_ci95_lo"].as_f64().unwrap();
    let hi = web["diff_ci95_hi"].as_f64().unwrap();
    let mean = web["diff_mean"].as_f64().unwrap();
    assert!(hi - lo > 1e-12, "配对差 CI 非零宽: {lo} {hi}");
    assert!(
        web["arm_a"]["sd"].as_f64().unwrap() > 0.0,
        "arm_a 有 replicate 波动"
    );
    assert!(
        web["arm_b"]["sd"].as_f64().unwrap() > 0.0,
        "arm_b 有 replicate 波动"
    );
    assert!(
        lo < mean && mean < hi,
        "配对差均值落在自身 CI 内({lo} < {mean} < {hi})"
    );
}

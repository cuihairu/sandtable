//! examples/ case smoke (doc ch. 21): the pokemon external config validates,
//! simulates, and shows a cohort progression gradient (whale > core >
//! casual). Guards against cases silently degrading as the model evolves.

use std::process::Command;

fn bin(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn pokemon_case_validate_simulate_and_tiers() {
    let yaml = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/pokemon.yaml");

    let out = bin(&["validate", yaml]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dir = std::env::temp_dir().join(format!(
        "st-case-pokemon-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    // 30-day horizon (doc ch. 21 baseline): once the leveling loop landed,
    // short windows had the level gradient perturbed by behavior-band share
    // (casual holds the largest grind-band share and actually led within
    // 10 days).
    let out = bin(&[
        "simulate",
        yaml,
        "--players",
        "200",
        "--days",
        "30",
        "--replicates",
        "1",
        "--out",
        dir.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let report = std::fs::read_to_string(dir.join("report.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();
    let lv = |name: &str| -> f64 {
        v["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r["cohort_stats"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| c["cohort"] == name)
                    .expect("三群都在")["mean_level"]
                    .as_f64()
                    .unwrap()
            })
            .sum::<f64>()
            / v["results"].as_array().unwrap().len() as f64
    };
    let (casual, core, whale) = (lv("casual"), lv("core"), lv("whale"));
    assert!(
        whale > core && core > casual,
        "进度应随分群递增:whale {whale} > core {core} > casual {casual}"
    );
    assert!(casual > 1.0, "casual 不该全员卡 1 级:{casual}");
}

/// Balance-level regression (the "Direction draft" at the docs root, §1;
/// patrol deputy-decision plan B): the golden snapshot locks "kernel behavior
/// changes"; this test locks "case balance-level changes" — when case numbers
/// are edited, drift in absolute KPI levels no longer relies on manual review
/// alone.
///
/// Anchored to measured values at 200 players × 30 days × 1 replicate
/// (seeded config, deterministic), tolerance ±10% (decision point 2).
/// **Editing case numbers = an intentional change**: the anchor table here
/// must be updated in sync, and the KPI shift shown in review.
#[test]
fn pokemon_case_kpi_levels_within_band() {
    let yaml = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/pokemon.yaml");
    let dir = std::env::temp_dir().join(format!(
        "st-case-kpi-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let out = bin(&[
        "simulate",
        yaml,
        "--players",
        "200",
        "--days",
        "30",
        "--replicates",
        "1",
        "--out",
        dir.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let report = std::fs::read_to_string(dir.join("report.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();
    let r = &v["results"][0];

    let band = |name: &str, anchor: f64, actual: f64| {
        assert!(
            (0.9 * anchor..=1.1 * anchor).contains(&actual),
            "{name} = {actual:.4} 越出锚值 {anchor:.4} ±10% 区间 [{:.4}, {:.4}]\
             (案例数值或模型平衡面变了:有意变更请更新锚值,否则排查回归)",
            0.9 * anchor,
            1.1 * anchor
        );
    };

    // Anchors (measured 2026-10-15, same horizon as the doc ch. 21 baseline):
    // churn casual 10/121=0.0826, core 5/58=0.0862, whale 2/21=0.0952,
    // total 0.085
    let cohort = |name: &str| -> serde_json::Value {
        r["cohort_stats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["cohort"] == name)
            .expect("三群都在")
            .clone()
    };
    for (name, churned, count) in [("casual", 10, 121), ("core", 5, 58), ("whale", 2, 21)] {
        let c = cohort(name);
        let actual = c["churned"].as_f64().unwrap() / c["count"].as_f64().unwrap();
        band(
            &format!("churn_rate[{name}]"),
            churned as f64 / count as f64,
            actual,
        );
    }
    band(
        "churn_rate_total",
        0.085,
        r["churn_rate_total"].as_f64().unwrap(),
    );

    // retention_d7: doc ch. 21 sweep hard-constraint line 0.9 (anchor at the
    // floor rather than a ±10% band — 0.985's ±10% dip would cross the doc's
    // health line)
    let ret7 = r["retention_d7"].as_f64().unwrap();
    assert!(
        ret7 >= 0.9,
        "retention_d7 = {ret7} 跌破 docs 21 硬约束线 0.9(平衡面回归)"
    );

    // win_rate 0.4437: the aggregate horizon includes grind-phase losses;
    // doc ch. 21 explicitly makes no hard constraint, so only the level is
    // anchored here
    band("win_rate", 0.4437, r["win_rate"].as_f64().unwrap());

    // Progression pace (doc ch. 21 anchors 12.7 / 14.5 / 36.7; this horizon
    // measured 12.76/14.79/37.43 at 200×1)
    let level = |name: &str| -> f64 { cohort(name)["mean_level"].as_f64().unwrap() };
    band("mean_level[casual]", 12.76, level("casual"));
    band("mean_level[core]", 14.79, level("core"));
    band("mean_level[whale]", 37.43, level("whale"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// Loot settlement case smoke (doc ch. 24 §3 delivery record): the loot
/// config validates and simulates, settlement actually runs — the KPI
/// `loot_gold_per_player` appears and is positive, and the slice never
/// exceeds total output (slice ⊆ full amount; gacha has no such constraint,
/// hence locked separately). Case numbers match the ch. 24 §3 example
/// verbatim.
#[test]
fn loot_case_settlement_wired() {
    let yaml = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/loot-settlement.yaml"
    );

    let out = bin(&["validate", yaml]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dir = std::env::temp_dir().join(format!(
        "st-case-loot-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let out = bin(&[
        "simulate",
        yaml,
        "--players",
        "200",
        "--days",
        "30",
        "--replicates",
        "1",
        "--out",
        dir.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let report = std::fs::read_to_string(dir.join("report.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();
    let r = &v["results"][0];
    let loot = r["loot_gold_per_player"]
        .as_f64()
        .expect("配置 loot 后切片指标应出现(结算已接入)");
    assert!(loot > 0.0, "人均掉落金币应为正:{loot}");
    let players = r["players"].as_f64().unwrap();
    let earned = r["gold_earned_total"].as_f64().unwrap();
    assert!(
        loot * players <= earned,
        "掉落切片 {loot}×{players} 不得超过总产出 {earned}(切片口径)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

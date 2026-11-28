//! `sandtable sweep` end to end (doc ch. 10/12): experiment file → candidate
//! list and summary table written to disk; failed candidates annotated, never
//! silent; config errors exit with code 2.

use std::fs;
use std::process::Command;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-sweep-{tag}-{}-{nanos}", std::process::id()))
}

#[test]
fn sweep_end_to_end_candidates_and_summary() {
    let dir = temp_dir("e2e");
    fs::create_dir_all(&dir).unwrap();
    let exp = dir.join("exp.yaml");
    fs::write(
        &exp,
        r#"schema_version: "1"
scenario: {population: 100, duration: "10d"}
sweep:
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  targets:
    - metric: win_rate
      min: 0.0
      max: 1.0
"#,
    )
    .unwrap();
    let out = dir.join("out");
    let st = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "sweep",
            exp.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());

    let candidates = fs::read_to_string(out.join("candidates.csv")).unwrap();
    assert_eq!(candidates.lines().count(), 4, "表头 + 3 候选:{candidates}");
    assert!(candidates.contains("0,ok,90"));

    let summary = fs::read_to_string(out.join("summary.csv")).unwrap();
    assert_eq!(summary.lines().count(), 4);
    let header = summary.lines().next().unwrap();
    assert!(
        header.starts_with("candidate,status,error,model.warrior.attack,"),
        "{header}"
    );
    assert!(header.ends_with("t1_win_rate"));
    // Every ok candidate has a verdict (CI is wide at 2 replicates;
    // PASS/BORDERLINE are both possible)
    for row in summary.lines().skip(1) {
        let last = row.rsplit(',').next().unwrap();
        assert!(["PASS", "BORDERLINE", "FAIL"].contains(&last), "{row}");
    }

    let j: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out.join("sweep.json")).unwrap()).unwrap();
    assert_eq!(j["counts"]["candidates"], 3);
    assert_eq!(j["counts"]["ok"], 3);
    let v = &j["counts"]["verdicts"];
    let total: i64 = ["pass", "borderline", "fail"]
        .iter()
        .map(|k| v[*k].as_i64().unwrap())
        .sum();
    assert_eq!(total, 3, "判定数应等于候选数:{v}");
    assert_eq!(j["spec"]["replicates"], 2);
}

#[test]
fn sweep_failed_candidates_annotated() {
    let dir = temp_dir("bad-cand");
    fs::create_dir_all(&dir).unwrap();
    let exp = dir.join("bad.yaml");
    // p_hit grid walks out of [0,1]: that candidate is a config error, but
    // the command succeeds overall (errors are data)
    fs::write(
        &exp,
        r#"schema_version: "1"
scenario: {population: 100, duration: "5d"}
sweep:
  replicates: 2
  parameters:
    model.combat.p_hit: {min: 0.8, max: 1.2, step: 0.2}
"#,
    )
    .unwrap();
    let out = dir.join("out");
    let st = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "sweep",
            exp.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success(), "失败候选是数据不是命令失败");

    let summary = fs::read_to_string(out.join("summary.csv")).unwrap();
    let bad_row = summary.lines().nth(3).unwrap();
    assert!(bad_row.contains("config_error"), "{bad_row}");
    assert!(bad_row.contains("命中概率"), "error 列应标注原因:{bad_row}");
}

#[test]
fn sweep_config_error_exit2() {
    let dir = temp_dir("cfg-err");
    fs::create_dir_all(&dir).unwrap();
    let exp = dir.join("no-sweep.yaml");
    fs::write(&exp, "schema_version: \"1\"\nscenario: {population: 100}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "sweep",
            exp.to_str().unwrap(),
            "--out",
            dir.join("o").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("sweep"), "{stderr}");
}

/// WB-10.04 · Grid / Random / LHS sweeps each end to end, checked against
/// four things: the plan (spec's mode/samples/replicates), the parameter
/// combos (Grid exact Cartesian product; Random each dim within [min,max);
/// LHS after sorting each dim, exactly one point per stratum), the actual
/// task count (every candidate carries its full replicate count, total =
/// candidates × replicates), and reproducibility (the same YAML run by two
/// independent processes gives byte-identical candidates/summary and equal
/// sweep.json results/spec — Random/LHS sample streams bind to base_seed,
/// independent of thread count).
#[test]
fn sweep_modes_grid_random_lhs_plan_combos_tasks_reproduce() {
    // Two parameter dims: Grid 3×3=9 candidates; Random/LHS sample via samples
    let exp = |mode: &str, samples: usize| {
        let s = if samples > 0 {
            format!("  samples: {samples}\n")
        } else {
            String::new()
        };
        format!(
            "schema_version: \"1\"\nscenario: {{population: 100, duration: \"5d\"}}\n\
             sweep:\n  mode: {mode}\n{s}  replicates: 2\n  parameters:\n    \
             model.warrior.attack: {{min: 90, max: 110, step: 10}}\n    \
             model.dungeon.m_attack: {{min: 10, max: 30, step: 10}}\n"
        )
    };
    let run_sweep = |exp: &std::path::Path, out: &std::path::Path| {
        let st = Command::new(env!("CARGO_BIN_EXE_sandtable"))
            .args([
                "sweep",
                exp.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
    };

    for (mode, samples, expected) in [
        ("grid", 0usize, 9usize),
        ("random", 5, 5),
        ("latin_hypercube", 6, 6),
    ] {
        let dir = temp_dir(mode);
        fs::create_dir_all(&dir).unwrap();
        let yaml_path = dir.join("exp.yaml");
        fs::write(&yaml_path, exp(mode, samples)).unwrap();
        run_sweep(&yaml_path, &dir.join("run1"));
        run_sweep(&yaml_path, &dir.join("run2"));

        // Reproducibility: two independent processes, plan and per-candidate
        // stats equal (sample stream bound to base_seed)
        let cand1 = fs::read_to_string(dir.join("run1/candidates.csv")).unwrap();
        let cand2 = fs::read_to_string(dir.join("run2/candidates.csv")).unwrap();
        assert_eq!(cand1, cand2, "{mode}: candidates.csv 复现");
        let sum1 = fs::read_to_string(dir.join("run1/summary.csv")).unwrap();
        let sum2 = fs::read_to_string(dir.join("run2/summary.csv")).unwrap();
        assert_eq!(sum1, sum2, "{mode}: summary.csv 复现");
        let j1: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("run1/sweep.json")).unwrap())
                .unwrap();
        let j2: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("run2/sweep.json")).unwrap())
                .unwrap();
        assert_eq!(
            j1["results"], j2["results"],
            "{mode}: sweep.json results 复现"
        );
        assert_eq!(j1["spec"], j2["spec"], "{mode}: sweep.json spec 复现");

        // Plan: mode/samples/replicates exactly as written in the YAML
        assert_eq!(j1["spec"]["mode"], mode);
        assert_eq!(j1["spec"]["replicates"], 2);
        if samples > 0 {
            assert_eq!(j1["spec"]["samples"], samples);
        }

        // Parameter combos: candidates.csv is one row per candidate after the
        // header; parameters is a BTreeMap, so column order follows path
        // alphabetical order, not declaration order — look columns up by
        // header, never assume position
        let header: Vec<&str> = cand1.lines().next().unwrap().split(',').collect();
        let col = |path: &str| header.iter().position(|h| *h == path).unwrap();
        let rows: Vec<&str> = cand1.lines().skip(1).collect();
        assert_eq!(rows.len(), expected, "{mode}: 候选数");
        let cell =
            |r: &str, path: &str| r.split(',').nth(col(path)).unwrap().parse::<f64>().unwrap();
        let attacks: Vec<f64> = rows
            .iter()
            .map(|r| cell(r, "model.warrior.attack"))
            .collect();
        let m_attacks: Vec<f64> = rows
            .iter()
            .map(|r| cell(r, "model.dungeon.m_attack"))
            .collect();
        match mode {
            "grid" => {
                // Full combo set = Cartesian product of both dims' step
                // points (f64 is not orderable; compare after sorting)
                let mut got: Vec<(f64, f64)> = attacks
                    .iter()
                    .zip(m_attacks.iter())
                    .map(|(a, m)| (*a, *m))
                    .collect();
                got.sort_by(|x, y| x.partial_cmp(y).unwrap());
                let mut want: Vec<(f64, f64)> = [90.0, 100.0, 110.0]
                    .iter()
                    .flat_map(|a| [10.0, 20.0, 30.0].iter().map(move |m| (*a, *m)))
                    .collect();
                want.sort_by(|x, y| x.partial_cmp(y).unwrap());
                assert_eq!(got, want, "{mode}: 组合全集 = 笛卡尔积");
                // Expansion order follows parameters' BTreeMap order (path
                // alphabetical): m_attack is the outer loop
                let got_order: Vec<(f64, f64)> = attacks
                    .iter()
                    .zip(m_attacks.iter())
                    .map(|(a, m)| (*a, *m))
                    .collect();
                let mut want_order: Vec<(f64, f64)> = Vec::new();
                for m in [10.0, 20.0, 30.0] {
                    for a in [90.0, 100.0, 110.0] {
                        want_order.push((a, m));
                    }
                }
                assert_eq!(got_order, want_order, "{mode}: 候选展开序");
            }
            "random" => {
                for (i, (a, m)) in attacks.iter().zip(m_attacks).enumerate() {
                    assert!(
                        (90.0..110.0).contains(a) && (10.0..30.0).contains(&m),
                        "{mode}: 候选 {i} 出范围 ({a},{m})"
                    );
                }
            }
            "latin_hypercube" => {
                // After sorting each dim, value i falls in stratum i
                // [min+i·w, min+(i+1)·w)
                let n = expected as f64;
                for (vals, lo, hi) in [
                    (
                        &{
                            let mut v = attacks.clone();
                            v.sort_by(|x, y| x.partial_cmp(y).unwrap());
                            v
                        },
                        90.0,
                        110.0,
                    ),
                    (
                        &{
                            let mut v = m_attacks.clone();
                            v.sort_by(|x, y| x.partial_cmp(y).unwrap());
                            v
                        },
                        10.0,
                        30.0,
                    ),
                ] {
                    let w = (hi - lo) / n;
                    for (i, v) in vals.iter().enumerate() {
                        let slo = lo + i as f64 * w;
                        assert!(
                            *v >= slo && *v < slo + w,
                            "{mode}: 第 {i} 层应落 [{slo},{{}}) 实际 {v}"
                        );
                    }
                }
            }
            _ => unreachable!(),
        }

        // Actual task count: every metric of every ok candidate carries the
        // full 2 replicates
        let results = j1["results"].as_array().unwrap();
        assert_eq!(results.len(), expected);
        let tasks: usize = results
            .iter()
            .map(|r| {
                assert_eq!(r["status"], "ok", "{mode}: 候选全部成功");
                let stats = r["metric_stats"].as_array().unwrap();
                assert!(!stats.is_empty(), "{mode}: 有指标统计");
                let n = stats[0][1]["n"].as_u64().unwrap();
                assert!(
                    stats.iter().all(|s| s[1]["n"].as_u64().unwrap() == n),
                    "{mode}: 同候选各指标 replicate 数一致"
                );
                n as usize
            })
            .sum();
        assert_eq!(
            tasks,
            expected * 2,
            "{mode}: 实际任务数 = 候选数 × replicates"
        );
    }
}

/// ST-AUD-17/19 / I-017/I-019: the desktop path previously had no scale /
/// sim-work gate (only core's caps as backstop), so large population ×
/// duration or large grid × replicates would OOM. Now tightened via the
/// unified sim_work accounting; exceeding exits with code 2 and the error
/// text names the dimension over the limit.
#[test]
fn sweep_enforces_scale_and_work_budgets() {
    let dir = temp_dir("budget");
    fs::create_dir_all(&dir).unwrap();

    // Scale gate: 1,000,000 × 1d = 1,000,000 > 400,000 (rejected via the
    // loader's config::validate; no single dim exceeds MAX_SIM_DIM)
    let exp = dir.join("big-scale.yaml");
    fs::write(
        &exp,
        r#"schema_version: "1"
scenario: {population: 1000000, duration: "1d"}
sweep:
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "sweep",
            exp.to_str().unwrap(),
            "--out",
            dir.join("o1").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("players"), "{stderr}");

    // Total-work gate: large grid × replicates, per-dim scale legal but
    // total sim work over the cap
    let exp = dir.join("big-work.yaml");
    fs::write(
        &exp,
        r#"schema_version: "1"
scenario: {population: 100, duration: "30d"}
sweep:
  replicates: 3000
  parameters:
    model.warrior.attack: {min: 0, max: 300, step: 1}
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "sweep",
            exp.to_str().unwrap(),
            "--out",
            dir.join("o2").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("总仿真工作量"), "{stderr}");

    // Within scale and within the work budget still passes (small grid)
    let exp = dir.join("ok.yaml");
    fs::write(
        &exp,
        r#"schema_version: "1"
scenario: {population: 100, duration: "10d"}
sweep:
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
"#,
    )
    .unwrap();
    let st = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "sweep",
            exp.to_str().unwrap(),
            "--out",
            dir.join("o3").to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
}

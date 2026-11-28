//! `sandtable report` end to end (doc ch. 9/10): persisted artifacts → a
//! single-file HTML with no external resources; no sources errors with exit
//! code 2.

use std::fs;
use std::process::Command;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-report-{tag}-{}-{nanos}", std::process::id()))
}

fn bin(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn report_merges_sources_single_file() {
    let dir = temp_dir("multi");
    fs::create_dir_all(&dir).unwrap();
    let scenario = dir.join("scenario.yaml");
    fs::write(
        &scenario,
        "schema_version: \"1\"\nscenario: {population: 30, duration: \"7d\"}\n",
    )
    .unwrap();
    // 1) Single simulation → report.json + days.csv
    let sim_out = dir.join("sim");
    let st = bin(&[
        "simulate",
        scenario.to_str().unwrap(),
        "--out",
        sim_out.to_str().unwrap(),
    ]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );

    // 2) Sweep → sweep.json
    let exp = dir.join("experiment.yaml");
    fs::write(
        &exp,
        concat!(
            "schema_version: \"1\"\n",
            "scenario: {population: 30, duration: \"7d\"}\n",
            "sweep:\n",
            "  replicates: 2\n",
            "  parameters:\n",
            "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
            "  targets:\n",
            "    - metric: win_rate\n",
            "      min: 0.0\n",
            "      max: 1.0\n",
            "      kind: hard\n",
        ),
    )
    .unwrap();
    let sweep_out = dir.join("sweep-out");
    let st = bin(&[
        "sweep",
        exp.to_str().unwrap(),
        "--out",
        sweep_out.to_str().unwrap(),
    ]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );

    // 3) Recommend → rec.json
    let rec_json = dir.join("rec.json");
    let st = bin(&[
        "recommend",
        exp.to_str().unwrap(),
        sweep_out.to_str().unwrap(),
        "--out",
        rec_json.to_str().unwrap(),
    ]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );

    // 4) Report: merge the three sources
    let html_path = dir.join("report.html");
    let st = bin(&[
        "report",
        sim_out.to_str().unwrap(),
        sweep_out.to_str().unwrap(),
        rec_json.to_str().unwrap(),
        "--out",
        html_path.to_str().unwrap(),
    ]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );

    let html = fs::read_to_string(&html_path).unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"), "单文件 HTML 头");
    // Each section (render whatever is found)
    assert!(html.contains("总览"), "总览板块(原计划 Phase 7:Dashboard)");
    assert!(html.contains("KPI 汇总"), "report.json 板块");
    assert!(
        html.contains("分群画像"),
        "分群画像板块(原计划 Phase 7:Population)"
    );
    assert!(html.contains("casual"), "分群行(三分群键)");
    assert!(
        html.contains("经济流"),
        "经济流板块(原计划 Phase 7:Economy)"
    );
    assert!(html.contains("合计 sink"), "经济流累计汇总");
    assert!(
        html.contains("成长曲线"),
        "成长曲线板块(原计划 Phase 7:Progression)"
    );
    assert!(html.contains("升级次数累计"), "升级累计衍生曲线");
    assert!(
        html.contains("群体分位曲线"),
        "群体分位板块(原计划 Phase 7:Population 分布面)"
    );
    assert!(html.contains("p90"), "分位序列(p50/p90/p99)");
    assert!(html.contains("参数扫描"), "sweep.json 板块");
    assert!(html.contains("敏感性与推荐"), "rec.json 板块");
    assert!(html.contains("按天指标"), "days.csv 板块");
    assert!(html.contains("Confidence"), "推荐块");
    assert!(html.contains("<svg"), "内联 SVG 图");
    assert!(html.contains("PASS"), "约束判定列");
    // Model-boundary note (ruled 2026-10-11): CI and verdicts are valid only
    // inside the model
    assert!(html.contains("模型边界"), "页首模型边界注记");
    assert!(
        html.contains("相对比较与平衡探索"),
        "注记措辞按文档 01 立场"
    );
    // Self-contained: no external resources, placeholders replaced
    assert!(
        !html.contains("http://") && !html.contains("https://"),
        "无外链"
    );
    assert!(
        !html.contains("{body}") && !html.contains("{sources}"),
        "占位符已替换"
    );
}

#[test]
fn report_missing_sources_exit2() {
    let dir = temp_dir("empty");
    fs::create_dir_all(&dir).unwrap();
    let out = bin(&["report", dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "无报告源应退出码 2");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("报告源"), "{stderr}");
}

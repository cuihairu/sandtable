//! Coarse-grained performance guard (docs ch. 19 "performance guard",
//! plan follow-through landed): a full 10,000-player × 30-day run (simulate
//! + export) must stay under the time budget in a debug build. The budget
//!
//! carries tens of times the margin of the measured baseline (2.4s,
//! 2026-10-15) — it only catches order-of-magnitude regressions; shared
//! runner jitter never enters the verdict. Fine-grained criterion benches
//! are not built yet (see that chapter).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// Time budget: about 50x the measured baseline — it catches
/// architecture-level regressions, not fast/slow jitter.
const BUDGET: Duration = Duration::from_secs(120);

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-perf-{tag}-{}-{nanos}", std::process::id()))
}

#[test]
fn full_pipeline_10k_x_30d_within_budget() {
    let dir = temp_dir("smoke");
    fs::create_dir_all(&dir).unwrap();
    let yaml = dir.join("perf.yaml");
    fs::write(
        &yaml,
        r#"schema_version: "1"
scenario: {population: 10000, duration: "30d"}
"#,
    )
    .unwrap();
    let out = dir.join("out");

    let t0 = Instant::now();
    let st = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "simulate",
            yaml.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    let elapsed = t0.elapsed();

    assert!(st.success(), "simulate 失败");
    assert!(
        elapsed < BUDGET,
        "全流程 {:.1}s 超预算 {:.0}s(数量级退化:排查架构级性能回退)",
        elapsed.as_secs_f64(),
        BUDGET.as_secs_f64()
    );

    let _ = fs::remove_dir_all(&dir);
}

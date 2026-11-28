//! Golden snapshots (doc ch. 19): the minimum guarantee of deterministic
//! regression.
//!
//! Rerun with the same config and seed; the full report must be byte-identical.
//! Snapshot files are generated explicitly with
//! `SANDTABLE_WRITE_GOLDEN=1 cargo test -p sandtable-core --test golden`
//! — when model semantics change, the snapshot diff is the most direct
//! change-review material.

use std::path::PathBuf;

use sandtable_core::config::SimConfig;
use sandtable_core::{export, sim};

fn render_golden() -> String {
    let cfg = SimConfig {
        players: 200,
        days: 14,
        base_seed: 2024,
        ..SimConfig::default()
    };
    let m0 = sim::run(&cfg, 0);
    let m1 = sim::run(&cfg, 1);
    format!(
        "# players=200 days=14 seed=2024 replicates=2\n{}{}",
        export::to_json(&m0),
        export::to_json(&m1)
    )
}

#[test]
fn golden_snapshot_byte_identical() {
    let json = render_golden();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/golden_report.json");
    if std::env::var_os("SANDTABLE_WRITE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &json).unwrap();
        println!("已重写快照 {}", path.display());
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "缺少快照文件 {},先运行 SANDTABLE_WRITE_GOLDEN=1 cargo test -p sandtable-core --test golden",
            path.display()
        )
    });
    assert_eq!(json, expected, "输出与黄金快照不一致:模型语义发生了变化");
}

/// Machine verification of recorded values (audit finding 2026-11-04): the
/// 94a7d40 loop-record once mis-recorded the new default snapshot as
/// "win_rate 0.986, casual mean_level 7.04", while the actual snapshot is
/// 0.0649/0.0386 and 3.598/3.585. This test binds the todo.md recorded values
/// to the snapshot; drift on either side goes red — preventing a repeat of
/// "records disagree with the snapshot" masking a default-balance change.
/// That change itself was intentional (config.rs:172-177 comment: "low level
/// cannot win; leveling unlocks each stratum in turn — win_rate follows a
/// rise → plateau → saturation gradient", not a 0/100 bimodal split).
#[test]
fn golden_recorded_balance_values_match_snapshot() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/golden_report.json");
    let raw = std::fs::read_to_string(&path).expect("golden_report.json 应在");
    let json: String = raw.lines().filter(|line| !line.starts_with('#')).collect();
    let values = parse_concatenated_json(&json);
    let wins: Vec<f64> = values
        .iter()
        .map(|o| o["win_rate"].as_f64().expect("win_rate 应为数"))
        .collect();
    let casual_levels: Vec<f64> = values
        .iter()
        .map(|o| {
            o["cohort_stats"]
                .as_array()
                .expect("cohort_stats 应为数组")
                .iter()
                .find(|c| c["cohort"] == "casual")
                .and_then(|c| c["mean_level"].as_f64())
                .expect("casual mean_level 应为数")
        })
        .collect();
    assert_eq!(
        wins,
        vec![0.06489827453000258, 0.03859306301905227],
        "默认 SimConfig 快照 win_rate 应为 0.0649/0.0386(旧记录 0.986 是误记)"
    );
    assert_eq!(
        casual_levels,
        vec![3.5984848484848486, 3.5853658536585367],
        "默认 SimConfig 快照 casual mean_level 应为 3.598/3.585(旧记录 7.04 是误记)"
    );
}

/// Parse adjacently concatenated JSON objects into an array (serde_json
/// streams multiple values).
fn parse_concatenated_json(raw: &str) -> Vec<serde_json::Value> {
    serde_json::Deserializer::from_str(raw)
        .into_iter::<serde_json::Value>()
        .map(Result::unwrap)
        .collect()
}

#![cfg(feature = "duckdb")]

//! `sandtable query` end-to-end (doc ch. 09/10): persisted datasets →
//! after-the-fact SQL exploration; the simulation path never touches a
//! database.

use std::fs;
use std::process::Command;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-query-{tag}-{}-{nanos}", std::process::id()))
}

#[test]
fn query_csv_filter_and_table() {
    let dir = temp_dir("csv");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("summary.csv"),
        "candidate,status,win_rate_mean\n0,ok,0.5\n1,config_error,\n2,ok,0.9\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "query",
            dir.join("summary.csv").to_str().unwrap(),
            "--sql",
            "SELECT candidate, win_rate_mean FROM summary WHERE status = 'ok' ORDER BY candidate",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("0.5") && text.contains("0.9"), "{text}");
    assert!(text.contains("2 行"), "{text}");
    assert!(!text.contains("config_error"), "过滤行不应出现:{text}");
}

#[test]
fn query_output_to_csv() {
    let dir = temp_dir("out-csv");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("summary.csv"),
        "candidate,status,win_rate_mean\n0,ok,0.5\n1,ok,0.9\n",
    )
    .unwrap();
    let dst = dir.join("filtered.csv");
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "query",
            dir.join("summary.csv").to_str().unwrap(),
            "--sql",
            "SELECT candidate, status, win_rate_mean FROM summary WHERE win_rate_mean > 0.6",
            "--out",
            dst.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let csv = fs::read_to_string(&dst).unwrap();
    assert_eq!(csv.lines().count(), 2, "表头 + 1 行:{csv}");
    assert!(
        csv.starts_with("candidate,status,win_rate_mean\n1,ok,0.9"),
        "{csv}"
    );
}

#[test]
fn query_unknown_view_exits_nonzero() {
    let dir = temp_dir("bad-view");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("bad-name.csv"), "a\n1\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "query",
            dir.join("bad-name.csv").to_str().unwrap(),
            "--sql",
            "SELECT * FROM x",
        ])
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("视图名"), "{stderr}");
}

/// A digit-leading stem is equally invalid (is_ident only accepts letters
/// and underscores as the first character) — together with `bad-name`, this
/// covers both invalid classes: a bad first character and bad later
/// characters.
#[test]
fn query_rejects_leading_digit_stem() {
    let dir = temp_dir("digit-stem");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("9days.csv"), "a\n1\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "query",
            dir.join("9days.csv").to_str().unwrap(),
            "--sql",
            "SELECT * FROM whatever",
        ])
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("视图名") && stderr.contains("非法"),
        "{stderr}"
    );
}

/// A legal stem + a path containing a single quote (directory `it's out`):
/// before the path enters the DDL literal, the `'`→`''` doubling must hold,
/// or the SQL is a syntax error; removing the doubling turns this test red.
#[test]
fn query_path_with_quote_still_queries() {
    let dir = temp_dir("quoted");
    let quoted = dir.join("it's out");
    fs::create_dir_all(&quoted).unwrap();
    fs::write(quoted.join("days.csv"), "a\n7\n8\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "query",
            quoted.join("days.csv").to_str().unwrap(),
            "--sql",
            "SELECT count(*) AS n, sum(a) AS s FROM days",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("15") && text.contains("1 行"), "{text}");
}

/// CSV → Parquet → SQL full chain: after simulate --parquet persists the
/// dataset, explore it directly with SQL
/// (doc ch. 09 data flow: Simulation → result dataset → DuckDB).
#[cfg(feature = "parquet")]
#[test]
fn query_parquet_full_chain() {
    let dir = temp_dir("parquet");
    fs::create_dir_all(&dir).unwrap();
    let yaml = dir.join("s.yaml");
    fs::write(
        &yaml,
        "schema_version: \"1\"\nscenario: {population: 100, duration: \"10d\"}\n",
    )
    .unwrap();
    let sim_out = dir.join("sim");
    let st = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "simulate",
            yaml.to_str().unwrap(),
            "--out",
            sim_out.to_str().unwrap(),
            "--parquet",
        ])
        .status()
        .unwrap();
    assert!(st.success());

    let q = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args([
            "query",
            sim_out.join("day_stats.parquet").to_str().unwrap(),
            "--sql",
            "SELECT count(*) AS n FROM day_stats",
        ])
        .output()
        .unwrap();
    assert!(q.status.success(), "{}", String::from_utf8_lossy(&q.stderr));
    let text = String::from_utf8_lossy(&q.stdout);
    assert!(text.contains("10"), "10 天应得 10 行:{text}");
}

//! `sandtable scaffold` end-to-end: four-file set generation, generation
//! self-check, runnable templates, and rejection of invalid names and
//! duplicate directories.

use std::fs;
use std::process::Command;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-scaffold-{tag}-{}-{nanos}", std::process::id()))
}

fn bin(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args(args)
        .output()
        .unwrap()
}

fn must_run(out: std::process::Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn scaffold_packages_four_pieces_and_runs() {
    let dir = temp_dir("four");
    fs::create_dir_all(&dir).unwrap();

    must_run(bin(&["scaffold", "demo", "--out", dir.to_str().unwrap()]));
    let base = dir.join("demo");
    for name in [
        "scenario.yaml",
        "params.csv",
        "experiment.yaml",
        "README.md",
    ] {
        assert!(base.join(name).is_file(), "缺四件套 {name}");
    }

    // The scenario template must pass kernel validation (independent of the
    // generation-time self-check).
    must_run(bin(&[
        "validate",
        base.join("scenario.yaml").to_str().unwrap(),
    ]));

    // The baseline parameter table is non-empty and its first row is a
    // two-column header.
    let params = fs::read_to_string(base.join("params.csv")).unwrap();
    assert!(
        params.starts_with("path,value\n"),
        "基线参数表应为 path,value 表头"
    );

    // The experiment draft must actually run: a 3-candidate single-axis sweep
    // succeeds end to end.
    let sweep_out = dir.join("sweep");
    must_run(bin(&[
        "sweep",
        base.join("experiment.yaml").to_str().unwrap(),
        "--out",
        sweep_out.to_str().unwrap(),
    ]));
    let summary = fs::read_to_string(sweep_out.join("summary.csv")).unwrap();
    assert!(
        summary.contains("model.warrior.attack"),
        "summary 应含扫描轴列"
    );
    assert!(summary.matches("\n").count() >= 4, "3 候选 + 表头");
}

#[test]
fn scaffold_rejects_bad_name() {
    let out = bin(&["scaffold", "../evil"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("非法"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn scaffold_rejects_existing_dir() {
    let dir = temp_dir("dup");
    fs::create_dir_all(dir.join("demo")).unwrap();
    let out = bin(&["scaffold", "demo", "--out", dir.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("不覆盖"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

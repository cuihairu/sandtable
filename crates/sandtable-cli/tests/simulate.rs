//! simulate parameter surface: the replicates lower bound matches the MCP /
//! wasm convention (exit code 2). `--replicates 0` was previously uncaught:
//! an empty Vec made `results[0]` panic out of bounds (2026-11-12 audit
//! remediation batch P1).

use std::process::Command;

#[test]
fn simulate_rejects_zero_replicates() {
    let out = Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args(["simulate", "--replicates", "0"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("replicates 至少为 1"), "{stderr}");
}

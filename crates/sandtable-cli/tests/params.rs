//! `sandtable params` end to end (doc ch. 9/10): flat CSV template export,
//! edit-and-reimport, merged scenario directly simulatable; bad rows
//! annotated per row, exit code 2.

use std::fs;
use std::process::Command;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-params-{tag}-{}-{nanos}", std::process::id()))
}

fn bin(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn params_export_edit_roundtrip() {
    let dir = temp_dir("roundtrip");
    fs::create_dir_all(&dir).unwrap();

    // 1) Export the template (default config)
    let tpl = dir.join("params.csv");
    let out = bin(&["params", "export", "--out", tpl.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let csv = fs::read_to_string(&tpl).unwrap();
    assert!(csv.starts_with("path,value\n"), "表头:{csv}");
    assert!(
        csv.contains("model.warrior.attack,100\n"),
        "含默认攻击力:{csv}"
    );
    assert!(!csv.contains("xp_needed"), "公式槽不进参数表:{csv}");
    assert!(!csv.contains("duration"), "时长不经参数表:{csv}");

    // 2) Edit two rows' values
    let edited = csv
        .replacen("model.warrior.attack,100", "model.warrior.attack,77", 1)
        .replacen("model.combat.p_hit,0.85", "model.combat.p_hit,0.9", 1);
    assert_ne!(edited, csv, "两处替换都应命中");
    fs::write(&tpl, edited).unwrap();

    // 3) Reimport + write the merge to disk
    let merged = dir.join("merged.yaml");
    let out = bin(&[
        "params",
        "import",
        tpl.to_str().unwrap(),
        "--out",
        merged.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    // 58 items with the default config: when loot is unconfigured,
    // rate_mult stays out of the template (apply would conjure a loot
    // section missing on_victory/rewards, rejected at load; 59 = after
    // configuring loot)
    assert!(stdout.contains("58 项"), "{stdout}");
    let imported_hash = stdout
        .split("config_hash = ")
        .nth(1)
        .and_then(|s| s.lines().next())
        .map(|s| s.trim().to_string())
        .unwrap();

    // 4) Merged product: edits landed, validatable, simulatable; hash
    // matches the import report
    let text = fs::read_to_string(&merged).unwrap();
    assert!(text.contains("attack: 77"), "{text}");
    assert!(text.contains("p_hit: 0.9"), "{text}");
    assert!(text.contains("duration: 30d"), "时长随基线:{text}");
    let out = bin(&["validate", merged.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let vstdout = String::from_utf8_lossy(&out.stdout);
    let validated_hash = vstdout
        .split("config_hash = ")
        .nth(1)
        .map(|s| s.trim().to_string());
    assert_eq!(
        Some(imported_hash.as_str()),
        validated_hash.as_deref(),
        "hash 应一致"
    );
    let out = bin(&[
        "simulate",
        merged.to_str().unwrap(),
        "--players",
        "50",
        "--days",
        "3",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn params_roundtrip_keeps_damage_model() {
    // ratio-contract baseline: the reimported merged product must keep
    // damage_model, or the contract guard refuses to load it, contradicting
    // the "merged product is directly simulatable" promise (ratio_k is
    // written through the numeric channel while the contract is lost)
    let dir = temp_dir("ratio");
    fs::create_dir_all(&dir).unwrap();
    let base = dir.join("ratio.yaml");
    fs::write(
        &base,
        concat!(
            "schema_version: \"1\"\n",
            "scenario:\n",
            "  population: 1000\n",
            "  duration: 30d\n",
            "  seed: 7\n",
            "model:\n",
            "  combat:\n",
            "    damage_model: ratio\n",
            "    ratio_k: 260\n",
        ),
    )
    .unwrap();

    let csv = dir.join("params.csv");
    let out = bin(&[
        "params",
        "export",
        base.to_str().unwrap(),
        "--out",
        csv.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let merged = dir.join("merged.yaml");
    let out = bin(&[
        "params",
        "import",
        csv.to_str().unwrap(),
        base.to_str().unwrap(),
        "--out",
        merged.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let text = fs::read_to_string(&merged).unwrap();
    assert!(
        text.contains("damage_model: ratio"),
        "枚举槽必须随基线写出:{text}"
    );
    let out = bin(&["validate", merged.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn params_import_bad_rows_annotated_exit2() {
    let dir = temp_dir("bad");
    fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.csv");
    fs::write(
        &bad,
        concat!(
            "path,value\n",
            "model.warrior.atcak,5\n", // unknown path (should carry a suggestion)
            "model.combat.p_hit,abc\n", // not a number
            "model.warrior.attack,7\n", // valid row
            "model.warrior.attack,8\n", // duplicate
            "model.dungeon.tiers,-1\n", // out of range
        ),
    )
    .unwrap();
    let out = bin(&["params", "import", bad.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    // All bad rows are reported, never silently skipped
    assert!(stderr.contains("4 处错误"), "{stderr}");
    assert!(stderr.contains("你是否想写"), "未知路径带建议:{stderr}");
    assert!(stderr.contains("不是数值"), "{stderr}");
    assert!(stderr.contains("重复"), "{stderr}");
    assert!(stderr.contains("不能为负"), "{stderr}");
}

#[test]
fn params_import_bad_header_exit2() {
    let dir = temp_dir("header");
    fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.csv");
    fs::write(&bad, "param,val\nmodel.warrior.attack,5\n").unwrap();
    let out = bin(&["params", "import", bad.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("path,value"), "{stderr}");
}

#[test]
fn params_import_skips_comments_and_blank() {
    let dir = temp_dir("comments");
    fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("params.csv");
    fs::write(
        &csv,
        concat!(
            "path,value\n",
            "\n",
            "# 策划备注:提高攻击\n",
            "model.warrior.attack,66\n",
        ),
    )
    .unwrap();
    let out = bin(&["params", "import", csv.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("已导入 1 项"), "{stdout}");
}

#[test]
fn params_roundtrip_keeps_loot_settlement() {
    // Baseline with loot configured: rate_mult enters the template
    // (56+1=57) and the merged product keeps the settlement section
    let dir = temp_dir("loot");
    fs::create_dir_all(&dir).unwrap();
    let base = dir.join("loot.yaml");
    fs::write(
        &base,
        concat!(
            "schema_version: \"1\"\n",
            "scenario:\n",
            "  population: 100\n",
            "  duration: 30d\n",
            "  seed: 7\n",
            "model:\n",
            "  loot:\n",
            "    rate_mult: 1.5\n",
            "    on_victory: chest\n",
            "    tables:\n",
            "      chest:\n",
            "        weights:\n",
            "          drop: 1.0\n",
            "    rewards:\n",
            "      drop: { gold: 10, xp: 0 }\n",
        ),
    )
    .unwrap();

    let csv = dir.join("params.csv");
    let out = bin(&[
        "params",
        "export",
        base.to_str().unwrap(),
        "--out",
        csv.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let csv_text = fs::read_to_string(&csv).unwrap();
    assert!(
        csv_text.contains("model.loot.rate_mult,1.5\n"),
        "loot 已配置时 rate_mult 进模板:{csv_text}"
    );

    let merged = dir.join("merged.yaml");
    let out = bin(&[
        "params",
        "import",
        csv.to_str().unwrap(),
        base.to_str().unwrap(),
        "--out",
        merged.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("59 项"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let text = fs::read_to_string(&merged).unwrap();
    assert!(text.contains("on_victory: chest"), "结算节随基线:{text}");
    assert!(text.contains("rewards:"), "{text}");
    assert!(text.contains("rate_mult: 1.5"), "{text}");
    let out = bin(&["validate", merged.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

//! `sandtable project` end to end (doc ch. 9/10): pack / check / unpack
//! round-trip, determinism (two packs of the same dir are byte-identical),
//! import validates everything up front (hash mismatch, entries outside the
//! manifest, path discipline, schema_version, directory conventions each
//! rejected, exit code 2).

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("st-project-{tag}-{}-{nanos}", std::process::id()))
}

fn bin(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sandtable"))
        .args(args)
        .output()
        .unwrap()
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

const SCENARIO: &str =
    "schema_version: '1'\nscenario:\n  population: 500\n  duration: 3d\n  seed: 7\n";
const EXPERIMENT: &str = "schema_version: '1'\nscenario:\n  population: 500\n  duration: 3d\n  seed: 7\nsweep:\n  replicates: 2\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n  targets:\n    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n";

/// Build a convention-conforming project dir: 1 scenario + 1 experiment + 1 result.
fn fixture(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("scenarios")).unwrap();
    fs::create_dir_all(dir.join("experiments")).unwrap();
    fs::create_dir_all(dir.join("results")).unwrap();
    fs::write(dir.join("scenarios/base.yaml"), SCENARIO).unwrap();
    fs::write(dir.join("experiments/sw.yaml"), EXPERIMENT).unwrap();
    fs::write(dir.join("results/days.csv"), "day,win_rate\n1,0.99\n").unwrap();
}

/// Hand-build an archive (for tamper tests): bypass the packer, write zip
/// entries directly.
fn hand_zip(dst: &std::path::Path, entries: &[(&str, String)]) {
    let f = fs::File::create(dst).unwrap();
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in entries {
        zw.start_file(*name, opts).unwrap();
        zw.write_all(body.as_bytes()).unwrap();
    }
    zw.finish().unwrap();
}

#[test]
fn project_pack_unpack_roundtrip_deterministic() {
    let dir = temp_dir("roundtrip");
    let proj = dir.join("myproj");
    fixture(&proj);

    // 1) Pack + check
    let arc = dir.join("myproj.sandtable");
    let out = bin(&[
        "project",
        "pack",
        proj.to_str().unwrap(),
        "--out",
        arc.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("归档有效"));

    // 2) Determinism: two packs of the same dir are byte-identical
    let arc2 = dir.join("again.sandtable");
    let out = bin(&[
        "project",
        "pack",
        proj.to_str().unwrap(),
        "--out",
        arc2.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        fs::read(&arc).unwrap(),
        fs::read(&arc2).unwrap(),
        "同内容打包须字节一致"
    );

    // 3) Unpack: files byte-identical
    let restored = dir.join("restored");
    let out = bin(&[
        "project",
        "unpack",
        arc.to_str().unwrap(),
        "--out",
        restored.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        fs::read(restored.join("scenarios/base.yaml")).unwrap(),
        SCENARIO.as_bytes()
    );
    assert_eq!(
        fs::read(restored.join("experiments/sw.yaml")).unwrap(),
        EXPERIMENT.as_bytes()
    );

    // 4) Unpacked output is plain config, directly simulatable (Project adds
    // no simulation semantics)
    let out = bin(&[
        "simulate",
        restored.join("scenarios/base.yaml").to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));

    // 5) Unpacking into a non-empty dir is rejected (never overwrites
    // existing files)
    let out = bin(&[
        "project",
        "unpack",
        arc.to_str().unwrap(),
        "--out",
        restored.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("非空"));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn project_rejects_tampered_hash_and_extra_files() {
    let dir = temp_dir("tamper");
    fs::create_dir_all(&dir).unwrap();

    // 1) Hash mismatch: manifest carries an all-zero hash
    let bad_hash = format!(
        "{{\"schema_version\":\"1\",\"name\":\"bad\",\"entries\":[{{\"path\":\"scenarios/base.yaml\",\"kind\":\"scenario\",\"sha256\":\"{}\"}}]}}\n",
        "0".repeat(64)
    );
    let arc = dir.join("badhash.sandtable");
    hand_zip(
        &arc,
        &[
            ("manifest.json", bad_hash),
            ("scenarios/base.yaml", SCENARIO.into()),
        ],
    );
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("sha256 不匹配"), "{}", stderr(&out));

    // 2) Archive holds entries the manifest doesn't declare (one extra item
    // is an error)
    let mf = r#"{"schema_version":"1","name":"extra","entries":[{"path":"scenarios/base.yaml","kind":"scenario","sha256":"0"}]}"#.to_string();
    let arc = dir.join("extra.sandtable");
    hand_zip(
        &arc,
        &[
            ("manifest.json", mf),
            ("scenarios/base.yaml", SCENARIO.into()),
            ("results/x.bin", "\u{1}\u{2}\u{3}".into()),
        ],
    );
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("清单未声明"), "{}", stderr(&out));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn project_rejects_bad_paths_and_schema() {
    let dir = temp_dir("paths");
    fs::create_dir_all(&dir).unwrap();

    // 1) Path escape ..: path discipline is rejected first (before hash
    // checking)
    let mf = r#"{"schema_version":"1","name":"evil","entries":[{"path":"../evil.yaml","kind":"scenario","sha256":"0"}]}"#.to_string();
    let arc = dir.join("evil.sandtable");
    hand_zip(
        &arc,
        &[("manifest.json", mf), ("base.yaml", SCENARIO.into())],
    );
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("路径"), "{}", stderr(&out));

    // 2) Unsupported schema_version
    let mf = r#"{"schema_version":"2","name":"fut","entries":[]}"#.to_string();
    let arc = dir.join("fut.sandtable");
    hand_zip(&arc, &[("manifest.json", mf)]);
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("schema_version"), "{}", stderr(&out));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn project_rejects_directory_input() {
    let dir = temp_dir("convention");
    fs::create_dir_all(&dir).unwrap();

    // 1) Only results, no config at all: at least one scenario / experiment
    let proj = dir.join("empty");
    fs::create_dir_all(proj.join("results")).unwrap();
    fs::write(proj.join("results/days.csv"), "day\n").unwrap();
    let out = bin(&["project", "pack", proj.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("scenario 或 experiment"),
        "{}",
        stderr(&out)
    );

    // 2) Off-convention file at the project root: never silently dropped
    let proj = dir.join("stray");
    fixture(&proj);
    fs::write(proj.join("notes.txt"), "TODO").unwrap();
    let out = bin(&["project", "pack", proj.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("notes.txt"), "{}", stderr(&out));

    fs::remove_dir_all(&dir).unwrap();
}

/// I-027 · zip bomb guards: per-entry decompression cap, manifest length
/// cap, entry-count cap, total-byte cap — each triggered with a hand-built
/// archive.
#[test]
fn project_rejects_zip_bomb_and_resource_abuse() {
    let dir = temp_dir("bomb");
    fs::create_dir_all(&dir).unwrap();
    let opts = || {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
    };

    // 1) Single-entry bomb: 65 MiB of 'a' compresses to ~65 KB, decompresses
    //    past the per-entry cap and is rejected (small compressed size + huge
    //    uncompressed size is exactly the zip bomb shape)
    let mf = r#"{"schema_version":"1","name":"bomb","entries":[{"path":"results/big.bin","kind":"result","sha256":"0"}]}"#;
    let arc = dir.join("bomb.sandtable");
    {
        let f = fs::File::create(&arc).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("manifest.json", opts()).unwrap();
        zw.write_all(mf.as_bytes()).unwrap();
        zw.start_file("results/big.bin", opts()).unwrap();
        let chunk = vec![b'a'; 1024 * 1024];
        for _ in 0..65 {
            zw.write_all(&chunk).unwrap();
        }
        zw.finish().unwrap();
    }
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("超上限"), "{}", stderr(&out));

    // 2) Total bytes over cap: three entries of 45 MiB each (individually
    // legal), 135 MiB total over the 128 MiB cap
    let mf = r#"{"schema_version":"1","name":"total","entries":[
        {"path":"results/a.bin","kind":"result","sha256":"0"},
        {"path":"results/b.bin","kind":"result","sha256":"0"},
        {"path":"results/c.bin","kind":"result","sha256":"0"}]}"#;
    let arc = dir.join("total.sandtable");
    {
        let f = fs::File::create(&arc).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("manifest.json", opts()).unwrap();
        zw.write_all(mf.as_bytes()).unwrap();
        let chunk = vec![b'a'; 1024 * 1024];
        for name in ["results/a.bin", "results/b.bin", "results/c.bin"] {
            zw.start_file(name, opts()).unwrap();
            for _ in 0..45 {
                zw.write_all(&chunk).unwrap();
            }
        }
        zw.finish().unwrap();
    }
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("超上限"), "{}", stderr(&out));

    // 3) Overlong manifest: 1 MiB cap, rejected at read time (never reaches
    // JSON parsing)
    let big_name = "x".repeat(2 * 1024 * 1024);
    let mf = format!(r#"{{"schema_version":"1","name":"{big_name}","entries":[]}}"#);
    let arc = dir.join("bigmf.sandtable");
    hand_zip(&arc, &[("manifest.json", mf)]);
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("超上限"), "{}", stderr(&out));

    // 4) Entry count over cap: 4098 entries (> cap 4096 + manifest),
    // rejected before building names
    let arc = dir.join("many.sandtable");
    let entries: Vec<(String, String)> = (0..4098)
        .map(|i| (format!("scenarios/x{i}.yaml"), SCENARIO.into()))
        .collect();
    let refs: Vec<(&str, String)> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    hand_zip(&arc, &refs);
    let out = bin(&["project", "check", arc.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("条目数"), "{}", stderr(&out));

    fs::remove_dir_all(&dir).unwrap();
}

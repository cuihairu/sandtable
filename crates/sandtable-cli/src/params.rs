//! Parameter table import/export (doc ch. 9/10): flat CSV (path,value) ↔
//! registry numeric parameters.
//!
//! Discipline:
//! - Only registry numeric parameters are covered (integers / floats / cohort
//!   weights); formula slots and durations do not go through the parameter
//!   table;
//! - Import applies and validates row by row: unknown paths get suggestions,
//!   invalid / out-of-range / duplicate values are flagged per row, never
//!   silently skipped — all bad rows are reported before failing, so the
//!   designer fixes everything in one pass.

use std::collections::BTreeSet;

use anyhow::bail;
use core::config::SimConfig;
use sandtable_core as core;
use serde_json::{json, Map, Value};

/// Numeric parameter rows: (registry path, current value), in registry
/// order.
///
/// `model.loot.*` is not exported when loot is unconfigured: apply would
/// conjure a loot section missing on_victory/rewards, which is rejected at
/// load (same guard as merged_yaml).
pub fn rows(cfg: &SimConfig) -> Vec<(&'static str, f64)> {
    core::registry::all()
        .filter(|s| !(s.path.starts_with("model.loot.") && cfg.loot.is_none()))
        .filter_map(|s| {
            core::registry::read_numeric(cfg, s.path)
                .ok()
                .map(|v| (s.path, v))
        })
        .collect()
}

/// Numeric display: integer values without a decimal point — stable column
/// width, Excel-friendly.
fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Export template: `path,value` header + all numeric parameter rows.
pub fn export_csv(cfg: &SimConfig) -> String {
    let mut out = String::from("path,value\n");
    for (path, v) in rows(cfg) {
        out.push_str(&format!("{path},{}\n", fmt_num(v)));
    }
    out
}

/// Import result: the overridden config and the count of applied rows.
pub struct Imported {
    pub applied: usize,
    pub config: SimConfig,
}

/// Import a parameter table: apply row by row onto the baseline config;
/// all bad rows are collected before failing.
pub fn import_csv(csv: &str, mut cfg: SimConfig) -> anyhow::Result<Imported> {
    let mut lines = csv.lines();
    let header = lines.next().unwrap_or("");
    if header.trim() != "path,value" {
        bail!("表头应为 path,value(得到 {header:?})");
    }
    let mut seen = BTreeSet::new();
    let mut errors: Vec<String> = Vec::new();
    let mut applied = 0usize;
    for (idx, line) in lines.enumerate() {
        let lineno = idx + 2;
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some((path, val)) = t.split_once(',') else {
            errors.push(format!("第 {lineno} 行:应为 path,value 两列"));
            continue;
        };
        let path = path.trim();
        if !seen.insert(path.to_string()) {
            errors.push(format!("第 {lineno} 行:路径 {path} 重复"));
            continue;
        }
        let Ok(v) = val.trim().parse::<f64>() else {
            errors.push(format!(
                "第 {lineno} 行:{path} 的值 {:?} 不是数值",
                val.trim()
            ));
            continue;
        };
        if let Err(e) = core::registry::apply_numeric(&mut cfg, path, v) {
            // Edit-distance suggestions for unknown paths come from
            // apply_numeric itself
            errors.push(format!("第 {lineno} 行:{e}"));
            continue;
        }
        applied += 1;
    }
    if !errors.is_empty() {
        bail!("参数表有 {} 处错误:\n{}", errors.len(), errors.join("\n"));
    }
    core::config::validate(&cfg)?;
    Ok(Imported {
        applied,
        config: cfg,
    })
}

/// Persist the merged result as scenario YAML: the scenario section
/// (population / duration / seed / population_mix) + the model section's
/// full numeric parameters. Formula slots keep defaults (see docs 10).
pub fn merged_yaml(cfg: &SimConfig) -> String {
    let mut scenario = Map::new();
    scenario.insert("population".into(), json!(cfg.players));
    scenario.insert("duration".into(), json!(format!("{}d", cfg.days)));
    scenario.insert("seed".into(), json!(cfg.base_seed));
    scenario.insert(
        "population_mix".into(),
        json!({
            "casual": cfg.cohort_weights[0],
            "core": cfg.cohort_weights[1],
            "whale": cfg.cohort_weights[2],
        }),
    );
    let mut model = Map::new();
    for s in core::registry::all() {
        if !s.path.starts_with("model.") {
            continue;
        }
        // Do not emit the training section when unconfigured (read_numeric
        // returns 0 for the default; writing it out would conjure data)
        if s.path.starts_with("model.training.") && cfg.training.is_none() {
            continue;
        }
        // Same for the loot surface (rate_mult defaults to 1.0): writing
        // rate_mult while loot is unconfigured would conjure a loot section
        // missing on_victory/rewards, rejected at load (the training
        // precedent)
        if s.path.starts_with("model.loot.") && cfg.loot.is_none() {
            continue;
        }
        let Ok(v) = core::registry::read_numeric(cfg, s.path) else {
            continue;
        };
        let segs: Vec<&'static str> = s.path["model.".len()..].split('.').collect();
        insert_path(&mut model, &segs, num_value(v));
    }
    // Non-numeric enum slots do not go through the numeric channel, but
    // damage_model is the switch that activates ratio_k's contract: dropping
    // it would make the merged product of a ratio baseline be refused by the
    // contract guard, contradicting "directly simulatable"
    if let Some(m) = cfg.combat.damage_model {
        insert_path(&mut model, &["combat", "damage_model"], json!(m));
    }
    // Same for the loot settlement section: on_victory/tables/rewards are
    // structural; dropping them would silently change baseline semantics
    // (the merged product's simulation would stop dropping loot). The whole
    // section is written out with the baseline (rate_mult shares the value
    // of the numeric channel, so overwriting is harmless)
    if let Some(l) = &cfg.loot {
        let node = serde_json::to_value(l).expect("LootConfig 序列化不失败");
        insert_path(&mut model, &["loot"], node);
    }
    let mut root = Map::new();
    root.insert("schema_version".into(), json!("1"));
    root.insert("scenario".into(), Value::Object(scenario));
    root.insert("model".into(), Value::Object(model));
    serde_yaml_ng::to_string(&Value::Object(root)).expect("YAML 序列化不失败(Map/标量)")
}

fn num_value(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

/// Insert nested by path segments: ["warrior","attack"] → {warrior:
/// {attack: v}}.
fn insert_path(map: &mut Map<String, Value>, segs: &[&'static str], v: Value) {
    let Some((first, rest)) = segs.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.insert((*first).to_string(), v);
        return;
    }
    let entry = map
        .entry((*first).to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(inner) = entry {
        insert_path(inner, rest, v);
    }
}

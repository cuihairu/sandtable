//! YAML tree validation: root keys, section shapes, leaf paths. Type checks
//! go to serde, range checks to validate.
use crate::Error;
use serde_yaml_ng::Value;

use super::access::{key_str, unknown};
use super::spec::lookup;
const SECTIONS: &[&str] = &[
    "scenario",
    "scenario.population_mix",
    "model",
    "model.warrior",
    "model.combat",
    "model.dungeon",
    "model.training",
    "model.behavior",
    "model.behavior.casual",
    "model.behavior.core",
    "model.behavior.whale",
    "model.progression",
    "model.formulas",
    "model.churn",
    "model.loot",
    "model.gacha",
];

/// Legacy paths: only YAML loading is allowed (the serde side maps them by
/// legacy semantics, see [`crate::config::DungeonConfigRaw`]); they do not
/// enter the registry numeric channel (not sweepable / not in the param
/// table).
const LEGACY_PATHS: &[&str] = &["model.dungeon.reward_growth"];

/// Validate the YAML tree: root keys, section shapes, leaf paths. Type
/// checks go to serde, range checks to validate.
pub fn check_tree(root: &Value) -> Result<(), Error> {
    let root_map = root
        .as_mapping()
        .ok_or_else(|| Error::Config("配置根节点必须是映射(yaml 顶层为 key: value 列表)".into()))?;
    for (k, v) in root_map {
        let key = key_str(k)?;
        match key.as_str() {
            "schema_version" => continue,
            "scenario" | "model" => check_section(&key, v)?,
            other => return Err(unknown(other)),
        }
    }
    Ok(())
}

fn check_section(prefix: &str, v: &Value) -> Result<(), Error> {
    let map = v.as_mapping().ok_or_else(|| {
        Error::Config(format!("{prefix}: 应为映射(节下是参数键值),实际为其他类型"))
    })?;
    for (k, sub) in map {
        let key = key_str(k)?;
        let path = format!("{prefix}.{key}");
        if path == "model.stage_rules" {
            // I-034 · dead-config declaration: the kernel does not consume
            // this key (ModelSection has no matching field); here we only
            // allow the sequence shape — the workbench stage-rule editor is
            // an authoring-side artifact that never enters the simulation
            // after being written to YAML. Until the mechanism lands, the
            // loader truthfully declares the status quo here.
            sub.as_sequence()
                .ok_or_else(|| Error::Config(format!("{path}: 应为规则序列")))?;
        } else if SECTIONS.contains(&path.as_str()) {
            check_section(&path, sub)?;
        } else if LEGACY_PATHS.contains(&path.as_str()) {
            // legacy field: loading allowed, not in the numeric channel (see
            // the LEGACY_PATHS comment)
        } else if lookup(&path).is_some() {
            // scalar parameter; type checking goes to serde
        } else {
            return Err(unknown(&path));
        }
    }
    Ok(())
}

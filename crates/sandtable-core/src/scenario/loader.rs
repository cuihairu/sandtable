//! Loading discipline for scenario and experiment YAML (doc ch. 03/07/12):
//! registry tree validation → schema_version → deserialization → semantic
//! validation; the experiment sections (sweep / optimize) are extracted and
//! each spec checks the registry entry by entry, plus a target-availability
//! precheck.

use serde_yaml_ng::Value;

use crate::config::SimConfig;
use crate::optimize::OptimSpec;
use crate::sweep::SweepSpec;
use crate::Error;

use super::experiment::{OptimSection, SweepSection};
use super::file::ScenarioFile;

/// Parse YAML scenario text into the internal config (compiled Model).
pub fn load_str(yaml: &str) -> Result<SimConfig, Error> {
    let root: Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| Error::Config(format!("YAML 解析失败: {e}")))?;
    crate::registry::check_tree(&root)?;
    check_schema_version(&root)?;

    let file: ScenarioFile =
        serde_yaml_ng::from_value(root).map_err(|e| Error::Config(format!("配置类型不符: {e}")))?;
    file.into_config()
}

/// Validation-channel load: plain scenario YAML and experiment YAML (sweep /
/// optimize sections) share this entry point.
///
/// The experiment sections have their own schema, field-checked by
/// [`load_experiment_str`] / [`load_optimize_str`] (registry paths + target
/// availability); this channel only performs the full config validation:
/// after extracting the experiment sections it follows the same discipline
/// as [`load_str`] (registry tree → schema_version → deserialization). The
/// validation entry accepts experiment YAML because the front-end submission
/// discipline requires the delivered input snapshot (including the sweep
/// section) to be fully validated by the kernel, not just the candidate
/// scenario part.
pub fn load_config_str(yaml: &str) -> Result<SimConfig, Error> {
    let root: Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| Error::Config(format!("YAML 解析失败: {e}")))?;
    let mut cfg_root = root;
    if let Some(m) = cfg_root.as_mapping_mut() {
        m.swap_remove(Value::from("sweep"));
        m.swap_remove(Value::from("optimize"));
    }
    crate::registry::check_tree(&cfg_root)?;
    check_schema_version(&cfg_root)?;
    let file: ScenarioFile = serde_yaml_ng::from_value(cfg_root)
        .map_err(|e| Error::Config(format!("配置类型不符: {e}")))?;
    file.into_config()
}

fn check_schema_version(root: &Value) -> Result<(), Error> {
    let sv = root
        .get("schema_version")
        .ok_or_else(|| Error::Config("配置根节点缺少 schema_version(当前支持 \"1\")".into()))?;
    let sv = sv.as_str().ok_or_else(|| {
        Error::Config("schema_version 必须为字符串 \"1\"(YAML 中加引号,避免被解析为数字)".into())
    })?;
    if sv != crate::SCHEMA_VERSION {
        return Err(Error::Config(format!(
            "schema_version 不支持: {sv}(当前支持 {})",
            crate::SCHEMA_VERSION
        )));
    }
    Ok(())
}

/// Parse an experiment YAML file into (base config, sweep/optimization
/// definition).
///
/// Same loading discipline as [`load_str`]: schema_version check → registry
/// tree validation (the sweep / optimize sections have their own schema and
/// do not enter the registry tree once extracted; their parameter paths are
/// checked against the registry entry by entry by each spec's validation)
/// → deserialization → semantic validation.
fn load_base_from_root(root: &Value, experiment_section: &str) -> Result<SimConfig, Error> {
    let mut cfg_root = root.clone();
    if let Some(m) = cfg_root.as_mapping_mut() {
        m.swap_remove(Value::from(experiment_section));
    }
    crate::registry::check_tree(&cfg_root)?;
    let file: ScenarioFile = serde_yaml_ng::from_value(cfg_root)
        .map_err(|e| Error::Config(format!("配置类型不符: {e}")))?;
    file.into_config()
}

/// Parse an experiment YAML file into (base config, sweep definition).
pub fn load_experiment_str(yaml: &str) -> Result<(SimConfig, SweepSpec), Error> {
    let root: Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| Error::Config(format!("YAML 解析失败: {e}")))?;
    check_schema_version(&root)?;
    if root.get("optimize").is_some() {
        return Err(Error::Config(
            "实验文件不能同时含 sweep 与 optimize 节(两种实验形态互斥,见文档 12 章)".into(),
        ));
    }

    let sweep_value = root.get("sweep").ok_or_else(|| {
        Error::Config(
            "实验文件缺少 sweep 节(见文档 12 章:mode / parameters / replicates / targets)".into(),
        )
    })?;
    let sweep: SweepSection = serde_yaml_ng::from_value(sweep_value.clone())
        .map_err(|e| Error::Config(format!("sweep 节解析失败: {e}")))?;
    let spec = sweep.into_spec()?;
    let cfg = load_base_from_root(&root, "sweep")?;
    spec.validate()?;
    // Target-availability precheck (audit remediation P1): targets with an
    // unavailable metric used to be silently skipped in run_candidate (the
    // constraint vanished while candidates still showed success). Insufficient
    // days / unconfigured gacha can be determined at load time — error out
    // directly.
    for t in &spec.targets {
        if let Some(reason) = t.metric.unavailable_reason(&cfg) {
            return Err(Error::Config(format!(
                "sweep.targets[{}]: {reason}",
                t.metric.name()
            )));
        }
    }
    Ok((cfg, spec))
}

/// Parse an optimization-experiment YAML file into (base config,
/// optimization definition) (doc ch. 12 automatic optimization).
pub fn load_optimize_str(yaml: &str) -> Result<(SimConfig, OptimSpec), Error> {
    let root: Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| Error::Config(format!("YAML 解析失败: {e}")))?;
    check_schema_version(&root)?;
    if root.get("sweep").is_some() {
        return Err(Error::Config(
            "实验文件不能同时含 sweep 与 optimize 节(两种实验形态互斥,见文档 12 章)".into(),
        ));
    }

    let optim_value = root.get("optimize").ok_or_else(|| {
        Error::Config(
            "实验文件缺少 optimize 节(见文档 12 章:mode / parameters / population / generations / targets)".into(),
        )
    })?;
    let optim: OptimSection = serde_yaml_ng::from_value(optim_value.clone())
        .map_err(|e| Error::Config(format!("optimize 节解析失败: {e}")))?;
    let spec = optim.into_spec()?;
    let cfg = load_base_from_root(&root, "optimize")?;
    spec.validate()?;
    // Target-availability precheck (audit remediation P1, same convention
    // as the sweep load): metrics of hard constraints and fitness objectives
    // have no value when days are insufficient / gacha is unconfigured —
    // error at load time rather than silently missing.
    let metric_err = |m: crate::experiment::MetricKey| -> Option<Error> {
        m.unavailable_reason(&cfg)
            .map(|reason| Error::Config(format!("optimize: {reason}")))
    };
    for t in &spec.targets {
        if let Some(e) = metric_err(t.metric) {
            return Err(e);
        }
    }
    for o in &spec.objectives {
        if let Some(e) = metric_err(o.metric) {
            return Err(e);
        }
    }
    if let Some(o) = &spec.objective {
        if let Some(e) = metric_err(o.metric) {
            return Err(e);
        }
    }
    Ok((cfg, spec))
}

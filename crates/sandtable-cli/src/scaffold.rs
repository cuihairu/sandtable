//! Scaffold: `sandtable scaffold <name>` generates a new scenario /
//! experiment skeleton (todo scaffold entry, green-lit 2026-10-27). The
//! four-file set = scenario yaml + baseline parameter table + experiment
//! draft + README; templates live in `scaffold/templates/` (single source
//! of truth — the web "new scenario" wizard will consume the same templates
//! through wasm bindings in the future, never a second copy).
//!
//! Generation self-checks: the scenario yaml goes through the kernel's
//! `load_str` + `config::validate`, and the baseline parameter table is
//! exported by `params::export_csv` from that same scenario — a broken
//! template surfaces immediately at generation time, never producing a
//! skeleton that cannot run.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};

use sandtable_core as core;

use crate::params;

const SCENARIO_TEMPLATE: &str = include_str!("scaffold/templates/scenario.yaml");
const EXPERIMENT_TEMPLATE: &str = include_str!("scaffold/templates/experiment.yaml");
const README_TEMPLATE: &str = include_str!("scaffold/templates/README.md");

/// Scenario-name whitelist: starts with a letter, letters / digits / `-` /
/// `_`, length ≤ 64. A whitelist, not a blacklist: path separators, `..`,
/// dots, and any other suspicious characters are refused.
pub fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_alphabetic() {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Generate the four-file set into `<out>/<name>/`, returning the written
/// file paths (including params.csv).
pub fn generate(out: &Path, name: &str) -> anyhow::Result<Vec<PathBuf>> {
    if !is_valid_name(name) {
        bail!("场景名 `{name}` 非法:字母开头,仅字母/数字/`-`/`_`,长度 ≤ 64");
    }
    let dir = out.join(name);
    if dir.exists() {
        bail!("{} 已存在,不覆盖", dir.display());
    }
    fs::create_dir_all(&dir).with_context(|| format!("创建 {} 失败", dir.display()))?;

    let scenario = SCENARIO_TEMPLATE.replace("__NAME__", name);
    let experiment = EXPERIMENT_TEMPLATE.replace("__NAME__", name);
    let readme = README_TEMPLATE.replace("__NAME__", name);

    let scenario_path = dir.join("scenario.yaml");
    let experiment_path = dir.join("experiment.yaml");
    let readme_path = dir.join("README.md");
    fs::write(&scenario_path, &scenario)
        .with_context(|| format!("写 {} 失败", scenario_path.display()))?;
    fs::write(&experiment_path, &experiment)
        .with_context(|| format!("写 {} 失败", experiment_path.display()))?;
    fs::write(&readme_path, &readme)
        .with_context(|| format!("写 {} 失败", readme_path.display()))?;

    // Generation self-check + baseline parameter table: the scenario must
    // pass kernel validation, or the template is already broken.
    let cfg = core::scenario::load_str(&scenario)
        .context("脚手架场景模板未通过内核加载(模板失效,请修 templates/)")?;
    core::config::validate(&cfg).context("脚手架场景模板未通过内核校验")?;
    let params_path = dir.join("params.csv");
    fs::write(&params_path, params::export_csv(&cfg))
        .with_context(|| format!("写 {} 失败", params_path.display()))?;

    Ok(vec![
        scenario_path,
        params_path,
        experiment_path,
        readme_path,
    ])
}

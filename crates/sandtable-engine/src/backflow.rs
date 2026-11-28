//! Backflow file convention (design doc §1 scenario 3, §6 phase 2): engine-side
//! real run results pointing back to the contract.
//!
//! Backflow files are written by the engine side and validated by the sandtable
//! side: keys must be metric names that exist in the sandtable
//! (`MetricKey::parse` succeeds), means must be finite, and the CI interval's
//! lower bound ≤ upper bound. Backflow is **never written back into the
//! contract** (design doc §3.6 one-way output); `backflow_matches` pairs a
//! backflow with a contract by `config_hash` for A/B comparison.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::contract::{EngineContract, KIND_BACKFLOW, SCHEMA_VERSION};
use crate::error::{Error, Result};

/// Backflow file (engine-side output).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackflowReport {
    /// File kind marker, always [`KIND_BACKFLOW`].
    pub kind: String,
    /// Semantic version, currently [`SCHEMA_VERSION`].
    pub schema_version: String,
    /// The sandtable config hash being pointed back at (must match the target
    /// contract).
    pub config_hash: String,
    /// Engine identity (name + version, free text, non-empty).
    pub engine: String,
    /// Metric name → result point (key order fixed).
    pub metrics: BTreeMap<String, MetricPoint>,
}

/// Result point for a single metric.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MetricPoint {
    /// Mean (finite).
    pub mean: f64,
    /// 95% confidence interval `[lower, upper]` (None default = not supplied
    /// by the engine side).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci95: Option<[f64; 2]>,
}

/// Validate and load a backflow file (JSON text).
pub fn backflow_load(json: &str) -> Result<BackflowReport> {
    let report: BackflowReport =
        serde_json::from_str(json).map_err(|e| Error::Contract(format!("JSON 解析失败: {e}")))?;
    report.validate()?;
    Ok(report)
}

impl BackflowReport {
    /// Structure and domain-value validation.
    pub fn validate(&self) -> Result<()> {
        if self.kind != KIND_BACKFLOW {
            return Err(Error::Contract(format!(
                "kind 不符: {}(应为 {KIND_BACKFLOW})",
                self.kind
            )));
        }
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Contract(format!(
                "schema_version {} 不支持(当前支持 {SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        let hash_ok =
            self.config_hash.len() == 64 && self.config_hash.bytes().all(|b| b.is_ascii_hexdigit());
        if !hash_ok {
            return Err(Error::Contract(format!(
                "config_hash 形态不符: {}(应为 64 位十六进制)",
                self.config_hash
            )));
        }
        if self.engine.trim().is_empty() {
            return Err(Error::Contract("engine 标识不能为空".into()));
        }
        for (key, point) in &self.metrics {
            if sandtable_core::experiment::MetricKey::parse(key).is_none() {
                return Err(Error::Contract(format!("指标名不是沙盘指标: {key}")));
            }
            if !point.mean.is_finite() {
                return Err(Error::Contract(format!(
                    "指标 {key} 均值不是有限数: {}",
                    point.mean
                )));
            }
            if let Some(pair) = point.ci95.as_ref() {
                let [lo, hi] = *pair;
                if !lo.is_finite() || !hi.is_finite() || lo > hi {
                    return Err(Error::Contract(format!(
                        "指标 {key} CI 区间无效: [{lo}, {hi}]"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Backflow serialization (stable field order).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("回流文件为纯数据结构,序列化不会失败")
    }
}

/// Whether the backflow points at the given contract (equal config_hash).
pub fn backflow_matches(report: &BackflowReport, contract: &EngineContract) -> bool {
    report.config_hash == contract.config_hash
}

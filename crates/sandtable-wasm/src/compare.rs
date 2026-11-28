//! Comparison domain (web bindings): CRN A/B comparison + per-day
//! cross-replicate aggregation (native/wasm entry pairs).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use crate::validate::load;
use sandtable_core as core;

/// A/B statistical comparison (native pure function, WB-03.10): both arms'
/// YAML plus both arms' **already-run** result arrays (results JSON,
/// isomorphic to run_simulation's `results` field) go into the kernel. The
/// CRN pairing preconditions (matching base_seed / equal-length nonzero
/// replicates), metric availability pre-check, and per-replicate extract
/// (None stays None, never 0-filled) are judged explicitly by
/// core::experiment::compare_arms; the paired statistical verdict comes
/// straight from the kernel — the frontend never recomputes (WB-03.11).
///
/// Error channels match the existing bridges (classifyWasmError classifies
/// directly):
/// - metric name not in the MetricKey table, results JSON parse failure → the param-error channel (see the string literals below);
/// - invalid YAML, broken pairing preconditions, metric unavailable in one arm → the config-error channel.
pub fn ab_compare_native(
    base_yaml: &str,
    cand_yaml: &str,
    metric: &str,
    results_a_json: &str,
    results_b_json: &str,
) -> Result<serde_json::Value, String> {
    let key = core::experiment::MetricKey::parse(metric).ok_or_else(|| {
        let all = core::experiment::MetricKey::ALL
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(", ");
        format!("参数错误: 未知指标 {metric}(可选:{all})")
    })?;
    let cfg_a = load(base_yaml)?;
    let cfg_b = load(cand_yaml)?;
    let arm_a: Vec<core::metrics::RunMetrics> = serde_json::from_str(results_a_json)
        .map_err(|e| format!("参数错误: base 臂结果解析失败: {e}"))?;
    let arm_b: Vec<core::metrics::RunMetrics> = serde_json::from_str(results_b_json)
        .map_err(|e| format!("参数错误: cand 臂结果解析失败: {e}"))?;
    let comparison = core::experiment::compare_arms(&cfg_a, &cfg_b, key, &arm_a, &arm_b)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(&comparison).map_err(|e| format!("配置错误: {e}"))
}

/// A/B statistical comparison (wasm entry): JSON string, same shape as [`ab_compare_native`].
#[wasm_bindgen]
pub fn ab_compare(
    base_yaml: &str,
    cand_yaml: &str,
    metric: &str,
    results_a_json: &str,
    results_b_json: &str,
) -> Result<JsValue, JsValue> {
    let v = ab_compare_native(base_yaml, cand_yaml, metric, results_a_json, results_b_json)
        .map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Per-day cross-replicate aggregation (native pure function, P2 kernel
/// export surface).
///
/// Input is several **already-run** results JSON arrays for the same
/// candidate (isomorphic to `run_simulation.results`). The replicates <2
/// rule, day-set intersection trimming, optional-field absence, the
/// inflation day-1 exclusion and the CI convention are all decided/computed
/// by `core::experiment::daily_aggregate_metrics`; the browser frontend must
/// never compute its own confidence band from a single days.csv.
pub fn daily_aggregate_native(results_json: &str) -> Result<serde_json::Value, String> {
    let results: Vec<core::metrics::RunMetrics> = serde_json::from_str(results_json)
        .map_err(|e| format!("参数错误: 逐日聚合结果解析失败: {e}"))?;
    let aggregation = core::experiment::daily_aggregate_metrics(&results)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(aggregation).map_err(|e| format!("配置错误: {e}"))
}

/// Per-day cross-replicate aggregation (wasm entry): JSON string, same shape as [`daily_aggregate_native`].
#[wasm_bindgen]
pub fn daily_aggregate(results_json: &str) -> Result<JsValue, JsValue> {
    let v = daily_aggregate_native(results_json).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

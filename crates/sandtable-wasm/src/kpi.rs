//! KPI domain (web bindings): availability / custom KPI validation and
//! evaluation / metric dictionary (native/wasm entry pairs).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use sandtable_core as core;
use serde_json::json;

use crate::validate::load;

/// KPI availability entry (native pure function): for a given config, runs
/// the kernel `unavailable_reason` on every item of `MetricKey::ALL`
/// (WB-03.09 availability semantics = the kernel's convention: insufficient
/// days / gacha / loot unconfigured). Returns `[{metric, reason}]`; an empty
/// array = everything available. metric is the kernel ID (snake_case);
/// reason is verbatim kernel text (Chinese; passes through the error
/// channel untouched, never rewritten by the frontend). Names / display
/// names / formatting live in the TS metricMeta surface (display layer).
pub fn kpi_availability_native(yaml: &str) -> Result<serde_json::Value, String> {
    let cfg = load(yaml)?;
    Ok(json!(core::experiment::MetricKey::ALL
        .iter()
        .filter_map(|k| {
            core::experiment::MetricKey::unavailable_reason(*k, &cfg)
                .map(|reason| json!({ "metric": k.name(), "reason": reason }))
        })
        .collect::<Vec<_>>()))
}

/// KPI availability (wasm entry): JSON string, same shape as [`kpi_availability_native`].
#[wasm_bindgen]
pub fn kpi_availability(yaml: &str) -> Result<JsValue, JsValue> {
    let v = kpi_availability_native(yaml).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Custom KPI validation (native): compiles only, never touches runtime
/// data. Returns [`core::kpi_custom::CustomKpiShape`](vars = the full set of
/// referenceable metrics, used_vars = the ones the expression actually
/// references).
pub fn kpi_validate_native(expression: &str) -> Result<serde_json::Value, String> {
    let shape =
        core::kpi_custom::validate_expression(expression).map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(shape).map_err(|e| format!("序列化失败: {e}"))
}

/// Custom KPI validation (wasm entry): JSON string, same shape as [`kpi_validate_native`].
#[wasm_bindgen]
pub fn kpi_validate(expression: &str) -> Result<JsValue, JsValue> {
    let v = kpi_validate_native(expression).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Custom KPI evaluation (native): evaluates the expression per replicate +
/// aggregates across replicates. results is a [`core::metrics::RunMetrics`]
/// array as JSON (same channel as daily_aggregate, replicate granularity,
/// not candidate aggregation).
pub fn kpi_eval_native(expression: &str, results_json: &str) -> Result<serde_json::Value, String> {
    let results: Vec<core::metrics::RunMetrics> = serde_json::from_str(results_json)
        .map_err(|e| format!("参数错误: 逐 replicate 结果解析失败: {e}"))?;
    let out =
        core::kpi_custom::evaluate(expression, &results).map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(out).map_err(|e| format!("序列化失败: {e}"))
}

/// Custom KPI evaluation (wasm entry): JSON string, same shape as [`kpi_eval_native`].
#[wasm_bindgen]
pub fn kpi_eval(expression: &str, results_json: &str) -> Result<JsValue, JsValue> {
    let v = kpi_eval_native(expression, results_json).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Metric dictionary (native): the full core::kpi_dict::metric_definitions
/// table + `dict_version`. The machine-checkable source of truth for facts
/// (units / decimals / nullability / availability thresholds); display names
/// live in the frontend locale layer. Availability reason text still goes
/// through `kpi_availability` (same threshold set; consistency is locked by
/// core tests).
pub fn metric_dictionary_native() -> Result<serde_json::Value, String> {
    serde_json::to_value(serde_json::json!({
        "dict_version": core::kpi_dict::METRIC_DICT_VERSION,
        "metrics": core::kpi_dict::metric_definitions(),
    }))
    .map_err(|e| format!("序列化失败: {e}"))
}

/// Metric dictionary (wasm entry): JSON string, same shape as [`metric_dictionary_native`].
#[wasm_bindgen]
pub fn metric_dictionary() -> Result<JsValue, JsValue> {
    let v = metric_dictionary_native().map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

//! Optimization domain (web bindings): budget cap + evolutionary
//! optimization + random-forest surrogate (native/wasm entry pairs).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use sandtable_core as core;
use serde_json::json;

use crate::sweep::{MAX_SWEEP_SIMS, MAX_SWEEP_SIM_SCALE};

/// Web optimization budget: population × (generations + 1) × replicates
/// ≤ 200 simulations (same ledger as the sweep). Optimization is one kernel
/// call with no candidate-level interruption boundary — anything over budget
/// is rejected outright so the browser never freezes.
pub const MAX_OPTIMIZE_SIMS: u64 = MAX_SWEEP_SIMS;

/// Evolutionary optimization (native pure function): reads the
/// scenario + model + optimize experiment file; a single
/// [`core::optimize::optimize`] call runs the whole population × generation
/// optimization (same source as the CLI `optimize`) and returns spec /
/// evaluated / total_sims / best / best_fitness / history / all / front0
/// (isomorphic to the CLI opt.json). evolutionary = lexicographic fitness;
/// pareto = constraint-aware non-dominated sorting. Err when over the web
/// budget.
pub fn optimize_native(yaml: &str) -> Result<serde_json::Value, String> {
    let (cfg, spec) =
        core::scenario::load_optimize_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    let sims = spec.population as u64 * (spec.generations as u64 + 1) * spec.replicates as u64;
    if sims > MAX_OPTIMIZE_SIMS {
        return Err(format!(
            "参数错误: 种群 × (代数+1) × replicates = {sims} 超出 Web 预算 {MAX_OPTIMIZE_SIMS}(调小 population / generations / replicates,更大实验走 CLI)"
        ));
    }
    let scale = cfg.players as u64 * cfg.days as u64;
    if scale > MAX_SWEEP_SIM_SCALE {
        return Err(format!(
            "参数错误: players × days = {scale} 超出 Web 预算 {MAX_SWEEP_SIM_SCALE}(Web 定位小中型仿真,更大实验走 CLI)"
        ));
    }
    let result = core::optimize::optimize(&cfg, &spec).map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(result).map_err(|e| format!("配置错误: {e}"))
}

/// Evolutionary optimization (wasm entry): JSON string, same shape as [`optimize_native`].
#[wasm_bindgen]
pub fn optimize(yaml: &str) -> Result<JsValue, JsValue> {
    let v = optimize_native(yaml).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Surrogate training (native pure function): already-run candidate results
/// → random forest (same source as the CLI `surrogate train`). Zero extra
/// simulations; the surrogate only reads sweep artifacts and never enters
/// the simulation path (a doc ch. 09 hard rule). Returns the training ledger
/// (trained / excluded, kernel filtering convention) + feature importance +
/// the full model JSON (`model` verbatim, passed back at predict time).
pub fn surrogate_train_native(
    results_json: &str,
    metric: &str,
    trees: u32,
    max_depth: u32,
    min_samples_leaf: u32,
    seed: u64,
) -> Result<serde_json::Value, String> {
    let results: Vec<core::sweep::CandidateResult> = serde_json::from_str(results_json)
        .map_err(|e| format!("参数错误: 候选结果解析失败: {e}"))?;
    let key = core::experiment::MetricKey::parse(metric)
        .ok_or_else(|| format!("参数错误: 未知指标 {metric}"))?;
    let spec = core::surrogate::SurrogateSpec {
        trees,
        max_depth,
        min_samples_leaf: min_samples_leaf as usize,
        seed,
    };
    spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    let trained = core::surrogate::RandomForest::trained_row_count(&results, key)
        .map_err(|e| format!("配置错误: {e}"))?;
    let model = core::surrogate::RandomForest::fit(&results, key, spec)
        .map_err(|e| format!("配置错误: {e}"))?;
    let model_value = serde_json::to_value(&model).map_err(|e| format!("配置错误: {e}"))?;
    Ok(json!({
        "metric": model.metric,
        "features": model.features,
        "importance": model.importance,
        "spec": model.spec,
        "trained": trained,
        "excluded": results.len() - trained,
        "model": model_value,
    }))
}

/// Surrogate training (wasm entry): JSON string, same shape as [`surrogate_train_native`].
#[wasm_bindgen]
pub fn surrogate_train(
    results_json: &str,
    metric: &str,
    trees: u32,
    max_depth: u32,
    min_samples_leaf: u32,
    seed: u64,
) -> Result<JsValue, JsValue> {
    let v = surrogate_train_native(
        results_json,
        metric,
        trees,
        max_depth,
        min_samples_leaf,
        seed,
    )
    .map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Surrogate prediction (native pure function): model JSON + parameter
/// point → forest mean + cross-tree disagreement envelope (kernel
/// [`core::surrogate::SurrogatePrediction`]). **Cross-tree disagreement is
/// descriptive spread (min/max over every tree's own prediction), not a
/// statistical confidence interval** — the field names carry no
/// ci/confidence/interval and the frontend must not draw them as a
/// confidence band; confidence bands exist only on the kernel's per-day
/// aggregated output.
pub fn surrogate_predict_native(
    model_json: &str,
    params_json: &str,
) -> Result<serde_json::Value, String> {
    let model: core::surrogate::RandomForest =
        serde_json::from_str(model_json).map_err(|e| format!("参数错误: 代理模型解析失败: {e}"))?;
    // model.json is an external input surface: validate on read-back (an out-of-range feature index would panic at predict time)
    model.validate().map_err(|e| format!("参数错误: {e}"))?;
    let params: std::collections::BTreeMap<String, f64> =
        serde_json::from_str(params_json).map_err(|e| format!("参数错误: 参数点解析失败: {e}"))?;
    let envelope = model
        .predict_envelope(&params)
        .map_err(|e| format!("参数错误: {e}"))?;
    Ok(json!({
        "metric": model.metric,
        "mean": envelope.mean,
        "spread_min": envelope.spread_min,
        "spread_max": envelope.spread_max,
        "trees": envelope.trees,
    }))
}

/// Surrogate prediction (wasm entry): JSON string, same shape as [`surrogate_predict_native`].
#[wasm_bindgen]
pub fn surrogate_predict(model_json: &str, params_json: &str) -> Result<JsValue, JsValue> {
    let v = surrogate_predict_native(model_json, params_json).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

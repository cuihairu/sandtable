//! Optimization and surrogate command domain (desktop shell): sweep
//! optimization + random-forest training / prediction.

use crate::sim::check_sweep_budget;

/// Evolutionary optimization (desktop command): one kernel call runs the
/// whole population × generations optimization, same source as CLI
/// `optimize`, returning spec / evaluated / total_sims / best /
/// best_fitness / history / all / front0 (isomorphic with CLI opt.json).
/// Desktop native has no Web budget gate (larger optimizations are exactly
/// the desktop's role), but resident memory / total work are tightened via
/// [`crate::sim::MAX_DESKTOP_SIM_WORK`]; the browser path's budget red line
/// is intercepted at the single point of wasm `optimize_native`.
#[tauri::command]
pub(crate) fn optimize(yaml: String) -> Result<serde_json::Value, String> {
    let (cfg, spec) =
        sandtable_core::scenario::load_optimize_str(&yaml).map_err(|e| format!("配置错误: {e}"))?;
    spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    let count = spec.population as usize * (spec.generations as usize + 1);
    check_sweep_budget(count, spec.replicates, cfg.players, cfg.days)?;
    let result =
        sandtable_core::optimize::optimize(&cfg, &spec).map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(result).map_err(|e| format!("配置错误: {e}"))
}

/// Surrogate training (desktop command): already-run candidate results →
/// random forest; the training ledger (admitted / excluded, the kernel's
/// filtering convention) and feature importance are computed by the kernel,
/// and the full model JSON is passed back as-is for prediction. Isomorphic
/// with wasm surrogate_train (zero extra simulation; the surrogate only
/// reads sweep products and never enters the simulation path).
#[tauri::command]
pub(crate) fn surrogate_train(
    results_json: String,
    metric: String,
    trees: u32,
    max_depth: u32,
    min_samples_leaf: u32,
    seed: u64,
) -> Result<serde_json::Value, String> {
    let results: Vec<sandtable_core::sweep::CandidateResult> = serde_json::from_str(&results_json)
        .map_err(|e| format!("参数错误: 候选结果解析失败: {e}"))?;
    let key = sandtable_core::experiment::MetricKey::parse(&metric)
        .ok_or_else(|| format!("参数错误: 未知指标 {metric}"))?;
    let spec = sandtable_core::surrogate::SurrogateSpec {
        trees,
        max_depth,
        min_samples_leaf: min_samples_leaf as usize,
        seed,
    };
    spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    let trained = sandtable_core::surrogate::RandomForest::trained_row_count(&results, key)
        .map_err(|e| format!("配置错误: {e}"))?;
    let model = sandtable_core::surrogate::RandomForest::fit(&results, key, spec)
        .map_err(|e| format!("配置错误: {e}"))?;
    let model_value = serde_json::to_value(&model).map_err(|e| format!("配置错误: {e}"))?;
    Ok(serde_json::json!({
        "metric": model.metric,
        "features": model.features,
        "importance": model.importance,
        "spec": model.spec,
        "trained": trained,
        "excluded": results.len() - trained,
        "model": model_value,
    }))
}

/// Surrogate prediction (desktop command): model + parameter point →
/// forest mean + cross-tree divergence envelope. Cross-tree divergence is
/// descriptive scatter (min/max over every tree's own prediction), not a
/// statistical confidence interval (field names carry no
/// ci/confidence/interval); the frontend must not draw it as a confidence
/// band.
#[tauri::command]
pub(crate) fn surrogate_predict(
    model_json: String,
    params_json: String,
) -> Result<serde_json::Value, String> {
    let model: sandtable_core::surrogate::RandomForest = serde_json::from_str(&model_json)
        .map_err(|e| format!("参数错误: 代理模型解析失败: {e}"))?;
    // model.json is an external input surface: validate on read-back (an
    // out-of-range feature index would panic during prediction)
    model.validate().map_err(|e| format!("参数错误: {e}"))?;
    let params: std::collections::BTreeMap<String, f64> =
        serde_json::from_str(&params_json).map_err(|e| format!("参数错误: 参数点解析失败: {e}"))?;
    let envelope = model
        .predict_envelope(&params)
        .map_err(|e| format!("参数错误: {e}"))?;
    Ok(serde_json::json!({
        "metric": model.metric,
        "mean": envelope.mean,
        "spread_min": envelope.spread_min,
        "spread_max": envelope.spread_max,
        "trees": envelope.trees,
    }))
}

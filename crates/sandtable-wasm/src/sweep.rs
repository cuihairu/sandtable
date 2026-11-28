//! Sweep domain (web bindings): budget caps + plan / single candidate /
//! recommendation (native/wasm entry pairs).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use sandtable_core as core;
use serde_json::json;

use crate::run::MAX_REPLICATES;

// —— Parameter sweep (doc ch. 12/14/15) ——
//
// The web is single-threaded; cross-candidate parallelism (rayon) is
// unavailable: JS calls [`sweep_candidate`] one candidate at a time, yielding
// the main thread between candidates so progress stays renderable. The
// binding layer is stateless pure forwarding; plan / candidate / recommend
// share the same source as the CLI sweep / recommend (core pure functions).

/// Web sweep budget: candidates × replicates ≤ 200 simulations (coarse
/// screening can lower replicates; larger experiment drives go through the
/// CLI / desktop).
pub const MAX_SWEEP_SIMS: u64 = 200;

/// Per-simulation scale cap: players × days ≤ 400k (the web targets
/// small-to-mid simulations, doc ch. 09).
pub const MAX_SWEEP_SIM_SCALE: u64 = 400_000;

/// Sweep plan (native pure function): experiment YAML → config + sweep
/// definition → grid candidates. When `replicates_override` > 0 it overrides
/// sweep.replicates (coarse-screening semantics, same as the CLI
/// `sweep --replicates`). Returns `{config_hash, players, days, base_seed,
/// replicates, mode, axes, candidates, targets, sims}`; Err when over the
/// web budget.
pub fn sweep_plan_native(
    yaml: &str,
    replicates_override: u32,
) -> Result<serde_json::Value, String> {
    let (cfg, mut spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    if replicates_override > 0 {
        spec.replicates = replicates_override;
        spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    }
    // ST-AUD-19 / I-019: the budget ledger is computed **before** `plan()`
    // (candidate counting is pure computation and materializes nothing, same
    // [`core::sweep::candidate_count`] convention as CLI/MCP) — never
    // "expand candidates first, then check".
    let count = spec
        .candidate_count()
        .map_err(|e| format!("配置错误: {e}"))?;
    let sims = core::sweep::sim_work(count, spec.replicates, 1, 1);
    if sims > MAX_SWEEP_SIMS {
        return Err(format!(
            "参数错误: 候选数 × replicates = {sims} 超出 Web 预算 {MAX_SWEEP_SIMS}(调小网格或 replicates 粗筛,更大实验走 CLI)"
        ));
    }
    let scale = core::sweep::sim_work(1, 1, cfg.players, cfg.days);
    if scale > MAX_SWEEP_SIM_SCALE {
        return Err(format!(
            "参数错误: players × days = {scale} 超出 Web 预算 {MAX_SWEEP_SIM_SCALE}(Web 定位小中型仿真,更大实验走 CLI)"
        ));
    }
    let candidates = spec
        .plan(cfg.base_seed)
        .map_err(|e| format!("配置错误: {e}"))?;
    Ok(json!({
        "config_hash": core::config::config_hash(&cfg),
        "players": cfg.players,
        "days": cfg.days,
        "base_seed": cfg.base_seed,
        "replicates": spec.replicates,
        "mode": spec.mode,
        "axes": spec.parameters,
        "candidates": candidates,
        "targets": spec.targets,
        "sims": sims,
    }))
}

/// Single-candidate run (native pure function): forwards to
/// [`core::sweep::run_candidate`] (apply parameters → validate → R
/// replicates → aggregate → constraint verdict). `replicates` must match
/// the value returned by [`sweep_plan_native`] (otherwise the CI n goes
/// out of sync).
pub fn sweep_candidate_native(
    yaml: &str,
    replicates: u32,
    values_json: &str,
) -> Result<serde_json::Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    if replicates > MAX_REPLICATES {
        return Err(format!(
            "参数错误: Web 端 replicates 上限 {MAX_REPLICATES}(更大实验走 CLI / 桌面)"
        ));
    }
    let (cfg, mut spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    spec.replicates = replicates;
    spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    let values: std::collections::BTreeMap<String, f64> = serde_json::from_str(values_json)
        .map_err(|e| format!("参数错误: 候选参数解析失败: {e}"))?;
    serde_json::to_value(core::sweep::run_candidate(&cfg, &spec, &values))
        .map_err(|e| format!("候选结果序列化失败: {e}"))
}

/// Recommendation (native pure function): sensitivity matrix (OAT
/// elasticities, doc ch. 14) + single-axis recommendation interval
/// (doc ch. 15) — computed purely from existing candidate results, zero
/// extra simulations, same source as the CLI `recommend`. MVP hard rule:
/// single parameter axis only.
pub fn sweep_recommend_native(yaml: &str, results_json: &str) -> Result<serde_json::Value, String> {
    let (cfg, spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    if spec.parameters.len() != 1 {
        return Err(format!(
            "推荐目前只支持单参数轴,sweep 定义了 {} 个参数(多参数联合可行域属后续阶段)",
            spec.parameters.len()
        ));
    }
    let results: Vec<core::sweep::CandidateResult> = serde_json::from_str(results_json)
        .map_err(|e| format!("参数错误: 候选结果解析失败: {e}"))?;
    let elasticities =
        core::sensitivity::oat_elasticity(&spec, &cfg, &results, core::sensitivity::DEFAULT_DELTA);
    let recommendation = core::recommend::recommend_axis(&spec, &cfg, &results, 0);
    Ok(json!({ "elasticities": elasticities, "recommendation": recommendation }))
}

/// Sweep plan (wasm entry): JSON string, same shape as [`sweep_plan_native`].
#[wasm_bindgen]
pub fn sweep_plan(yaml: &str, replicates_override: u32) -> Result<JsValue, JsValue> {
    let v = sweep_plan_native(yaml, replicates_override).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Single-candidate run (wasm entry): JSON string, same shape as [`sweep_candidate_native`].
#[wasm_bindgen]
pub fn sweep_candidate(yaml: &str, replicates: u32, values_json: &str) -> Result<JsValue, JsValue> {
    let v =
        sweep_candidate_native(yaml, replicates, values_json).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Recommendation (wasm entry): JSON string, same shape as [`sweep_recommend_native`].
#[wasm_bindgen]
pub fn sweep_recommend(yaml: &str, results_json: &str) -> Result<JsValue, JsValue> {
    let v = sweep_recommend_native(yaml, results_json).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

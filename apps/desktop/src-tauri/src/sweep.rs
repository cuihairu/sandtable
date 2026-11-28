//! Sweep command domain (desktop shell): planning / single candidate /
//! recommendation (reusing sweep data).

use crate::sim::check_sweep_budget;

/// Sweep plan: experiment YAML → `{config_hash, players, days, base_seed,
/// replicates, mode, axes, candidates, targets, sims}` (no Web budget gate;
/// the desktop tightens it via [`crate::sim::MAX_DESKTOP_SIM_WORK`], and the
/// candidate cap lives in SweepSpec::validate); isomorphic with wasm
/// sweep_plan. ST-AUD-19 / I-019: budget accounting runs **before** `plan()`
/// (candidate_count is a pure count, no materialization).
#[tauri::command]
pub(crate) fn sweep_plan(
    yaml: String,
    replicates_override: u32,
) -> Result<serde_json::Value, String> {
    let (cfg, mut spec) = sandtable_core::scenario::load_experiment_str(&yaml)
        .map_err(|e| format!("配置错误: {e}"))?;
    if replicates_override > 0 {
        spec.replicates = replicates_override;
        spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    }
    let count = spec
        .candidate_count()
        .map_err(|e| format!("配置错误: {e}"))?;
    check_sweep_budget(count, spec.replicates, cfg.players, cfg.days)?;
    let candidates = spec
        .plan(cfg.base_seed)
        .map_err(|e| format!("配置错误: {e}"))?;
    let sims = sandtable_core::sweep::sim_work(count, spec.replicates, 1, 1);
    Ok(serde_json::json!({
        "config_hash": sandtable_core::config::config_hash(&cfg),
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

/// Single-candidate run: forwards to `run_candidate` (apply params →
/// validate → R replicates → aggregate → constraint verdict); isomorphic
/// with wasm sweep_candidate.
pub(crate) fn sweep_candidate_impl(
    yaml: &str,
    replicates: u32,
    values_json: &str,
) -> Result<serde_json::Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    let (cfg, mut spec) = sandtable_core::scenario::load_experiment_str(yaml)
        .map_err(|e| format!("配置错误: {e}"))?;
    spec.replicates = replicates;
    spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    // A single candidate faces the same resident-memory gate (R × days)
    // and single-work gate (R × players × days)
    check_sweep_budget(1, replicates, cfg.players, cfg.days)?;
    let values: std::collections::BTreeMap<String, f64> = serde_json::from_str(values_json)
        .map_err(|e| format!("参数错误: 候选参数解析失败: {e}"))?;
    serde_json::to_value(sandtable_core::sweep::run_candidate(&cfg, &spec, &values))
        .map_err(|e| format!("候选结果序列化失败: {e}"))
}

/// Single-candidate run (async): the replicate loop lives inside core
/// `run_candidate`, so progress and cancellation are not at this command's
/// granularity — candidate-level sweep progress / abort is handled by the
/// frontend at candidate-loop boundaries; replicate-level control within a
/// candidate would require a kernel observation surface and is deliberately
/// omitted (keeping the kernel decoupled). Async is only so long candidates
/// don't block the main thread.
#[tauri::command]
pub(crate) async fn sweep_candidate(
    yaml: String,
    replicates: u32,
    values_json: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        sweep_candidate_impl(&yaml, replicates, &values_json)
    })
    .await
    .unwrap_or_else(|e| Err(format!("候选任务被中断: {e}")))
}

/// Recommendation: sensitivity matrix (OAT) + single-axis recommended
/// range, zero extra simulation; MVP red line: a single parameter axis only
/// (rejected from the same source as CLI recommend / wasm
/// sweep_recommend).
#[tauri::command]
pub(crate) fn sweep_recommend(
    yaml: String,
    results_json: String,
) -> Result<serde_json::Value, String> {
    let (cfg, spec) = sandtable_core::scenario::load_experiment_str(&yaml)
        .map_err(|e| format!("配置错误: {e}"))?;
    if spec.parameters.len() != 1 {
        return Err(format!(
            "推荐目前只支持单参数轴,sweep 定义了 {} 个参数(多参数联合可行域属后续阶段)",
            spec.parameters.len()
        ));
    }
    let results: Vec<sandtable_core::sweep::CandidateResult> = serde_json::from_str(&results_json)
        .map_err(|e| format!("参数错误: 候选结果解析失败: {e}"))?;
    let elasticities = sandtable_core::sensitivity::oat_elasticity(
        &spec,
        &cfg,
        &results,
        sandtable_core::sensitivity::DEFAULT_DELTA,
    );
    let recommendation = sandtable_core::recommend::recommend_axis(&spec, &cfg, &results, 0);
    Ok(serde_json::json!({ "elasticities": elasticities, "recommendation": recommendation }))
}

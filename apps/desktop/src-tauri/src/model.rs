//! Config and metric command domain (desktop shell): load / validate /
//! param read-write / KPI compile-evaluate / A/B comparison / daily
//! aggregation / metric dictionary.

/// Load + validate (error prefixes share one source with the wasm bindings,
/// so the frontend handles them uniformly).
pub(crate) fn load(yaml: &str) -> Result<sandtable_core::config::SimConfig, String> {
    let cfg = sandtable_core::scenario::load_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    sandtable_core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    Ok(cfg)
}

/// Validate config: `{config_hash, players, days, schema_version,
/// model_version}`; field-by-field isomorphic with wasm validate_config.
#[tauri::command]
pub(crate) fn validate_config(yaml: String) -> Result<serde_json::Value, String> {
    // The validation channel accepts experiment YAML (sweep / optimize
    // sections included), same convention as wasm validate_config; the
    // execution entries (run etc.) still go through load, which takes scene
    // YAML only.
    let cfg =
        sandtable_core::scenario::load_config_str(&yaml).map_err(|e| format!("配置错误: {e}"))?;
    sandtable_core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    Ok(serde_json::json!({
        "config_hash": sandtable_core::config::config_hash(&cfg),
        "players": cfg.players,
        "days": cfg.days,
        "schema_version": sandtable_core::SCHEMA_VERSION,
        "model_version": sandtable_core::MODEL_VERSION,
    }))
}

/// Parameter definition registry: the static full set of {path, kind,
/// default, desc} (WB-03.04), field-by-field isomorphic with wasm
/// param_registry (direct core link, never crossing the wasm boundary).
#[tauri::command]
pub(crate) fn param_registry() -> serde_json::Value {
    serde_json::json!(sandtable_core::registry::all().cloned().collect::<Vec<_>>())
}

/// Read current config values: {path: currently effective value}
/// (WB-03.05), isomorphic with wasm param_values — numeric slots read via
/// read_numeric per path; a missing non-numeric key ≠ 0; when loot/gacha is
/// unconfigured the kernel's actually-effective default is returned, never
/// back-filled from the registry default. u64 slots go through a lossless
/// channel (WB-03.08): ≤ 2^53−1 is a JSON number, beyond the JS
/// safe-integer range values are expressed losslessly as decimal strings,
/// never silently rounded.
#[tauri::command]
pub(crate) fn param_values(yaml: String) -> Result<serde_json::Value, String> {
    const MAX_SAFE: u64 = 9_007_199_254_740_991;
    let cfg = load(&yaml)?;
    let mut out = serde_json::Map::new();
    for spec in sandtable_core::registry::all() {
        if let Some(raw) = sandtable_core::registry::read_u64_raw(&cfg, spec.path) {
            let v = if raw <= MAX_SAFE {
                serde_json::json!(raw)
            } else {
                serde_json::json!(raw.to_string())
            };
            out.insert(spec.path.to_string(), v);
            continue;
        }
        if let Ok(v) = sandtable_core::registry::read_numeric(&cfg, spec.path) {
            out.insert(spec.path.to_string(), serde_json::json!(v));
        }
    }
    Ok(serde_json::Value::Object(out))
}

/// Apply a numeric param: a single kernel-addressed apply_numeric edit,
/// re-validated after apply (the explicitness contract errors during the
/// edit, e.g. a half-configured loot), returning the post-apply
/// config_hash and the read-back value (WB-03.06), isomorphic with wasm
/// param_apply.
#[tauri::command]
pub(crate) fn param_apply(
    yaml: String,
    path: String,
    value: f64,
) -> Result<serde_json::Value, String> {
    let mut cfg = load(&yaml)?;
    sandtable_core::registry::apply_numeric(&mut cfg, &path, value)
        .map_err(|e| format!("配置错误: {e}"))?;
    sandtable_core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    let back = sandtable_core::registry::read_numeric(&cfg, &path)
        .map_err(|e| format!("配置错误: {e}"))?;
    Ok(serde_json::json!({
        "config_hash": sandtable_core::config::config_hash(&cfg),
        "path": path,
        "value": back,
    }))
}

/// KPI availability: unavailable_reason for every kernel MetricKey::ALL
/// entry, returning [{metric, reason}] (empty = all available) (WB-03.09),
/// isomorphic with wasm.
#[tauri::command]
pub(crate) fn kpi_availability(yaml: String) -> Result<serde_json::Value, String> {
    let cfg = load(&yaml)?;
    Ok(serde_json::json!(
        sandtable_core::experiment::MetricKey::ALL
            .iter()
            .filter_map(|k| {
                sandtable_core::experiment::MetricKey::unavailable_reason(*k, &cfg)
                    .map(|reason| serde_json::json!({ "metric": k.name(), "reason": reason }))
            })
            .collect::<Vec<_>>()
    ))
}

/// A/B statistical comparison (WB-03.10): both arms' YAML + already-run
/// results JSON go into the kernel; pairing preconditions and metric
/// availability are judged explicitly by core::experiment::compare_arms,
/// the paired statistical conclusion comes straight from the kernel, and
/// the frontend computes nothing extra (WB-03.11), isomorphic with wasm
/// ab_compare. Metric-name / results-JSON parse failures are parameter
/// errors; everything else goes through the config-error channel.
#[tauri::command]
pub(crate) fn ab_compare(
    base_yaml: String,
    cand_yaml: String,
    metric: String,
    results_a_json: String,
    results_b_json: String,
) -> Result<serde_json::Value, String> {
    let key = sandtable_core::experiment::MetricKey::parse(&metric).ok_or_else(|| {
        let all = sandtable_core::experiment::MetricKey::ALL
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(", ");
        format!("参数错误: 未知指标 {metric}(可选:{all})")
    })?;
    let cfg_a = load(&base_yaml)?;
    let cfg_b = load(&cand_yaml)?;
    let arm_a: Vec<sandtable_core::metrics::RunMetrics> = serde_json::from_str(&results_a_json)
        .map_err(|e| format!("参数错误: base 臂结果解析失败: {e}"))?;
    let arm_b: Vec<sandtable_core::metrics::RunMetrics> = serde_json::from_str(&results_b_json)
        .map_err(|e| format!("参数错误: cand 臂结果解析失败: {e}"))?;
    let comparison = sandtable_core::experiment::compare_arms(&cfg_a, &cfg_b, key, &arm_a, &arm_b)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(&comparison).map_err(|e| format!("配置错误: {e}"))
}

/// Daily cross-replicate aggregation (the P2 kernel export surface):
/// multiple already-run results JSON for the same candidate go into the
/// kernel; the day intersection, optional-field missingness, and CI
/// conventions all come straight from
/// `core::experiment::daily_aggregate_metrics`, isomorphic with wasm.
/// The bridge layer never rewrites statistical values; the frontend never
/// computes its own confidence band from a single days.csv.
#[tauri::command]
pub(crate) fn daily_aggregate(results_json: String) -> Result<serde_json::Value, String> {
    let results: Vec<sandtable_core::metrics::RunMetrics> = serde_json::from_str(&results_json)
        .map_err(|e| format!("参数错误: 逐日聚合结果解析失败: {e}"))?;
    let aggregation = sandtable_core::experiment::daily_aggregate_metrics(&results)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(aggregation).map_err(|e| format!("配置错误: {e}"))
}

/// Custom KPI validation (desktop command): the expression goes through the
/// kernel formula whitelist and constant expressions are rejected —
/// compile only, no run-time data touched; direct core link, isomorphic
/// with wasm `kpi_validate`.
#[tauri::command]
pub(crate) fn kpi_validate(expression: String) -> Result<serde_json::Value, String> {
    let shape = sandtable_core::kpi_custom::validate_expression(&expression)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(shape).map_err(|e| format!("序列化失败: {e}"))
}

/// Custom KPI evaluation (desktop command): per-replicate expression
/// evaluation + cross-replicate aggregation, direct core link, isomorphic
/// with wasm `kpi_eval` (no statistical interval for n < 2; missing metrics
/// are never filled with 0).
#[tauri::command]
pub(crate) fn kpi_eval(
    expression: String,
    results_json: String,
) -> Result<serde_json::Value, String> {
    let results: Vec<sandtable_core::metrics::RunMetrics> = serde_json::from_str(&results_json)
        .map_err(|e| format!("参数错误: 逐 replicate 结果解析失败: {e}"))?;
    let out = sandtable_core::kpi_custom::evaluate(&expression, &results)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(out).map_err(|e| format!("序列化失败: {e}"))
}

/// Metric dictionary (desktop command): direct core link, isomorphic with
/// wasm `metric_dictionary`. The machine-decidable source of convention
/// facts (dimension / decimals / nullability / availability gates);
/// display names live in the frontend locale layer.
#[tauri::command]
pub(crate) fn metric_dictionary() -> Result<serde_json::Value, String> {
    serde_json::to_value(serde_json::json!({
        "dict_version": sandtable_core::kpi_dict::METRIC_DICT_VERSION,
        "metrics": sandtable_core::kpi_dict::metric_definitions(),
    }))
    .map_err(|e| format!("序列化失败: {e}"))
}

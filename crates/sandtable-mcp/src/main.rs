//! Sandtable MCP server (todo plan 2026-10-20: Rust implementation, official
//! rmcp SDK + stdio).
//!
//! Discipline: **natively calls sandtable-core directly** — no wasm / Node
//! boundary, a single binary with zero Node dependencies; five tools (user
//! decision, no second copy kept alongside the earlier Node draft):
//!
//! - `sandtable_validate`: validate scenario YAML → config_hash / scale
//!   metadata
//! - `sandtable_run`: run R replicates; `results` is isomorphic with the CLI
//!   `simulate` report.json (same seed + same config are value-for-value
//!   equal, including day_stats / cohort_stats)
//! - `sandtable_plan_sweep`: experiment YAML → plan the grid and **actually
//!   run all candidates** (same source as the CLI `sweep`
//!   [`core::sweep::run_candidate`], rayon parallelism across candidates;
//!   the kernel's keyed RNG guarantees value-for-value equality with serial)
//! - `sandtable_analyze`: pure statistics workbench (ab_compare /
//!   daily_aggregate / kpi_summary / recommend), zero extra simulations,
//!   computing only from existing results
//! - `sandtable_calibrate`: aggregate local read-only observation data →
//!   reconcile against local simulation KPIs; only the residual table is
//!   returned, raw observations never leave the machine
//!
//! stdio transport: stdout carries only MCP frames; any diagnostics go to
//! stderr (this implementation is silent by default). Error channel:
//! kernel/config errors pass through verbatim (same discipline as the wasm
//! bindings, the shell never rewrites them), returned as a tool-level error
//! (`is_error: true`) so the agent can read the message and continue.
//!
//! Budgets: this server targets interactive agent calls; `sandtable_run`
//! caps replicates at 4096 and `sandtable_plan_sweep` at candidates ×
//! replicates ≤ 1000 simulations; larger experiments go through the CLI
//! (not subject to these limits).

use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_router, ErrorData, ServiceExt,
};
use serde::Deserialize;
use serde_json::{json, Value};
mod calibrate;

use sandtable_core as core;

/// Replicates cap for a single `sandtable_run` (interactive-agent budget,
/// see the module comment).
pub const MAX_RUN_REPLICATES: u32 = 4096;

/// Simulation budget for `sandtable_plan_sweep`: candidates × replicates ≤
/// 1000.
pub const MAX_SWEEP_SIMS: u64 = 1000;

/// Byte cap on `sandtable_analyze`'s results_json input (ST-AUD-19 /
/// I-019: there was previously no byte / entry cap, so one oversized
/// results_json could blow up the process with no cancellation surface).
/// 64 MiB is ample for legitimate use (thousands of replicates × dozens of
/// days); over the cap the request is refused and named as such.
pub const MAX_RESULTS_JSON_BYTES: usize = 64 * 1024 * 1024;

/// Unified byte gate on results_json across analysis entry points: over the
/// cap returns Err directly, never handed to serde for expansion.
fn check_results_json_size(s: &str, what: &str) -> Result<(), String> {
    if s.len() > MAX_RESULTS_JSON_BYTES {
        return Err(format!(
            "参数错误: {what} JSON 体积 {} 字节超出上限 {MAX_RESULTS_JSON_BYTES}(调小 replicates / 天数,或分段分析)",
            s.len()
        ));
    }
    Ok(())
}

pub use calibrate::{
    calibrate_native, CalibrationInput, MAX_CALIBRATION_ANCHORS, MAX_CALIBRATION_REPLICATES,
};

fn load(yaml: &str) -> Result<core::config::SimConfig, String> {
    let cfg = core::scenario::load_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    Ok(cfg)
}

fn parse_results(results_json: &str, what: &str) -> Result<Vec<core::metrics::RunMetrics>, String> {
    check_results_json_size(results_json, what)?;
    serde_json::from_str(results_json).map_err(|e| format!("参数错误: {what}解析失败: {e}"))
}

fn to_tool_result(v: Result<Value, String>) -> Result<CallToolResult, ErrorData> {
    match v {
        Ok(v) => {
            // I-038 · serialization failure no longer silently yields an
            // empty string: clients would read an empty string as "success
            // but empty result"; serde_json cannot actually fail on an
            // acyclic Value, so a failure means a broken internal invariant —
            // report it honestly through the tool-level error channel
            let text = serde_json::to_string(&v)
                .map_err(|e| ErrorData::internal_error(format!("结果序列化失败: {e}"), None))?;
            Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
        }
        // Kernel/config errors pass through verbatim (tool-level error, no
        // rewriting in the shell)
        Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
    }
}

// —— native helper layer (same shape as the wasm bindings' `*_native`:
//    Result<Value, String>, directly testable without the MCP protocol;
//    the Web budget constants do not apply, see the module comment) ——

/// Validate a config: same source as wasm's `validate_config_native`
/// (isomorphic output).
fn validate_config_native(yaml: &str) -> Result<Value, String> {
    let cfg = load(yaml)?;
    Ok(json!({
        "config_hash": core::config::config_hash(&cfg),
        "players": cfg.players,
        "days": cfg.days,
        "schema_version": core::SCHEMA_VERSION,
        "model_version": core::MODEL_VERSION,
    }))
}

/// Run the simulation: same source as wasm's `run_simulation_native` (same
/// seed is value-for-value equal); only the budget caps differ (native has
/// no wasm 4GB / Web positioning constraints).
fn run_simulation_native(yaml: &str, replicates: u32) -> Result<Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    if replicates > MAX_RUN_REPLICATES {
        return Err(format!(
            "参数错误: replicates 超出 MCP 预算上限 {MAX_RUN_REPLICATES}(更大实验走 CLI)"
        ));
    }
    let cfg = load(yaml)?;
    let results: Vec<core::metrics::RunMetrics> =
        (0..replicates).map(|r| core::sim::run(&cfg, r)).collect();
    Ok(json!({
        "meta": {
            "schema_version": core::SCHEMA_VERSION,
            "model_version": core::MODEL_VERSION,
        },
        "config_hash": core::config::config_hash(&cfg),
        "days_csv": core::export::day_csv(&results[0]),
        "results": results,
    }))
}

/// Plan and actually run the parameter sweep: plan shares its source with
/// the CLI `sweep` / wasm `sweep_plan_native`, and candidate execution
/// shares its source with the CLI ([`core::sweep::run_candidate`], rayon
/// parallelism). A `replicates_override` > 0 overrides sweep.replicates
/// (coarse-screen semantics). Output is `{replicates, sims, candidates,
/// results}`, where `results` is a serialized array of
/// [`core::sweep::CandidateResult`] (with verdicts), directly feedable to
/// `sandtable_analyze`'s `recommend`.
fn sweep_run_native(yaml: &str, replicates_override: u32) -> Result<Value, String> {
    let (cfg, mut spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    if replicates_override > 0 {
        spec.replicates = replicates_override;
        spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    }
    // ST-AUD-19 / I-019: the budget account is computed **before** `plan()`
    // (candidate counting is pure computation, never materialized — the same
    // [`core::sweep::candidate_count`] terms as wasm / CLI), never "expand
    // candidates first, check later". The scale gate (players × days) is
    // enforced uniformly by load_experiment_str → into_config →
    // [`core::config::validate`] (all five shells share the same constants);
    // no duplicate bounds check here.
    let count = spec
        .candidate_count()
        .map_err(|e| format!("配置错误: {e}"))?;
    let sims = core::sweep::sim_work(count, spec.replicates, 1, 1);
    if sims == 0 {
        return Err("参数错误: 扫描网格为空(检查 parameters 的 min/max/step)".into());
    }
    if sims > MAX_SWEEP_SIMS {
        return Err(format!(
            "参数错误: 候选数 × replicates = {sims} 超出 MCP 预算 {MAX_SWEEP_SIMS}(调小网格或 replicates 粗筛,更大实验走 CLI)"
        ));
    }
    let candidates = spec
        .plan(cfg.base_seed)
        .map_err(|e| format!("配置错误: {e}"))?;
    // Parallel across candidates (same discipline as the CLI sweep); the
    // kernel's keyed RNG guarantees parallel and serial are value-for-value
    // identical (locked by the parallel_determinism test).
    let results: Vec<core::sweep::CandidateResult> = candidates
        .par_iter()
        .map(|values| core::sweep::run_candidate(&cfg, &spec, values))
        .collect();
    Ok(json!({
        "replicates": spec.replicates,
        "sims": sims,
        "candidates": candidates,
        "results": results,
    }))
}

/// A/B statistical comparison: same source as wasm's `ab_compare_native`
/// (compare_arms, CRN-paired).
fn ab_compare_native(
    base_yaml: &str,
    cand_yaml: &str,
    metric: &str,
    results_a_json: &str,
    results_b_json: &str,
) -> Result<Value, String> {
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
    let arm_a = parse_results(results_a_json, "base 臂结果")?;
    let arm_b = parse_results(results_b_json, "cand 臂结果")?;
    let comparison = core::experiment::compare_arms(&cfg_a, &cfg_b, key, &arm_a, &arm_b)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(&comparison).map_err(|e| format!("配置错误: {e}"))
}

/// Daily cross-replicate aggregation: same source as wasm's
/// `daily_aggregate_native` (kernel `daily_aggregate_metrics`, SampleStats
/// terms); with replicates < 2 the kernel error passes through verbatim (a
/// single run must not carry a confidence band).
fn daily_aggregate_native(results_json: &str) -> Result<Value, String> {
    let results = parse_results(results_json, "逐日聚合结果")?;
    let aggregation = core::experiment::daily_aggregate_metrics(&results)
        .map_err(|e| format!("配置错误: {e}"))?;
    serde_json::to_value(aggregation).map_err(|e| format!("配置错误: {e}"))
}

/// Run-level KPI summary: the kernel's `MetricKey::ALL` extracted one by one
/// → summarized (mean / sd / CI95). A metric unavailable under the config
/// (gacha / loot unconfigured, too few days) carries the kernel's
/// `unavailable_reason` verbatim on that row — no fabricated numbers.
fn kpi_summary_native(yaml: &str, results_json: &str) -> Result<Value, String> {
    let cfg = load(yaml)?;
    let results = parse_results(results_json, "KPI 汇总结果")?;
    if results.is_empty() {
        return Err("参数错误: results 至少需要 1 份".into());
    }
    let rows: Vec<Value> = core::experiment::MetricKey::ALL
        .iter()
        .map(|k| {
            let values: Vec<f64> = results.iter().filter_map(|m| k.extract(m)).collect();
            if values.is_empty() {
                let reason = k
                    .unavailable_reason(&cfg)
                    .unwrap_or("结果中无该指标的逐 replicate 值");
                json!({ "metric": k.name(), "reason": reason })
            } else {
                let s = core::experiment::summarize(&values);
                json!({
                    "metric": k.name(),
                    "reason": Value::Null,
                    "n": s.n,
                    "mean": s.mean,
                    "sd": s.sd,
                    "ci95_lo": s.ci95_lo,
                    "ci95_hi": s.ci95_hi,
                })
            }
        })
        .collect();
    Ok(json!({ "kpis": rows }))
}

/// Single-axis recommendation: same source as wasm's `sweep_recommend_native`
/// (OAT elasticity + recommended range, computed only from existing candidate
/// results, zero extra simulations; MVP red line: single-parameter axis only).
fn recommend_native(yaml: &str, results_json: &str) -> Result<Value, String> {
    let (cfg, spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    if spec.parameters.len() != 1 {
        return Err(format!(
            "推荐目前只支持单参数轴,sweep 定义了 {} 个参数(多参数联合可行域属后续阶段)",
            spec.parameters.len()
        ));
    }
    check_results_json_size(results_json, "候选结果")?;
    let results: Vec<core::sweep::CandidateResult> = serde_json::from_str(results_json)
        .map_err(|e| format!("参数错误: 候选结果解析失败: {e}"))?;
    let elasticities =
        core::sensitivity::oat_elasticity(&spec, &cfg, &results, core::sensitivity::DEFAULT_DELTA);
    let recommendation = core::recommend::recommend_axis(&spec, &cfg, &results, 0);
    Ok(json!({ "elasticities": elasticities, "recommendation": recommendation }))
}

// —— MCP tool layer (param structs + rmcp macros; field docs are the
// inputSchema descriptions) ——

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ValidateParams {
    /// Full scenario YAML (starts with schema_version: "1", same source as
    /// the CLI validate)
    pub yaml: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RunParams {
    /// Full scenario YAML
    pub yaml: String,
    /// Replicate count (seed of the r-th replicate = base_seed + r); MCP
    /// budget cap 4096
    pub replicates: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PlanSweepParams {
    /// Full experiment YAML (schema_version + scenario + sweep sections)
    pub yaml: String,
    /// Overrides sweep.replicates (coarse-screen semantics); 0 or omitted =
    /// use the value from the experiment file itself
    #[serde(default)]
    #[schemars(default)]
    pub replicates_override: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AnalyzeParams {
    /// Analysis type: ab_compare (two-arm paired comparison) / daily_aggregate
    /// (daily cross-replicate aggregation, 95% CI) / kpi_summary (run-level
    /// KPI summary) / recommend (single-axis recommended range)
    pub analysis: String,
    /// ab_compare: base-arm scenario YAML; kpi_summary: scenario YAML;
    /// recommend: experiment YAML
    #[serde(default)]
    pub base_yaml: Option<String>,
    /// ab_compare: candidate-arm scenario YAML
    #[serde(default)]
    pub cand_yaml: Option<String>,
    /// ab_compare: metric ID (retention_d7 / retention_d3 / win_rate /
    /// gold_per_player / power_p50 / churn_rate / gacha_pulls_to_hit /
    /// loot_gold_per_player)
    #[serde(default)]
    pub metric: Option<String>,
    /// kpi_summary / daily_aggregate / recommend: results JSON array
    /// (sandtable_run's results or plan_sweep's results)
    #[serde(default)]
    pub results_json: Option<Value>,
    /// ab_compare: base-arm results JSON array
    #[serde(default)]
    pub results_a_json: Option<Value>,
    /// ab_compare: candidate-arm results JSON array
    #[serde(default)]
    pub results_b_json: Option<Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CalibrateParams {
    /// Full scenario YAML; calibration only reads local `data_dir` and never
    /// sends observation data outward.
    pub yaml: String,
    /// Local read-only data directory; series.file is relative and must not
    /// escape this directory.
    pub data_dir: String,
    /// Field-mapping YAML: anchors are run-level kernel metric anchors; series
    /// maps the CSV day/value/denominator columns and aggregates by
    /// sum/ratio.
    pub mapping: String,
    /// Replicate count (default 1; with ≥2 the kernel's 95% CI is output),
    /// budget cap 128.
    #[serde(default = "default_calibration_replicates")]
    pub replicates: u32,
}

fn default_calibration_replicates() -> u32 {
    1
}

/// Required string parameter (shared by the ab_compare / kpi_summary /
/// recommend branches).
fn require_str<'a>(v: &'a Option<String>, analysis: &str, what: &str) -> Result<&'a str, String> {
    v.as_deref()
        .ok_or_else(|| format!("参数错误: {analysis} 需要 {what}"))
}

/// Required results JSON parameter (uniformly routed through the serde
/// string deserialization channel).
fn require_json(v: &Option<Value>, analysis: &str, what: &str) -> Result<String, String> {
    v.as_ref()
        .ok_or_else(|| format!("参数错误: {analysis} 需要 {what}"))
        .and_then(|v| {
            serde_json::to_string(v).map_err(|e| format!("参数错误: {what}序列化失败: {e}"))
        })
}

#[derive(Debug, Clone, Default)]
pub struct SandtableMcp;

#[tool_router(server_handler)]
impl SandtableMcp {
    #[tool(
        description = "校验 Sandtable 场景 YAML,返回 config_hash / players / days / schema_version / model_version;配置非法时返回内核错误原文"
    )]
    fn sandtable_validate(
        &self,
        Parameters(ValidateParams { yaml }): Parameters<ValidateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        to_tool_result(validate_config_native(&yaml))
    }

    #[tool(
        description = "运行 Sandtable 仿真:R 个 replicate,返回与 CLI simulate 报告同构的 results(逐 replicate 指标)及 replicate 1 的 days_csv;确定性:同 YAML 同 replicates 逐值一致"
    )]
    fn sandtable_run(
        &self,
        Parameters(RunParams { yaml, replicates }): Parameters<RunParams>,
    ) -> Result<CallToolResult, ErrorData> {
        to_tool_result(run_simulation_native(&yaml, replicates))
    }

    #[tool(
        description = "规划并运行 Sandtable 参数扫描:实验 YAML → 网格候选 → 真跑全部候选(含 PASS/BORDERLINE/FAIL 判定)。返回 {replicates, sims, candidates, results};results 可直接喂给 sandtable_analyze 的 recommend。MCP 预算:候选数 × replicates ≤ 1000 次仿真,更大实验走 CLI"
    )]
    fn sandtable_plan_sweep(
        &self,
        Parameters(PlanSweepParams {
            yaml,
            replicates_override,
        }): Parameters<PlanSweepParams>,
    ) -> Result<CallToolResult, ErrorData> {
        to_tool_result(sweep_run_native(&yaml, replicates_override))
    }

    #[tool(
        description = "Sandtable 结果分析工作台(纯统计,零额外仿真)。analysis=ab_compare: 两臂同指标 CRN 配对比较(需 base_yaml/cand_yaml/metric/results_a_json/results_b_json,results 来自 sandtable_run);analysis=daily_aggregate: 逐日跨 replicate 聚合与 95% CI(需 results_json,replicates ≥ 2);analysis=kpi_summary: 运行级 KPI 汇总表(需 base_yaml=场景 YAML 与 results_json);analysis=recommend: 单参数轴推荐区间(需 base_yaml=实验 YAML 与 results_json=plan_sweep 的 results)"
    )]
    fn sandtable_analyze(
        &self,
        Parameters(AnalyzeParams {
            analysis,
            base_yaml,
            cand_yaml,
            metric,
            results_json,
            results_a_json,
            results_b_json,
        }): Parameters<AnalyzeParams>,
    ) -> Result<CallToolResult, ErrorData> {
        // All branch expressions converge to Result<Value, String>; error text
        // goes through to_tool_result's tool-level error channel (no
        // rewriting in the shell).
        let out: Result<Value, String> = match analysis.as_str() {
            "ab_compare" => {
                let base_yaml = require_str(&base_yaml, &analysis, "base_yaml(基线臂场景 YAML)");
                let cand_yaml = require_str(&cand_yaml, &analysis, "cand_yaml(候选臂场景 YAML)");
                let metric = metric
                    .as_deref()
                    .ok_or_else(|| format!("参数错误: {analysis} 需要 metric"));
                let a = require_json(&results_a_json, &analysis, "results_a_json");
                let b = require_json(&results_b_json, &analysis, "results_b_json");
                match (base_yaml, cand_yaml, metric, a, b) {
                    (Ok(base), Ok(cand), Ok(metric), Ok(a), Ok(b)) => {
                        ab_compare_native(base, cand, metric, &a, &b)
                    }
                    (Err(e), ..)
                    | (_, Err(e), ..)
                    | (_, _, Err(e), ..)
                    | (_, _, _, Err(e), ..)
                    | (_, _, _, _, Err(e)) => Err(e),
                }
            }
            "daily_aggregate" => require_json(&results_json, &analysis, "results_json")
                .and_then(|r| daily_aggregate_native(&r)),
            "kpi_summary" => require_str(&base_yaml, &analysis, "base_yaml(场景 YAML)")
                .and_then(|yaml| {
                    require_json(&results_json, &analysis, "results_json")
                        .and_then(|r| kpi_summary_native(yaml, &r))
                }),
            "recommend" => require_str(&base_yaml, &analysis, "base_yaml(实验 YAML)")
                .and_then(|yaml| {
                    require_json(&results_json, &analysis, "results_json")
                        .and_then(|r| recommend_native(yaml, &r))
                }),
            other => Err(format!(
                "参数错误: 未知分析类型 {other}(可选: ab_compare / daily_aggregate / kpi_summary / recommend)"
            )),
        };
        to_tool_result(out)
    }

    #[tool(
        description = "本地只读数据校准对账:按 mapping 聚合 data_dir 内 CSV 的观测值,运行场景仿真,输出逐锚点 sim/observed 残差与 PASS/FAIL/UNMAPPED 报告。支持运行级 KPI 与 win_rate/gold_per_player/power_p50 逐日锚点;数据只在本地读取,不外发"
    )]
    fn sandtable_calibrate(
        &self,
        Parameters(CalibrateParams {
            yaml,
            data_dir,
            mapping,
            replicates,
        }): Parameters<CalibrateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let input = CalibrationInput {
            yaml,
            data_dir,
            mapping,
            replicates,
        };
        to_tool_result(calibrate_native(&input))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // stdio transport: stdout carries only MCP frames, diagnostics are never
    // printed (silence discipline)
    let service = SandtableMcp.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCEN: &str =
        "schema_version: \"1\"\nscenario: {population: 100, duration: \"5d\", seed: 7}\n";

    fn exp_yaml() -> String {
        "schema_version: \"1\"\nscenario: {population: 100, duration: \"10d\"}\nsweep:\n  replicates: 2\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n  targets:\n    - metric: win_rate\n      min: 0.0\n      max: 1.0\n".into()
    }

    #[test]
    fn validate_rejects_bad_yaml_with_kernel_message() {
        // population=0 trips the kernel validate scale floor; a missing
        // schema is legal (falls back to default config) and must not serve
        // as the counterexample.
        let err = validate_config_native(
            "schema_version: \"1\"\nscenario: {population: 0, duration: \"5d\"}\n",
        )
        .unwrap_err();
        assert!(err.starts_with("配置错误"), "{err}");
    }

    #[test]
    fn run_rejects_zero_and_over_budget_replicates() {
        assert!(run_simulation_native(SCEN, 0)
            .unwrap_err()
            .contains("至少为 1"));
        assert!(run_simulation_native(SCEN, MAX_RUN_REPLICATES + 1)
            .unwrap_err()
            .contains("预算上限"));
    }

    #[test]
    fn run_matches_wasm_contract_shape() {
        let v = run_simulation_native(SCEN, 2).unwrap();
        assert_eq!(v["results"].as_array().unwrap().len(), 2);
        assert!(v["config_hash"].as_str().is_some());
        assert!(v["days_csv"].as_str().unwrap().contains(','));
    }

    #[test]
    fn sweep_runs_all_candidates_and_enforces_budget() {
        let v = sweep_run_native(&exp_yaml(), 0).unwrap();
        assert_eq!(v["sims"], 6);
        assert_eq!(v["results"].as_array().unwrap().len(), 3);

        let big = "schema_version: \"1\"\nscenario: {population: 100, duration: \"10d\"}\nsweep:\n  replicates: 400\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n".to_string();
        let err = sweep_run_native(&big, 0).unwrap_err();
        assert!(err.contains("超出 MCP 预算"), "{err}");
    }

    /// ST-AUD-19 / I-019: the budget account is computed **before** `plan()`
    /// (candidate counting is pure computation, never materialized); the
    /// scale gate is enforced uniformly by load_experiment_str → into_config
    /// → config::validate, overscale is refused at load time (never enters
    /// plan materialization).
    #[test]
    fn sweep_budget_counted_before_plan_and_scale_gated_at_load() {
        // Overscale refused at load time (players over MAX_SIM_DIM)
        let big = "schema_version: \"1\"\nscenario: {population: 1000000, duration: \"1d\"}\nsweep:\n  replicates: 2\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n"
            .to_string();
        let err = sweep_run_native(&big, 0).unwrap_err();
        assert!(err.contains("players"), "{err}");
        // Within scale still passes (under 400k, a one-dimensional small grid)
        let ok = "schema_version: \"1\"\nscenario: {population: 1000, duration: \"30d\"}\nsweep:\n  replicates: 2\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n"
            .to_string();
        assert!(sweep_run_native(&ok, 0).is_ok());
        // candidate_count matches plan's candidate count (same terms on the
        // materialization path)
        let v = sweep_run_native(&exp_yaml(), 0).unwrap();
        assert_eq!(v["candidates"].as_array().unwrap().len(), 3);
    }

    /// ST-AUD-19 / I-019: results_json over the byte cap is refused (there
    /// was previously no cap; one oversized payload could blow up the
    /// process).
    #[test]
    fn analyze_rejects_oversized_results_json() {
        let big = "x".repeat(MAX_RESULTS_JSON_BYTES + 1);
        let err = daily_aggregate_native(&big).unwrap_err();
        assert!(err.contains("超出上限"), "{err}");
        let err = recommend_native(&exp_yaml(), &big).unwrap_err();
        assert!(err.contains("超出上限"), "{err}");
        // A legal size still goes through the parse-error path (not the
        // over-cap error)
        let err = daily_aggregate_native("[]").unwrap_err();
        assert!(!err.contains("超出上限"), "{err}");
    }

    #[test]
    fn analyze_ab_compare_produces_verdict() {
        let arm = |m: i64| format!("{SCEN}model:\n  dungeon:\n    m_attack: {m}\n");
        let a = run_simulation_native(&arm(10), 4).unwrap();
        let b = run_simulation_native(&arm(120), 4).unwrap();
        let v = ab_compare_native(
            &arm(10),
            &arm(120),
            "power_p50",
            &a["results"].to_string(),
            &b["results"].to_string(),
        )
        .unwrap();
        assert!(v["verdict"].is_object() || v["verdict"].is_string(), "{v}");
        assert!(v["diff_mean"].is_number());
    }

    #[test]
    fn analyze_daily_aggregate_requires_two_replicates() {
        let one = run_simulation_native(SCEN, 1).unwrap();
        let err = daily_aggregate_native(&one["results"].to_string()).unwrap_err();
        assert!(!err.is_empty(), "内核错误应透传非空消息");
        let two = run_simulation_native(SCEN, 2).unwrap();
        let v = daily_aggregate_native(&two["results"].to_string()).unwrap();
        assert!(!v["day_stats"].as_array().unwrap().is_empty());
    }

    #[test]
    fn kpi_summary_marks_unavailable_and_reports_available() {
        let run = run_simulation_native(SCEN, 2).unwrap();
        let v = kpi_summary_native(SCEN, &run["results"].to_string()).unwrap();
        let kpis = v["kpis"].as_array().unwrap();
        assert_eq!(kpis.len(), core::experiment::MetricKey::ALL.len());
        let win = kpis.iter().find(|r| r["metric"] == "win_rate").unwrap();
        assert!(win["mean"].is_number());
        // Default config has no gacha / loot: unavailable metrics carry the
        // kernel's reason, no fabricated numbers
        let gacha = kpis
            .iter()
            .find(|r| r["metric"] == "gacha_pulls_to_hit")
            .unwrap();
        assert!(gacha["reason"].is_string(), "{gacha}");
        assert!(gacha["mean"].is_null());
    }

    #[test]
    fn recommend_single_axis_and_rejects_multi() {
        let sweep = sweep_run_native(&exp_yaml(), 0).unwrap();
        let v = recommend_native(&exp_yaml(), &sweep["results"].to_string()).unwrap();
        assert!(v["recommendation"].is_object(), "{v}");
        assert!(v["elasticities"].is_array() || v["elasticities"].is_object());

        let multi = "schema_version: \"1\"\nscenario: {population: 100, duration: \"10d\"}\nsweep:\n  replicates: 2\n  parameters:\n    model.warrior.attack: {min: 90, max: 110, step: 10}\n    model.warrior.defense: {min: 70, max: 90, step: 10}\n".to_string();
        let sweep2 = sweep_run_native(&multi, 0).unwrap();
        let err = recommend_native(&multi, &sweep2["results"].to_string()).unwrap_err();
        assert!(err.contains("单参数轴"), "{err}");
    }

    #[test]
    fn candidates_plan_echo_matches_results_len() {
        let v = sweep_run_native(&exp_yaml(), 3).unwrap();
        assert_eq!(v["replicates"], 3);
        assert_eq!(v["sims"], 9);
        assert_eq!(v["candidates"].as_array().unwrap().len(), 3);
        assert_eq!(v["results"].as_array().unwrap().len(), 3);
    }
}

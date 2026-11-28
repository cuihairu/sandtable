//! Custom KPIs (todo "KPI and templates"): controlled expressions evaluated
//! over the built-in metric whitelist.
//!
//! Three disciplines:
//! - **Validation = compile time.** Expressions go through
//!   [`crate::formula::compile`]'s whitelist (functions / variables / length
//!   / nesting); violations error out and never reach run time.
//! - **Reproducibility = expression text + variable whitelist + definition
//!   version.** The output returns all three together with the aggregation
//!   method; anyone recomputing with the same inputs gets the same result.
//! - **Missing is not filled with 0.** When a replicate's metric is `None`
//!   (gacha/loot unconfigured, etc.), that replicate records `None` and
//!   aggregation uses only real values; no statistical interval for n < 2
//!   (the same red line as
//!   [`crate::experiment::daily_aggregate_metrics`]).

use serde::Serialize;

use crate::experiment::{MetricKey, SampleStats, DAILY_CI_METHOD, DAILY_SD_METHOD};
use crate::formula::{self, Formula};
use crate::metrics::RunMetrics;

/// Custom KPI definition version. Bumped when expression semantics or the
/// variable whitelist change; recorded alongside output.
pub const KPI_SCHEMA_VERSION: &str = "1";

/// Full set of referencable variables = built-in metric names
/// (`MetricKey::name`, same convention as the CSV column names).
pub fn kpi_var_names() -> Vec<&'static str> {
    MetricKey::ALL.iter().map(|key| key.name()).collect()
}

/// Compiled shape: which variables the expression references (declaration
/// order).
#[derive(Debug, Clone, Serialize)]
pub struct CustomKpiShape {
    pub vars: Vec<&'static str>,
    pub used_vars: Vec<&'static str>,
}

/// Validate an expression and return its shape. **Compilation only** — no
/// run-time data touched.
pub fn validate_expression(expression: &str) -> Result<CustomKpiShape, crate::Error> {
    let (formula, vars) = compile_checked(expression)?;
    Ok(CustomKpiShape {
        used_vars: var_names(&formula, &vars),
        vars: vars.into_iter().collect(),
    })
}

/// Single validation entry: whitelist compilation + rejection of constant
/// expressions. Both `validate_expression` and `evaluate` go through it, so
/// the two paths cannot diverge in validation.
fn compile_checked(expression: &str) -> Result<(Formula, Vec<&'static str>), crate::Error> {
    let vars = kpi_var_names();
    let formula = formula::compile(expression, &vars)
        .map_err(|e| crate::Error::Config(format!("KPI 表达式: {e}")))?;
    if formula.var_indices().is_empty() {
        return Err(crate::Error::Config(
            "KPI 表达式未引用任何指标(常量表达式没有可复现的运行口径)".into(),
        ));
    }
    Ok((formula, vars))
}

/// Variable names the expression actually references (declaration order).
fn var_names<'a>(formula: &Formula, vars: &[&'a str]) -> Vec<&'a str> {
    formula
        .var_indices()
        .iter()
        .map(|i| vars[*i as usize])
        .collect()
}

/// Custom KPI evaluation output (directly serializable to the wasm / TS
/// mirror).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CustomKpiOutput {
    /// Expression text. The recompute entry: same expression + vars + version
    /// ⇒ same result.
    pub expression: String,
    /// Full set of referencable variables (declaration order).
    pub vars: Vec<String>,
    /// Variables the expression actually references.
    pub used_vars: Vec<String>,
    /// Per-replicate values; missing metrics or NaN evaluations record
    /// `None`, never 0.
    pub per_replicate: Vec<Option<f64>>,
    /// Number of replicates entering the aggregation.
    pub n_used: usize,
    /// Cross-replicate aggregation. `None` for n < 2 — a single run must not
    /// wear a confidence band. When the whole group's statistics are missing
    /// the key is not emitted (same convention as DailyAggregation's optional
    /// metrics: missing ≠ 0); per-replicate values keep their positions with
    /// nulls for missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<SampleStats>,
    /// KPI definition version and method conventions, reported in the same
    /// column as the numbers.
    pub schema_version: &'static str,
    pub sd_method: &'static str,
    pub ci_method: &'static str,
}

/// Evaluate the expression on every replicate in `results` and aggregate.
///
/// The only difference from built-in metrics is "where the metric comes
/// from": built-ins go through `MetricKey::extract`, custom KPIs through the
/// formula whitelist + the same `RunMetrics`. Both paths share the
/// `MetricKey::ALL` whitelist, so a custom KPI's convention is comparable
/// with built-in metrics.
pub fn evaluate(expression: &str, results: &[RunMetrics]) -> Result<CustomKpiOutput, crate::Error> {
    let (formula, vars) = compile_checked(expression)?;
    let used_var_names = var_names(&formula, &vars);

    let per_replicate: Vec<Option<f64>> = results
        .iter()
        .map(|run| {
            // Check each used_var's extract before evaluating; any None
            // short-circuits to None — NaN must not reach max/min/clamp/
            // div-by-zero paths that could launder it into a finite value.
            if used_var_names.iter().any(|name| {
                MetricKey::ALL
                    .iter()
                    .find(|key| key.name() == *name)
                    .and_then(|key| key.extract(run))
                    .is_none()
            }) {
                return None;
            }
            // Variable order aligned with MetricKey::ALL; missing metrics
            // record NaN and are filtered back to None after evaluation
            let env: Vec<f64> = MetricKey::ALL
                .iter()
                .map(|key| key.extract(run).unwrap_or(f64::NAN))
                .collect();
            let value = formula.eval(&env);
            Some(value).filter(|v| v.is_finite())
        })
        .collect();

    let values: Vec<f64> = per_replicate.iter().flatten().cloned().collect();
    let n_used = values.len();

    Ok(CustomKpiOutput {
        stats: if n_used >= 2 {
            Some(crate::experiment::summarize(&values))
        } else {
            None
        },
        used_vars: used_var_names.into_iter().map(str::to_string).collect(),
        per_replicate,
        n_used,
        schema_version: KPI_SCHEMA_VERSION,
        sd_method: DAILY_SD_METHOD,
        ci_method: DAILY_CI_METHOD,
        expression: expression.to_string(),
        vars: vars.into_iter().map(str::to_string).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(replicate: u32, retention_d7: Option<f64>, win_rate: f64) -> RunMetrics {
        RunMetrics {
            schema_version: crate::SCHEMA_VERSION.to_string(),
            model_version: crate::MODEL_VERSION.to_string(),
            config_hash: format!("rep-{replicate}"),
            replicate,
            seed: replicate as u64,
            players: 40,
            days: 7,
            day1_cohort: 40,
            retention_d1: Some(1.0),
            retention_d3: Some(1.0),
            retention_d7,
            retention_d14: None,
            retention_d30: None,
            churn_total: 0,
            churn_rate_total: 0.05,
            win_rate,
            gold_earned_total: 1000,
            gold_spent_total: 500,
            whale_gold_share: 0.1,
            inflation_daily_mean: 0.0,
            inflation_last: None,
            sink_ratio_mean: 0.5,
            gacha_pulls_to_hit: None,
            loot_gold_per_player: None,
            power_snapshots: vec![],
            cohort_stats: vec![],
            day_stats: vec![],
        }
    }

    fn shape(expr: &str) -> Result<CustomKpiShape, crate::Error> {
        validate_expression(expr)
    }

    #[test]
    fn var_whitelist_is_the_builtin_metric_set() {
        let names = kpi_var_names();
        assert_eq!(
            names,
            MetricKey::ALL.iter().map(|k| k.name()).collect::<Vec<_>>(),
            "自定义 KPI 的变量集必须与内置指标同名同序(口径可比)"
        );
        assert!(names.iter().all(|n| MetricKey::parse(n).is_some()));
    }

    #[test]
    fn validate_reports_used_vars() {
        let s = shape("max(win_rate, retention_d7) + churn_rate * 2").unwrap();
        // Declaration order = MetricKey::ALL order (retention_d7 before
        // win_rate before churn_rate)
        assert_eq!(s.used_vars, vec!["retention_d7", "win_rate", "churn_rate"]);
        assert_eq!(s.vars.len(), MetricKey::ALL.len());
    }

    #[test]
    fn used_vars_are_deduped_and_in_declaration_order() {
        let s = shape("max(win_rate, win_rate) * retention_d7").unwrap();
        assert_eq!(s.used_vars, vec!["retention_d7", "win_rate"]);
    }

    #[test]
    fn validate_rejects_unknown_variable() {
        let err = shape("win_rates * 2").unwrap_err().to_string();
        assert!(err.contains("win_rates"), "未知变量要点名,实得 {err}");
    }

    #[test]
    fn validate_rejects_constant_expression() {
        assert!(
            shape("0.5").is_err(),
            "常量表达式没有可复现的运行口径,必须拒绝"
        );
    }

    #[test]
    fn evaluate_matches_builtin_metric_and_aggregates() {
        let runs = [
            run(0, Some(0.8), 0.5),
            run(1, Some(0.9), 0.6),
            run(2, Some(1.0), 0.7),
        ];
        let out = evaluate("retention_d7", &runs).unwrap();
        assert_eq!(out.per_replicate, vec![Some(0.8), Some(0.9), Some(1.0)]);
        assert_eq!(out.n_used, 3);
        assert!(out.used_vars == vec!["retention_d7"]);

        let built_in: Vec<Option<f64>> = runs
            .iter()
            .map(|r| MetricKey::RetentionD7.extract(r))
            .collect();
        assert_eq!(
            out.per_replicate, built_in,
            "同名表达式必须与内置指标逐值一致"
        );

        let stats = out.stats.as_ref().unwrap();
        let hand = crate::experiment::summarize(&[0.8, 0.9, 1.0]);
        assert_eq!(stats, &hand, "聚合走同一套 n-1 口径");
        assert!(stats.ci95_lo <= stats.mean && stats.mean <= stats.ci95_hi);
    }

    #[test]
    fn evaluate_missing_metric_is_none_not_zero() {
        let runs = [run(0, Some(0.9), 0.6), run(1, Some(0.9), 0.6)];
        let out = evaluate("gacha_pulls_to_hit", &runs).unwrap();
        assert_eq!(out.per_replicate, vec![None, None]);
        assert_eq!(out.n_used, 0);
        assert!(out.stats.is_none(), "无样本不得给统计区间");
    }

    #[test]
    fn evaluate_no_ci_band_on_single_replicate() {
        let runs = [run(0, Some(0.9), 0.6)];
        let out = evaluate("retention_d7", &runs).unwrap();
        assert_eq!(out.n_used, 1);
        assert!(
            out.stats.is_none(),
            "单次运行不得套置信带(与 daily_aggregate 同一红线)"
        );
        assert_eq!(out.per_replicate, vec![Some(0.9)]);
    }

    #[test]
    fn evaluate_non_finite_value_dropped() {
        let runs = [
            run(0, Some(0.9), 0.6),
            run(1, Some(0.9), 0.6),
            run(2, None, 0.7),
        ];
        let out = evaluate("retention_d7 * 1.0", &runs).unwrap();
        assert_eq!(out.n_used, 2);
        let stats = out.stats.as_ref().unwrap();
        assert_eq!(stats.n, 2);
    }

    #[test]
    fn evaluate_carries_definition_version_and_methods() {
        let out = evaluate(
            "retention_d7",
            &[run(0, Some(0.9), 0.6), run(1, Some(0.9), 0.6)],
        )
        .unwrap();
        assert_eq!(out.schema_version, KPI_SCHEMA_VERSION);
        assert_eq!(out.sd_method, DAILY_SD_METHOD);
        assert_eq!(out.ci_method, DAILY_CI_METHOD);
        assert_eq!(out.expression, "retention_d7");
    }

    #[test]
    fn evaluate_rejects_unknown_variable_in_result() {
        let err = evaluate("not_a_metric * 2", &[run(0, Some(0.9), 0.6)])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not_a_metric"),
            "求值路径同样走编译校验,实得 {err}"
        );
    }

    #[test]
    fn missing_used_var_short_circuits_to_none_even_if_formula_would_wash_nan() {
        // gacha_pulls_to_hit is always None in this fixture; the old path
        // laundered NaN into 0.0 via max(...,0) and counted it in n_used
        // (I-016), the new path intercepts before evaluation.
        let out = evaluate("max(gacha_pulls_to_hit, 0)", &[run(0, Some(0.9), 0.6)]).unwrap();
        assert_eq!(out.per_replicate, vec![None]);
        assert_eq!(out.n_used, 0);
    }
}

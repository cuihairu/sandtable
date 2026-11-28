//! Simulation domain (web bindings): the replicates cap + run_simulation
//! (native/wasm entry pair).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use sandtable_core as core;
use serde_json::json;

use crate::validate::load;

/// Replicates cap for a single web experiment (memory boundary; see module
/// doc).
pub const MAX_REPLICATES: u32 = 64;

/// Run a simulation (native pure function): a serialized array of R
/// [`core::metrics::RunMetrics`], field-for-field isomorphic to the
/// `results` of the CLI `simulate` report.json (value-identical for the same
/// seed and config, including day_stats / cohort_stats).
///
/// Also attaches `days_csv`: replicate 1's per-day CSV
/// ([`core::export::day_csv`]), **byte-identical** to the days.csv the CLI
/// `simulate --out` writes (doc ch. 09 contract, locked by the `web_parity`
/// test) — a file exported from the browser can go straight into CLI
/// analysis.
pub fn run_simulation_native(yaml: &str, replicates: u32) -> Result<serde_json::Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    if replicates > MAX_REPLICATES {
        return Err(format!(
            "参数错误: Web 端 replicates 上限 {MAX_REPLICATES}(更大实验走 CLI / 桌面)"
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

/// Run a simulation (wasm entry): returns a JSON string (same shape as [`run_simulation_native`]).
#[wasm_bindgen]
pub fn run_simulation(yaml: &str, replicates: u32) -> Result<JsValue, JsValue> {
    let v = run_simulation_native(yaml, replicates).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

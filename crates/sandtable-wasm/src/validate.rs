//! Validation domain (web bindings): config load and validate (native pure
//! function / wasm entry pairs).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use sandtable_core as core;
use serde_json::json;

pub(crate) fn load(yaml: &str) -> Result<core::config::SimConfig, String> {
    let cfg = core::scenario::load_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    Ok(cfg)
}

/// Validate config (native pure function; wasm wrapper in [`validate_config`]).
///
/// Returns `{config_hash, players, days, schema_version, model_version}`;
/// Err for an invalid config, with the same message as the CLI's exit-code-2
/// stderr.
pub fn validate_config_native(yaml: &str) -> Result<serde_json::Value, String> {
    // The validation channel accepts experiment YAML (sweep / optimize
    // sections stripped): the frontend submission discipline requires that
    // the delivered input snapshot (including the sweep section) be fully
    // validated by the kernel, while execution entries such as
    // run_simulation still go through load_str and accept scenario YAML only.
    let cfg = core::scenario::load_config_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    Ok(json!({
        "config_hash": core::config::config_hash(&cfg),
        "players": cfg.players,
        "days": cfg.days,
        "schema_version": core::SCHEMA_VERSION,
        "model_version": core::MODEL_VERSION,
    }))
}

/// Validate config (wasm entry): returns a JSON string for the frontend's
/// `JSON.parse`.
///
/// Not serde-wasm-bindgen direct-to-object — its JsValue protocol is
/// silently incompatible with newer wasm-bindgen (measured: to_value yields
/// an empty object); strings are the most stable wasm ABI channel.
#[wasm_bindgen]
pub fn validate_config(yaml: &str) -> Result<JsValue, JsValue> {
    let v = validate_config_native(yaml).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

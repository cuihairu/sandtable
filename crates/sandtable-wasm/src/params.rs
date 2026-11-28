//! Parameter read/write domain (web bindings): registry / numeric read /
//! numeric apply (native/wasm entry pairs).

use wasm_bindgen::prelude::*;

// Explicit use wins over the prelude glob (wasm-bindgen exports a core alias; declare it explicitly to shadow back to the core crate)
use sandtable_core as core;
use serde_json::json;

use crate::validate::load;

/// Parameter definition registry (native pure function): the full static
/// `core::registry::all()`, each item exactly {path, kind, default, desc}
/// (WB-03.04). The registry does no config reading, takes no input and
/// cannot fail; desc is the zh source text from the registry — translated
/// names live in the frontend display layer.
pub fn param_registry_native() -> serde_json::Value {
    json!(core::registry::all().cloned().collect::<Vec<_>>())
}

/// Parameter definition registry (wasm entry): JSON string, same shape as [`param_registry_native`].
#[wasm_bindgen]
pub fn param_registry() -> JsValue {
    JsValue::from_str(&param_registry_native().to_string())
}

/// Current-config numeric read (native pure function): after load+validate,
/// walks every numeric registry path via `registry::read_numeric`, returning
/// `{path: effective value}` (WB-03.05).
///
/// - Numeric slots = u32/u64/i64/f64/mix; non-numeric slots (dur/expr/table)
///   are **missing ≠ 0** — their effective form is the config text itself
///   (WB-03.07 write-back contract);
/// - with loot/gacha unconfigured, the value returned is the kernel's real
///   effective default (read_numeric's unwrap_or), not the frontend patching
///   in the registry default;
/// - u64 slots (seed/pity_*) take the lossless channel (WB-03.08): values
///   ≤ 2^53−1 return as JSON numbers; values beyond the JS safe-integer
///   range are expressed **losslessly as decimal strings**, never silently
///   rounded through f64 (the apply side rejects out-of-range values
///   explicitly; see apply_numeric).
pub fn param_values_native(yaml: &str) -> Result<serde_json::Value, String> {
    const MAX_SAFE: u64 = 9_007_199_254_740_991;
    let cfg = load(yaml)?;
    let mut out = serde_json::Map::new();
    for spec in core::registry::all() {
        if let Some(raw) = core::registry::read_u64_raw(&cfg, spec.path) {
            let v = if raw <= MAX_SAFE {
                json!(raw)
            } else {
                json!(raw.to_string())
            };
            out.insert(spec.path.to_string(), v);
            continue;
        }
        if let Ok(v) = core::registry::read_numeric(&cfg, spec.path) {
            out.insert(spec.path.to_string(), json!(v));
        }
    }
    Ok(serde_json::Value::Object(out))
}

/// Current-config numeric read (wasm entry): JSON string, same shape as [`param_values_native`].
#[wasm_bindgen]
pub fn param_values(yaml: &str) -> Result<JsValue, JsValue> {
    let v = param_values_native(yaml).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Numeric parameter apply (native pure function): applies a single numeric
/// edit via kernel addressing `registry::apply_numeric`, then **revalidates**
/// (explicitness contract: e.g. applying rate_mult to a config with loot
/// unconfigured materializes a half-configured loot via get_or_insert; the
/// empty on_victory must error at edit time, not at run time). On success,
/// returns the post-apply config_hash and the read-back value
/// (apply/read mirror proof) (WB-03.06).
///
/// All errors carry the config-error prefix (same channel as
/// validate_config; the frontend's classifyWasmError classifies directly):
/// unknown paths with near-miss suggestions, non-numeric slots
/// (duration/formula/structure tables), invalid types and ranges (negative
/// u32/u64 etc.). u64/seed go through the f64 channel; precision bounds
/// beyond the JS safe integer belong to WB-03.08.
pub fn param_apply_native(yaml: &str, path: &str, value: f64) -> Result<serde_json::Value, String> {
    let mut cfg = load(yaml)?;
    core::registry::apply_numeric(&mut cfg, path, value).map_err(|e| format!("配置错误: {e}"))?;
    core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    let back = core::registry::read_numeric(&cfg, path).map_err(|e| format!("配置错误: {e}"))?;
    Ok(json!({
        "config_hash": core::config::config_hash(&cfg),
        "path": path,
        "value": back,
    }))
}

/// Numeric parameter apply (wasm entry): JSON string, same shape as [`param_apply_native`].
#[wasm_bindgen]
pub fn param_apply(yaml: &str, path: &str, value: f64) -> Result<JsValue, JsValue> {
    let v = param_apply_native(yaml, path, value).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&v)
        .map(|s| JsValue::from_str(&s))
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

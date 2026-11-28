//! Python bindings (scripts/scripting-design.md phase 1: option B extension
//! module).
//!
//! Discipline: **no simulation logic lives here** — pure forwarding to
//! sandtable-core (load → validate → run / sweep / recommend / params
//! read-only), the third thin forwarder over the same kernel as the CLI and
//! wasm bindings; equivalence is locked by the py_parity tests (same config
//! same seed, results equal to the CLI report.json value by value, pytest
//! `tests/`). This crate does not link sandtable-wasm (wasm-bindgen stays
//! out of native crates), the core dependency tree is unchanged, and the
//! wasm32 gate is unaffected.
//!
//! Native form: none of the web-side 64-replicates / 200 budget gates apply
//! (design doc §4: Python appears at experiment granularity, a single call
//! may carry a real experiment); sweep is one full call (candidates run
//! sequentially, same semantics as the CLI), and bigger experiments are
//! steered to the CLI (rayon parallelism).
//!
//! Deviation from the design doc §6 sketch (round record 2026-10-11): `days`
//! is delivered as a `days_csv` string (byte-identical source as the CLI);
//! Arrow zero-copy is deferred to phase 2.
//!
//! Phase 3 (2026-10-11) read-only day hooks: `run_with_day_hook` /
//! `run_str_with_day_hook` call a Python callable once per day, handing over
//! per-player parallel arrays in bulk, read-only and result-preserving,
//! measured per scripts/scripting-perf-report.md (event-level callbacks
//! remain a hard line).

use pyo3::conversion::IntoPyObjectExt;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyDict, PyList, PyString};

use sandtable_core as core;
use serde_json::{json, Value};

/// Python sweep simulation budget (ST-AUD-17/19 / I-017/I-019, same terms
/// as the CLI, doc ch. 12): desktop / experiment granularity, with scale
/// gates handled uniformly by the loader; here we tighten per-candidate
/// resident memory (R × days) and total work (candidates × R × players ×
/// days). The native path previously had no budget gate at all (only the
/// core candidate / replicates caps), and a large R × large days would OOM.
pub const MAX_PY_REPLICATE_DAYS: u64 = 2_000_000;
pub const MAX_PY_SIM_WORK: u64 = 1_000_000_000;

// —— Internal loading (load → validate, isomorphic with the wasm binding) ——

fn load_config(yaml: &str) -> Result<core::config::SimConfig, String> {
    let cfg = core::scenario::load_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    core::config::validate(&cfg).map_err(|e| format!("配置错误: {e}"))?;
    Ok(cfg)
}

// —— native layer (pure functions returning serde_json::Value; thin
// pyfunction wrappers below) ——

/// Run a simulation (native pure function): the serialized array of R
/// replicates' [`core::metrics::RunMetrics`], field-for-field isomorphic
/// with the CLI `simulate` report.json `results` (equal value by value for
/// the same seed and config, locked by py_parity). Also carries `days_csv`
/// (replicate 1's daily CSV, byte-identical to the CLI `simulate --out`
/// on-disk artifact, doc ch. 09 contract).
fn run_simulation_native(yaml: &str, replicates: u32) -> Result<Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    let cfg = load_config(yaml)?;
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

/// The Python-side day hook: bridges [`core::sim::DayHook`] to a Python
/// callable. The bulk handover channel = per-player parallel arrays (once
/// per day); cost per scripts/scripting-perf-report.md (5 columns × 30 days
/// ≈ 20% of baseline, prototype positioning). The first callback exception
/// is stored in `error`, subsequent callbacks are skipped, and it is
/// reported when run ends — never panicking inside the GIL.
struct PyDayHook {
    callback: Py<PyAny>,
    replicate: u32,
    error: Option<String>,
}

impl core::sim::DayHook for PyDayHook {
    fn on_day(&mut self, world: &core::world::World, day: u32) {
        if self.error.is_some() {
            return;
        }
        // Snapshot state first (bulk arrays), then cross the GIL once
        let mut cohort = Vec::with_capacity(world.actors.len());
        let mut level = Vec::with_capacity(world.actors.len());
        let mut power = Vec::with_capacity(world.actors.len());
        let mut gold = Vec::with_capacity(world.actors.len());
        let mut churned = Vec::with_capacity(world.actors.len());
        for a in &world.actors {
            // I-029 · unwrap replaced with hook error reporting: an index
            // anomaly must not panic (a panic across the FFI boundary
            // aborts the host process outright); store in error and report
            // uniformly when run ends
            let idx = match u32::try_from(a.cohort.index()) {
                Ok(i) => i,
                Err(e) => {
                    self.error = Some(format!("cohort 索引超 u32 范围: {e}"));
                    return;
                }
            };
            cohort.push(idx);
            level.push(a.level);
            power.push(a.power);
            gold.push(a.gold);
            churned.push(a.churned);
        }
        let result = Python::attach(|py| -> PyResult<()> {
            let payload = PyDict::new(py);
            payload.set_item("replicate", self.replicate)?;
            payload.set_item("day", day)?;
            payload.set_item("cohort_names", ["casual", "core", "whale"])?;
            payload.set_item("cohort", (&cohort).into_py_any(py)?)?;
            payload.set_item("level", (&level).into_py_any(py)?)?;
            payload.set_item("power", (&power).into_py_any(py)?)?;
            payload.set_item("gold", (&gold).into_py_any(py)?)?;
            payload.set_item("churned", (&churned).into_py_any(py)?)?;
            self.callback.bind(py).call1((payload,))?;
            Ok(())
        });
        if let Err(e) = result {
            self.error = Some(format!("日钩子回调失败(day {day}): {e}"));
        }
    }
}

/// Run with a day hook (native pure function): same shape as
/// [`run_simulation_native`] (each replicate runs with the hook in turn,
/// sequential semantics like the sweep); any day-hook callback exception
/// fails the whole call.
fn run_with_day_hook_native(
    yaml: &str,
    replicates: u32,
    callback: &Bound<'_, PyAny>,
) -> Result<Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    let cfg = load_config(yaml)?;
    let mut results = Vec::with_capacity(replicates as usize);
    for replicate in 0..replicates {
        let mut hook = PyDayHook {
            callback: callback.clone().unbind(),
            replicate,
            error: None,
        };
        let metrics = core::sim::run_with_day_hook(&cfg, replicate, &mut hook);
        if let Some(e) = hook.error {
            return Err(e);
        }
        results.push(metrics);
    }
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

/// Full sweep (native pure function): experiment YAML → plan → run all
/// candidates sequentially (same semantics as the CLI; failed candidates
/// report config_error as usual, never silently). Returns the wasm
/// `sweep_plan` fields + `results` (a [`core::sweep::CandidateResult`] per
/// candidate, with per-metric mean±CI and verdicts). A
/// `replicates_override` > 0 overrides sweep.replicates (coarse-screen
/// semantics, same as the CLI `sweep --replicates`).
fn sweep_run_native(yaml: &str, replicates_override: u32) -> Result<Value, String> {
    let (cfg, mut spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    if replicates_override > 0 {
        spec.replicates = replicates_override;
        spec.validate().map_err(|e| format!("配置错误: {e}"))?;
    }
    // ST-AUD-17/19 / I-017/I-019: the budget account is computed **before**
    // `plan()` (candidate counting is pure calculation, nothing materialized),
    // tightening resident memory (R × days) and total work (candidates × R ×
    // players × days) under the unified sim_work contract; scale gates are
    // handled uniformly by the loader.
    let count = spec
        .candidate_count()
        .map_err(|e| format!("配置错误: {e}"))?;
    let rd = core::sweep::sim_work(1, spec.replicates, 1, cfg.days);
    if rd > MAX_PY_REPLICATE_DAYS {
        return Err(format!(
            "参数错误: replicates × days = {rd} 超出 Python 驻留内存预算 {MAX_PY_REPLICATE_DAYS}(调小 replicates 或 duration)"
        ));
    }
    let work = core::sweep::sim_work(count, spec.replicates, cfg.players, cfg.days);
    if work > MAX_PY_SIM_WORK {
        return Err(format!(
            "参数错误: 总仿真工作量 {work} 超出 Python 预算 {MAX_PY_SIM_WORK}(调小网格 / replicates / population / duration)"
        ));
    }
    let candidates = spec
        .plan(cfg.base_seed)
        .map_err(|e| format!("配置错误: {e}"))?;
    let results: Vec<core::sweep::CandidateResult> = candidates
        .iter()
        .map(|values| core::sweep::run_candidate(&cfg, &spec, values))
        .collect();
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
        "sims": results.len() as u64 * spec.replicates as u64,
        "results": results,
    }))
}

/// Recommendation (native pure function): the sensitivity matrix (OAT
/// elasticity, doc ch. 14) + the single-axis recommended interval (doc
/// ch. 15) — computed only from existing candidate results, zero extra
/// simulations, same source as the CLI `recommend`. MVP hard line: a single
/// parameter axis only.
fn sweep_recommend_native(yaml: &str, results: &Value) -> Result<Value, String> {
    let (cfg, spec) =
        core::scenario::load_experiment_str(yaml).map_err(|e| format!("配置错误: {e}"))?;
    if spec.parameters.len() != 1 {
        return Err(format!(
            "推荐目前只支持单参数轴,sweep 定义了 {} 个参数(多参数联合可行域属后续阶段)",
            spec.parameters.len()
        ));
    }
    let results: Vec<core::sweep::CandidateResult> = serde_json::from_value(results.clone())
        .map_err(|e| format!("参数错误: 候选结果解析失败: {e}"))?;
    let elasticities =
        core::sensitivity::oat_elasticity(&spec, &cfg, &results, core::sensitivity::DEFAULT_DELTA);
    let recommendation = core::recommend::recommend_axis(&spec, &cfg, &results, 0);
    Ok(json!({ "elasticities": elasticities, "recommendation": recommendation }))
}

// —— serde_json::Value ↔ Python objects (hand-written recursion, zero
// extra dependencies) ——
//
// The pyo3/serde feature is not pulled in: the conversion surface is just
// this one pair of functions, and writing it ourselves keeps the semantics
// under control (u64/i64 → int, f64 → float, Null → None; the reverse
// rejects non-string keys and NaN/Inf, which JSON does not support).

fn value_to_py<'py>(py: Python<'py>, v: &Value) -> PyResult<Bound<'py, PyAny>> {
    Ok(match v {
        Value::Null => py.None().into_bound(py),
        Value::Bool(b) => b.into_py_any(py)?.into_bound(py),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.into_py_any(py)?.into_bound(py)
            } else if let Some(u) = n.as_u64() {
                u.into_py_any(py)?.into_bound(py)
            } else {
                // I-029 · expect replaced with an error return: a
                // serde_json Number is in theory always one of i64/u64/f64;
                // on mismatch report ValueError instead of blowing up the
                // process
                n.as_f64()
                    .ok_or_else(|| PyValueError::new_err("JSON 数值无法表示为 f64"))?
                    .into_py_any(py)?
                    .into_bound(py)
            }
        }
        Value::String(s) => s.as_str().into_py_any(py)?.into_bound(py),
        Value::Array(arr) => {
            let list = PyList::empty(py);
            for item in arr {
                list.append(value_to_py(py, item)?)?;
            }
            list.into_any()
        }
        Value::Object(map) => {
            let dict = PyDict::new(py);
            for (k, val) in map {
                dict.set_item(k, value_to_py(py, val)?)?;
            }
            dict.into_any()
        }
    })
}

/// Recursion depth cap (I-029): the same terms as serde_json's default
/// recursion limit (128) — the conversion result must eventually cross the
/// JSON boundary into the kernel, so over-deep nesting could not get
/// through anyway; it is also the termination condition for cyclic
/// references (`l = [l]`), since unbounded recursion would stack-overflow
/// and abort the host process outright, without even time to raise a
/// Python exception.
const MAX_PY_DEPTH: usize = 128;

fn py_to_value(obj: &Bound<'_, PyAny>) -> PyResult<Value> {
    py_to_value_depth(obj, 0)
}

fn py_to_value_depth(obj: &Bound<'_, PyAny>, depth: usize) -> PyResult<Value> {
    if depth > MAX_PY_DEPTH {
        return Err(PyValueError::new_err(format!(
            "嵌套过深(> {MAX_PY_DEPTH} 层,疑似循环引用;JSON 边界同限)"
        )));
    }
    if obj.is_none() {
        return Ok(Value::Null);
    }
    // bool checked before integers: PyBool is not an int subclass and must
    // not pass through; 0/1 must not be swallowed into false/true
    if obj.cast::<PyBool>().is_ok() {
        return Ok(Value::Bool(obj.extract::<bool>()?));
    }
    if let Ok(i) = obj.extract::<i64>() {
        return Ok(Value::from(i));
    }
    // u64 checked separately after i64: Python integers beyond i64 are
    // arbitrary precision; falling to f64 would be lossy
    if let Ok(u) = obj.extract::<u64>() {
        return Ok(Value::from(u));
    }
    if let Ok(f) = obj.extract::<f64>() {
        if !f.is_finite() {
            return Err(PyValueError::new_err("浮点值须有限(JSON 不支持 NaN/Inf)"));
        }
        return Ok(Value::from(f));
    }
    if let Ok(s) = obj.extract::<String>() {
        return Ok(Value::String(s));
    }
    if let Ok(list) = obj.cast::<PyList>() {
        let mut out = Vec::with_capacity(list.len());
        for item in list.iter() {
            out.push(py_to_value_depth(&item, depth + 1)?);
        }
        return Ok(Value::Array(out));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        let mut map = serde_json::Map::new();
        for (k, v) in dict {
            let key = k
                .cast::<PyString>()
                .map_err(|_| PyTypeError::new_err("字典键须为字符串(候选参数按路径寻址)"))?
                .to_str()?
                .to_string();
            map.insert(key, py_to_value_depth(&v, depth + 1)?);
        }
        return Ok(Value::Object(map));
    }
    Err(PyTypeError::new_err(format!(
        "不支持的 Python 类型: {}(仅 dict / list / str / int / float / bool / None)",
        obj.get_type().name()?.to_str()?
    )))
}

// —— Validated config (pyclass): load once, reuse across runs ——

/// Validated config. Fields are read-only: `yaml` (original text, reused
/// by run), `config_hash`, `players`, `days`. run still goes through the
/// same load → validate pure-function path (re-parsing costs µs–ms,
/// negligible against simulation), keeping semantics identical to
/// `run_str`.
#[pyclass]
struct Config {
    #[pyo3(get)]
    yaml: String,
    #[pyo3(get)]
    config_hash: String,
    #[pyo3(get)]
    players: u32,
    #[pyo3(get)]
    days: u32,
}

fn make_config(yaml: &str) -> Result<Config, String> {
    let cfg = load_config(yaml)?;
    Ok(Config {
        yaml: yaml.to_string(),
        config_hash: core::config::config_hash(&cfg),
        players: cfg.players,
        days: cfg.days,
    })
}

// —— Thin pyfunction wrappers (config errors / param errors → ValueError,
// same semantics as CLI exit code 2) ——

/// Read and validate a config file → [`Config`] (file version of `load`;
/// invalid config raises ValueError).
#[pyfunction]
fn load(path: &str) -> PyResult<Config> {
    let yaml = std::fs::read_to_string(path)
        .map_err(|e| PyValueError::new_err(format!("读取失败 {path}: {e}")))?;
    make_config(&yaml).map_err(PyValueError::new_err)
}

/// Read and validate YAML text → [`Config`] (text version of `load`, same
/// name as core `load_str`).
#[pyfunction]
fn load_str(yaml: &str) -> PyResult<Config> {
    make_config(yaml).map_err(PyValueError::new_err)
}

/// Run a simulation → dict `{meta, config_hash, days_csv, results}`.
/// `replicates` defaults to 1 (same as CLI `simulate --replicates`).
#[pyfunction]
#[pyo3(signature = (cfg, replicates = 1))]
fn run<'py>(
    py: Python<'py>,
    cfg: PyRef<'py, Config>,
    replicates: u32,
) -> PyResult<Bound<'py, PyAny>> {
    let yaml = cfg.yaml.clone();
    let v = run_simulation_native(&yaml, replicates).map_err(PyValueError::new_err)?;
    value_to_py(py, &v)
}

/// Run a simulation (YAML text entry) → dict, same shape as [`run`];
/// `replicates` defaults to 1.
#[pyfunction]
#[pyo3(signature = (yaml, replicates = 1))]
fn run_str<'py>(py: Python<'py>, yaml: &str, replicates: u32) -> PyResult<Bound<'py, PyAny>> {
    let v = run_simulation_native(yaml, replicates).map_err(PyValueError::new_err)?;
    value_to_py(py, &v)
}

/// Run a simulation calling the day hook back each day → dict, same shape
/// as [`run`]. `day_callback` receives a payload dict: {replicate, day,
/// cohort_names, cohort, level, power, gold, churned} (the last five are
/// per-player parallel arrays); read-only semantics, result unchanged.
#[pyfunction]
#[pyo3(signature = (cfg, day_callback, replicates = 1))]
fn run_with_day_hook<'py>(
    py: Python<'py>,
    cfg: PyRef<'py, Config>,
    day_callback: Bound<'py, PyAny>,
    replicates: u32,
) -> PyResult<Bound<'py, PyAny>> {
    let yaml = cfg.yaml.clone();
    let v = run_with_day_hook_native(&yaml, replicates, &day_callback)
        .map_err(PyValueError::new_err)?;
    value_to_py(py, &v)
}

/// YAML text entry for running with the day hook, same semantics as
/// [`run_str_with_day_hook`].
#[pyfunction]
#[pyo3(signature = (yaml, day_callback, replicates = 1))]
fn run_str_with_day_hook<'py>(
    py: Python<'py>,
    yaml: &str,
    day_callback: Bound<'py, PyAny>,
    replicates: u32,
) -> PyResult<Bound<'py, PyAny>> {
    let v =
        run_with_day_hook_native(yaml, replicates, &day_callback).map_err(PyValueError::new_err)?;
    value_to_py(py, &v)
}

/// Sweep the experiment file in full → dict `{config_hash, players, days,
/// base_seed, replicates, mode, axes, candidates, targets, sims, results}`.
/// `replicates=0` means no override (use sweep.replicates from the YAML).
#[pyfunction]
#[pyo3(signature = (path, replicates = 0))]
fn sweep<'py>(py: Python<'py>, path: &str, replicates: u32) -> PyResult<Bound<'py, PyAny>> {
    let yaml = std::fs::read_to_string(path)
        .map_err(|e| PyValueError::new_err(format!("读取失败 {path}: {e}")))?;
    let v = sweep_run_native(&yaml, replicates).map_err(PyValueError::new_err)?;
    value_to_py(py, &v)
}

/// Balance recommendation (doc ch. 14/15): sensitivity matrix + single-axis
/// recommended interval, computed only from existing candidate results →
/// dict `{elasticities, recommendation}`. `results` is the `results` list
/// returned by [`sweep`]; MVP hard line is a single parameter axis.
#[pyfunction]
fn recommend<'py>(
    py: Python<'py>,
    path: &str,
    results: &Bound<'py, PyList>,
) -> PyResult<Bound<'py, PyAny>> {
    let yaml = std::fs::read_to_string(path)
        .map_err(|e| PyValueError::new_err(format!("读取失败 {path}: {e}")))?;
    let v = sweep_recommend_native(&yaml, &py_to_value(results)?).map_err(PyValueError::new_err)?;
    value_to_py(py, &v)
}

/// Read-only export of the parameter registry (the static face of CLI
/// `params`) → list[dict] `{path, kind, default, desc}`. Read-only:
/// write-back goes through CLI `params import`.
#[pyfunction]
fn params(py: Python<'_>) -> PyResult<Bound<'_, PyList>> {
    let list = PyList::empty(py);
    for spec in core::registry::all() {
        let item = PyDict::new(py);
        item.set_item("path", spec.path)?;
        item.set_item("kind", format!("{:?}", spec.kind).to_lowercase())?;
        item.set_item("default", spec.default)?;
        item.set_item("desc", spec.desc)?;
        list.append(item)?;
    }
    Ok(list)
}

/// Python module `sandtable_sim` (package name pending verification: PyPI
/// 'sandtable' is taken, docs 17; check candidate names against that
/// chapter's discipline before release).
#[pymodule]
fn sandtable_sim(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(load, m)?)?;
    m.add_function(wrap_pyfunction!(load_str, m)?)?;
    m.add_function(wrap_pyfunction!(run, m)?)?;
    m.add_function(wrap_pyfunction!(run_str, m)?)?;
    m.add_function(wrap_pyfunction!(run_with_day_hook, m)?)?;
    m.add_function(wrap_pyfunction!(run_str_with_day_hook, m)?)?;
    m.add_function(wrap_pyfunction!(sweep, m)?)?;
    m.add_function(wrap_pyfunction!(recommend, m)?)?;
    m.add_function(wrap_pyfunction!(params, m)?)?;
    m.add_class::<Config>()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = "schema_version: '1'\nscenario: {population: 40, duration: '3d', seed: 7}\n";

    const EXP_YAML: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 40, duration: '3d', seed: 7}\n",
        "sweep:\n",
        "  replicates: 2\n",
        "  parameters:\n",
        "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
        "  targets:\n",
        "    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}\n",
    );

    #[test]
    fn load_valid_and_invalid() {
        let cfg = make_config(YAML).unwrap();
        assert_eq!(cfg.players, 40);
        assert_eq!(cfg.days, 3);
        assert_eq!(cfg.config_hash.len(), 64, "SHA-256 hex");

        let err = match make_config(
            "schema_version: '1'\nscenario: {population: 40, duration: '3d'}\nmodel:\n  dungeon:\n    tiers: 0\n",
        ) {
            Ok(_) => panic!("非法配置应被拒绝"),
            Err(e) => e,
        };
        assert!(err.starts_with("配置错误"), "{err}");
    }

    #[test]
    fn run_matches_core_values() {
        let cfg = core::scenario::load_str(YAML).unwrap();
        let v = run_simulation_native(YAML, 2).unwrap();
        let want: Vec<Value> = (0..2u32)
            .map(|r| serde_json::to_value(core::sim::run(&cfg, r)).unwrap())
            .collect();
        assert_eq!(
            v["results"],
            Value::Array(want),
            "results 与 core::sim::run 直序列化逐值一致"
        );
        assert_eq!(
            v["days_csv"].as_str().unwrap(),
            core::export::day_csv(&core::sim::run(&cfg, 0)),
            "days_csv 与 CLI 写盘产物同源同字节"
        );
        assert!(v["meta"]["schema_version"].is_string());

        assert!(run_simulation_native(YAML, 0).is_err());
    }

    #[test]
    fn sweep_full_candidates_and_replicates() {
        let v = sweep_run_native(EXP_YAML, 0).unwrap();
        assert_eq!(v["candidates"].as_array().unwrap().len(), 3);
        assert_eq!(v["results"].as_array().unwrap().len(), 3, "全量:每候选一条");
        assert_eq!(v["replicates"], 2);
        assert_eq!(v["sims"], 6);
        assert!(v["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "ok"));

        // ST-AUD-01: R=1 is a single point, no confidence interval possible;
        // overriding to 1 must be refused (all entries R≥2).
        let e = sweep_run_native(EXP_YAML, 1).unwrap_err();
        assert!(e.contains("replicates 必须 ≥ 2"), "{e}");

        // Config-error candidates are reported as usual, not silently
        // dropped (doc ch. 12): an axis from a registry path with an
        // invalid candidate value (population=0 fails validate) →
        // candidate-level config_error; an unknown path is rejected in
        // bulk at plan time like the CLI, never entering the sweep
        let bad_yaml = EXP_YAML.replace(
            "model.warrior.attack: {min: 90, max: 110, step: 10}",
            "scenario.population: {min: 0, max: 60, step: 30}",
        );
        let bad = sweep_run_native(&bad_yaml, 0).unwrap();
        let statuses: Vec<&str> = bad["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                // status has two shapes: ok is a string, config error is an
                // object (carrying the config_error key)
                if r["status"].is_string() {
                    r["status"].as_str().unwrap()
                } else {
                    "config_error"
                }
            })
            .collect();
        assert!(statuses.contains(&"config_error"), "{statuses:?}");
        assert!(statuses.contains(&"ok"), "{statuses:?}");
    }

    #[test]
    fn recommend_single_axis_multi_rejected() {
        let v = sweep_run_native(EXP_YAML, 0).unwrap();
        let out = sweep_recommend_native(EXP_YAML, &v["results"]).unwrap();
        let rec = &out["recommendation"];
        assert_eq!(rec["param"], "model.warrior.attack");
        assert_eq!(rec["baseline"], 100.0, "默认 attack 基线");
        if rec["interval"].is_array() {
            assert_eq!(rec["interval"].as_array().unwrap().len(), 2, "{rec}");
        } else {
            assert!(rec["interval"].is_null(), "{rec}");
        }
        assert!(rec["confidence"].is_string());
        assert_eq!(
            out["elasticities"].as_array().unwrap().len(),
            core::experiment::MetricKey::ALL.len()
        );

        let two_axis = EXP_YAML.replace(
            "    model.warrior.attack: {min: 90, max: 110, step: 10}\n",
            "    model.warrior.attack: {min: 90, max: 110, step: 10}\n    model.warrior.defense: {min: 60, max: 80, step: 10}\n",
        );
        let e = sweep_recommend_native(&two_axis, &v["results"]).unwrap_err();
        assert!(e.contains("单参数轴"), "{e}");
    }

    #[test]
    fn converter_value_python_roundtrip() {
        Python::initialize();
        Python::attach(|py| {
            let v = json!({"a": 1, "big": 18446744073709551615u64, "f": 1.5,
                           "s": "文本", "b": true, "n": null,
                           "arr": [1, 2.5, "x", false, null],
                           "nest": {"deep": {"k": 42}}});
            let obj = value_to_py(py, &v).unwrap();
            let back = py_to_value(&obj).unwrap();
            assert_eq!(v, back, "往返逐值一致");
        });
    }

    #[test]
    fn converter_rejects_invalid_input() {
        Python::initialize();
        Python::attach(|py| {
            // non-string key
            let dict = PyDict::new(py);
            dict.set_item(1, "x").unwrap();
            assert!(py_to_value(dict.as_any()).is_err());
            // NaN (JSON does not support it)
            let nan = py.eval(c"float('nan')", None, None).unwrap();
            assert!(py_to_value(&nan).is_err());
            // arbitrary object
            let obj = py.eval(c"object()", None, None).unwrap();
            assert!(py_to_value(&obj).is_err());
        });
    }

    /// I-029 · cyclic references and over-deep nesting must raise ValueError
    /// to terminate; unbounded recursion must not blow the host process
    /// stack (the old code stack-overflow-aborted on l=[l]).
    #[test]
    fn converter_rejects_cycles_and_overdeep_nesting() {
        Python::initialize();
        Python::attach(|py| {
            // list self-reference l = [l]
            let list = PyList::empty(py);
            list.append(&list).unwrap();
            let err = py_to_value(list.as_any()).unwrap_err();
            assert!(err.to_string().contains("疑似循环引用"), "{err}");
            // dict self-reference d["k"] = d
            let dict = PyDict::new(py);
            dict.set_item("k", &dict).unwrap();
            assert!(py_to_value(dict.as_any()).is_err());
            // mutual reference a = [b], b = {"x": a}
            let a = PyList::empty(py);
            let b = PyDict::new(py);
            b.set_item("x", &a).unwrap();
            a.append(&b).unwrap();
            assert!(py_to_value(a.as_any()).is_err());
            // legal deep nesting (= the cap of 128 levels) still passes: the
            // termination condition is > the cap
            let mut cur: Bound<'_, PyAny> = PyList::empty(py).into_any();
            for _ in 0..MAX_PY_DEPTH {
                let outer = PyList::empty(py);
                outer.append(&cur).unwrap();
                cur = outer.into_any();
            }
            let ok = py_to_value(&cur).unwrap();
            let mut depth = 0;
            let mut v = &ok;
            while let Value::Array(inner) = v {
                depth += 1;
                if inner.is_empty() {
                    break;
                }
                v = &inner[0];
            }
            assert_eq!(depth, MAX_PY_DEPTH + 1, "合法深嵌套不得误伤");
        });
    }

    #[test]
    fn params_nonempty_with_fields() {
        Python::initialize();
        Python::attach(|py| {
            let list = params(py).unwrap();
            assert!(list.len() >= 50, "注册表 {}", list.len());
            let first = list.get_item(0).unwrap();
            let dict = first.cast::<PyDict>().unwrap();
            for key in ["path", "kind", "default", "desc"] {
                assert!(dict.get_item(key).unwrap().is_some(), "{key} 缺失");
            }
        });
    }

    #[test]
    fn day_hook_payload_matches_day_stats() {
        Python::initialize();
        Python::attach(|py| {
            let seen = PyList::empty(py);
            let locals = PyDict::new(py);
            locals.set_item("seen", &seen).unwrap();
            let cb = py
                .eval(c"(lambda p: seen.append(p))", Some(&locals), None)
                .unwrap();

            let v = run_with_day_hook_native(YAML, 2, cb.as_any()).unwrap();

            // read-only: results equal value by value to the hook-less run
            let base = run_simulation_native(YAML, 2).unwrap();
            assert_eq!(v["results"], base["results"], "日钩子不得改变结果");

            let cfg = core::scenario::load_str(YAML).unwrap();
            for payload in seen.iter() {
                let p = payload.cast::<PyDict>().unwrap();
                let replicate: u32 = p.get_item("replicate").unwrap().unwrap().extract().unwrap();
                let day: u32 = p.get_item("day").unwrap().unwrap().extract().unwrap();
                assert_eq!(
                    p.get_item("cohort_names").unwrap().unwrap().to_string(),
                    "['casual', 'core', 'whale']"
                );
                let gold: Vec<i64> = p.get_item("gold").unwrap().unwrap().extract().unwrap();
                assert_eq!(gold.len(), cfg.players as usize, "逐玩家一条");
                let supply: i64 = v["results"][replicate as usize]["day_stats"][(day - 1) as usize]
                    ["gold_supply"]
                    .as_i64()
                    .unwrap();
                assert_eq!(
                    gold.iter().sum::<i64>(),
                    supply,
                    "rep {replicate} day {day} 金币守恒对账"
                );
            }
            // per-replicate day sequence 1..=days, replicates × days calls total
            let n = cfg.days as usize;
            let mut order = Vec::new();
            for payload in seen.iter() {
                let p = payload.cast::<PyDict>().unwrap();
                order.push((
                    p.get_item("replicate")
                        .unwrap()
                        .unwrap()
                        .extract::<u32>()
                        .unwrap(),
                    p.get_item("day")
                        .unwrap()
                        .unwrap()
                        .extract::<u32>()
                        .unwrap(),
                ));
            }
            let want: Vec<(u32, u32)> = (0..2u32)
                .flat_map(|r| (1..=cfg.days).map(move |d| (r, d)))
                .collect();
            assert_eq!(order, want);
            assert_eq!(seen.len(), 2 * n);
        });
    }

    #[test]
    fn day_hook_callback_error_surfaces() {
        Python::initialize();
        Python::attach(|py| {
            let cb = py.eval(c"(lambda p: 1 / 0)", None, None).unwrap();
            let e = run_with_day_hook_native(YAML, 1, cb.as_any()).unwrap_err();
            assert!(e.contains("日钩子回调失败"), "{e}");
            assert!(e.contains("ZeroDivisionError"), "{e}");
            assert!(
                run_with_day_hook_native(YAML, 0, cb.as_any()).is_err(),
                "replicates 0 拒绝"
            );
        });
    }
}

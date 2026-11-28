//! Simulation command domain (desktop shell): long-task progress events /
//! cancellation token registry / sweep budget gate / per-replicate
//! simulation commands (run_simulation / cancel_run). Progress granularity
//! deliberately lands at replicate boundaries (the kernel has no mid-run
//! exit surface; simulation semantics are untouched).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::ipc::Channel;
use tauri::State;

use crate::model::load;

/// Long-task progress event: `done` / `total` are replicate counts (same
/// convention as CLI `--replicates`); the frontend draws its progress bar
/// from them.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct ProgressEvent {
    pub(crate) done: u32,
    pub(crate) total: u32,
}

/// Desktop replicates cap (ST-AUD-11 / I-011): aligned with WASM
/// `MAX_REPLICATES=64`. Previously the desktop had no gate, so
/// `invoke("run_simulation", {replicates: 4294967295})` immediately
/// requested tens of GB via Vec::with_capacity; a failed allocation aborted
/// the process (uncatchable).
pub(crate) const MAX_REPLICATES: u32 = 64;

/// Simulation budget for desktop sweep / optimization (ST-AUD-17/19 /
/// I-017/I-019, same convention as the CLI, doc ch. 12): the scale gate is
/// enforced by the loader; here we tighten per-candidate resident memory
/// (R × days, each replicate holding days DayStats) and total work
/// (candidates × R × players × days). Native desktop previously relied only
/// on the core candidate / replicates caps as a fallback, and large R ×
/// large days could still OOM.
pub(crate) const MAX_DESKTOP_REPLICATE_DAYS: u64 = 2_000_000;
pub(crate) const MAX_DESKTOP_SIM_WORK: u64 = 1_000_000_000;

/// Shared budget gate for sweep / optimization: resident memory
/// (R × days) + total work (unified accounting in
/// [`sandtable_core::sweep::sim_work`]); over the limit returns Err (error
/// text byte-identical to the CLI).
pub(crate) fn check_sweep_budget(
    candidates: usize,
    replicates: u32,
    players: u32,
    days: u32,
) -> Result<(), String> {
    let rd = sandtable_core::sweep::sim_work(1, replicates, 1, days);
    if rd > MAX_DESKTOP_REPLICATE_DAYS {
        return Err(format!(
            "参数错误: replicates × days = {rd} 超出驻留内存预算 {MAX_DESKTOP_REPLICATE_DAYS}(调小 replicates 或 duration)"
        ));
    }
    let work = sandtable_core::sweep::sim_work(candidates, replicates, players, days);
    if work > MAX_DESKTOP_SIM_WORK {
        return Err(format!(
            "参数错误: 总仿真工作量 {work} 超出预算 {MAX_DESKTOP_SIM_WORK}(调小网格 / replicates / population / duration)"
        ));
    }
    Ok(())
}

/// Cancellation token: the active task polls at replicate boundaries.
pub(crate) type CancelFlag = Arc<AtomicBool>;

/// Active long-task registry: the desktop recognizes only one active token
/// at a time (`run_simulation`); cancellation needs no task id, the
/// frontend's `cancel_run` can always hit it.
#[derive(Default)]
pub(crate) struct TaskRegistry(Mutex<Option<CancelFlag>>);

impl TaskRegistry {
    /// Register a new token (replacing any stale token — if a previous task
    /// panicked without cleanup, it must not block a new one).
    pub(crate) fn register(&self) -> CancelFlag {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let flag = Arc::new(AtomicBool::new(false));
        *slot = Some(flag.clone());
        flag
    }

    /// Finish and clean up; returns the removed token (tests assert the
    /// registration lifecycle with this).
    pub(crate) fn take(&self) -> Option<CancelFlag> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Set the active token; a no-op when there is no active task. Returns
    /// whether a task was hit.
    pub(crate) fn cancel_active(&self) -> bool {
        let slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match &*slot {
            Some(flag) => {
                flag.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }
}

/// Run per replicate: check the cancellation token before each replicate
/// starts and emit one progress report after it finishes. Cancellation
/// returns Err and produces no partial results — results with too few
/// replicates fail the experiment-layer aggregation convention (CI₉₅ is
/// computed from the replicate count), so missing is better than wrong.
pub(crate) fn run_replicates(
    cfg: &sandtable_core::config::SimConfig,
    replicates: u32,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(u32),
) -> Result<Vec<sandtable_core::metrics::RunMetrics>, String> {
    // ST-AUD-11: no longer pre-allocating with_capacity (a huge cap aborts
    // directly); push on demand instead.
    let mut results = Vec::new();
    for r in 0..replicates {
        if cancel.load(Ordering::Relaxed) {
            return Err(format!("已取消: 完成 {r}/{replicates} replicate"));
        }
        results
            .try_reserve(1)
            .map_err(|e| format!("结果缓冲分配失败: {e}"))?;
        results.push(sandtable_core::sim::run(cfg, r));
        progress(r + 1);
    }
    Ok(results)
}

/// Simulation command body: `{meta, config_hash, days_csv, results}`;
/// field-by-field isomorphic with wasm run_simulation_native, and
/// days_csv is byte-identical to CLI simulate --out.
pub(crate) fn run_simulation_impl(
    yaml: &str,
    replicates: u32,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(u32),
) -> Result<serde_json::Value, String> {
    if replicates == 0 {
        return Err("参数错误: replicates 至少为 1".into());
    }
    if replicates > MAX_REPLICATES {
        return Err(format!(
            "参数错误: 桌面 replicates 上限 {MAX_REPLICATES}(更大实验走 CLI)"
        ));
    }
    let cfg = load(yaml)?;
    let results = run_replicates(&cfg, replicates, cancel, progress)?;
    Ok(serde_json::json!({
        "meta": {
            "schema_version": sandtable_core::SCHEMA_VERSION,
            "model_version": sandtable_core::MODEL_VERSION,
        },
        "config_hash": sandtable_core::config::config_hash(&cfg),
        "days_csv": sandtable_core::export::day_csv(&results[0]),
        "results": results,
    }))
}

/// Run simulation (async long task): heavy CPU work runs on a
/// spawn_blocking thread, keeping the main thread / async runtime free;
/// per-replicate progress is pushed to the frontend over the `onProgress`
/// Channel, cancellation goes through `cancel_run` (effective at replicate
/// boundaries). A Channel cannot be wrapped in Option (not Deserialize —
/// it can only be a bare command argument), so onProgress is mandatory;
/// the sole frontend caller updates in sync.
#[tauri::command]
pub(crate) async fn run_simulation(
    yaml: String,
    replicates: u32,
    on_progress: Channel<ProgressEvent>,
    state: State<'_, TaskRegistry>,
) -> Result<serde_json::Value, String> {
    let flag = state.register();
    let total = replicates;
    let out = tauri::async_runtime::spawn_blocking(move || {
        let mut emit = Box::new(move |done| {
            let _ = on_progress.send(ProgressEvent { done, total });
        });
        run_simulation_impl(&yaml, replicates, &flag, &mut emit)
    })
    .await
    .unwrap_or_else(|e| Err(format!("仿真任务被中断: {e}")));
    state.take();
    out
}

/// Cancel the active long task (`run_simulation`); effective at replicate
/// boundaries, a no-op if the task already finished or none is running.
/// Returns whether an active task was hit (the frontend shows a hint
/// accordingly).
#[tauri::command]
pub(crate) fn cancel_run(state: State<'_, TaskRegistry>) -> bool {
    state.cancel_active()
}

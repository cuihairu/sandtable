//! Scripting layer phase 3, first batch: measured performance baseline for
//! day-level-chunk callbacks (data source for the design draft §7 acceptance
//! gate of "performance measurement report before any ruling").
//!
//! Three primitives are measured, all through the real channel (real pyo3
//! crossing, real core::sim::run):
//! 1. Baseline throughput: single pure-Rust simulation run time (three
//!    shapes, release);
//! 2. Fixed crossing cost: empty attach, argument-less Python call (the
//!    fixed per-day cost of a callback);
//! 3. Bulk exchange: creating/consuming a Python list from an n-player
//!    observation-face vector (the variable cost of a per-player batch
//!    chunk), with an as.asarray comparison when numpy is present.
//!
//! Prints a markdown table to stdout; numbers and derivations go into
//! `scripts/scripting-perf-report.md`.
//! Run (from repo root):
//!   cargo run -p sandtable-python --release --example perf_chunk
//! Methodology: each item takes min (over repeats) — the report terms it
//! "fastest case", conservative for the "callbacks are viable" conclusion
//! (real callbacks can only be slower); machine and Python version are
//! recorded with the output, numbers carry no cross-machine promises.

use std::hint::black_box;
use std::time::Instant;

use pyo3::conversion::IntoPyObjectExt;
use pyo3::prelude::*;

use sandtable_core as core;

/// Run `f` repeatedly and return the average per-call time (ns). The outer
/// loop takes the min over `repeats` rounds to shave scheduler noise; the
/// report term = fastest case (conservative for the "callbacks are viable"
/// conclusion).
fn time_ns_min(repeats: u32, iters: u32, mut f: impl FnMut()) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..repeats {
        let t = Instant::now();
        for _ in 0..iters {
            f();
        }
        let per = t.elapsed().as_nanos() as f64 / f64::from(iters);
        best = best.min(per);
    }
    best
}

/// Single simulation run time (ms), min over `repeats`.
fn run_ms(cfg: &core::config::SimConfig, replicate: u32, repeats: u32) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..repeats {
        let t = Instant::now();
        black_box(core::sim::run(cfg, replicate));
        best = best.min(t.elapsed().as_secs_f64() * 1e3);
    }
    best
}

fn main() -> PyResult<()> {
    Python::initialize();

    // —— 1. Baseline throughput (pure Rust, no Python) ——
    // 10k×30 is the doc's reference shape (docs 01: ~0.5 s per run, release).
    println!("## baseline (release, min of repeats)");
    println!("| players | days | repeats | per-run ms |");
    println!("| --- | --- | --- | --- |");
    let shapes = [(200u32, 10u32, 20u32), (1_000, 30, 5), (10_000, 30, 2)];
    let mut baseline_ms = Vec::new();
    for &(players, days, reps) in &shapes {
        let cfg = core::config::SimConfig {
            players,
            days,
            ..core::config::SimConfig::default()
        };
        let ms = run_ms(&cfg, 0, reps);
        baseline_ms.push(ms);
        println!("| {players} | {days} | {reps} | {ms:.1} |");
    }

    Python::attach(|py| -> PyResult<()> {
        println!("python: {}", pyo3::Python::version_str().trim_end());

        // —— 2. Fixed crossing cost ——
        // Empty attach: the GIL enter/exit every day callback must pass through.
        println!("## crossing primitives");
        println!("| primitive | iters | per-op ns |");
        println!("| --- | --- | --- |");
        let attach_ns = time_ns_min(5, 200_000, || {
            Python::attach(|_py| {});
        });
        println!("| attach(empty) | 200000 | {attach_ns:.0} |");

        // Argument-less call: empty-bodied lambda, measuring pure call-protocol
        // overhead (added to the empty attach = the fixed cost of "one
        // argument-less callback per day").
        let noop = py.eval(c"(lambda: None)", None, None)?;
        let call_ns = time_ns_min(5, 50_000, || {
            black_box(noop.call0().unwrap());
        });
        println!("| noop call0 | 50000 | {call_ns:.0} |");

        // —— 3. Bulk exchange: n-player observation face (Vec<f64> → list),
        // once per day ——
        // Consumption goes through builtins.sum for a real traversal — not
        // the fake "create then discard" channel.
        println!("## batch exchange (per day)");
        println!("| n (players) | iters | create list ns | create + sum ns | numpy asarray ns |");
        println!("| --- | --- | --- | --- | --- |");
        let sum_fn = py.import("builtins")?.getattr("sum")?;
        let np = py.import("numpy").ok();
        let mut derived: Vec<String> = Vec::new();
        let mut derived_multi: Vec<String> = Vec::new();
        for &(players, days, base_idx) in &[(1_000u32, 30u32, 1usize), (10_000, 30, 2usize)] {
            let iters = if players == 1_000 { 2_000 } else { 500 };
            let data: Vec<f64> = (0..players).map(|i| (i % 977) as f64).collect();
            let create_ns = time_ns_min(5, iters, || {
                black_box((&data).into_py_any(py).unwrap());
            });
            let consume_ns = time_ns_min(5, iters, || {
                let list: Py<PyAny> = (&data).into_py_any(py).unwrap();
                let obj = list.bind(py);
                black_box(sum_fn.call1((obj,)).unwrap());
            });
            let np_ns = np.as_ref().map_or(f64::NAN, |np| {
                time_ns_min(5, iters, || {
                    let list: Py<PyAny> = (&data).into_py_any(py).unwrap();
                    let obj = list.bind(py);
                    black_box(np.getattr("asarray").unwrap().call1((obj,)).unwrap());
                })
            });
            println!("| {players} | {iters} | {create_ns:.0} | {consume_ns:.0} | {np_ns:.0} |");

            // Multi-column payload: the hook's default observation face is 5
            // columns (cohort/level/power/gold/churned), one full handover per
            // day; exchange scales linearly, but the full payload is reported
            // honestly at 5 columns.
            let cols: Vec<Vec<f64>> = (0..5u64)
                .map(|c| {
                    (0..u64::from(players))
                        .map(|i| ((i + c) % 977) as f64)
                        .collect()
                })
                .collect();
            let multi_ns = time_ns_min(5, iters, || {
                let lists: Vec<Py<PyAny>> =
                    cols.iter().map(|v| v.into_py_any(py).unwrap()).collect();
                for l in &lists {
                    black_box(sum_fn.call1((l.bind(py),)).unwrap());
                }
            });
            let multi_pct = 100.0 * f64::from(days) * (attach_ns + call_ns + multi_ns)
                / (baseline_ms[base_idx] * 1e6);
            derived_multi.push(format!(
                "| {players} | 5 | {multi_ns:.0} | {multi_pct:.2}% |"
            ));

            // Derived rows are collected first; the derived table prints after
            // the loop
            let baseline_ns = baseline_ms[base_idx] * 1e6;
            let fixed = attach_ns + call_ns;
            let noop_pct = 100.0 * f64::from(days) * fixed / baseline_ns;
            let xchg_pct = 100.0 * f64::from(days) * (fixed + consume_ns) / baseline_ns;
            derived.push(format!(
                "| {players} | {days} | {:.1} | {noop_pct:.2}% | {xchg_pct:.2}% |",
                baseline_ms[base_idx]
            ));
        }
        if np.is_none() {
            println!();
            println!("(numpy 不在环境,asarray 列为 NaN)");
        }

        // —— 4. Derived: overhead share of a day-level chunk over a full
        // 30-day run ——
        // Fixed cost = attach + call0; variable cost = exchange + consume.
        println!();
        println!("## derived: day-level chunk overhead over a 30-day run");
        println!("| players | days | baseline ms | noop-only % | exchange + consume % |");
        println!("| --- | --- | --- | --- | --- |");
        for row in &derived {
            println!("{row}");
        }
        println!();
        println!("## derived: 5-column payload (full hook face) over a 30-day run");
        println!("| players | cols | create+sum per day ns | exchange % |");
        println!("| --- | --- | --- | --- |");
        for row in &derived_multi {
            println!("{row}");
        }

        Ok(())
    })?;

    Ok(())
}

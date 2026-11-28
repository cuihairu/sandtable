// sandtable desktop shell (Phase 7, decided 2026-10-10: Linux native first):
// Tauri 2 shell + direct sandtable-core path dependency — native simulation,
// never crossing the wasm boundary.
// The command surface carries no simulation semantics: load (errors surface
// as-is) → simulate per replicate → results serialized isomorphic to CLI
// report.json / wasm run_simulation_native's results.
// Long tasks (run_simulation) use async commands + spawn_blocking: progress
// is reported per replicate over a Channel, and the cancellation token is
// honored at replicate boundaries (the kernel has no mid-run exit surface;
// the granularity deliberately sits between replicates, simulation semantics
// untouched). Auto-updater and signing certificates were deliberately
// deferred per decision. Native has no WASM 64-replicates / 200 budget gate —
// bigger experiments are the desktop's whole point (doc ch. 09 boundary).
// Commands are split by domain: model (config / KPI / params) / sim
// (simulation + progress + cancel) / sweep / optimize / query (DuckDB) /
// window; this file keeps only the run() entry and command-surface
// integration tests.
mod model;
mod optimize;
mod query;
mod sim;
mod sweep;
mod window;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(sim::TaskRegistry::default())
        .invoke_handler(tauri::generate_handler![
            model::validate_config,
            model::param_registry,
            model::param_values,
            model::param_apply,
            model::kpi_availability,
            model::kpi_validate,
            model::kpi_eval,
            model::metric_dictionary,
            model::ab_compare,
            model::daily_aggregate,
            sim::run_simulation,
            sim::cancel_run,
            sweep::sweep_plan,
            sweep::sweep_candidate,
            sweep::sweep_recommend,
            optimize::optimize,
            optimize::surrogate_train,
            optimize::surrogate_predict,
            query::query,
        ])
        .setup(|app| {
            window::main_window(app.handle())?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// The main window is built here instead of auto-created by
/// tauri.conf.json: the download interception must be attached on the
/// WebviewBuilder — once the configured window exists it cannot be retrofitted.
/// With no decide-destination reply WebKitGTK cancels the download outright,
/// so the frontend's blob-anchor download silently dies on desktop (docs 18
/// Phase 7 checklist step 6). Zoom in/out is left to the WebView itself:
/// Windows uses WebView2's IsZoomControlEnabled; macOS/Linux inject
/// Ctrl/Cmd + - = + / 0 plus Ctrl+wheel multi-path zoom (20% steps, 0.2–10).
/// The polyfill callback's plugin:webview|set_webview_zoom needs the main
/// window capabilities to allow core:webview:allow-set-webview-zoom; without
/// the permission the zoom keys silently die on Linux/macOS.
#[cfg(test)]
mod tests {
    // Commands live in the domain modules: tests glob-import per domain.
    // The command macro's hidden __cmd__ item cannot be re-imported by use
    // (explicit imports hit E0255); the glob brings only ordinary items, no
    // conflict.
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tauri::ipc::{Channel, InvokeResponseBody};
    use tauri::Manager;

    use crate::model::*;
    use crate::optimize::*;
    use crate::query::*;
    use crate::sim::*;
    use crate::sweep::*;
    use crate::window::*;

    fn fresh_flag() -> CancelFlag {
        Arc::new(AtomicBool::new(false))
    }

    const YAML: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 40, duration: '3d', seed: 7}\n",
    );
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
    const OPT_YAML: &str = concat!(
        "schema_version: '1'\n",
        "scenario: {population: 20, duration: '3d', seed: 42}\n",
        "optimize:\n",
        "  mode: evolutionary\n",
        "  population: 4\n",
        "  generations: 2\n",
        "  elite: 1\n",
        "  mutation_rate: 0.3\n",
        "  mutation_scale: 0.2\n",
        "  replicates: 2\n",
        "  parameters:\n",
        "    model.warrior.attack: {min: 20, max: 200}\n",
        "  targets:\n",
        "    - {metric: churn_rate, min: 0.0, max: 1.0, kind: hard}\n",
        "  objective:\n",
        "    metric: win_rate\n",
        "    direction: maximize\n",
    );

    /// The main window builds under a mock runtime, with download
    /// interception and the zoom switch on the same "main" window (the mock
    /// runtime does not record window attributes; the zoom switch itself is
    /// guarded by desktop_capabilities_allow_webview_zoom).
    #[test]
    fn main_window_builds_with_zoom_hotkeys() {
        let app = tauri::test::mock_app();
        let w = main_window(app.handle()).unwrap();
        assert_eq!(w.label(), "main");
    }

    /// macOS/Linux multi-path zoom is an init script; the
    /// plugin:webview|set_webview_zoom callback needs the main window
    /// capabilities to allow it — with the permission lost the zoom keys
    /// silently die, so this test catches it.
    #[test]
    fn desktop_capabilities_allow_webview_zoom() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert_eq!(v["windows"], serde_json::json!(["main"]));
        let perms = v["permissions"].as_array().unwrap();
        assert!(
            perms.contains(&serde_json::json!("core:webview:allow-set-webview-zoom")),
            "主窗未放行 webview 缩放权限"
        );
    }

    /// Windows icon-chain regression guard: the exe resource,
    /// ARPPRODUCTICON, and Start Menu shortcut icons all come from
    /// icons/icon.ico in bundle.icon (the upstream WiX template weaves it in
    /// via {{icon_path}}); NSIS and Linux take their own png/icns. The
    /// config references must exist on disk — a missing file only explodes
    /// at the Windows packaging leg, unverifiable locally; the ico must
    /// include 256×256, since without the large sizes Win10/11's large icon
    /// slots come out blurry.
    #[test]
    fn windows_bundle_icon_chain_is_complete() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let conf: serde_json::Value =
            serde_json::from_reader(std::fs::File::open(dir.join("tauri.conf.json")).unwrap())
                .unwrap();
        let icons = conf["bundle"]["icon"].as_array().unwrap();
        let names: Vec<String> = icons
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert!(
            names.iter().any(|n| n.ends_with("icon.ico")),
            "Windows 面必须引用 icon.ico"
        );
        for n in &names {
            assert!(dir.join(n).is_file(), "bundle.icon 引用的 {n} 不在盘上");
        }

        let b = std::fs::read(dir.join("icons/icon.ico")).unwrap();
        assert_eq!(u16::from_le_bytes([b[0], b[1]]), 0, "ICO 保留位");
        assert_eq!(u16::from_le_bytes([b[2], b[3]]), 1, "必须是图标类型");
        let count = u16::from_le_bytes([b[4], b[5]]) as usize;
        assert!(count >= 4, "多尺寸 ICO");
        let mut dims = std::collections::BTreeSet::new();
        for i in 0..count {
            let e = &b[6 + i * 16..6 + (i + 1) * 16];
            let dim = |v: u8| -> u32 {
                if v == 0 {
                    256
                } else {
                    v as u32
                }
            };
            assert_eq!(dim(e[0]), dim(e[1]), "各尺寸必须方形");
            assert_eq!(u16::from_le_bytes([e[6], e[7]]), 32, "各尺寸 32bpp");
            let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
            let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
            assert!(
                off + size <= b.len(),
                "ICO 目录项越界(off={off} size={size})"
            );
            dims.insert(dim(e[0]));
        }
        for need in [16u32, 32, 48, 256] {
            assert!(dims.contains(&need), "ICO 缺 {need}×{need} 尺寸");
        }
    }

    #[test]
    fn validate_valid_and_invalid() {
        let v = validate_config(YAML.into()).unwrap();
        assert_eq!(v["players"], 40);
        assert_eq!(v["days"], 3);
        assert!(v["config_hash"].as_str().unwrap().len() == 64);
        assert!(validate_config(
            "schema_version: '1'\nscenario: {population: 40, duration: '3d'}\nmodel:\n  dungeon:\n    tiers: 0\n".into()
        )
        .unwrap_err()
        .starts_with("配置错误"));
    }

    #[test]
    fn ab_compare_matches_kernel_semantics() {
        let cand = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 7}\n",
            "model:\n  warrior: {attack: 250}\n",
        );
        let a = run_simulation_impl(YAML, 4, &fresh_flag(), &mut |_| {}).unwrap();
        let b = run_simulation_impl(cand, 4, &fresh_flag(), &mut |_| {}).unwrap();
        let v = ab_compare(
            YAML.into(),
            cand.into(),
            "win_rate".into(),
            a["results"].to_string(),
            b["results"].to_string(),
        )
        .unwrap();
        assert_eq!(v["metric"], "win_rate");
        assert_eq!(v["arm_a"]["n"], 4);
        assert!(["BHigher", "AHigher", "NoDifference"].contains(&v["verdict"].as_str().unwrap()));
        // Error channel: unknown metric is a parameter error; seed mismatch
        // is a config error (isomorphic with wasm)
        assert!(ab_compare(
            YAML.into(),
            YAML.into(),
            "winrate".into(),
            a["results"].to_string(),
            a["results"].to_string(),
        )
        .unwrap_err()
        .starts_with("参数错误"));
        let other_seed = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 9}\n",
        );
        let c = run_simulation_impl(other_seed, 4, &fresh_flag(), &mut |_| {}).unwrap();
        let err = ab_compare(
            YAML.into(),
            other_seed.into(),
            "win_rate".into(),
            a["results"].to_string(),
            c["results"].to_string(),
        )
        .unwrap_err();
        assert!(
            err.starts_with("配置错误") && err.contains("base_seed 不一致"),
            "{err}"
        );
    }

    #[test]
    fn run_matches_wasm() {
        let v = run_simulation_impl(YAML, 2, &fresh_flag(), &mut |_| {}).unwrap();
        let results = v["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["config_hash"], results[1]["config_hash"]);
        assert!(v["days_csv"].as_str().unwrap().starts_with("day,active,"));
        assert_eq!(v["meta"]["schema_version"], sandtable_core::SCHEMA_VERSION);
        assert!(run_simulation_impl(YAML, 0, &fresh_flag(), &mut |_| {}).is_err());
    }

    /// The progress callback reports per replicate without disturbing the
    /// simulation: results match the no-progress path value for value.
    #[test]
    fn run_replicates_reports_progress_per_replicate() {
        let cfg = load(YAML).unwrap();
        let mut seen = Vec::new();
        let results = run_replicates(&cfg, 3, &fresh_flag(), &mut |done| seen.push(done)).unwrap();
        assert_eq!(seen, vec![1, 2, 3]);
        let plain: Vec<_> = (0..3u32)
            .map(|r| sandtable_core::sim::run(&cfg, r))
            .collect();
        assert_eq!(
            serde_json::to_value(&results).unwrap(),
            serde_json::to_value(&plain).unwrap(),
            "进度回调不得改变仿真结果"
        );
    }

    /// Cancellation takes effect at replicate boundaries: set after the 2nd
    /// replicate finishes, the 3rd never starts; the error message carries
    /// the completed count and no partial results are produced.
    #[test]
    fn run_replicates_cancels_at_replicate_boundary() {
        let cfg = load(YAML).unwrap();
        let cancel = fresh_flag();
        let mut last_done = 0;
        let err = run_replicates(&cfg, 5, &cancel, &mut |done| {
            last_done = done;
            if done == 2 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
        assert_eq!(last_done, 2);
        assert!(err.contains("已取消"), "{err}");
        assert!(err.contains("2/5"), "{err}");

        // Cancelled before start: 0 replicates done, count 0/5
        let pre = fresh_flag();
        pre.store(true, Ordering::Relaxed);
        let err = run_replicates(&cfg, 5, &pre, &mut |_| {}).unwrap_err();
        assert!(err.contains("0/5"), "{err}");
    }

    /// Full command-layer chain (mock app + real Channel): progress events
    /// arrive one by one, the token is cleaned up when the task ends, and
    /// the output matches the impl path value for value.
    #[test]
    fn run_command_streams_progress_and_cleans_registry() {
        let app = tauri::test::mock_app();
        app.manage(TaskRegistry::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let channel = Channel::<ProgressEvent>::new(move |body| {
            match body {
                InvokeResponseBody::Json(s) => {
                    let ev: ProgressEvent = serde_json::from_str(&s).unwrap();
                    sink.lock().unwrap().push((ev.done, ev.total));
                }
                other => panic!("进度事件应为 JSON,得到 {other:?}"),
            }
            Ok(())
        });
        let out =
            tauri::async_runtime::block_on(run_simulation(YAML.into(), 3, channel, app.state()))
                .unwrap();
        assert_eq!(out["results"].as_array().unwrap().len(), 3);
        assert_eq!(*seen.lock().unwrap(), vec![(1, 3), (2, 3), (3, 3)]);
        assert!(
            app.state::<TaskRegistry>().take().is_none(),
            "任务结束须清理令牌"
        );
        // Matches the impl path value for value (same config, same seed)
        let plain = run_simulation_impl(YAML, 3, &fresh_flag(), &mut |_| {}).unwrap();
        assert_eq!(out["results"], plain["results"]);
        assert_eq!(out["days_csv"], plain["days_csv"]);
    }

    /// Cancel command semantics: no active task is a no-op (false); an
    /// active task gets its flag set (true).
    #[test]
    fn cancel_run_hits_only_active_task() {
        let app = tauri::test::mock_app();
        app.manage(TaskRegistry::default());
        assert!(!cancel_run(app.state()));
        let flag = app.state::<TaskRegistry>().register();
        assert!(cancel_run(app.state()));
        assert!(flag.load(Ordering::Relaxed));
        assert!(app.state::<TaskRegistry>().take().is_some());
        assert!(!cancel_run(app.state()), "清理后再取消为无操作");
    }

    #[test]
    fn sweep_plan_candidate_recommend_match_core() {
        let plan = sweep_plan(EXP_YAML.into(), 0).unwrap();
        assert_eq!(plan["candidates"].as_array().unwrap().len(), 3);
        assert_eq!(plan["sims"], 6);

        let values = r#"{"model.warrior.attack": 100.0}"#;
        let cand = sweep_candidate_impl(EXP_YAML, 2, values).unwrap();
        let (cfg, spec) = sandtable_core::scenario::load_experiment_str(EXP_YAML).unwrap();
        let want = sandtable_core::sweep::run_candidate(
            &cfg,
            &spec,
            &std::collections::BTreeMap::from([("model.warrior.attack".into(), 100.0)]),
        );
        assert_eq!(cand, serde_json::to_value(want).unwrap());

        let mut results = Vec::new();
        for values in spec.plan(cfg.base_seed).unwrap() {
            results.push(sandtable_core::sweep::run_candidate(&cfg, &spec, &values));
        }
        let results_json = serde_json::to_string(&results).unwrap();
        let v = sweep_recommend(EXP_YAML.into(), results_json).unwrap();
        assert_eq!(v["recommendation"]["param"], "model.warrior.attack");
        assert_eq!(
            v["elasticities"].as_array().unwrap().len(),
            sandtable_core::experiment::MetricKey::ALL.len()
        );
        assert!(sweep_candidate_impl(EXP_YAML, 0, values).is_err());
        assert!(sweep_recommend("no sweep".into(), "[]".into()).is_err());
    }

    /// Validation channel: desktop and wasm accept the same experiment YAML
    /// (sweep section included) and agree field by field; the execution
    /// entry stays unchanged (scene YAML only). The frontend submission
    /// discipline requires the delivered input snapshot (including the
    /// sweep section) to be validated whole by the kernel, otherwise the
    /// sweep section is treated as an unknown top-level key.
    #[test]
    fn validate_config_accepts_experiment_yaml() {
        let d = validate_config(EXP_YAML.into()).unwrap();
        let w = sandtable_wasm::validate_config_native(EXP_YAML).unwrap();
        assert_eq!(d, w, "桌面与 wasm 校验通道逐字段一致");
        assert!(
            d["config_hash"].as_str().unwrap().len() == 64,
            "SHA-256 hex"
        );
        // The execution entry takes scene YAML only: load_str keeps rejecting
        // a top-level sweep section
        assert!(
            sandtable_core::scenario::load_str(EXP_YAML).is_err(),
            "执行入口不吞实验节"
        );
    }

    /// The three optimize/surrogate commands: desktop's direct core link
    /// agrees with the wasm bindings field by field; desktop native having
    /// no Web budget gate is deliberate positioning (same convention as
    /// sweep_plan) — the Web red line still lives in the wasm layer.
    #[test]
    fn optimize_and_surrogate_match_wasm() {
        // Surrogate train/predict: same kernel forest, training ledger +
        // importance + model JSON isomorphic
        let (cfg, spec) = sandtable_core::scenario::load_experiment_str(EXP_YAML).unwrap();
        let mut results = Vec::new();
        for values in spec.plan(cfg.base_seed).unwrap() {
            results.push(sandtable_core::sweep::run_candidate(&cfg, &spec, &values));
        }
        let results_json = serde_json::to_string(&results).unwrap();
        let d = surrogate_train(results_json.clone(), "win_rate".into(), 16, 5, 2, 7).unwrap();
        let w =
            sandtable_wasm::surrogate_train_native(&results_json, "win_rate", 16, 5, 2, 7).unwrap();
        assert_eq!(d, w, "代理训练输出与 wasm 同构");
        assert_eq!(d["trained"], 3);
        assert_eq!(d["excluded"], 0);

        let point = r#"{"model.warrior.attack": 100.0}"#;
        let pd = surrogate_predict(d["model"].to_string(), point.into()).unwrap();
        let pw = sandtable_wasm::surrogate_predict_native(&d["model"].to_string(), point).unwrap();
        assert_eq!(pd, pw, "预测与树间分歧包络与 wasm 同构");
        let mean = pd["mean"].as_f64().unwrap();
        assert!(
            pd["spread_min"].as_f64().unwrap() <= mean
                && mean <= pd["spread_max"].as_f64().unwrap(),
            "树间分歧两端夹住森林均值"
        );
        // Red line: spread field names carry no ci/confidence/interval/band
        // semantics (locked on the kernel surface, re-verified on the bridge)
        let pd_json = pd.to_string().to_lowercase();
        for forbidden in ["ci", "confidence", "interval", "band"] {
            assert!(
                !pd_json.contains(forbidden),
                "预测 JSON 不得出现 {forbidden}"
            );
        }

        // Optimization: desktop and wasm agree field by field at small budgets
        let od = optimize(OPT_YAML.into()).unwrap();
        let ow = sandtable_wasm::optimize_native(OPT_YAML).unwrap();
        assert_eq!(od, ow, "寻优输出与 wasm 同构");
        assert_eq!(od["spec"]["mode"], "evolutionary");

        // Budget-gate split: the same over-Web-budget (800 > 200) experiment
        // is accepted on desktop and rejected by wasm
        let big = OPT_YAML
            .replace(
                "  population: 4\n  generations: 2\n",
                "  population: 20\n  generations: 1\n",
            )
            .replace("  replicates: 2\n", "  replicates: 20\n");
        assert!(
            optimize(big.clone()).is_ok(),
            "桌面无 Web 预算门:更大寻优是桌面定位"
        );
        assert!(
            sandtable_wasm::optimize_native(&big).is_err(),
            "Web 路径预算红线仍在 wasm 层拦截"
        );
    }

    #[test]
    fn run_wasm_parity_same_config_seed() {
        // Triangular convention (doc ch. 18 Phase 7 acceptance): web_parity
        // already locks wasm↔CLI value-for-value equality, this test locks
        // desktop↔wasm — together the two legs make desktop and CLI
        // equivalent for the same config + seed (three entries of one
        // kernel). The config is the pokemon example, same source as
        // web_parity, covering the real dungeon / progression shape.
        let yaml = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../examples/pokemon.yaml"
        ))
        .unwrap();
        let v = run_simulation_impl(&yaml, 2, &fresh_flag(), &mut |_| {}).unwrap();
        let w = sandtable_wasm::run_simulation_native(&yaml, 2).unwrap();
        assert_eq!(v["results"], w["results"], "results 逐值一致");
        assert_eq!(v["config_hash"], w["config_hash"], "config_hash 一致");
        assert_eq!(v["days_csv"], w["days_csv"], "days_csv 逐字节一致");
    }

    #[test]
    fn param_writeback_parity_wasm_native() {
        // WB-03.17 · Param write-back against the same config: the full
        // value-reading table (including the lossless u64 channel), apply
        // write-back (config_hash + read-back values), and KPI availability
        // all agree value for value between desktop commands and wasm
        // native; illegal paths are explicitly rejected on the same channel
        // with byte-identical error text.
        let yaml = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../examples/pokemon.yaml"
        ))
        .unwrap();
        assert_eq!(
            param_values(yaml.clone()).unwrap(),
            sandtable_wasm::param_values_native(&yaml).unwrap(),
            "数值读取全表逐键一致",
        );
        let v = param_apply(yaml.clone(), "model.warrior.attack".into(), 250.0).unwrap();
        let w = sandtable_wasm::param_apply_native(&yaml, "model.warrior.attack", 250.0).unwrap();
        assert_eq!(v, w, "应用回写 config_hash 与回读值一致");
        let err_d = param_apply(yaml.clone(), "model.no_such".into(), 1.0).unwrap_err();
        let err_w = sandtable_wasm::param_apply_native(&yaml, "model.no_such", 1.0).unwrap_err();
        assert!(err_d.starts_with("配置错误"), "{err_d}");
        assert_eq!(err_d, err_w, "非法路径错误文案逐字一致");
        assert_eq!(
            kpi_availability(yaml.clone()).unwrap(),
            sandtable_wasm::kpi_availability_native(&yaml).unwrap(),
            "KPI 可用性同表",
        );
    }

    #[test]
    fn kpi_custom_parity_wasm_native() {
        // Custom KPI: desktop commands and wasm native share one source; the
        // validate / evaluate channels agree value for value, with
        // byte-identical validation error text.
        let week = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '7d', seed: 7}\n",
        );
        let sim = run_simulation_impl(week, 3, &fresh_flag(), &mut |_| {}).unwrap();
        let results = sim["results"].to_string();

        let expr = "max(win_rate, retention_d7) + churn_rate";
        assert_eq!(
            kpi_validate(expr.into()).unwrap(),
            sandtable_wasm::kpi_validate_native(expr).unwrap(),
            "校验形状一致"
        );
        assert_eq!(
            kpi_eval("retention_d7".into(), results.clone()).unwrap(),
            sandtable_wasm::kpi_eval_native("retention_d7", &results).unwrap(),
            "求值与跨 replicate 聚合一致"
        );
        // Validation error text byte-identical (config-error channel, not
        // rewritten by the frontend)
        for bad_expr in ["not_a_metric * 2", "0.5", ""] {
            let err_d = kpi_validate(bad_expr.into()).unwrap_err();
            let err_w = sandtable_wasm::kpi_validate_native(bad_expr).unwrap_err();
            assert_eq!(err_d, err_w, "{bad_expr} 错误文案逐字一致");
        }
        // Red line 1: a single run gets no statistical interval
        let one = serde_json::json!([sim["results"][0].clone()]);
        let r = kpi_eval("retention_d7".into(), one.to_string()).unwrap();
        assert_eq!(r["n_used"], 1);
        assert!(r["stats"].is_null(), "n < 2 不给置信带");
        // Red line 2: missing metrics are never filled with 0 (d7 undefined
        // under a 3-day config)
        let short = run_simulation_impl(YAML, 2, &fresh_flag(), &mut |_| {}).unwrap();
        let s = kpi_eval("retention_d7".into(), short["results"].to_string()).unwrap();
        assert_eq!(s["n_used"], 0);
        assert!(s["per_replicate"][0].is_null(), "缺席不填 0");
        // The evaluate channel goes through compile validation too
        let err = kpi_eval("win_rates".into(), results).unwrap_err();
        assert!(err.contains("配置错误"), "{err}");
    }

    #[test]
    fn metric_dictionary_parity_wasm_native() {
        // Metric dictionary: desktop commands and wasm native agree value
        // for value (single source of machine-decidable convention facts)
        assert_eq!(
            metric_dictionary().unwrap(),
            sandtable_wasm::metric_dictionary_native().unwrap(),
            "字典逐字段一致"
        );
        let v = metric_dictionary().unwrap();
        assert_eq!(v["dict_version"], "1", "字典契约版本在场");
        assert_eq!(v["metrics"].as_array().unwrap().len(), 8, "内置指标全集");
    }

    #[test]
    fn ab_stats_parity_wasm_native() {
        // WB-03.17 · Two-arm A/B statistics: the same kernel compare_arms;
        // desktop commands and wasm native agree field by field on the
        // Comparison (verdict / CI / effect size included); the error
        // channels for unknown metric and seed mismatch are isomorphic with
        // byte-identical text.
        let base = YAML.to_string();
        let cand = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 7}\n",
            "model:\n  warrior: {attack: 250}\n",
        );
        let a = run_simulation_impl(base.as_str(), 4, &fresh_flag(), &mut |_| {}).unwrap();
        let b = run_simulation_impl(cand, 4, &fresh_flag(), &mut |_| {}).unwrap();
        let results_a = a["results"].to_string();
        let results_b = b["results"].to_string();
        let d = ab_compare(
            base.clone(),
            cand.into(),
            "win_rate".into(),
            results_a.clone(),
            results_b.clone(),
        )
        .unwrap();
        let w = sandtable_wasm::ab_compare_native(&base, cand, "win_rate", &results_a, &results_b)
            .unwrap();
        assert_eq!(d, w, "A/B 统计 Comparison 逐字段一致");
        assert!(["BHigher", "AHigher", "NoDifference"].contains(&d["verdict"].as_str().unwrap()));
        assert_eq!(
            ab_compare(
                base.clone(),
                base.clone(),
                "winrate".into(),
                results_a.clone(),
                results_a.clone()
            )
            .unwrap_err(),
            sandtable_wasm::ab_compare_native(&base, &base, "winrate", &results_a, &results_a)
                .unwrap_err(),
            "未知指标错误文案逐字一致",
        );
        let other_seed = concat!(
            "schema_version: '1'\n",
            "scenario: {population: 40, duration: '3d', seed: 9}\n",
        );
        let c = run_simulation_impl(other_seed, 4, &fresh_flag(), &mut |_| {}).unwrap();
        let err_d = ab_compare(
            base.clone(),
            other_seed.into(),
            "win_rate".into(),
            results_a.clone(),
            c["results"].to_string(),
        )
        .unwrap_err();
        let err_w = sandtable_wasm::ab_compare_native(
            &base,
            other_seed,
            "win_rate",
            &results_a,
            &c["results"].to_string(),
        )
        .unwrap_err();
        assert!(err_d.contains("base_seed 不一致"), "{err_d}");
        assert_eq!(err_d, err_w, "种子错位错误文案逐字一致");
    }

    #[test]
    fn query_csv_view() {
        let dir = std::env::temp_dir().join(format!("st-desktop-query-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("summary.csv");
        std::fs::write(&f, "a,b\n1,2\n3,4\n").unwrap();
        let v = query(
            vec![f.to_string_lossy().into_owned()],
            "SELECT sum(a) AS s, count(*) AS n FROM summary".into(),
        )
        .unwrap();
        assert_eq!(v["columns"], serde_json::json!(["s", "n"]));
        assert_eq!(v["rows"], serde_json::json!([["4", "2"]]));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The is_ident guard shared with CLI query: an illegal view root (leading
    /// digit + spaces) must be caught before registration, with the error
    /// naming it illegal.
    #[test]
    fn query_rejects_illegal_view_name() {
        let dir = std::env::temp_dir().join(format!("st-desktop-query-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("9bad name.csv");
        std::fs::write(&f, "a\n1\n").unwrap();
        let err = query(
            vec![f.to_string_lossy().into_owned()],
            "SELECT * FROM t".into(),
        )
        .unwrap_err();
        assert!(err.contains("非法"), "{err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Legal view root + a path containing a single quote: the DDL literal
    /// `'`→`''` doubling must hold (same convention as CLI's
    /// query_path_with_quote_still_queries, locked independently on the
    /// desktop side).
    #[test]
    fn query_path_with_quote_still_queries() {
        let dir =
            std::env::temp_dir().join(format!("st-desktop-query-quote-{}", std::process::id()));
        let quoted = dir.join("it's out");
        std::fs::create_dir_all(&quoted).unwrap();
        let f = quoted.join("summary.csv");
        std::fs::write(&f, "a\n5\n6\n").unwrap();
        let v = query(
            vec![f.to_string_lossy().into_owned()],
            "SELECT count(*) AS n FROM summary".into(),
        )
        .unwrap();
        assert_eq!(v["rows"], serde_json::json!([["2"]]));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// I-010: read-only SQL whitelist — file table functions and write
    /// statements must be rejected.
    #[test]
    fn query_rejects_file_functions_and_writes() {
        // File table functions and in-statement writes: after passing the
        // SELECT/WITH prefix they are caught by the keyword list, with the
        // error naming the banned keyword.
        for (sql, needle) in [
            (
                "SELECT * FROM read_csv_auto('/etc/passwd')",
                "READ_CSV_AUTO",
            ),
            (
                "SELECT * FROM read_parquet('/data/x.parquet')",
                "READ_PARQUET",
            ),
            // 2026-11-05 audit finding: scalar/table file-reading functions
            // were originally missing from the keyword list; after filling
            // the gap they must be caught.
            ("SELECT * FROM read_text('/etc/passwd')", "READ_TEXT"),
            ("SELECT * FROM read_blob('/etc/passwd')", "READ_BLOB"),
            ("SELECT * FROM read_ndjson('/data/x.json')", "READ_NDJSON"),
            (
                "SELECT * FROM read_ndjson_auto('/data/x.json')",
                "READ_NDJSON_AUTO",
            ),
            (
                "SELECT * FROM read_json_objects('/data/x.json')",
                "READ_JSON_OBJECTS",
            ),
            (
                "SELECT * FROM read_json_objects_auto('/data/x.json')",
                "READ_JSON_OBJECTS_AUTO",
            ),
            (
                "SELECT * FROM parquet_scan('/data/x.parquet')",
                "PARQUET_SCAN",
            ),
            ("SELECT * FROM glob('/tmp/*')", "GLOB"),
            ("SELECT * FROM t; DELETE FROM t", "DELETE"),
        ] {
            let err = validate_query_sql(sql).unwrap_err();
            assert!(err.contains(needle), "{sql} -> {err}");
        }
        // Non-SELECT/WITH prefixes (COPY/INSERT/CREATE etc.): rejected
        // directly by the upfront read-only gate; the error is the generic
        // "read-only SELECT/WITH only" message and does not name a keyword.
        for sql in [
            "COPY (SELECT * FROM t) TO '/tmp/x.csv'",
            "INSERT INTO t VALUES (1)",
            "CREATE TABLE t AS SELECT 1",
        ] {
            let err = validate_query_sql(sql).unwrap_err();
            assert!(err.contains("仅允许只读"), "{sql} -> {err}");
        }
        assert!(validate_query_sql("SELECT * FROM t").is_ok());
        assert!(validate_query_sql("WITH x AS (SELECT 1) SELECT * FROM x").is_ok());
        assert!(validate_query_sql("SELECTED").is_err());
    }

    /// I-010: after canonicalize, the input path must be an existing regular
    /// file.
    #[test]
    fn query_rejects_non_file_or_missing_input() {
        let dir = std::env::temp_dir().join(format!("st-desktop-query-dir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(resolve_query_input(&dir.to_string_lossy()).is_err());
        assert!(resolve_query_input("/no/such/file.csv").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// ST-AUD-11 / I-011: desktop run_simulation returns a structured error
    /// for large R and must not abort the process by first reserving huge
    /// memory via `Vec::with_capacity`.
    #[test]
    fn run_simulation_rejects_large_replicates_before_allocation() {
        let flag = CancelFlag::new(std::sync::atomic::AtomicBool::new(false));
        let mut progress = |_done: u32| {};
        let err = run_simulation_impl(
            "schema_version: \"1\"\nscenario: {population: 10, duration: \"3d\", seed: 7}\n",
            MAX_REPLICATES + 1,
            &flag,
            &mut progress,
        )
        .unwrap_err();
        assert!(
            err.contains("replicates 上限"),
            "应返回结构化错误而非 OOM/abort: {err}"
        );
    }

    /// Download destination: duplicate names get a sequence suffix, never
    /// silently overwriting the previous export (step 6 download wiring).
    #[test]
    fn download_destination_uniquifies() {
        let dir = std::env::temp_dir().join(format!("st-desktop-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(download_destination(&dir, "days.csv"), dir.join("days.csv"));
        std::fs::write(dir.join("days.csv"), "x").unwrap();
        assert_eq!(
            download_destination(&dir, "days.csv"),
            dir.join("days (1).csv")
        );
        std::fs::write(dir.join("days (1).csv"), "x").unwrap();
        assert_eq!(
            download_destination(&dir, "days.csv"),
            dir.join("days (2).csv")
        );
        // Extensionless names stay as-is
        assert_eq!(download_destination(&dir, "report"), dir.join("report"));
        std::fs::remove_dir_all(&dir).ok();
    }
}

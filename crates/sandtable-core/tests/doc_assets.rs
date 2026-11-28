//! Artifact-freshness guard (continual-advance item of patrol FIRE1015R3).
//!
//! `docs/assets/systems/system-graph.svg` and `docs/assets/formulas/*.svg` are
//! program-generated artifacts, but "program-generated" only guarantees the
//! **generator** matches reality, not that **the copy committed to the repo**
//! was regenerated: add a System or change the subscription matrix and forget
//! to run the example, and the graph silently goes stale while ch. 04 still
//! says it is code-derived. This test turns that gap into a CI red.
//!
//! Honest boundary of coverage: the system graph is edge-by-edge invertible
//! (the layout row grid → event/system row numbers), so the assertion covers
//! the **full subscription matrix**; the formula-curve graphs' coordinate
//! mapping logic lives only inside the example, so no reverse-inversion
//! implementation is copied here (the two would drift into each other), and
//! their freshness still rests on generator panics + manual redrawing.
//!
//! Fix when it fails (not fixing the test): rerun
//! `cargo run -p sandtable-core --example system_graph` and commit the
//! regenerated artifacts alongside.

use std::collections::BTreeSet;
use std::path::PathBuf;

use sandtable_core::config::SimConfig;
use sandtable_core::sim::system_registry;

/// Layout constants share provenance with `examples/system_graph.rs`; any
/// change on either side breaks the match,
/// and the test still reports a real problem then (the example needs a
/// rerun), so no auto-sync is done here.
const TOP: f32 = 104.0;
const BOX_H: f32 = 46.0;
const ROW_PITCH: f32 = 64.0;

fn svg_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/assets/systems/system-graph.svg")
}

fn svg() -> String {
    std::fs::read_to_string(svg_path())
        .expect("系统图产物缺失:跑 cargo run -p sandtable-core --example system_graph")
}

/// Event registration order = the example's method (registration-order union,
/// order preserved); row-number inversion relies on the same order.
fn live_dispatcher() -> (Vec<String>, Vec<(String, Vec<String>)>) {
    let reg: Vec<(String, Vec<String>)> = system_registry(&SimConfig::default(), 0)
        .into_iter()
        .map(|(name, evs)| (name, evs.into_iter().map(str::to_string).collect()))
        .collect();
    let mut events: Vec<String> = Vec::new();
    for (_, evs) in &reg {
        for e in evs {
            if !events.contains(e) {
                events.push(e.clone());
            }
        }
    }
    (events, reg)
}

/// Edge y coordinates land on the row grid; y inverts to a row number. Falling
/// off the grid means the layout changed (a real problem).
fn row_of(y: f32) -> usize {
    let off = y - (TOP + BOX_H / 2.0);
    let idx = (off / ROW_PITCH).round();
    assert!(
        (off - idx * ROW_PITCH).abs() < 0.01,
        "边 y={y} 不落在行栅格上(example 布局已变:先重跑生成器,再更新本测试常量)"
    );
    assert!(idx >= 0.0, "边 y={y} 落在首行之上");
    idx as usize
}

fn attr(tag: &str, name: &str) -> f32 {
    let key = format!("{name}=\"");
    let start = tag
        .find(&key)
        .unwrap_or_else(|| panic!("<line> 标签缺 {name} 属性:{tag}"))
        + key.len();
    let rest = &tag[start..];
    let end = rest.find('"').expect("<line> 属性未闭合");
    rest[..end]
        .parse()
        .unwrap_or_else(|e| panic!("{name} 解析失败:{e}"))
}

/// Edge set of (event row, system row); order is not guaranteed (set
/// semantics).
fn edges(svg: &str) -> Vec<(usize, usize)> {
    svg.split("<line ")
        .skip(1)
        .map(|chunk| {
            let tag = &chunk[..chunk.find('>').expect("<line> 标签未闭合")];
            (row_of(attr(tag, "y1")), row_of(attr(tag, "y2")))
        })
        .collect()
}

#[test]
fn committed_system_graph_matches_live_dispatcher() {
    let (events, systems) = live_dispatcher();
    let svg = svg();

    for name in &events {
        assert!(
            svg.contains(&format!(">{name}</text>")),
            "事件 {name} 在提交进仓的图里没有框:重跑 cargo run -p sandtable-core --example system_graph"
        );
    }
    for (name, _) in &systems {
        assert!(
            svg.contains(&format!(">{name}</text>")),
            "系统 {name} 在提交进仓的图里没有框:重跑 cargo run -p sandtable-core --example system_graph"
        );
    }

    let got = edges(&svg);
    let mut want: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (si, (_, evs)) in systems.iter().enumerate() {
        for e in evs {
            let ei = events
                .iter()
                .position(|x| x == e)
                .unwrap_or_else(|| panic!("系统订阅了未登记事件 {e}"));
            want.insert((ei, si));
        }
    }
    assert_eq!(
        got.len(),
        want.len(),
        "提交进仓的图有 {} 条订阅边,真实调度面是 {} 条(重复边或漏边):重跑 example",
        got.len(),
        want.len()
    );
    let got: BTreeSet<(usize, usize)> = got.into_iter().collect();
    assert_eq!(
        got, want,
        "提交进仓的订阅矩阵与真实调度面不符(改了系统/订阅却忘了重生成):\
         重跑 cargo run -p sandtable-core --example system_graph"
    );
}

/// Module names in the footer annotation must really exist — the annotation
/// itself is manually verified (in sim.rs, the `impl System ... for <system>`
/// sections are counted against `systems::` calls); this only guards the
/// "module named in the annotation was renamed/deleted" class of drift.
#[test]
fn footer_annotation_names_real_modules() {
    let svg = svg();
    let systems_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/systems");
    let exists = |m: &str| {
        let p = systems_dir.join(format!("{m}.rs"));
        assert!(
            p.is_file(),
            "图注记引用了不存在的模块 {m}(应删注记或改回真实模块名)"
        );
    };

    let line = svg
        .lines()
        .find(|l| l.contains("(crate::systems)"))
        .expect("图底部注记缺失(inside player_day: ... (crate::systems))");
    let list = line
        .split_once("(crate::systems)")
        .expect("注记格式已变")
        .0
        .rsplit_once(": ")
        .expect("注记格式已变")
        .1;
    let named: Vec<&str> = list.split('/').map(str::trim).collect();
    assert!(
        !named.is_empty(),
        "注记未列出任何模块名:守卫失去意义,人工核过后补齐"
    );
    for m in named {
        exists(m);
    }

    assert!(
        svg.contains("systems::gacha"),
        "图注记缺 gacha 保底状态机一行(生成器 footer 变了就同步重生成)"
    );
    exists("gacha");
}

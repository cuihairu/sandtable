//! Schedule-surface snapshot: actually invoke `subscribed` per event for each
//! registered system, so the subscription matrix shares one source with the
//! code.
use crate::config::SimConfig;

use super::event::{probe_event, ALL_EVENT_KINDS};
use super::system::build_systems;
pub fn system_registry(cfg: &SimConfig, seed: u64) -> Vec<(String, Vec<&'static str>)> {
    // Local clone, same trick as run_impl: systems and the formula share one
    // domain, so their borrow periods can be unified
    let cfg = cfg.clone();
    let xp_needed_formula =
        crate::formula::compile(&cfg.formulas.xp_needed, crate::formula::XP_NEEDED_VARS)
            .expect("formulas.xp_needed 编译失败:SimConfig 未经 config::validate");
    let systems = build_systems(&cfg, seed, &xp_needed_formula);
    systems
        .iter()
        .map(|sys| {
            let events: Vec<&'static str> = ALL_EVENT_KINDS
                .iter()
                .filter(|k| sys.subscribed(&probe_event(**k)))
                .map(|k| k.name())
                .collect();
            (sys.name().to_string(), events)
        })
        .collect()
}

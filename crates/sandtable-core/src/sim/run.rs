//! Run-loop entry points: run / run_with_day_hook / the DayHook trait plus
//! the internal run_impl driver, and the per-day rolling scheduler
//! schedule_day.
use crate::config::SimConfig;
use crate::kernel::{Clock, EventQueue};
use crate::metrics::RunMetrics;
use crate::world::World;

use super::event::SimEvent;
use super::system::build_systems;
/// Run replicate number `replicate` (0-based) and return the run's full
/// metrics.
pub fn run(cfg: &SimConfig, replicate: u32) -> RunMetrics {
    run_impl(cfg, replicate, None)
}

/// Day-granularity batched observation hook (scripting layer phase 3,
/// measured evidence in scripts/scripting-perf-report.md): called once after
/// each day's [`SimEvent::DayClose`] bookkeeping, receiving the world state at
/// that day's close. **Read-only contract** — implementations must not modify
/// the World; with the same config and seed, results are bit-identical to
/// [`run`] (locked by tests). Granularity red line (design draft §4): this
/// channel = once per day; event-level Python callbacks remain forbidden
/// (10⁷ events × ns-level calls already exceed the budget; the measured
/// report has the numbers).
pub trait DayHook {
    fn on_day(&mut self, world: &World, day: u32);
}

/// Run with a day-observation hook: apart from the per-day callback, the
/// semantics are identical to [`run`].
pub fn run_with_day_hook(cfg: &SimConfig, replicate: u32, hook: &mut dyn DayHook) -> RunMetrics {
    run_impl(cfg, replicate, Some(hook))
}

fn run_impl(cfg: &SimConfig, replicate: u32, mut hook: Option<&mut dyn DayHook>) -> RunMetrics {
    let seed = crate::config::replicate_seed(cfg.base_seed, replicate);
    // Formula slots compile once at run start (doc ch. 07 load-time
    // compilation); invalid formulas were already rejected by config::validate,
    // so assume compilable here.
    let xp_needed_formula =
        crate::formula::compile(&cfg.formulas.xp_needed, crate::formula::XP_NEEDED_VARS)
            .expect("formulas.xp_needed 编译失败:SimConfig 未经 config::validate");
    // Cohort derivation also uses the replicate seed: replicates are
    // independent, and the A/B arms of the same r get identical cohorts
    let mut run_cfg = cfg.clone();
    run_cfg.base_seed = seed;
    let mut world = World::new(run_cfg);

    // Per-day rolling schedule (audit remediation P1: pre-scheduling all
    // players×days events at once would let the queue grow linearly with
    // scale — 100k players × 90 days ≈ 9M events). Day 1 is enqueued first;
    // afterwards, once each DayClose{d} finishes, day d+1 is enqueued. The
    // dequeue order is bit-identical to one-shot pre-scheduling: under the
    // total (tick, seq) order, seq is ascending within the same tick (the
    // DayOpen → player days → DayClose enqueue order is unchanged), and
    // across ticks the tick orders everything — rolling enqueue changes no
    // relative order. Gacha sessions are scheduled at tick 0 (the Clock
    // origin, before day 1): account-creation behavior, belonging to no day.
    let mut queue = EventQueue::new();
    if cfg.gacha.is_some() {
        for id in 0..u64::from(cfg.players) {
            queue.push(0, SimEvent::GachaRoll { actor_id: id });
        }
    }
    schedule_day(&mut queue, 1, cfg.players);

    let mut systems = build_systems(cfg, seed, &xp_needed_formula);

    let mut clock = Clock::start();
    while let Some((tick, event)) = queue.pop() {
        clock.advance_to(tick);
        // In the MVP each event type has exactly one subscribed system:
        // dispatch on first match
        for sys in &mut systems {
            if sys.subscribed(&event) {
                sys.update(&mut world, tick, event);
                break;
            }
        }
        // Day-granularity observation hook: the world state after the
        // DayClose system's bookkeeping; read-only (phase 3; with None this is
        // a pure check outside the zero-branch-cost path; golden snapshots are
        // unaffected)
        if let (SimEvent::DayClose { day }, Some(h)) = (event, hook.as_deref_mut()) {
            h.on_day(&world, day);
        }
        // Rolling schedule: queue the next day after the current one closes
        // (the last day schedules nothing, so the queue drains naturally)
        if let SimEvent::DayClose { day } = event {
            if day < cfg.days {
                schedule_day(&mut queue, day + 1, cfg.players);
            }
        }
    }

    // finish's config_hash input must be the outer cfg (its base_seed was
    // not overwritten by the replicate seed)
    world.agg.finish(cfg, replicate, seed)
}

/// Enqueue one day's worth of events (DayOpen → all player days → DayClose;
/// ordered within the same tick by enqueue seq). Used by the rolling
/// schedule; see the run_impl comment.
fn schedule_day(queue: &mut EventQueue<SimEvent>, day: u32, players: u32) {
    queue.push(u64::from(day), SimEvent::DayOpen { day });
    for id in 0..u64::from(players) {
        queue.push(u64::from(day), SimEvent::PlayerDay { actor_id: id, day });
    }
    queue.push(u64::from(day), SimEvent::DayClose { day });
}

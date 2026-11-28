//! Behavior system: daily session count and action choice (the Actor
//! probabilistic behavior model in doc ch. 03).

use crate::config::{ActorBehaviorConfig, Cohort, SimConfig};
use crate::rng::{DayRng, Purpose};

/// One action within a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Run the dungeon at the current tier
    Dungeon,
    /// Upgrade (when gold is sufficient)
    Upgrade,
    /// Training: non-dungeon income surface (model.training; no battle risk)
    Training,
    /// Explore: run the dungeon one tier lower
    Explore,
}

/// Session count for the day: integer part + fractional part as a
/// probability of one extra session. Consumes 1 Behavior event.
pub fn n_sessions(rng: &mut DayRng, cohort: Cohort, cfg: &SimConfig) -> u32 {
    let b: &ActorBehaviorConfig = cfg.behavior.for_cohort(cohort);
    if b.sessions_frac > 0.0 && rng.chance(Purpose::Behavior, b.sessions_frac) {
        b.sessions_int + 1
    } else {
        b.sessions_int
    }
}

/// Action choice. Consumes 1 Behavior event. If upgrade is picked but gold is
/// insufficient, fall back to dungeon so the action is always executable.
/// Training is unreachable when the income surface is absent (validate
/// enforces this); defensively fall back to dungeon.
pub fn choose_action(
    rng: &mut DayRng,
    cohort: Cohort,
    cfg: &SimConfig,
    can_afford: bool,
) -> Action {
    let b = cfg.behavior.for_cohort(cohort);
    let roll = rng.draw(Purpose::Behavior).f64();
    if roll < b.p_dungeon {
        Action::Dungeon
    } else if roll < b.p_dungeon + b.p_upgrade {
        if can_afford {
            Action::Upgrade
        } else {
            Action::Dungeon
        }
    } else if roll < b.p_dungeon + b.p_upgrade + b.p_training {
        if cfg.training.is_some() {
            Action::Training
        } else {
            Action::Dungeon
        }
    } else {
        Action::Explore
    }
}

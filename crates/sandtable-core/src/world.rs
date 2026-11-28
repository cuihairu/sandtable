//! World: runtime state (doc ch. 03). Within Phase 1 both entities and
//! state live here; kept separate from the immutable config
//! ([`crate::config::SimConfig`], the Model embryo).

use crate::config::{Cohort, SimConfig};
use crate::metrics::RunAggregator;
use crate::rng::{DayRng, Purpose};

/// A single player instance (Actor).
#[derive(Debug, Clone)]
pub struct Actor {
    pub id: u64,
    pub cohort: Cohort,
    // Combat attributes
    pub attack: i64,
    pub defense: i64,
    pub hp: i64,
    // Progression
    pub level: u32,
    pub xp_into_level: i64,
    pub upgrades: u32,
    pub upgrade_cost_next: i64,
    // Economy
    pub gold: i64,
    // Derived
    pub power: i64,
    // Per-day and cumulative state
    pub active: bool,
    pub churned: bool,
    pub in_day1_cohort: bool,
    /// Consecutive active days with no power growth (stall counter, doc
    /// ch. 13 churn mechanics)
    pub idle_streak: u32,
    /// Gacha state (doc ch. 24 R2): consecutive misses since the last hit
    /// (the pity counter; actor-deterministic state, never enters RNG keys —
    /// CRN keys do not shift when pity parameters drift)
    pub gacha_since_hit: u64,
    /// Total pulls
    pub gacha_pulls: u64,
    /// Total hits
    pub gacha_hits: u64,
    /// Featured path (consecutive non-featured 5★ count, doc ch. 24 R2):
    /// after featured_guarantee is reached the next 5★ is guaranteed to be
    /// the chosen target; hitting the target resets it. Advances only when
    /// featured_rate > 0 (otherwise stays 0).
    pub gacha_off_featured: u64,
}

impl Actor {
    /// Power composition is saturating end to end: the input values each have
    /// upper-bound gates, but the accumulation of level-up gains (runtime
    /// `+= level_*_gain`) and the `attack * 2` composition result are not
    /// inside those gates — overflow would panic debug builds and wrap
    /// release builds (ST-AUD-15).
    pub fn power_of(attack: i64, defense: i64, hp: i64, level: u32) -> i64 {
        attack
            .saturating_mul(2)
            .saturating_add(defense)
            .saturating_add(hp / 10)
            .saturating_add(i64::from(level) * 10)
    }

    pub fn recompute_power(&mut self) {
        self.power = Self::power_of(self.attack, self.defense, self.hp, self.level);
    }
}

/// The runtime world.
pub struct World {
    pub config: SimConfig,
    /// Players stored by id ascending — traversal order is deterministic
    /// (doc ch. 06 ordered-container rule)
    pub actors: Vec<Actor>,
    /// Online aggregate metrics (doc ch. 05/18: online aggregation is a
    /// kernel component and lives as long as the World)
    pub agg: RunAggregator,
    /// Alive count at the start of each day (indices 1..=days; recorded by
    /// DayOpen, consumed by DayClose)
    pub alive_at_start: Vec<u64>,
}

impl World {
    /// Generate the player population from the seed. Cohort assignment draws
    /// from the key (seed, actor_id, 0, 0, Cohort), independent of
    /// generation order.
    pub fn new(config: SimConfig) -> Self {
        let seed = config.base_seed;
        let [w0, w1, _] = config.cohort_weights;
        let mut actors = Vec::with_capacity(config.players as usize);
        for id in 0..u64::from(config.players) {
            let roll = DayRng::new(seed, id, 0)
                .draw_indexed(Purpose::Cohort, 0)
                .f64();
            let cohort = if roll < w0 {
                Cohort::Casual
            } else if roll < w0 + w1 {
                Cohort::Core
            } else {
                Cohort::Whale
            };
            let mut actor = Actor {
                id,
                cohort,
                attack: config.warrior.attack,
                defense: config.warrior.defense,
                hp: config.warrior.hp,
                level: 1,
                xp_into_level: 0,
                upgrades: 0,
                upgrade_cost_next: config.progression.upgrade_cost_base,
                gold: 0,
                power: 0,
                active: false,
                churned: false,
                in_day1_cohort: false,
                idle_streak: 0,
                gacha_since_hit: 0,
                gacha_pulls: 0,
                gacha_hits: 0,
                gacha_off_featured: 0,
            };
            actor.recompute_power();
            actors.push(actor);
        }
        let agg = RunAggregator::new(&config);
        let days = config.days;
        Self {
            config,
            actors,
            agg,
            alive_at_start: vec![0; days as usize + 1],
        }
    }
}

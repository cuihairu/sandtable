//! Shared numeric caps and player cohorts (I-002 / I-003 / I-004 / I-011
//! audit convention): all five shells share one hard gate; over-limit values
//! return a structured ConfigError instead of OOM / infinite loops.

use serde::{Deserialize, Serialize};

/// Player cohort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cohort {
    Casual,
    Core,
    Whale,
}

pub const COHORT_COUNT: usize = 3;

/// Simulation scale budget (I-002 / ST-AUD-02): the `players × days` cap for
/// a single run. All five shells share this one constant — the Web already
/// used 400k as its players×days budget; this repo hoists that convention up
/// into core so CLI / desktop / MCP / Python / WASM all pass the same hard
/// gate in every shell, avoiding per-shell config gaps (a malicious YAML
/// `population: 4294967295` or `duration: "4294967295d"` would pre-allocate
/// 4e9 Actors + a 32GB Vec and abort the process). Desktop / CLI target
/// large experiments, but the "scale × input cap" red line must stay
/// explicit; over-limit values return a structured ConfigError, not OOM.
pub const MAX_SIM_SCALE: u64 = 400_000;

/// Per-dimension cap (I-002): the upper bound for players / days each.
/// Under the 400k budget, `MAX_SIM_SCALE` is the per-dimension cap (the
/// budget is reached when the other dimension is 1), guarding against 32-bit
/// overflow in pre-allocation and billions of idle iterations.
pub const MAX_SIM_DIM: u32 = MAX_SIM_SCALE as u32;

/// Gacha minimum base hit rate (I-003 / ST-AUD-03): without a base_rate
/// floor, legal values like `1e-300` give `pull_until_hit` an expectation of
/// 1e300 pulls — an effective infinite loop. The floor guarantees a
/// pull-until-hit session terminates within finite expected steps (soft/hard
/// pity may end it sooner). 1e-4 (expected 10k pulls) is extremely
/// conservative versus real gacha banners (2% and up) yet rules out
/// astronomical loops.
pub const MIN_GACHA_BASE_RATE: f64 = 1e-4;

/// Maximum gacha session pull count (I-003 / ST-AUD-03): defense in depth —
/// even if `pity_hard` / soft pity both fail due to config anomalies, a
/// session never loops forever. Over-limit returns a structured error.
pub const MAX_GACHA_PULLS: u64 = 1_000_000;

/// Compositional probability floor for the non-featured-path featured tier
/// (2026-11-06 audit finding, tightened by the 2026-11-07 re-review): the
/// target-hit verdict degenerates to an independent geometric per 5★ (with
/// probability `featured_rate`), and the 5★ itself is again an independent
/// geometric per pull (with probability `base_rate`). Without pity, the
/// total probability of pulling the chosen target =
/// `base_rate × featured_rate`. With both at `MIN_GACHA_BASE_RATE=1e-4`,
/// the product is `1e-8`, i.e. an expected `1e8` pulls, far beyond
/// `MAX_GACHA_PULLS=1e6`.
///
/// The floor is `100 / MAX_GACHA_PULLS = 1e-4` — a **tail bound**, not
/// merely an expectation bound: a passing config keeps the per-session
/// cap-hitting probability ≤ e^{-100} (≈3.7e-44), preserving the "runtime
/// impossible path" semantics declared in the sim layer's session-overrun
/// handling (record the player as a miss and continue; see `sim.rs`). An
/// expectation-convention floor (like the old 1e-6) leaves a cap-hitting
/// probability as high as 1/e when the product sits exactly at the floor,
/// violating that premise. Still extremely conservative compared to real
/// gacha banners (≥0.375×≥0.02=7.5e-3). This constant is the product form
/// of the unified guard (in validate: "expected session target hits ≥ 100")
/// for the special case of no featured path + no hard pity; the guard itself
/// is implemented in the general form.
pub const MIN_GACHA_TARGET_RATE: f64 = 1e-4;

/// Core cap on sweep/optimize replicates (I-011 / ST-AUD-11): shells may
/// tighten further (Web 64, MCP 4096, desktop 64); core provides the unified
/// backstop against u32::MAX-scale allocations. 10_000 — a 25× margin over
/// real experiment scales (2–400) while still ruling out 4e9-scale
/// allocations.
pub const MAX_SWEEP_REPLICATES: u32 = 10_000;

/// Unified i64 cap for economy values (ST-AUD-04 / I-004): far above a
/// single payout at the current 400k×64 simulation scale, yet enough to
/// avoid overflow after multiplying by the whale multiplier or wraparound
/// via `as u64`.
pub const MAX_ECONOMY_VALUE: i64 = 1_000_000_000_000_000;

/// Daily session cap (2026-11-12 audit fix batch P1): `sessions_int` is u32
/// and previously uncapped, so legal YAML could write 4e9 — the
/// `players × days` budget (`MAX_SIM_SCALE`) only bounds "population ×
/// days", not "per-player daily workload", making a single run an effective
/// infinite loop. The battle key `battle_index × ROUND_STRIDE(64)` also
/// wraps under tens of millions of sessions, breaking CRN. 1e6 — aligned
/// with `MAX_GACHA_PULLS`'s "per-player per-day loop cap" convention, a
/// 10^6× margin over the default value 1 (casual).
pub const MAX_SESSIONS_PER_DAY: u32 = 1_000_000;

impl Cohort {
    pub const ALL: [Cohort; COHORT_COUNT] = [Cohort::Casual, Cohort::Core, Cohort::Whale];
    pub fn index(self) -> usize {
        match self {
            Cohort::Casual => 0,
            Cohort::Core => 1,
            Cohort::Whale => 2,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Cohort::Casual => "casual",
            Cohort::Core => "core",
            Cohort::Whale => "whale",
        }
    }
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "casual" => Cohort::Casual,
            "core" => Cohort::Core,
            "whale" => Cohort::Whale,
            _ => return None,
        })
    }
}

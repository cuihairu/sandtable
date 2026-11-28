//! Run loop (the macro layer of the layered time model in doc ch. 05):
//! discrete-event advancement at "day" granularity, driven by the generic
//! kernel ([`crate::kernel`]: Clock / EventQueue / System).
//!
//! Event scheduling (bit-for-bit equivalent to Phase 1's double for loop):
//! for day d, enqueue `DayOpen(d)` → one `PlayerDay` per player (ascending id)
//! → `DayClose(d)`. Events dequeue in the total (tick, seq) order, and the
//! dequeue order equals the enqueue order — the refactor changed no behavior,
//! and byte-identical golden snapshots are the acceptance line.
//!
//! Per player per day:
//! session-count sample → per-session action choice (dungeon / upgrade /
//! idle) → resolved battle settlement → reward crediting and growth →
//! end-of-day power → idle streak → churn Bernoulli.
//!
//! Determinism: players are processed in ascending id (order does not affect
//! results — random numbers are all key-derived; this merely pins the
//! execution order); replicate r has seed base_seed + r, and cohorts are
//! derived from the replicate seed as well, so replicates are independent
//! and A/B arms are comparable with the same keys (CRN).

mod event;
mod registry;
mod run;
mod system;

pub use event::EventKind;
pub use registry::system_registry;
pub use run::{run, run_with_day_hook, DayHook};

#[cfg(test)]
mod tests;

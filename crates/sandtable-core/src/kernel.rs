//! Generic runtime kernel (doc ch. 05/07): Clock, EventQueue, System trait.
//!
//! A game-agnostic scheduling skeleton, extracted from the Phase 1 slice:
//! - discrete clock [`Clock`]: current tick (macro layer = day);
//! - deterministic event queue [`EventQueue`]: dequeued in total (tick, seq)
//!   order;
//! - system interface [`System`]: the state-mutation entry point, responding
//!   only to events it declared a subscription for.
//!
//! Determinism constraints (doc ch. 07):
//! - events are dequeued in total (tick, seq) order; `seq` is the monotonic
//!   enqueue counter — within a tick, first-in first-out, matching the
//!   traversal order at scheduling time;
//! - in-system state traversal must use ordered containers (players by id
//!   ascending);
//! - random draws must be keyed ([`crate::rng`]); keys and consumption order
//!   stay decoupled.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Discrete clock: current tick (the macro layer's "day").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Clock {
    tick: u64,
}

impl Clock {
    pub fn start() -> Self {
        Self { tick: 0 }
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Advance to t. The tick is monotonically non-decreasing; going
    /// backwards is a programming error (caught by a debug assertion).
    pub fn advance_to(&mut self, t: u64) {
        debug_assert!(t >= self.tick, "时钟回拨 {t} < {}", self.tick);
        self.tick = self.tick.max(t);
    }
}

/// Internal queue node. Comparison looks only at (tick, seq); the event
/// payload takes no part in ordering.
struct Scheduled<E> {
    tick: u64,
    seq: u64,
    event: E,
}

impl<E> PartialEq for Scheduled<E> {
    fn eq(&self, other: &Self) -> bool {
        self.tick == other.tick && self.seq == other.seq
    }
}

impl<E> Eq for Scheduled<E> {}

impl<E> PartialOrd for Scheduled<E> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<E> Ord for Scheduled<E> {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap is a max-heap: invert the comparison so pop yields the
        // smallest (tick, seq)
        (other.tick, other.seq).cmp(&(self.tick, self.seq))
    }
}

/// Deterministic event queue: total (tick, seq) order, FIFO within a tick
/// by enqueue order. Dequeue order corresponds one-to-one with the
/// scheduling order at enqueue time, independent of the heap's internal
/// structure.
pub struct EventQueue<E> {
    heap: BinaryHeap<Scheduled<E>>,
    next_seq: u64,
}

impl<E> Default for EventQueue<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E> EventQueue<E> {
    pub fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            next_seq: 0,
        }
    }

    /// Enqueue: seq takes the monotonically increasing counter (this is what
    /// guarantees FIFO within a tick).
    pub fn push(&mut self, tick: u64, event: E) {
        self.heap.push(Scheduled {
            tick,
            seq: self.next_seq,
            event,
        });
        self.next_seq += 1;
    }

    /// Dequeue the total-order minimum. Returns (tick, event); None when
    /// empty.
    pub fn pop(&mut self) -> Option<(u64, E)> {
        self.heap.pop().map(|s| (s.tick, s.event))
    }

    pub fn len(&self) -> usize {
        self.heap.len()
    }

    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }
}

/// System interface (the minimal form of doc ch. 07's "complex behavior
/// extension interface"):
///
/// ```text
/// System trait
/// ├── name()            system identity
/// ├── subscribed(event) responds only to declared events
/// ├── update(world, tick, event)  state-mutation entry point
/// └── determinism       state traversal in ordered containers;
///                       random draws keyed
/// ```
///
/// External scripts (e.g. rhai) are one carrier for "custom System
/// implementations" — the interface comes first, the carrier is chosen later.
pub trait System<W, E> {
    fn name(&self) -> &'static str;

    /// Subscription declaration: the scheduler dispatches only matching
    /// events to this system.
    fn subscribed(&self, event: &E) -> bool;

    /// State-mutation entry point. `tick` is the moment the event belongs
    /// to (a day at the macro layer).
    fn update(&mut self, world: &mut W, tick: u64, event: E);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_queue_total_order_by_tick_and_seq() {
        let mut q = EventQueue::new();
        q.push(2, "late");
        q.push(1, "c");
        q.push(1, "a");
        q.push(1, "b");
        let order: Vec<(u64, &str)> = std::iter::from_fn(|| q.pop()).collect();
        assert_eq!(order, vec![(1, "c"), (1, "a"), (1, "b"), (2, "late")]);
        assert!(q.is_empty());
    }

    #[test]
    fn event_queue_same_tick_fifo() {
        let mut q = EventQueue::new();
        for day in 1..=3u64 {
            q.push(day, format!("close-{day}"));
            q.push(day, format!("open-{day}"));
            q.push(day, format!("player-{day}"));
        }
        // Within a tick: enqueue order close → open → player (first-in
        // first-out, semantics-independent)
        let first: Vec<String> = (0..3).filter_map(|_| q.pop()).map(|(_, e)| e).collect();
        assert_eq!(first, vec!["close-1", "open-1", "player-1"]);
    }

    #[test]
    fn clock_monotonic() {
        let mut c = Clock::start();
        assert_eq!(c.tick(), 0);
        c.advance_to(3);
        c.advance_to(3); // re-advancing to the same tick is legal
        c.advance_to(7);
        assert_eq!(c.tick(), 7);
    }

    #[test]
    #[should_panic(expected = "时钟回拨")]
    fn clock_rejects_rollback() {
        let mut c = Clock::start();
        c.advance_to(5);
        c.advance_to(1);
    }
}

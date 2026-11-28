//! Simulation event types (macro layer): `SimEvent`'s events plus `EventKind`
//! for schedule-surface snapshots. The event inventory and the subscription
//! surface are registered from one source: adding a SimEvent variant requires
//! the matching EventKind and a probe_event match arm in lockstep, or
//! compilation fails — an inventory miss can never stay silent.
/// Simulation event (macro layer). Each event type has exactly one
/// subscribed system.
#[derive(Debug, Clone, Copy)]
pub(super) enum SimEvent {
    /// Day open: record the alive-at-start count (same-day churn does not
    /// affect that day's churn_rate denominator)
    DayOpen { day: u32 },
    /// Player day: all of one player's behavior and state changes for one
    /// day
    PlayerDay { actor_id: u64, day: u32 },
    /// Day close: stock G(d), Power observations, snapshot-day
    /// distribution
    DayClose { day: u32 },
    /// Gacha session (doc ch. 24 R2): account-creation "pull until hit", at
    /// tick 0 (before day 1)
    GachaRoll { actor_id: u64 },
}

/// Event kind (for schedule-surface snapshots). [`probe_event`]'s match has
/// **no wildcard**: adding a SimEvent variant requires an arm here too, or
/// compilation fails — an inventory miss can never stay silent.
#[derive(Debug, Clone, Copy)]
pub enum EventKind {
    DayOpen,
    PlayerDay,
    DayClose,
    GachaRoll,
}

impl EventKind {
    /// Display name for graphs and logs (same as the SimEvent variant
    /// name).
    pub fn name(self) -> &'static str {
        match self {
            EventKind::DayOpen => "DayOpen",
            EventKind::PlayerDay => "PlayerDay",
            EventKind::DayClose => "DayClose",
            EventKind::GachaRoll => "GachaRoll",
        }
    }
}

pub(super) const ALL_EVENT_KINDS: &[EventKind] = &[
    EventKind::DayOpen,
    EventKind::PlayerDay,
    EventKind::DayClose,
    EventKind::GachaRoll,
];

pub(super) fn probe_event(kind: EventKind) -> SimEvent {
    match kind {
        EventKind::DayOpen => SimEvent::DayOpen { day: 0 },
        EventKind::PlayerDay => SimEvent::PlayerDay {
            actor_id: 0,
            day: 0,
        },
        EventKind::DayClose => SimEvent::DayClose { day: 0 },
        EventKind::GachaRoll => SimEvent::GachaRoll { actor_id: 0 },
    }
}

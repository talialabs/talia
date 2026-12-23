//! How fast an account that refused a start may start again (`transition`).

/// How long a start says something about how much the account can take. An
/// agent accepts a turn before its first retry shows.
pub const OBSERVATION_MS: f64 = 30_000.0;
/// So many at a time, and the account counts as healthy again.
const MAX_RECOVERY_WINDOW: usize = 24;
pub const BACKOFF_MS: f64 = 2_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pressure {
    Healthy,
    Limited(Limited),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limited {
    /// Nothing is known since the server started; otherwise the account did
    /// refuse something.
    pub is_probe: bool,
    /// How many starts may be on their way.
    pub limit: usize,
    pub next_at: f64,
    pub blocked_until: f64,
    pub reduced_at: f64,
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Probe,
    Refused { until: f64, recent: usize },
    QuotaOpened,
    Launch,
    Success { launched_at: f64 },
}

/// The time between two starts.
pub fn spacing(limit: usize) -> f64 {
    (BACKOFF_MS / limit as f64).ceil()
}

impl Pressure {
    pub fn after(self, now: f64, event: Event) -> Self {
        let limited = match (self, event) {
            (Self::Healthy, Event::Probe) => Limited {
                is_probe: true,
                limit: 1,
                reduced_at: now,
                blocked_until: now,
                next_at: now,
            },
            (Self::Healthy, Event::Refused { until, recent }) => Limited {
                is_probe: false,
                limit: reduced(MAX_RECOVERY_WINDOW, recent),
                reduced_at: now,
                blocked_until: until.max(0.0),
                next_at: until.max(0.0),
            },
            (Self::Healthy, _) => return self,
            (Self::Limited(_), Event::Probe) => return self,
            (Self::Limited(state), Event::Refused { until, recent }) => {
                let until = state.blocked_until.max(until);
                // More refusals at the same time only move the deadline.
                let reduces = now - state.reduced_at >= OBSERVATION_MS;
                Limited {
                    is_probe: false,
                    limit: if reduces {
                        reduced(state.limit, recent)
                    } else {
                        state.limit
                    },
                    reduced_at: if reduces { now } else { state.reduced_at },
                    blocked_until: until,
                    next_at: until.max(state.next_at),
                }
            }
            (Self::Limited(state), Event::QuotaOpened) if state.is_probe => return Self::Healthy,
            (Self::Limited(state), Event::QuotaOpened) => Limited {
                blocked_until: now.max(state.blocked_until),
                ..state
            },
            (Self::Limited(state), Event::Launch) => Limited {
                next_at: now + spacing(state.limit),
                ..state
            },
            (Self::Limited(state), Event::Success { launched_at }) => {
                if launched_at < state.blocked_until {
                    return self;
                }
                if state.limit >= MAX_RECOVERY_WINDOW - 1 {
                    return Self::Healthy;
                }
                Limited {
                    limit: state.limit + 1,
                    ..state
                }
            }
        };
        Self::Limited(limited)
    }
}

/// Without the start that was refused, and with room for one of a person.
fn reduced(limit: usize, recent: usize) -> usize {
    limit.saturating_sub(1).min(recent.saturating_sub(2)).max(1)
}

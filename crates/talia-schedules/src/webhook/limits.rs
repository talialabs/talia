//! What is counted of each task's webhook in memory, so that a flood costs
//! little: a sliding minute of each kind of request, and what is queued.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The relay's limit for one task, kept here too: the URL can be called without
/// it.
const PER_MINUTE: usize = 60;
/// Requests a minute that dedupe or a filter turned away and that are logged.
const LOGGED_PER_MINUTE: usize = 10;
/// Deliveries one task holds, so that a stuck task cannot pile them up.
pub(crate) const MAX_QUEUED: usize = 20;

#[derive(Default)]
struct Window {
    taken: Vec<(i64, u64)>,
    /// The first refusal of a full window has been told.
    told: bool,
}

pub(crate) enum Slot {
    Taken(u64),
    /// Full, and nobody has been told yet.
    FirstFull,
    Full,
}

impl Window {
    fn take(&mut self, now: i64, ticket: u64) -> Slot {
        self.taken.retain(|(at, _)| now - at < 60_000);
        if self.taken.len() >= PER_MINUTE {
            let first = !std::mem::replace(&mut self.told, true);
            return if first { Slot::FirstFull } else { Slot::Full };
        }
        self.told = false;
        self.taken.push((now, ticket));
        Slot::Taken(ticket)
    }

    fn full(&self, now: i64) -> bool {
        let recent = self.taken.iter().filter(|(at, _)| now - at < 60_000);
        recent.count() >= PER_MINUTE
    }
}

fn log_slot(windows: &mut HashMap<String, Vec<i64>>, task_id: &str, now: i64) -> bool {
    let recent = windows.entry(task_id.to_owned()).or_default();
    recent.retain(|at| now - at < 60_000);
    let free = recent.len() < LOGGED_PER_MINUTE;
    if free {
        recent.push(now);
    }
    free
}

#[derive(Default)]
pub(crate) struct Limits {
    /// Requests that start work.
    runs: HashMap<String, Window>,
    /// Requests not yet checked; a valid one gives its place back.
    checks: HashMap<String, Window>,
    dedupe_log: HashMap<String, Vec<i64>>,
    filtered_log: HashMap<String, Vec<i64>>,
    /// Deliveries waiting for their run, by task and the time it was made.
    queued: HashMap<(String, String), usize>,
    /// One delivery of a task runs at a time.
    permits: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Tasks whose held deliveries are being sent.
    sending: HashSet<String>,
    tickets: u64,
}

impl Limits {
    pub(crate) fn run_slot(&mut self, task_id: &str, now: i64) -> Slot {
        self.tickets += 1;
        let window = self.runs.entry(task_id.to_owned()).or_default();
        window.take(now, self.tickets)
    }

    pub(crate) fn runs_full(&self, task_id: &str, now: i64) -> bool {
        self.runs
            .get(task_id)
            .is_some_and(|window| window.full(now))
    }

    pub(crate) fn check_slot(&mut self, task_id: &str, now: i64) -> Slot {
        self.tickets += 1;
        let window = self.checks.entry(task_id.to_owned()).or_default();
        window.take(now, self.tickets)
    }

    pub(crate) fn give_back_check(&mut self, task_id: &str, ticket: u64) {
        if let Some(window) = self.checks.get_mut(task_id) {
            window.taken.retain(|(_, held)| *held != ticket);
        }
    }

    pub(crate) fn dedupe_log_slot(&mut self, task_id: &str, now: i64) -> bool {
        log_slot(&mut self.dedupe_log, task_id, now)
    }

    pub(crate) fn filtered_log_slot(&mut self, task_id: &str, now: i64) -> bool {
        log_slot(&mut self.filtered_log, task_id, now)
    }

    pub(crate) fn queued(&self, task: &(String, String)) -> usize {
        self.queued.get(task).copied().unwrap_or(0)
    }

    pub(crate) fn queue(&mut self, task: (String, String)) {
        *self.queued.entry(task).or_default() += 1;
    }

    pub(crate) fn unqueue(&mut self, task: &(String, String)) {
        if let Some(count) = self.queued.get_mut(task) {
            *count -= 1;
            if *count == 0 {
                self.queued.remove(task);
            }
        }
    }

    pub(crate) fn permit(&mut self, task_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(self.permits.entry(task_id.to_owned()).or_default())
    }

    /// Whether the caller is now the one that sends the task's held
    /// deliveries.
    pub(crate) fn start_sending(&mut self, task_id: &str) -> bool {
        self.sending.insert(task_id.to_owned())
    }

    pub(crate) fn stop_sending(&mut self, task_id: &str) {
        self.sending.remove(task_id);
    }

    pub(crate) fn forget(&mut self, task_id: &str) {
        self.runs.remove(task_id);
        self.checks.remove(task_id);
        self.dedupe_log.remove(task_id);
        self.filtered_log.remove(task_id);
        self.permits.remove(task_id);
    }
}

#[cfg(test)]
mod tests {
    use super::{Limits, Slot};

    #[test]
    fn a_minute_holds_sixty_and_the_first_refusal_is_told_once() {
        let mut limits = Limits::default();
        assert!((0..60).all(|_| matches!(limits.run_slot("t", 1_000), Slot::Taken(_))));
        assert!(matches!(limits.run_slot("t", 1_000), Slot::FirstFull));
        assert!(matches!(limits.run_slot("t", 60_999), Slot::Full));
        assert!(matches!(limits.run_slot("u", 60_999), Slot::Taken(_)));
        assert!(matches!(limits.run_slot("t", 61_000), Slot::Taken(_)));
    }

    #[test]
    fn a_checked_request_gives_its_place_back() {
        let mut limits = Limits::default();
        for _ in 0..100 {
            let Slot::Taken(ticket) = limits.check_slot("t", 0) else {
                panic!("full");
            };
            limits.give_back_check("t", ticket);
        }
    }
}

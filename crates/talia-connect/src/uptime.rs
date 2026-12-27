//! Whether this machine is usually on. Other devices do not wait for one that is
//! often off, and new work goes rather to one that stays. Upstream:
//! `cloud/alwaysOn.ts`.

use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use talia_kernel::Env;

use crate::files::{FileError, Files};

/// There is one regular check in each.
const SLOT_MILLIS: i64 = 5 * 60_000;
const A_DAY: i64 = 288;
const DAYS: i64 = 3;
/// 22 of 24 hours: room for a restart or an update, and not for a night.
const ENOUGH: usize = 264;

/// When this machine was on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct History {
    /// The first slot that was looked at. What was before is not known.
    since: i64,
    /// The slots (five minutes, counted from 1970) in which it was on, ascending.
    slots: Vec<i64>,
}

fn slot_of(now_millis: i64) -> i64 {
    now_millis.div_euclid(SLOT_MILLIS)
}

/// `recordUptime`: with the slot of now. `None` when that is there already.
fn recorded(history: Option<&History>, now_millis: i64) -> Option<History> {
    let slot = slot_of(now_millis);
    let slots = history.map_or(&[][..], |history| &history.slots);
    if slots.last() == Some(&slot) {
        return None;
    }
    let oldest = slot - A_DAY * DAYS;
    // One after this comes from a clock that was put back.
    let kept = slots.iter().filter(|it| (oldest..slot).contains(*it));
    Some(History {
        since: history.map_or(slot, |history| history.since.min(slot)),
        slots: kept.copied().chain([slot]).collect(),
    })
}

/// `classifyAlwaysOn`: by two of the last three days, so that one with some work
/// on the machine changes nothing. `None` until two whole days are known. The
/// slot of now does not count, for its check may still come.
fn always_on(history: &History, now_millis: i64) -> Option<bool> {
    let end = slot_of(now_millis);
    let (mut on, mut off) = (0, 0);
    for day in 1..=DAYS {
        let from = end - A_DAY * day;
        if from < history.since {
            break;
        }
        let that_day = from..from + A_DAY;
        let slots = history.slots.iter().filter(|it| that_day.contains(*it));
        if slots.count() >= ENOUGH {
            on += 1;
        } else {
            off += 1;
        }
    }
    match (on, off) {
        (2.., _) => Some(true),
        (_, 2..) => Some(false),
        _ => None,
    }
}

pub(crate) struct Uptime {
    files: Files,
    env: Env,
    /// What the file says, as far as it could be read.
    known: Mutex<Option<History>>,
}

impl Uptime {
    pub(crate) fn new(files: Files, env: Env) -> Self {
        Self {
            files,
            env,
            known: Mutex::default(),
        }
    }

    fn known(&self) -> std::sync::MutexGuard<'_, Option<History>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads what was written down before this start.
    pub(crate) async fn load(&self) {
        self.keep(self.files.aside(Files::uptime).await);
    }

    /// Writes down that this machine is on now. What cannot be read is left as it
    /// is: the slot of now in its place would cost days, and without it only five
    /// minutes are missing.
    pub(crate) async fn is_on(&self) {
        let now = self.env.clock.now_millis();
        let written = self.files.aside(move |files| {
            let before = files.uptime()?;
            let Some(next) = recorded(before.as_ref(), now) else {
                return Ok(before);
            };
            files.set_uptime(&next)?;
            Ok(Some(next))
        });
        self.keep(written.await);
    }

    fn keep(&self, read: Result<Option<History>, FileError>) {
        match read {
            Ok(history) => *self.known() = history,
            Err(error) => tracing::warn!(%error, "could not keep when this machine is on"),
        }
    }

    pub(crate) fn always_on(&self) -> Option<bool> {
        always_on(self.known().as_ref()?, self.env.clock.now_millis())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_machine_stays_on_when_it_does_for_upstream() {
        let recording = include_str!("../tests/upstream/expected/uptime.json");
        let recording: Value = serde_json::from_str(recording).unwrap();
        let courses = recording["courses"].as_array().unwrap();
        assert_eq!(courses.len(), 14);
        let mut answers = Vec::new();
        for course in courses {
            let name = &course["name"];
            let mut now = course["from"].as_i64().unwrap();
            let mut history = None;
            for part in course["parts"].as_array().unwrap() {
                for _ in 0..part["on"].as_u64().unwrap() {
                    history = recorded(history.as_ref(), now).or(history);
                    now += part["every"].as_i64().unwrap();
                }
                now += part["then"].as_i64().unwrap();
                let history = history.as_ref().unwrap();
                let kept = json!({
                    "since": history.since,
                    "count": history.slots.len(),
                    "first": history.slots.first(),
                    "last": history.slots.last(),
                    "sum": history.slots.iter().sum::<i64>(),
                });
                assert_eq!(kept, part["kept"], "{name}");
                for asked in part["asked"].as_array().unwrap() {
                    let after = asked["after"].as_i64().unwrap();
                    let answer = always_on(history, now + after);
                    assert_eq!(json!(answer), asked["alwaysOn"], "{name}, {after}");
                    answers.push(answer);
                }
            }
        }
        for answer in [None, Some(false), Some(true)] {
            assert!(answers.contains(&answer), "{answer:?}");
        }
    }
}

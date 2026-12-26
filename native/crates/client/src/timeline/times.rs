//! How long a turn took, for the line that folds it away (`turnElapsedMs` in the web app's
//! `MessagesTimeline.logic.ts`). The run's own times count only for the latest turn; every other
//! turn goes from the message that began it to the last thing in it, which is all an older page
//! brings.

use std::collections::HashMap;
use std::sync::Arc;

use crate::thread::{Item, Kind, ThreadView};
use crate::time::{Millis, optional};
use crate::wire::TurnItem;

/// An attempt that a later one of the same run replaced.
#[derive(Debug)]
pub struct Superseded {
    pub id: String,
    pub ended: Option<Millis>,
}

/// What a `notification` tells of, as far as joining the turn it woke goes.
#[derive(Debug)]
pub struct Report {
    pub outcome: String,
    /// The source's kind: `delegated_task`, `subagent`, and so on.
    pub of: String,
    pub tasks: Vec<String>,
    pub run: Option<String>,
    pub child: Option<String>,
}

/// What the provider says an agent's message is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Unsaid,
    Commentary,
    Final,
}

/// The times of one item as the web app's timeline has them, and what its folds ask of it.
#[derive(Clone, Debug, Default)]
pub struct Stamp {
    /// `startedAt`, else `updatedAt`.
    pub(super) created: Option<Millis>,
    pub(super) updated: Option<Millis>,
    /// When it ended: a message at its last change, work that a stop cut short when it stopped,
    /// and all else when it was made.
    pub(super) end: Option<Millis>,
    /// The superseded attempt it was made in.
    pub attempt: Option<Arc<Superseded>>,
    /// The attempt it was made in, of its turn's. None where the nodes it hangs on are not known, as
    /// of a call that came with a page of older rows.
    pub made_in: Option<i64>,
    /// An error of a provider that is trying again.
    pub retrying: bool,
    /// How many tests a command says failed.
    pub failed_tests: Option<u64>,
    /// Of a notification.
    pub report: Option<Arc<Report>>,
    pub phase: Phase,
    /// A message sent while the turn went on (`delivery: "async"`).
    pub aside: bool,
}

/// By the id of the item.
pub type Stamps = HashMap<Arc<str>, Stamp>;

impl Stamp {
    pub(crate) fn of(item: &TurnItem) -> Self {
        let updated = optional(item.updated_at.as_ref());
        let created = optional(item.started_at.as_ref()).or(updated);
        let cut = matches!(item.status.as_str(), "interrupted" | "cancelled");
        let end = match item.kind.as_str() {
            "user_message" | "assistant_message" => updated,
            _ if cut => optional(item.completed_at.as_ref()).max(created),
            _ => created,
        };
        Self {
            created,
            updated,
            end,
            attempt: None,
            made_in: None,
            retrying: item.kind == "error"
                && item.status == "running"
                && item.retry["attempt"].is_u64(),
            failed_tests: item.failed_test_count,
            report: (item.kind == "notification").then(|| {
                let source = item.source.as_ref();
                Arc::new(Report {
                    outcome: item.outcome.as_str().unwrap_or_default().to_owned(),
                    of: source.map(|source| source.work.clone()).unwrap_or_default(),
                    tasks: source
                        .map(|source| source.task_ids.clone())
                        .unwrap_or_default(),
                    run: item.source_run_id.clone(),
                    child: source.and_then(|source| source.child_thread_id.clone()),
                })
            }),
            phase: match item.phase.as_deref() {
                Some("commentary") => Phase::Commentary,
                Some("final_answer") => Phase::Final,
                _ => Phase::Unsaid,
            },
            aside: item.kind == "assistant_message" && item.delivery.as_deref() == Some("async"),
        }
    }
}

pub(super) fn stamp(stamps: &Stamps, item: &Item) -> Stamp {
    stamps
        .get(item.id.as_str())
        .cloned()
        .unwrap_or_else(|| Stamp {
            created: item.started.or(item.completed),
            updated: item.completed.or(item.started),
            end: item.completed.or(item.started),
            attempt: None,
            made_in: None,
            retrying: false,
            failed_tests: None,
            report: None,
            phase: Phase::Unsaid,
            aside: false,
        })
}

#[derive(Default)]
struct Turn {
    /// When the message or the wake that began it was made.
    asked: Option<Millis>,
    first: Option<Millis>,
    /// When the last reply last changed.
    replied: Option<Millis>,
    last: Option<Millis>,
}

/// The times of the turns of a thread, read once for all their folds.
pub(super) struct Turns<'a> {
    stamps: &'a Stamps,
    turns: HashMap<&'a str, Turn>,
}

impl<'a> Turns<'a> {
    /// `elsewhere` holds the items that are not of the turn whose run they name.
    pub(super) fn of(thread: &'a ThreadView, elsewhere: &HashMap<&str, Option<&str>>) -> Self {
        let mut turns: HashMap<&str, Turn> = HashMap::new();
        for item in thread.items.iter() {
            if elsewhere.contains_key(item.id.as_str()) {
                continue;
            }
            let Some(run) = item.run.as_deref() else {
                continue;
            };
            let turn = turns.entry(run).or_default();
            let at = stamp(&thread.stamps, item);
            let began = turn.first.is_none();
            match &item.kind {
                Kind::User { steer: Some(_), .. } => {}
                Kind::User { .. } | Kind::Wake(_) if began => {
                    turn.asked = turn.asked.or(at.created);
                }
                // What the server says of itself is no work.
                Kind::User { .. } | Kind::Notice { .. } => {}
                // A card a subagent leaves behind the reply adds no time.
                Kind::Agent(_) if turn.replied.is_some() => {}
                kind => {
                    turn.first = turn.first.or(at.created);
                    turn.last = at.end;
                    if matches!(kind, Kind::Assistant { .. }) {
                        turn.replied = at.updated;
                    }
                }
            }
        }
        Self {
            stamps: &thread.stamps,
            turns,
        }
    }

    /// From what began the turn to its end.
    pub(super) fn whole(&self, run: &str) -> Option<Millis> {
        let turn = self.turns.get(run)?;
        let start = turn.asked.or(turn.first)?;
        Some((turn.last.max(turn.replied)? - start).max(0))
    }

    /// From the message sent into the turn to the last thing that followed it.
    pub(super) fn after(&self, steer: &Item, segment: &[Arc<Item>]) -> Option<Millis> {
        let start = stamp(self.stamps, steer).created?;
        let mut replied = false;
        let mut end = None;
        for item in segment.iter().rev() {
            replied |= matches!(item.kind, Kind::Assistant { .. });
            // Read backwards: a subagent is late when no reply follows it here.
            let late = matches!(item.kind, Kind::Agent(_)) && !replied;
            if !late && !matches!(item.kind, Kind::Notice { .. }) {
                end = end.max(stamp(self.stamps, item).end);
            }
        }
        Some((end.unwrap_or(start) - start).max(0))
    }
}

#[cfg(test)]
mod tests;

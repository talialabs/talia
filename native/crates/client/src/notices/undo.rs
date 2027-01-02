//! "Undo" of what was done to a thread of the list: how it goes back (`planThreadUndo`), and what
//! the sidebar says of it (`showThreadUndoNotice.ts`, `SidebarThreadUndoNotice.tsx`).

use serde_json::{Value, json};

use crate::shell::ThreadRow;
use crate::threads::actions;
use crate::time::Millis;

/// How long it can be undone.
pub const LASTING: Millis = 5_000;

/// What was done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Done {
    Settled,
    Snoozed,
    Unpinned,
    Archived,
    /// A draft was thrown away. No server has a part in the way back.
    Discarded,
}

/// The state an action moves a thread in or out of: a newer action on it takes the older one's
/// undo away (`threadUndo.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Claim {
    Settle,
    Snooze,
    Pin,
    Archive,
    Discard,
}

impl Done {
    #[must_use]
    pub fn claim(self) -> Claim {
        match self {
            Self::Settled => Claim::Settle,
            Self::Snoozed => Claim::Snooze,
            Self::Unpinned => Claim::Pin,
            Self::Archived => Claim::Archive,
            Self::Discarded => Claim::Discard,
        }
    }

    /// What stands beside "Undo" in the sidebar.
    #[must_use]
    pub fn short(self, count: usize) -> String {
        let word = match self {
            Self::Settled => "Settled",
            Self::Snoozed => "Snoozed",
            Self::Unpinned => "Unpinned",
            Self::Archived => "Archived",
            Self::Discarded => "Discarded",
        };
        match count {
            1 => format!("{word},"),
            more => format!("{word} {more},"),
        }
    }

    /// What a screen reader is told of it.
    #[must_use]
    pub fn summary(self, count: usize) -> String {
        let word = match self {
            Self::Settled => "Settled",
            Self::Snoozed => "Snoozed",
            Self::Unpinned => "Unpinned",
            Self::Archived => "Archived",
            Self::Discarded => "Discarded",
        };
        format!("{word} {}", self.counted(count))
    }

    /// What a screen reader is told once it is undone.
    #[must_use]
    pub fn undone(self, count: usize) -> String {
        let word = match self {
            Self::Settled => "settle",
            Self::Snoozed => "snooze",
            Self::Unpinned => "unpin",
            Self::Archived => "archive",
            Self::Discarded => "discard",
        };
        format!("Undid {word} of {}", self.counted(count))
    }

    fn counted(self, count: usize) -> String {
        let noun = if self == Self::Discarded {
            "draft"
        } else {
            "thread"
        };
        match count {
            1 => format!("1 {noun}"),
            more => format!("{more} {noun}s"),
        }
    }

    /// The title of the message when it cannot be done.
    #[must_use]
    pub fn failed(self) -> &'static str {
        match self {
            Self::Settled => "Failed to undo settle",
            Self::Snoozed => "Failed to wake thread",
            Self::Unpinned => "Failed to undo unpin",
            Self::Archived => "Failed to undo archive",
            Self::Discarded => "Failed to restore draft",
        }
    }
}

/// One command of the way back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// With when it had been left active before, or that it had not.
    Unsettle(Option<String>),
    /// When that was is not known: the server writes its own time.
    UnsettleNow,
    ReorderActive(String),
    /// In its place among the pinned ones, if it had one.
    Pin(Option<String>),
    Snooze(String),
    Unsnooze,
    Unarchive,
}

impl Step {
    #[must_use]
    pub fn command(&self, command: &str, thread: &str) -> Value {
        match self {
            Self::Unsettle(at) => {
                let mut value = actions::unsettle(command, thread);
                value["restoreUnsettledAt"] = json!(at);
                value
            }
            Self::UnsettleNow => actions::unsettle(command, thread),
            Self::ReorderActive(key) => {
                let mut value = plain("thread.active.reorder", command, thread);
                value["orderKey"] = key.as_str().into();
                value
            }
            Self::Pin(key) => {
                let mut value = actions::pin(command, thread);
                if let Some(key) = key {
                    value["orderKey"] = key.as_str().into();
                }
                value
            }
            Self::Snooze(until) => actions::snooze(command, thread, until),
            Self::Unsnooze => actions::unsnooze(command, thread),
            Self::Unarchive => actions::unarchive(command, thread),
        }
    }

    /// Whether a refusal of it says no more than that its time has passed
    /// (`isExpiredSnoozeRestoreFailure`): then there is nothing to restore.
    #[must_use]
    pub fn expired(&self, refusal: &str) -> bool {
        matches!(self, Self::Snooze(_)) && refusal.contains("is not in the future")
    }
}

fn plain(kind: &str, command: &str, thread: &str) -> Value {
    json!({"type": kind, "commandId": command, "threadId": thread})
}

/// The way back from `done` for the thread as it is before (`planThreadUndo`).
#[must_use]
pub fn plan(done: Done, row: &ThreadRow) -> Vec<Step> {
    let snooze = row.snoozed_until().map(|at| Step::Snooze(at.to_owned()));
    let pin = Step::Pin(row.pin_order().map(str::to_owned));
    match done {
        Done::Archived => vec![Step::Unarchive],
        Done::Discarded => Vec::new(),
        Done::Snoozed => vec![snooze.unwrap_or(Step::Unsnooze)],
        // Pinning takes the snooze off, so that goes back after it.
        Done::Unpinned => [Some(pin), snooze].into_iter().flatten().collect(),
        // Settling takes the pin and the place among the active ones off. The server takes no
        // new place while a thread is pinned, so that goes first.
        Done::Settled => {
            let mut steps = vec![if row.unsettled_guessed {
                Step::UnsettleNow
            } else {
                Step::Unsettle(row.unsettled_at.clone())
            }];
            steps.extend(row.active_key.clone().map(Step::ReorderActive));
            steps.extend(row.pinned.then_some(pin));
            steps.extend(snooze);
            steps
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;
    use crate::shell::{ThreadRow, ThreadState};

    #[test]
    fn the_way_back_from_settling_restores_the_place_and_the_pin() {
        let mut row = ThreadRow::sample("t", "Lamp", "Lighthouse", ThreadState::Idle, 0);
        assert_eq!(plan(Done::Settled, &row), [Step::Unsettle(None)]);
        row.pinned = true;
        row.active_key = Some("b".into());
        row.unsettled_at = Some("2026-12-23T10:00:00.000Z".into());
        assert_eq!(
            plan(Done::Settled, &row),
            [
                Step::Unsettle(Some("2026-12-23T10:00:00.000Z".into())),
                Step::ReorderActive("b".into()),
                Step::Pin(None),
            ]
        );
        assert_eq!(plan(Done::Unpinned, &row), [Step::Pin(None)]);
        assert_eq!(plan(Done::Snoozed, &row), [Step::Unsnooze]);
    }

    #[test]
    fn every_step_is_a_command_of_the_contract() {
        let steps = [
            Step::Unsettle(None),
            Step::UnsettleNow,
            Step::Unsettle(Some("2026-12-23T10:00:00.000Z".into())),
            Step::ReorderActive("b".into()),
            Step::Pin(Some("a".into())),
            Step::Pin(None),
            Step::Snooze("2026-12-24T10:00:00.000Z".into()),
            Step::Unsnooze,
            Step::Unarchive,
        ];
        for step in steps {
            let value = step.command("c", "t");
            let read: Result<Command, _> = serde_json::from_value(value.clone());
            assert!(read.is_ok(), "{value}: {:?}", read.err());
        }
    }

    #[test]
    fn what_is_said_counts_the_threads() {
        assert_eq!(Done::Settled.short(1), "Settled,");
        assert_eq!(Done::Snoozed.short(3), "Snoozed 3,");
        assert_eq!(Done::Archived.summary(2), "Archived 2 threads");
        assert_eq!(Done::Unpinned.undone(1), "Undid unpin of 1 thread");
        assert_eq!(Done::Discarded.summary(2), "Discarded 2 drafts");
        assert_eq!(Done::Discarded.undone(1), "Undid discard of 1 draft");
    }
}

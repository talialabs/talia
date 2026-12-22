//! What the menu of a thread's row does, as commands of the contract (`operations/commands.ts`).
//! [`delete`] is apart: it takes something away for good.

use serde_json::{Value, json};

fn simple(kind: &str, command: &str, thread: &str) -> Value {
    json!({"type": kind, "commandId": command, "threadId": thread})
}

/// The user has seen the thread as of `visited_at`; `opened` for the first one after opening it.
#[must_use]
pub fn visit(command: &str, thread: &str, visited_at: &str, opened: bool) -> Value {
    let mut value = simple("thread.visit", command, thread);
    value["visitedAt"] = visited_at.into();
    if opened {
        value["opened"] = true.into();
    }
    value
}

#[must_use]
pub fn mark_unread(command: &str, thread: &str) -> Value {
    simple("thread.mark-unread", command, thread)
}

#[must_use]
pub fn settle(command: &str, thread: &str) -> Value {
    simple("thread.settle", command, thread)
}

#[must_use]
pub fn unsettle(command: &str, thread: &str) -> Value {
    let mut value = simple("thread.unsettle", command, thread);
    value["reason"] = "user".into();
    value
}

#[must_use]
pub fn pin(command: &str, thread: &str) -> Value {
    simple("thread.pin", command, thread)
}

#[must_use]
pub fn unpin(command: &str, thread: &str) -> Value {
    simple("thread.unpin", command, thread)
}

/// Hides the thread until `until` (an ISO 8601 time).
#[must_use]
pub fn snooze(command: &str, thread: &str, until: &str) -> Value {
    let mut value = simple("thread.snooze", command, thread);
    value["snoozedUntil"] = until.into();
    value
}

#[must_use]
pub fn unsnooze(command: &str, thread: &str) -> Value {
    let mut value = simple("thread.unsnooze", command, thread);
    value["reason"] = "user".into();
    value
}

#[must_use]
pub fn archive(command: &str, thread: &str) -> Value {
    simple("thread.archive", command, thread)
}

#[must_use]
pub fn unarchive(command: &str, thread: &str) -> Value {
    simple("thread.unarchive", command, thread)
}

#[must_use]
pub fn rename(command: &str, thread: &str, title: &str) -> Value {
    let mut value = simple("thread.metadata.update", command, thread);
    value["title"] = title.into();
    value
}

#[must_use]
pub fn regenerate_title(command: &str, thread: &str) -> Value {
    let mut value = simple("thread.metadata.update", command, thread);
    value["regenerateTitle"] = true.into();
    value
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    #[test]
    fn the_contract_reads_every_command() {
        let (id, thread) = ("command:1", "thread:1");
        let at = "2026-12-22T10:00:00.000Z";
        let commands = [
            visit(id, thread, at, true),
            visit(id, thread, at, false),
            mark_unread(id, thread),
            settle(id, thread),
            unsettle(id, thread),
            pin(id, thread),
            unpin(id, thread),
            snooze(id, thread, at),
            unsnooze(id, thread),
            archive(id, thread),
            unarchive(id, thread),
            rename(id, thread, "A new name"),
            regenerate_title(id, thread),
        ];
        for sent in commands {
            serde_json::from_value::<Command>(sent.clone())
                .unwrap_or_else(|error| panic!("{sent}: {error}"));
        }
    }
}

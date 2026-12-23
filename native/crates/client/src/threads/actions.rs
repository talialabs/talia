//! What the menu of a thread's row does, as commands of the contract (`operations/commands.ts`).
//! [`delete`] is apart: it takes something away for good.

use serde_json::{Value, json};

use crate::shell::{Section, ThreadRow};
use crate::time::Millis;

/// An entry of the menu of a thread's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Pin,
    Unpin,
    /// Its entry opens the times of [`super::snooze`].
    Snooze,
    Wake,
    Settle,
    Unsettle,
    MarkUnread,
    Rename,
    RegenerateTitle,
    CopyLink,
    /// Its entry opens what else of the thread can be copied.
    CopyOther,
    Archive,
    /// Asked first; what it does is in [`delete`].
    Delete,
}

impl RowAction {
    /// As the web app's sidebar says it (`buildSidebarThreadMenuItems`).
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Pin => "Pin",
            Self::Unpin => "Unpin",
            Self::Snooze => "Snooze",
            Self::Wake => "Wake",
            Self::Settle => "Settle",
            Self::Unsettle => "Un-settle",
            Self::MarkUnread => "Mark unread",
            Self::Rename => "Rename…",
            Self::RegenerateTitle => "Regenerate title",
            Self::CopyLink => "Copy link",
            Self::CopyOther => "Copy other",
            Self::Archive => "Archive",
            Self::Delete => "Delete…",
        }
    }

    /// What the web app's toast says when the server refuses.
    #[must_use]
    pub fn failed(self) -> &'static str {
        match self {
            Self::Pin => "Failed to pin thread",
            Self::Unpin => "Failed to unpin thread",
            Self::Snooze => "Failed to snooze thread",
            Self::Wake => "Failed to wake thread",
            Self::Settle => "Failed to settle thread",
            Self::Unsettle => "Failed to un-settle thread",
            Self::MarkUnread => "Failed to mark thread unread",
            Self::Rename => "Failed to rename thread",
            Self::RegenerateTitle => "Failed to regenerate thread title",
            Self::CopyLink | Self::CopyOther => "Failed to copy thread",
            Self::Archive => "Failed to archive thread",
            Self::Delete => "Failed to delete thread",
        }
    }

    /// The command that does it; a rename needs its title first, a deletion its question and a
    /// snooze its time. Copying is done here, without the server.
    #[must_use]
    pub fn command(self, command: &str, thread: &str) -> Option<Value> {
        Some(match self {
            Self::Pin => pin(command, thread),
            Self::Unpin => unpin(command, thread),
            Self::Wake => unsnooze(command, thread),
            Self::Settle => settle(command, thread),
            Self::Unsettle => unsettle(command, thread),
            Self::MarkUnread => mark_unread(command, thread),
            Self::RegenerateTitle => regenerate_title(command, thread),
            Self::Archive => archive(command, thread),
            Self::Snooze | Self::Rename | Self::CopyLink | Self::CopyOther | Self::Delete => {
                return None;
            }
        })
    }
}

/// One line of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub action: RowAction,
    pub enabled: bool,
    /// A line is drawn above it.
    pub separated: bool,
}

/// What the menu of a row can do besides what every server and every build of it can.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    /// The server writes titles (`threadTitleRegeneration`).
    pub titles: bool,
    /// The server's address is known, to make a link with.
    pub links: bool,
}

/// The menu of a row, in the web app's order. What this app has not built is not listed.
#[must_use]
pub fn entries(row: &ThreadRow, now: Millis, offers: Offers) -> Vec<Entry> {
    let entry = |action, enabled, separated| Entry {
        action,
        enabled,
        separated,
    };
    let pin = if row.pinned {
        RowAction::Unpin
    } else {
        RowAction::Pin
    };
    let settle = if row.settled {
        RowAction::Unsettle
    } else {
        RowAction::Settle
    };
    let snooze = if row.section == Section::Snoozed {
        entry(RowAction::Wake, true, false)
    } else {
        entry(RowAction::Snooze, row.can_snooze(now), false)
    };
    let mut all = vec![entry(pin, true, false), snooze, entry(settle, true, false)];
    if row.can_mark_unread {
        all.push(entry(RowAction::MarkUnread, true, false));
    }
    all.push(entry(RowAction::Rename, true, true));
    if offers.titles {
        all.push(entry(RowAction::RegenerateTitle, !row.retitling, false));
    }
    if offers.links {
        all.push(entry(RowAction::CopyLink, true, true));
    }
    all.push(entry(RowAction::CopyOther, true, !offers.links));
    all.push(entry(RowAction::Archive, row.can_archive, true));
    all.push(entry(RowAction::Delete, true, false));
    all
}

/// The address that opens a thread in the server's own web app, which it takes back as a link to
/// the thread when pasted into a message (`hostedThreadLink`).
#[must_use]
pub fn thread_link(origin: &str, environment: &str, thread: &str) -> String {
    format!(
        "{}/threads/{}/{}",
        origin.trim_end_matches('/'),
        segment(environment),
        segment(thread)
    )
}

/// `encodeURIComponent`, and the marks it leaves as they are (`hostedSegment`).
fn segment(id: &str) -> String {
    id.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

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

/// Pins the thread at a place among the pinned ones (`shell::order`).
#[must_use]
pub fn pin_at(command: &str, thread: &str, key: &str) -> Value {
    let mut value = simple("thread.pin", command, thread);
    value["orderKey"] = key.into();
    value
}

#[must_use]
pub fn reorder_pinned(command: &str, thread: &str, key: &str) -> Value {
    let mut value = simple("thread.pin.reorder", command, thread);
    value["orderKey"] = key.into();
    value
}

/// Places the thread among the active ones (`shell::order`).
#[must_use]
pub fn reorder_active(command: &str, thread: &str, key: &str) -> Value {
    let mut value = simple("thread.active.reorder", command, thread);
    value["orderKey"] = key.into();
    value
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
    fn the_menu_offers_what_the_row_can_take() {
        use crate::shell::ThreadState;

        let words = |row: &ThreadRow| {
            let offers = Offers {
                titles: true,
                links: true,
            };
            let entries = entries(row, 0, offers).into_iter();
            entries
                .map(|entry| (entry.action.words(), entry.enabled))
                .collect::<Vec<_>>()
        };
        let done = ThreadRow::sample("t", "Lamp", "Lighthouse", ThreadState::Completed, 0);
        assert_eq!(
            words(&done),
            [
                ("Pin", true),
                ("Snooze", true),
                ("Settle", true),
                ("Mark unread", true),
                ("Rename…", true),
                ("Regenerate title", true),
                ("Copy link", true),
                ("Copy other", true),
                ("Archive", true),
                ("Delete…", true)
            ]
        );
        let mut running =
            ThreadRow::sample("t", "Lamp", "Lighthouse", ThreadState::Working, 0).settled();
        running.pinned = true;
        assert_eq!(
            words(&running),
            [
                ("Unpin", true),
                ("Snooze", true),
                ("Un-settle", true),
                ("Rename…", true),
                ("Regenerate title", true),
                ("Copy link", true),
                ("Copy other", true),
                ("Archive", false),
                ("Delete…", true)
            ]
        );
        let asleep =
            ThreadRow::sample("t", "Lamp", "Lighthouse", ThreadState::Idle, 0).snoozed(60_000);
        assert_eq!(words(&asleep)[1], ("Wake", true));
        let waiting = ThreadRow::sample("t", "Lamp", "Lighthouse", ThreadState::NeedsApproval, 0);
        assert_eq!(words(&waiting)[1], ("Snooze", false));

        // What the server or this window cannot do is left out, and the groups stay apart.
        let mut renaming = ThreadRow::sample("t", "Lamp", "Lighthouse", ThreadState::Idle, 0);
        renaming.retitling = true;
        let retitled = entries(
            &renaming,
            0,
            Offers {
                titles: true,
                links: false,
            },
        );
        let title = retitled
            .iter()
            .find(|entry| entry.action == RowAction::RegenerateTitle);
        assert!(title.is_some_and(|entry| !entry.enabled));
        let copy = retitled
            .iter()
            .find(|entry| entry.action == RowAction::CopyOther);
        assert!(copy.is_some_and(|entry| entry.separated));
    }

    #[test]
    fn a_link_to_a_thread_is_written_as_the_web_app_reads_it() {
        // What `hostedThreadLink` writes for the same two ids.
        assert_eq!(
            thread_link(
                "http://127.0.0.1:3773",
                "env-1",
                "thread:delegated-task:command%3Amcp.(a b)"
            ),
            "http://127.0.0.1:3773/threads/env-1/thread%3Adelegated-task%3Acommand%253Amcp%2E%28a%20b%29"
        );
    }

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
            reorder_active(id, thread, "0zzn"),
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

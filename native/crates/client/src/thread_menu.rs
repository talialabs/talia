//! The rest of a thread's menu: the menu of a thread's tab and title (`useThreadActionMenu`,
//! `buildThreadActionMenuItems`), and what it adds to the menu of a row ("Move to project…",
//! "Turn into project"). Which entries stand there, in what order and when; the commands they send.
//!
//! Left out, as this app has no such thing yet: find in the conversation, popping the thread out,
//! groups and a guest's link.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::find::fold;
use crate::handoff::Handoff;
use crate::shell::{Section, ThreadRow};
use crate::time::Millis;
use crate::wire::{Project, Thread};

/// What the menu needs of a thread that its row does not say otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// "Auto-settle behavior" is "Never".
    pub never_settles: bool,
    pub side_chat: bool,
    /// Another project can take it (`threadCanChangeProject`).
    pub movable: bool,
    /// How the last asking for a new title ended.
    pub retitled: Option<Retitled>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retitled {
    /// The command that asked.
    pub request: String,
    /// `renamed`, `unchanged` or `failed`.
    pub status: String,
    pub message: Option<String>,
}

/// What is to be said of a title that was asked for (`titleRegenerationToast`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Title {
    /// The new one shows by itself.
    Renamed,
    Kept,
    Failed(String),
}

impl Retitled {
    #[must_use]
    pub fn said(&self) -> Title {
        match self.status.as_str() {
            "unchanged" => Title::Kept,
            "failed" => {
                let message = self.message.clone();
                Title::Failed(message.unwrap_or_else(|| "Title generation failed.".to_owned()))
            }
            _ => Title::Renamed,
        }
    }
}

impl Facts {
    #[must_use]
    pub(crate) fn of(thread: &Thread) -> Self {
        let lineage = &thread.lineage;
        let side_chat = lineage.side_chat == Some(true);
        let retitled = thread.last_title_regeneration.as_ref().and_then(|last| {
            Some(Retitled {
                request: last["requestId"].as_str()?.to_owned(),
                status: last["status"].as_str()?.to_owned(),
                message: last["message"].as_str().map(str::to_owned),
            })
        });
        Self {
            never_settles: thread.auto_settle_disabled_at.is_some(),
            side_chat,
            movable: !side_chat
                && lineage.relationship_to_parent.as_deref() != Some("subagent")
                && Handoff::may_start(thread.handoff.as_ref()),
            retitled,
        }
    }
}

/// What the server and this window can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    /// The server has said what it is: pins, settling and snoozing are offered.
    pub loaded: bool,
    pub titles: bool,
    pub auto_settle: bool,
    pub moves: bool,
    pub from_scratch: bool,
    /// The thread's project is the one of threads without a project.
    pub scratch: bool,
    /// The server's address is known, to make a link with.
    pub links: bool,
    /// A side chat can be started: the server has them and the thread is shown.
    pub side_chats: bool,
    /// "Continue on another machine…" is offered, and whether it can be pressed now.
    pub elsewhere: Option<bool>,
}

impl Support {
    /// What the server's configuration says it can; the rest is the caller's.
    #[must_use]
    pub fn read(config: &Value) -> Self {
        let can = |name: &str| config["environment"]["capabilities"][name] == true;
        Self {
            loaded: config.is_object(),
            titles: can("threadTitleRegeneration"),
            auto_settle: can("threadAutoSettleOptOut"),
            moves: can("threadWorkspaceMoves"),
            from_scratch: can("threadProjectFromScratch"),
            ..Self::default()
        }
    }
}

/// An entry of the menu under the title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    NewSideChat,
    NewThread,
    Pin,
    Unpin,
    Settle,
    Unsettle,
    /// Its entry opens the times.
    Snooze,
    Wake,
    Rename,
    Retitle,
    MarkUnread,
    Move,
    ContinueElsewhere,
    TurnIntoProject,
    /// Its entry opens the two ways.
    AutoSettle,
    CopyLink,
    /// Its entry opens what else can be copied.
    CopyOther,
    ProjectSettings,
    Archive,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub item: Item,
    pub enabled: bool,
    /// A line is drawn above it.
    pub separated: bool,
}

/// The words of an entry, as the web app says them in the header's menu.
#[must_use]
pub fn words(item: Item, row: &ThreadRow) -> String {
    let words = match item {
        Item::NewSideChat => "New side chat",
        Item::ContinueElsewhere => "Continue on another machine…",
        Item::NewThread => {
            let branch = row.branch.as_deref().unwrap_or_default();
            return format!("New thread on {branch}");
        }
        Item::Pin => "Pin thread",
        Item::Unpin => "Unpin thread",
        Item::Settle => "Settle thread",
        Item::Unsettle => "Un-settle thread",
        Item::Snooze => "Snooze",
        Item::Wake => "Wake thread",
        Item::Rename => "Rename thread",
        Item::Retitle if row.retitling => "Regenerating…",
        Item::Retitle => "Regenerate title",
        Item::MarkUnread => "Mark unread",
        Item::Move => "Move to project…",
        Item::TurnIntoProject => "Turn into project",
        Item::AutoSettle => "Auto-settle behavior",
        Item::CopyLink => "Copy link",
        Item::CopyOther => "Copy other",
        Item::ProjectSettings => "Project settings",
        Item::Archive => "Archive thread",
        Item::Delete => "Delete",
    };
    words.to_owned()
}

/// "Move to project…" and "Turn into project", where the thread takes them.
#[must_use]
pub fn organize(row: &ThreadRow, support: Support) -> Vec<Entry> {
    // A running turn holds its folder (`isRunning`).
    let entry = |item| Entry {
        item,
        enabled: row.can_archive,
        separated: false,
    };
    let mut all = Vec::new();
    if support.moves && row.menu.movable {
        all.push(entry(Item::Move));
    }
    if support.from_scratch && support.scratch && row.worktree && !row.menu.side_chat {
        all.push(entry(Item::TurnIntoProject));
    }
    all
}

/// The menu under the title, in the web app's order.
#[must_use]
pub fn header(row: &ThreadRow, now: Millis, support: Support) -> Vec<Entry> {
    let entry = |item, enabled, separated| Entry {
        item,
        enabled,
        separated,
    };
    let plain = |item| entry(item, true, false);
    let mut all = Vec::new();
    if support.side_chats {
        all.push(plain(Item::NewSideChat));
    }
    if row.branch.is_some() {
        all.push(plain(Item::NewThread));
    }
    if support.loaded {
        all.push(plain(if row.pinned { Item::Unpin } else { Item::Pin }));
        all.push(plain(if row.settled {
            Item::Unsettle
        } else {
            Item::Settle
        }));
        all.push(if row.section == Section::Snoozed {
            plain(Item::Wake)
        } else {
            entry(Item::Snooze, row.can_snooze(now), false)
        });
    }
    all.push(entry(Item::Rename, true, true));
    if support.titles {
        all.push(entry(Item::Retitle, !row.retitling, false));
    }
    if row.can_mark_unread && row.can_archive {
        all.push(plain(Item::MarkUnread));
    }
    let mut organized = organize(row, support);
    if let Some(enabled) = support.elsewhere {
        let after = organized.iter().take_while(|one| one.item == Item::Move);
        organized.insert(
            after.count(),
            entry(Item::ContinueElsewhere, enabled, false),
        );
    }
    all.extend(organized);
    if support.auto_settle {
        all.push(plain(Item::AutoSettle));
    }
    if support.links {
        all.push(entry(Item::CopyLink, true, true));
    }
    all.push(entry(Item::CopyOther, true, !support.links));
    all.push(plain(Item::ProjectSettings));
    all.push(entry(Item::Archive, row.can_archive, true));
    all.push(plain(Item::Delete));
    // What is done with the tab stands between "New side chat" and the thread's own entries.
    if support.side_chats
        && let Some(second) = all.get_mut(1)
    {
        second.separated = true;
    }
    all
}

#[must_use]
pub fn auto_settle(command: &str, thread: &str, enabled: bool) -> Value {
    json!({
        "type": "thread.auto-settle.set", "commandId": command, "threadId": thread,
        "enabled": enabled,
    })
}

/// The payload of `threads.moveWorkspace`; none for "No project".
#[must_use]
pub fn move_to(thread: &str, project: Option<&str>) -> Value {
    let target = match project {
        Some(project) => json!({"type": "project", "projectId": project}),
        None => json!({"type": "scratch"}),
    };
    json!({"threadId": thread, "target": target})
}

/// The payload of `projects.createFromThread`.
#[must_use]
pub fn from_thread(thread: &str) -> Value {
    json!({"threadId": thread})
}

/// The projects "Move to project" lists (`ThreadWorkspaceDialog`): not the one the thread is in,
/// unless it works in a folder of its own, and not the one of threads without a project.
#[must_use]
pub fn destinations<'a>(
    projects: &'a [Arc<Project>],
    row: &ThreadRow,
    scratch: impl Fn(&Project) -> bool,
    query: &str,
) -> Vec<&'a Arc<Project>> {
    let query = fold(query);
    { projects.iter() }
        .filter(|project| !project.archived && !scratch(project))
        .filter(|project| project.id != row.project_id || row.worktree)
        .filter(|project| {
            query.is_empty()
                || fold(&project.title).contains(&query)
                || fold(&project.workspace_root).contains(&query)
        })
        .collect()
}

/// "No project" is offered beside the list while nothing is searched for and the thread has one.
#[must_use]
pub fn offers_none(query: &str, in_none: bool) -> bool {
    query.trim().is_empty() && !in_none
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;
    use crate::shell::ThreadState;

    fn all() -> Support {
        Support {
            loaded: true,
            titles: true,
            auto_settle: true,
            moves: true,
            from_scratch: true,
            scratch: false,
            links: true,
            side_chats: false,
            elsewhere: None,
        }
    }

    fn said(row: &ThreadRow, support: Support) -> Vec<(String, bool)> {
        header(row, 0, support)
            .iter()
            .map(|entry| (words(entry.item, row), entry.enabled))
            .collect()
    }

    fn row(state: ThreadState) -> ThreadRow {
        let mut row = ThreadRow::sample("t", "Lamp", "Lighthouse", state, 0);
        row.menu.movable = true;
        row
    }

    #[test]
    fn the_menu_under_the_title_is_the_web_apps() {
        let shown: Vec<String> = said(&row(ThreadState::Completed), all())
            .into_iter()
            .map(|(word, _)| word)
            .collect();
        assert_eq!(
            shown,
            [
                "New thread on main",
                "Pin thread",
                "Settle thread",
                "Snooze",
                "Rename thread",
                "Regenerate title",
                "Mark unread",
                "Move to project…",
                "Auto-settle behavior",
                "Copy link",
                "Copy other",
                "Project settings",
                "Archive thread",
                "Delete"
            ]
        );
        // What runs cannot be moved or archived, and is not marked unread.
        let mut running = row(ThreadState::Working);
        running.can_archive = false;
        running.can_mark_unread = false;
        running.branch = None;
        running.retitling = true;
        let shown = said(&running, all());
        assert!(shown.iter().all(|(word, _)| word != "New thread on main"));
        assert!(shown.iter().all(|(word, _)| word != "Mark unread"));
        for disabled in ["Regenerating…", "Move to project…", "Archive thread"] {
            assert!(shown.contains(&(disabled.to_owned(), false)), "{disabled}");
        }
        // What the server cannot do is left out.
        let old = Support {
            loaded: true,
            ..Support::default()
        };
        let shown: Vec<String> = said(&row(ThreadState::Idle), old)
            .into_iter()
            .map(|(word, _)| word)
            .collect();
        assert_eq!(
            shown,
            [
                "New thread on main",
                "Pin thread",
                "Settle thread",
                "Snooze",
                "Rename thread",
                "Copy other",
                "Project settings",
                "Archive thread",
                "Delete"
            ]
        );
    }

    #[test]
    fn a_side_chat_leads_and_another_machine_follows_the_move() {
        let support = Support {
            side_chats: true,
            elsewhere: Some(false),
            scratch: true,
            ..all()
        };
        let mut row = row(ThreadState::Idle);
        row.worktree = true;
        let entries = header(&row, 0, support);
        assert_eq!(entries[0].item, Item::NewSideChat);
        assert!(entries[1].separated);
        let shown = said(&row, support);
        let at = |word: &str| shown.iter().position(|(one, _)| one == word).expect(word);
        assert_eq!(
            at("Continue on another machine…"),
            at("Move to project…") + 1
        );
        assert_eq!(at("Turn into project"), at("Move to project…") + 2);
        assert!(!shown[at("Continue on another machine…")].1);
    }

    #[test]
    fn a_thread_without_a_project_can_be_made_one() {
        let mut row = row(ThreadState::Idle);
        let scratch = Support {
            scratch: true,
            ..all()
        };
        assert_eq!(organize(&row, scratch).len(), 1);
        row.worktree = true;
        let items: Vec<Item> = organize(&row, scratch)
            .iter()
            .map(|entry| entry.item)
            .collect();
        assert_eq!(items, [Item::Move, Item::TurnIntoProject]);
        row.menu.movable = false;
        row.menu.side_chat = true;
        assert!(organize(&row, scratch).is_empty());
    }

    #[test]
    fn what_the_server_says_of_a_thread_is_read() {
        let thread = |value: Value| -> Thread { serde_json::from_value(value).expect("a thread") };
        let plain = Facts::of(&thread(json!({})));
        assert!(plain.movable && !plain.never_settles && plain.retitled.is_none());
        let facts = Facts::of(&thread(json!({
            "autoSettleDisabledAt": "2026-12-22T10:00:00.000Z",
            "handoff": {"state": "departing"},
            "lastTitleRegeneration": {
                "requestId": "c", "status": "failed", "completedAt": "2026-12-22T10:00:00.000Z",
            },
        })));
        assert!(facts.never_settles && !facts.movable);
        let title = facts.retitled.expect("an outcome").said();
        assert_eq!(title, Title::Failed("Title generation failed.".to_owned()));
        // A move that failed leaves the thread movable; a subagent and a side chat never are.
        let failed = json!({"handoff": {"state": "failed"}});
        assert!(Facts::of(&thread(failed)).movable);
        let side = json!({"lineage": {"sideChat": true}});
        assert!(!Facts::of(&thread(side)).movable);
    }

    #[test]
    fn the_projects_to_move_to_are_the_others() {
        let project = |id: &str, title: &str| {
            let value = json!({"id": id, "title": title, "workspaceRoot": format!("/w/{id}")});
            Arc::new(serde_json::from_value::<Project>(value).expect("a project"))
        };
        let projects = [
            project("p", "Lighthouse"),
            project("q", "Quay"),
            project("s", "No project"),
        ];
        let mut row = row(ThreadState::Idle);
        let ids = |row: &ThreadRow, query: &str| -> Vec<String> {
            destinations(&projects, row, |one| one.id == "s", query)
                .iter()
                .map(|one| one.id.clone())
                .collect()
        };
        assert_eq!(ids(&row, ""), ["q"]);
        // One that works in a worktree can go back to its project's folder.
        row.worktree = true;
        assert_eq!(ids(&row, ""), ["p", "q"]);
        assert_eq!(ids(&row, " QUAY "), ["q"]);
        assert_eq!(ids(&row, "/w/p"), ["p"]);
        assert!(ids(&row, "nowhere").is_empty());
        assert!(offers_none("", false));
        assert!(!offers_none("q", false) && !offers_none("", true));
    }

    #[test]
    fn the_contract_reads_the_commands() {
        for sent in [
            auto_settle("command:1", "thread:1", false),
            auto_settle("command:2", "thread:1", true),
        ] {
            serde_json::from_value::<Command>(sent.clone())
                .unwrap_or_else(|error| panic!("{sent}: {error}"));
        }
        assert_eq!(move_to("t", None)["target"], json!({"type": "scratch"}));
        let project = json!({"type": "project", "projectId": "q"});
        assert_eq!(move_to("t", Some("q"))["target"], project);
    }
}

//! The rest of a thread's menu: the menu of a thread's tab and title (`useThreadActionMenu`,
//! `buildThreadActionMenuItems`), and what it adds to the menu of a row ("Move to project…",
//! "Turn into project"). Which entries stand there, in what order and when; the commands they send.
//!
//! Left out, as this app has no such thing yet: popping the thread out into a window of its own.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::find::fold;
use crate::handoff::Handoff;
use crate::own_words;
use crate::shell::{Section, ThreadRow};
use crate::shortcuts::Rule;
use crate::shortcuts::page::{menu_keys, parse_keys, shown};
use crate::threads::actions::RowAction;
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
    /// It can go on in another folder: its project need not change for that.
    pub refolds: bool,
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
                message: last["message"]
                    .as_str()
                    .map(|text| own_words::said(text).into_owned()),
            })
        });
        let refolds = lineage.relationship_to_parent.as_deref() != Some("subagent")
            && Handoff::may_start(thread.handoff.as_ref());
        Self {
            never_settles: thread.auto_settle_disabled_at.is_some(),
            side_chat,
            movable: !side_chat && refolds,
            refolds,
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
    /// The thread is shown and the server finds in threads.
    pub find: bool,
    /// The server has groups on.
    pub groups: bool,
    /// This session may make a guest's link ([`crate::guest_share::offered`]).
    pub guests: bool,
    /// The server says that this session may not change threads.
    pub read_only: bool,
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
    Find,
    NewThread,
    Pin,
    Unpin,
    Settle,
    Unsettle,
    /// Its entry opens the times.
    Snooze,
    Wake,
    /// "Add to group" or "Move to group"; with groups to join its entry lists them.
    Group,
    Ungroup,
    Rename,
    Retitle,
    MarkUnread,
    ShareWithGuest,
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
        Item::Find => "Find in thread",
        Item::Group if row.group.is_some() => "Move to group…",
        Item::Group => "Add to group…",
        Item::Ungroup => "Remove from group",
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
        Item::ShareWithGuest => "Share with guest…",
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

/// Why the entries that change something cannot be pressed (`ORCHESTRATION_OPERATE_DENIED_MESSAGE`).
pub const DENIED: &str = "This connection cannot change threads or projects.";

/// Whether an entry changes something, which takes the operate scope
/// (`threadActionRequiresOperate`). "New side chat" is the header's own entry, which the web app
/// leaves as it is.
#[must_use]
pub fn requires_operate(item: Item) -> bool {
    !matches!(
        item,
        Item::NewSideChat
            | Item::Find
            | Item::NewThread
            | Item::MarkUnread
            | Item::ShareWithGuest
            | Item::CopyLink
            | Item::CopyOther
            | Item::ProjectSettings
    )
}

/// The same for an entry of the menu of a row.
#[must_use]
pub fn row_requires_operate(action: RowAction) -> bool {
    !matches!(
        action,
        RowAction::MarkUnread | RowAction::CopyLink | RowAction::CopyOther
    )
}

fn lock(entries: &mut [Entry], support: Support) {
    for entry in entries {
        entry.enabled &= !(support.read_only && requires_operate(entry.item));
    }
}

/// The keys beside an entry of the open thread's menu (`THREAD_ACTION_SHORTCUTS`): the user's own,
/// as the menu bar shows them.
#[must_use]
pub fn keys(item: Item, rules: &[Rule], mac: bool) -> Option<String> {
    let (command, usual) = match item {
        Item::Pin | Item::Unpin => ("thread.pin", "mod+shift+p"),
        Item::Settle | Item::Unsettle => ("thread.settle", "mod+shift+s"),
        Item::Retitle => ("thread.regenerateTitle", ""),
        _ => return None,
    };
    let keys = parse_keys(&menu_keys(rules, command, usual, mac)?)?;
    Some(shown(&keys, mac))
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
    lock(&mut all, support);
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
    if support.find {
        all.push(plain(Item::Find));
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
    if support.groups {
        all.push(plain(Item::Group));
        if row.group.is_some() {
            all.push(plain(Item::Ungroup));
        }
    }
    all.push(entry(Item::Rename, true, true));
    if support.titles {
        all.push(entry(Item::Retitle, !row.retitling, false));
    }
    if row.can_mark_unread && row.can_archive {
        all.push(plain(Item::MarkUnread));
    }
    if support.guests {
        all.push(plain(Item::ShareWithGuest));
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
    lock(&mut all, support);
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

/// The payload of `threads.moveWorkspace` for a folder: that of the thread's project with
/// `project`, else a folder of the thread's own.
#[must_use]
pub fn move_to_folder(thread: &str, project: bool, path: &str) -> Value {
    let kind = if project {
        "project-directory"
    } else {
        "directory"
    };
    json!({"threadId": thread, "target": {"type": kind, "path": path}})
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
            find: false,
            groups: false,
            guests: false,
            read_only: false,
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
    fn find_leads_and_the_groups_follow_the_snooze() {
        let support = Support {
            find: true,
            groups: true,
            ..all()
        };
        let mut row = row(ThreadState::Completed);
        let shown = said(&row, support);
        let words: Vec<&str> = shown.iter().map(|(word, _)| word.as_str()).collect();
        assert_eq!(words[..2], ["Find in thread", "New thread on main"]);
        assert_eq!(words[4..7], ["Snooze", "Add to group…", "Rename thread"]);
        row.group = Some(Arc::new(crate::thread_groups::Member::sample("g", "Quay")));
        let shown = said(&row, support);
        let words: Vec<&str> = shown.iter().map(|(word, _)| word.as_str()).collect();
        assert_eq!(words[5..7], ["Move to group…", "Remove from group"]);
    }

    #[test]
    fn the_guest_stands_between_the_unread_mark_and_the_move() {
        let support = Support {
            guests: true,
            // Sharing changes nothing in the thread: who may make the link was asked before.
            read_only: true,
            ..all()
        };
        let shown = said(&row(ThreadState::Completed), support);
        let at = |word: &str| shown.iter().position(|(one, _)| one == word).expect(word);
        assert_eq!(at("Share with guest…"), at("Mark unread") + 1);
        assert_eq!(at("Move to project…"), at("Mark unread") + 2);
        assert!(shown[at("Share with guest…")].1);
        let shown = said(&row(ThreadState::Completed), all());
        assert!(shown.iter().all(|(word, _)| word != "Share with guest…"));
    }

    #[test]
    fn a_session_that_only_reads_keeps_what_changes_nothing() {
        let support = Support {
            find: true,
            groups: true,
            read_only: true,
            ..all()
        };
        let enabled: Vec<String> = said(&row(ThreadState::Completed), support)
            .into_iter()
            .filter(|(_, enabled)| *enabled)
            .map(|(word, _)| word)
            .collect();
        assert_eq!(
            enabled,
            [
                "Find in thread",
                "New thread on main",
                "Mark unread",
                "Copy link",
                "Copy other",
                "Project settings"
            ]
        );
        let organized = organize(&row(ThreadState::Idle), support);
        assert!(organized.iter().all(|entry| !entry.enabled));
    }

    #[test]
    fn the_keys_beside_the_entries_are_the_users() {
        let rules = crate::shortcuts::rules(&Value::Null);
        assert_eq!(keys(Item::Pin, &rules, true).as_deref(), Some("⇧⌘P"));
        let unsettle = keys(Item::Unsettle, &rules, false);
        assert_eq!(unsettle.as_deref(), Some("Ctrl+Shift+S"));
        // No key asks for a title until the user gives it one.
        assert_eq!(keys(Item::Retitle, &rules, false), None);
        assert_eq!(keys(Item::Rename, &rules, false), None);
        let own = json!([{"command": "thread.regenerateTitle", "shortcut": {
            "key": "g", "metaKey": false, "ctrlKey": false, "shiftKey": false,
            "altKey": true, "modKey": true,
        }}]);
        let rules = crate::shortcuts::rules(&own);
        let retitle = keys(Item::Retitle, &rules, false);
        assert_eq!(retitle.as_deref(), Some("Ctrl+Alt+G"));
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

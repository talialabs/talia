//! The card's "Lineage": the thread's relatives, merging a fork back, and disconnecting the agent's
//! session (`ThreadRelationshipsControl`).

use crate::app::notices::Notice;
use std::collections::HashMap;

use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::catalog;
use talia_native_client::connection::State as Connection;
use talia_native_client::forks::lineage::{self, Kin, Relation, Relative};
use talia_native_client::thread::agent::Remote;
use talia_native_client::thread::panel::Elsewhere;
use talia_native_client::time::Millis;
use talia_native_client::wire::{ModelSelection, Thread};

use rune::Tx;

use crate::agent_sign::{self, Account, Kept};
use crate::app::{App, Main};

mod agents;

pub use agents::{Agent, Agents, Card, Group};

/// How many relatives the card shows at first, and how many more for each press.
const FIRST: usize = 5;
const PAGE: usize = 12;

#[derive(Default)]
pub struct State {
    /// The section is folded away.
    folded: bool,
    /// Of which thread more than the first are shown, and how many.
    more: Option<(String, usize)>,
    /// What is under way, and for which thread.
    busy: Option<(String, Busy)>,
    /// The thread whose menu of "Lineage actions" is up, and since when.
    actions: Option<(String, Millis)>,
    /// The relatives the list does not have, by id.
    named: HashMap<String, Named>,
    /// The archived threads, as last asked for: the list has them not, and an archived fork is
    /// still a fork, an archived subagent still one of its thread's.
    archived: Vec<Archived>,
    /// On which connection, and after how many threads had left the list, it was last asked for.
    archive_asked: Option<(u64, u64)>,
    /// Of which thread "Previous agents" is open.
    previous_open: Option<String>,
    /// As [`State::more`], for the agents at work and the earlier ones.
    more_active: Option<(String, usize)>,
    more_previous: Option<(String, usize)>,
    /// The thread of the subagent that is being stopped.
    stopping: Option<String>,
    /// A thread of this server that was pressed as a parent on another, and is not listed.
    sought: Option<Sought>,
}

struct Sought {
    /// The server and the thread the user pressed it on.
    from: (String, Option<String>),
    thread: String,
    found: Option<Found>,
}

/// What its machine said of it.
#[derive(Clone, Copy)]
enum Found {
    There,
    Gone,
    Unread,
}

/// What the card shows of an archived thread.
pub(super) struct Archived {
    pub id: String,
    pub kin: Kin,
    pub title: String,
    pub selection: ModelSelection,
    pub project: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Merge,
    Disconnect,
}

/// What the server said of a thread the list does not have.
enum Named {
    Asked,
    Title(String),
    /// Deleted, or never there.
    Gone,
    Failed,
}

/// One relative, as the card shows it.
pub struct Line {
    pub thread: String,
    pub title: String,
    pub relation: Relation,
    pub status: &'static str,
    /// The program that runs the agent, its model and the effort that is set; of a listed thread.
    pub agent: Option<(String, String, Option<String>)>,
    /// Which account that is, where the logo alone does not say.
    pub account: Option<Kept>,
}

/// The thread on a linked machine whose agent delegated this one.
pub struct Parent {
    pub machine: String,
    pub thread: String,
    pub title: String,
    /// The machine's name, where one is known.
    pub on: Option<String>,
    /// This app has the machine, so that the thread can be opened there.
    pub paired: bool,
}

/// The button that merges this fork back.
pub struct Merge {
    /// The thread it goes into, and its title where one is known.
    pub into: String,
    pub title: Option<String>,
    /// There is a finished run to merge.
    pub ready: bool,
    pub busy: bool,
}

pub struct Section {
    /// Before the relatives of this machine.
    pub parent: Option<Parent>,
    pub lines: Vec<Line>,
    /// How many of them are shown.
    pub shown: usize,
    pub folded: bool,
    pub merge: Option<Merge>,
    /// "Lineage actions" is there, and whether its menu is up and whether it is busy.
    pub actions: Option<(bool, bool)>,
    /// The thread's subagents.
    pub agents: Agents,
    /// The button to their panel is there, and whether that is open.
    pub panel: Option<bool>,
}

impl Main {
    /// The relatives of the open thread, before their titles are looked at.
    fn relatives(&self) -> Vec<Relative> {
        let Some(thread) = self.thread() else {
            return Vec::new();
        };
        // Those of the archive that the list does not have, as the web app puts both together.
        let archived = self.forks.lineage.archived.iter();
        let archived = archived.filter(|one| self.view.shell.thread(&one.id).is_none());
        let threads: Vec<(&str, &Kin)> = { self.view.shell.threads.iter() }
            .map(|row| (row.id.as_str(), &row.kin))
            .chain(archived.map(|one| (one.id.as_str(), &one.kin)))
            .collect();
        lineage::relatives(&thread.id, &threads, &thread.origins.transfers)
    }

    /// The thread on this machine whose subagent this one is, and its title
    /// (`parentSubagentThreadRef`).
    pub(crate) fn parent_agent(&self) -> Option<(String, String)> {
        let kin = &self.thread_row()?.kin;
        let parent = kin.parent.clone().filter(|_| kin.agent)?;
        let row = self.view.shell.thread(&parent);
        let title = row.map_or_else(|| "Parent thread".to_owned(), |row| row.title.clone());
        Some((parent, title))
    }

    /// The thread that delegated this one, as it was called then.
    fn delegator(&self) -> Option<Parent> {
        let from = self.thread_row()?.kin.delegator.as_ref()?;
        Some(Parent {
            machine: from.environment_id.clone(),
            thread: from.thread_id.clone(),
            title: from.title.clone(),
            on: from.label.clone(),
            paired: false,
        })
    }

    /// The card's "Lineage", which a thread with no relatives does not have.
    #[must_use]
    pub fn lineage(&self) -> Option<Section> {
        self.lineage_with(&|_| None)
    }

    /// `elsewhere`: what a paired machine says of the thread a task was sent to.
    fn lineage_with(&self, elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>) -> Option<Section> {
        let thread = self.thread()?;
        let state = &self.forks.lineage;
        let relatives = self.relatives();
        let lines: Vec<Line> = relatives
            .into_iter()
            .filter_map(|relative| self.line(relative))
            .collect();
        let agents = self.lineage_agents(elsewhere);
        let own = self.thread_row().map(|row| &row.kin);
        let parent = self.delegator();
        if parent.is_none() && lines.is_empty() && agents.is_empty() {
            return None;
        }
        let busy = { state.busy.as_ref() }
            .filter(|(of, _)| *of == thread.id)
            .map(|(_, busy)| *busy);
        let merge = own.and_then(lineage::merge_target).and_then(|into| {
            let line = lines.iter().find(|line| line.thread == into)?;
            let listed = self.view.shell.thread(into);
            Some(Merge {
                into: line.thread.clone(),
                title: listed.map(|row| row.title.clone()),
                ready: thread.origins.merge_run.is_some(),
                busy: busy == Some(Busy::Merge),
            })
        });
        let talking_to = own.and_then(|kin| kin.provider_thread.as_deref());
        let disconnects = thread.origins.sessions.can_detach(&thread.id, talking_to);
        let more = { state.more.as_ref() }
            .filter(|(of, _)| *of == thread.id)
            .map_or(FIRST, |(_, shown)| *shown);
        Some(Section {
            parent,
            panel: self.lineage_panel(),
            agents,
            shown: more.min(lines.len()),
            lines,
            folded: state.folded,
            merge,
            actions: disconnects.then(|| {
                let open = self.lineage_menu_of() == Some(&thread.id) && busy.is_none();
                (open, busy.is_some())
            }),
        })
    }

    /// None for a relative that is gone, or a transfer's before the server has said it is there.
    fn line(&self, relative: Relative) -> Option<Line> {
        let row = self.view.shell.thread(&relative.thread);
        let title = match (row, self.forks.lineage.named.get(&relative.thread)) {
            (Some(row), _) => row.title.clone(),
            (None, Some(Named::Title(title))) => title.clone(),
            (None, Some(Named::Gone)) => return None,
            (None, Some(Named::Failed)) => relative.thread.clone(),
            (None, Some(Named::Asked) | None) if relative.relation == Relation::Transfer => {
                return None;
            }
            (None, _) => relative.thread.clone(),
        };
        let agent = row.map(|row| {
            let known = self.view.catalog.model(&row.selection);
            let model = known.map_or_else(|| row.model.clone(), |model| model.short.clone());
            let effort = self.set_effort(&row.selection);
            let driver = agent_sign::driver(self, &row.provider);
            (driver.to_owned(), model, effort)
        });
        let title = match relative.relation {
            Relation::ParentAgent => lineage::agent_title(&title),
            _ => title,
        };
        let account = row.and_then(|row| {
            let account = agent_sign::plain(&self.catalog().list, &row.provider);
            account.map(Account::keep)
        });
        Some(Line {
            account,
            status: lineage::status_label(&relative.status),
            thread: relative.thread,
            title,
            relation: relative.relation,
            agent,
        })
    }

    /// The effort that a selection sets, by name. Only one that was set is named.
    fn set_effort(&self, selection: &ModelSelection) -> Option<String> {
        let model = self.view.catalog.model(selection)?;
        let effort = { model.traits.iter() }
            .find(|one| matches!(one.id.as_str(), "reasoningEffort" | "effort" | "reasoning"))?;
        let set = { selection.options.iter() }.any(|option| option.id == effort.id);
        catalog::chosen(selection, effort)
            .filter(|_| set)
            .map(|choice| choice.label.clone())
    }

    /// The titles that could not be read are asked for again.
    pub(in crate::app) fn forget_unread_names(&mut self) {
        let named = &mut self.forks.lineage.named;
        named.retain(|_, named| !matches!(named, Named::Failed));
    }

    /// Asks for the titles of the relatives that the list does not have, and for the archive where
    /// a relative or a subagent is not in the list.
    pub(crate) fn name_relatives(&mut self) {
        let gone: Vec<String> = (self.relatives().into_iter())
            .map(|relative| relative.thread)
            .filter(|id| self.view.shell.thread(id).is_none())
            .collect();
        // A subagent at rest may only be left out of the list until the family of this thread has
        // been read.
        let shell = &self.view.shell;
        let family_read =
            { self.thread() }.is_some_and(|thread| shell.settled.contains(&thread.id));
        let children: Vec<(String, bool)> = (self.thread().into_iter())
            .flat_map(|thread| thread.subagents.iter())
            .filter_map(|record| {
                let child = record.child_thread_id.as_ref()?;
                let here = self.view.shell.thread(child).is_some();
                let titled = record.title.is_some();
                (!here && (family_read || !self.may_be_left_out(child)))
                    .then(|| (child.clone(), titled))
            })
            .collect();
        let state = &self.forks.lineage;
        let unread = |id: &str| !state.archived.iter().any(|one| one.id == id);
        let missing = (gone.iter().chain(children.iter().map(|(id, _)| id))).any(|id| unread(id));
        let asking = (self.handoff.connections, self.view.shell.removals);
        let untitled = children
            .iter()
            .filter(|(_, titled)| !titled)
            .map(|(id, _)| id);
        let unknown: Vec<String> = (gone.iter().chain(untitled))
            .filter(|id| !state.named.contains_key(*id))
            .cloned()
            .collect();
        if missing && state.archive_asked != Some(asking) {
            self.forks.lineage.archive_asked = Some(asking);
            self.read_archive();
        }
        if unknown.is_empty() {
            return;
        }
        for id in &unknown {
            self.forks.lineage.named.insert(id.clone(), Named::Asked);
        }
        let payload = json!({"threadIds": unknown});
        let call = Call::read("orchestration.getThreadTitles", payload);
        self.call(call, move |main, answer| {
            for id in unknown {
                let named = match &answer {
                    Ok(titles) => titles[&id]
                        .as_str()
                        .map_or(Named::Gone, |title| Named::Title(title.to_owned())),
                    Err(_) => Named::Failed,
                };
                main.forks.lineage.named.insert(id, named);
            }
        });
    }

    /// Asks what the archived threads are to others (`useArchivedThreadSnapshots`).
    fn read_archive(&mut self) {
        let call = Call::read("orchestration.getArchivedShellSnapshot", json!({}));
        self.call(call, |main, answer| {
            let Ok(answer) = answer else { return };
            let threads = answer["threads"].as_array();
            let read = (threads.into_iter().flatten())
                .filter_map(|thread| serde_json::from_value::<Thread>(thread.clone()).ok())
                .map(|thread| Archived {
                    id: thread.id.clone(),
                    kin: Kin::of(&thread),
                    title: thread.title,
                    selection: thread.model_selection,
                    project: thread.project_id,
                    branch: thread.branch,
                    worktree: thread.worktree_path,
                });
            main.forks.lineage.archived = read.collect();
        });
    }

    pub fn fold_lineage(&mut self) {
        self.forks.lineage.folded = !self.forks.lineage.folded;
    }

    /// "Show more", or "Show less" when all are there.
    pub fn more_lineage(&mut self) {
        let Some(section) = self.lineage() else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.forks.lineage.more =
            (section.shown < section.lines.len()).then(|| (thread, section.shown + PAGE));
    }

    /// "⋯": puts the menu up, at `now`, or takes it down.
    pub fn lineage_actions(&mut self, now: Millis) {
        let thread = self.thread_id().map(str::to_owned);
        let up = self.lineage_menu_of() == thread.as_deref();
        self.forks.lineage.actions = thread.filter(|_| !up).map(|thread| (thread, now));
    }

    fn lineage_menu_of(&self) -> Option<&str> {
        let actions = self.forks.lineage.actions.as_ref();
        actions.map(|(thread, _)| thread.as_str())
    }

    /// Since when the menu of "Lineage actions" is up.
    #[must_use]
    pub fn lineage_menu_since(&self) -> Option<Millis> {
        self.forks.lineage.actions.as_ref().map(|(_, since)| *since)
    }

    pub fn close_lineage_actions(&mut self) {
        self.forks.lineage.actions = None;
    }

    /// Whether the menu of "Lineage actions" is up for the open thread.
    #[must_use]
    pub fn lineage_menu_up(&self) -> bool {
        // Asked first: the section is much to put together.
        let asked = self.forks.lineage.actions.is_some();
        let actions = || self.lineage().and_then(|section| section.actions);
        asked && actions().is_some_and(|(open, _)| open)
    }

    /// "Merge back": hands what the fork did to the thread it came from, and goes there.
    pub fn merge_back(&mut self) {
        if self.forks.lineage.busy.is_some() {
            return;
        }
        let found = self.thread().and_then(|thread| {
            let target = lineage::merge_target(&self.thread_row()?.kin)?;
            let run = thread.origins.merge_run.clone()?;
            Some((thread.id.clone(), target.to_owned(), run))
        });
        let Some((source, target, run)) = found else {
            return;
        };
        let command = self.new_id("command");
        let payload = lineage::merge_back(&command, &source, &target, &run);
        self.forks.lineage.busy = Some((source, Busy::Merge));
        self.call(Call::command(payload), move |main, answer| {
            main.forks.lineage.busy = None;
            match answer {
                Ok(_) => main.open_thread(&target),
                Err(_) => {
                    main.notify(Notice::error("Could not merge back"));
                }
            }
        });
    }

    /// "Disconnect agent session": every session of the thread is let go, one after another.
    pub fn disconnect_session(&mut self) {
        if self.forks.lineage.busy.is_some() {
            return;
        }
        let Some(thread) = self.thread() else {
            return;
        };
        let sessions: Vec<String> = (thread.origins.sessions.sessions.iter())
            .map(|(id, _)| id.clone())
            .collect();
        let thread = thread.id.clone();
        let command = self.new_id("command");
        self.forks.lineage.actions = None;
        self.forks.lineage.busy = Some((thread.clone(), Busy::Disconnect));
        self.detach_sessions(command, thread, sessions);
    }

    fn detach_sessions(&mut self, command: String, thread: String, mut sessions: Vec<String>) {
        if sessions.is_empty() {
            self.forks.lineage.busy = None;
            return;
        }
        let session = sessions.remove(0);
        let payload: Value = lineage::detach(&command, &thread, &session);
        self.call(Call::command(payload), move |main, answer| match answer {
            Ok(_) => main.detach_sessions(command, thread, sessions),
            Err(_) => {
                main.forks.lineage.busy = None;
                main.notify(Notice::error("Could not disconnect agent session"));
            }
        });
    }
}

impl App {
    /// `main`'s card's "Lineage", with what paired machines say of the threads on them.
    #[must_use]
    pub fn lineage(&self, main: &Main) -> Option<Section> {
        let mut section = main.lineage_with(&|remote| self.thread_elsewhere(remote))?;
        section.parent = self.delegator(main);
        Some(section)
    }

    /// The thread on another machine whose agent delegated `main`'s, with the title it has now
    /// where that is known.
    #[must_use]
    pub fn delegator(&self, main: &Main) -> Option<Parent> {
        let mut parent = main.delegator()?;
        let there = self.server_screen(&parent.machine);
        let known = { self.machines.known.iter() }.find(|one| one.environment_id == parent.machine);
        parent.paired = there.is_some() || known.is_some();
        if let Some(known) = known {
            parent.on = Some(known.label.clone());
        }
        let row = there.and_then(|there| there.view.shell.thread(&parent.thread));
        if let Some(row) = row {
            parent.title.clone_from(&row.title);
        }
        Some(parent)
    }

    /// Goes to the parent on a paired machine, which may have been deleted there since it
    /// delegated: one that the list does not have is asked for first (`DelegatedFromRow`).
    pub(crate) fn open_delegator(&mut self, tx: &mut Tx, machine: &str, thread: &str) {
        let there = self.server_screen(machine);
        let there =
            there.filter(|there| matches!(there.view.connection, Connection::Connected { .. }));
        let Some(there) = there else {
            self.parent_unread();
            return;
        };
        if there.view.shell.thread(thread).is_some() {
            self.open_there(machine, tx, |main| main.open_thread(thread));
            return;
        }
        let open = self.main().and_then(Main::thread_id).map(str::to_owned);
        let from = (self.shown_server().to_owned(), open);
        let Some(there) = self.server_mut(machine) else {
            return;
        };
        let thread = thread.to_owned();
        there.forks.lineage.sought = Some(Sought {
            from,
            thread: thread.clone(),
            found: None,
        });
        let call = Call::read(
            "orchestration.getThreadTitles",
            json!({"threadIds": [thread]}),
        );
        there.call(call, move |there, answer| {
            let sought = there.forks.lineage.sought.as_mut();
            let Some(sought) = sought.filter(|sought| sought.thread == thread) else {
                return;
            };
            sought.found = Some(match answer {
                Ok(titles) if titles[&thread].is_string() => Found::There,
                Ok(_) => Found::Gone,
                Err(_) => Found::Unread,
            });
        });
    }

    fn parent_unread(&mut self) {
        if let Some(main) = self.main_mut() {
            main.notify(Notice::error("Could not open the parent thread"));
        }
    }

    /// Acts on what a machine said of a parent that was asked for, unless the user has gone on
    /// meanwhile. True when it did.
    pub(crate) fn relay_sought(&mut self, tx: &mut Tx) -> bool {
        let mut answered = false;
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            let sought = &mut main.forks.lineage.sought;
            let Some(Sought {
                from,
                thread,
                found: Some(found),
            }) = sought.take_if(|sought| sought.found.is_some())
            else {
                continue;
            };
            let open = self.main().and_then(Main::thread_id);
            if from.0 != self.shown_server() || from.1.as_deref() != open {
                continue;
            }
            answered = true;
            match found {
                Found::There => {
                    self.open_there(&server, tx, |main| main.open_thread(&thread));
                }
                Found::Gone => {
                    if let Some(main) = self.main_mut() {
                        main.notify(Notice::info("The parent thread was deleted"));
                    }
                }
                Found::Unread => self.parent_unread(),
            }
        }
        answered
    }
}

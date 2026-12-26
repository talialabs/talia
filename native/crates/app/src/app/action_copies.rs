//! The actions of a project that several machines have (`useProjectScriptSettings.ts`). An action is
//! a command that runs on the machine it is saved on, so where a change goes is said before
//! it is made, and it goes nowhere else. From the project's page a new action goes to every
//! machine that is there, and a change of one where all have the same list; else it stays on the
//! machine of the page, as do the form at a thread and the way back to the actions of all projects.

mod same;

use serde_json::Value;
use talia_native_client::everywhere::Change;
use talia_native_client::places::actions;

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};
use crate::preferences_view::listed;

pub(crate) const KEY: &str = "defaultProjectScripts";
const NOT_READY: &str = "It is not connected, or its settings have not arrived yet.";
const CHANGED: &str = "The actions there were changed just now. Open the project again.";
const CHANGED_HERE: &str =
    "The list they were to get was changed just now, or its machine is not connected.";
const GONE: &str = "The project is no longer there.";

/// A change of the list, as every machine makes it in its own.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ActionChange {
    Add(Value),
    Edit {
        before: Value,
        after: Value,
    },
    Remove(Value),
    /// The whole list, in place of the one that was shown to the person.
    Replace {
        /// The project on the machine whose list it is.
        from: String,
        before: Vec<Value>,
        after: Vec<Value>,
    },
}

impl ActionChange {
    fn subject(&self) -> &'static str {
        match self {
            ActionChange::Replace { .. } => "Actions",
            _ => "Action",
        }
    }
}

/// The project on another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct There {
    pub(crate) server: String,
    project: String,
    pub(crate) machine: String,
    /// Its actions.
    pub(crate) list: Vec<Value>,
    /// It cannot be told now.
    away: bool,
    /// It has the same actions.
    same: bool,
    /// It was sent this machine's list, and its answer is not known.
    given: bool,
    /// Its list is known to be the one its server has.
    known: bool,
}

impl There {
    pub(crate) fn is(&self, other: &Self) -> bool {
        self.server == other.server && self.project == other.project
    }

    /// It is there, with other actions, and nothing was done about that.
    fn differs(&self) -> bool {
        !self.away && !self.same && !self.given
    }

    fn can_be_given(&self) -> bool {
        self.differs() && self.known
    }
}

/// What a server's screen knows of the other machines of the project whose page is open.
#[derive(Default)]
pub(crate) struct State {
    /// What this machine is called; empty while no other is known.
    machine: String,
    project: String,
    others: Vec<There>,
    /// The actions that the others have anywhere: a new one must not take an id of theirs.
    pub(crate) taken: Vec<Value>,
    outbox: Vec<(There, ActionChange)>,
    /// Whether to replace the others' lists with this machine's.
    question: Option<same::Question>,
}

impl App {
    /// Sends the changes of the actions to the machines they were said to go to, and looks where
    /// the next ones would go. For every `poll`.
    pub(crate) fn tend_action_copies(&mut self) -> bool {
        let mut changed = false;
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            for (copy, change) in std::mem::take(&mut main.action_copies.outbox) {
                changed = true;
                let holds = self.server_screen(&server);
                let holds = holds.is_some_and(|main| main.still_gives(&change));
                let title = format!("{} not saved on {}", change.subject(), copy.machine);
                let why = if holds { NOT_READY } else { CHANGED_HERE };
                if let Some(there) = self.server_mut(&copy.server).filter(|_| holds) {
                    there.take_action(&copy.project, change);
                } else if let Some(main) = self.main_mut() {
                    main.notify(Notice::error(title).text(why));
                }
            }
            changed |= self.look_at_actions(&server);
            changed |= self.look_at_question(&server);
        }
        changed
    }

    fn look_at_actions(&mut self, server: &str) -> bool {
        let Some(main) = self.server_screen(server) else {
            return false;
        };
        let machine = if self.several_servers() {
            self.machine_name(server, main)
        } else {
            String::new()
        };
        let open = main.project_page().map(|(_, project)| project.id.clone());
        let open = open.filter(|_| main.settings_page() == Some(Page::Projects));
        let project = open.unwrap_or_default();
        // Between the answers of two machines they differ for a moment.
        if main.places.saving_actions {
            return false;
        }
        let mut others = Vec::new();
        let mut taken = Vec::new();
        if !project.is_empty() {
            let mine = main.actions_written(&project);
            for one in self.copies_of(server, &project) {
                let Some(there) = self.server_screen(&one.server) else {
                    continue;
                };
                if there.everywhere.saving > 0 {
                    return false;
                }
                if one.server == server {
                    continue;
                }
                taken.extend(actions::everywhere(&there.held_settings()));
                let theirs = there.actions_written(&one.project);
                taken.extend(theirs.iter().flatten().cloned());
                others.push(There {
                    away: !there.takes_settings(),
                    same: theirs == mine,
                    given: false,
                    known: there.knows_actions(),
                    server: one.server,
                    project: one.project,
                    machine: one.machine,
                    list: theirs.unwrap_or_default(),
                });
            }
        }
        let Some(main) = self.server_mut(server) else {
            return false;
        };
        let state = &mut main.action_copies;
        let changed =
            state.machine != machine || state.project != project || state.others != others;
        state.machine = machine;
        state.project = project;
        state.others = others;
        state.taken = taken;
        // One that was named as left out stays so, as a person may have read it.
        let adding = main.actions_reach(true, true);
        let editing = main.actions_reach(true, false);
        main.keep_told_of_import(&adding);
        if let Some(form) = main.action_form.as_mut().filter(|form| form.on_page) {
            let reach = if form.editing.is_none() {
                &adding
            } else {
                &editing
            };
            form.keep_told(reach);
        }
        changed
    }
}

impl Main {
    /// The saved list of a project, with what is on its way to the server.
    fn actions_written(&self, project: &str) -> Option<Vec<Value>> {
        let own = self.project(project)?.scripts;
        Some(actions::written(&self.held_settings(), project, &own))
    }

    /// The other machines of the project of the open page.
    fn action_others(&self) -> &[There] {
        let state = &self.action_copies;
        let shown = self.project_page().map(|(_, project)| &project.id);
        if shown == Some(&state.project) {
            &state.others
        } else {
            &[]
        }
    }

    /// Where a change made on the page can go besides this machine. Asked for once, when the form
    /// or the list opens: a machine that comes later may not have been read by anybody, however
    /// early the words changed, and so gets nothing.
    pub(crate) fn actions_reach(&self, page: bool, adding: bool) -> Vec<There> {
        let others = if page { self.action_others() } else { &[] };
        let told = { others.iter() }.filter(|one| !one.away && (adding || one.same));
        told.cloned().collect()
    }

    /// Which of the machines that were `told` at the opening a change goes to now: what
    /// [`Main::action_goes`] says.
    pub(crate) fn action_targets(&self, page: bool, adding: bool, told: &[There]) -> Vec<There> {
        let mut now = self.actions_reach(page, adding);
        now.retain(|one| told.iter().any(|told| told.is(one)));
        now
    }

    /// Where a change of the actions is made, said before it is made: `verb` is what is done, as
    /// "Saved". None where only one machine is known.
    pub(crate) fn action_goes(
        &self,
        verb: &str,
        page: bool,
        adding: bool,
        told: &[There],
    ) -> Option<String> {
        let state = &self.action_copies;
        if state.machine.is_empty() {
            return None;
        }
        let mut names = vec![state.machine.clone()];
        let targets = self.action_targets(page, adding, told);
        names.extend(targets.iter().map(|one| one.machine.clone()));
        let mut said = match names.len() {
            1 => format!("{verb} on {} only.", names[0]),
            _ => format!("{verb} on {}.", listed(&names)),
        };
        if page {
            let named = |told: &dyn Fn(&There) -> bool| -> Vec<String> {
                let named = self.action_others().iter().filter(|one| told(one));
                named.map(|one| one.machine.clone()).collect()
            };
            let others = named(&|one| !adding && !one.away && !one.same);
            if !others.is_empty() {
                said += &format!(" Another list, so left as it is: {}.", listed(&others));
            }
            let away = named(&|one| one.away);
            if !away.is_empty() {
                said += &format!(" Not connected, so left out: {}.", listed(&away));
            }
            let late = named(&|one| {
                !one.away && (adding || one.same) && !targets.iter().any(|to| to.is(one))
            });
            if !late.is_empty() {
                said += &format!(" Left out until this is opened again: {}.", listed(&late));
            }
        }
        Some(said)
    }

    /// The other machines whose actions are not those of the open page.
    pub(crate) fn actions_differ_on(&self) -> Vec<String> {
        let others = self.action_others().iter();
        { others.filter(|one| one.differs()) }
            .map(|one| one.machine.clone())
            .collect()
    }

    /// Has these machines make a change that this one has made.
    pub(crate) fn share_action(&mut self, targets: Vec<There>, change: &ActionChange) {
        let all = targets.into_iter().map(|one| (one, change.clone()));
        self.action_copies.outbox.extend(all);
    }

    /// Makes a change here that was made on the page of another machine.
    fn take_action(&mut self, project: &str, change: ActionChange) {
        let subject = change.subject();
        if !self.takes_settings() {
            self.refuse_shared(format!("{subject} not saved"), NOT_READY);
            return;
        }
        let Some(written) = self.actions_written(project) else {
            self.refuse_shared(format!("{subject} not saved"), GONE);
            return;
        };
        let list = match change {
            ActionChange::Add(new) if written.iter().all(|one| one["id"] != new["id"]) => {
                Some(actions::with(&written, &new))
            }
            ActionChange::Edit { before, after } if written.contains(&before) => {
                Some(actions::with(&written, &after))
            }
            ActionChange::Remove(before) if written.contains(&before) => {
                let id = before["id"].as_str().unwrap_or_default();
                Some(actions::without(&written, id))
            }
            ActionChange::Replace { before, after, .. } if self.keeps(project, &before) => {
                Some(after)
            }
            _ => None,
        };
        let Some(list) = list else {
            self.refuse_shared(format!("{subject} not saved"), CHANGED);
            return;
        };
        self.send_shared(subject, &Change::value(KEY, list.into()), Some(project));
    }
}

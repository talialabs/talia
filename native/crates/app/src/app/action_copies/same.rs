//! Giving the list of actions of the page's machine to the machines that have another one. They are
//! commands, and what they replace cannot be brought back, so the person is asked first, with both
//! lists before them. Only a machine that the question names gets the list, and only while its own
//! is the one the question shows.

use serde_json::Value;

use super::{ActionChange, There};
use crate::app::settings::Page;
use crate::app::{App, Main};

/// The question, as it was when it came up.
#[derive(Debug)]
pub(crate) struct Question {
    project: String,
    /// What the others would get.
    pub(crate) list: Vec<Value>,
    /// The machines that would get it, each with its own list. One that changes it, or is not
    /// there for a moment, goes from here and does not come back.
    pub(crate) targets: Vec<There>,
    /// The list of the page's machine is another one by now, or may be: nothing is given.
    pub(crate) stale: bool,
    /// When it came up on the screen.
    pub(crate) asked: Option<f64>,
}

impl Question {
    /// Whether a yes does anything.
    pub(crate) fn holds(&self) -> bool {
        !self.stale && !self.targets.is_empty()
    }
}

impl App {
    /// Takes from an open question what is not as it says any more.
    pub(super) fn look_at_question(&mut self, server: &str) -> bool {
        let Some(main) = self.server_screen(server) else {
            return false;
        };
        let Some(question) = &main.action_copies.question else {
            return false;
        };
        let open = main.settings_page() == Some(Page::Projects) && { main.project_page() }
            .is_some_and(|(_, one)| one.id == question.project);
        let stale = question.stale || !main.keeps(&question.project, &question.list);
        let still = |one: &&There| {
            let there = self.server_screen(&one.server);
            // Of several copies on a machine another one may stand for it by now.
            main.action_others().iter().any(|other| other.is(one))
                && there.is_some_and(|there| there.keeps(&one.project, &one.list))
        };
        let targets: Vec<There> = question.targets.iter().filter(still).cloned().collect();
        let changed = !open || stale != question.stale || targets.len() != question.targets.len();
        let Some(main) = self.server_mut(server).filter(|_| changed) else {
            return false;
        };
        if open {
            if let Some(question) = &mut main.action_copies.question {
                question.stale = stale;
                question.targets = targets;
            }
        } else {
            main.action_copies.question = None;
        }
        true
    }
}

impl Main {
    /// Whether the actions here are known to be those of the server: it is there, has said its
    /// settings over this connection, and has answered every change of a project.
    pub(crate) fn knows_actions(&self) -> bool {
        self.takes_settings()
            && self.server_config().loaded()
            && !self.tunnel_stale()
            && !self.places.saving_actions
            && !self.project_entries_on_their_way()
    }

    /// Whether this is the project's list here, for certain.
    pub(super) fn keeps(&self, project: &str, list: &[Value]) -> bool {
        let written = || self.actions_written(project);
        self.knows_actions() && written().is_some_and(|written| written == list)
    }

    /// Whether a change of this machine's page that was not delivered yet is still to be made.
    pub(super) fn still_gives(&self, change: &ActionChange) -> bool {
        match change {
            ActionChange::Replace { from, after, .. } => self.keeps(from, after),
            _ => true,
        }
    }

    /// Whether the question has a machine to ask about.
    pub(crate) fn can_give_actions(&self) -> bool {
        self.knows_actions() && self.action_others().iter().any(There::can_be_given)
    }

    /// Asks whether the machines with another list are to have this one's.
    pub(crate) fn ask_same_actions(&mut self) {
        if !self.knows_actions() {
            return;
        }
        let others = self.action_others().iter();
        let targets: Vec<There> = { others.filter(|one| one.can_be_given()) }
            .cloned()
            .collect();
        let Some((_, project)) = self.project_page().filter(|_| !targets.is_empty()) else {
            return;
        };
        let project = project.id.clone();
        let Some(list) = self.actions_written(&project) else {
            return;
        };
        self.action_copies.question = Some(Question {
            project,
            list,
            targets,
            stale: false,
            asked: None,
        });
    }

    #[must_use]
    pub(crate) fn same_question(&self) -> Option<&Question> {
        self.action_copies.question.as_ref()
    }

    /// The question is on the screen since `now`.
    pub(crate) fn same_question_shown(&mut self, now: f64) {
        if let Some(question) = &mut self.action_copies.question {
            question.asked.get_or_insert(now);
        }
    }

    pub(crate) fn leave_same_question(&mut self) {
        self.action_copies.question = None;
    }

    /// The machines that get nothing: those that are not there, and those that came, or changed
    /// their list, since the question came up.
    pub(crate) fn same_question_leaves_out(&self) -> [Vec<String>; 2] {
        let named = |out: &dyn Fn(&There) -> bool| {
            let out = self.action_others().iter().filter(|one| out(one));
            out.map(|one| one.machine.clone()).collect()
        };
        let told = |one: &There| {
            let question = self.same_question();
            question.is_some_and(|question| question.targets.iter().any(|told| told.is(one)))
        };
        [
            named(&|one| one.away),
            named(&|one| one.differs() && !told(one)),
        ]
    }

    /// The yes: has the machines of the question take the list it shows.
    pub fn replace_actions(&mut self) {
        let state = &mut self.action_copies;
        let Some(question) = state.question.take_if(|question| question.holds()) else {
            return;
        };
        for there in question.targets {
            // Until it has answered nobody is asked about it again. It does not count as having
            // the same list: it may refuse it.
            let others = state.others.iter_mut();
            for one in others.filter(|one| one.is(&there)) {
                one.given = true;
            }
            let change = ActionChange::Replace {
                from: question.project.clone(),
                before: there.list.clone(),
                after: question.list.clone(),
            };
            state.outbox.push((there, change));
        }
    }
}

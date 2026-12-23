//! The hand-off cards of the open thread: what the server offers for each, what the user picked,
//! and the answer. The card says which machine before it moves anything.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::handoff_request::{self as handoff, Asked, Options, Project, Target};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, Refusal, usage};

use crate::app::Main;

const UNANSWERED: &str = "The server did not answer. Try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Machine,
    Project,
}

/// The card of one request that can be answered.
#[derive(Default)]
pub struct Form {
    asked: Option<Asked>,
    /// Nothing while the linked machines are asked.
    pub offered: Option<Result<Options, String>>,
    picked: Option<String>,
    project: Option<String>,
    pub open: Option<List>,
    pub busy: bool,
    pub error: Option<String>,
    revision: u64,
}

impl Form {
    /// The machine the card is on.
    #[must_use]
    pub fn target(&self) -> Option<&Target> {
        let options = self.offered.as_ref()?.as_ref().ok()?;
        let suggested = self.asked.as_ref()?.machine.as_deref();
        options.target(self.picked.as_deref().or(suggested))
    }

    /// The project the agent suggests, while the card is on the machine it suggests.
    fn suggested(&self) -> Option<&str> {
        let asked = self.asked.as_ref()?;
        let here = self.target()?.id == asked.machine.as_deref()?;
        asked.project.as_deref().filter(|_| here)
    }

    /// Whether a project has to be chosen on the machine.
    #[must_use]
    pub fn needs_project(&self) -> bool {
        self.suggested().is_none() && self.target().is_some_and(|one| one.needs_project)
    }

    /// The project chosen for the machine the card is on.
    #[must_use]
    pub fn project(&self) -> Option<&Project> {
        let wanted = self.project.as_deref()?;
        let projects = &self.target()?.projects;
        projects.iter().find(|one| one.id == wanted)
    }

    /// The machine and project "Move" would send.
    #[must_use]
    pub fn destination(&self) -> Option<(&str, Option<&str>)> {
        let target = self.target()?;
        let project = match self.needs_project() {
            true => Some(self.project()?.id.as_str()),
            false => self.suggested(),
        };
        Some((target.id.as_str(), project))
    }
}

#[derive(Default)]
pub struct Handoffs {
    forms: HashMap<String, Form>,
    changes: u64,
    /// Unknown until the session is read. The server refuses what it does not allow.
    refused: bool,
}

impl Handoffs {
    #[must_use]
    pub fn form(&self, item: &str) -> Option<&Form> {
        self.forms.get(item)
    }

    /// The card with a menu open.
    #[must_use]
    pub fn opened(&self) -> Option<(&str, &Form)> {
        let mut forms = self.forms.iter();
        let (item, form) = forms.find(|(_, form)| form.open.is_some())?;
        Some((item.as_str(), form))
    }

    /// This session may move threads or decline to.
    #[must_use]
    pub fn allowed(&self) -> bool {
        !self.refused
    }

    /// Changes whenever something of the card does.
    pub(super) fn revision(&self, item: &str) -> Option<u64> {
        self.forms.get(item).map(|form| form.revision)
    }

    pub(super) fn clear(&mut self) {
        self.forms.clear();
    }
}

/// Only the server's own words about the move.
fn told(refusal: Refusal) -> String {
    let own = matches!(
        refusal.tag.as_str(),
        "ThreadHandoffError" | "EnvironmentAuthorizationError"
    );
    match own && !refusal.text.trim().is_empty() {
        true => refusal.text,
        false => UNANSWERED.to_owned(),
    }
}

impl Main {
    /// Makes the form of every card that can be answered and drops the others.
    pub(super) fn keep_handoffs(&mut self) {
        // While the thread is not there, nothing says that a card went.
        let Some(thread) = self.thread() else {
            return;
        };
        let open: Vec<(String, Asked)> = (thread.items.iter())
            .filter_map(|item| match &item.kind {
                Kind::Handoff(asked) if asked.state == handoff::State::Pending => {
                    Some((item.id.clone(), (**asked).clone()))
                }
                _ => None,
            })
            .collect();
        (self.handoffs.forms).retain(|item, _| open.iter().any(|(one, _)| one == item));
        let mut new = Vec::new();
        for (item, asked) in open {
            if let Entry::Vacant(free) = self.handoffs.forms.entry(item) {
                new.push((free.key().clone(), asked.thread.clone()));
                free.insert(Form {
                    asked: Some(asked),
                    ..Form::default()
                });
            }
        }
        if !new.is_empty() {
            self.read_move_permission();
        }
        for (item, thread) in new {
            self.ask_machines(item, &thread);
        }
    }

    fn ask_machines(&mut self, item: String, thread: &str) {
        self.call(handoff::options(thread), move |main, answer| {
            main.change_handoff(&item, |form| {
                form.offered = Some(match answer {
                    Ok(answer) => Ok(Options::read(&answer)),
                    Err(refusal) => Err(told(refusal)),
                });
            });
        });
    }

    fn read_move_permission(&mut self) {
        let session = Source::Own(usage::SESSION.to_owned());
        self.get_file(
            session,
            |_| None,
            |main, file| {
                let session: Option<Value> = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                if let Some(session) = session {
                    main.handoffs.refused = !handoff::may_move(&session);
                    let cards: Vec<String> = main.handoffs.forms.keys().cloned().collect();
                    for item in cards {
                        main.change_handoff(&item, |_| {});
                    }
                }
            },
        );
    }

    /// Changes a form and has its row drawn again.
    fn change_handoff(&mut self, item: &str, change: impl FnOnce(&mut Form)) {
        let Some(form) = self.handoffs.forms.get_mut(item) else {
            return;
        };
        change(form);
        self.handoffs.changes += 1;
        form.revision = self.handoffs.changes;
        self.revision += 1;
        let drawn = { self.rows.iter_mut() }.find(|entry| entry.row.key() == item);
        if let Some(entry) = drawn {
            entry.aside.handoff = Some(self.handoffs.changes);
            entry.version = self.revision;
        }
    }

    /// Asks the linked machines again, after the server did not say.
    pub fn retry_handoff(&mut self, item: &str) {
        let Some(asked) = self
            .handoffs
            .form(item)
            .and_then(|form| form.asked.as_ref())
        else {
            return;
        };
        let thread = asked.thread.clone();
        self.change_handoff(item, |form| form.offered = None);
        self.ask_machines(item.to_owned(), &thread);
    }

    pub fn toggle_handoff_list(&mut self, item: &str, list: List) {
        self.change_handoff(item, |form| {
            form.open = (form.open != Some(list)).then_some(list);
        });
    }

    pub fn close_handoff_list(&mut self, item: &str) {
        self.change_handoff(item, |form| form.open = None);
    }

    pub fn choose_handoff(&mut self, item: &str, list: List, id: &str) {
        let id = id.to_owned();
        self.change_handoff(item, |form| {
            form.open = None;
            match list {
                // A project belongs to its machine.
                List::Machine => {
                    form.project = None;
                    form.picked = Some(id);
                }
                List::Project => form.project = Some(id),
            }
        });
    }

    /// "Move". The thread's conversation and code go to the machine.
    pub fn move_thread(&mut self, item: &str) {
        let Some(form) = self.handoffs.form(item) else {
            return;
        };
        if form.busy || !self.handoffs.allowed() {
            return;
        }
        let (Some(asked), Some((machine, project))) = (&form.asked, form.destination()) else {
            return;
        };
        let call = handoff::start(&asked.thread, item, machine, project);
        self.answer_handoff(item, call);
    }

    /// "Not now".
    pub fn decline_handoff(&mut self, item: &str) {
        let Some(form) = self.handoffs.form(item) else {
            return;
        };
        if form.busy || !self.handoffs.allowed() {
            return;
        }
        let Some(asked) = &form.asked else { return };
        let call = handoff::cancel(&asked.thread, item);
        self.answer_handoff(item, call);
    }

    fn answer_handoff(&mut self, item: &str, call: Call) {
        self.change_handoff(item, |form| {
            form.busy = true;
            form.error = None;
        });
        let item = item.to_owned();
        self.call(call, move |main, answer| {
            main.change_handoff(&item, |form| {
                form.busy = false;
                // The card changes when the server says so.
                form.error = answer.err().map(told);
            });
        });
    }
}

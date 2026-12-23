//! The hand-off cards of the open thread: what the server offers for each, what the user picked,
//! and the answer. The card says which machine before it moves anything.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use talia_native_client::handoff::{Project, Target};
use talia_native_client::handoff_request::{self as handoff, Asked};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, NOT_REACHED, Refusal, commits};

use super::notices::Notice;
use crate::app::handoff_link::{self, Offer};
use crate::app::{App, Main, Pane, second_machine};

const UNANSWERED: &str = "The server did not answer. Try again.";
/// Of an answer that was sent and never answered itself.
const MAYBE: &str = "It may have been done. Look at the thread once connected.";

/// What goes on for a card whatever thread is on the screen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Held {
    /// The project is being added to the machine, which the move waits for.
    Adding,
    /// An answer is on its way.
    Sent,
    /// Why the last answer, or the adding, did not do it.
    Failed(String),
}

impl Held {
    /// Nothing else can be sent meanwhile.
    #[must_use]
    pub fn busy(&self) -> bool {
        !matches!(self, Self::Failed(_))
    }
}

/// What a card reads from outside its pane.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Around {
    pub held: Option<Held>,
    /// The machines that can get the thread's project.
    pub clonable: Vec<(String, String)>,
    /// The projects this app knows of on each machine it has open.
    pub there: Vec<(String, Vec<Project>)>,
}

/// The projects this app knows of on each machine it has open.
fn there(app: &App) -> Vec<(String, Vec<Project>)> {
    let known = app.machines.known.iter().filter_map(|one| {
        let screen = app.machines.parked(&one.environment_id)?;
        let projects = screen.view.shell.projects.iter().map(|one| Project {
            id: one.id.clone(),
            title: one.title.clone(),
            workspace_root: one.workspace_root.clone(),
        });
        Some((one.environment_id.clone(), projects.collect()))
    });
    known.collect()
}

#[must_use]
pub fn around(app: &App, main: &Main, item: &str, asked: &Asked) -> Around {
    let project = { main.view.shell.thread(&asked.thread) }.map(|row| row.project_id.clone());
    Around {
        held: main.handoff.cards.get(item).map(|(_, held)| held.clone()),
        clonable: project
            .map(|project| second_machine::targets(app, main, &project))
            .unwrap_or_default(),
        there: there(app),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Machine,
    Project,
    /// What agents here may do on a machine that is linked first.
    Access,
}

/// The card of one request that can be answered.
#[derive(Default)]
pub struct Form {
    asked: Option<Asked>,
    /// Nothing while the linked machines are asked.
    pub offered: Option<Result<Vec<Target>, String>>,
    picked: Option<String>,
    project: Option<String>,
    access: Option<String>,
    /// The machines that would be linked first, see `app/handoff_link.rs`.
    pub link: Offer,
    pub open: Option<List>,
    revision: u64,
}

impl Form {
    /// The machine the agent suggests.
    #[must_use]
    pub fn suggested_machine(&self) -> Option<&str> {
        self.asked.as_ref()?.machine.as_deref()
    }

    /// The machine the card is on.
    #[must_use]
    pub fn target(&self) -> Option<&Target> {
        let options = self.offered.as_ref()?.as_ref().ok()?;
        let suggested = self.asked.as_ref()?.machine.as_deref();
        handoff::target(options, self.picked.as_deref().or(suggested))
    }

    /// What agents here may do on a machine the card links.
    #[must_use]
    pub fn access(&self) -> &str {
        let picked = self.access.as_deref();
        picked.unwrap_or(talia_native_client::linking::DEFAULT_ACCESS)
    }

    /// The thread, machine and project "Link and move" would send.
    #[must_use]
    pub fn link_destination(&self) -> Option<(&str, &str, Option<&str>)> {
        let chosen = self.link.chosen.as_ref()?;
        let asked = self.asked.as_ref()?;
        let suggested = asked.project.as_deref();
        let suggested =
            suggested.filter(|_| asked.machine.as_ref() == Some(&chosen.environment_id));
        let project = match chosen.needs_project {
            true => Some(self.project()?.id.as_str()),
            false => suggested,
        };
        Some((&asked.thread, &chosen.environment_id, project))
    }

    /// The projects to choose from on the machine the card is on.
    #[must_use]
    pub fn choices(&self) -> &[Project] {
        match &self.link.chosen {
            Some(chosen) => &chosen.projects,
            None => self.target().map_or(&[], Target::choices),
        }
    }

    /// The project the agent suggests, while the card is on the machine it suggests.
    fn suggested(&self) -> Option<&str> {
        let asked = self.asked.as_ref()?;
        let here = self.target()?.environment_id == asked.machine.as_deref()?;
        asked.project.as_deref().filter(|_| here)
    }

    /// Whether a project has to be chosen on the machine.
    #[must_use]
    pub fn needs_project(&self) -> bool {
        if let Some(chosen) = &self.link.chosen {
            return chosen.needs_project;
        }
        self.suggested().is_none()
            && self
                .target()
                .is_some_and(|one| one.project_selection_required)
    }

    /// The project "Move" names where none has to be chosen: the user's, else the agent's, else
    /// the one the server found there.
    #[must_use]
    pub fn named(&self) -> Option<&str> {
        { self.project.as_deref() }
            .or_else(|| self.suggested())
            .or_else(|| self.found())
    }

    /// The project the server found there by the same repository.
    fn found(&self) -> Option<&str> {
        let target = self.target()?;
        let found = target.project_id.as_deref();
        found.filter(|_| !target.project_selection_required)
    }

    /// The user chose the project, not the agent or the server.
    #[must_use]
    pub fn changed(&self) -> bool {
        let own = self.suggested().or_else(|| self.found());
        self.project.is_some() && self.project.as_deref() != own
    }

    /// The projects of the machine the card is on: what the server offers, then what this app
    /// knows of there.
    #[must_use]
    pub fn projects<'a>(&'a self, around: &'a Around) -> Vec<&'a Project> {
        if let Some(chosen) = &self.link.chosen {
            return chosen.projects.iter().collect();
        }
        let Some(target) = self.target() else {
            return Vec::new();
        };
        let mut found: Vec<&Project> = target.choices().iter().collect();
        if !self.needs_project() {
            let known = { around.there.iter() }.find(|(on, _)| *on == target.environment_id);
            for one in known.map(|(_, projects)| projects).into_iter().flatten() {
                if !found.iter().any(|other| other.id == one.id) {
                    found.push(one);
                }
            }
        }
        found
    }

    /// The agent named the project, on this machine.
    #[must_use]
    pub fn agents(&self) -> bool {
        self.suggested().is_some()
    }

    /// The project chosen for the machine the card is on.
    #[must_use]
    pub fn project(&self) -> Option<&Project> {
        let matching = self.link.chosen.as_ref();
        let matching = matching.and_then(|chosen| chosen.matching.as_deref());
        let wanted = self.project.as_deref().or(matching)?;
        self.choices().iter().find(|one| one.id == wanted)
    }

    /// The machine and project "Move" would send.
    #[must_use]
    pub fn destination(&self) -> Option<(&str, Option<&str>)> {
        let target = self.target()?;
        let project = match self.needs_project() {
            true => Some(self.project()?.id.as_str()),
            false => self.named(),
        };
        Some((target.environment_id.as_str(), project))
    }
}

#[derive(Default)]
pub struct Handoffs {
    forms: HashMap<String, Form>,
    changes: u64,
    /// Unknown until the session is read. The server refuses what it does not allow.
    refused: bool,
    /// The server does not link to other machines, or a policy says not to.
    unoffered: bool,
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
        !self.refused && !self.unoffered
    }

    /// Changes whenever something of the card does.
    pub(super) fn revision(&self, item: &str) -> Option<u64> {
        self.forms.get(item).map(|form| form.revision)
    }

    /// The keyboard leaves the pane, which draws no list then.
    pub(super) fn close_lists(&mut self) {
        let lists = self.forms.values_mut().filter(|form| form.open.is_some());
        for form in lists {
            form.open = None;
            self.changes += 1;
            form.revision = self.changes;
        }
    }

    pub(super) fn clear(&mut self) {
        self.forms.clear();
    }
}

/// Only the server's own words about the move.
pub(super) fn told(refusal: Refusal) -> String {
    let own = matches!(
        refusal.tag.as_str(),
        "ThreadHandoffError" | "EnvironmentAuthorizationError"
    );
    match own && !refusal.text.trim().is_empty() {
        true => commits::refusal_words(&refusal),
        false => UNANSWERED.to_owned(),
    }
}

impl Main {
    /// Makes the form of every card that can be answered and drops the others.
    pub(super) fn keep_handoffs(&mut self) {
        // While the thread is not there, nothing says that a card went.
        let Some(items) = self.card_items() else {
            return;
        };
        let open: Vec<(String, Asked)> = items
            .filter_map(|item| match &item.kind {
                Kind::Handoff(asked) if asked.state == handoff::State::Pending => {
                    Some((item.id.clone(), (**asked).clone()))
                }
                _ => None,
            })
            .collect();
        (self.handoff_cards.forms).retain(|item, _| open.iter().any(|(one, _)| one == item));
        let mut new = Vec::new();
        for (item, asked) in open {
            if let Entry::Vacant(free) = self.handoff_cards.forms.entry(item) {
                new.push((free.key().clone(), asked.thread.clone()));
                free.insert(Form {
                    asked: Some(asked),
                    ..Form::default()
                });
            }
        }
        if !new.is_empty() {
            self.handoff_cards.unoffered = !self.links_offered();
            self.read_move_permission();
            self.ask_card_links();
        }
        for (item, thread) in new {
            self.ask_machines(item, &thread);
        }
    }

    /// Whether the open thread has a card that can be answered.
    pub(super) fn shows_handoff_card(&mut self) -> bool {
        let mut shows = false;
        self.each_pane(|main| shows |= !main.handoff_cards.forms.is_empty());
        shows
    }

    fn ask_machines(&mut self, item: String, thread: &str) {
        self.call(handoff::options(thread), move |main, answer| {
            if let Ok(answer) = &answer {
                main.note_scratch(&item, answer);
            }
            main.change_handoff(&item, |form| {
                form.offered = Some(match answer {
                    Ok(answer) => handoff::targets(&answer),
                    Err(refusal) => Err(told(refusal)),
                });
            });
            main.relink_handoffs();
        });
    }

    /// Asks for the machines of one card again.
    pub(super) fn ask_handoff_machines(&mut self, item: &str) {
        let asked = self.handoff_cards.form(item);
        if let Some(thread) = asked.and_then(|form| Some(form.asked.as_ref()?.thread.clone())) {
            self.ask_machines(item.to_owned(), &thread);
        }
    }

    /// Works out anew which machines each card of this pane could link.
    pub(super) fn relink_handoffs(&mut self) {
        let repository = self.thread_row().and_then(|row| {
            let project = (self.view.shell.projects.iter()).find(|one| one.id == row.project_id)?;
            Some(project.repository_identity.as_ref()?.canonical_key.clone())
        });
        let may_link = self.may_link();
        let changed: Vec<(String, Offer)> = (self.handoff_cards.forms.iter())
            .filter_map(|(item, form)| {
                let targets = form.offered.as_ref()?.as_ref().ok()?;
                let asked = form.asked.as_ref()?;
                let card = handoff_link::Card {
                    targets,
                    wanted: form.picked.as_deref().or(asked.machine.as_deref()),
                    suggested: (asked.machine.as_deref(), asked.project.as_deref()),
                    scratch: self.handoff_link.is_scratch(item),
                };
                let offer = match may_link {
                    true => handoff_link::offer(&self.handoff_link, repository.as_deref(), &card),
                    false => Offer::default(),
                };
                (offer != form.link).then(|| (item.clone(), offer))
            })
            .collect();
        for (item, offer) in changed {
            self.change_handoff(&item, |form| form.link = offer);
        }
    }

    /// Turns the cards of this pane on or off as the server's configuration now says.
    pub(super) fn offer_handoff_cards(&mut self, offered: bool) {
        self.handoff_cards.unoffered = !offered;
        let cards: Vec<String> = self.handoff_cards.forms.keys().cloned().collect();
        for item in cards {
            self.change_handoff(&item, |_| {});
        }
        self.relink_handoffs();
    }

    fn read_move_permission(&mut self) {
        self.with_session(|main, session| {
            if let Some(session) = session {
                main.handoff_cards.refused = !handoff::may_move(&session);
                let cards: Vec<String> = main.handoff_cards.forms.keys().cloned().collect();
                for item in cards {
                    main.change_handoff(&item, |_| {});
                }
            }
        });
    }

    /// Changes a form and has its row drawn again.
    pub(super) fn change_handoff(&mut self, item: &str, change: impl FnOnce(&mut Form)) {
        // Borrowed field by field, which through [`Main`] cannot be done.
        let pane: &mut Pane = self;
        let Some(form) = pane.handoff_cards.forms.get_mut(item) else {
            return;
        };
        change(form);
        pane.handoff_cards.changes += 1;
        form.revision = pane.handoff_cards.changes;
        pane.revision += 1;
        let drawn = { pane.rows.iter_mut() }.find(|entry| entry.row.key() == item);
        if let Some(entry) = drawn {
            entry.aside.handoff = Some(pane.handoff_cards.changes);
            entry.version = pane.revision;
        }
    }

    /// Asks the linked machines again, after the server did not say.
    pub fn retry_handoff(&mut self, item: &str) {
        let Some(asked) = self
            .handoff_cards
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
        // The list is drawn for the pane with the keyboard only.
        self.focus_pane(self.pane());
        let mut ask = None;
        self.change_handoff(item, |form| {
            form.open = (form.open != Some(list)).then_some(list);
            // One may have been linked since they were asked for.
            if form.open == Some(List::Machine) {
                ask = form.asked.as_ref().map(|asked| asked.thread.clone());
            }
        });
        if let Some(thread) = ask {
            self.ask_machines(item.to_owned(), &thread);
        }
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
                List::Access => form.access = Some(id),
            }
        });
        self.relink_handoffs();
    }

    /// What the card of an item was asked with.
    #[must_use]
    pub fn handoff_asked(&self, item: &str) -> Option<&Asked> {
        self.handoff_cards.form(item)?.asked.as_ref()
    }

    /// The answer to this card, or the project it waits for, is still on its way.
    pub(super) fn card_busy(&self, item: &str) -> bool {
        { self.handoff.cards.get(item) }.is_some_and(|(_, held)| held.busy())
    }

    /// Kept on [`Main`], so that it is there when the thread is come back to.
    pub(super) fn hold_card(&mut self, item: &str, thread: &str, held: Option<Held>) {
        match held {
            Some(held) => {
                let held = (thread.to_owned(), held);
                self.handoff.cards.insert(item.to_owned(), held);
            }
            None => {
                self.handoff.cards.remove(item);
            }
        }
        // The same thread may be open in two panes.
        self.each_pane(|pane| pane.change_handoff(item, |_| {}));
    }

    /// "Move". The thread's conversation and code go to the machine.
    pub fn move_thread(&mut self, item: &str) {
        let Some(form) = self.handoff_cards.form(item) else {
            return;
        };
        if self.card_busy(item) || !self.handoff_cards.allowed() {
            return;
        }
        let (Some(asked), Some((machine, project))) = (&form.asked, form.destination()) else {
            return;
        };
        let thread = asked.thread.clone();
        let call = handoff::start(&thread, item, machine, project);
        self.answer_card(item, &thread, call);
    }

    /// "Not now".
    pub fn decline_handoff(&mut self, item: &str) {
        let Some(form) = self.handoff_cards.form(item) else {
            return;
        };
        if self.card_busy(item) || !self.handoff_cards.allowed() {
            return;
        }
        let Some(asked) = &form.asked else { return };
        let thread = asked.thread.clone();
        let call = handoff::cancel(&thread, item);
        self.answer_card(item, &thread, call);
    }

    /// A pane shows the ask answered or withdrawn. One that no pane shows may still be open, and
    /// the server has the say.
    pub(super) fn card_closed(&mut self, item: &str) -> bool {
        let mut closed = false;
        self.each_pane(|pane| {
            closed |= pane.card_items().into_iter().flatten().any(|one| {
                let pending = |asked: &Asked| asked.state == handoff::State::Pending;
                one.id == item && matches!(&one.kind, Kind::Handoff(asked) if !pending(asked))
            });
        });
        closed
    }

    /// Sends an answer once. What is wrong with it is also a notice, for a card out of sight.
    pub(super) fn answer_card(&mut self, item: &str, thread: &str, call: Call) {
        self.hold_card(item, thread, Some(Held::Sent));
        let what = if call.method == handoff::CANCEL {
            "decline moving"
        } else {
            "move"
        };
        let (item, thread) = (item.to_owned(), thread.to_owned());
        self.call(call, move |main, answer| {
            let failed = answer.err().map(|refusal| {
                let lost = refusal.tag == NOT_REACHED && !refusal.never_sent();
                let words = match () {
                    () if lost => MAYBE.to_owned(),
                    () => told(refusal),
                };
                let title = main.named_thread(&thread);
                let notice = if lost {
                    Notice::warning(format!("No answer about moving {title}")).text(words.clone())
                } else {
                    Notice::error(format!("Could not {what} {title}")).text(words.clone())
                };
                main.notify(notice.stays());
                words
            });
            // The card changes when the server says so.
            main.hold_card(&item, &thread, failed.map(Held::Failed));
        });
    }
}

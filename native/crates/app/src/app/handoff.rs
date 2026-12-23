//! "Continue on another machine": the question, the move and its notice over the message field,
//! and the machines this server is linked with.

use std::collections::{HashMap, HashSet};

use rune::Tx;
use talia_native_client::attached::Source;
use talia_native_client::commits::refusal_words;
use talia_native_client::handoff::{self, Asked, Handoff, Link, Target};
use talia_native_client::shell::ThreadRow;
use talia_native_client::{Call, NOT_REACHED, Refusal, usage};

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main, linking, second_machine};

/// Of a move under way here whose request was not answered: the server goes on finding out.
pub(crate) const UNSURE: &str = "Not known yet whether it arrived; this machine keeps checking.";
/// Of a request without an answer and nothing here that says it arrived.
const LOOK: &str = "Not known yet whether it arrived. Look at the thread once connected.";

fn unanswered(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}

/// A move that was sent and never answered.
struct Unsure {
    /// The move the row had before, if it was a second try.
    before: Option<String>,
    /// The move it became, once the row shows one.
    id: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub dialog: Option<Dialog>,
    /// Linking one and forgetting one.
    pub link: linking::State,
    /// The linked machines as last listed, or why they could not be.
    pub links: Option<Result<Vec<Link>, String>>,
    /// Which question or list an answer belongs to.
    asked: u64,
    /// The list of links under way.
    listed: u64,
    /// Moves this app sent that have no answer yet, by thread, with the machine's name.
    pub(super) moving: HashMap<String, String>,
    /// Unanswered moves, by thread.
    unsure: HashMap<String, Unsure>,
    /// Whether this session may move threads, once the server has said.
    may_move: Option<bool>,
    /// And whether it may link and forget machines.
    pub may_link: Option<bool>,
    /// Failed moves that were closed here, by their id.
    dismissed: HashSet<String>,
    /// Waiting moves being called off, by their id.
    cancelling: HashSet<String>,
    /// The agent's asks that were shown, by their item.
    cards: HashMap<String, Card>,
    /// Counts the changes of the cards, which are drawn among the thread's rows.
    revision: u64,
    /// Moved threads being made normal ones.
    adopting: HashSet<String>,
    /// "Add to another machine", the question.
    pub add: Option<second_machine::Form>,
    /// The jobs of it that this screen is part of, and the answers that have come for them.
    pub(super) jobs: HashSet<u64>,
    /// Counts the connections made anew, and which of them the list of clones is from.
    pub(super) connections: u64,
    pub(super) clones_heard: u64,
    pub(super) answers: Vec<second_machine::Answer>,
}

/// What was done at an agent's ask.
#[derive(Default)]
pub struct Card {
    /// None while the other machines are asked.
    pub targets: Option<Result<Vec<Target>, String>>,
    /// The machine and the project the user chose.
    pub picked: Option<String>,
    pub project: Option<String>,
    /// An answer was sent.
    pub busy: bool,
    /// The project is being added to the machine, which the move waits for.
    pub adding: bool,
    pub error: Option<String>,
    /// The list of the other projects there is open.
    pub changing: bool,
    /// The thread whose move was answered, until the server has said something.
    sent: Option<String>,
}

/// The project the agent named, which holds only for the machine it named.
#[must_use]
pub fn named<'a>(asked: &'a Asked, target: &Target) -> Option<&'a str> {
    let here = asked.environment_id.as_ref() == Some(&target.environment_id);
    here.then_some(asked.project_id.as_deref()).flatten()
}

impl Card {
    /// The machine "Move" goes to.
    #[must_use]
    pub fn target(&self, asked: &Asked) -> Option<&Target> {
        let targets = self.targets.as_ref()?.as_ref().ok()?;
        let wanted = self.picked.as_deref().or(asked.environment_id.as_deref());
        handoff::suggested(targets, wanted)
    }

    /// The machine and project a press would send. None while something is left to choose.
    #[must_use]
    pub fn ready<'a>(&'a self, asked: &'a Asked) -> Option<(&'a Target, Option<&'a str>)> {
        let target = self.target(asked)?;
        // What the card shows is what is sent: the user's pick, the agent's, the server's.
        let found = target.project_id.as_deref();
        let project = { self.project.as_deref() }
            .or_else(|| named(asked, target))
            .or_else(|| found.filter(|_| !target.project_selection_required));
        if project.is_none() && target.project_selection_required {
            return None;
        }
        Some((target, project))
    }
}

/// The question of where a thread goes on.
pub struct Dialog {
    pub thread: String,
    pub title: String,
    number: u64,
    /// The environment the user chose.
    pub picked: Option<String>,
    /// The project there the user chose.
    pub project: Option<String>,
    /// None while the other machines are asked.
    pub targets: Option<Result<Vec<Target>, String>>,
    /// The branch and the changes that go with the thread. None while they are read.
    pub along: Option<Vec<String>>,
}

impl Dialog {
    #[must_use]
    pub fn listed(&self) -> &[Target] {
        match &self.targets {
            Some(Ok(targets)) => targets,
            _ => &[],
        }
    }

    #[must_use]
    pub fn chosen(&self) -> Option<&Target> {
        // A machine without the project can be picked to add it there.
        let mut listed = self.listed().iter();
        let picked = listed.find(|one| Some(one.environment_id.as_str()) == self.picked.as_deref());
        picked.or_else(|| handoff::chosen(self.listed(), None))
    }

    /// What a press of "Move" would send: the machine, and the project where one must be named.
    /// None while something is left to choose, or what goes along is still being read.
    #[must_use]
    pub fn ready(&self) -> Option<(&Target, Option<&str>)> {
        self.along.as_ref()?;
        let target = self.chosen()?;
        if !target.project_selection_required {
            return Some((target, target.project_id.as_deref()));
        }
        let project = { target.choices().iter() }
            .find(|one| Some(one.id.as_str()) == self.project.as_deref())?;
        Some((target, Some(&project.id)))
    }
}

impl Main {
    /// The server links to other machines.
    #[must_use]
    pub fn links_offered(&self) -> bool {
        handoff::offered(self.server_config().value())
    }

    /// Whether the thread's menu offers a move, and whether it can be pressed: a move waits for
    /// nothing, so not while a turn runs.
    #[must_use]
    pub fn continue_elsewhere(&self, row: &ThreadRow) -> Option<bool> {
        let offered = self.links_offered()
            && row.listed
            && row.runs_under.is_none()
            && self.handoff.may_move != Some(false)
            && Handoff::may_start(row.handoff.as_deref());
        offered.then(|| !row.state.is_running() && !self.handoff.moving.contains_key(&row.id))
    }

    pub fn ask_move(&mut self, thread: &str) {
        let Some(row) = self.view.shell.thread(thread) else {
            return;
        };
        let (title, cwd) = (row.title.clone(), row.cwd.clone());
        self.close_menu();
        self.handoff.asked += 1;
        let number = self.handoff.asked;
        self.handoff.dialog = Some(Dialog {
            thread: thread.to_owned(),
            title,
            number,
            picked: None,
            project: None,
            targets: None,
            along: cwd.is_empty().then(Vec::new),
        });
        self.call(handoff::options(thread), move |main, answer| {
            if let Some(dialog) = main.move_question(number) {
                dialog.targets = Some(
                    answer
                        .map_err(|refusal| refusal_words(&refusal))
                        .and_then(|answer| handoff::targets(&answer)),
                );
            }
        });
        if !cwd.is_empty() {
            self.call(handoff::status(&cwd), move |main, answer| {
                if let Some(dialog) = main.move_question(number) {
                    dialog.along = Some(match answer {
                        Ok(status) => handoff::goes_along(&status),
                        Err(_) => vec!["Could not read the branch and changes".to_owned()],
                    });
                }
            });
        }
    }

    #[must_use]
    pub fn move_card(&self, item: &str) -> Option<&Card> {
        self.handoff.cards.get(item)
    }

    #[must_use]
    pub fn move_cards_revision(&self) -> u64 {
        self.handoff.revision
    }

    /// The session may answer an agent's ask; unknown counts as yes, and the server has the say.
    #[must_use]
    pub fn may_answer_move(&self) -> bool {
        self.handoff.may_move != Some(false)
    }

    fn card_changed(&mut self, item: &str, change: impl FnOnce(&mut Card)) {
        if let Some(card) = self.handoff.cards.get_mut(item) {
            change(card);
            self.handoff.revision += 1;
            // The same thread may be open in two panes.
            self.each_pane(|pane| pane.revision += 1);
        }
    }

    /// The card of a pending ask is on the screen.
    pub fn move_card_shown(&mut self, item: &str, thread: &str) {
        if !self.handoff.cards.contains_key(item) {
            self.ask_card_machines(item, thread);
        }
    }

    /// Also "Ask again" after a list that did not come.
    pub fn ask_card_machines(&mut self, item: &str, thread: &str) {
        self.handoff.cards.entry(item.to_owned()).or_default();
        self.card_changed(item, |card| {
            card.targets = None;
            card.project = None;
            card.changing = false;
        });
        let item = item.to_owned();
        self.call(handoff::options(thread), move |main, answer| {
            let targets = answer
                .map_err(|refusal| refusal_words(&refusal))
                .and_then(|answer| handoff::targets(&answer));
            main.card_changed(&item, |card| card.targets = Some(targets));
        });
    }

    pub fn pick_card_machine(&mut self, item: &str, environment: &str) {
        self.card_changed(item, |card| {
            card.picked = Some(environment.to_owned());
            card.project = None;
            card.changing = false;
            card.error = None;
        });
    }

    pub fn pick_card_project(&mut self, item: &str, project: &str) {
        self.card_changed(item, |card| {
            card.project = Some(project.to_owned());
            card.changing = false;
        });
    }

    /// "Change project" of a card, which also closes the list it opened.
    pub fn change_card_project(&mut self, item: &str) {
        self.card_changed(item, |card| card.changing = !card.changing);
    }

    /// The card waits for its project to be added, or no longer.
    pub(super) fn card_adding(&mut self, item: &str, adding: bool, error: Option<String>) {
        self.card_changed(item, |card| {
            card.adding = adding;
            card.busy = adding;
            card.error = error;
        });
    }

    /// The move of an ask, once the project is there.
    pub(super) fn move_added(
        &mut self,
        item: &str,
        thread: &str,
        environment: &str,
        project: &str,
    ) {
        let call = handoff::start_asked(thread, environment, Some(project), item);
        self.answer_card(item, thread, call, "move");
    }

    /// "Move" of an agent's ask, if the card still asks for just what the button named.
    pub fn move_asked(
        &mut self,
        item: &str,
        asked: &Asked,
        environment: &str,
        project: Option<&str>,
    ) {
        let same = self.move_card(item).is_some_and(|card| {
            !card.busy
                && card.ready(asked).is_some_and(|(target, chosen)| {
                    target.environment_id == environment && chosen == project
                })
        });
        if !same {
            return;
        }
        let call = handoff::start_asked(&asked.thread, environment, project, item);
        self.answer_card(item, &asked.thread, call, "move");
    }

    pub fn decline_move(&mut self, item: &str, thread: &str) {
        if self.move_card(item).is_some_and(|card| !card.busy) {
            let call = handoff::decline(thread, item);
            self.answer_card(item, thread, call, "keep");
        }
    }

    /// The thread's title, for a notice about it.
    fn named_thread(&self, thread: &str) -> String {
        let title = self.view.shell.thread(thread).map(|row| row.title.clone());
        title.map_or_else(|| "a thread".to_owned(), |title| format!("“{title}”"))
    }

    /// Sends the answer. The card stays busy until the item says it is answered. What goes
    /// wrong is also a notice, since by then the card may be a line or not on the screen.
    fn answer_card(&mut self, item: &str, thread: &str, call: Call, doing: &'static str) {
        self.card_changed(item, |card| {
            card.busy = true;
            card.error = None;
            card.sent = Some(thread.to_owned());
        });
        let (item, thread) = (item.to_owned(), thread.to_owned());
        self.call(call, move |main, answer| {
            main.card_changed(&item, |card| card.sent = None);
            let Err(refusal) = answer else { return };
            // It has arrived after all.
            if main
                .handoff_of(&thread)
                .is_some_and(|one| one.state == "departed")
            {
                return;
            }
            let title = main.named_thread(&thread);
            let (words, notice) = if unanswered(&refusal) {
                let about = if doing == "move" {
                    format!("No answer about moving {title}")
                } else {
                    format!("No answer about declining to move {title}")
                };
                (LOOK.to_owned(), Notice::warning(about).text(LOOK))
            } else {
                let words = refusal_words(&refusal);
                let about = if doing == "move" {
                    format!("Could not move {title}")
                } else {
                    format!("Could not decline moving {title}")
                };
                (words.clone(), Notice::error(about).text(words))
            };
            main.notify(notice.stays());
            main.card_changed(&item, |card| {
                card.busy = false;
                card.error = Some(words);
            });
        });
    }

    /// The machine the open thread was moved from, while it is not yet a normal thread here.
    #[must_use]
    pub fn adoptable(&self) -> Option<&str> {
        let row = self.thread_row()?;
        row.adopt_from
            .as_deref()
            .filter(|_| row.handoff.is_none() && self.handoff.may_move != Some(false))
    }

    #[must_use]
    pub fn adopting(&self, thread: &str) -> bool {
        self.handoff.adopting.contains(thread)
    }

    pub fn adopt(&mut self, thread: &str) {
        if !self.handoff.adopting.insert(thread.to_owned()) {
            return;
        }
        let thread = thread.to_owned();
        self.call(handoff::adopt(&thread), move |main, answer| {
            main.handoff.adopting.remove(&thread);
            let Err(refusal) = answer else { return };
            let notice = if unanswered(&refusal) {
                Notice::warning("No answer about making it a normal thread").text(LOOK)
            } else {
                Notice::error("Could not make it a normal thread").text(refusal_words(&refusal))
            };
            main.notify(notice.stays());
        });
    }

    fn move_question(&mut self, number: u64) -> Option<&mut Dialog> {
        let dialog = self.handoff.dialog.as_mut()?;
        (dialog.number == number).then_some(dialog)
    }

    pub fn close_move_question(&mut self) {
        self.handoff.dialog = None;
    }

    pub fn pick_machine(&mut self, environment: &str) {
        if let Some(dialog) = &mut self.handoff.dialog {
            dialog.picked = Some(environment.to_owned());
            dialog.project = None;
        }
    }

    pub fn pick_project_there(&mut self, project: &str) {
        if let Some(dialog) = &mut self.handoff.dialog {
            dialog.project = Some(project.to_owned());
        }
    }

    /// Starts the move the pressed button named, if the question still asks for just that.
    pub fn start_move(&mut self, thread: &str, environment: &str, project: Option<&str>) {
        let Some(dialog) = &self.handoff.dialog else {
            return;
        };
        let same = dialog.thread == thread
            && dialog.ready().is_some_and(|(target, chosen)| {
                target.environment_id == environment && chosen == project
            });
        if !same {
            return;
        }
        let label = dialog.chosen().map(|target| target.label.clone());
        let label = label.unwrap_or_default();
        self.handoff.dialog = None;
        self.move_to(thread, environment, &label, project);
    }

    /// Sends the move of a thread.
    pub(super) fn move_to(
        &mut self,
        thread: &str,
        environment: &str,
        label: &str,
        project: Option<&str>,
    ) {
        let title = self.view.shell.thread(thread).map(|row| row.title.clone());
        let (title, label) = (title.unwrap_or_default(), label.to_owned());
        self.handoff.moving.insert(thread.to_owned(), label.clone());
        self.handoff.unsure.remove(thread);
        // A failed move that is tried again is still on the row until the new one is there.
        let before = self.handoff_of(thread).map(|one| one.handoff_id.clone());
        let call = handoff::start(thread, environment, project);
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            main.handoff.moving.remove(&thread);
            let Err(refusal) = answer else { return };
            let row = main.handoff_of(&thread);
            let state = row.map_or("", |one| one.state.as_str());
            // It has arrived, or the thread's own notice says why not.
            if state == "departed"
                || state == "failed" && row.map(|one| &one.handoff_id) != before.as_ref()
            {
                return;
            }
            let departing = state == "departing";
            if unanswered(&refusal) {
                main.handoff
                    .unsure
                    .insert(thread, Unsure { before, id: None });
                main.settle_moves();
                main.notify(
                    Notice::warning(format!("No answer about moving “{title}” to {label}"))
                        .text(if departing { UNSURE } else { LOOK })
                        .stays(),
                );
                return;
            }
            let words = refusal_words(&refusal);
            // The row comes a little after the answer: a move that began may yet be said to
            // have failed, so nothing is claimed about how it ends.
            let notice = if departing {
                Notice::error(format!("Moving “{title}” to {label} ran into a problem"))
                    .text(format!("{words}; the thread shows how it stands"))
            } else {
                Notice::error(format!("Could not move “{title}” to {label}")).text(words)
            };
            main.notify(notice.stays());
        });
    }

    /// The server is being paired again: what to say of everything sent to it whose answer
    /// will not come.
    pub(super) fn handoffs_unanswered(&self) -> Vec<Notice> {
        let warning = |about: String| Notice::warning(about).text(LOOK).stays();
        let moves = self.handoff.moving.iter().map(|(thread, label)| {
            let title = self.named_thread(thread);
            warning(format!("No answer about moving {title} to {label}"))
        });
        let cards = self.handoff.cards.values().filter_map(|card| {
            let title = self.named_thread(card.sent.as_deref()?);
            Some(warning(format!(
                "No answer to what you said about moving {title}"
            )))
        });
        let adoptions = self.handoff.adopting.iter().map(|thread| {
            let title = self.named_thread(thread);
            warning(format!("No answer about making {title} a normal thread"))
        });
        let moves = moves.chain(cards).chain(adoptions);
        moves.chain(self.links_unanswered()).collect()
    }

    /// Ties an unanswered move to the one the row shows, and forgets it once that one is no
    /// longer under way. Called on every news of the threads.
    pub(super) fn settle_moves(&mut self) {
        let mut unsure = std::mem::take(&mut self.handoff.unsure);
        unsure.retain(|thread, one| {
            let Some(row) = self.handoff_of(thread) else {
                return one.id.is_none();
            };
            if one.id.is_none() && Some(&row.handoff_id) != one.before.as_ref() {
                one.id = Some(row.handoff_id.clone());
            }
            { one.id.as_ref() }.is_none_or(|id| *id == row.handoff_id && row.state == "departing")
        });
        self.handoff.unsure = unsure;
    }

    fn handoff_of(&self, thread: &str) -> Option<&Handoff> {
        self.view.shell.thread(thread)?.handoff.as_deref()
    }

    /// The machine that is being asked to take the open thread, before the server says so.
    #[must_use]
    pub fn asking_to_move(&self) -> Option<&str> {
        let label = self.handoff.moving.get(self.thread_id()?)?;
        let under_way = self.open_handoff().is_some_and(|one| one.state != "failed");
        (!under_way).then_some(label)
    }

    /// The open thread's move was sent and no answer came.
    #[must_use]
    pub fn move_unsure(&self) -> bool {
        let unsure = self
            .thread_id()
            .and_then(|thread| self.handoff.unsure.get(thread));
        let open = self.open_handoff().map(|one| &one.handoff_id);
        unsure.is_some_and(|one| one.id.as_ref() == open)
    }

    /// Linking and forgetting are shown once the server says this session may.
    #[must_use]
    pub fn may_link(&self) -> bool {
        self.handoff.may_link == Some(true)
    }

    /// Asks what this session may do, on every configuration that offers links.
    pub(super) fn check_move_session(&mut self) {
        if !self.links_offered() {
            return;
        }
        self.get_file(
            Source::Own(usage::SESSION.to_owned()),
            |_| None,
            |main, file| {
                // A check that failed says nothing, and the server refuses what may not be done.
                let session = file
                    .ok()
                    .and_then(|file| serde_json::from_slice::<serde_json::Value>(&file.bytes).ok());
                main.handoff.may_move = session.as_ref().map(handoff::may_move);
                main.handoff.may_link = session.as_ref().map(handoff::may_link);
            },
        );
    }

    /// The move of the open thread that has something to say.
    #[must_use]
    pub fn open_handoff(&self) -> Option<&Handoff> {
        let handoff = self.thread_row()?.handoff.as_deref()?;
        let closed =
            handoff.state == "failed" && self.handoff.dismissed.contains(&handoff.handoff_id);
        (!closed).then_some(handoff)
    }

    /// The open thread has left, or is leaving.
    #[must_use]
    pub fn handoff_closes_composer(&self) -> bool {
        self.open_handoff().is_some_and(Handoff::closes_composer)
    }

    #[must_use]
    pub fn cancelling_move(&self, handoff: &str) -> bool {
        self.handoff.cancelling.contains(handoff)
    }

    /// "Keep it here" for a move that waits for the turn to end.
    pub fn keep_here(&mut self, thread: &str, handoff: &str) {
        let id = handoff.to_owned();
        if !self.handoff.cancelling.insert(id.clone()) {
            return;
        }
        self.call(handoff::cancel(thread, handoff), move |main, answer| {
            main.handoff.cancelling.remove(&id);
            match answer {
                Ok(_) => {}
                Err(refusal) if unanswered(&refusal) => {
                    main.notify(
                        Notice::warning("No answer about keeping the thread here")
                            .text(LOOK)
                            .stays(),
                    );
                }
                Err(refusal) => {
                    main.notify(
                        Notice::error("Could not cancel the move")
                            .text(refusal_words(&refusal))
                            .stays(),
                    );
                }
            }
        });
    }

    /// Hidden here at once; clearing it on the server closes it for every client.
    pub fn dismiss_failed_move(&mut self, thread: &str, handoff: &str) {
        self.handoff.dismissed.insert(handoff.to_owned());
        self.call(handoff::cancel(thread, handoff), |_, _| {});
    }

    /// Asks which machines are linked. Every time the page is shown: asking probes them.
    pub(super) fn links_opened(&mut self) {
        self.links_left();
        if self.settings_page() != Some(Page::Links) {
            return;
        }
        self.handoff.listed += 1;
        let number = self.handoff.listed;
        self.call(handoff::list(), move |main, answer| {
            if main.handoff.listed != number {
                return;
            }
            main.handoff.links = Some(
                answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|answer| handoff::links(&answer)),
            );
        });
    }
}

impl App {
    /// The app is paired with this environment.
    #[must_use]
    pub fn paired_with(&self, environment_id: &str) -> bool {
        { self.machines.known.iter() }.any(|one| one.environment_id == environment_id)
    }

    /// Shows the moved thread where it went on.
    pub fn open_moved(&mut self, environment_id: &str, thread: &str, tx: &mut Tx) {
        self.switch_machine(environment_id, tx);
        if self.machines.current.as_deref() == Some(environment_id)
            && let Some(main) = self.main_mut()
        {
            main.open_thread(thread);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Server;

    #[test]
    fn pairing_again_says_of_each_thing_sent_that_no_answer_will_come() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.handoff.moving.insert("t".into(), "Tower".into());
        old.handoff.adopting.insert("t".into());
        let card = Card {
            sent: Some("t".into()),
            ..Card::default()
        };
        old.handoff.cards.insert("item".into(), card);
        old.notify(Notice::warning("Said before, and staying").stays());
        old.ask_link();
        if let Some(form) = &mut old.handoff.link.form {
            form.address.replace_text("https://anchor.example.test/x");
        }
        old.link_address_changed();
        if let Some(form) = &mut old.handoff.link.form {
            form.code.replace_text("CODE");
        }
        old.send_link();
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let said: Vec<_> = { new.notices_said().into_iter() }
            .map(|(_, title, _)| title)
            .collect();
        for title in [
            "No answer about moving a thread to Tower",
            "No answer about linking https://anchor.example.test",
            "No answer to what you said about moving a thread",
            "No answer about making a thread a normal thread",
            "Said before, and staying",
        ] {
            assert!(said.iter().any(|one| one == title), "{said:?}");
        }
    }
}

//! "Continue on another machine": the question, the move and its notice over the message field,
//! and the machines this server is linked with.

use std::collections::{HashMap, HashSet};

use rune::Tx;
use serde_json::Value;
use talia_native_client::background;
use talia_native_client::commits::refusal_words;
use talia_native_client::handoff::{self, Handoff, Known, Link, Project, Target, WithRepository};
use talia_native_client::shell::ThreadRow;
use talia_native_client::{NOT_REACHED, Refusal};

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main, handoff_request, linking, second_machine};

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
    /// The number of the last list of links that was asked for, and of the last that was answered.
    listed: u64,
    heard: u64,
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
    /// Moved threads being made normal ones.
    adopting: HashSet<String>,
    /// What goes on for the cards of agents' asks, by item, with their thread.
    pub(super) cards: HashMap<String, (String, handoff_request::Held)>,
    /// "Add to another machine", the question.
    pub add: Option<second_machine::Form>,
    /// The jobs of it that this screen is part of, and the answers that have come for them.
    pub(super) jobs: HashSet<u64>,
    /// Counts the connections made anew, and which of them the list of clones is from.
    pub(super) connections: u64,
    pub(super) clones_heard: u64,
    pub(super) answers: Vec<second_machine::Answer>,
    /// Threads moved from here that have arrived, by machine, until [`App::relay_adoptions`]
    /// takes them over there.
    arrived: Vec<(String, String)>,
}

/// The question of where a thread goes on.
pub struct Dialog {
    pub thread: String,
    pub title: String,
    number: u64,
    /// The environment the user chose.
    pub picked: Option<String>,
    /// The project the user chose, with the machine it is on: going over another machine and back
    /// does not lose it.
    project: Option<(String, String)>,
    /// The list of projects there is open.
    pub listing: bool,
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
        handoff::chosen(self.listed(), self.picked.as_deref())
    }

    /// The project that the user chose on the machine that is chosen.
    #[must_use]
    pub fn picked_project(&self) -> Option<&str> {
        let (machine, project) = self.project.as_ref()?;
        let here = self.chosen()?.environment_id == *machine;
        here.then_some(project.as_str())
    }

    /// What a press of "Move" would send: the machine, and the project where one must be named.
    /// None while something is left to choose, or what goes along is still being read.
    #[must_use]
    pub fn ready<'a>(&'a self, known: &'a Known) -> Option<(&'a Target, Option<&'a str>)> {
        self.along.as_ref()?;
        let target = self.chosen()?;
        if !target.project_selection_required {
            return Some((target, target.project_id.as_deref()));
        }
        let project = target.project(known, self.picked_project())?;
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
        offered.then(|| !row.is_running() && !self.handoff.moving.contains_key(&row.id))
    }

    /// Whether the warning of a strained machine offers "Move": the server says what blocks a
    /// move (`hostReportsMoveBlockers`), and nothing blocks this one now (`threadCanMoveNow`).
    #[must_use]
    pub(crate) fn can_move_now(&self, row: &ThreadRow) -> bool {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        let mut tasks = row.background.iter().flat_map(|tasks| tasks.iter());
        capabilities["threadHandoffBlocked"] == true
            && self.continue_elsewhere(row) == Some(true)
            && !row.move_blocked
            && !tasks.any(|task| task.kind == Some(background::Kind::Subagent))
    }

    pub fn ask_move(&mut self, thread: &str) {
        let Some(row) = self.view.shell.thread(thread) else {
            return;
        };
        let (title, cwd) = (row.title.clone(), row.cwd.clone());
        self.close_menu();
        // The menu that asked, pressed or keyed, would lie over the question and take the first
        // press and Escape.
        self.close_row_menu();
        self.handoff.asked += 1;
        let number = self.handoff.asked;
        self.handoff.dialog = Some(Dialog {
            thread: thread.to_owned(),
            title,
            number,
            picked: None,
            project: None,
            listing: false,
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

    /// The thread's title, for a notice about it.
    pub(super) fn named_thread(&self, thread: &str) -> String {
        let title = self.view.shell.thread(thread).map(|row| row.title.clone());
        title.map_or_else(|| "a thread".to_owned(), |title| format!("“{title}”"))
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

    /// An answer to `threadHandoff.start`.
    pub(super) fn note_arrival(&mut self, answer: &Result<Value, Refusal>) {
        let Ok(moved) = answer else { return };
        if moved["state"] != "departed" {
            return;
        }
        let there = moved["environmentId"]
            .as_str()
            .zip(moved["threadId"].as_str());
        if let Some((environment, thread)) = there {
            let arrived = (environment.to_owned(), thread.to_owned());
            self.handoff.arrived.push(arrived);
        }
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
            dialog.listing = false;
        }
    }

    /// Opens the list of projects there, or closes it.
    pub fn list_projects_there(&mut self, open: bool) {
        if let Some(dialog) = &mut self.handoff.dialog {
            dialog.listing = open;
        }
    }

    pub fn pick_project_there(&mut self, project: &str) {
        if let Some(dialog) = &mut self.handoff.dialog {
            let machine = dialog.chosen().map(|one| one.environment_id.clone());
            dialog.project = machine.map(|machine| (machine, project.to_owned()));
            dialog.listing = false;
        }
    }

    /// The projects of this server, for a thread of another one.
    pub(super) fn projects_for_moves(&self) -> Vec<WithRepository> {
        let projects = self.view.shell.projects.iter().map(|one| {
            let project = Project {
                id: one.id.clone(),
                title: one.title.clone(),
                workspace_root: one.workspace_root.clone(),
            };
            let repository = one.repository_identity.as_ref();
            (project, repository.map(|one| one.canonical_key.clone()))
        });
        projects.collect()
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
        let adoptions = self.handoff.adopting.iter().map(|thread| {
            let title = self.named_thread(thread);
            warning(format!("No answer about making {title} a normal thread"))
        });
        let asked = self.handoff.cards.values().filter(|(_, held)| held.busy());
        let cards = asked.map(|(thread, _)| {
            let title = self.named_thread(thread);
            warning(format!(
                "No answer to the card about moving {title} will come"
            ))
        });
        let moves = moves.chain(adoptions).chain(cards);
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

    /// Asks what this session may do, on every configuration that offers links. One that
    /// does not turns the cards off and takes linking away.
    pub(super) fn check_move_session(&mut self) {
        let offered = self.links_offered();
        if !offered {
            self.handoff.may_link = None;
        }
        self.each_pane(|main| main.offer_handoff_cards(offered));
        if !offered {
            return;
        }
        self.with_session(|main, session| {
            // A check that failed says nothing, and the server refuses what may not be done.
            main.handoff.may_move = session.as_ref().map(handoff::may_move);
            main.handoff.may_link = session.as_ref().map(handoff::may_link);
            // A card that was asked about before this may link now.
            if main.may_link() && main.shows_handoff_card() {
                main.ask_card_links();
                main.each_pane(Self::relink_handoffs);
            }
        });
    }

    /// Links are offered and this session is not known to lack the right (`canMoveThreadsAtom`).
    #[must_use]
    pub fn may_move_threads(&self) -> bool {
        self.links_offered() && self.handoff.may_move != Some(false)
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
        if self.own_settings_page() != Some(Page::Links) {
            return;
        }
        self.ask_links();
    }

    /// Asks which machines are linked. The server tries each of them.
    pub(crate) fn ask_links(&mut self) {
        self.handoff.listed += 1;
        let number = self.handoff.listed;
        self.call(handoff::list(), move |main, answer| {
            if main.handoff.listed == number {
                main.handoff.heard = number;
                main.handoff.links = Some(
                    answer
                        .map_err(|refusal| refusal_words(&refusal))
                        .and_then(|answer| handoff::links(&answer)),
                );
            }
        });
    }

    /// The same for a dialog that links, which counts only what is told from then on: the number to
    /// give to [`Main::links_since`].
    pub(super) fn ask_links_for_dialog(&mut self) -> u64 {
        self.ask_links();
        self.handoff.listed
    }

    /// The links as they were told since the question `asked`.
    pub(super) fn links_since(&self, asked: u64) -> Option<&Result<Vec<Link>, String>> {
        { self.handoff.links.as_ref() }.filter(|_| self.handoff.heard >= asked)
    }

    /// For scenes: the server says the links again as they are.
    pub(crate) fn same_links(&mut self) {
        self.handoff.heard = self.handoff.listed;
    }
}

impl App {
    /// What this app knows of where a thread of `main` could go.
    #[must_use]
    pub fn known_for_moves(&self, main: &Main, thread: &str) -> Known {
        let shell = &main.view.shell;
        let source = shell.thread(thread).and_then(|row| {
            let mut projects = shell.projects.iter();
            projects.find(|one| one.id == row.project_id)
        });
        let repository = source.and_then(|one| one.repository_identity.as_ref());
        let machines = self.all_screens();
        Known {
            repository: repository.map(|one| one.canonical_key.clone()),
            machines: machines
                .map(|(id, there)| (id.to_owned(), there.projects_for_moves()))
                .collect(),
        }
    }

    /// Starts the move the pressed button named, if the question still asks for just that.
    pub fn start_move(&mut self, thread: &str, environment: &str, project: Option<&str>) {
        let Some(main) = self.main() else { return };
        let Some(dialog) = &main.handoff.dialog else {
            return;
        };
        let known = self.known_for_moves(main, thread);
        let ready = dialog.ready(&known).filter(|(target, chosen)| {
            dialog.thread == thread && target.environment_id == environment && *chosen == project
        });
        let Some(label) = ready.map(|(target, _)| target.label.clone()) else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.close_move_question();
            main.move_to(thread, environment, &label, project);
        }
    }

    /// The app is paired with this environment.
    #[must_use]
    pub fn paired_with(&self, environment_id: &str) -> bool {
        { self.machines.known.iter() }.any(|one| one.environment_id == environment_id)
    }

    /// The user who moved a thread makes it theirs where it landed, when this app has its own
    /// connection there (`peerLinks.ts`, `start`); else the thread offers that itself. A failure
    /// says nothing, as there, but for a session that may not. True when something was sent.
    pub(super) fn relay_adoptions(&mut self) -> bool {
        let mut arrived = Vec::new();
        for server in self.all_servers() {
            if let Some(main) = self.server_mut(&server) {
                arrived.append(&mut main.handoff.arrived);
            }
        }
        let mut sent = false;
        for (environment, thread) in arrived {
            if let Some(there) = self.server_mut(&environment) {
                there.call(handoff::adopt(&thread), |main, answer| {
                    if let Err(refusal) = answer {
                        main.say_denied("Could not make it a normal thread", &refusal);
                    }
                });
                sent = true;
            }
        }
        sent
    }

    /// Shows the moved thread where it went on.
    pub fn open_moved(&mut self, environment_id: &str, thread: &str, tx: &mut Tx) {
        // Opened there and then shown: what that server had open is no stop of Back.
        self.open_there(environment_id, tx, |main| main.open_thread(thread));
        // One that has no screen yet is switched to first.
        self.go_to_machine(environment_id, tx);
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
            "No answer about making a thread a normal thread",
            "Said before, and staying",
        ] {
            assert!(said.iter().any(|one| one == title), "{said:?}");
        }
    }
}

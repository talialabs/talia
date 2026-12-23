//! "Continue on another machine": the question, the move and its notice over the message field,
//! and the machines this server is linked with.

use std::collections::HashSet;

use rune::Tx;
use talia_native_client::commits::refusal_words;
use talia_native_client::handoff::{self, Handoff, Link, Target};
use talia_native_client::shell::ThreadRow;

use super::settings::Page;
use super::{App, Main, links};

#[derive(Default)]
pub struct State {
    pub dialog: Option<Dialog>,
    /// Linking one and forgetting one.
    pub link: links::State,
    /// The linked machines as last listed, or why they could not be.
    pub links: Option<Result<Vec<Link>, String>>,
    /// Which question or list an answer belongs to.
    asked: u64,
    /// The list of links under way.
    listed: u64,
    /// Moves this app sent that have no answer yet, by thread.
    moving: HashSet<String>,
    /// Failed moves that were closed here, by their id.
    dismissed: HashSet<String>,
    /// Waiting moves being called off, by their id.
    cancelling: HashSet<String>,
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
    /// The branch and the changes that go with the thread.
    pub along: Vec<String>,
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

    /// What a press of "Move" would send: the machine, and the project where one must be named.
    /// None while something is left to choose.
    #[must_use]
    pub fn ready(&self) -> Option<(&Target, Option<&str>)> {
        let target = self.chosen()?;
        if !target.project_selection_required {
            return Some((target, None));
        }
        let choices = target.project_choices.as_deref().unwrap_or_default();
        let project = choices
            .iter()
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
            && Handoff::may_start(row.handoff.as_deref());
        offered.then(|| !row.state.is_running() && !self.handoff.moving.contains(&row.id))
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
            along: Vec::new(),
        });
        self.call(handoff::options(thread), move |main, answer| {
            if let Some(dialog) = main.move_question(number) {
                dialog.targets = Some(
                    answer
                        .map(|answer| handoff::targets(&answer))
                        .map_err(|refusal| refusal_words(&refusal)),
                );
            }
        });
        if !cwd.is_empty() {
            self.call(handoff::status(&cwd), move |main, answer| {
                if let (Some(dialog), Ok(status)) = (main.move_question(number), answer) {
                    dialog.along = handoff::goes_along(&status);
                }
            });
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
        let (title, label) = (dialog.title.clone(), label.unwrap_or_default());
        self.handoff.dialog = None;
        self.notice = None;
        self.handoff.moving.insert(thread.to_owned());
        let call = handoff::start(thread, environment, project);
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            main.handoff.moving.remove(&thread);
            let Err(refusal) = answer else { return };
            // The thread's own notice says it, where it has one.
            let said = main
                .view
                .shell
                .thread(&thread)
                .and_then(|row| row.handoff.as_deref())
                .is_some_and(|handoff| handoff.state == "failed");
            if !said {
                main.notice = Some(format!(
                    "Could not move “{title}” to {label}: {}",
                    refusal_words(&refusal)
                ));
            }
        });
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
            if let Err(refusal) = answer {
                main.notice = Some(format!(
                    "Could not cancel the move: {}",
                    refusal_words(&refusal)
                ));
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
                    .map(|answer| handoff::links(&answer))
                    .map_err(|refusal| refusal_words(&refusal)),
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

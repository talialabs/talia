//! The question before a project's own worktree commands run: nothing of a new worktree
//! thread is sent before it is answered.

use rune::Tx;
use talia_native_client::attached::Source;
use talia_native_client::starts::approval::{self, Command};
use talia_native_client::usage;

use super::Main;
use crate::app::notices::Notice;
use crate::app::ways::{Then, Written};

#[derive(Default)]
pub struct State {
    /// The starts that wait, one per thread, the oldest first: two panes can each have one.
    asking: Vec<Asking>,
    /// The thread and project that may start without the question: set for that one press.
    cleared: Option<(String, String)>,
    /// How many questions there were: an answer reaches only its own.
    number: u64,
}

/// One start that waits.
struct Asking {
    number: u64,
    thread: String,
    project: String,
    title: String,
    then: Option<Then>,
    /// What was to be sent. A change to it takes the send back.
    message: Written,
    step: Step,
}

enum Step {
    Reading,
    /// The dialog shows these, and a yes sends these.
    Asked(Vec<Command>),
    Approving,
    /// Nothing is left to ask: the next frame sends.
    Ready,
}

/// What the dialog says.
pub struct Question<'a> {
    pub number: u64,
    pub project: &'a str,
    pub commands: &'a [Command],
}

impl Main {
    /// True when the start of a new worktree thread is not to be made now: its project's
    /// commands are read first, and asked about where nobody has approved them.
    pub(crate) fn asks_commands_first(
        &mut self,
        thread: &str,
        project: &str,
        then: Option<Then>,
    ) -> bool {
        let state = &mut self.starts.approval;
        let same = |one: &(String, String)| one.0 == thread && one.1 == project;
        if state.cleared.as_ref().is_some_and(same) {
            state.cleared = None;
            return false;
        }
        if state.asking.iter().any(|one| one.thread == thread) {
            return true;
        }
        state.number += 1;
        let number = state.number;
        let title = self.view.shell.projects.iter();
        let title = { title }
            .find(|one| one.id == project)
            .map(|one| one.title.clone())
            .unwrap_or_default();
        let asking = Asking {
            number,
            thread: thread.to_owned(),
            project: project.to_owned(),
            title,
            then,
            message: self.written_for(thread),
            step: Step::Reading,
        };
        self.starts.approval.asking.push(asking);
        self.call(approval::read(project), move |main, answer| {
            // The server refuses what is not approved either way, so a read that fails lets the
            // send go on to that answer.
            let commands = answer.map(|answer| approval::unapproved(&answer));
            main.commands_read(number, commands.unwrap_or_default());
        });
        true
    }

    /// The new thread is being sent for what was answered about its project's commands.
    pub(crate) fn commands_cleared(&self, thread: &str) -> bool {
        let cleared = self.starts.approval.cleared.as_ref();
        cleared.is_some_and(|one| one.0 == thread)
    }

    /// The question `number` names, if it is still the one.
    fn asking(&mut self, number: u64) -> Option<&mut Asking> {
        let mut asking = self.starts.approval.asking.iter_mut();
        asking.find(|one| one.number == number)
    }

    /// The start `number` waits no longer.
    fn take_question(&mut self, number: u64) -> Option<Asking> {
        let asking = &mut self.starts.approval.asking;
        let at = asking.iter().position(|one| one.number == number)?;
        Some(asking.remove(at))
    }

    fn commands_read(&mut self, number: u64, commands: Vec<Command>) {
        let allowed = approval::policy_allows(self.server_config().value());
        let Some(asking) = self.asking(number) else {
            return;
        };
        if commands.is_empty() || !allowed {
            asking.step = Step::Ready;
            return;
        }
        let session = Source::Own(usage::SESSION.to_owned());
        self.get_file(
            session,
            |_| None,
            move |main, file| {
                // A check that failed says nothing, and the server refuses what may not be done.
                let session = file
                    .ok()
                    .and_then(|file| serde_json::from_slice::<serde_json::Value>(&file.bytes).ok());
                if session.is_none_or(|session| approval::may_approve(&session)) {
                    if let Some(asking) = main.asking(number) {
                        asking.step = Step::Asked(commands);
                    }
                } else {
                    main.drop_question(number, approval::NOT_ALLOWED.to_owned());
                }
            },
        );
    }

    /// Nothing is sent, and the thread says why.
    fn drop_question(&mut self, number: u64, why: String) {
        if let Some(asking) = self.take_question(number) {
            self.say_of(&asking.thread, why);
        }
    }

    /// The dialog that is open: the oldest question whose new thread is on the screen.
    #[must_use]
    pub fn commands_question(&self) -> Option<Question<'_>> {
        let mut asked = self.starts.approval.asking.iter();
        let asked = asked.find_map(|one| match &one.step {
            Step::Asked(commands) if self.pane_of(&one.thread).is_some() => Some((one, commands)),
            _ => None,
        });
        asked.map(|(asking, commands)| Question {
            number: asking.number,
            project: &asking.title,
            commands,
        })
    }

    /// The start of the open thread waits for this question.
    #[must_use]
    pub fn asks_commands(&self) -> bool {
        let mut asking = self.starts.approval.asking.iter();
        asking.any(|one| self.thread_id() == Some(one.thread.as_str()))
    }

    /// "Approve and continue" on the question `number`.
    pub fn approve_commands(&mut self, number: u64) {
        let Some(asking) = self.asking(number) else {
            return;
        };
        let Step::Asked(commands) = &asking.step else {
            return;
        };
        let call = approval::approve(&asking.project, commands);
        asking.step = Step::Approving;
        self.call(call, move |main, answer| match answer {
            Ok(_) => {
                if let Some(asking) = main.asking(number) {
                    asking.step = Step::Ready;
                }
            }
            Err(refusal) if refusal.text.is_empty() => {
                main.drop_question(number, approval::FAILED.to_owned());
            }
            Err(refusal) => main.drop_question(number, refusal.text),
        });
    }

    /// "Cancel": nothing is sent, and the words stay in the field.
    pub fn cancel_commands(&mut self, number: u64) {
        self.take_question(number);
    }

    /// Sends the start that has nothing left to ask. True when something happened.
    pub(crate) fn send_approved(&mut self, tx: &mut Tx) -> bool {
        let mut asking = self.starts.approval.asking.iter();
        let ready = asking.find(|one| matches!(one.step, Step::Ready));
        let number = ready.map(|one| one.number);
        let Some(asking) = number.and_then(|number| self.take_question(number)) else {
            return false;
        };
        match self.pane_of(&asking.thread) {
            Some(pane) => {
                self.in_pane(pane, |main| main.send_asked(asking, tx));
            }
            // A new thread is started from its own page only.
            None => {
                let thread = asking.thread;
                self.notify(
                    Notice::warning("Not sent")
                        .text("You left the new thread before it was sent.")
                        .action("Open draft", move |main| main.open_thread(&thread))
                        .action_goes(),
                );
            }
        }
        true
    }

    fn send_asked(&mut self, asking: Asking, tx: &mut Tx) {
        // A draft that an earlier launch turned into a thread meanwhile would send the words
        // as its next message.
        let draft = self.new_draft().is_some() || self.chooses_new_worktree();
        if !draft || self.written_for(&asking.thread) != asking.message {
            self.say_of(&asking.thread, approval::CHANGED.to_owned());
            return;
        }
        self.starts.approval.cleared = Some((asking.thread, asking.project));
        self.send_then(tx, false, asking.then);
        // It holds for this press only.
        self.starts.approval.cleared = None;
    }
}

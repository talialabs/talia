//! "Current checkout" or "New worktree" for a started thread that has no message yet
//! (`canOverrideServerThreadEnvMode` in `ChatView.tsx`). The choice is held while the app runs,
//! as the web app holds it while its page is open. A new worktree starts from the thread's branch,
//! and the first message makes it (`orchestration.launchThread` with `reuseExistingThread`).

use std::collections::{HashMap, HashSet, VecDeque};

use rune::Tx;
use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::send::{Outgoing, with_sources};
use talia_native_client::shell::ThreadRow;
use talia_native_client::threads::{self as start, Launch, Workspace};
use talia_native_client::turns::plan;
use talia_native_client::{Call, NOT_REACHED, commands};

use super::Main;
use super::came_back::{Part, shows};
use super::ways::Then;

#[derive(Default)]
pub(crate) struct State {
    /// The threads for which "New worktree" is chosen.
    worktree: HashSet<String>,
    /// The first messages that are on their way with a new worktree, by thread.
    sending: HashMap<String, Pending>,
}

struct Pending {
    message: Outgoing,
    /// The launch itself has gone out, so the server may have the message.
    launched: bool,
}

/// Where to go once the message is away (`Main::step_after`).
type Step = Option<(String, Option<String>)>;

impl Main {
    /// "New worktree" is chosen for this thread, and it can still move: what is not known yet of
    /// the thread does not undo the choice, so that its message never goes to the checkout.
    pub(super) fn waits_for_worktree(&self, row: &ThreadRow) -> bool {
        self.started.worktree.contains(&row.id) && can_move(row)
    }

    /// The open thread can still be moved to a worktree of its own.
    #[must_use]
    pub fn offers_workspace_choice(&self) -> bool {
        let chosen = self
            .thread_id()
            .is_some_and(|thread| self.started.worktree.contains(thread));
        self.new_draft().is_none()
            && self.thread_row().is_some_and(can_move)
            && self.thread().map_or(chosen, |view| {
                view.items.is_empty() && view.rewind.thread.active_provider_thread_id.is_none()
            })
            && !self.git_is_not_ours()
            && self.git().map_or(chosen, |status| status.is_repo)
    }

    #[must_use]
    pub fn chooses_new_worktree(&self) -> bool {
        self.offers_workspace_choice()
            && self
                .thread_id()
                .is_some_and(|thread| self.started.worktree.contains(thread))
    }

    /// "New worktree" is chosen for a thread whose row is not here, so nobody can say where its
    /// message would run.
    pub(super) fn awaits_row(&self, thread: &str) -> bool {
        self.started.worktree.contains(thread) && self.thread_row().is_none()
    }

    /// The first message of this thread is on its way with a new worktree.
    pub(super) fn is_launching_worktree(&self, thread: &str) -> bool {
        self.started.sending.contains_key(thread)
    }

    pub fn choose_started_workspace(&mut self, worktree: bool) {
        if let Some(thread) = self.thread_id().map(str::to_owned)
            && !self.is_launching_worktree(&thread)
        {
            if worktree {
                self.started.worktree.insert(thread);
            } else {
                self.started.worktree.remove(&thread);
            }
        }
        self.close_menu();
    }

    /// Sends the first message of the open thread into a new worktree, and then goes where `step`
    /// says.
    pub(super) fn launch_started(
        &mut self,
        thread: String,
        then: Option<Then>,
        step: Step,
        tx: &mut Tx,
    ) -> bool {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.notice = Some("Not sent. Not connected.".into());
            return true;
        }
        let Some(row) = self.view.shell.thread(&thread).cloned() else {
            return true;
        };
        let base = row.branch.clone();
        let Some(base) = base.or_else(|| self.branch().map(str::to_owned)) else {
            self.notice = Some("Select a base branch before sending in New worktree mode.".into());
            return true;
        };
        let model = Some(self.sent_selection(&row)).filter(|one| !one.model.is_empty());
        let Some(model) = model else {
            self.notice = Some("Choose a model first.".into());
            return true;
        };
        // A project's own commands set a new worktree up only once a person has approved them.
        if self.asks_commands_first(&thread, &row.project_id, then) {
            return true;
        }
        let access = self.access_of(&row);
        let config = self.server_config().value();
        let from_origin = start::defaults(config, &row.project_id, &row.root, true).from_origin;
        let text = self.message_to_send();
        self.leave_quotes();
        let text = self.take_reply(&thread, text);
        let context = self.with_thread_context(self.message_context(&thread, &text), &text);
        let pictures = self.field.take(&thread);
        let launch = Launch {
            context,
            group: None,
            thread: thread.clone(),
            message: self.new_id("message"),
            project: row.project_id.clone(),
            text,
            model,
            access: access.to_owned(),
            workspace: Workspace::Worktree { base, from_origin },
            files: self.take_files(&thread),
            pictures,
            reuse: true,
        };
        // The launch takes neither of a thread that is there: they are set before it.
        let mut before = VecDeque::new();
        if access != crate::field::mode(row.access) {
            let id = self.new_id("command");
            before.push_back(commands::access(&id, &thread, access));
        }
        if row.plan_mode {
            let id = self.new_id("command");
            before.push_back(plan::leave_plan_mode(&id, &thread));
        }
        let message = Outgoing {
            id: launch.message.clone(),
            text: launch.text.clone(),
            pictures: launch.pictures.clone(),
            files: launch.files.clone(),
            context: launch.context.clone(),
            ..Outgoing::default()
        };
        // Kept on disk until the server answers.
        self.sending(&thread, &message);
        self.show_sent(&thread, &message);
        let pending = Pending {
            message,
            launched: false,
        };
        self.started.sending.insert(thread.clone(), pending);
        self.watch_setup();
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        self.doubts.remove(&thread);
        self.came_back.remove(&thread);
        self.forget_gone_draft(&thread);
        self.stay();
        tx.scroll_to_bottom(self.scroll_key());
        self.prepare_started(launch, before);
        self.take_step(step);
        true
    }

    /// The commands the thread needs first, one after another, then the pictures, then the launch.
    fn prepare_started(&mut self, launch: Launch, mut before: VecDeque<Value>) {
        if let Some(command) = before.pop_front() {
            self.call(Call::command(command), move |main, answer| match answer {
                Ok(_) => main.prepare_started(launch, before),
                Err(refusal) => main.started_back(&launch.thread, &refusal.text, false),
            });
            return;
        }
        if launch.pictures.is_empty() {
            self.send_started(launch, json!([]));
            return;
        }
        let payload = start::persist(&launch.thread, &launch.message, &launch.pictures);
        let call = Call::change("assets.persistChatAttachments", payload);
        self.call(call, move |main, answer| match answer {
            Ok(answer) => main.send_started(launch, answer["attachments"].clone()),
            Err(refusal) => main.started_back(&launch.thread, &refusal.text, false),
        });
    }

    fn send_started(&mut self, launch: Launch, attachments: Value) {
        let Some(pending) = self.started.sending.get_mut(&launch.thread) else {
            return;
        };
        pending.launched = true;
        let command = self.new_id("command");
        let attachments = with_sources(attachments, &launch.pictures);
        let title = start::title(&launch.text, launch.pictures.len());
        let payload = launch.payload(&command, &title, attachments);
        // Sent again after a broken connection with its `commandId`, as a new thread's.
        let call = Call::change("orchestration.launchThread", payload).repeatable();
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                main.started_taken(&launch.thread, answer["sequence"].as_i64());
            }
            Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                let view = main.thread().filter(|view| view.id == launch.thread);
                if view.is_some_and(|view| shows(view, &launch.message)) {
                    main.started_taken(&launch.thread, Some(0));
                } else {
                    main.started_back(&launch.thread, &refusal.text, true);
                }
            }
            Err(refusal) => main.started_back(&launch.thread, &refusal.text, false),
        });
    }

    /// The server has the message.
    fn started_taken(&mut self, thread: &str, sequence: Option<i64>) {
        let Some(pending) = self.started.sending.remove(thread) else {
            return;
        };
        self.started.worktree.remove(thread);
        self.sending_ended(thread, &pending.message);
        self.sent_answered(thread, &pending.message.id, sequence);
    }

    /// The message is the field's again. `maybe_arrived`: the server may have it all the same.
    fn started_back(&mut self, thread: &str, reason: &str, maybe_arrived: bool) {
        let Some(Pending { message, .. }) = self.started.sending.remove(thread) else {
            return;
        };
        self.sending_ended(thread, &message);
        self.forget_sent(thread);
        let before = self.field_words(thread);
        let doubted = self.may_have_arrived(thread);
        let part = Part::of(&message, false);
        self.field.give_back(thread, message.pictures);
        self.give_files_back(thread, message.files);
        self.put_back(thread, message.text);
        if maybe_arrived {
            // It leaves the field again if the thread shows it after all.
            self.came_back(thread, part, before, doubted);
        }
        self.say_not_sent(thread, reason, maybe_arrived);
    }

    /// What was on its way on a screen this one takes the place of: its answer went with it.
    pub(super) fn return_started(&mut self) {
        let waiting: Vec<(String, bool)> = { self.started.sending.iter() }
            .map(|(thread, pending)| (thread.clone(), pending.launched))
            .collect();
        for (thread, launched) in waiting {
            let why = match launched {
                true => "The server had not confirmed it.",
                false => "It had not gone out yet.",
            };
            self.started_back(&thread, why, launched);
        }
    }
}

/// Still in the project's own folder, with nothing run yet.
fn can_move(row: &ThreadRow) -> bool {
    !row.worktree && row.runs_under.is_none() && row.run.requested.is_none()
}

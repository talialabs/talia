//! "Current checkout" or "New worktree" for a started thread that has no message yet
//! (`canOverrideServerThreadEnvMode` in `ChatView.tsx`). The choice is held while the app runs,
//! as the web app holds it while its page is open. A new worktree starts from the thread's branch,
//! and the first message makes it (`orchestration.launchThread` with `reuseExistingThread`).

use std::collections::HashSet;

use rune::Tx;
use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::send::{Outgoing, with_sources};
use talia_native_client::threads::{self as start, Launch, Workspace};
use talia_native_client::{Call, NOT_REACHED};

use super::Main;
use super::notices::Notice;
use super::ways::Then;

#[derive(Default)]
pub(crate) struct State {
    /// The threads for which "New worktree" is chosen.
    worktree: HashSet<String>,
    /// Those whose first message is on its way with a new worktree.
    sending: HashSet<String>,
}

impl Main {
    /// The open thread can still be moved to a worktree of its own.
    #[must_use]
    pub fn offers_workspace_choice(&self) -> bool {
        self.new_draft().is_none()
            && self.thread_row().is_some_and(|row| {
                !row.worktree && row.runs_under.is_none() && row.run.requested.is_none()
            })
            && self.thread().is_some_and(|view| {
                view.items.is_empty() && view.rewind.thread.active_provider_thread_id.is_none()
            })
            && !self.git_is_not_ours()
            && self.git().is_some_and(|status| status.is_repo)
    }

    #[must_use]
    pub fn chooses_new_worktree(&self) -> bool {
        self.offers_workspace_choice()
            && self
                .thread_id()
                .is_some_and(|thread| self.started.worktree.contains(thread))
    }

    pub fn choose_started_workspace(&mut self, worktree: bool) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            if worktree {
                self.started.worktree.insert(thread);
            } else {
                self.started.worktree.remove(&thread);
            }
        }
        self.close_menu();
    }

    /// Sends the first message of the open thread into a new worktree.
    pub(super) fn launch_started(
        &mut self,
        thread: String,
        then: Option<Then>,
        tx: &mut Tx,
    ) -> bool {
        if self.started.sending.contains(&thread) {
            return true;
        }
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
        let Some((model, access)) = model.zip(self.access()) else {
            self.notice = Some("Choose a model first.".into());
            return true;
        };
        // A project's own commands set a new worktree up only once a person has approved them.
        if self.asks_commands_first(&thread, &row.project_id, then) {
            return true;
        }
        let config = self.server_config().value();
        let from_origin = start::defaults(config, &row.project_id, &row.root, true).from_origin;
        let text = self.message_to_send();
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
        self.started.sending.insert(thread.clone());
        self.show_sent(
            &thread,
            &Outgoing {
                id: launch.message.clone(),
                text: launch.text.clone(),
                pictures: launch.pictures.clone(),
                files: launch.files.clone(),
                context: launch.context.clone(),
                ..Outgoing::default()
            },
        );
        self.watch_setup();
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        self.doubts.remove(&thread);
        self.forget_gone_draft(&thread);
        self.stay();
        tx.scroll_to_bottom(self.scroll_key());
        if launch.pictures.is_empty() {
            self.send_started(launch, json!([]));
            return true;
        }
        let payload = start::persist(&launch.thread, &launch.message, &launch.pictures);
        let call = Call::change("assets.persistChatAttachments", payload);
        self.call(call, move |main, answer| match answer {
            Ok(answer) => main.send_started(launch, answer["attachments"].clone()),
            Err(refusal) => main.started_refused(launch, &refusal.text),
        });
        true
    }

    fn send_started(&mut self, launch: Launch, attachments: Value) {
        let command = self.new_id("command");
        let attachments = with_sources(attachments, &launch.pictures);
        let title = start::title(&launch.text, launch.pictures.len());
        let payload = launch.payload(&command, &title, attachments);
        // Sent again after a broken connection with its `commandId`, as a new thread's.
        let call = Call::change("orchestration.launchThread", payload).repeatable();
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                main.started.sending.remove(&launch.thread);
                main.started.worktree.remove(&launch.thread);
                let sequence = answer["sequence"].as_i64();
                main.sent_answered(&launch.thread, &launch.message, sequence);
            }
            Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                let why = "Not known yet whether it arrived. Look before you send it again.";
                main.started_refused(launch, why);
            }
            Err(refusal) => main.started_refused(launch, &refusal.text),
        });
    }

    /// The message is the field's again.
    fn started_refused(&mut self, launch: Launch, reason: &str) {
        let thread = launch.thread;
        self.started.sending.remove(&thread);
        self.forget_sent(&thread);
        self.field.give_back(&thread, launch.pictures);
        self.give_files_back(&thread, launch.files);
        self.put_back(&thread, launch.text);
        self.notify(Notice::error("Message not sent").text(reason.to_owned()));
    }
}

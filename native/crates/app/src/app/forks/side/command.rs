//! `/side` and `/btw` in a thread's message field: the side chat they start, with the rest as its
//! first message (`useComposerSend`, `useSideChat`).

use talia_native_client::connection::State as Connection;
use talia_native_client::places::Pick;
use talia_native_client::send::Outgoing;
use talia_native_client::side;
use talia_native_client::threads::setup::Phase;

use crate::app::Main;

/// The first message of a side chat that is being made.
pub struct First {
    /// As it goes to the side chat.
    message: Outgoing,
    /// As it goes back into the field it was written in, when it cannot go.
    typed: Outgoing,
}

impl Main {
    /// Why the open thread's worktree holds side chats back, if it does.
    pub(super) fn side_waits_for_worktree(&self) -> Option<&'static str> {
        let row = self.thread_row()?;
        let (setup, _) = self.setup_card()?;
        (!row.worktree && setup.phase != Phase::Done)
            .then_some("Available once the thread's worktree is set up.")
    }

    /// Why `/side` typed here starts nothing.
    fn side_command_barred(&self) -> Option<&'static str> {
        let listed = { self.thread_id() }.and_then(|id| self.view.shell.thread(id));
        let own = listed.filter(|row| row.kin.side_chat || row.kin.agent);
        if own.is_some() {
            return self.side_chat_unavailable();
        }
        let config = self.server_config();
        let server = &config.value()["environment"];
        if server.is_null() {
            return Some("Side chats are not ready yet. Try again in a moment.");
        }
        if server["capabilities"]["sideChats"] != true {
            return Some("Update this environment's server to use side chats.");
        }
        self.side_chat_unavailable()
    }

    /// What the menu says of `/side` and `/btw`: nothing where they are not offered, else why
    /// they cannot be used just now.
    pub(crate) fn side_commands(&self) -> Option<Option<&'static str>> {
        let id = self.thread_id()?;
        let row = self.view.shell.thread(id)?;
        let offered = self.side_chats_offered() && !row.kin.side_chat && !row.kin.agent;
        offered.then(|| self.side_waits_for_worktree())
    }

    /// A row of the menu that cannot be used just now.
    pub(crate) fn side_barred(&self, pick: &Pick) -> bool {
        matches!(pick, Pick::Command(name) if name == "side" || name == "btw")
            && matches!(self.side_commands(), Some(Some(_)))
    }

    /// The message field is sent with `/side` as its whole message. True when nothing else is to
    /// be done with it.
    pub(crate) fn side_command(&mut self) -> bool {
        let words = self.draft_words();
        let Some(prompt) = side::parse(&words) else {
            return false;
        };
        let Some(parent) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        let answering = self.asking.is_some();
        if let Some(why) = self.side_command_barred() {
            // Where side chats cannot be, the words are still an answer to a question.
            if !answering {
                self.notice = Some(format!("Side chat not started. {why}"));
            }
            return !answering;
        }
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.notice =
                Some("Not connected: message not sent. Try again once it is connected.".to_owned());
            return true;
        }
        if self.side_under_way() {
            self.notice = Some(
                "Still sending your previous message. Send again once it goes through or fails."
                    .to_owned(),
            );
            return true;
        }
        // As for any message: none goes while the files are on their way, or from a thread that
        // moves.
        let held = self.handoff_closes_composer()
            || self.missing_folder().is_some()
            || self.open_clone().is_some();
        // While a question is asked the attachments are the waiting message's, not these words'.
        if !answering {
            self.renew_files();
        }
        if held || !answering && !self.files_ready() {
            return true;
        }
        let attached = !answering && (!self.pictures().is_empty() || !self.files().is_empty());
        let first = (!prompt.is_empty() || attached).then(|| {
            let context = self.with_thread_context(self.message_context(&parent, &prompt), &prompt);
            let (pictures, files) = if answering {
                (Vec::new(), Vec::new())
            } else {
                (self.field.take(&parent), self.take_files(&parent))
            };
            let typed = Outgoing {
                text: words.clone(),
                pictures: pictures.clone(),
                files: files.clone(),
                ..Outgoing::default()
            };
            let text = if prompt.is_empty() {
                side::ATTACHMENTS_ONLY.to_owned()
            } else {
                prompt
            };
            let message = Outgoing {
                id: self.new_id("command"),
                text,
                context,
                pictures,
                files,
                ..Outgoing::default()
            };
            First { message, typed }
        });
        self.leave_quotes();
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        self.doubts.remove(&parent);
        self.forget_gone_draft(&parent);
        // It is kept on disk until it has gone or come back.
        if let Some(first) = &first {
            self.sending(&parent, &first.typed);
        }
        self.make_side(String::new(), first, words);
        true
    }

    /// The words of a side chat that will not be made go back where they were written.
    pub(super) fn side_give_back(&mut self, parent: &str, first: Option<First>) {
        let Some(First { typed, .. }) = first else {
            return;
        };
        self.sending_ended(parent, &typed);
        self.field.give_back(parent, typed.pictures);
        self.give_files_back(parent, typed.files);
        self.put_back(parent, typed.text);
    }

    /// The side chat is there: its first message goes to it.
    pub(super) fn side_send_first(&mut self, parent: &str, child: &str, first: First) {
        let First { mut message, typed } = first;
        self.sending_ended(parent, &typed);
        let row = self.view.shell.thread(child).cloned();
        (message.model, message.access) = self.take_changes(row.as_deref());
        message.leave_plan = row.is_some_and(|row| row.plan_mode);
        self.sending(child, &message);
        self.show_sent(child, &message);
        let thread = child.to_owned();
        self.act(talia_native_client::Action::Send { thread, message });
    }
}

//! `/feedback` in a Codex thread (`useComposerSend.ts`): the logs of the thread go to OpenAI, and
//! a notice over the message field says how that went. Nothing is sent as a message.

use talia_native_client::connection::State as Connection;
use talia_native_client::feedback;
use talia_native_client::{Call, NOT_REACHED};

use super::Main;
use super::notices::Notice;

#[derive(Default)]
pub struct State {
    /// The newest last.
    submissions: Vec<Submission>,
    count: u64,
}

pub struct Submission {
    number: u64,
    thread: String,
    pub status: Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Uploading,
    /// The id that OpenAI knows the thread by.
    Sent(String),
    Failed(String),
    /// The request went out and no answer came: the logs may have gone.
    Unsure,
}

impl Main {
    /// What the notice of the open thread says: of its newest submission.
    #[must_use]
    pub fn feedback_notice(&self) -> Option<&Submission> {
        let thread = self.thread_id()?;
        let all = self.feedback.submissions.iter();
        all.rev().find(|one| one.thread == thread)
    }

    #[must_use]
    pub(super) fn feedback_uploading(&self) -> bool {
        let thread = self.thread_id();
        self.feedback
            .submissions
            .iter()
            .any(|one| Some(one.thread.as_str()) == thread && one.status == Status::Uploading)
    }

    pub fn dismiss_feedback(&mut self) {
        let shown = self.feedback_notice().map(|one| one.number);
        self.feedback
            .submissions
            .retain(|one| Some(one.number) != shown);
    }

    /// A notice as the server's answer leaves it, for a scene.
    pub(crate) fn show_feedback(&mut self, status: Status) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.feedback.count += 1;
        let number = self.feedback.count;
        self.feedback.submissions.push(Submission {
            number,
            thread,
            status,
        });
    }

    /// Whether the account that the field shows is one of Codex.
    fn writes_to_codex(&self) -> bool {
        let Some((instance, _)) = self.usage_account() else {
            return false;
        };
        let providers = self.server_config().value()["providers"].as_array();
        let driver = (providers.into_iter().flatten())
            .find(|one| one["instanceId"] == instance.as_str())
            .and_then(|one| one["driver"].as_str())
            .unwrap_or(&instance);
        driver == "codex"
    }

    /// The words in the field are the command, and the account that would write is Codex's.
    pub(super) fn feedback_typed(&self) -> bool {
        feedback::command(&self.message_to_send()).is_some() && self.writes_to_codex()
    }

    /// The message field is sent with `/feedback`, by a press of the person's: every caller is one.
    /// True when nothing else is to be done with it. All that keeps it from going is asked here,
    /// not by the callers.
    /// With anything attached, or to another program than Codex, it is a message as any other. A
    /// reply that waits stays for the next one.
    pub(super) fn feedback_command(&mut self) -> bool {
        let text = self.message_to_send();
        let Some(reason) = feedback::command(&text) else {
            return false;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        // A queued message that is edited, or a field that nothing goes from: the caller has its
        // own word for these.
        if self.editing_queued().is_some() || self.rewinding() || self.keys_block().is_some() {
            return false;
        }
        let attached =
            !self.pictures().is_empty() || !self.files().is_empty() || self.is_awaited(&thread);
        if attached
            || self.several_models().is_some()
            || !self.writes_to_codex()
            || self
                .with_thread_context(self.message_context(&thread, &text), &text)
                .is_some()
        {
            return false;
        }
        // What a link has just put there, a thread that moved away and one without its folder:
        // nothing happens, as for a message.
        if self.just_moved() && self.holds_linked()
            || self.handoff_closes_composer()
            || self.missing_folder().is_some()
        {
            return true;
        }
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            let why = "Reconnecting to the environment. Try again once it is connected.";
            self.notify(Notice::warning("Not connected: message not sent").text(why));
            return true;
        }
        let started = self.new_draft().is_none()
            && self
                .thread()
                .is_some_and(|view| view.rewind.thread.active_provider_thread_id.is_some());
        if !started {
            let why = "Send a message before you submit feedback.";
            self.notify(Notice::warning("Start a Codex thread first").text(why));
            return true;
        }
        self.cancel_held(&thread);
        self.draft.replace_text("");
        self.notice = None;
        self.feedback.count += 1;
        let number = self.feedback.count;
        let request = feedback::request(&thread, reason.as_deref());
        self.feedback.submissions.push(Submission {
            number,
            thread,
            status: Status::Uploading,
        });
        self.call(
            Call::change(feedback::UPLOAD, request),
            move |main, answer| {
                let status = match answer {
                    Ok(answer) => match answer["feedbackId"].as_str() {
                        Some(id) => Status::Sent(id.to_owned()),
                        None => Status::Failed("An error occurred.".to_owned()),
                    },
                    Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                        Status::Unsure
                    }
                    Err(refusal) => Status::Failed(refusal.text),
                };
                let mut all = main.feedback.submissions.iter_mut();
                if let Some(one) = all.find(|one| one.number == number) {
                    one.status = status;
                }
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use rune::Env;
    use talia_native_client::Store;
    use talia_native_client::dictation::Heard;

    use crate::{dictation_scenes, scenes};

    /// Return or Send while the person speaks is pressed before the words are there: they stay in
    /// the field. Here, because the scene that can record is one of the crate's own.
    #[test]
    fn a_dictated_command_waits_for_its_own_press() {
        let folder = tempfile::tempdir().expect("a folder");
        let host = crate::host_with(Store::new(folder.path().to_owned()), || scenes::NOW);
        let mut runtime = host.headless_runtime(crate::SIZE, Env::new(false, 1.0));
        dictation_scenes::ready(&mut runtime.state, false);
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("the main screen");
            let (account, _) = main.usage_account().expect("an account");
            let mut config = main.server_config().value().clone();
            let providers = config["providers"].as_array_mut().expect("providers");
            let one = providers
                .iter_mut()
                .find(|one| one["instanceId"] == account.as_str());
            one.expect("the account")["driver"] = "codex".into();
            main.set_config(&config);
            main.draft.replace_text("/feedback");
            main.press_dictation();
            main.hear_microphone();
            main.send(tx);
            dictation_scenes::told(main, Heard::Transcript("the lamp".to_owned()));
            main.tick_dictation(scenes::NOW, tx);
            assert!(main.feedback_typed(), "{}", main.draft_words());
            assert!(main.feedback_notice().is_none());
            let said = main.notices_said();
            assert!(
                said.iter()
                    .any(|(_, title, _)| title == "Feedback not sent"),
                "the send got as far as the words"
            );
        });
    }
}

//! `/feedback` in a Codex thread (`useComposerSend.ts`): the logs of the thread go to OpenAI, and
//! a notice over the message field says how that went. Nothing is sent as a message.

use talia_native_client::Call;
use talia_native_client::feedback;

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

    /// The message field is sent with `/feedback`, by a press of the person's: every caller is one.
    /// True when nothing else is to be done with it.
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
        let attached =
            !self.pictures().is_empty() || !self.files().is_empty() || self.is_awaited(&thread);
        if attached
            || self.several_models().is_some()
            || !self.writes_to_codex()
            || self.message_context(&thread, &text).is_some()
        {
            return false;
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

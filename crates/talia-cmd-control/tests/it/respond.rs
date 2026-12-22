//! `runtime-request.respond`, `thread.user-input.dismiss` and
//! `runtime-request.delivery.fail`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{CommandHandler, Decide, DispatchError};
use talia_model::*;

use crate::run::{answer, command_of, decide_sending, matches_upstream_composing, plan_json};
use crate::stored::Stored;

/// Upstream reads the request with what goes with it in one query of its own
/// (`getRuntimeResponseContext`), and the running turn in another.
const COMPOSED: [&str; 8] = [
    "runtimeRequests",
    "nodes",
    "turnItems",
    "providerSessions",
    "runs",
    "attempts",
    "providerThreads",
    "providerTurns",
];

macro_rules! cases {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream_composing($name, &COMPOSED).await;
        }
    )*};
}

cases! {
    delivery_failed => "delivery-failed",
    delivery_failed_deleted => "delivery-failed-deleted",
    delivery_failed_missing => "delivery-failed-missing",
    dismiss_approval => "dismiss-approval",
    dismiss_live => "dismiss-live",
    dismiss_message => "dismiss-message",
    dismiss_missing => "dismiss-missing",
    respond_above_mode_limit => "respond-above-mode-limit",
    respond_accept => "respond-accept",
    respond_accept_always => "respond-accept-always",
    respond_accept_session => "respond-accept-session",
    respond_after_stop => "respond-after-stop",
    respond_cancel => "respond-cancel",
    respond_decline => "respond-decline",
    respond_feedback => "respond-feedback",
    respond_feedback_accept => "respond-feedback-accept",
    respond_feedback_blank => "respond-feedback-blank",
    respond_feedback_unsupported => "respond-feedback-unsupported",
    respond_message => "respond-message",
    respond_message_attachment => "respond-message-attachment",
    respond_message_bad_extra => "respond-message-bad-extra",
    respond_message_blank => "respond-message-blank",
    respond_message_cancel => "respond-message-cancel",
    respond_message_missing => "respond-message-missing",
    respond_message_model => "respond-message-model",
    respond_message_moved => "respond-message-moved",
    respond_message_none_selected => "respond-message-none-selected",
    respond_message_nothing => "respond-message-nothing",
    respond_message_optional => "respond-message-optional",
    respond_message_server => "respond-message-server",
    respond_message_untrimmed => "respond-message-untrimmed",
    respond_missing => "respond-missing",
    respond_not_resumable => "respond-not-resumable",
    respond_project_approval => "respond-project-approval",
    respond_question => "respond-question",
    respond_question_attachment => "respond-question-attachment",
    respond_question_bad_type => "respond-question-bad-type",
    respond_question_cancel => "respond-question-cancel",
    respond_question_silent => "respond-question-silent",
    respond_question_snoozed => "respond-question-snoozed",
    respond_question_unknown_key => "respond-question-unknown-key",
    respond_question_wrapped => "respond-question-wrapped",
    respond_session_gone => "respond-session-gone",
    respond_twice => "respond-twice",
}

/// Keeps the message an answer sends instead of deciding it.
#[derive(Default)]
struct Sent(Mutex<Vec<(Value, bool)>>);

#[async_trait]
impl CommandHandler for Sent {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let Command::Client(client) = command else {
            panic!("{command:?}");
        };
        let sent = serde_json::to_value(client).unwrap();
        self.0.lock().unwrap().push((sent, cx.preserve_queue_hold));
        Ok(())
    }
}

/// Upstream steers the running turn with the answer. `message.dispatch` cannot
/// steer yet, so this checks what it is asked to do, and the events before it.
#[tokio::test]
async fn an_answer_steers_a_running_turn() {
    let answer = answer("respond-message-running");
    let sent = Arc::new(Sent::default());
    let command = command_of(&answer);
    let stored = Stored::new(&answer);
    let decided = decide_sending(&answer, command, stored, |_| {}, sent.clone()).await;
    let mine = plan_json(&decided.outcome.expect("accepted"));
    let upstream = answer["plan"]["events"].as_array().unwrap();
    assert_eq!(mine["events"].as_array().unwrap(), &upstream[..3]);

    let sent = sent.0.lock().unwrap();
    let [(sent, keeps_the_hold)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert!(keeps_the_hold, "an answer does not release a stopped queue");
    let message = &upstream[3]["payload"];
    assert_eq!(sent["messageId"], message["id"]);
    assert_eq!(sent["text"], message["text"]);
    assert_eq!(sent["attachments"], message["attachments"]);
    assert_eq!(sent["createdBy"], message["createdBy"]);
    assert_eq!(sent["creationSource"], message["creationSource"]);
    assert_eq!(
        sent["dispatchMode"],
        json!({ "type": "steer_active", "targetRunId": message["runId"] })
    );
}

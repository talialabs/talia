//! The pieces together: a handler registered by one feature, a nested command,
//! the fakes.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::json;
use talia_app::{Feature, Registry};
use talia_kernel::testing::*;
use talia_kernel::*;
use talia_model::*;

fn command(json: serde_json::Value) -> Command {
    let command: ClientCommand = serde_json::from_value(json).expect("a command");
    command.into()
}

/// Plans one effect and then the command given to it.
struct Outer(Command);

#[async_trait]
impl CommandHandler for Outer {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        cx.effect(command, "terminal.cleanup", EffectRequest::TerminalCleanup);
        cx.nested(&self.0).await
    }
}

struct Refuse;

#[async_trait]
impl CommandHandler for Refuse {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        Err(cx.reject(command, "no"))
    }
}

struct Emit;

#[async_trait]
impl CommandHandler for Emit {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let payload = json!({ "runId": "r", "output": { "value": 1, "submittedAt": "1970-01-01T00:00:00.000Z" } });
        let body = EventBody::from_json("run.output-submitted", payload);
        let body = body.expect("a known type").expect("a valid payload");
        cx.emit(EventDraft::new(command.thread_id().clone(), cx.now(), body));
        Ok(())
    }
}

fn archive() -> Command {
    command(json!({ "type": "thread.archive", "commandId": "c1", "threadId": "t" }))
}

fn pin() -> Command {
    command(json!({ "type": "thread.unpin", "commandId": "c2", "threadId": "t" }))
}

#[tokio::test]
async fn a_nested_command_adds_to_the_same_plan() {
    let mut others = CommandTable::default();
    others.insert("thread.unpin", Arc::new(Emit));
    let plan = decide(&Outer(pin()), &archive(), FakeReads::default(), &others).await;
    let plan = plan.expect("decides");
    assert_eq!(plan.effects[0].id, "effect:c1:terminal.cleanup");
    assert_eq!(plan.events[0].id.as_str(), "event:v7-1");

    let sink = FakeSink::default();
    let mut live = sink.subscribe(Subscription::default());
    let commit = CommandCommit {
        command_id: id("c1"),
        thread_id: id("t"),
        command_type: "thread.archive",
        accepted_at: Timestamp::UNIX_EPOCH,
        events: plan.events,
        effects: plan.effects,
        cancel_effects: None,
        delegated_completion_only_run: None,
    };
    let first = sink.commit_command(commit.clone()).await.expect("commits");
    let again = sink.commit_command(commit).await.expect("answers again");
    assert!(first.committed && !again.committed);
    assert_eq!(first.events, again.events);
    let seen = live.next().await.expect("an event").expect("no error");
    assert_eq!(seen.sequence, 1);
}

#[tokio::test]
async fn a_nested_refusal_and_an_unbuilt_command_refuse_the_whole() {
    let mut others = CommandTable::default();
    let decide = |others| async move {
        let error = decide(&Outer(pin()), &archive(), FakeReads::default(), &others).await;
        let DispatchError::Rejected { cause, .. } = error.expect_err("refuses") else {
            panic!("not a refusal");
        };
        cause.expect("a reason").to_string()
    };
    let missing = decide(others.clone()).await;
    assert_eq!(missing, "thread.unpin is not available on this server yet");
    others.insert("thread.unpin", Arc::new(Refuse));
    assert_eq!(decide(others).await, "no");
}

#[test]
fn two_features_cannot_own_one_command() {
    struct Owner(&'static str);
    impl Feature for Owner {
        fn name(&self) -> &'static str {
            self.0
        }
        fn register(&self, app: &mut Registry) {
            app.command("thread.archive", Arc::new(Refuse));
        }
    }
    let error = talia_app::assemble(&[&Owner("a"), &Owner("b")]).err();
    let text = error.expect("a conflict").to_string();
    assert!(text.contains("command thread.archive"), "{text}");
}

#[test]
fn effect_types_match_their_json() {
    assert_eq!(EffectRequest::types().count(), 18);
    let in_lanes: usize = Lane::ALL.map(|lane| lane.types().count()).iter().sum();
    assert_eq!(in_lanes, 18);
    let samples = [
        json!({ "type": "provider-turn.start", "runId": "r" }),
        json!({ "type": "thread-title.generate", "kind": { "type": "initial", "messageId": "m" } }),
        json!({ "type": "provider-turn.restart", "providerSessionId": "s", "providerThreadId": "p",
            "providerTurnId": "u", "interruptedAttemptId": "a", "runId": "r",
            "sessionTransition": { "type": "replace", "replacementProviderSessionId": "s2" } }),
        json!({ "type": "thread-content.purge" }),
        json!({ "type": "provider-session.detach", "providerSessionId": "s", "detail": "x" }),
    ];
    for sample in samples {
        let request: EffectRequest = serde_json::from_value(sample.clone()).expect("reads");
        assert_eq!(request.kind(), sample["type"]);
        assert_eq!(serde_json::to_value(&request).expect("writes"), sample);
    }
}

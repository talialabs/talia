//! When `agy` has read a message sent into its turn, against
//! `tests/fixtures/steer.json` (`tests/oracle/steer.mjs`).

use serde_json::{Value, json};
use talia_acp::flavor::{Boundary, BoundaryState, Queued, SteerBoundary};
use talia_acp::js::Object;
use talia_acp::testing::{Agent, Reply, Session, open_input, soon};
use talia_antigravity::steer::ReplyBoundary;
use talia_provider::{AdapterEvent, OpenSession, SteerStatus, SteerTurn};

use crate::session::{agy, flavor, turn};

fn object(value: Value) -> Object {
    value.as_object().expect("an object").clone()
}

fn named(boundary: Boundary) -> &'static str {
    match boundary {
        Boundary::ReplyComplete => "mark_reply_complete",
        Boundary::Release => "release_deferred",
        Boundary::FinishReply => "finalize_reply",
        Boundary::Ignore => "none",
    }
}

#[test]
fn a_message_is_taken_as_read_when_upstream_takes_it() {
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/steer.json")).unwrap();
    let (root, child) = (&fixture["root"], &fixture["child"]);
    for (at, run) in fixture["runs"].as_array().unwrap().iter().enumerate() {
        let mut boundary = ReplyBoundary::default();
        for (step, it) in run.as_array().unwrap().iter().enumerate() {
            let flag = |name: &str| it[name] == true;
            let state = BoundaryState {
                is_output: flag("isOutput"),
                pending_steers: flag("pendingSteers"),
                reply_complete: flag("replyComplete"),
                known_call: flag("knownCall"),
            };
            let answer = match it["op"].as_str().unwrap() {
                "queued" => match boundary.queued(
                    flag("promptSettled"),
                    flag("pendingSteers"),
                    flag("answered"),
                ) {
                    Queued::FinishReply => "finalize_prior_reply",
                    Queued::Defer => "defer",
                    Queued::Nothing => "none",
                },
                "update" => {
                    let update = json!({"sessionUpdate": it["kind"], "toolCallId": "c1"});
                    let params = object(json!({"sessionId": root, "update": update}));
                    named(boundary.update(&params, state))
                }
                "permission" => {
                    let call = match flag("child") {
                        true => format!("{}:c1", child.as_str().unwrap()),
                        false => "c1".to_owned(),
                    };
                    let request = json!({"sessionId": root, "toolCall": {"toolCallId": call}});
                    named(boundary.permission(Some(&object(request)), state))
                }
                "question" => named(boundary.permission(None, state)),
                _ => {
                    boundary.resumed();
                    "none"
                }
            };
            assert_eq!(answer, it["answer"], "run {at}, step {step}: {it}");
        }
    }
}

/// A session in the thread's mode, on the default model.
pub fn input(mode: &str) -> OpenSession {
    let mut input = open_input(mode, None);
    input.model_selection.model = "antigravity-default".parse().unwrap();
    input
}

/// `agy` that says which release it is.
pub fn release(version: &'static str) -> impl Fn(&str, &Value) -> Reply + Send + Sync {
    let agy = agy();
    move |method, params| match agy(method, params) {
        Reply::Result(mut result) if method == "initialize" => {
            result["agentInfo"] = json!({"name": "agy", "version": version});
            Reply::Result(result)
        }
        other => other,
    }
}

/// `agy` of a release that reads a message while it works.
pub fn steering() -> impl Fn(&str, &Value) -> Reply + Send + Sync {
    release("1.5.29")
}

fn read_the_message(events: &[AdapterEvent]) -> bool {
    events.iter().any(|event| {
        matches!(event, AdapterEvent::SteerUpdated { status, .. }
            if *status == SteerStatus::Completed)
    })
}

/// A card for a call that is already on screen is no sign that `agy` has come
/// to what was sent meanwhile; its next words are.
#[tokio::test]
async fn an_approval_of_a_shown_call_is_no_new_reply() {
    let folder = tempfile::tempdir().unwrap();
    let agent = Agent::new(steering());
    let input = input("approval-required");
    let mut session = Session::open(&agent, flavor(folder.path()), input)
        .await
        .unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    session.start(first).await;
    let say = |update: Value| agent.update(0, "native-1", update);
    say(json!({
        "sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute",
        "title": "Running run_command", "status": "in_progress",
    }));
    say(json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": "Running it."}}));
    session.rest().await;
    let like = session.next_turn("and then this");
    let steer = SteerTurn {
        thread_id: like.thread_id,
        run_id: like.run_id,
        provider_thread: session.thread.clone(),
        provider_turn_id: session.turn.clone().unwrap(),
        message: session.message("and then this", "steer-1"),
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    session.runtime.steer_turn(steer).await.unwrap();
    say(json!({"sessionUpdate": "usage_update", "used": 1, "size": 10}));
    session.rest().await;

    let asking = agent.clone();
    let _card = tokio::spawn(async move {
        let request = json!({
            "sessionId": "native-1",
            "toolCall": {"toolCallId": "c1", "kind": "execute", "title": "Run command"},
            "options": [
                {"optionId": "a", "name": "Allow", "kind": "allow_once"},
                {"optionId": "d", "name": "Deny", "kind": "reject_once"},
            ],
        });
        asking.ask(0, "session/request_permission", request).await
    });
    let asked = soon("the card", async {
        session
            .until(|event| matches!(event, AdapterEvent::RuntimeRequestUpdated { .. }))
            .await
    })
    .await;
    assert!(!read_the_message(&asked), "{asked:?}");
    assert!(!read_the_message(&session.rest().await));

    say(json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": "Now that."}}));
    assert!(read_the_message(&session.rest().await));
}

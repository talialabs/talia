//! `t3_background_wait` over the stored thread, with a live agent that has
//! background tasks. The words of the refusals are those of upstream's
//! `ThreadManagementBackgroundWaitError`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::testing::FakeSession;
use talia_kernel::{ReleaseReason, SessionError, Sessions, TurnHold};
use talia_model::{ProviderInstanceId, ProviderSessionId, ProviderThreadId, ThreadId};
use talia_provider::{AdapterEvents, OpenSession, SessionFeatures, SessionRuntime};

use crate::secrets::Server;

struct Live(Arc<FakeSession>);

#[async_trait]
impl Sessions for Live {
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        let session = Arc::clone(&self.0);
        (session.provider_session().id == *id).then_some(session as Arc<dyn SessionRuntime>)
    }
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        panic!("a wait opens no session")
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a wait releases no session")
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a wait detaches no session")
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        panic!("a wait holds no session")
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("a wait reads no events")
    }
    async fn shutdown(&self) {}
}

/// The agent process of the seeded thread.
fn agent(id: &str, can_wait: bool) -> Arc<FakeSession> {
    let at = "2026-01-01T00:00:00.000Z";
    // A record as upstream writes one, under the id the thread names.
    let mut session: Value =
        serde_json::from_str(include_str!("../fixtures/provider-session.json")).unwrap();
    session["id"] = id.into();
    let session = serde_json::from_value(session);
    let thread = serde_json::from_value(json!({
        "id": "provider-thread:t-running:1", "driver": "claudeAgent",
        "providerInstanceId": "claudeAgent", "providerSessionId": id,
        "appThreadId": "t-running", "ownerNodeId": null, "nativeThreadRef": null,
        "nativeConversationHeadRef": null, "status": "active", "firstRunOrdinal": 1,
        "lastRunOrdinal": 1, "handoffIds": [], "forkedFrom": null,
        "createdAt": at, "updatedAt": at,
    }));
    let (agent, _, _) = FakeSession::new(session.unwrap(), thread.unwrap());
    let features = SessionFeatures {
        await_background_tasks: can_wait,
        ..SessionFeatures::default()
    };
    Arc::new(agent.with_features(features).with_tasks(&["bg-1", "bg-2"]))
}

/// One call by a `claude` of the thread: only such an agent is offered the tool.
async fn wait(server: &Server, arguments: Value) -> Value {
    let thread = ThreadId::new("t-running").unwrap();
    let instance = ProviderInstanceId::new("claudeAgent").unwrap();
    let credentials = &server.world.credentials;
    let _lease = credentials.prepare(&thread, &instance).await;
    let session = server.world.sessions.read(&thread).expect("a session");
    let call = json!({ "name": "t3_background_wait", "arguments": arguments });
    let answer = server.world.ask(&session, "tools/call", call).await;
    // A refusal is a result too, with its code and words as the only text.
    let text = answer["result"]["content"][0]["text"].as_str();
    let text = text.unwrap_or_else(|| panic!("{answer}"));
    serde_json::from_str(text).unwrap_or_else(|_| panic!("{answer}"))
}

#[tokio::test]
async fn what_runs_is_marked_and_the_rest_is_named() {
    let agent = agent("session:t-running", true);
    let server = Server::over(Some(Arc::new(Live(Arc::clone(&agent))))).await;

    let answer = wait(
        &server,
        json!({ "taskIds": [" bg-1 ", "gone"], "needsUserAction": true }),
    )
    .await;
    assert_eq!(answer, json!({"matched": ["bg-1"], "unmatched": ["gone"]}));
    // Taking a mark back asks nothing of a person.
    let answer = wait(
        &server,
        json!({ "taskIds": ["gone"], "waiting": false, "needsUserAction": true }),
    )
    .await;
    assert_eq!(answer, json!({"matched": [], "unmatched": ["gone"]}));
    let asked: Vec<(Vec<String>, bool, bool)> = { agent.awaited().into_iter() }
        .map(|it| (it.task_ids, it.awaited, it.needs_user_action))
        .collect();
    let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        asked,
        [
            (ids(&["bg-1", "gone"]), true, true),
            (ids(&["gone"]), false, false)
        ]
    );

    let answer = wait(&server, json!({ "taskIds": ["gone"] })).await;
    assert_eq!(answer["code"], "task_not_found", "{answer}");
    let message = answer["message"].as_str().unwrap();
    assert!(
        message.starts_with("None of these IDs is running background work"),
        "{message}"
    );
}

#[tokio::test]
async fn what_the_user_has_to_do_goes_to_the_agents_task() {
    let agent = agent("session:t-running", true);
    let server = Server::over(Some(Arc::new(Live(Arc::clone(&agent))))).await;
    let said = json!({
        "taskIds": ["bg-1"], "needsUserAction": true, "action": "Approve the sign-in",
        "link": {"url": "https://example.com/device"},
        "steps": [{"text": "Type the code", "code": "WXKD-7788"}],
    });
    let answer = wait(&server, said.clone()).await;
    assert_eq!(answer["matched"], json!(["bg-1"]), "{answer}");
    let mut kept = said.clone();
    let kept_fields = kept.as_object_mut().unwrap();
    kept_fields.retain(|key, _| !["taskIds", "needsUserAction"].contains(&key.as_str()));
    assert_eq!(agent.awaited()[0].user_action, Some(kept));

    // What does not fit marks nothing.
    let mut bad = said.clone();
    bad["link"]["url"] = "javascript:alert(1)".into();
    let answer = wait(&server, bad).await;
    assert_eq!(answer["code"], "invalid_request", "{answer}");
    let mut alone = said.clone();
    alone["needsUserAction"] = false.into();
    let answer = wait(&server, alone).await;
    assert_eq!(answer["code"], "invalid_request", "{answer}");
    assert_eq!(agent.awaited().len(), 1);

    // Taken back, whatever is said beside it.
    let mut back = said;
    back["waiting"] = false.into();
    wait(&server, back).await;
    let last = agent.awaited().pop().unwrap();
    assert_eq!((last.awaited, last.user_action), (false, None));
}

#[tokio::test]
async fn an_agent_that_cannot_wait_or_is_not_there() {
    let cannot = agent("session:t-running", false);
    let server = Server::over(Some(Arc::new(Live(cannot)))).await;
    let answer = wait(&server, json!({ "taskIds": ["bg-1"] })).await;
    assert_eq!(answer["code"], "invalid_request", "{answer}");
    assert_eq!(
        answer["message"],
        "This provider cannot mark background work as awaited."
    );

    let other = agent("session:another", true);
    let server = Server::over(Some(Arc::new(Live(other)))).await;
    let answer = wait(&server, json!({ "taskIds": ["bg-1"] })).await;
    assert_eq!(answer["code"], "orchestration_error", "{answer}");
    assert_eq!(
        answer["message"],
        "This thread has no live provider session."
    );
}

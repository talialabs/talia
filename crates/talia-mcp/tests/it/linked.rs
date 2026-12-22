//! What a linked environment may do: every tool, for links of every access, as
//! upstream answered them (`tests/upstream/TaliaMcpLinkedCalls.ts`).

use std::collections::BTreeSet;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use axum::http::request::Parts;
use serde_json::{Value, json};
use talia_auth::{CodeRefused, LinkCode, LinkRefused, LinkSession, LinkSessions, LinkedCaller};
use talia_contracts::{AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access};
use talia_mcp::DEFINITIONS;
use talia_prims::DateTimeUtc;

use crate::support::Answer;
use crate::threads::{Stage, stage};

const UNTIL: &str = "2026-03-03T00:00:00.000Z";

/// Knows one link of each access: its token is `link-<access>`.
pub struct Links;

#[async_trait]
impl LinkSessions for Links {
    async fn authenticate(&self, parts: &Parts) -> Result<LinkedCaller, LinkRefused> {
        let token = parts.headers.get("authorization");
        let token = token.and_then(|token| token.to_str().ok()?.strip_prefix("Bearer link-"));
        let level = token.ok_or(LinkRefused::Credential)?;
        let access = serde_json::from_value(level.into()).map_err(|_| LinkRefused::Credential)?;
        Ok(LinkedCaller {
            session_id: format!("session-{level}"),
            label: format!("T3 Code · {level}"),
            access,
            expires_at: DateTimeUtc::parse(UNTIL).unwrap(),
        })
    }
    fn revocations(&self) -> u64 {
        0
    }
    async fn spend_code(&self, _: &str, _: Access) -> Result<(), CodeRefused> {
        unreachable!("nobody links here")
    }
    async fn issue(
        &self,
        _: &Parts,
        _: &str,
        _: Access,
        _: u64,
    ) -> Result<LinkSession, LinkRefused> {
        unreachable!("nobody links here")
    }
    async fn revoke(&self, _: &str) -> Result<(), LinkRefused> {
        unreachable!("nobody links here")
    }
    async fn link_code(
        &self,
        _: &LinkedCaller,
        _: Access,
        _: &str,
    ) -> Result<LinkCode, LinkRefused> {
        unreachable!("nobody links here")
    }
    async fn client_code(
        &self,
        _: &LinkedCaller,
        _: &[Scope],
        _: &str,
    ) -> Result<Option<LinkCode>, LinkRefused> {
        unreachable!("nobody links here")
    }
    async fn client_label(&self, _: &str) -> String {
        unreachable!("nobody links here")
    }
}

async fn linked_stage() -> Stage {
    let settings = json!({ "threadGroupsEnabled": true, "agentFeedback": { "mode": "auto" } });
    stage("wire/linked-callers.json", settings).await
}

/// The codes that say a caller may not.
fn refuses(failed: &str) -> bool {
    [
        "capability_denied",
        "thread_credential_required",
        "runtime_mode_escalation_denied",
        "interaction_mode_escalation_denied",
    ]
    .iter()
    .any(|code| failed.contains(&format!("\"code\":\"{code}\"")))
}

/// What a call came to: that nothing ran, how the tool failed, or neither.
fn outcome(answer: &Value) -> (Option<&str>, Option<&str>) {
    if let Some(message) = answer["error"]["message"].as_str() {
        return (Some(message), None);
    }
    let failed = answer["result"]["isError"] == true;
    let text = answer["result"]["content"][0]["text"].as_str();
    (None, text.filter(|_| failed))
}

#[tokio::test]
async fn every_tool_is_as_closed_to_a_link_as_upstreams() {
    let stage = linked_stage().await;
    let calls = stage.recorded["calls"].as_array().unwrap();
    let mut wrong = Vec::new();
    let mut absent = BTreeSet::new();
    let mut called = BTreeSet::new();
    let mut refused = 0;
    for call in calls {
        let tool = call["tool"].as_str().unwrap();
        called.insert(tool);
        let authorization = format!("Bearer link-{}", call["as"].as_str().unwrap());
        let params = json!({ "name": tool, "arguments": call["arguments"] });
        let asked = stage.world.ask_as(&authorization, "tools/call", params);
        let answer = stage.passing_time(asked).await;
        let (not_run, failed) = outcome(&answer);
        let upstream = &call["answer"];
        let same = if let Some(message) = upstream["notRun"].as_str() {
            not_run == Some(message)
        } else if not_run == Some(&format!("Tool '{tool}' not found")) {
            // Not built here, so nothing ran.
            absent.insert(tool);
            true
        } else if let Some(theirs) = upstream["failed"].as_str().filter(|it| refuses(it)) {
            refused += 1;
            failed == Some(theirs)
        } else {
            not_run.is_none() && !failed.is_some_and(refuses)
        };
        if !same {
            wrong.push(format!(
                "{}:\n  talia    {answer}\n  upstream {upstream}",
                call["label"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let every: BTreeSet<&str> = DEFINITIONS.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(called, every);
    assert!(refused > 70, "only {refused} refusals were compared");
    // Those the server does not have yet are compared once they are built.
    println!("not built: {absent:?}");
}

impl Stage {
    async fn post(&self, headers: &[(&str, &str)], body: Value) -> Answer {
        let mut request = Request::post("/mcp")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(Body::from(body.to_string())).unwrap();
        self.world.send(request).await
    }

    /// Calls a tool in one request, without a session.
    async fn call(&self, headers: &[(&str, &str)], tool: &str, arguments: Value) -> Value {
        const VERSION: &str = "2026-07-28";
        let mut all = vec![
            ("mcp-protocol-version", VERSION),
            ("mcp-method", "tools/call"),
            ("mcp-name", tool),
        ];
        all.extend(headers);
        let body = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {
                "name": tool, "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": VERSION,
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
            },
        });
        let answer = self.passing_time(self.post(&all, body)).await;
        serde_json::from_str(&answer.text().await).unwrap()
    }
}

const FULL: (&str, &str) = ("authorization", "Bearer link-full-access");
const HELLO: &str = "initialize";

#[tokio::test]
async fn a_link_hears_until_when_it_lasts() {
    let stage = linked_stage().await;
    let hello = json!({
        "jsonrpc": "2.0", "id": 0, "method": HELLO, "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "talia", "version": "1" },
        },
    });
    let answer = stage.post(&[FULL], hello.clone()).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.headers["t3-link-expires-at"], UNTIL);

    let nobody = ("authorization", "Bearer link-of-nobody");
    let answer = stage.post(&[nobody], hello.clone()).await;
    assert_eq!(answer.status, 401);
    assert!(!answer.headers.contains_key("t3-link-expires-at"));

    // A page in a browser is no environment, whatever it holds.
    let answer = stage.post(&[FULL, ("origin", "http://localhost")], hello);
    assert_eq!(answer.await.status, 403);
}

#[tokio::test]
async fn a_mode_limit_narrows_the_link_and_is_never_ignored() {
    let stage = linked_stage().await;
    let thread = json!({ "threadId": "t-users-broad", "action": "unpin" });
    let organize = async |limit: &str| {
        let headers = [FULL, ("t3-mode-limit", limit)];
        let answer = stage.call(&headers, "t3_thread_organize", thread.clone());
        answer.await
    };
    let answer = organize("full-access/default").await;
    assert_ne!(answer["result"]["isError"], true, "{answer}");
    let answer = organize("approval-required/default").await;
    let (_, failed) = outcome(&answer);
    assert!(
        failed.is_some_and(|it| it.contains("runtime_mode_escalation_denied")),
        "{answer}"
    );
    let answer = organize("full-access/plan").await;
    let (_, failed) = outcome(&answer);
    assert!(
        failed.is_some_and(|it| it.contains("interaction_mode_escalation_denied")),
        "{answer}"
    );
    for unread in ["", "auto", "auto/", "root/default", "auto/default/more"] {
        let answer = organize(unread).await;
        assert_eq!(answer["error"], "invalid_mode_limit", "{unread:?}");
    }
}

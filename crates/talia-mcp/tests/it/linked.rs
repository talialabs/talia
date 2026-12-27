//! What a client outside a thread may do: every tool, for links of every
//! access and for clients that are no link, as upstream answered them
//! (`tests/upstream/TaliaMcpLinkedCalls.ts`).

use std::collections::BTreeSet;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::http::Request;
use axum::http::request::Parts;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_auth::{
    CodeRefused, LinkCode, LinkRefused, LinkSession, LinkSessions, LinkedCaller, McpClient,
};
use talia_contracts::{AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access};
use talia_mcp::DEFINITIONS;
use talia_prims::DateTimeUtc;
use tokio::sync::watch;

use crate::support::{Answer, told};
use crate::threads::{Stage, importing_stage, offering_stage, stage};

const UNTIL: &str = "2026-03-03T00:00:00.000Z";

/// Knows one link of each access, its token `link-<access>`, and of each also a
/// client that is no link, `client-<access>`. `outsideClient.signature` is the
/// one of the recordings in `wire/`.
#[derive(Default)]
pub struct Links {
    /// The sessions that were revoked.
    ended: watch::Sender<Vec<String>>,
}

impl Links {
    pub fn end(&self, session: &str) {
        self.ended
            .send_modify(|ended| ended.push(session.to_owned()));
    }
}

#[async_trait]
impl LinkSessions for Links {
    async fn authenticate(&self, parts: &Parts) -> Result<LinkedCaller, LinkRefused> {
        let client = self.authenticate_mcp(parts).await?;
        client
            .linked
            .then_some(client.caller)
            .ok_or(LinkRefused::Credential)
    }
    async fn authenticate_mcp(&self, parts: &Parts) -> Result<McpClient, LinkRefused> {
        let token = parts.headers.get("authorization");
        let token = token.and_then(|token| token.to_str().ok()?.strip_prefix("Bearer "));
        let token = token.ok_or(LinkRefused::Credential)?;
        let (linked, level, session_id, label) = if token == "outsideClient.signature" {
            let label = "Outside client".to_owned();
            (false, "auto", "session-talia".to_owned(), label)
        } else {
            let (kind, level) = token.split_once('-').ok_or(LinkRefused::Credential)?;
            let linked = match kind {
                "link" => true,
                "client" => false,
                _ => return Err(LinkRefused::Credential),
            };
            let label = format!("T3 Code · {level}");
            (linked, level, format!("session-{level}"), label)
        };
        let access = serde_json::from_value(level.into()).map_err(|_| LinkRefused::Credential)?;
        let caller = LinkedCaller {
            session_id,
            label,
            access,
            expires_at: DateTimeUtc::parse(UNTIL).unwrap(),
        };
        Ok(McpClient { caller, linked })
    }
    async fn ended(&self, session: &str) {
        let mut ended = self.ended.subscribe();
        let is_over = |ended: &Vec<String>| ended.iter().any(|it| it == session);
        let _ended = ended.wait_for(is_over).await;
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
        let kind = if call["outside"] == true {
            "client"
        } else {
            "link"
        };
        let authorization = format!("Bearer {kind}-{}", call["as"].as_str().unwrap());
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
    // The widget tools are behind a flag; `widgets.rs` asks them as links.
    let every = DEFINITIONS.iter().map(|it| it.name.as_str());
    let every: BTreeSet<&str> = every.filter(|it| !it.starts_with("t3_widget_")).collect();
    assert_eq!(called, every);
    assert!(refused > 70, "only {refused} refusals were compared");
    // Those the server does not have yet are compared once they are built.
    println!("not built: {absent:?}");
}

impl Stage {
    async fn post(&self, headers: &[(&str, &str)], body: Value) -> Answer {
        self.post_raw(headers, Body::from(body.to_string())).await
    }

    async fn post_raw(&self, headers: &[(&str, &str)], body: Body) -> Answer {
        let mut request = Request::post("/mcp")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.world.send(request.body(body).unwrap()).await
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
const READ_ONLY: (&str, &str) = ("authorization", "Bearer link-read-only");
/// A client that is no link.
const CLIENT: (&str, &str) = ("authorization", "Bearer client-full-access");
const HELLO: &str = "initialize";

fn hello() -> Value {
    json!({
        "jsonrpc": "2.0", "id": 0, "method": HELLO, "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "talia", "version": "1" },
        },
    })
}

#[tokio::test]
async fn an_open_stream_ends_when_its_link_is_revoked() {
    a_stream_ends_with_the_session(FULL).await;
}

#[tokio::test]
async fn an_open_stream_ends_when_the_session_of_a_client_is_revoked() {
    a_stream_ends_with_the_session(CLIENT).await;
}

/// `endWithSession`: at once, so the clock of this server never moves.
async fn a_stream_ends_with_the_session(who: (&str, &str)) {
    const VERSION: &str = "2026-07-28";
    let stage = linked_stage().await;
    let headers = [
        who,
        ("mcp-protocol-version", VERSION),
        ("mcp-method", "subscriptions/listen"),
    ];
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "subscriptions/listen",
        "params": {
            "notifications": { "toolsListChanged": true },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientCapabilities": {},
            },
        },
    });
    let answer = stage.post(&headers, body).await;
    assert_eq!(answer.status, 200);
    let mut stream = answer.body.into_data_stream();
    let first = stream.next().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&first).contains("acknowledged"));

    stage.links().end("session-read-only");
    let waited = async {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        more = stream.next() => panic!("another link was revoked: {more:?}"),
        () = waited => {}
    }

    stage.links().end("session-full-access");
    // Only a failing test waits this long.
    let end = tokio::time::timeout(Duration::from_secs(10), stream.next()).await;
    assert!(end.expect("the stream stayed open").is_none());
}

/// Upstream reads on until its memory is full.
#[tokio::test]
async fn a_request_has_a_largest_size() {
    const CHUNK: usize = 1024 * 1024;
    let stage = linked_stage().await;
    let of = |chunks: usize| {
        let chunk = Bytes::from(vec![b' '; CHUNK]);
        let blank = std::iter::repeat_n(chunk, chunks);
        let whole = blank.chain([Bytes::from(hello().to_string())]);
        Body::from_stream(futures_util::stream::iter(
            whole.map(Ok::<_, std::convert::Infallible>),
        ))
    };
    let answer = stage.post_raw(&[READ_ONLY], of(63)).await;
    assert_eq!(answer.status, 200);
    let answer = stage.post_raw(&[READ_ONLY], of(64)).await;
    assert_eq!(answer.status, 413);
}

/// `terminateHttpSession` asks for the id and not whose it is.
#[tokio::test]
async fn whoever_knows_the_id_of_a_session_may_end_it() {
    let stage = linked_stage().await;
    let begun = stage.post(&[FULL], hello()).await;
    let session = begun.headers["mcp-session-id"].to_str().unwrap();
    let end = |token: (&'static str, &'static str)| {
        let request = Request::delete("/mcp")
            .header(token.0, token.1)
            .header("mcp-session-id", session);
        stage.world.send(request.body(Body::empty()).unwrap())
    };
    let nobody = ("authorization", "Bearer link-of-nobody");
    assert_eq!(end(nobody).await.status, 401);
    assert_eq!(end(READ_ONLY).await.status, 204);
    assert_eq!(end(FULL).await.status, 404);
}

#[tokio::test]
async fn a_link_hears_until_when_it_lasts() {
    let stage = linked_stage().await;
    let answer = stage.post(&[FULL], hello()).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.headers["t3-link-expires-at"], UNTIL);

    let nobody = ("authorization", "Bearer link-of-nobody");
    let answer = stage.post(&[nobody], hello()).await;
    assert_eq!(answer.status, 401);
    assert!(!answer.headers.contains_key("t3-link-expires-at"));

    // A page in a browser is no environment, whatever it holds.
    let answer = stage.post(&[FULL, ("origin", "http://localhost")], hello());
    assert_eq!(answer.await.status, 403);
}

/// What it may call is compared with upstream's above.
#[tokio::test]
async fn a_client_that_is_no_link_is_not_renewed_but_is_limited() {
    let stage = linked_stage().await;
    let answer = stage.post(&[CLIENT], hello()).await;
    assert_eq!(answer.status, 200);
    assert!(!answer.headers.contains_key("t3-link-expires-at"));

    // It has no thread of its own, as a link has none.
    let capabilities = async |who| {
        stage
            .call(&[who], "orchestrator_capabilities", json!({}))
            .await
    };
    assert_eq!(capabilities(CLIENT).await, capabilities(FULL).await);

    let headers = [CLIENT, ("t3-mode-limit", "approval-required/default")];
    let thread = json!({ "threadId": "t-users-broad", "action": "unpin" });
    let answer = stage.call(&headers, "t3_thread_organize", thread).await;
    let (_, failed) = outcome(&answer);
    assert!(
        failed.is_some_and(|it| it.contains("runtime_mode_escalation_denied")),
        "{answer}"
    );
}

#[tokio::test]
async fn a_client_outside_gets_links_it_can_open_and_a_link_those_of_an_agent() {
    let stage = linked_stage().await;
    let link_of = async |who: (&str, &str)| {
        let at = ("host", "talia.example.org");
        let headers = [who, at, ("x-forwarded-proto", "https")];
        let all = json!({ "allProjects": true });
        let answer = stage.call(&headers, "t3_thread_list", all).await;
        let listed = &answer["result"]["structuredContent"]["threads"][0];
        let id = listed["threadId"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"));
        (id.to_owned(), listed["link"].as_str().unwrap().to_owned())
    };
    let (id, link) = link_of(CLIENT).await;
    let web = "https://talia.example.org/threads/";
    let path = link.strip_prefix(web).unwrap_or_else(|| panic!("{link}"));
    assert!(path.ends_with(&format!("/{id}")), "{link}");
    let (id, link) = link_of(FULL).await;
    assert!(
        link.starts_with('[') && link.contains("](t3-thread://v2/"),
        "{link}"
    );
    assert!(link.ends_with(&format!("/{id})")), "{link}");
}

/// The link has full access, the new thread does not.
#[tokio::test]
async fn an_imported_thread_takes_no_mode_of_its_agent_beyond_its_own() {
    let settings = json!({});
    let stage = importing_stage("wire/linked-callers.json", settings).await;
    let arguments = json!({
        "source": { "environmentId": "here", "threadId": "thread-1", "handoffId": "h" },
        "title": "Moved", "messages": [], "projectId": "project-1",
        "runtimeMode": "approval-required",
        "modelSelection": { "instanceId": "claudeAgent", "model": "m", "options": [
            { "id": "_t3/session-mode", "value": "yolo" },
        ] },
    });
    let answer = stage.call(&[FULL], "t3_thread_import", arguments).await;
    let (_, failed) = outcome(&answer);
    assert!(
        failed.is_some_and(|it| it.contains("runtime_mode_escalation_denied")),
        "{answer}"
    );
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

/// Every tool, called by an agent inside a thread whose own modes, link or state
/// hold it back, as upstream refused it (`TaliaMcpThreads.test.ts`, "called by").
async fn as_closed_inside(name: &str) {
    let settings = json!({ "threadGroupsEnabled": true, "agentFeedback": { "mode": "auto" } });
    let stage = stage(&format!("wire/inside-{name}.json"), settings).await;
    let caller = stage.recorded["caller"].as_str().unwrap().to_owned();
    let (session, _lease) = stage.world.sign_in(&caller).await;
    let authorization = session.authorization.reveal().to_owned();
    let mut wrong = Vec::new();
    let mut refused = 0;
    let mut absent = BTreeSet::new();
    for call in stage.recorded["calls"].as_array().unwrap() {
        let tool = call["tool"].as_str().unwrap();
        if call["waited"] == true {
            absent.insert(format!("{tool}: upstream waited"));
            continue;
        }
        let params = json!({ "name": tool, "arguments": call["arguments"] });
        let asked = stage.world.ask_as(&authorization, "tools/call", params);
        let answer = stage.passing_time(asked).await;
        let (not_run, failed) = outcome(&answer);
        let call = &told(call);
        let (their_not_run, theirs) = outcome(call);
        let closed = |text: &str| refuses(text) || text.contains("\"code\":\"parent_not_active\"");
        let shown = talia_agent_names::shown(tool);
        if not_run == Some(&format!("Tool '{shown}' not found")) || their_not_run.is_some() {
            absent.insert(format!(
                "{tool}: talia {not_run:?}, upstream {their_not_run:?}"
            ));
            continue;
        }
        let same = match theirs.filter(|it| closed(it)) {
            Some(theirs) => {
                refused += 1;
                failed == Some(theirs)
            }
            // The links' store of the recorder is a mock; here the fence answers first.
            None if theirs.is_some_and(|it| it.ends_with("internal server error.")) => true,
            None => !failed.is_some_and(closed),
        };
        if !same {
            wrong.push(format!(
                "{}:\n  talia    {answer}\n  upstream {}",
                call["label"], call["result"]
            ));
        }
    }
    println!("{name}: {refused} refusals compared; not offered: {absent:#?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn an_agent_of_a_link_is_as_closed_in_as_upstreams() {
    as_closed_inside("link").await;
}

#[tokio::test]
async fn an_agent_of_a_link_whose_thread_was_raised_is_as_closed_in_as_upstreams() {
    as_closed_inside("raised-link").await;
}

#[tokio::test]
async fn an_agent_of_a_full_link_is_as_closed_in_as_upstreams() {
    as_closed_inside("full-link").await;
}

#[tokio::test]
async fn an_agent_that_plans_is_as_closed_in_as_upstreams() {
    as_closed_inside("plan").await;
}

#[tokio::test]
async fn an_agent_with_narrow_modes_is_as_closed_in_as_upstreams() {
    as_closed_inside("narrow").await;
}

#[tokio::test]
async fn an_agent_that_no_longer_works_is_as_closed_in_as_upstreams() {
    as_closed_inside("idle").await;
}

/// A client that runs in no thread has no project of its own: a list of threads
/// without `projectId` and without `allProjects` is refused, not taken for all.
#[tokio::test]
async fn a_client_names_the_project_whose_threads_it_lists() {
    let stage = linked_stage().await;
    let calls = stage.recorded["calls"].as_array().unwrap();
    let mut wrong = Vec::new();
    for call in calls.iter().filter(|it| it["tool"] == "t3_thread_list") {
        let kind = match call["outside"] == true {
            true => "client",
            false => "link",
        };
        let authorization = format!("Bearer {kind}-{}", call["as"].as_str().unwrap());
        let params = json!({ "name": "t3_thread_list", "arguments": call["arguments"] });
        let answer = stage.world.ask_as(&authorization, "tools/call", params);
        let answer = stage.passing_time(answer).await;
        let (_, failed) = outcome(&answer);
        if failed != call["answer"]["failed"].as_str() {
            wrong.push(format!(
                "{}:\n  talia    {failed:?}\n  upstream {}",
                call["label"], call["answer"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Of several reasons to refuse, the caller hears upstream's first: who may act
/// at all comes before what one tool needs (`McpToolAccess.ts`).
#[tokio::test]
async fn a_refusal_names_the_reason_upstream_names() {
    let settings = json!({ "threadGroupsEnabled": true });
    let stage = offering_stage("wire/linked-callers.json", settings).await;
    let calls = stage.recorded["calls"].as_array().unwrap();
    let writes = [
        "run_scheduled_task_now",
        "create_issue",
        "comment_on_issue",
        "set_issue_state",
        "link_issue",
        "unlink_issue",
        "t3_thread_handoff",
    ];
    let mut wrong = Vec::new();
    let mut compared = BTreeSet::new();
    for call in calls {
        let tool = call["tool"].as_str().unwrap();
        if !writes.contains(&tool) {
            continue;
        }
        let kind = match call["outside"] == true {
            true => "client",
            false => "link",
        };
        let authorization = format!("Bearer {kind}-{}", call["as"].as_str().unwrap());
        // Where upstream's recorder let the move through to its mock, the move
        // itself refuses a caller without a thread (`ThreadHandoff.propose`).
        let no_thread = json!({
            "_tag": "OrchestratorMcpFailure",
            "code": "invalid_request",
            "message": "Only an agent running in a T3 thread can ask to move it.",
        })
        .to_string();
        let theirs = match call["answer"]["failed"].as_str() {
            Some(theirs) => theirs,
            None if tool == "t3_thread_handoff" => &no_thread,
            None => continue,
        };
        let params = json!({ "name": tool, "arguments": call["arguments"] });
        let answer = stage.world.ask_as(&authorization, "tools/call", params);
        let answer = stage.passing_time(answer).await;
        let (_, failed) = outcome(&answer);
        compared.insert(tool);
        if failed != Some(theirs) {
            wrong.push(format!(
                "{}:\n  talia    {answer}\n  upstream {theirs}",
                call["label"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(compared, BTreeSet::from(writes));
}

//! The question a tool puts to the person behind its caller, over the wire.
//! `client-input.json` is upstream's endpoint with a tool that only asks
//! (`TaliaMcpElicit.test.ts`); here the same clients call
//! `pull_request_create` on a repository with a push hook, so the question, its
//! key and the tool differ and everything around them must not.

use axum::body::{Body, BodyDataStream};
use axum::extract::Request;
use futures_util::StreamExt;
use serde_json::{Value, json};
use talia_kernel::testing::id;
use talia_model::ThreadId;

use crate::forge::{CLAUDE_LIMITED, HOOKS_DIGEST, Staged, stage};
use crate::support::{Answer, CLAUDE, fixture};

const TOOL: &str = "pull_request_create";
/// Upstream's question and `inputRequests` key, and talia's for this hook.
const ASKED: (&str, &str) = ("Run it?", "go");
const QUESTION: &str =
    "Push main and run this repository's hook file .git/hooks/pre-push (contents state)?";
const KEY: &str = "push-hooks";

const DECLINED: &str = "The person declined to run this repository's push hooks.";
const UNCONFIRMED: &str =
    "T3 Code has no approval from the person for this repository's push hooks.";

fn post(authorization: &str, headers: &Value, body: &Value) -> Request<Body> {
    let mut request = Request::post("/mcp")
        .header("authorization", authorization)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (name, value) in headers.as_object().into_iter().flatten() {
        request = request.header(name.as_str(), value.as_str().unwrap());
    }
    request.body(Body::from(body.to_string())).unwrap()
}

/// What upstream sent, as talia asks it.
fn in_talia_s_words(recorded: &str) -> String {
    recorded.replace(ASKED.0, QUESTION)
}

/// The frames of a stream up to the first whole one, or to its end.
async fn read(stream: &mut BodyDataStream, to_the_end: bool) -> String {
    let mut text = String::new();
    while to_the_end || !text.contains("\n\n") {
        let next = tokio::time::timeout(std::time::Duration::from_secs(20), stream.next());
        let Some(chunk) = next.await.expect("the stream goes on") else {
            break;
        };
        text.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    text
}

/// What the calls of a case asked the opener to do with the hooks.
fn pushes(staged: &Staged) -> Vec<String> {
    let asked = std::mem::take(&mut *staged.opener.0.lock().unwrap());
    let hooks = asked.iter().map(|asked| asked["hooks"].as_str().unwrap());
    hooks.map(str::to_owned).collect()
}

/// The call's result says what upstream's `ask` answered.
fn assert_outcome(name: &str, response: &Value, recorded: &str) {
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let refusal = match recorded {
        "accepted" | "unavailable" => None,
        "declined" => Some(DECLINED),
        "unconfirmed" => Some(UNCONFIRMED),
        other => panic!("{other}"),
    };
    assert_eq!(
        result["isError"] == true,
        refusal.is_some(),
        "{name}: {text}"
    );
    if let Some(refusal) = refusal {
        assert!(text.contains(refusal), "{name}: {text}");
    }
}

/// `answer` of a recorded result frame or body.
fn recorded_answer(frame: &str) -> String {
    let frame: Value = serde_json::from_str(frame.trim_start_matches("data: ").trim()).unwrap();
    let answer = &frame["result"]["structuredContent"]["answer"];
    answer.as_str().unwrap().to_owned()
}

/// Which pushes a call ends up making for what upstream answered.
fn expected_pushes(answer: &str) -> Vec<String> {
    let first = "Approved(None)".to_owned();
    match answer {
        "accepted" => vec![first, format!("Approved(Some({HOOKS_DIGEST:?}))")],
        "unavailable" => vec![first, "Off".to_owned()],
        _ => vec![first],
    }
}

async fn check_sent(name: &str, answer: Answer, recorded: &Value) -> Answer {
    assert_eq!(
        u64::from(answer.status.as_u16()),
        recorded["status"],
        "{name}"
    );
    let kind = answer.headers["content-type"].to_str().unwrap().to_owned();
    assert_eq!(kind, recorded["type"].as_str().unwrap(), "{name}");
    answer
}

/// A client with a session: asked over the stream of its own call.
async fn in_session(staged: &Staged, thread: &ThreadId, authorization: &str, case: &Value) {
    let name = case["name"].as_str().unwrap();
    let capabilities = match name {
        "a client that asks nobody" => json!({}),
        "a client that only opens pages" => json!({ "elicitation": { "url": {} } }),
        _ => json!({ "elicitation": {} }),
    };
    let initialize = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": capabilities,
        "clientInfo": { "name": "mcp-test", "version": "1" }}});
    let begun = staged
        .world
        .send(post(authorization, &json!({}), &initialize));
    let session = begun.await.headers["mcp-session-id"].clone();
    let headers = json!({"mcp-session-id": session.to_str().unwrap(),
        "mcp-protocol-version": "2025-06-18"});

    let exchanges = case["exchanges"].as_array().unwrap();
    let mut call = exchanges[0]["send"].clone();
    call["params"] = json!({ "name": TOOL,
        "arguments": { "title": "hooked", "body": "", "stack": false } });
    let sent = staged
        .world
        .send(post(authorization, &headers, &call))
        .await;
    let asked = check_sent(name, sent, &exchanges[0]).await;
    let upstream = in_talia_s_words(exchanges[0]["body"].as_str().unwrap());
    if !upstream.starts_with("data: ") {
        let response: Value = serde_json::from_str(&asked.text().await).unwrap();
        let answer = recorded_answer(&upstream);
        assert_outcome(name, &response, &answer);
        assert_eq!(pushes(staged), expected_pushes(&answer), "{name}");
        return;
    }
    let (question, rest) = upstream.split_once("\n\n").unwrap();
    let mut stream = asked.body.into_data_stream();
    let first = read(&mut stream, false).await;
    assert_eq!(first, format!("{question}\n\n"), "{name}");

    // What an adapter finds while the call waits.
    let approvals = &staged.world.sessions.approvals;
    let kept = approvals.find(thread, QUESTION).expect(name);
    assert_eq!(
        kept.state,
        case["kept"]["state"].as_str().unwrap(),
        "{name}"
    );
    assert_eq!(kept.push_hooks.unwrap().files, [".git/hooks/pre-push"]);
    match name {
        "approved in the app" => approvals.answer(thread, QUESTION, true),
        "refused in the app, accepted by the client" => approvals.answer(thread, QUESTION, false),
        _ => {}
    }
    match exchanges.get(1) {
        Some(reply) => {
            let sent = staged
                .world
                .send(post(authorization, &headers, &reply["send"]));
            let answer = check_sent(name, sent.await, reply).await;
            assert_eq!(
                answer.text().await,
                reply["body"].as_str().unwrap(),
                "{name}"
            );
        }
        None => {
            let mut ends = post(authorization, &headers, &json!({}));
            *ends.method_mut() = axum::http::Method::DELETE;
            staged.world.send(ends).await;
        }
    }
    let ended = read(&mut stream, true).await;
    if rest.contains("notifications/cancelled") {
        assert_eq!(ended, rest, "{name}");
        assert_eq!(pushes(staged), expected_pushes("declined"), "{name}");
    } else {
        let response = ended.trim_start_matches("data: ").trim();
        let response: Value = serde_json::from_str(response).expect(name);
        assert_eq!(response["id"], call["id"]);
        let answer = recorded_answer(rest);
        assert_outcome(name, &response, &answer);
        assert_eq!(pushes(staged), expected_pushes(&answer), "{name}");
    }
    assert!(approvals.find(thread, QUESTION).is_none(), "{name}");
}

/// A client without one: asked by the call's answer, it calls again.
async fn sessionless(staged: &Staged, thread: &ThreadId, authorization: &str, case: &Value) {
    let name = case["name"].as_str().unwrap();
    let approvals = &staged.world.sessions.approvals;
    let mut state = String::new();
    let mut hooks = Vec::new();
    for (round, exchange) in case["exchanges"].as_array().unwrap().iter().enumerate() {
        let mut call = exchange["send"].clone();
        let params = &mut call["params"];
        params["name"] = TOOL.into();
        params["arguments"] = json!({ "title": "hooked", "body": "", "stack": false });
        if let Some(reply) = params["inputResponses"][ASKED.1].as_object().cloned() {
            params["inputResponses"] = json!({ KEY: reply });
        }
        let recorded_state = params["requestState"].as_str().map(str::to_owned);
        if recorded_state.is_some_and(|recorded| recorded.contains(" request=")) {
            params["requestState"] = state.clone().into();
        }
        if name.starts_with("sessionless: approved in the app") && round == 1 {
            approvals.answer(thread, QUESTION, true);
        }
        let mut headers = exchange["headers"].clone();
        headers["mcp-name"] = TOOL.into();
        let sent = staged
            .world
            .send(post(authorization, &headers, &call))
            .await;
        let answer = check_sent(name, sent, exchange).await;
        let response: Value = serde_json::from_str(&answer.text().await).unwrap();
        let upstream = in_talia_s_words(exchange["body"].as_str().unwrap());
        let upstream: Value = serde_json::from_str(&upstream).unwrap();
        let (result, expected) = (&response["result"], &upstream["result"]);
        assert_eq!(
            result["resultType"], expected["resultType"],
            "{name} {round}"
        );
        if result["resultType"] == "input_required" {
            let requests = json!({ KEY: expected["inputRequests"][ASKED.1] });
            assert_eq!(result["inputRequests"], requests, "{name} {round}");
            state = result["requestState"].as_str().unwrap().to_owned();
            let (asked, record) = state.split_once(" request=").expect(name);
            let recorded = expected["requestState"].as_str().unwrap();
            assert_eq!(recorded.split_once(" request=").unwrap().0, asked);
            assert_eq!(record.len(), 36);
        } else {
            let answer = expected["structuredContent"]["answer"].as_str().unwrap();
            assert_outcome(name, &response, answer);
        }
        hooks.extend(pushes(staged));
    }
    let expected: &[&str] = match name {
        "sessionless: accepted by the client alone" | "sessionless: approved in the app, once" => {
            &["Approved(None)", "Approved(Some(\"state\"))"]
        }
        "sessionless: an answer to another state" => &["Approved(None)", "Approved(None)"],
        "sessionless: a client that asks nobody" => &["Approved(None)", "Off"],
        _ => &["Approved(None)"],
    };
    assert_eq!(hooks, expected, "{name}");
}

#[tokio::test]
async fn the_question_before_push_hooks_run_is_asked_as_upstream_asks() {
    let staged = stage("wire/forge-tools.json").await;
    // Claude's adapter shows talia's questions; codex stands for one that does
    // not, as in the recording.
    staged.world.sessions.approvals.shown_by(&id(CLAUDE));
    // Below full access, so the hooks are asked about.
    let limited = staged.recorded["callers"]["limited"]["thread"].as_str();
    let limited = limited.unwrap().to_owned();
    let recorded = fixture("wire/client-input.json");
    for case in recorded["cases"].as_array().unwrap() {
        let instance = case["instance"].as_str().unwrap();
        let thread: ThreadId = id(match instance {
            CLAUDE => CLAUDE_LIMITED,
            _ => &limited,
        });
        let instance = id(instance);
        let _lease = staged.world.credentials.prepare(&thread, &instance).await;
        let session = staged.world.sessions.read(&thread).expect("a session");
        let authorization = session.authorization.reveal().to_owned();
        if case["name"].as_str().unwrap().starts_with("sessionless") {
            sessionless(&staged, &thread, &authorization, case).await;
        } else {
            in_session(&staged, &thread, &authorization, case).await;
        }
    }
}

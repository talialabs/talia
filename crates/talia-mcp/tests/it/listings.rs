//! `tools/list` for every kind of caller upstream was asked as.

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_mcp::DEFINITIONS;

use crate::support::{World, fixture, told};

/// Tool definitions as one caller is sent them.
async fn listed(world: &World, caller: &str, headers: &[(&str, &str)]) -> Vec<Value> {
    let (session, _lease) = world.sign_in(caller).await;
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/list",
        "params": { "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
        } },
    });
    let mut request = Request::post("/mcp")
        .header("authorization", session.authorization.reveal())
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", "tools/list");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body.to_string())).unwrap();
    let text = world.send(request).await.text().await;
    let mut answer: Value = serde_json::from_str(&text).unwrap();
    let tools = answer["result"]["tools"].take();
    serde_json::from_value(tools).unwrap()
}

#[tokio::test]
async fn every_caller_sees_what_upstream_lists() {
    let world = World::new();
    let recorded = fixture("listings.json");
    for caller in [
        "thread-claude",
        "thread-claude-browser-device",
        "thread-codex",
        "thread-claude-subagent",
    ] {
        let tools = listed(&world, caller, &[]).await;
        let names: Vec<&Value> = tools.iter().map(|tool| &tool["name"]).collect();
        assert_eq!(
            json!(names),
            told(&recorded["listings"][caller]),
            "{caller}"
        );
        for tool in &tools {
            let name = talia_agent_names::stored(tool["name"].as_str().unwrap());
            let definition = DEFINITIONS.iter().find(|it| it.name == name).unwrap();
            let description = talia_agent_names::text(&definition.description);
            assert_eq!(tool["description"], *description);
            let mut schema = definition.input_schema.clone();
            talia_agent_names::told(&mut schema);
            assert_eq!(tool["inputSchema"], schema);
        }
    }
}

#[tokio::test]
async fn agents_that_load_tools_are_listed_a_few() {
    let world = World::new();
    let recorded = fixture("listings.json");
    for (name, value) in [
        ("t3-tool-exposure", "deferred"),
        ("t3-tool-exposure", "deferred-proxy"),
        ("t3-direct-tools", "1"),
    ] {
        let tools = listed(&world, "thread-codex", &[(name, value)]).await;
        let names: Vec<&Value> = tools.iter().map(|tool| &tool["name"]).collect();
        let caller = format!("thread-codex + {name}: {value}");
        assert_eq!(
            json!(names),
            told(&recorded["listings"][&caller]),
            "{caller}"
        );
    }
}

#[tokio::test]
async fn settings_show_and_hide_tools() {
    let world = World::new();
    let has = async |name: &str| {
        let tools = listed(&world, "thread-claude", &[]).await;
        tools.iter().any(|tool| tool["name"] == name)
    };
    assert!(!has("thread_group").await);
    assert!(has("send_feedback").await);
    world.set(json!({ "threadGroupsEnabled": true, "agentFeedback": { "mode": "off" } }));
    assert!(has("thread_group").await);
    assert!(!has("send_feedback").await);
}

#[tokio::test]
async fn agents_are_offered_no_feedback_whatever_the_setting_says() {
    let world = World::without_feedback();
    for mode in ["auto", "on-request"] {
        world.set(json!({ "agentFeedback": { "mode": mode } }));
        let tools = listed(&world, "thread-claude", &[]).await;
        assert!(tools.iter().any(|tool| tool["name"] == "send_to_user"));
        assert!(!tools.iter().any(|tool| tool["name"] == "send_feedback"));
    }

    // An agent that calls it all the same is told so.
    let (session, _lease) = world.sign_in("thread-claude").await;
    let body = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "send_feedback", "arguments": {}, "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
        } },
    });
    let request = Request::post("/mcp")
        .header("authorization", session.authorization.reveal())
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", "tools/call")
        .header("mcp-name", "send_feedback");
    let request = request.body(Body::from(body.to_string())).unwrap();
    let text = world.send(request).await.text().await;
    assert!(
        text.contains("is not available here: this server sends feedback to nobody"),
        "{text}"
    );
}

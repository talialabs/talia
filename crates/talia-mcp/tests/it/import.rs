//! `talia_import`, which upstream does not have: who is offered it, and that no
//! agent imports without its person. What a yes brings is a test of the whole
//! server (`talia-server`, `first_turn::import_app`).

use serde_json::{Value, json};

use crate::client_input::post;
use crate::support::fixture;
use crate::threads::{Stage, stage_of};

const TOOL: &str = "talia_import";

async fn staged(has_other_app: bool) -> Stage {
    let mut recorded = fixture("wire/widget-tools.json");
    recorded["flagList"] = json!(null);
    recorded["otherApp"] = json!(has_other_app);
    // Its subagent, with a turn at work like itself.
    let seed = recorded["seed"].as_array_mut().unwrap();
    let mut child: Vec<Value> = { seed.iter() }
        .filter(|event| event["threadId"] == "t-full")
        .map(|event| event.to_string().replace("t-full", "t-worker"))
        .map(|event| serde_json::from_str(&event).unwrap())
        .collect();
    for (nth, event) in child.iter_mut().enumerate() {
        event["id"] = json!(format!("seed:worker:{nth}"));
        if event["type"] == "thread.created" {
            event["payload"]["lineage"] = json!({
                "parentThreadId": "t-full",
                "relationshipToParent": "subagent",
                "rootThreadId": "t-full",
            });
        }
    }
    seed.append(&mut child);
    stage_of(recorded, json!({})).await
}

async fn offers(stage: &Stage, authorization: &str) -> bool {
    let listed = stage.world.ask_as(authorization, "tools/list", json!({}));
    let listed = stage.passing_time(listed).await;
    let mut tools = listed["result"]["tools"].as_array().unwrap().iter();
    tools.any(|tool| tool["name"] == TOOL)
}

async fn call(stage: &Stage, authorization: &str, action: &str) -> Value {
    let params = json!({ "name": TOOL, "arguments": { "action": action } });
    let asked = stage.world.ask_as(authorization, "tools/call", params);
    stage.passing_time(asked).await["result"].take()
}

/// The import, by a client without a session that takes questions and answers
/// them itself.
async fn call_saying_yes(stage: &Stage, authorization: &str) -> Value {
    let headers = json!({"mcp-method": "tools/call", "mcp-name": TOOL,
        "mcp-protocol-version": "2026-07-28"});
    let mut params = json!({
        "name": TOOL,
        "arguments": { "action": "import" },
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": { "elicitation": { "form": {} } },
            "io.modelcontextprotocol/clientInfo": { "name": "mcp-test", "version": "1" }}});
    loop {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let sent = async {
            let answer = stage.world.send(post(authorization, &headers, &body)).await;
            answer.text().await
        };
        let answer = stage.passing_time(sent).await;
        let result = serde_json::from_str::<Value>(&answer).unwrap()["result"].take();
        if result["resultType"] != "input_required" {
            return result;
        }
        assert_eq!(
            params["requestState"],
            json!(null),
            "it asks again: {result}"
        );
        params["inputResponses"] = json!({ "import-from-other-app": { "action": "accept" } });
        params["requestState"] = result["requestState"].clone();
    }
}

#[tokio::test]
async fn it_is_offered_only_where_the_other_app_is() {
    for has_other_app in [false, true] {
        let stage = staged(has_other_app).await;
        let (session, _lease) = stage.world.sign_in("t-full").await;
        let agent = session.authorization.reveal();
        assert_eq!(offers(&stage, agent).await, has_other_app);
    }
}

#[tokio::test]
async fn nobody_imports_without_the_person() {
    let stage = staged(true).await;
    let brought = stage.state_dir().join("brought");
    let refused = |answer: &Value, words: &str| {
        let text = answer["content"][0]["text"].as_str().unwrap_or_default();
        assert_eq!(answer["isError"], true, "{answer}");
        assert!(text.contains(words), "{text}");
        assert!(!brought.exists(), "{text}");
    };

    // Looking is free. This agent's adapter shows no questions to a person.
    let (session, _full) = stage.world.sign_in("t-full").await;
    let agent = session.authorization.reveal();
    let looked = &call(&stage, agent, "look").await["structuredContent"];
    assert_eq!(looked["status"], "looked");
    assert_eq!(looked["canImport"], true);
    assert!(looked["report"].as_str().unwrap().contains("2 threads"));
    let answer = call(&stage, agent, "import").await;
    refused(&answer, "cannot ask the user for a yes");
    // Nor does it help that its client says yes to whatever it is asked.
    let answer = call_saying_yes(&stage, agent).await;
    refused(&answer, "cannot ask the user for a yes through this kind");

    let (worker, _worker) = stage.world.sign_in("t-worker").await;
    let worker = worker.authorization.reveal();
    assert!(!offers(&stage, worker).await);
    assert_eq!(call(&stage, worker, "import").await, json!(null));
    assert!(!brought.exists());

    // Its turn is over; it works for another machine; it is another machine.
    let (idle, _idle) = stage.world.sign_in("t-idle").await;
    let answer = call(&stage, idle.authorization.reveal(), "import").await;
    refused(&answer, "no longer owns an active thread run");
    let (linked, _linked) = stage.world.sign_in("t-linked").await;
    let answer = call(&stage, linked.authorization.reveal(), "look").await;
    refused(&answer, "started from another machine");
    let answer = call(&stage, "Bearer link-full-access", "look").await;
    refused(&answer, "signed in from outside a thread");
}

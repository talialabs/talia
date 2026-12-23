//! What Devin says in ways of its own: the work of its subagents, its messages
//! and the skills it knows (`devinAcp.ts`, `tests/oracle/devin.mjs`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_acp::flavor::Rewrite as _;
use talia_acp::model::ToolCall;
use talia_acp::testing::{Agent, Session, open_input, settle, usual};
use talia_acp_registry::devin::{Routing, named, subagent, with_skills};
use talia_provider::AdapterEvent;

use crate::devin::{flavor, program};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/devin.json")).unwrap()
}

fn cases(name: &str) -> Vec<Value> {
    let cases = fixture()[name].as_array().unwrap().clone();
    assert!(!cases.is_empty());
    cases
}

fn call(case: &Value) -> ToolCall {
    let mut data = serde_json::Map::new();
    if !case["meta"].is_null() {
        data.insert("meta".to_owned(), case["meta"].clone());
    }
    ToolCall {
        id: "t".to_owned(),
        kind: None,
        title: case["title"].as_str().map(str::to_owned),
        status: None,
        command: None,
        detail: None,
        data,
        changed_paths: None,
        approval_command: None,
    }
}

#[test]
fn an_update_goes_to_the_subagent_and_the_message_it_names() {
    for case in cases("updates") {
        let mut params = case["params"].as_object().unwrap().clone();
        assert!(Routing.update(&mut params));
        assert_eq!(Value::Object(params), case["becomes"], "{case}");
    }
}

#[test]
fn a_call_without_a_title_has_the_name_of_its_tool() {
    for case in cases("titles") {
        assert_eq!(json!(named(call(&case)).title), case["becomes"], "{case}");
    }
}

#[test]
fn a_call_says_that_a_subagent_started_or_is_over() {
    for case in cases("calls") {
        let report = subagent(&call(&case)).map(|report| {
            json!({
                "nativeTaskId": report.task,
                "childSessionId": report.session,
                "prompt": report.prompt,
                "title": report.title,
                "model": report.model,
                "status": report.status,
                "result": report.result,
            })
        });
        assert_eq!(report.unwrap_or(Value::Null), case["report"], "{case}");
    }
}

#[test]
fn a_known_skill_is_called_with_a_slash() {
    let skills = fixture()["skills"].as_array().unwrap().clone();
    let skills: Vec<Value> = skills.iter().map(|name| json!({"name": name})).collect();
    for case in cases("texts") {
        let becomes = with_skills(case["text"].as_str().unwrap(), &skills);
        assert_eq!(json!(becomes), case["becomes"], "{case}");
    }
}

/// The last state of every item, by thread, in the order they first came.
#[derive(Default)]
struct Seen {
    items: Vec<Value>,
    tasks: Vec<Value>,
}

impl Seen {
    fn hear(&mut self, events: Vec<AdapterEvent>) {
        for event in events {
            match event {
                AdapterEvent::TurnItemUpdated { item, .. } => {
                    let item = serde_json::to_value(item).unwrap();
                    match self.items.iter_mut().find(|it| it["id"] == item["id"]) {
                        Some(known) => *known = item,
                        None => self.items.push(item),
                    }
                }
                AdapterEvent::SubagentUpdated { subagent, .. } => {
                    self.tasks.push(serde_json::to_value(subagent).unwrap());
                }
                _ => {}
            }
        }
    }

    fn of<'a>(&'a self, thread: &Value, kind: &str) -> Vec<&'a Value> {
        let all = self.items.iter();
        all.filter(|it| it["threadId"] == *thread && it["type"] == kind)
            .collect()
    }

    fn texts(&self, thread: &Value) -> Vec<&str> {
        let said = self.of(thread, "assistant_message");
        said.iter().filter_map(|it| it["text"].as_str()).collect()
    }
}

struct Devin {
    agent: Agent,
    session: Session,
    seen: Seen,
    _folder: tempfile::TempDir,
}

impl Devin {
    async fn open() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let agent = Agent::new(usual());
        let config = json!({"source": "local", "commandPath": program(folder.path(), "devin")});
        let mut input = open_input("full-access", None);
        input.runtime_policy.cwd = Some(folder.path().display().to_string());
        let session = Session::open(&agent, flavor(config), input).await.unwrap();
        Self {
            agent,
            session,
            seen: Seen::default(),
            _folder: folder,
        }
    }

    fn update(&self, update: Value) {
        self.agent.update(0, "native-1", update);
    }

    fn says(&self, text: &str, message: &str, child: Option<&str>) {
        let mut meta = json!({"cognition.ai/streamingMessageId": message});
        if let Some(child) = child {
            meta["cognition.ai/subagent_context"] = json!({"parentAgentId": child});
        }
        self.update(json!({
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text},
            "_meta": meta,
        }));
    }

    fn subagent(&self, meta: Value) {
        self.update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "launch",
            "status": "in_progress", "_meta": meta,
        }));
    }

    async fn hear(&mut self) {
        settle().await;
        let events = self.session.rest().await;
        self.seen.hear(events);
    }

    fn child(&self) -> Value {
        self.seen.tasks.last().unwrap()["childThreadId"].clone()
    }
}

fn started(model: &str) -> Value {
    json!({"cognition.ai/subagent_started": {
        "agentId": "child-a", "title": "Map it", "task": "Run pwd.", "model": model,
        "isBackground": true,
    }})
}

fn completed(success: bool) -> Value {
    json!({"cognition.ai/subagent_completed": {
        "agentId": "child-a", "success": success, "summary": "Final report: ONE",
    }})
}

/// Upstream's case (`AcpAdapter.test.ts`, "keeps Devin parent paragraphs intact
/// while projecting native child work").
#[tokio::test]
async fn a_subagents_work_is_in_its_thread_and_the_reply_stays_whole() {
    let mut devin = Devin::open().await;
    let turn = devin.session.next_turn("map");
    let prompt = devin.session.start(turn).await;
    let command = json!({
        "sessionId": "native-1", "command": "true acp-mcp-call task_status {}",
    });
    let terminal = devin.agent.ask(0, "terminal/create", command).await;
    let in_child = json!({"cognition.ai/subagent_context": {"parentAgentId": "child-a"}});
    devin.subagent(started(" \t "));
    devin.subagent(started("SWE"));
    devin.says("Map (command", "parent", None);
    devin.update(json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "parent-tool",
        "status": "completed", "title": "Parent tool finished",
    }));
    let mut named = in_child.clone();
    named["cognition.ai/inferenceToolName"] = json!("find_symbol");
    devin.update(json!({
        "sessionUpdate": "tool_call", "toolCallId": "child-pwd", "title": "Tool",
        "kind": "execute", "status": "in_progress", "rawInput": {"command": "pwd"},
        "_meta": in_child,
    }));
    devin.update(json!({
        "sessionUpdate": "tool_call", "toolCallId": "child-named", "title": "Tool",
        "kind": "other", "status": "completed", "_meta": named,
    }));
    devin.update(json!({
        "sessionUpdate": "tool_call", "toolCallId": "child-mcp", "title": "Ran command",
        "kind": "execute", "status": "completed",
        "content": [{"type": "terminal", "terminalId": terminal["result"]["terminalId"]}],
        "_meta": in_child,
    }));
    devin.says(" -> event).", "parent", None);
    devin.update(json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "child-pwd",
        "status": "completed", "rawOutput": "probe-workspace", "_meta": in_child,
    }));
    devin.says("Checking.", "progress", Some("child-a"));
    for piece in ["O", "N", "E"] {
        devin.says(piece, "result", Some("child-a"));
    }
    devin.subagent(completed(true));
    devin.hear().await;
    devin
        .agent
        .reply(&prompt, json!({"stopReason": "end_turn"}));
    devin.hear().await;

    let seen = &devin.seen;
    let task = seen.tasks.last().unwrap();
    assert_eq!(seen.tasks[0]["model"], Value::Null);
    let shown = ["model", "status", "result", "prompt", "title"].map(|key| task[key].clone());
    let wanted = json!([
        "SWE",
        "completed",
        "Final report: ONE",
        "Run pwd.",
        "Map it"
    ]);
    assert_eq!(json!(shown), wanted);

    let (parent, child) = (json!("thread-1"), devin.child());
    assert_eq!(seen.texts(&parent), ["Map (command -> event)."]);
    assert_eq!(seen.texts(&child), ["Checking.", "ONE"]);
    let calls: BTreeMap<String, Value> = seen
        .of(&child, "dynamic_tool")
        .iter()
        .map(|it| (it["toolName"].as_str().unwrap().to_owned(), (*it).clone()))
        .collect();
    let names: Vec<&String> = calls.keys().collect();
    assert_eq!(names, ["Ran command", "find_symbol", "t3-code.task_status"]);
    assert_eq!(calls["Ran command"]["output"], "probe-workspace");
    let tools = seen.of(&parent, "dynamic_tool");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["title"], "Parent tool finished");
}

/// One in the background works on after the turn, and its end comes with a call
/// of the thread's own session.
#[tokio::test]
async fn a_background_subagent_is_heard_after_its_turn() {
    for (success, status) in [(true, "completed"), (false, "failed")] {
        for in_a_turn in [false, true] {
            let mut devin = Devin::open().await;
            let turn = devin.session.next_turn("map");
            let prompt = devin.session.start(turn).await;
            devin.subagent(started("SWE"));
            devin.hear().await;
            devin
                .agent
                .reply(&prompt, json!({"stopReason": "end_turn"}));
            devin.hear().await;
            assert_eq!(devin.seen.tasks.last().unwrap()["status"], "running");

            if in_a_turn {
                let turn = devin.session.next_turn("and now");
                devin.session.start(turn).await;
            }
            devin.says("Still ", "late", Some("child-a"));
            devin.says("here.", "late", Some("child-a"));
            devin.hear().await;
            assert_eq!(devin.seen.texts(&devin.child()), ["Still here."]);
            devin.subagent(completed(success));
            devin.hear().await;
            let task = devin.seen.tasks.last().unwrap();
            assert_eq!(task["status"], status);
            assert_eq!(task["result"], "Final report: ONE");
            // Told again with all that began one, it is no other.
            let written = devin.seen.tasks.len();
            let mut again = started("SWE");
            again["cognition.ai/subagent_completed"] =
                completed(success)["cognition.ai/subagent_completed"].clone();
            devin.subagent(again.clone());
            if !in_a_turn {
                let turn = devin.session.next_turn("and now");
                devin.session.start(turn).await;
                devin.subagent(again);
            }
            devin.hear().await;
            assert_eq!(devin.seen.tasks.len(), written);
            let mut ids: Vec<&Value> = devin.seen.tasks.iter().map(|it| &it["id"]).collect();
            ids.dedup();
            assert_eq!(ids.len(), 1);
        }
    }
}

#[tokio::test]
async fn devin_is_asked_for_its_own_words_and_told_a_skill_its_way() {
    let mut devin = Devin::open().await;
    let greeting = devin.agent.heard("initialize").await;
    assert_eq!(
        greeting.params()["clientCapabilities"]["_meta"],
        json!({"cognition.ai/subagentSupport": true, "cognition.ai/messageGrouping": true})
    );
    devin.update(json!({
        "sessionUpdate": "available_commands_update",
        "availableCommands": [
            {"name": "review", "description": "", "_meta": {"cognition.ai/category": "Skills"}},
            {"name": "status", "description": ""},
        ],
    }));
    settle().await;
    let turn = devin.session.next_turn("$review and $status");
    let prompt = devin.session.start(turn).await;
    // It is a command of Devin's now, and stands alone.
    assert_eq!(
        prompt.params()["prompt"],
        json!([{"type": "text", "text": "/review and $status"}])
    );
}

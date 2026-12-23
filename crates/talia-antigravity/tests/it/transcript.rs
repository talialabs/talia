//! What is read out of a subagent's record, against upstream's answers
//! (`tests/oracle/transcript.mjs`).

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};
use talia_acp::flavor::{EntryContent, SiblingLaunch, TranscriptEntry, TranscriptQuery};
use talia_acp::model::CallStatus;
use talia_acp::testing::{Agent, Session, settle, soon};
use talia_antigravity::child_work::child_work;
use talia_antigravity::transcript::{Options, subagent_transcript, transcript_entries};
use talia_provider::AdapterEvent;

use crate::session::{agy, flavor, invoke_subagent, opening, turn};

/// The fixture, with its runs of one character written out again.
fn cases() -> Value {
    let mut packed = include_str!("../fixtures/transcript.json");
    let mut written = String::new();
    while let Some((before, rest)) = packed.split_once('⟦') {
        let (run, after) = rest.split_once('⟧').unwrap();
        let mut run = run.chars();
        let character = run.next().unwrap();
        let count: usize = run.as_str().parse().unwrap();
        written.push_str(before);
        written.extend(std::iter::repeat_n(character, count));
        packed = after;
    }
    written.push_str(packed);
    serde_json::from_str(&written).unwrap()
}

/// An entry as upstream writes it.
fn shown(entry: &TranscriptEntry) -> Value {
    let mut shown = match &entry.content {
        EntryContent::Reasoning {
            title,
            text,
            running,
        } => json!({
            "kind": "reasoning",
            "title": title,
            "text": text,
            "status": if *running { "running" } else { "completed" },
        }),
        EntryContent::Assistant(text) => json!({"kind": "assistant_message", "text": text}),
        EntryContent::User(text) => json!({"kind": "user_message", "text": text}),
        EntryContent::Error(message) => json!({"kind": "error", "message": message}),
        EntryContent::Tool { call, interrupted } => {
            let status = match call.status {
                Some(CallStatus::Completed) => "completed",
                Some(CallStatus::Failed) => "failed",
                _ => "inProgress",
            };
            let mut tool = json!({
                "toolCallId": call.id,
                "kind": call.kind,
                "status": status,
                "data": call.data,
            });
            if let Some(title) = &call.title {
                tool["title"] = json!(title);
            }
            if let Some(command) = &call.command {
                tool["command"] = json!(command);
            }
            let mut shown = json!({"kind": "tool", "toolCall": tool});
            if *interrupted {
                shown["projectedStatus"] = json!("interrupted");
            }
            shown
        }
    };
    shown["itemId"] = json!(entry.id);
    if let Some(child) = &entry.child {
        shown["childKey"] = json!(child);
    }
    if let Some(at) = entry.created_at {
        shown["createdAt"] = json!(talia_prims::datetime::DateTimeUtc::from(at).format_iso());
    }
    shown
}

fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

#[test]
fn a_transcript_is_read_as_upstream_reads_it() {
    let folder = tempfile::tempdir().unwrap();
    for case in cases()["entries"].as_array().unwrap() {
        let given = &case["options"];
        let options = Options {
            prompt: text(&given["prompt"]).unwrap(),
            prefix: text(&given["childPrefix"]).unwrap_or(""),
            label: text(&given["childLabel"]),
            finalize: given["finalize"] == true,
            truncated: given["truncated"] == true,
        };
        let contents = text(&case["contents"]).unwrap();
        let read = transcript_entries(folder.path(), contents, &options);
        let read: Vec<Value> = read.iter().map(shown).collect();
        assert_eq!(json!(read), case["entries"], "{}", case["name"]);
    }
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value > 0x7f {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// A field of a protobuf message that holds bytes.
fn field(number: u64, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    varint(&mut out, number * 8 + 2);
    varint(&mut out, value.len() as u64);
    out.extend_from_slice(value);
    out
}

fn word(number: u64, value: &Value) -> Vec<u8> {
    field(number, value.as_str().unwrap().as_bytes())
}

/// The row of the parent's database that a case describes.
fn row(root: &Path, row: &Value) -> (i64, i64, i64, Vec<u8>) {
    let idx = row["idx"].as_i64().unwrap();
    if let Some(bytes) = row["bytes"].as_array() {
        let bytes = bytes.iter().map(|byte| byte.as_u64().unwrap() as u8);
        return (idx, 127, 0, bytes.collect());
    }
    if let Some(calls) = row["calls"].as_array() {
        let calls: Vec<u8> = calls
            .iter()
            .flat_map(|call| field(7, &[word(1, &call[0]), word(2, &call[1])].concat()))
            .collect();
        return (idx, 14, 0, field(20, &calls));
    }
    let children = row["children"].as_array().unwrap();
    let specs = children
        .iter()
        .flat_map(|child| field(9, &[word(2, &child[0]), word(3, &child[1])].concat()));
    let results = children.iter().flat_map(|child| {
        let mut result = word(1, &child[2]);
        if let Some(named) = child[3].as_str() {
            let address = format!(
                "file://{}/antigravity-acp/brain/{named}/.system_generated/logs/transcript.jsonl",
                root.display()
            );
            result.extend(field(2, address.as_bytes()));
        }
        field(10, &result)
    });
    let invoke: Vec<u8> = specs.chain(results).collect();
    let metadata = field(5, &field(4, &word(1, &row["call"])));
    let payload = [metadata, field(143, &invoke)].concat();
    (idx, 127, row["format"].as_i64().unwrap(), payload)
}

#[test]
fn a_call_is_matched_with_its_record_as_upstream_matches_it() {
    for case in cases()["reads"].as_array().unwrap() {
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        let brain = root.join("antigravity-acp/brain");
        for (name, contents) in case["files"].as_object().unwrap() {
            let file = brain.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, contents.as_str().unwrap()).unwrap();
        }
        let asked = &case["query"];
        let session = text(&asked["rootSessionId"]).unwrap();
        if let Some(rows) = case["rows"].as_array() {
            let conversations = root.join("antigravity-acp/conversations");
            std::fs::create_dir_all(&conversations).unwrap();
            let file = conversations.join("7d40e54d-5977-4239-940b-246cdd81a12b.db");
            let database = Connection::open(file).unwrap();
            database
                .execute(
                    "CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, step_format INTEGER, step_payload BLOB)",
                    [],
                )
                .unwrap();
            for described in rows {
                database
                    .execute(
                        "INSERT INTO steps VALUES (?, ?, ?, ?)",
                        row(&root, described),
                    )
                    .unwrap();
            }
        }
        let siblings = asked["siblings"].as_array().unwrap();
        let query = TranscriptQuery {
            session: session.to_owned(),
            task: text(&asked["nativeTaskId"]).unwrap().to_owned(),
            child_session: text(&asked["childSessionId"]).map(str::to_owned),
            title: text(&asked["launch"]["title"]).map(str::to_owned),
            prompt: text(&asked["launch"]["prompt"]).unwrap().to_owned(),
            instance: "antigravity".parse().unwrap(),
            siblings: siblings
                .iter()
                .map(|sibling| SiblingLaunch {
                    task: text(&sibling["nativeTaskId"]).unwrap().to_owned(),
                    title: text(&sibling["title"]).map(str::to_owned),
                    prompt: text(&sibling["prompt"]).unwrap().to_owned(),
                })
                .collect(),
            finalize: asked["finalize"] == true,
        };
        // `orchestration.getNativeChildWork` answers from the same records.
        let children = child_work(&root, &query);
        assert_eq!(json!(children), case["children"], "{}", case["name"]);
        let read = subagent_transcript(&root, &query);
        let entries: Vec<Value> = read.entries.iter().map(shown).collect();
        assert_eq!(json!(entries), case["found"]["entries"], "{}", case["name"]);
        assert_eq!(
            read.model.as_deref(),
            case["found"]["model"].as_str(),
            "{}",
            case["name"]
        );
    }
}

/// What is shown in the subagent's thread: each item's kind and words.
fn written(events: &[AdapterEvent]) -> Vec<(String, String)> {
    let items = events.iter().filter_map(|event| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(item).ok(),
        _ => None,
    });
    items
        .filter(|item| item["threadId"] != "thread-1" && item["type"] != "user_message")
        .map(|item| {
            let words = item["text"].as_str().or(item["input"].as_str());
            (
                item["type"].as_str().unwrap().to_owned(),
                words.unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn says(text: &str) -> impl Fn(&AdapterEvent) -> bool {
    move |event| {
        written(std::slice::from_ref(event))
            .iter()
            .any(|(_, words)| words == text)
    }
}

/// The records of a subagent `child-1` of the session `native-1`, and how to
/// write more of them.
fn records(brain: PathBuf) -> impl Fn(&str, String) {
    let put = move |name: &str, contents: String| {
        let file = brain.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, contents).unwrap();
    };
    put(
        "native-1/.system_generated/subagents/child-1.json",
        json!({"conversationId": "child-1"}).to_string(),
    );
    put(
        "child-1/.system_generated/messages/launch.json",
        json!({
            "sender": "native-1",
            "sourceMetadata": {"tool": {"toolCall": {
                "id": "call-1", "name": "invoke_subagent",
                "argumentsJson": json!({"Role": "Reviewer", "Prompt": "Read the change."}).to_string(),
            }}},
        })
        .to_string(),
    );
    put
}

#[tokio::test]
async fn what_a_subagent_says_is_written_into_its_thread_as_it_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let flavor = flavor(folder.path());
    let put = records(flavor.instance.profile.join("antigravity-acp/brain"));
    let transcript = "child-1/.system_generated/logs/transcript.jsonl";
    let mut lines = vec![json!({
        "step_index": 1, "type": "PLANNER_RESPONSE", "thinking": "Where is it?",
        "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"git diff\""}}],
    })];
    let text = |lines: &[Value]| {
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    };
    put(transcript, text(&lines));

    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor, opening(None)).await.unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    agent.update(0, "native-1", invoke_subagent());
    let began = session.until(says("git diff")).await;
    assert_eq!(
        written(&began),
        [
            ("reasoning".to_owned(), "Where is it?".to_owned()),
            ("command_execution".to_owned(), "git diff".to_owned()),
        ]
    );

    lines.push(json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "diff"}));
    lines.push(json!({"step_index": 3, "type": "PLANNER_RESPONSE", "content": "It is fine."}));
    put(transcript, text(&lines));
    session.clock.advance(Duration::from_millis(2_000)).await;
    let more = session.until(says("It is fine.")).await;
    // What was said before is not written again.
    assert_eq!(
        written(&more),
        [
            ("command_execution".to_owned(), "git diff".to_owned()),
            ("assistant_message".to_owned(), "It is fine.".to_owned()),
        ]
    );

    let report = json!({
        "id": "report", "sender": "child-1", "timestamp": "2026-01-01T00:01:00Z",
        "content": "Read.",
    });
    put(
        "native-1/.system_generated/messages/report.json",
        report.to_string(),
    );
    let launched = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "call-1",
        "status": "completed", "rawOutput": "Started.",
    });
    agent.update(0, "native-1", launched);
    let usage = json!({"sessionUpdate": "usage_update", "used": 1, "size": 10});
    agent.update(0, "native-1", usage);
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));
    // The subagent has reported: the next look at its records finds it idle.
    for _ in 0..3 {
        settle().await;
        session.clock.advance(Duration::from_millis(1_000)).await;
    }
    let result = |event: &AdapterEvent| {
        matches!(event, AdapterEvent::SubagentUpdated { subagent, .. }
            if subagent.result.as_ref().is_some_and(|it| it.as_str() == "It is fine."))
    };
    session.until(result).await;
}

#[tokio::test]
async fn what_a_subagent_had_still_to_say_comes_before_the_news_that_it_is_over() {
    let folder = tempfile::tempdir().unwrap();
    let flavor = flavor(folder.path());
    let put = records(flavor.instance.profile.join("antigravity-acp/brain"));
    let transcript = "child-1/.system_generated/logs/transcript.jsonl";
    let thought = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "thinking": "Where is it?"});
    put(transcript, format!("{thought}\n"));

    let agent = Agent::new(agy());
    let mut session = Session::open(&agent, flavor, opening(None)).await.unwrap();
    let first = turn(&mut session, "go", "antigravity-default");
    let prompt = session.start(first).await;
    agent.update(0, "native-1", invoke_subagent());
    session.until(says("Where is it?")).await;

    // It reports and the turn ends before the next look at its record.
    let reply = json!({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "It is fine."});
    put(transcript, format!("{thought}\n{reply}\n"));
    let report = json!({
        "id": "report", "sender": "child-1", "timestamp": "2026-01-01T00:01:00Z",
        "content": "Read.",
    });
    put(
        "native-1/.system_generated/messages/report.json",
        report.to_string(),
    );
    let launched = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "call-1",
        "status": "completed", "rawOutput": "Started.",
    });
    agent.update(0, "native-1", launched);
    let usage = json!({"sessionUpdate": "usage_update", "used": 1, "size": 10});
    agent.update(0, "native-1", usage);
    agent.reply(&prompt, json!({"stopReason": "end_turn"}));

    let over = |event: &AdapterEvent| {
        matches!(event, AdapterEvent::SubagentUpdated { subagent, .. }
            if subagent.completed_at.is_some() || format!("{:?}", subagent.status) == "Idle")
    };
    let events = session.until(over).await;
    let said = ("assistant_message".to_owned(), "It is fine.".to_owned());
    assert!(written(&events).contains(&said));
    let last = events.iter().rev().find(|event| over(event));
    let Some(AdapterEvent::SubagentUpdated { subagent, .. }) = last else {
        unreachable!();
    };
    let result = subagent.result.as_deref();
    assert_eq!(result, Some("It is fine."));
}

#[tokio::test]
async fn a_turn_that_is_stopped_or_fails_closes_what_its_subagent_was_doing() {
    for stops in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let flavor = flavor(folder.path());
        let put = records(flavor.instance.profile.join("antigravity-acp/brain"));
        let transcript = "child-1/.system_generated/logs/transcript.jsonl";
        let call = json!({
            "step_index": 1, "type": "PLANNER_RESPONSE",
            "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"git diff\""}}],
        });
        put(transcript, format!("{call}\n"));

        let agent = Agent::new(agy());
        let mut session = Session::open(&agent, flavor, opening(None)).await.unwrap();
        let first = turn(&mut session, "go", "antigravity-default");
        let prompt = session.start(first).await;
        agent.update(0, "native-1", invoke_subagent());
        let mut events = session.until(says("git diff")).await;
        // Said after the last look at the record.
        let more = json!({"step_index": 3, "type": "PLANNER_RESPONSE", "content": "Half way."});
        put(transcript, format!("{call}\n{more}\n"));
        if stops {
            let stop = session.stop();
            agent.heard("session/cancel").await;
            agent.reply(&prompt, json!({"stopReason": "cancelled"}));
            soon("the Stop", stop).await.unwrap().unwrap();
        } else {
            agent.die(0);
        }
        let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        events.extend(session.until(over).await);
        events.extend(session.rest().await);

        let said = ("assistant_message".to_owned(), "Half way.".to_owned());
        assert!(written(&events).contains(&said), "{stops}: {events:?}");
        // The last word on each row of its thread.
        let mut rows = std::collections::HashMap::new();
        for event in &events {
            if let AdapterEvent::TurnItemUpdated { item, .. } = event {
                let item = serde_json::to_value(item).unwrap();
                if item["threadId"] != "thread-1" {
                    rows.insert(item["id"].to_string(), item["status"].clone());
                }
            }
        }
        let left = |status: &&Value| *status == "running" || *status == "pending";
        assert_eq!(rows.values().find(left), None, "{stops}: {rows:?}");
    }
}

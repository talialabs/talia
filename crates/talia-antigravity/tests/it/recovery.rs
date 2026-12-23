//! `agy` reports only a summary of what the server's own tools answered; the
//! answers come from what the MCP endpoint kept. The scripts and what they
//! expect are those of upstream's `AntigravityAdapter.test.ts`.

use serde_json::{Map, Value, json};
use talia_acp::testing::{Agent, Heard, Session, settle};
use talia_model::ThreadId;
use talia_provider::{AdapterEvent, ToolAnswer};

use crate::session::{agy, flavor, opening, turn};

/// A turn that runs, with every state its items were shown in.
struct Run {
    agent: Agent,
    session: Session,
    prompt: Heard,
    items: Vec<Value>,
    _folder: tempfile::TempDir,
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

impl Run {
    async fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let agent = Agent::new(agy());
        let mut session = Session::open(&agent, flavor(folder.path()), opening(None))
            .await
            .unwrap();
        let first = turn(&mut session, "turn 1", "antigravity-default");
        let prompt = session.start(first).await;
        Self {
            agent,
            session,
            prompt,
            items: Vec::new(),
            _folder: folder,
        }
    }

    fn thread(&self) -> ThreadId {
        self.session.thread.app_thread_id.clone().expect("a thread")
    }

    fn keep(&mut self, events: Vec<AdapterEvent>) {
        let items = events.iter().filter_map(|event| match event {
            AdapterEvent::TurnItemUpdated { item, .. } => serde_json::to_value(item).ok(),
            _ => None,
        });
        self.items.extend(items);
    }

    /// Lets the adapter take in what was sent.
    async fn read(&mut self) {
        settle().await;
        let events = self.session.rest().await;
        self.keep(events);
    }

    async fn end(&mut self) {
        self.agent
            .reply(&self.prompt, json!({"stopReason": "end_turn"}));
        let over = |event: &AdapterEvent| matches!(event, AdapterEvent::TurnTerminal { .. });
        let events = self.session.until(over).await;
        self.keep(events);
    }

    fn call(&self, id: &str, title: &str, input: Value) {
        let update = json!({
            "sessionUpdate": "tool_call", "toolCallId": id, "title": title,
            "kind": "other", "status": "in_progress", "rawInput": input,
        });
        self.agent.update(0, "native-1", update);
    }

    fn start_call(&self, id: &str, tool: &str, input: Value) {
        self.call(id, &format!("Run mcp_t3-code_{tool}"), input);
    }

    fn update(&self, id: &str, status: &str, extra: Value) {
        let mut update = json!({
            "sessionUpdate": "tool_call_update", "toolCallId": id, "status": status,
        });
        for (key, value) in object(&extra) {
            update[key] = value;
        }
        self.agent.update(0, "native-1", update);
    }

    fn done(&self, id: &str, output: Value) {
        self.update(id, "completed", json!({ "rawOutput": output }));
    }

    fn completed(&self, id: &str) {
        self.update(id, "completed", json!({}));
    }

    fn record(&self, tool: &str, input: Value, output: Value) {
        let thread = self.thread();
        self.session.mcp.record_tool_result(ToolAnswer {
            thread_id: &thread,
            credential_id: "credential",
            epoch: self.session.mcp.tool_result_epoch(&thread),
            tool,
            input: &object(&input),
            output,
        });
    }

    fn sent(&self, message: &str) {
        let (input, output) = (
            json!({ "message": message }),
            json!({ "sentMessage": message }),
        );
        self.record("send_to_user", input, output);
    }

    fn of_call(&self, id: &str) -> impl Iterator<Item = &Value> {
        let id = json!(id);
        let items = self.items.iter();
        items.filter(move |item| item["nativeItemRef"]["nativeId"] == id)
    }

    /// The item as it was last shown.
    fn item(&self, id: &str) -> &Value {
        self.of_call(id).last().expect("the call is shown")
    }
}

fn compact(item: &Value) -> Option<Value> {
    talia_timeline::compact_dynamic_output(item.get("output")?, None)
}

/// `htmlRenderFromToolItem`
fn page_of(item: &Value) -> Value {
    let compact = compact(item).filter(|compact| compact["isError"] != true);
    compact.map_or(Value::Null, |compact| compact["htmlRender"].clone())
}

/// `sentMessageFromToolItem`
fn message_of(item: &Value) -> Value {
    let compact = compact(item).filter(|compact| compact["isError"] != true);
    compact.map_or(Value::Null, |compact| compact["sentMessage"].clone())
}

#[tokio::test]
async fn a_page_is_shown_when_agy_reports_only_a_summary() {
    let page = |name: &str| json!({ "attachmentId": format!("thread-1-{name}-html"), "title": "Revenue", "height": 240 });
    let rows: String = (0..500)
        .map(|row| format!("<tr><td>Row {row}</td></tr>"))
        .collect();
    let report =
        json!({"html": format!("<table>{rows}</table>"), "title": "Revenue", "height": 240});
    let failed = json!({"html": "<p>Revenue</p>", "title": "Revenue", "height": 240});
    let errored = json!({"html": "<p>Revenue error</p>", "title": "Revenue", "height": 240});
    let telemetry = json!({
        "html": format!("<ul>{}</ul>", rows.replace("tr", "li")),
        "title": "Telemetry", "height": 411,
    });
    let proxied = json!({"html": "<p>Proxied chart</p>", "title": "Proxied", "height": 300});
    let error = json!({"result": {"isError": true, "content": []}});

    let mut run = Run::start().await;
    let thread = run.thread();
    let publish = |input: &Value, name: &str| {
        let mcp = &run.session.mcp;
        mcp.record_html_render(&thread, &object(input), page(name));
    };
    let start = |id: &str, input: &Value| run.call(id, "Running html_render", input.clone());
    for (id, input) in [
        ("published", &report),
        (
            "unpublished",
            &json!({"html": "<p>Costs</p>", "title": "Revenue", "height": 240}),
        ),
        ("failed", &failed),
        ("error", &errored),
    ] {
        start(id, input);
    }
    publish(&report, "report");
    publish(&failed, "failed");
    publish(&errored, "error");
    run.done("unpublished", json!("Summary of unpublished"));
    run.update(
        "failed",
        "failed",
        json!({"rawOutput": "Summary of failed"}),
    );
    run.done("published", json!("Summary of published"));
    run.done("published", json!("Summary of published"));
    run.done("error", error.clone());
    for (name, input) in [("failed", &failed), ("error", &errored)] {
        let retry = format!("{name}-retry");
        start(&retry, input);
        // The calls before have taken their pages by now.
        settle().await;
        publish(input, &retry);
        if name == "failed" {
            run.update(name, "failed", json!({"rawOutput": "Summary of failed"}));
        } else {
            run.done(name, error.clone());
        }
        run.done(&retry, json!(format!("Summary of {retry}")));
    }
    settle().await;
    publish(&report, "replacement");
    run.done("published", json!({"htmlRender": page("replacement")}));
    run.done("published", json!("Summary of published"));

    let mut summed = telemetry.clone();
    summed["toolSummary"] = json!("Render telemetry");
    run.call("agy-1.5.8", "Run mcp_t3-code_html_render", summed);
    publish(&telemetry, "agy-1.5.8");
    run.completed("agy-1.5.8");
    let proxy = json!({
        "name": "html_render", "arguments": proxied, "toolSummary": "Render proxied",
    });
    run.call("tool-call-proxy", "Run mcp_t3-code_tool_call", proxy);
    publish(&proxied, "tool-call-proxy");
    run.completed("tool-call-proxy");
    run.end().await;

    let replaced = |name: &str| json!({ "htmlRender": page(name) });
    let expected = [
        (
            "published",
            "completed",
            page("replacement"),
            replaced("replacement"),
        ),
        (
            "unpublished",
            "completed",
            Value::Null,
            json!("Summary of unpublished"),
        ),
        ("failed", "failed", Value::Null, json!("Summary of failed")),
        ("error", "completed", Value::Null, json!([])),
        (
            "failed-retry",
            "completed",
            page("failed-retry"),
            replaced("failed-retry"),
        ),
        (
            "error-retry",
            "completed",
            page("error-retry"),
            replaced("error-retry"),
        ),
        (
            "agy-1.5.8",
            "completed",
            page("agy-1.5.8"),
            replaced("agy-1.5.8"),
        ),
        (
            "tool-call-proxy",
            "completed",
            page("tool-call-proxy"),
            replaced("tool-call-proxy"),
        ),
    ];
    for (id, status, shown, output) in expected {
        let item = run.item(id);
        let got = json!([
            item["status"],
            item["toolName"],
            page_of(item),
            item["output"]
        ]);
        let want = json!([status, "t3-code.html_render", shown, output]);
        assert_eq!(got, want, "{id}");
    }
    let published: Vec<Value> = run
        .of_call("published")
        .filter(|item| item["status"] == "completed")
        .map(page_of)
        .collect();
    let shown = [
        page("report"),
        page("report"),
        page("replacement"),
        page("replacement"),
    ];
    assert_eq!(published, shown);
    for input in [&report, &failed, &errored, &telemetry, &proxied] {
        let left = run
            .session
            .mcp
            .take_html_render(&thread, &object(input), None);
        assert_eq!(left, None);
    }
}

#[tokio::test]
async fn an_answer_is_recovered_when_agy_reports_none_or_a_summary() {
    let status = "### Current Status\n\nAll checks are passing.";
    let streaming = "Streamed while running.";
    let late = "Confirmed on a later completion.";
    let late_error = "Late explicit error.";
    let unfinished = "Still running when turn ended.";
    let shot = "A".repeat(12 * 1024 * 1024);
    let image =
        |data: &str| json!({"content": [{"type": "image", "mimeType": "image/png", "data": data}]});

    let mut run = Run::start().await;
    let thread = run.thread();
    let first_epoch = run.session.mcp.tool_result_epoch(&thread);
    run.start_call(
        "send-empty",
        "send_to_user",
        json!({"message": status, "toolSummary": "Send status update"}),
    );
    run.sent(status);
    run.completed("send-empty");
    run.update("send-empty", "in_progress", json!({}));
    run.done("send-empty", json!("Summary replay"));

    let sending = |message: &str| json!({ "message": message });
    run.start_call("send-streaming", "send_to_user", sending(streaming));
    run.sent(streaming);
    let reported = json!({"rawOutput": {"sentMessage": streaming}});
    run.update("send-streaming", "in_progress", reported);
    run.done("send-streaming", json!({ "sentMessage": streaming }));
    run.start_call(
        "send-streaming-unpublished",
        "send_to_user",
        sending(streaming),
    );
    run.completed("send-streaming-unpublished");

    run.start_call("send-errored", "send_to_user", sending("Denied"));
    run.done(
        "send-errored",
        json!({"result": {
            "isError": true,
            "structuredContent": {"sentMessage": "Denied"},
            "content": [{"type": "text", "text": "Denied by policy"}],
        }}),
    );
    run.done("send-errored", json!("Summary of denied"));

    run.start_call("send-late", "send_to_user", sending(late));
    run.completed("send-late");
    // It looked before the answer was there.
    run.read().await;
    run.sent(late);
    run.done("send-late", json!({ "sentMessage": late }));
    run.start_call("send-late-unpublished", "send_to_user", sending(late));
    run.completed("send-late-unpublished");

    run.start_call("send-late-error", "send_to_user", sending(late_error));
    run.completed("send-late-error");
    run.read().await;
    run.record(
        "send_to_user",
        sending(late_error),
        json!({"isError": true}),
    );
    run.done(
        "send-late-error",
        json!({"result": {"isError": true, "content": [{"type": "text", "text": "Denied late"}]}}),
    );
    run.start_call(
        "send-late-error-sibling",
        "send_to_user",
        sending(late_error),
    );
    run.completed("send-late-error-sibling");

    run.start_call("send-late-args", "send_to_user", json!({}));
    run.read().await;
    run.sent("First args");
    run.completed("send-late-args");
    let first = json!({"rawInput": {"message": "First args"}});
    run.update("send-late-args", "completed", first);
    run.read().await;
    run.sent("Second args");
    let second = json!({"rawOutput": "Summary of second", "rawInput": {"message": "Second args"}});
    run.update("send-late-args", "completed", second);

    run.start_call("send-bare-fail", "send_to_user", sending("Shared ready"));
    run.start_call(
        "send-bare-fail-sibling",
        "send_to_user",
        sending("Shared ready"),
    );
    run.read().await;
    run.sent("Shared ready");
    run.update("send-bare-fail", "failed", json!({}));
    run.completed("send-bare-fail-sibling");

    run.start_call(
        "recording-stop",
        "preview_recording_stop",
        json!({"toolSummary": "Stop preview recording"}),
    );
    let recording = json!({"id": "thread-1-rec-1"});
    run.record("preview_recording_stop", json!({}), recording);
    run.completed("recording-stop");
    let asked = json!({"includeImage": true});
    run.start_call("snapshot", "preview_snapshot", asked.clone());
    run.record("preview_snapshot", asked, image("AAAA"));
    run.completed("snapshot");
    for tab in ["tab-1", "tab-2", "tab-3"] {
        let id = format!("large-{tab}");
        run.start_call(&id, "preview_snapshot", json!({ "tabId": tab }));
        run.record("preview_snapshot", json!({ "tabId": tab }), image(&shot));
        run.completed(&id);
        run.read().await;
    }
    run.start_call("send-unfinished", "send_to_user", sending(unfinished));
    run.read().await;
    run.sent(unfinished);
    run.end().await;

    // An answer that comes after its turn is not the next turn's.
    let second = turn(&mut run.session, "turn 2", "antigravity-default");
    run.prompt = run.session.start(second).await;
    run.session.mcp.record_tool_result(ToolAnswer {
        thread_id: &thread,
        credential_id: "credential",
        epoch: first_epoch,
        tool: "send_to_user",
        input: &object(&sending(unfinished)),
        output: json!({ "sentMessage": unfinished }),
    });
    run.start_call("turn2-leaked-check", "send_to_user", sending(unfinished));
    run.done("turn2-leaked-check", json!("Summary of turn 2"));
    run.end().await;

    let completed: Vec<Value> = run
        .of_call("send-empty")
        .filter(|item| item["status"] == "completed")
        .map(message_of)
        .collect();
    assert_eq!(completed, [json!(status), json!(status)]);
    let errored: Vec<&Value> = run
        .of_call("send-errored")
        .filter(|item| item["status"] == "completed")
        .collect();
    assert_eq!(errored.len(), 2);
    for item in errored {
        assert_eq!(compact(item).unwrap()["isError"], true, "{item}");
        assert!(item["output"].to_string().contains("Denied by policy"));
        assert_eq!(message_of(item), Value::Null);
    }
    for (id, expected) in [
        ("send-streaming", Some(streaming)),
        ("send-streaming-unpublished", None),
        ("send-late", Some(late)),
        ("send-late-unpublished", None),
        ("send-late-args", Some("Second args")),
        ("send-bare-fail-sibling", Some("Shared ready")),
        ("send-unfinished", None),
        ("turn2-leaked-check", None),
    ] {
        assert_eq!(message_of(run.item(id)), json!(expected), "{id}");
    }
    assert_eq!(run.item("send-late-error-sibling").get("output"), None);
    let stopped = run.item("recording-stop");
    let name = stopped["toolName"].as_str();
    let id = talia_timeline::tool_attachment_id(name, stopped.get("output"));
    assert_eq!(id.as_deref(), Some("thread-1-rec-1"));
    assert_eq!(run.item("snapshot")["output"], image("AAAA"));
    let instance = "plain".parse().unwrap();
    assert!(run.session.mcp.are_tool_result_images_recovered(&instance));
    let lengths = ["tab-1", "tab-2", "tab-3"].map(|tab| {
        let item = run.item(&format!("large-{tab}"));
        item["output"]["content"][0]["data"].as_str().map(str::len)
    });
    assert_eq!(lengths, [Some(shot.len()), Some(shot.len()), None]);
}

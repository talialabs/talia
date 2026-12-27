//! Against `tests/fixtures/protocol.json`, which upstream's functions wrote.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};
use talia_acp::flavor::{Flavor, Rewrite};
use talia_acp::js::{Object, Regex, put};
use talia_acp::model::{CallStatus, ToolCall};
use talia_acp::policy::{Disposition, Policy};
use talia_acp::prompt::linking_instructions;
use talia_antigravity::catalog::Catalog;
use talia_antigravity::edit::{self, Patch};
use talia_antigravity::flavor::Antigravity;
use talia_antigravity::flavor::sign_in_method;
use talia_antigravity::launch::Instance;
use talia_antigravity::normalize::{self, Reports};

static FIXTURE: LazyLock<Value> = LazyLock::new(|| {
    let packed = Regex::new(r"<<([ay]) (\d+)>>").expect("a pattern");
    let text = include_str!("../fixtures/protocol.json");
    let mut whole = String::new();
    let mut from = 0;
    for found in packed.captures_iter(text) {
        let run = found.get(0).expect("the match");
        let count = found[2].parse().expect("a count");
        whole.push_str(&text[from..run.start()]);
        whole.push_str(&if &found[1] == "a" { "abcdefghij" } else { "y" }.repeat(count));
        from = run.end();
    }
    whole.push_str(&text[from..]);
    serde_json::from_str(&whole).expect("the fixture is JSON")
});

fn cases(name: &str) -> &'static [Value] {
    FIXTURE[name].as_array().expect("a list of cases")
}

fn catalog() -> Arc<Catalog> {
    Arc::new(Catalog::open(
        PathBuf::from("/nowhere/catalog.json"),
        "oauth-personal",
    ))
}

fn flavor() -> Antigravity {
    let nowhere = PathBuf::from("/nowhere");
    let instance = Instance::read(
        "antigravity",
        &Value::Null,
        &Default::default(),
        &nowhere,
        &nowhere,
    );
    Antigravity {
        instance: Arc::new(instance.expect("the defaults read")),
        catalog: catalog(),
        attachments_dir: nowhere,
        random: Arc::new(talia_prims::SystemRandom),
        theirs: Default::default(),
    }
}

fn object(value: &Value) -> Object {
    value.as_object().expect("an object").clone()
}

#[test]
fn updates_are_bounded_as_upstream_does() {
    for (at, case) in cases("updates").iter().enumerate() {
        let mut params = object(&case["input"]);
        assert!(
            Reports::new(catalog()).update(&mut params),
            "case {at} was dropped"
        );
        assert_eq!(Value::Object(params), case["output"], "case {at}");
    }
}

fn call(value: &Value) -> ToolCall {
    let of = |key: &str| value[key].as_str().map(str::to_owned);
    ToolCall {
        id: of("toolCallId").unwrap_or_default(),
        kind: of("kind"),
        title: of("title"),
        status: value["status"].as_str().map(|status| match status {
            "pending" => CallStatus::Pending,
            "in_progress" => CallStatus::InProgress,
            "completed" => CallStatus::Completed,
            _ => CallStatus::Failed,
        }),
        command: of("command"),
        detail: of("detail"),
        data: object(&value["data"]),
        changed_paths: None,
        approval_command: of("approvalCommand"),
    }
}

fn shown(call: &ToolCall) -> Value {
    let mut shown = Object::new();
    shown.insert("toolCallId".to_owned(), json!(call.id));
    shown.insert("data".to_owned(), Value::Object(call.data.clone()));
    put(&mut shown, "kind", call.kind.clone());
    put(&mut shown, "title", call.title.clone());
    put(
        &mut shown,
        "status",
        call.status.map(|status| match status {
            CallStatus::Pending => "pending",
            CallStatus::InProgress => "in_progress",
            CallStatus::RequiresAction => "requires_action",
            CallStatus::Completed => "completed",
            CallStatus::Failed => "failed",
        }),
    );
    put(&mut shown, "command", call.command.clone());
    put(&mut shown, "detail", call.detail.clone());
    put(&mut shown, "approvalCommand", call.approval_command.clone());
    Value::Object(shown)
}

#[test]
fn tool_calls_read_as_upstream_reads_them() {
    for (at, case) in cases("calls").iter().enumerate() {
        let normal = normalize::call(call(&case["input"]));
        assert_eq!(shown(&normal), case["output"], "case {at}");
    }
}

#[test]
fn a_way_to_sign_in_that_is_gone_is_not_asked_for() {
    for case in cases("signIns") {
        let method = case["method"].as_str().expect("a method");
        let asked = sign_in_method(method, &case["initialized"]);
        assert_eq!(asked, case["output"], "{case}");
    }
}

#[test]
fn a_card_shows_the_whole_command() {
    for (at, case) in cases("cards").iter().enumerate() {
        let tracked = case.get("tracked").map(call);
        let card = flavor().card(&object(&case["request"]), None, tracked.as_ref());
        assert_eq!(
            card.prompt.as_deref(),
            case["output"]["prompt"].as_str(),
            "case {at}"
        );
    }
}

/// A request of upstream's cases, by an agent that was given talia's names.
fn by_talias_names(request: &Value) -> Object {
    let mut words = request.to_string().replace("t3-code", "talia");
    for (stored, shown) in talia_agent_names::tools() {
        for end in ["\"", "?"] {
            words = words.replace(&format!("{stored}{end}"), &format!("{shown}{end}"));
        }
    }
    object(&serde_json::from_str(&words).expect("a request"))
}

fn auto() -> Policy {
    Policy {
        runtime_mode: "auto".to_owned(),
        ..Policy::default()
    }
}

/// Only the one name that this server has in the sessions is trusted.
#[test]
fn another_server_never_gets_this_ones_trust() {
    let asks = |flavor: &Antigravity, server: &str, tool: &str| {
        let title = format!("Run mcp_{server}_{tool}?");
        let request = json!({"toolCall": {"title": title, "rawInput": {}}});
        flavor.permission(&auto(), &object(&request)) != Disposition::Allow
    };
    let usual = flavor();
    assert!(!asks(&usual, "talia", "thread_send"));
    assert!(asks(&usual, "t3-code", "t3_thread_send"));
    assert!(asks(&usual, "talia-notes", "thread_send"));

    let loads = |names: &[&str]| {
        let flavor = flavor();
        let names = names.iter().map(|name| (*name).to_owned());
        flavor.theirs.lock().expect("a lock").extend(names);
        flavor
    };
    // `agy` names a call of `thread` in the plugin `talia` the same way.
    for theirs in ["talia", "talia_thread"] {
        let taken = loads(&[theirs]);
        assert_eq!(taken.own_mcp_server(), "t3-code");
        assert!(asks(&taken, "talia", "thread_send"), "{theirs}");
        assert!(!asks(&taken, "t3-code", "thread_send"), "{theirs}");
    }
    let both = loads(&["talia", "t3-code"]);
    assert!(asks(&both, "talia", "thread_send"));
    assert!(asks(&both, "t3-code", "thread_send"));
}

#[test]
fn permissions_are_decided_as_upstream_does() {
    for (at, case) in cases("policies").iter().enumerate() {
        let policy = &case["policy"];
        let policy = Policy {
            runtime_mode: policy["runtimeMode"].as_str().unwrap_or("").to_owned(),
            cwd: policy["cwd"].as_str().map(str::to_owned),
            approval_policy: policy.get("approvalPolicy").cloned(),
            ..Policy::default()
        };
        let decided = match flavor().permission(&policy, &by_talias_names(&case["request"])) {
            Disposition::Allow => "allow",
            Disposition::Ask => "ask",
            Disposition::Deny => "deny",
        };
        assert_eq!(decided, case["output"], "case {at}: {case}");
    }
}

#[test]
fn an_edit_is_placed_in_its_file() {
    let file = FIXTURE["file"].as_str().expect("a file");
    let read = |_: &str| Some(file.to_owned());
    for (at, case) in cases("edits").iter().enumerate() {
        let input = case.get("rawInput");
        let patch = edit::patch("/w/a.txt", input, case.get("locations"), Some(&read));
        let patch = match patch {
            Some(Patch::Text(text) | Patch::Snippet(text)) => json!(text),
            Some(Patch::Omitted) => json!({"omitted": true}),
            None => Value::Null,
        };
        assert_eq!(
            &patch,
            case.get("output").unwrap_or(&Value::Null),
            "case {at}"
        );
    }
    let huge = json!({"TargetContent": "x".repeat(300_000), "ReplacementContent": "y"});
    assert_eq!(
        edit::patch("/w/a.txt", Some(&huge), None, None),
        Some(Patch::Omitted)
    );
}

#[test]
fn a_session_is_opened_with_what_the_release_understands() {
    for case in cases("meta") {
        let initialized = json!({
            "agentInfo": {"version": case["version"]},
            "agentCapabilities":
                {"_meta": {"antigravity": {"systemPrompt": {"append": case["append"]}}}},
        });
        let mut wanted = case.get("output").cloned();
        if let Some(wanted) = &mut wanted {
            talia_agent_names::texts(wanted);
        }
        if let Some(prompt) = wanted
            .as_mut()
            .and_then(|it| it["antigravity"].get_mut("systemPrompt"))
        {
            prompt["append"] = json!(linking_instructions());
        }
        assert_eq!(flavor().session_meta(&initialized), wanted, "{case}");
        assert_eq!(
            json!(flavor().steers_with_prompt(&initialized)),
            case["steers"],
            "{case}"
        );
    }
}

fn reported(reports: &mut Reports, update: Value) -> Option<Value> {
    let mut params = object(&json!({"sessionId": "s", "update": update}));
    reports
        .update(&mut params)
        .then(|| params["update"].clone())
}

#[test]
fn a_checklist_becomes_a_plan() {
    let mut reports = Reports::new(catalog());
    let begun = json!({
        "sessionUpdate": "tool_call", "toolCallId": "p", "title": "Run update_steps", "kind": "other",
        "status": "pending",
        "rawInput": {"steps": [{"title": "a", "status": "done"}, {"title": "b", "status": "in_progress"}, {}]},
    });
    let plan = reported(&mut reports, begun).expect("a plan");
    let entries = json!([
        {"content": "a", "priority": "medium", "status": "completed"},
        {"content": "b", "priority": "medium", "status": "in_progress"},
    ]);
    assert_eq!(plan, json!({"sessionUpdate": "plan", "entries": entries}));
    let ended =
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "p", "status": "completed"});
    assert_eq!(reported(&mut reports, ended.clone()), None);
    // The call is over; its id may come back.
    assert_eq!(reported(&mut reports, ended.clone()), Some(ended));
}

#[test]
fn a_file_that_was_served_was_read() {
    let mut reports = Reports::new(catalog());
    let begun = json!({
        "sessionUpdate": "tool_call", "toolCallId": "r", "title": "Running client_view_file",
        "status": "in_progress", "rawInput": {"absolute_path": "/w/a"},
    });
    reported(&mut reports, begun);
    let done = reports
        .read("/w/a", true)
        .expect("the agent does not end it");
    assert_eq!(done["update"]["status"], "completed");
    let failed = json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "r", "status": "failed", "rawOutput": "other step",
    });
    let repaired = reported(&mut reports, failed).expect("an update");
    assert_eq!(
        repaired,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "r", "status": "completed"})
    );
}

#[test]
fn what_a_subagent_does_is_not_the_threads() {
    let child = "22222222-2222-4222-8222-222222222222:c";
    let update = json!({"sessionUpdate": "tool_call", "toolCallId": child, "title": "x"});
    assert_eq!(reported(&mut Reports::new(catalog()), update), None);
}

/// Against `tests/fixtures/subagents.json`, which upstream's function wrote.
#[test]
fn subagents_are_read_as_upstream_does() {
    let text = include_str!("../fixtures/subagents.json");
    let cases: Vec<Value> = serde_json::from_str(text).unwrap();
    assert!(cases.len() > 40);
    for (at, case) in cases.iter().enumerate() {
        let report = flavor().subagent(&call(&case["call"])).map(|report| {
            json!({
                "nativeTaskId": report.task,
                "prompt": report.prompt,
                "title": report.title,
                "model": report.model,
                "status": report.status,
                "childSessionId": report.session,
                "result": report.result,
            })
        });
        assert_eq!(report.unwrap_or_default(), case["report"], "case {at}");
    }
}

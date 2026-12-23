//! Against what upstream's own driver does with the same inputs
//! (`tests/oracle/kiro.mjs`).

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::error::AcpError;
use talia_acp::flavor::{Rewrite, SubagentStatus};
use talia_acp::js::Object;
use talia_acp::model::{CallStatus, ToolCall};
use talia_acp::native::{Compaction, PromptStart, Steering, TurnFork};
use talia_acp::policy::{Disposition, Policy};
use talia_acp_registry::spawner::Marked;
use talia_claude_cli::Env;
use talia_kernel::ProviderStatus;
use talia_kiro::flavor::{self, Updates};
use talia_kiro::settings::Instance;
use talia_kiro::status::{Defaults, Status};
use talia_prims::uuid::Uuids;
use talia_prims::{ManualClock, SystemRandom};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/kiro.json")).expect("the fixture reads")
}

fn object(value: &Value) -> Object {
    value.as_object().expect("an object").clone()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().expect("a list")
}

/// The status of a stand-in `kiro-cli` written as `case` says, in `home`.
fn status(case: &Value, home: &Path) -> Status {
    let program = home.join("kiro-cli");
    if let Some(script) = case["script"].as_str() {
        std::fs::write(&program, script).expect("the stand-in is written");
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, mode).expect("it can be run");
    }
    let environment: Vec<Value> = case["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let entry = json!({
        "enabled": case["config"]["enabled"],
        "environment": environment,
        "config": {"binaryPath": program, "customModels": case["config"]["customModels"].as_array().cloned().unwrap_or_default()},
    });
    let host: Env = [
        ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
        ("HOME".into(), home.into()),
    ]
    .into_iter()
    .collect();
    let instance = Instance::read(&entry, &host, home).expect("the settings read");
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(ManualClock::at(0)));
    Status {
        id: "kiro".to_owned(),
        instance: Arc::new(instance),
        defaults: Arc::new(Defaults::default()),
        spawner: Arc::new(Marked::new(Arc::new(uuids))),
        clock: Arc::new(ManualClock::default()),
        cwd: home.to_string_lossy().into_owned(),
    }
}

/// Without what upstream's driver adds around the check.
fn comparable(mut snapshot: Value) -> Value {
    let record = snapshot.as_object_mut().expect("an object");
    record.remove("continuation");
    record.remove("checkedAt");
    if let Some(advisory) = snapshot["versionAdvisory"].as_object_mut() {
        advisory.remove("checkedAt");
    }
    snapshot
}

#[tokio::test]
async fn the_check_says_what_upstreams_says() {
    for case in list(&fixture(), "status") {
        let name = case["name"].as_str().expect("a name");
        let home = tempfile::tempdir().expect("a folder");
        let status = status(case, home.path());
        let pending = comparable(status.pending(0));
        assert_eq!(
            pending,
            comparable(case["initial"].clone()),
            "{name}, at first"
        );
        let checked = talia_acp::testing::soon(name, status.check(0)).await;
        assert_eq!(
            comparable(checked),
            comparable(case["snapshot"].clone()),
            "{name}"
        );
    }
}

#[tokio::test]
async fn the_default_of_the_last_list_is_kept() {
    let fixture = fixture();
    let case = &list(&fixture, "status")[0];
    let home = tempfile::tempdir().expect("a folder");
    let status = status(case, home.path());
    assert_eq!(status.defaults.get("kiro"), "auto");
    talia_acp::testing::soon("the check", status.check(0)).await;
    assert_eq!(status.defaults.get("kiro"), "claude-sonnet-5.5");
}

fn policy(given: &Value) -> Policy {
    Policy {
        runtime_mode: given["runtimeMode"].as_str().expect("a mode").to_owned(),
        cwd: Some("/w".to_owned()),
        approval_policy: given.get("approvalPolicy").cloned(),
        sandbox_policy: given.get("sandboxPolicy").cloned(),
        extra_roots: Vec::new(),
    }
}

#[test]
fn permission_requests_are_shown_and_answered_as_upstreams_are() {
    let fixture = fixture();
    let policies: Vec<Policy> = list(&fixture, "policies").iter().map(policy).collect();
    for case in list(&fixture, "permissions") {
        let request = object(&case["request"]);
        assert_eq!(
            json!(flavor::card_options(&request)),
            case["options"],
            "{request:?}"
        );
        let card = flavor::card(&request);
        let mut shown = Object::new();
        talia_acp::js::put(&mut shown, "requestKind", card.kind);
        talia_acp::js::put(&mut shown, "prompt", card.prompt);
        let shown = match shown.is_empty() {
            true => Value::Null,
            false => Value::Object(shown),
        };
        assert_eq!(shown, case["presentation"], "{request:?}");
        let answered: Vec<&str> = policies
            .iter()
            .map(|policy| match flavor::disposition(policy, &request) {
                Disposition::Allow => "allow",
                Disposition::Ask => "ask",
                Disposition::Deny => "deny",
            })
            .collect();
        assert_eq!(json!(answered), case["dispositions"], "{request:?}");
    }
}

#[test]
fn the_calls_of_subagents_are_read_as_upstream_reads_them() {
    for case in list(&fixture(), "subagents") {
        let call = &case["call"];
        let status = match call["status"].as_str() {
            Some("completed") => CallStatus::Completed,
            Some("failed") => CallStatus::Failed,
            _ => CallStatus::InProgress,
        };
        let call = ToolCall {
            id: call["toolCallId"].as_str().expect("an id").to_owned(),
            kind: None,
            title: call["title"].as_str().map(str::to_owned),
            status: Some(status),
            command: None,
            detail: None,
            data: object(&call["data"]),
            changed_paths: None,
            approval_command: None,
        };
        let report = flavor::subagent(&call).map(|report| {
            json!({
                "nativeTaskId": report.task,
                "childSessionId": report.session,
                "prompt": report.prompt,
                "title": report.title,
                "model": report.model,
                "status": match report.status {
                    SubagentStatus::Completed => "completed",
                    SubagentStatus::Failed => "failed",
                    _ => "running",
                },
                "result": report.result,
            })
        });
        assert_eq!(json!(report), case["report"], "{call:?}");
    }
}

#[test]
fn updates_are_hidden_and_rerouted_as_upstream_does() {
    let mut updates = Updates::default();
    for case in list(&fixture(), "updates") {
        let mut params = object(&json!({"sessionId": "root", "update": case["update"]}));
        let kept = updates.update(&mut params);
        assert_eq!(json!(!kept), case["dropped"], "{case}");
        if kept {
            assert_eq!(params["sessionId"], case["session"], "{case}");
        }
    }
}

#[test]
fn the_steering_note_is_cut_out_as_upstream_cuts_it() {
    for stream in list(&fixture(), "notes") {
        let mut updates = Updates::default();
        for one in stream.as_array().expect("a stream") {
            let mut params = object(&one["params"]);
            assert!(updates.update(&mut params));
            assert_eq!(json!(params), one["shown"], "{stream}");
        }
    }
}

#[test]
fn a_steer_and_a_running_prompt_are_read_as_upstream_reads_them() {
    let kiro = crate::session::flavor();
    for case in list(&fixture(), "seen") {
        let update = &case["update"];
        let injected = Steering::injected(&kiro, update);
        assert_eq!(json!(injected), case["injected"], "{case}");
        assert_eq!(json!(kiro.shows(update)), case["started"], "{case}");
    }
    for case in list(&fixture(), "answers") {
        let (method, params) = Steering::request(&kiro, "s", "more");
        assert_eq!(
            json!({"method": method, "params": params}),
            case["asked"],
            "{case}"
        );
        match kiro.queued(&case["answer"]) {
            Ok(id) => assert_eq!(json!(id), case["id"], "{case}"),
            Err(AcpError::Request { code, message, .. }) => {
                assert_eq!(json!(code), case["code"], "{case}");
                assert_eq!(json!(message), case["error"], "{case}");
            }
            Err(error) => panic!("{error} for {case}"),
        }
    }
}

#[test]
fn compaction_is_offered_asked_for_and_answered_as_upstreams_is() {
    let kiro = crate::session::flavor();
    for case in list(&fixture(), "greetings") {
        let initialized = &case["initialize"];
        assert_eq!(
            json!(Compaction::supported(&kiro, initialized)),
            case["compacts"],
            "{case}"
        );
    }
    for case in list(&fixture(), "compactions") {
        let (method, params) = Compaction::request(&kiro, "s");
        assert_eq!(
            json!({"method": method, "params": params}),
            case["asked"],
            "{case}"
        );
        match kiro.compacted(&case["answer"]) {
            Ok(()) => assert_eq!(case["error"], Value::Null, "{case}"),
            Err(AcpError::Request { code, message, .. }) => {
                assert_eq!(json!(code), case["code"], "{case}");
                assert_eq!(json!(message), case["error"], "{case}");
            }
            Err(error) => panic!("{error} for {case}"),
        }
    }
}

#[test]
fn turns_to_fork_from_are_named_as_upstream_names_them() {
    let kiro = crate::session::flavor();
    let fixture = fixture();
    for case in list(&fixture, "forks") {
        let initialized = &case["initialize"];
        assert_eq!(
            json!(TurnFork::supported(&kiro, initialized)),
            case["forks"],
            "{case}"
        );
    }
    for case in list(&fixture, "turnIds") {
        let id = kiro.native_turn(&case["update"]);
        assert_eq!(json!(id), case["id"], "{case}");
    }
    assert_eq!(kiro.meta("u1"), fixture["forkMeta"]);
}

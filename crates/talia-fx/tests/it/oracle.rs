//! Against what upstream's own driver does with the same inputs
//! (`tests/oracle/fx.mjs`).

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_acp::flavor::SubagentStatus;
use talia_acp::js::Object;
use talia_acp::model::{CallStatus, ToolCall};
use talia_acp::policy::{Disposition, Policy};
use talia_acp::runtime::{Launch, Runtime};
use talia_acp::testing::{Agent, Reply, soon};
use talia_acp_registry::sessions::Deaf;
use talia_claude_cli::Env;
use talia_fx::flavor::{self, apply_model, default_effort};
use talia_fx::models::Choice;
use talia_fx::settings::Instance;
use talia_fx::status::{Status, compatibility, default_choice};
use talia_fx::{skills, subagents};
use talia_kernel::ProviderStatus;
use talia_model::ModelSelection;
use talia_prims::ManualClock;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/fx.json")).expect("the fixture reads")
}

fn object(value: &Value) -> Object {
    value.as_object().expect("an object").clone()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().expect("a list")
}

fn write(path: &Path, text: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("the folder is made");
    std::fs::write(path, text).expect("the file is written");
}

/// The instance of a stand-in `fx` written as `case` says, in `home`.
fn instance(case: &Value, home: &Path) -> Instance {
    for (name, text) in object(&case["home"]) {
        write(&home.join(name), text.as_str().expect("a text").as_bytes());
    }
    let program = home.join("fx");
    if let Some(script) = case["script"].as_str() {
        write(&program, script.as_bytes());
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, mode).expect("it can be run");
    }
    let folder = home.to_str().expect("a path in UTF-8");
    let environment: Vec<Value> = object(&case["env"])
        .iter()
        .map(|(name, value)| {
            let value = value.as_str().expect("a text").replace("$HOME", folder);
            json!({"name": name, "value": value})
        })
        .collect();
    let custom = case["config"]["customModels"].as_array().cloned();
    let entry = json!({
        "enabled": case["config"]["enabled"],
        "environment": environment,
        "config": {"binaryPath": program, "customModels": custom.unwrap_or_default()},
    });
    let host: Env = [
        ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
        ("HOME".into(), home.into()),
    ]
    .into_iter()
    .collect();
    Instance::read(&entry, &host, home).expect("the settings read")
}

/// Without what the server adds and the times of the check.
fn comparable(mut snapshot: Value) -> Value {
    let record = snapshot.as_object_mut().expect("an object");
    record.remove("continuation");
    record.remove("investigatesCheckout");
    record.remove("compatibilityAdvisory");
    record.remove("checkedAt");
    if let Some(advisory) = snapshot["versionAdvisory"].as_object_mut() {
        advisory.remove("checkedAt");
    }
    snapshot
}

#[tokio::test]
async fn the_check_and_the_default_say_what_upstreams_say() {
    for case in list(&fixture(), "status") {
        let name = case["name"].as_str().expect("a name");
        let home = tempfile::tempdir().expect("a folder");
        let instance = Arc::new(instance(case, home.path()));
        let clock = Arc::new(ManualClock::at(0));
        let status = Status {
            id: "fx".to_owned(),
            instance: Arc::clone(&instance),
            clock: Arc::clone(&clock) as _,
        };
        let pending = comparable(status.pending(0));
        assert_eq!(
            pending,
            comparable(case["initial"].clone()),
            "{name}, at first"
        );
        let checked = soon(name, status.check(0)).await;
        assert_eq!(
            comparable(checked),
            comparable(case["snapshot"].clone()),
            "{name}"
        );
        let folder = home.path().to_str().expect("a path in UTF-8");
        let choice = soon(name, default_choice(&instance, folder, &*clock)).await;
        let choice = choice.map(|it| json!({"backend": it.backend, "model": it.model}));
        assert_eq!(json!(choice), case["choice"], "{name}");
    }
}

#[test]
fn the_skills_of_a_folder_are_upstreams() {
    let fixture = fixture();
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("its real path");
    let folder = root.to_str().expect("a path in UTF-8");
    for entry in list(&fixture["skills"], "tree") {
        let at = root.join(entry["path"].as_str().expect("a path"));
        if let Some(target) = entry["link"].as_str() {
            std::fs::create_dir_all(at.parent().expect("a parent")).expect("the folder is made");
            symlink(target.replace("$ROOT", folder), at).expect("the link is made");
        } else if let Some(bytes) = entry["bytes"].as_array() {
            let bytes: Vec<u8> = bytes
                .iter()
                .filter_map(|byte| u8::try_from(byte.as_u64()?).ok())
                .collect();
            write(&at, &bytes);
        } else {
            write(&at, entry["text"].as_str().expect("a text").as_bytes());
        }
    }
    let cwd = root.join("home/repo/sub");
    let home = root.join("home");
    let found = skills::discover(&cwd.to_string_lossy(), home.to_str());
    let found = json!(found).to_string().replace(folder, "$ROOT");
    let found: Value = serde_json::from_str(&found).expect("it reads again");
    assert_eq!(found, fixture["skills"]["found"]);
}

fn select(id: &str, current: &str, values: &[&str]) -> Value {
    let options: Vec<Value> = values
        .iter()
        .map(|value| json!({"value": value, "name": value}))
        .collect();
    let category = if id == "effort" {
        "thought_level"
    } else {
        "model"
    };
    json!({
        "id": id, "name": id, "category": category, "type": "select",
        "currentValue": current, "options": options,
    })
}

struct Chosen {
    provider: String,
    model: String,
    effort: String,
    efforts: Vec<String>,
    written: Vec<Value>,
}

fn catalog(provider: &str) -> &'static [&'static str] {
    match provider {
        "gateway" => &["anthropic/claude-opus-5.5", "openai/gpt-5.6-sol"],
        "codex" => &["gpt-6.1-sol", "gpt-5.4-mini"],
        _ => &[],
    }
}

fn options(chosen: &Chosen) -> Value {
    let mut models = catalog(&chosen.provider).to_vec();
    if !models.contains(&chosen.model.as_str()) {
        models.push(&chosen.model);
    }
    let efforts: Vec<&str> = chosen.efforts.iter().map(String::as_str).collect();
    json!([
        select("provider", &chosen.provider, &["gateway", "codex", "grok"]),
        select("model", &chosen.model, &models),
        select("effort", &chosen.effort, &efforts),
    ])
}

/// A session whose models follow its backend, as fx's do.
fn session(chosen: &Arc<Mutex<Chosen>>) -> Agent {
    let chosen = Arc::clone(chosen);
    Agent::new(move |method, params| {
        let mut chosen = chosen.lock().unwrap_or_else(PoisonError::into_inner);
        match method {
            "initialize" => Reply::Result(json!({"protocolVersion": 1, "agentCapabilities": {}})),
            "session/new" => {
                Reply::Result(json!({"sessionId": "s", "configOptions": options(&chosen)}))
            }
            "session/set_config_option" => {
                let id = params["configId"].as_str().unwrap_or("").to_owned();
                let value = params["value"].as_str().unwrap_or("").to_owned();
                chosen.written.push(json!([id, value]));
                if value == "refused" {
                    return Reply::Error(-32603, "refused".to_owned());
                }
                match id.as_str() {
                    "provider" => {
                        chosen.model = catalog(&value).first().unwrap_or(&"none").to_string();
                        chosen.provider = value;
                    }
                    "model" => chosen.model = value,
                    _ => chosen.effort = value,
                }
                Reply::Result(json!({"configOptions": options(&chosen)}))
            }
            _ => Reply::Result(json!({})),
        }
    })
}

#[tokio::test]
async fn a_model_is_written_to_a_session_as_upstream_writes_it() {
    for case in list(&fixture(), "writes") {
        let name = case["name"].as_str().expect("a name");
        let chosen = Arc::new(Mutex::new(Chosen {
            provider: "gateway".to_owned(),
            model: "anthropic/claude-opus-5.5".to_owned(),
            effort: "xhigh".to_owned(),
            efforts: list(case, "efforts")
                .iter()
                .filter_map(|level| level.as_str().map(str::to_owned))
                .collect(),
            written: Vec::new(),
        }));
        let agent = session(&chosen);
        let launch = Launch {
            command: talia_claude_cli::Command {
                program: "fx".to_owned(),
                args: Vec::new(),
                env: Env::default(),
                cwd: None,
            },
            client_info: json!({}),
            client_capabilities: json!({}),
            auth_method: None,
            authenticate_eagerly: false,
            prefer_resume: false,
            cwd: "/work".to_owned(),
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let clock = Arc::new(ManualClock::default());
        let started = Runtime::start(&agent, launch, clock, Arc::new(Deaf));
        let runtime = soon(name, started).await.expect("the agent starts");
        soon(name, runtime.open(None, None))
            .await
            .expect("a session opens");
        let selection: ModelSelection = serde_json::from_value(json!({
            "instanceId": "fx",
            "model": case["model"],
            "options": case["options"],
        }))
        .expect("a selection");
        let choice = case["choice"].as_object().map(|choice| Choice {
            backend: choice["backend"].as_str().map(str::to_owned),
            model: choice["model"].as_str().unwrap_or("").to_owned(),
        });
        let applied = async {
            apply_model(&runtime, &selection, std::future::ready(choice)).await?;
            default_effort(&runtime, &selection).await
        };
        let error = soon(name, applied).await.err();
        let written = chosen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .written
            .clone();
        assert_eq!(json!(written), case["written"], "{name}");
        let error = error.map(|error| error.to_string());
        assert_eq!(json!(error), case["error"], "{name}");
    }
}

#[test]
fn permission_requests_are_answered_as_upstreams_are() {
    let fixture = fixture();
    let policies: Vec<Policy> = list(&fixture, "policies")
        .iter()
        .map(|given| Policy {
            runtime_mode: given["runtimeMode"].as_str().expect("a mode").to_owned(),
            cwd: Some("/w".to_owned()),
            approval_policy: given.get("approvalPolicy").cloned(),
            sandbox_policy: given.get("sandboxPolicy").cloned(),
            extra_roots: Vec::new(),
        })
        .collect();
    for case in list(&fixture, "permissions") {
        let request = object(&case["request"]);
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
            Some("pending") => CallStatus::Pending,
            _ => CallStatus::InProgress,
        };
        let call = ToolCall {
            id: call["toolCallId"].as_str().expect("an id").to_owned(),
            kind: None,
            title: None,
            status: Some(status),
            command: None,
            detail: None,
            data: object(&call["data"]),
            changed_paths: None,
            approval_command: None,
        };
        let report = subagents::extract(&call).map(|report| {
            json!({
                "nativeTaskId": report.task,
                "childSessionId": report.session,
                "prompt": report.prompt,
                "title": report.title,
                "model": report.model,
                "status": match report.status {
                    SubagentStatus::Completed => "completed",
                    SubagentStatus::Failed => "failed",
                    SubagentStatus::Cancelled => "cancelled",
                    SubagentStatus::Interrupted => "interrupted",
                    _ => "running",
                },
                "result": report.result,
            })
        });
        assert_eq!(json!(report), case["report"], "{:?}", call.data);
    }
}

#[test]
fn cancelled_calls_are_told_from_failed_ones_as_upstream_tells_them() {
    for case in list(&fixture(), "cancelled") {
        let params = object(&case["payload"]);
        assert_eq!(
            json!(flavor::was_cancelled(&params)),
            case["cancelled"],
            "{params:?}"
        );
    }
}

#[test]
fn versions_are_rated_as_upstreams_manifest_rates_them() {
    for case in list(&fixture(), "compatibility") {
        let version = case["version"].as_str();
        assert_eq!(compatibility(version), case["advisory"], "{version:?}");
    }
}

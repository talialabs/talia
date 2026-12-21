//! Replays every capture in `verifier/claude-cli/captures`: the recorded CLI
//! plays its side again, the test makes the calls upstream made, and the client
//! must write the same lines and deliver the same messages. The captures are
//! scrubbed, so the launch is checked against the options read back from it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::handlers::{
    CanUseTool, ElicitationHandler, ElicitationRequest, ElicitationResult, HandlerError,
    HookCallback, HookInput, PermissionResult, SdkMcpServer, ToolPermissionRequest,
    UserDialogHandler, UserDialogRequest, UserDialogResult,
};
use talia_claude_cli::message::{Body, ContentBlock, SystemKind};
use talia_claude_cli::{
    Env, Error, HookMatcher, Ids, Message, Options, Query, Settings, SystemPrompt, Thinking, Tools,
    UserMessage,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::sdk_wire::{elicitation_result, permission_result};
use crate::support::{ManualSpawner, drain, lock};

/// A callback waiting for the recorded answer.
struct Asked {
    key: Value,
    answer: oneshot::Sender<Value>,
}

#[derive(Clone)]
struct Callbacks {
    asked: mpsc::UnboundedSender<Asked>,
    /// The manifests of the in-process servers, from the recorded `initialize`.
    manifests: Value,
}

impl Callbacks {
    async fn ask(&self, key: Value) -> Value {
        let (answer, receiver) = oneshot::channel();
        let _ = self.asked.send(Asked { key, answer });
        receiver.await.unwrap_or(Value::Null)
    }
}

#[async_trait]
impl CanUseTool for Callbacks {
    async fn can_use_tool(
        &self,
        request: ToolPermissionRequest,
        _cancel: CancellationToken,
    ) -> Result<Option<PermissionResult>, HandlerError> {
        Ok(permission_result(
            &self.ask(json!(request.request_id)).await,
        ))
    }
}

#[async_trait]
impl HookCallback for Callbacks {
    async fn call(
        &self,
        input: HookInput,
        _tool_use_id: Option<String>,
        _cancel: CancellationToken,
    ) -> Result<Option<Value>, HandlerError> {
        Ok(Some(self.ask(input.raw).await))
    }
}

#[async_trait]
impl ElicitationHandler for Callbacks {
    async fn elicit(
        &self,
        _request: ElicitationRequest,
        request_id: String,
        _cancel: CancellationToken,
    ) -> Result<Option<ElicitationResult>, HandlerError> {
        Ok(elicitation_result(&self.ask(json!(request_id)).await))
    }
}

#[async_trait]
impl UserDialogHandler for Callbacks {
    async fn show(
        &self,
        _request: UserDialogRequest,
        _request_id: String,
        _cancel: CancellationToken,
    ) -> Result<Option<UserDialogResult>, HandlerError> {
        panic!("no capture shows a dialog")
    }
}

#[async_trait]
impl SdkMcpServer for Callbacks {
    async fn handle(&self, message: Value) -> Result<Value, HandlerError> {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let manifest = &self.manifests["capture"];
        let reply = |result: &Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
        match id.as_str() {
            Some("sdk-manifest-capture:initialize") => Ok(reply(&manifest["initializeResult"])),
            Some("sdk-manifest-capture:tools-list") => Ok(reply(&manifest["toolsListResult"])),
            _ if message["method"] == "notifications/initialized" && id.is_null() => {
                Ok(Value::Null)
            }
            _ => Ok(self.ask(message).await),
        }
    }
}

/// The recorded request ids, in the order the SDK used them.
struct Recorded(std::sync::Mutex<Vec<String>>);

impl Ids for Recorded {
    fn request_id(&self) -> String {
        lock(&self.0).pop().unwrap_or_else(|| "extra".to_owned())
    }

    fn uuid(&self) -> String {
        panic!("no capture has a message the client starts itself")
    }
}

/// Reads the options back from a recorded command line and `initialize`.
fn options(launch: &Value, initialize: &Value, callbacks: &Callbacks) -> Options {
    let mut options = Options::new("claude");
    options.cwd = launch["cwd"].as_str().map(PathBuf::from);
    options.env = Some(
        launch["env"]
            .as_object()
            .expect("an env")
            .iter()
            .map(|(k, v)| (k.into(), v.as_str().expect("a value").into()))
            .collect::<Env>(),
    );
    let argv: Vec<&str> = launch["argv"]
        .as_array()
        .expect("argv")
        .iter()
        .map(|a| a.as_str().expect("an argument"))
        .collect();
    let list = |value: &str| value.split(',').map(str::to_owned).collect::<Vec<_>>();
    let mut args = argv.iter().skip(5);
    while let Some(arg) = args.next() {
        let (flag, value) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (*arg, None),
        };
        let text = || value.expect("a value").to_owned();
        match flag {
            "--thinking" => {
                assert_eq!(value, Some("adaptive"));
                options.thinking = Some(Thinking::Adaptive { display: None });
            }
            "--thinking-display" if value.is_some() => {
                options.thinking = Some(Thinking::Adaptive {
                    display: Some(text()),
                });
            }
            "--model" => options.model = Some(text()),
            "--permission-prompt-tool" => {
                options.can_use_tool = Some(Arc::new(callbacks.clone()));
            }
            "--tools" => {
                assert_eq!(value, Some("default"));
                options.tools = Some(Tools::Preset);
            }
            "--permission-mode" => {
                options.permission_mode =
                    Some(serde_json::from_value(json!(text())).expect("a mode"));
            }
            "--include-partial-messages" => options.include_partial_messages = true,
            "--include-hook-events" => options.include_hook_events = true,
            "--add-dir" => options.additional_directories.push(text()),
            "--session-id" => options.session_id = Some(text()),
            "--resume" => options.resume = Some(text()),
            "--resume-session-at" => options.resume_session_at = Some(text()),
            "--allowedTools" => options.allowed_tools = list(&text()),
            "--allow-dangerously-skip-permissions" => {
                options.allow_dangerously_skip_permissions = true;
            }
            "--setting-sources" => options.setting_sources = Some(list(&text())),
            "--strict-mcp-config" => options.strict_mcp_config = true,
            "--no-session-persistence" => options.persist_session = Some(false),
            "--settings" => {
                let value = args.next().expect("settings");
                options.settings = Some(match serde_json::from_str(value) {
                    Ok(settings) => Settings::Inline(settings),
                    Err(_) => Settings::Path((*value).to_owned()),
                });
            }
            "--thinking-display" => {
                let value = args.next().expect("a display");
                options
                    .extra_args
                    .push(("thinking-display".into(), Some((*value).to_owned())));
            }
            other => panic!("the replay does not know {other}"),
        }
    }

    options.system_prompt = match (
        initialize.get("systemPrompt"),
        initialize["appendSystemPrompt"].as_str(),
    ) {
        (Some(prompt), _) if *prompt == json!([""]) => SystemPrompt::Unset,
        (Some(prompt), _) => SystemPrompt::Text(prompt[0].as_str().expect("text").to_owned()),
        (None, append) => SystemPrompt::Preset {
            append: append.map(str::to_owned),
            exclude_dynamic_sections: None,
        },
    };
    options.title = initialize["title"].as_str().map(str::to_owned);
    options.prompt_suggestions = initialize["promptSuggestions"].as_bool();
    if let Some(kinds) = initialize["supportedDialogKinds"].as_array() {
        options.supported_dialog_kinds = Some(
            kinds
                .iter()
                .map(|k| k.as_str().expect("a kind").to_owned())
                .collect(),
        );
        options.on_user_dialog = Some(Arc::new(callbacks.clone()));
    }
    if let Some(hooks) = initialize["hooks"].as_object() {
        for (event, matchers) in hooks {
            let matchers = matchers
                .as_array()
                .expect("matchers")
                .iter()
                .map(|_| HookMatcher::new(Arc::new(callbacks.clone())))
                .collect();
            options.hooks.push((event.clone(), matchers));
        }
    }
    for name in initialize["sdkMcpServers"].as_array().into_iter().flatten() {
        let name = name.as_str().expect("a name").to_owned();
        options
            .sdk_mcp_servers
            .push((name, Arc::new(callbacks.clone())));
    }
    options.on_elicitation = Some(Arc::new(callbacks.clone()));
    options
}

/// Makes the call upstream made for a recorded request. The result is the
/// error's text when the CLI refused it.
async fn call(query: Query, request: Value) -> Result<(), String> {
    let text = |key: &str| request[key].as_str().unwrap_or_default().to_owned();
    let outcome: Result<(), Error> = match request["subtype"].as_str().expect("a subtype") {
        "apply_flag_settings" => query.apply_flag_settings(request["settings"].clone()).await,
        "background_tasks" => query
            .background_tasks(request["tool_use_id"].as_str())
            .await
            .map(drop),
        "get_context_usage" => query
            .get_context_usage(request["detail"].as_str())
            .await
            .map(drop),
        "get_settings" => query.get_settings().await.map(drop),
        "get_usage" => query
            .get_usage(request["skip_behaviors"] == true)
            .await
            .map(drop),
        "interrupt" => query.interrupt(false).await.map(|receipt| {
            assert!(receipt.is_some(), "an interrupt receipt");
        }),
        "list_permission_rules" => query.list_permission_rules().await.map(drop),
        "mcp_authenticate" => query.mcp_authenticate(&text("serverName")).await.map(drop),
        "mcp_call" => query
            .mcp_call(&text("tool"), request["arguments"].clone())
            .await
            .map(drop),
        "mcp_read_resource" => query
            .read_mcp_resource(&text("serverName"), &text("uri"))
            .await
            .map(drop),
        "mcp_reconnect" => query.reconnect_mcp_server(&text("serverName")).await,
        "mcp_set_servers" => {
            let servers = request["servers"]
                .as_object()
                .expect("servers")
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            query.set_mcp_servers(servers, Vec::new()).await.map(drop)
        }
        "mcp_status" => query.mcp_server_status().await.map(drop),
        "rename_session" => query.rename_session(&text("title")).await,
        "set_model" => query.set_model(request["model"].as_str()).await,
        "set_permission_mode" => {
            let mode = serde_json::from_value(request["mode"].clone()).expect("a mode");
            query.set_permission_mode(mode).await
        }
        "stop_task" => query.stop_task(&text("task_id")).await,
        other => panic!("the replay does not know {other}"),
    };
    outcome.map_err(|error| match error {
        Error::Control(message) => message,
        other => panic!("{other}"),
    })
}

/// Whether the client passes the line on to the caller.
fn delivered(message: &Value) -> bool {
    !matches!(
        message["type"].as_str(),
        Some(
            "control_response"
                | "control_request"
                | "control_cancel_request"
                | "keep_alive"
                | "transcript_mirror"
        )
    ) && !(message["subtype"] == "session_state_changed" && message["sdk_host_only"] == true)
}

/// Every kind the CLI wrote must have a typed view.
fn assert_typed(value: &Value) {
    let message = Message::new(value.clone());
    let blocks = |content: &talia_claude_cli::message::Content| {
        if let talia_claude_cli::message::Content::Blocks(blocks) = content {
            for block in blocks {
                if let ContentBlock::Other(other) = block {
                    assert!(
                        matches!(other["type"].as_str(), Some("image" | "document")),
                        "untyped block {other}"
                    );
                }
            }
        }
    };
    match &message.body {
        Body::Unknown => panic!("untyped message {value}"),
        Body::System(system) => {
            assert_ne!(
                system.kind,
                SystemKind::Other,
                "untyped system line {value}"
            );
        }
        Body::Assistant(assistant) => blocks(&assistant.message.content),
        Body::User(user) => blocks(&user.message.content),
        _ => {}
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

async fn replay(directory: &Path, number: u32) {
    let name = format!("{}/{number}", directory.display());
    let launch: Value =
        serde_json::from_str(&read(&directory.join(format!("launch-{number}.json"))))
            .expect("a launch file");
    let records: Vec<Value> = read(&directory.join(format!("wire-{number}.ndjson")))
        .lines()
        .map(|line| serde_json::from_str(line).expect("a record"))
        .collect();
    let written = || {
        records
            .iter()
            .filter(|r| r["dir"] == "stdin")
            .map(|r| &r["msg"])
    };
    let initialize = written()
        .find(|m| m["request"]["subtype"] == "initialize")
        .expect("initialize")["request"]
        .clone();
    let mut ids: Vec<String> = written()
        .filter(|m| m["type"] == "control_request")
        .map(|m| m["request_id"].as_str().expect("an id").to_owned())
        .collect();
    ids.reverse();

    let (asked, mut questions) = mpsc::unbounded_channel();
    let callbacks = Callbacks {
        asked,
        manifests: initialize["sdkMcpServerManifests"].clone(),
    };
    let spawner = ManualSpawner::default();
    let (query, mut messages) = Query::start(
        options(&launch, &initialize, &callbacks),
        &spawner,
        Arc::new(Recorded(std::sync::Mutex::new(ids))),
    )
    .expect("the query starts");
    let mut cli = spawner.take();
    assert_eq!(json!(cli.command.args), launch["argv"], "{name}");

    let mut calls: HashMap<String, JoinHandle<Result<(), String>>> = HashMap::new();
    let mut requests: HashMap<String, Value> = HashMap::new();
    let mut waiting: Vec<Asked> = Vec::new();
    let mut exited = false;
    let mut closed = false;

    for record in &records {
        let message = &record["msg"];
        match record["dir"].as_str() {
            Some("stdin") => {
                let mut permission = false;
                match message["type"].as_str() {
                    Some("user") => query
                        .send(UserMessage::from_value(message.clone()))
                        .expect("sent"),
                    Some("control_request") => {
                        let request = message["request"].clone();
                        if request["subtype"] != "initialize" {
                            let id = message["request_id"].as_str().expect("an id").to_owned();
                            calls.insert(id, tokio::spawn(call(query.clone(), request)));
                        }
                    }
                    Some("control_response") => {
                        let response = &message["response"];
                        let id = response["request_id"].as_str().expect("an id");
                        let request = &requests[id];
                        permission = request["subtype"] == "can_use_tool";
                        let key = match request["subtype"].as_str() {
                            Some("hook_callback") => request["input"].clone(),
                            Some("mcp_message") => request["message"].clone(),
                            _ => json!(id),
                        };
                        // A notification is answered without asking anyone.
                        let notification = request["subtype"] == "mcp_message"
                            && request["message"].get("id").is_none();
                        if !notification {
                            while !waiting.iter().any(|asked| asked.key == key) {
                                waiting.push(questions.recv().await.expect("a callback"));
                            }
                            let at = waiting
                                .iter()
                                .position(|asked| asked.key == key)
                                .expect("found");
                            let mut body = response["response"].clone();
                            if request["subtype"] == "mcp_message" {
                                body = body["mcp_response"].take();
                            }
                            let _ = waiting.remove(at).answer.send(body);
                        }
                    }
                    other => panic!("{name}: unknown stdin line {other:?}"),
                }
                let line = cli.line().await.expect("stdin is open");
                if permission {
                    // The key order of a permission answer is the callback's
                    // own; `sdk_wire` checks the order upstream's callbacks use.
                    let line: Value = serde_json::from_str(&line).expect("a line");
                    assert_eq!(line, *message, "{name}");
                } else {
                    assert_eq!(line, message.to_string(), "{name}");
                }
            }
            Some("stdout") => {
                cli.write(message).await;
                match message["type"].as_str() {
                    Some("control_request") => {
                        let id = message["request_id"].as_str().expect("an id");
                        requests.insert(id.to_owned(), message["request"].clone());
                    }
                    Some("control_response") => {
                        let response = &message["response"];
                        let id = response["request_id"].as_str().expect("an id");
                        let refused = response["error"].as_str();
                        match calls.remove(id) {
                            Some(call) => assert_eq!(
                                call.await.expect("joins").err().as_deref(),
                                refused,
                                "{name}"
                            ),
                            None => {
                                query.initialization_result().await.expect("initialized");
                            }
                        }
                    }
                    _ => {}
                }
                if delivered(message) {
                    assert_typed(message);
                }
                if delivered(message) && !closed {
                    let next = messages.next().await.expect("a message");
                    assert_eq!(next.expect("not an error").raw, *message, "{name}");
                }
            }
            _ => match record["event"].as_str() {
                // The capture driver ends a session with `query.close()`.
                Some("stdin_eof") => {
                    closed = true;
                    query.close();
                    assert_eq!(cli.line().await, None, "{name}: stdin closes");
                }
                Some("exit") => {
                    let code = record["code"].as_i64().expect("a code");
                    cli.exit(i32::try_from(code).expect("a code"));
                    exited = true;
                }
                Some("stdout_eof") => {}
                other => panic!("{name}: unknown event {other:?}"),
            },
        }
    }
    assert!(exited, "{name}");
    assert!(calls.is_empty(), "{name}: calls without an answer");

    let (rest, failure) = drain(&mut messages).await;
    assert!(rest.is_empty(), "{name}: {rest:?}");
    let code = records
        .iter()
        .find_map(|r| r["code"].as_i64())
        .expect("a code");
    match failure {
        None => assert_eq!(code, 0, "{name}"),
        Some(Error::ErrorResult { message, .. }) => {
            assert_ne!(code, 0, "{name}");
            assert!(message.starts_with("No conversation found"), "{message}");
        }
        Some(other) => panic!("{name}: {other}"),
    }
}

#[tokio::test(start_paused = true)]
async fn replays_every_capture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../verifier/claude-cli/captures");
    let mut directories: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("the captures")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_dir())
        .collect();
    directories.sort();
    let mut replayed = 0;
    for directory in &directories {
        for number in 1.. {
            if !directory.join(format!("wire-{number}.ndjson")).exists() {
                break;
            }
            replay(directory, number).await;
            replayed += 1;
        }
    }
    assert!(replayed >= 22, "only {replayed} captures");
}

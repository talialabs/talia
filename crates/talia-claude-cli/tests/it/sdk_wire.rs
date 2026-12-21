//! The scenarios of `tests/oracle/scenarios.json`, run through this crate and
//! compared with what the real SDK did with them (`tests/fixtures/sdk-wire.json`,
//! made by `tests/oracle/regenerate.sh`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::handlers::{
    CanUseTool, DecisionClassification, ElicitationAction, ElicitationHandler, ElicitationRequest,
    ElicitationResult, HandlerError, HookCallback, HookInput, PermissionResult, PermissionUpdate,
    SdkMcpServer, ToolPermissionRequest, UserDialogHandler, UserDialogRequest, UserDialogResult,
};
use talia_claude_cli::{
    Env, HookMatcher, Options, PermissionMode, Plugin, Query, SDK_VERSION, Settings, SystemPrompt,
    Thinking, Tools, UserMessage,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::support::{Cli, drain, lock, start};

const SCENARIOS: &str = include_str!("../oracle/scenarios.json");
const EXPECTED: &str = include_str!("../fixtures/sdk-wire.json");

/// Answers every callback with the current step's `answer`.
#[derive(Clone)]
struct Answers {
    current: Arc<Mutex<Value>>,
    invoked: mpsc::UnboundedSender<()>,
}

impl Answers {
    fn take(&self) -> Value {
        let answer = lock(&self.current).clone();
        let _ = self.invoked.send(());
        answer
    }
}

fn classification(value: &Value) -> Option<DecisionClassification> {
    match value["decisionClassification"].as_str()? {
        "user_temporary" => Some(DecisionClassification::UserTemporary),
        "user_permanent" => Some(DecisionClassification::UserPermanent),
        "user_reject" => Some(DecisionClassification::UserReject),
        other => panic!("unknown classification {other}"),
    }
}

pub fn permission_result(answer: &Value) -> Option<PermissionResult> {
    match answer["behavior"].as_str()? {
        "allow" => Some(PermissionResult::Allow {
            updated_input: answer.get("updatedInput").cloned(),
            updated_permissions: answer["updatedPermissions"]
                .as_array()
                .map(|updates| updates.iter().cloned().map(PermissionUpdate).collect()),
            classification: classification(answer),
        }),
        "deny" => Some(PermissionResult::Deny {
            message: answer["message"].as_str().unwrap_or_default().to_owned(),
            interrupt: answer["interrupt"] == true,
            classification: classification(answer),
        }),
        other => panic!("unknown behaviour {other}"),
    }
}

pub fn elicitation_result(answer: &Value) -> Option<ElicitationResult> {
    let action = match answer["action"].as_str()? {
        "accept" => ElicitationAction::Accept,
        "decline" => ElicitationAction::Decline,
        "cancel" => ElicitationAction::Cancel,
        other => panic!("unknown action {other}"),
    };
    Some(ElicitationResult {
        action,
        content: answer.get("content").cloned(),
    })
}

#[async_trait]
impl CanUseTool for Answers {
    async fn can_use_tool(
        &self,
        _request: ToolPermissionRequest,
        _cancel: CancellationToken,
    ) -> Result<Option<PermissionResult>, HandlerError> {
        Ok(permission_result(&self.take()))
    }
}

#[async_trait]
impl HookCallback for Answers {
    async fn call(
        &self,
        _input: HookInput,
        _tool_use_id: Option<String>,
        _cancel: CancellationToken,
    ) -> Result<Option<Value>, HandlerError> {
        Ok(Some(self.take()))
    }
}

#[async_trait]
impl ElicitationHandler for Answers {
    async fn elicit(
        &self,
        _request: ElicitationRequest,
        _request_id: String,
        _cancel: CancellationToken,
    ) -> Result<Option<ElicitationResult>, HandlerError> {
        Ok(elicitation_result(&self.take()))
    }
}

#[async_trait]
impl UserDialogHandler for Answers {
    async fn show(
        &self,
        _request: UserDialogRequest,
        _request_id: String,
        _cancel: CancellationToken,
    ) -> Result<Option<UserDialogResult>, HandlerError> {
        let answer = self.take();
        Ok(match answer["behavior"].as_str() {
            Some("completed") => Some(UserDialogResult::Completed(answer["result"].clone())),
            Some("cancelled") => Some(UserDialogResult::Cancelled),
            _ => None,
        })
    }
}

/// The in-process MCP server of the oracle.
struct Server(Value);

#[async_trait]
impl SdkMcpServer for Server {
    async fn handle(&self, message: Value) -> Result<Value, HandlerError> {
        let Some(id) = message.get("id") else {
            return Ok(Value::Null);
        };
        let method = message["method"].as_str().unwrap_or_default();
        let result = self.0.get(method).cloned().unwrap_or_else(|| json!({}));
        Ok(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

fn text(value: &Value) -> String {
    value.as_str().expect("a string").to_owned()
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| items.iter().map(text).collect())
        .unwrap_or_default()
}

fn options(spec: &Value, answers: &Answers, mcp: &Value) -> Options {
    let mut options = Options::new(text(&spec["executable"]));
    let env: Env = spec["env"]
        .as_object()
        .expect("an env")
        .iter()
        .map(|(key, value)| (key.into(), text(value).into()))
        .collect();
    options.env = Some(env);
    for (key, value) in spec.as_object().expect("options") {
        let flag = || value.as_bool().expect("a bool");
        match key.as_str() {
            "executable" | "env" => {}
            "executableArgs" => options.executable_args = texts(value),
            "cwd" => options.cwd = Some(PathBuf::from(text(value))),
            "model" => options.model = Some(text(value)),
            "title" => options.title = Some(text(value)),
            "tools" => {
                options.tools = Some(if value["preset"] == true {
                    Tools::Preset
                } else {
                    Tools::List(texts(&value["list"]))
                });
            }
            "permissionMode" => {
                options.permission_mode =
                    Some(serde_json::from_value::<PermissionMode>(value.clone()).expect("a mode"));
            }
            "includePartialMessages" => options.include_partial_messages = flag(),
            "promptSuggestions" => options.prompt_suggestions = Some(flag()),
            "effort" => options.effort = Some(text(value)),
            "sessionId" => options.session_id = Some(text(value)),
            "resume" => options.resume = Some(text(value)),
            "resumeSessionAt" => options.resume_session_at = Some(text(value)),
            "forkSession" => options.fork_session = flag(),
            "continue" => options.continue_conversation = flag(),
            "allowDangerouslySkipPermissions" => {
                options.allow_dangerously_skip_permissions = flag()
            }
            "maxTurns" => options.max_turns = value.as_u64(),
            "maxBudgetUsd" => options.max_budget_usd = value.as_f64(),
            "taskBudget" => options.task_budget = value.as_u64(),
            "maxThinkingTokens" => options.max_thinking_tokens = value.as_u64(),
            "agent" => options.agent = Some(text(value)),
            "betas" => options.betas = texts(value),
            "debugFile" => options.debug_file = Some(text(value)),
            "debug" => options.debug = flag(),
            "permissionPromptToolName" => options.permission_prompt_tool_name = Some(text(value)),
            "fallbackModel" => options.fallback_model = Some(text(value)),
            "includeHookEvents" => options.include_hook_events = flag(),
            "persistSession" => options.persist_session = Some(flag()),
            "strictMcpConfig" => options.strict_mcp_config = flag(),
            "settingSources" => options.setting_sources = Some(texts(value)),
            "settings" => {
                options.settings = Some(match value.as_str() {
                    Some(path) => Settings::Path(path.to_owned()),
                    None => Settings::Inline(value.clone()),
                });
            }
            "thinking" => {
                let display = value["display"].as_str().map(str::to_owned);
                options.thinking = Some(match value["type"].as_str() {
                    Some("adaptive") => Thinking::Adaptive { display },
                    Some("enabled") => Thinking::Enabled {
                        budget_tokens: value["budgetTokens"].as_u64(),
                        display,
                    },
                    _ => Thinking::Disabled,
                });
            }
            "jsonSchema" => options.json_schema = Some(value.clone()),
            "systemPrompt" => {
                options.system_prompt = match value.as_str() {
                    Some(prompt) => SystemPrompt::Text(prompt.to_owned()),
                    None => SystemPrompt::Preset {
                        append: value["append"].as_str().map(str::to_owned),
                        exclude_dynamic_sections: value["excludeDynamicSections"].as_bool(),
                    },
                };
            }
            "agents" => options.agents = Some(value.clone()),
            "extraArgs" => {
                options.extra_args = value
                    .as_array()
                    .expect("pairs")
                    .iter()
                    .map(|pair| (text(&pair[0]), pair[1].as_str().map(str::to_owned)))
                    .collect();
            }
            "additionalDirectories" => options.additional_directories = texts(value),
            "allowedTools" => options.allowed_tools = texts(value),
            "disallowedTools" => options.disallowed_tools = texts(value),
            "supportedDialogKinds" => options.supported_dialog_kinds = Some(texts(value)),
            "plugins" => {
                options.plugins = texts(value)
                    .into_iter()
                    .map(|path| Plugin {
                        path,
                        skip_mcp_discovery: false,
                    })
                    .collect();
            }
            "canUseTool" => options.can_use_tool = Some(Arc::new(answers.clone())),
            "onElicitation" => options.on_elicitation = Some(Arc::new(answers.clone())),
            "onUserDialog" => options.on_user_dialog = Some(Arc::new(answers.clone())),
            "hooks" => {
                options.hooks = value
                    .as_object()
                    .expect("events")
                    .iter()
                    .map(|(event, matchers)| {
                        let matchers = matchers
                            .as_array()
                            .expect("matchers")
                            .iter()
                            .map(|matcher| {
                                let mut hook = HookMatcher::new(Arc::new(answers.clone()));
                                hook.matcher = matcher["matcher"].as_str().map(str::to_owned);
                                hook.timeout = matcher["timeout"].as_u64();
                                hook
                            })
                            .collect();
                        (event.clone(), matchers)
                    })
                    .collect();
            }
            "mcpServers" => {
                options.mcp_servers = value
                    .as_array()
                    .expect("pairs")
                    .iter()
                    .map(|pair| (text(&pair[0]), pair[1].clone()))
                    .collect();
            }
            "sdkMcpServers" => {
                options.sdk_mcp_servers = texts(value)
                    .into_iter()
                    .map(|name| (name, Arc::new(Server(mcp.clone())) as Arc<dyn SdkMcpServer>))
                    .collect();
            }
            other => panic!("the test does not know the option {other}"),
        }
    }
    options
}

/// Request ids are random on both sides.
fn without_ids(line: &str) -> String {
    let value: Value = serde_json::from_str(line).expect("a JSON line");
    match value["request_id"].as_str() {
        Some(id) => line.replacen(
            &format!("\"request_id\":\"{id}\""),
            "\"request_id\":\"#\"",
            1,
        ),
        None => line.to_owned(),
    }
}

async fn call(query: Query, name: String, args: Vec<Value>, mcp: Value) -> Result<Value, String> {
    let arg = |at: usize| args.get(at).cloned().unwrap_or(Value::Null);
    let string = |at: usize| arg(at).as_str().unwrap_or_default().to_owned();
    let unit = |_: ()| Value::Null;
    let result = match name.as_str() {
        "interrupt" => query.interrupt(arg(0) == true).await.map(|receipt| {
            receipt.map_or(
                Value::Null,
                |r| json!({"still_queued": r.still_queued, "cancelled": r.cancelled}),
            )
        }),
        "setPermissionMode" => query
            .set_permission_mode(serde_json::from_value(arg(0)).expect("a mode"))
            .await
            .map(unit),
        "setModel" => query.set_model(arg(0).as_str()).await.map(unit),
        "setMaxThinkingTokens" => query
            .set_max_thinking_tokens(arg(0).as_u64(), arg(1).as_str())
            .await
            .map(unit),
        "applyFlagSettings" => query.apply_flag_settings(arg(0)).await.map(unit),
        "getSettings" => query.get_settings().await,
        "getContextUsage" => query.get_context_usage(arg(0).as_str()).await,
        "getUsage" => query.get_usage(arg(0) == true).await,
        "stopTask" => query.stop_task(&string(0)).await.map(unit),
        "backgroundTasks" => query
            .background_tasks(arg(0).as_str())
            .await
            .map(Value::Bool),
        "getTaskOutput" => query.get_task_output(&string(0)).await,
        "cancelAsyncMessage" => query
            .cancel_async_message(&string(0))
            .await
            .map(Value::Bool),
        "mcpServerStatus" => query.mcp_server_status().await.map(Value::Array),
        "reconnectMcpServer" => query.reconnect_mcp_server(&string(0)).await.map(unit),
        "toggleMcpServer" => query
            .toggle_mcp_server(&string(0), arg(1) == true)
            .await
            .map(unit),
        "readMcpResource" => query.read_mcp_resource(&string(0), &string(1)).await,
        "setMcpServers" => {
            let mut servers = Vec::new();
            let mut sdk: Vec<(String, Arc<dyn SdkMcpServer>)> = Vec::new();
            for pair in arg(0).as_array().expect("pairs") {
                if pair[1] == "sdk" {
                    sdk.push((text(&pair[0]), Arc::new(Server(mcp.clone()))));
                } else {
                    servers.push((text(&pair[0]), pair[1].clone()));
                }
            }
            query
                .set_mcp_servers(servers, sdk)
                .await
                .map(|set| json!({"added": set.added, "removed": set.removed}))
        }
        "listPermissionRules" => query.list_permission_rules().await,
        "reloadSkills" => query.reload_skills().await,
        "request" => query.request(arg(0)).await,
        other => panic!("the test does not know the call {other}"),
    };
    result.map_err(|error| error.to_string())
}

async fn next(cli: &mut Cli, written: &mut Vec<String>) -> Value {
    let line = cli.line().await.expect("stdin is open");
    let value = serde_json::from_str(&line).expect("a JSON line");
    written.push(line);
    value
}

async fn run(spec: &Value, expected: &Value, mcp: &Value) {
    let name = text(&spec["name"]);
    let (invoked, mut invocations) = mpsc::unbounded_channel();
    let answers = Answers {
        current: Arc::default(),
        invoked,
    };
    let (query, mut messages, mut cli) = start(options(&spec["options"], &answers, mcp));

    assert_eq!(json!(cli.command.program), expected["command"], "{name}");
    assert_eq!(json!(cli.command.args), expected["args"], "{name}");
    assert_eq!(json!(cli.command.cwd), expected["cwd"], "{name}");
    let env: Value = cli
        .command
        .env
        .iter()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), json!(v.to_string_lossy())))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert_eq!(env, expected["env"], "{name}");

    let mut written = Vec::new();
    let initialize = next(&mut cli, &mut written).await;
    cli.succeed(
        &initialize,
        Some(talia_claude_cli::fake::default_initialize_response()),
    )
    .await;
    query.initialization_result().await.expect("initialized");

    let mut exited = false;
    for step in spec["steps"].as_array().expect("steps") {
        if let Some(message) = step.get("user") {
            query
                .send(UserMessage::from_value(message.clone()))
                .expect("sent");
            next(&mut cli, &mut written).await;
        } else if let Some(message) = step.get("cli") {
            *lock(&answers.current) = step.get("answer").cloned().unwrap_or(Value::Null);
            cli.write(message).await;
            if step.get("answer").is_some() {
                invocations.recv().await.expect("a callback ran");
            }
            let answered = message["type"] == "control_request"
                && step["silent"] != true
                && step.get("answer") != Some(&Value::Null);
            if answered {
                next(&mut cli, &mut written).await;
            }
        } else if let Some(method) = step.get("call") {
            let args = step["args"].as_array().expect("args").clone();
            let task = tokio::spawn(call(query.clone(), text(method), args, mcp.clone()));
            let request = next(&mut cli, &mut written).await;
            if let Some(error) = step.get("error") {
                let response = json!({"subtype": "error", "request_id": request["request_id"], "error": error});
                cli.write(&json!({"type": "control_response", "response": response}))
                    .await;
                assert_eq!(task.await.expect("joins"), Err(text(error)), "{name}");
            } else {
                cli.succeed(&request, step.get("respond").cloned()).await;
                let value = task.await.expect("joins").expect("succeeds");
                if method == "backgroundTasks" {
                    let backgrounded = step["respond"].get("backgrounded").cloned();
                    assert_eq!(value, backgrounded.unwrap_or(json!(true)), "{name}");
                } else if method == "interrupt" {
                    assert_eq!(value["still_queued"], step["respond"]["still_queued"]);
                }
            }
        } else if let Some(server) = step.get("serverMessage") {
            query
                .send_mcp_message(&text(&server["server"]), server["message"].clone())
                .expect("sent");
            next(&mut cli, &mut written).await;
        } else if step["endInput"] == true {
            query.end_input();
            assert_eq!(cli.line().await, None, "{name}: stdin closes");
        } else if let Some(code) = step["exit"].as_i64() {
            cli.exit(i32::try_from(code).expect("a code"));
            exited = true;
        } else {
            panic!("unknown step {step}");
        }
    }
    if !exited {
        cli.exit(0);
    }

    let (delivered, failure) = drain(&mut messages).await;
    let written: Vec<String> = written.iter().map(|line| without_ids(line)).collect();
    let wanted: Vec<String> = expected["lines"]
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| without_ids(line.as_str().expect("a line")))
        .collect();
    assert_eq!(written, wanted, "{name}");
    assert_eq!(json!(delivered), expected["delivered"], "{name}");
    assert_eq!(
        json!(failure.map(|error| error.to_string())),
        expected["error"],
        "{name}"
    );
}

#[tokio::test(start_paused = true)]
async fn writes_what_the_sdk_writes() {
    let spec: Value = serde_json::from_str(SCENARIOS).expect("scenarios");
    let expected: Value = serde_json::from_str(EXPECTED).expect("expectations");
    assert_eq!(expected["sdkVersion"], SDK_VERSION);
    let scenarios = spec["scenarios"].as_array().expect("scenarios");
    let results = expected["scenarios"].as_array().expect("results");
    assert_eq!(scenarios.len(), results.len(), "regenerate the fixtures");
    for (scenario, result) in scenarios.iter().zip(results) {
        assert_eq!(scenario["name"], result["name"]);
        run(scenario, result, &spec["mcpServer"]).await;
    }
}

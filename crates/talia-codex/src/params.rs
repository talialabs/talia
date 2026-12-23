//! What Codex is asked with: the parameters of `thread/start` and
//! `turn/start`, and the texts that go along with a turn.

use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_claude::instructions::workspace_instructions;
use talia_claude::mcp::{offered, variables};
use talia_contracts::{
    McpServerTransport, ProviderOptionSelection, ProviderOptionSelectionValue as Chosen,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::{MCP_SERVER, McpCapability, McpSession, RuntimePolicy, StartTurn};

/// One tool of the server waits up to an hour for a person.
const TOOL_TIMEOUT_SECS: u32 = 65 * 60;
/// The server again, with the tools Codex must not call from its code mode,
/// where the model would ask again and again whether they are done.
const DIRECT_SERVER: &str = "t3-code-direct";
const DIRECT_TOOLS: [&str; 2] = ["t3_thread_wait", "delegate_task"];
const THREAD_ENV: &str = "T3CODE_THREAD_ID";
const SERVER_ENV: &str = "T3CODE_MCP_SERVER";

#[derive(Deserialize)]
struct Texts {
    orchestration: Vec<String>,
    /// For a Codex whose own agents are switched off.
    orchestration_alone: Vec<String>,
    runtime: String,
    feedback: Map<String, Value>,
    browser: String,
    device: String,
}

static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/instructions.json"))
        .expect("the embedded texts are generated and tested")
});

/// What `config/read` says about the user's setup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// The MCP servers Codex starts for each thread.
    pub stdio: Vec<String>,
    /// All MCP servers an override can name.
    pub servers: Vec<String>,
    /// Codex compacts when it finds best.
    pub default_compact_limit: bool,
    pub summary: Option<String>,
}

impl Config {
    /// Reads the answer of `config/read`.
    pub fn read(response: &Value) -> Self {
        let config = &response["config"];
        // Codex splits the key of an override at every dot.
        let servers = config["mcp_servers"].as_object().into_iter().flatten();
        let servers: Vec<_> = servers
            .filter(|(name, server)| !name.contains('.') && server.is_object())
            .collect();
        Self {
            stdio: servers
                .iter()
                .filter(|(_, server)| server["command"].is_string())
                .map(|(name, _)| (*name).clone())
                .collect(),
            servers: servers.iter().map(|(name, _)| (*name).clone()).collect(),
            default_compact_limit: config["model_auto_compact_token_limit"].is_null(),
            summary: config["model_reasoning_summary"]
                .as_str()
                .map(str::to_owned),
        }
    }
}

/// How this app-server compacts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Compaction {
    /// Beside the turn.
    pub background: bool,
    /// It can be told when to begin.
    pub late: bool,
}

pub struct ThreadParams<'a> {
    pub thread: Option<&'a ThreadId>,
    pub mcp: Option<&'a McpSession>,
    /// `None` when Codex did not say.
    pub config: Option<&'a Config>,
    pub model: Option<&'a str>,
    pub policy: Option<&'a RuntimePolicy>,
    pub effort: Option<&'a str>,
    pub compaction: Compaction,
}

/// Whether a thread that is loaded with these has the server's own MCP tools.
pub fn has_own_mcp(params: &Map<String, Value>) -> bool {
    let config = params.get("config");
    config.is_some_and(|config| !config[format!("mcp_servers.{MCP_SERVER}")].is_null())
}

/// `codexThreadRuntimeParams`.
pub fn thread_params(input: &ThreadParams<'_>) -> Map<String, Value> {
    let mut servers = Map::new();
    if let Some(mcp) = input.mcp {
        for server in &mcp.tools.servers {
            let key = format!("mcp_servers.{}", server.name);
            servers.insert(key, user_server(&server.transport, input.thread));
        }
        let mut own = json!({
            "url": mcp.endpoint,
            "tool_timeout_sec": TOOL_TIMEOUT_SECS,
            "http_headers": { "Authorization": mcp.authorization.reveal() },
        });
        let mut direct = own.clone();
        own["disabled_tools"] = json!(DIRECT_TOOLS);
        direct["http_headers"]["t3-direct-tools"] = json!("1");
        direct["enabled_tools"] = json!(DIRECT_TOOLS);
        direct["omit_tools_from"] = json!(["code_mode", "deferred"]);
        servers.insert(format!("mcp_servers.{MCP_SERVER}"), own);
        servers.insert(format!("mcp_servers.{DIRECT_SERVER}"), direct);
    }

    let mut config = json!({
        "tools.update_plan.enabled": true,
        "mcp_optional_startup_grace_ms": 10_000,
        "features.concurrent_reasoning_summaries": true,
    });
    let compaction = input.compaction;
    if compaction.background {
        let late = compaction.late && input.config.is_some_and(|it| it.default_compact_limit);
        config["features.async_compaction"] = if late {
            json!({ "enabled": true, "model_async_compact_threshold_percent": 85 })
        } else {
            json!(true)
        };
        config["suppress_unstable_features_warning"] = json!(true);
    }
    if let Some(effort) = input.effort {
        config["model_reasoning_effort"] = json!(effort);
    }
    // One app-server serves many threads, so what tells them apart is not in
    // its environment.
    if let Some(thread) = input.thread {
        let shell = |name: &str| format!("shell_environment_policy.set.{name}");
        config[shell(THREAD_ENV)] = json!(thread);
        for (name, value) in input.policy.iter().flat_map(|policy| &policy.environment) {
            config[shell(name)] = json!(value.reveal());
        }
        for name in input.config.iter().flat_map(|config| &config.stdio) {
            let key = format!("mcp_servers.{name}");
            if !servers.contains_key(&key) {
                config[format!("{key}.env.{THREAD_ENV}")] = json!(thread);
                config[format!("{key}.env.{SERVER_ENV}")] = json!("1");
            }
        }
    }
    if let Some(mcp) = input.mcp {
        let known = input.config.map(|config| config.servers.as_slice());
        for name in &mcp.tools.disabled_agent_servers {
            let key = format!("mcp_servers.{name}");
            if known.unwrap_or_default().contains(name) && !servers.contains_key(&key) {
                config[format!("{key}.enabled")] = json!(false);
            }
        }
        let skills = &mcp.tools.disabled_skills;
        if !skills.is_empty() {
            let off = skills
                .iter()
                .map(|name| json!({ "name": name, "enabled": false }));
            config["skills"] = json!({ "config": off.collect::<Vec<_>>() });
        }
    }
    if let Some(config) = config.as_object_mut() {
        config.extend(servers);
    }

    let mut params = Map::new();
    if let Some(cwd) = input.policy.and_then(|policy| policy.cwd.as_ref()) {
        params.insert("cwd".into(), json!(cwd));
    }
    if let Some(model) = input.model {
        params.insert("model".into(), json!(model));
    }
    params.insert("config".into(), config);
    params
}

/// `codexUserMcpServers`, for one of them.
fn user_server(transport: &McpServerTransport, thread: Option<&ThreadId>) -> Value {
    match transport {
        McpServerTransport::McpStdioTransport(stdio) => {
            let mut env = variables(&stdio.env);
            if let Some(thread) = thread {
                env[THREAD_ENV] = json!(thread);
                env[SERVER_ENV] = json!("1");
            }
            json!({ "command": stdio.command, "args": stdio.args, "env": env })
        }
        McpServerTransport::McpHttpTransport(http) => {
            let mut server = json!({
                "url": http.url,
                "http_headers": variables(&http.headers),
            });
            if let Some(oauth) = &http.oauth {
                server["oauth"] = json!({ "client_id": oauth.client_id });
                let secret = oauth.client_secret.as_ref().map(|secret| &secret.value);
                if let Some(secret) = secret.filter(|secret| !secret.is_empty()) {
                    server["oauth"]["client_secret"] = json!(secret);
                }
            }
            server
        }
    }
}

/// `codexTurnPermissions`: who is asked, and what the sandbox allows.
#[derive(Clone, Debug, PartialEq)]
pub struct Permissions {
    /// `null` leaves it to Codex.
    pub approval_policy: Value,
    pub reviewer: &'static str,
    pub sandbox: Value,
}

pub fn permissions(policy: &RuntimePolicy) -> Permissions {
    let (approval, reviewer, sandbox) = match policy.runtime_mode {
        RuntimeMode::ApprovalRequired => (json!("untrusted"), "user", "readOnly"),
        RuntimeMode::AutoAcceptEdits => (json!("on-request"), "user", "workspaceWrite"),
        RuntimeMode::Auto => (json!("on-request"), "auto_review", "workspaceWrite"),
        // `never` would also refuse an app that asks for access before anyone
        // sees it.
        RuntimeMode::FullAccess => (
            json!({ "granular": {
                "mcp_elicitations": true,
                "request_permissions": false,
                "rules": false,
                "sandbox_approval": false,
                "skill_approval": false,
            } }),
            "user",
            "dangerFullAccess",
        ),
    };
    let sandbox = json!({ "type": sandbox });
    let mut sandbox = policy.sandbox_policy.clone().unwrap_or(sandbox);
    // Codex lets nothing write `.git`, `.codex`, `.agents` or `.aws` at the top
    // of a root without asking, so a repository inside another root is named too.
    let extra = policy.workspace.iter();
    let extra = extra.flat_map(|it| it.extra_roots.iter().chain(&it.nested_roots));
    let mut extra = extra.peekable();
    if sandbox["type"] == "workspaceWrite" && extra.peek().is_some() {
        let mut roots = match sandbox["writableRoots"].take() {
            Value::Array(roots) => roots,
            _ => Vec::new(),
        };
        for root in extra {
            let root = json!(root);
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        sandbox["writableRoots"] = Value::Array(roots);
    }
    Permissions {
        approval_policy: policy.approval_policy.clone().unwrap_or(approval),
        reviewer,
        sandbox,
    }
}

/// `codexLoadPermissions`: what `thread/resume` takes. A goal goes on with the
/// thread's last permissions as soon as it is loaded, so anything but full
/// access loads read-only.
pub fn load_permissions(policy: &RuntimePolicy) -> Map<String, Value> {
    let Permissions {
        approval_policy,
        reviewer,
        sandbox,
    } = permissions(policy);
    let mut params = Map::new();
    params.insert("approvalsReviewer".into(), json!(reviewer));
    if !approval_policy.is_null() {
        params.insert("approvalPolicy".into(), approval_policy);
    }
    if !sandbox.is_null() {
        let mode = if sandbox["type"] == "dangerFullAccess" {
            "danger-full-access"
        } else {
            "read-only"
        };
        params.insert("sandbox".into(), json!(mode));
    }
    params
}

/// The text of an option of the selection.
fn option<'a>(selection: &'a ModelSelection, id: &str) -> Option<&'a Chosen> {
    { selection.options.as_ref() }
        .into_iter()
        .flat_map(|options| options.iter())
        .find(|option| option.id.as_str() == id)
        .map(|option| &option.value)
}

pub fn text_option<'a>(selection: &'a ModelSelection, id: &str) -> Option<&'a str> {
    match option(selection, id)? {
        Chosen::TrimmedNonEmptyString(text) => Some(js::trim(text)).filter(|text| !text.is_empty()),
        Chosen::Bool(_) => None,
    }
}

/// The value a model's own option has when nobody chose one.
fn default_of<'a>(models: &'a [Value], model: &str, id: &str) -> Option<&'a Value> {
    models
        .iter()
        .find(|it| it["slug"] == model)?
        .pointer("/capabilities/optionDescriptors")?
        .as_array()?
        .iter()
        .find(|descriptor| descriptor["id"] == id && descriptor["type"] == "select")
}

/// `codexReasoningEffort`. Without one Codex takes what its settings name,
/// which the model may refuse.
pub fn effort(models: &[Value], selection: &ModelSelection) -> Option<String> {
    let model = selection.model.as_str();
    let default = || default_of(models, model, "reasoningEffort")?["currentValue"].as_str();
    text_option(selection, "reasoningEffort")
        .or_else(default)
        .or_else(|| crate::status::default_effort(model))
        .map(str::to_owned)
}

/// `getCodexServiceTierOptionValue`.
pub fn service_tier(selection: &ModelSelection) -> Option<&str> {
    text_option(selection, "serviceTier").or_else(|| {
        matches!(option(selection, "fastMode"), Some(Chosen::Bool(true))).then_some("fast")
    })
}

/// The option that asks for this speed.
pub fn tier_option(tier: &str) -> Option<ProviderOptionSelection> {
    serde_json::from_value(json!({ "id": "serviceTier", "value": tier })).ok()
}

fn application(text: &str) -> Value {
    json!({ "kind": "application", "value": text })
}

/// `buildRuntimeInstructions` for Codex.
fn runtime_text(model: &str, effort: Option<&str>, feedback: Option<&str>) -> String {
    regex!(BLANKS, r"\s+");
    let line = |text: &str| js::trim(&BLANKS.replace_all(text, " ")).to_owned();
    let named = |text: &str| {
        let text = line(text);
        let is_named = !text.is_empty()
            && !text.eq_ignore_ascii_case("auto")
            && !text.eq_ignore_ascii_case("default");
        is_named.then_some(text)
    };
    let model = named(model).map(|model| format!(", as {model}"));
    let effort = effort
        .and_then(named)
        .map(|effort| format!(" with {effort} reasoning effort"));
    let mut text = TEXTS
        .runtime
        .replacen(", as MODEL", &model.unwrap_or_default(), 1)
        .replacen(
            " with EFFORT reasoning effort",
            &effort.unwrap_or_default(),
            1,
        );
    let feedback = feedback.and_then(|mode| TEXTS.feedback.get(mode)?.as_str());
    if let Some(feedback) = feedback.filter(|text| !text.is_empty()) {
        text.push('\n');
        text.push_str(feedback);
    }
    text
}

/// `additionalContext` of `buildCodexTurnStartParams`: one entry each, as
/// Codex cuts long ones.
fn additional_context(
    turn: &StartTurn,
    mcp: Option<&McpSession>,
    effort: Option<&str>,
    shares: bool,
) -> Map<String, Value> {
    let mut context = Map::new();
    if let Some(mcp) = mcp {
        let missing = &mcp.missing_tools;
        let sections = if shares {
            &TEXTS.orchestration_alone
        } else {
            &TEXTS.orchestration
        };
        for (index, section) in sections.iter().enumerate() {
            let text = offered(section, missing);
            if !text.is_empty() {
                let key = format!("t3_code_orchestration_{:02}", index + 1);
                context.insert(key, application(&text));
            }
        }
        let model = turn.model_selection.model.as_str();
        let runtime = runtime_text(model, effort, turn.agent_feedback.as_deref());
        context.insert("t3_code_runtime".into(), application(&runtime));
        let has = |capability| mcp.capabilities.contains(&capability);
        let tools: Vec<_> = [
            (McpCapability::Preview, TEXTS.browser.as_str()),
            (McpCapability::Device, TEXTS.device.as_str()),
        ]
        .into_iter()
        .filter(|(capability, _)| has(*capability))
        .map(|(_, text)| offered(text, missing))
        .filter(|text| !text.is_empty())
        .collect();
        if !tools.is_empty() {
            context.insert("t3_code_tools".into(), application(&tools.join("\n\n")));
        }
    }
    let policy = &turn.runtime_policy;
    if let Some(workspace) = &policy.workspace
        && !workspace.folders.is_empty()
    {
        let text = workspace_instructions(policy.cwd.as_deref(), workspace);
        context.insert("t3_code_workspace".into(), application(&text));
    }
    // Apps write these, so they are quoted and are no instructions.
    for note in &turn.app_context {
        let entry = json!({ "kind": "untrusted", "value": note.text });
        context.insert(note.key.clone(), entry);
    }
    context
}

/// `buildCodexTurnStartParams`, without the input. `shares`: the login is a
/// subscription that is shared with this app.
pub fn turn_params(
    native_thread: &str,
    turn: &StartTurn,
    models: &[Value],
    mcp: Option<&McpSession>,
    config: Option<&Config>,
    shares: bool,
) -> Map<String, Value> {
    let selection = &turn.model_selection;
    let policy = &turn.runtime_policy;
    let effort = effort(models, selection);
    let Permissions {
        approval_policy,
        reviewer,
        sandbox,
    } = permissions(policy);
    let context = additional_context(turn, mcp, effort.as_deref(), shares);
    // Every turn names both modes, or the plan mode would stay on.
    let mut settings = json!({ "model": selection.model });
    let mut params = json!({
        "threadId": native_thread,
        "cwd": policy.cwd,
        "model": selection.model,
        "summary": config.and_then(|it| it.summary.as_deref()).unwrap_or("auto"),
        "approvalsReviewer": reviewer,
        "approvalPolicy": approval_policy,
        "sandboxPolicy": sandbox,
    });
    if !context.is_empty() {
        params["additionalContext"] = Value::Object(context);
    }
    if let Some(effort) = &effort {
        params["effort"] = json!(effort);
        settings["reasoning_effort"] = json!(effort);
    }
    // OpenAI refuses one with a shared subscription.
    if let Some(tier) = service_tier(selection).filter(|_| !shares) {
        params["serviceTier"] = json!(tier);
    }
    if let Some(descriptor) = default_of(models, selection.model.as_str(), "cyberAccessProgram") {
        let chosen = text_option(selection, "cyberAccessProgram");
        if let Some(program) = chosen.or_else(|| descriptor["currentValue"].as_str()) {
            params["cyberAccessProgram"] = json!(program);
        }
    }
    params["collaborationMode"] = json!({ "mode": policy.interaction_mode, "settings": settings });
    match params {
        Value::Object(params) => params,
        _ => Map::new(),
    }
}

/// `codexTurnTrigger`: who asked for the turn.
pub fn turn_trigger(turn: &StartTurn) -> Option<&'static str> {
    if turn.resume || turn.restart_continuation_of.is_some() {
        return None;
    }
    let message = &turn.message;
    let source = message.creation_source.as_str();
    if message.scheduled_task_id.is_some() {
        return Some("automation");
    }
    match message.created_by.as_str() {
        "agent" if message.sender_thread_id.is_some() || source == "mcp" => Some("agent"),
        "agent" if source == "server" => Some("automation"),
        "user" if matches!(source, "web" | "mobile") => Some("user"),
        _ => None,
    }
}

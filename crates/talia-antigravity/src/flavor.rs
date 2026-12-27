//! `agy` as an ACP agent (`makeAntigravityAcpAdapterFlavor`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::{AUTH_REQUIRED, AcpError, INTERNAL_ERROR, INVALID_PARAMS};
use talia_acp::flavor::{
    BackgroundActivity, Card, ChildrenAtWork, ChildrenQuery, Flavor, Form, OutcomeCheck, Outliving,
    Rewrite, Start, SteerBoundary, SubagentReport, SubagentTranscript, TranscriptQuery,
};
use talia_acp::js::{Object, object, text, trimmed};
use talia_acp::mcp::own_tool;
use talia_acp::model::ToolCall;
use talia_acp::permission;
use talia_acp::policy::{Disposition, Policy};
use talia_acp::prompt::linking_instructions;
use talia_acp::regex;
use talia_acp::runtime::{Runtime, Startup, choices, offers};
use talia_agent_names::STORED_SERVER;
use talia_claude_cli::Command;
use talia_contracts::ChatAttachment;
use talia_model::*;
use talia_prims::{Random, uuid};
use talia_provider::{MCP_SERVER, OpenSession, RuntimePolicy};

use crate::beside;
use crate::catalog::{Catalog, DEFAULT_MODEL};
use crate::launch::Instance;
use crate::links::SIGN_IN;
use crate::normalize::{self, Reports};
use crate::outcome::{self, Watch};
use crate::steer::ReplyBoundary;
use crate::storage;
use crate::subagents;
use crate::{
    at_work, files, probe, profile_mcp, prompt, questions, session_files, transcript, version,
};

pub const DRIVER: &str = "antigravity";

/// Upstream's version, which `agy` is told with its client's name.
const CLIENT_VERSION: &str = "0.1.17";
const IDLE_MS: u64 = 30 * 60 * 1000;
const NO_BROWSER: &str = "No browser is available here";

regex!(OWN_TITLE, r"^Run mcp_(talia|t3-code)_([A-Za-z0-9_]+)\??$");
regex!(PROXIED_TITLE, r"^MCP Tool ([A-Za-z0-9_]+)\??$");

/// `AntigravityProviderCapabilities`
pub fn capabilities() -> &'static ProviderCapabilities {
    static CAPABILITIES: OnceLock<ProviderCapabilities> = OnceLock::new();
    CAPABILITIES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/capabilities.json"))
            .expect("the embedded capabilities are generated and tested")
    })
}

pub struct Antigravity {
    pub instance: Arc<Instance>,
    pub catalog: Arc<Catalog>,
    pub attachments_dir: PathBuf,
    pub random: Arc<dyn Random>,
    /// Every name of a server that `agy` was seen to load from its own files.
    /// None is ever taken out: an open session may still have it.
    pub theirs: Mutex<BTreeSet<String>>,
}

/// Whether `agy` could name a call of `theirs` as one of the server `own`:
/// `mcp_<server>_<tool>` does not say where the server's name ends.
fn is_taken(own: &str, theirs: &BTreeSet<String>) -> bool {
    theirs.iter().any(|name| {
        let rest = name.strip_prefix(own);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
    })
}

pub fn client_info() -> Value {
    json!({"name": "t3-code", "title": "T3 Code", "version": CLIENT_VERSION})
}

pub fn needs_sign_in(error: &AcpError) -> bool {
    match error {
        AcpError::Request {
            code: AUTH_REQUIRED,
            ..
        } => true,
        AcpError::Request {
            code: INTERNAL_ERROR,
            message,
            ..
        } => message.starts_with(NO_BROWSER),
        AcpError::Exited { stderr, .. } => stderr.ends_with(SIGN_IN),
        _ => false,
    }
}

fn appends(initialized: &Value) -> bool {
    initialized["agentCapabilities"]["_meta"]["antigravity"]["systemPrompt"]["append"] == true
}

/// The server's own tools, and its tool that calls another one of them.
fn is_own_tool(tool: &str, arguments: Option<&Object>) -> bool {
    let known = |tool: &str| own_tool(&format!("{MCP_SERVER}.{tool}")).is_some();
    match tool {
        "tool_search" => true,
        "tool_call" => {
            let target = arguments.and_then(|it| trimmed(it.get("name")));
            target.is_some_and(|it| !matches!(it, "tool_call" | "tool_search") && known(it))
        }
        tool => known(tool),
    }
}

/// `isAntigravityT3McpRequest`: only calls that name this server, by the name
/// `own` that it has in this instance's sessions.
fn is_own_request(request: &Object, own: &str) -> bool {
    let call = object(request.get("toolCall"));
    let title = call
        .and_then(|call| trimmed(call.get("title")))
        .unwrap_or("");
    let input = call.and_then(|call| object(call.get("rawInput")));
    if let Some(found) = PROXIED_TITLE.captures(title) {
        let tool = &found[1];
        return input.is_some_and(|input| {
            text(input, "ServerName") == Some(own)
                && text(input, "ToolName") == Some(tool)
                && is_own_tool(tool, object(input.get("Arguments")))
        });
    }
    if input.is_some_and(|input| text(input, "CommandLine").is_some()) {
        return false;
    }
    OWN_TITLE
        .captures(title)
        .is_some_and(|found| &found[1] == own && is_own_tool(&found[2], input))
}

/// `agy` 1.5.29 dropped `oauth-business`; its Google sign-in offers Gemini
/// Enterprise itself (`antigravityAuthMethodId`).
#[must_use]
pub fn sign_in_method(configured: &str, initialized: &Value) -> String {
    let offered = initialized["authMethods"].as_array();
    let gone = configured == "oauth-business"
        && offered.is_some_and(|all| !all.iter().any(|method| method["id"] == configured));
    let method = if gone { "oauth-personal" } else { configured };
    method.to_owned()
}

/// What the client says it can do for `agy`. Only the session of a `thread`
/// reads files for it and shows its forms; a process that writes a title does
/// neither.
pub(crate) fn client_capabilities(thread: bool) -> Value {
    let mut capabilities = json!({
        "fs": {"readTextFile": thread, "writeTextFile": false},
        "terminal": false,
        "session": {"notices": {}, "compaction": {}},
    });
    if thread {
        capabilities["elicitation"] = json!({"form": {}});
    }
    capabilities
}

/// The listed model an id of an older release belongs to.
pub(crate) fn family<'a>(listed: &[&'a str], model: &str) -> Option<&'a str> {
    let of = |family: &&&str| {
        model
            .strip_prefix(**family)
            .is_some_and(|rest| rest.starts_with('-'))
    };
    listed
        .iter()
        .filter(of)
        .max_by_key(|family| family.len())
        .copied()
}

/// A child transcript can still name the thinking level in its model id
/// (`subagentModelSelection`).
fn child_selection(
    instance: &ProviderInstanceId,
    models: &[Value],
    model: &str,
) -> Option<ModelSelection> {
    let listed: Vec<&str> = models.iter().filter_map(|it| it["slug"].as_str()).collect();
    if listed.contains(&model) {
        return None;
    }
    let family = family(&listed, model)?;
    let level = model.get(family.len() + 1..)?;
    let offers = |option: &&Value| {
        let choices = option["options"].as_array();
        option["type"] == "select"
            && option["role"] == "reasoning"
            && choices.is_some_and(|all| all.iter().any(|it| it["id"] == level))
    };
    let described = models.iter().find(|it| it["slug"] == family)?;
    let options = described["capabilities"]["optionDescriptors"].as_array()?;
    let thinking = options.iter().find(offers)?["id"].clone();
    serde_json::from_value(json!({
        "instanceId": instance,
        "model": family,
        "options": [{"id": thinking, "value": level}],
    }))
    .ok()
}

impl Antigravity {
    /// This server's name in the sessions. The person's own server that has the
    /// usual one, or upstream's, keeps it and never gets this server's trust;
    /// with both taken no call has it.
    fn trusted_server(&self) -> Option<&'static str> {
        let theirs = self.theirs.lock().unwrap_or_else(PoisonError::into_inner);
        [MCP_SERVER, STORED_SERVER]
            .into_iter()
            .find(|own| !is_taken(own, &theirs))
    }
}

#[async_trait]
impl Flavor for Antigravity {
    fn background_tasks_end_with_process(&self) -> bool {
        true
    }

    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn harness(&self) -> &'static str {
        "Antigravity"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut capabilities = capabilities().clone();
        let known = self.catalog.known();
        let goals = known
            .commands
            .iter()
            .any(|command| command["name"] == "goal");
        capabilities.turns.supports_native_goals = Some(Some(goals));
        capabilities
    }

    fn idle_timeout_ms(&self) -> Option<u64> {
        Some(IDLE_MS)
    }

    fn sign_in_method(&self, configured: &str, initialized: &Value) -> String {
        sign_in_method(configured, initialized)
    }

    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError> {
        let environment = &session.runtime_policy.environment;
        let mut extra: Vec<(String, String)> = environment
            .iter()
            .map(|(name, value)| (name.clone(), value.reveal().to_owned()))
            .collect();
        extra.push(("T3CODE_THREAD_ID".to_owned(), session.thread_id.to_string()));
        let log = format!("acp-server-t3-{}.log", uuid::v4(&*self.random));
        // Which `agy` on PATH serves, before one is chosen.
        self.instance.probe_path(false).await;
        let (instance, cwd) = (Arc::clone(&self.instance), PathBuf::from(cwd));
        let (command, lease) =
            tokio::task::spawn_blocking(move || instance.command(&cwd, &extra, Some(&log)))
                .await
                .map_err(|error| error.to_string())
                .and_then(|command| command)
                .map_err(|detail| AcpError::Spawn {
                    command: "agy".to_owned(),
                    detail,
                })?;
        Ok(Start {
            command,
            keep: lease.map(|lease| Arc::new(lease) as _),
            auth_method: Some(self.instance.auth_method.clone()),
            authenticate_eagerly: true,
            client_info: client_info(),
            client_capabilities: client_capabilities(true),
        })
    }

    fn prefer_resume(&self) -> bool {
        true
    }

    /// The runtime binds a session's workspace at `session/new`, so one made
    /// for another folder would go on working there.
    async fn reopen_refusal(&self, native: &str, cwd: &str) -> Option<AcpError> {
        let profile = self.instance.profile.clone();
        let (native, cwd) = (native.to_owned(), cwd.to_owned());
        let elsewhere = tokio::task::spawn_blocking(move || {
            session_files::belongs_to_other_workspace(&profile, &native, &cwd)
        });
        let text = "The Antigravity session belongs to another workspace.";
        elsewhere
            .await
            .unwrap_or(false)
            .then(|| AcpError::request(INVALID_PARAMS, text))
    }

    fn mcp_over_http(&self) -> bool {
        true
    }
    fn accepts_http_mcp(&self) -> bool {
        true
    }

    /// `antigravitySessionMeta`
    fn session_meta(&self, initialized: &Value) -> Option<Value> {
        let mut own = Object::new();
        if appends(initialized) {
            own.insert(
                "systemPrompt".to_owned(),
                json!({"append": linking_instructions()}),
            );
        }
        if version::is_at_least(version::of_agent(initialized), version::EAGER_MCP_SERVERS) {
            own.insert("eagerMcpServers".to_owned(), json!([self.own_mcp_server()]));
        }
        (!own.is_empty()).then(|| json!({"antigravity": own}))
    }

    /// A release before 1.5.1 only serves allowlisted editors. One that does
    /// not say what it is, is used.
    fn refusal(&self, initialized: &Value, command: &Command) -> Option<String> {
        let old = version::of_agent(initialized)?;
        if old >= version::OPEN_MODEL_ACCESS {
            return None;
        }
        let version = initialized["agentInfo"]["version"].as_str()?;
        let program = &command.program;
        let action = if self.instance.is_download(Path::new(program)) {
            "Update it in Antigravity setup".to_owned()
        } else {
            format!("Update the Antigravity executable at {program}")
        };
        Some(format!(
            "Antigravity {version} only serves allowlisted editors, not T3 Code. {action} to 1.5.1 or newer, then retry."
        ))
    }

    fn startup(&self, command: &Command) -> Option<Arc<dyn Startup>> {
        let mut args = command.args.iter();
        args.find(|arg| *arg == "--log-file")?;
        Some(Arc::new(profile_mcp::ProfileServers {
            profile: self.instance.profile.clone(),
            log: PathBuf::from(args.next()?),
        }))
    }

    fn opened(&self, runtime: &Runtime) {
        let (options, modes) = (runtime.config_options(), runtime.modes());
        self.catalog
            .learn(&options, &modes, probe::hears(runtime), false);
    }

    /// `agy` resumes interrupted work by itself at startup, before the
    /// thread's MCP servers are attached.
    fn cancels_resumed_work(&self) -> bool {
        true
    }

    fn works_after_prompt(&self) -> bool {
        true
    }

    fn outlives_prompt(&self, call: &ToolCall) -> bool {
        subagents::outlives_prompt(call)
    }

    fn holds_as_command(&self, call: &ToolCall) -> bool {
        subagents::is_awaited_command(call)
    }

    fn may_change_outliving(&self, call: &ToolCall) -> bool {
        subagents::may_change_outliving(call)
    }

    async fn children_at_work(&self, query: ChildrenQuery) -> ChildrenAtWork {
        let profile = self.instance.profile.clone();
        let read = move || at_work::children_at_work(&profile, &query);
        // Records that cannot be read prove nothing.
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    }

    async fn has_pending_reply(&self, native: &str) -> bool {
        let profile = self.instance.profile.clone();
        let native = native.to_owned();
        let read = move || at_work::pending_reply(&profile, &native);
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    }

    async fn outliving_subagents(&self, native: &str) -> Vec<Outliving> {
        let profile = self.instance.profile.clone();
        let native = native.to_owned();
        let read = move || at_work::detached_children(&profile, &native);
        // Upstream takes a failed read for no child, so does this.
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    }

    fn steers_with_prompt(&self, initialized: &Value) -> bool {
        version::is_at_least(version::of_agent(initialized), version::PROMPT_STEERING)
    }

    fn steer_boundary(&self) -> Option<Box<dyn SteerBoundary>> {
        Some(Box::new(ReplyBoundary::default()))
    }

    fn compacts_by_command(&self) -> bool {
        true
    }

    fn restarts_after_interrupt(&self) -> bool {
        true
    }

    /// `applyAntigravityAcpModelSelection`
    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        let model = selection.model.as_str();
        if model == DEFAULT_MODEL {
            return Ok(());
        }
        let options = runtime.config_options();
        let option = options.iter().find(|option| option["id"] == "model");
        if option.is_some_and(|option| offers(option, model)) {
            return runtime.set_config_option("model", &json!(model)).await;
        }
        let listed = option.map(choices).unwrap_or_default();
        let listed: Vec<&str> = listed
            .iter()
            .filter_map(|it| it["value"].as_str())
            .collect();
        if family(&listed, model).is_some() {
            let params =
                json!({"sessionId": runtime.session(), "configId": "model", "value": model});
            return runtime
                .request("session/set_config_option", params)
                .await
                .map(|_| ());
        }
        let text = format!(
            "Antigravity model '{model}' is unavailable for this Google account. Select an available model."
        );
        Err(AcpError::request(INVALID_PARAMS, text))
    }

    /// `agy` refuses its modes `yolo` and `auto_edit`. It stays in the one
    /// where it asks, and gets its answers from the thread's settings.
    fn mode_for_policy(&self, policy: &RuntimePolicy, offered: &[String]) -> Option<&'static str> {
        let auto =
            policy.runtime_mode == RuntimeMode::Auto && offered.iter().any(|it| it == "auto");
        Some(if auto { "auto" } else { "default" })
    }

    /// `antigravityPermissionDisposition`
    fn permission(&self, policy: &Policy, request: &Object) -> Disposition {
        let general = policy.permission(request);
        let auto = policy.runtime_mode == "auto";
        let by_default = policy
            .approval_policy
            .as_ref()
            .is_none_or(|it| it == "never");
        if general == Disposition::Deny {
            general
        } else if (auto || policy.runtime_mode == "auto-accept-edits")
            && by_default
            && self
                .trusted_server()
                .is_some_and(|own| is_own_request(request, own))
        {
            Disposition::Allow
        } else if auto {
            // What its own review passes on is for the user.
            Disposition::Ask
        } else {
            general
        }
    }

    fn card(&self, request: &Object, _detail: Option<&str>, tracked: Option<&ToolCall>) -> Card {
        normalize::card(request, &permission::parse(request).kind, tracked)
    }

    fn card_options(&self, request: &Object) -> Option<Vec<Value>> {
        Some(questions::card_options(request))
    }

    fn question(&self, request: &Object) -> Option<Form> {
        questions::permission_question(request)
    }

    fn elicitation(&self, params: &Object) -> Option<Form> {
        questions::form(params)
    }

    fn read_file(&self, params: &Object, policy: &Policy) -> Option<Result<Value, AcpError>> {
        let roots = policy
            .cwd
            .iter()
            .chain(&policy.extra_roots)
            .map(PathBuf::from);
        let roots: Vec<PathBuf> = roots.chain([self.attachments_dir.clone()]).collect();
        Some(files::read(params, policy.cwd.as_deref(), &roots))
    }

    async fn loaded_mcp_servers(&self) -> BTreeSet<String> {
        let profile = self.instance.profile.clone();
        let names = tokio::task::spawn_blocking(move || profile_mcp::names(&profile))
            .await
            .unwrap_or_default();
        let mut theirs = self.theirs.lock().unwrap_or_else(PoisonError::into_inner);
        theirs.extend(names.iter().cloned());
        names
    }

    fn own_mcp_server(&self) -> &'static str {
        self.trusted_server().unwrap_or(MCP_SERVER)
    }

    fn tool_exposure(&self) -> Option<&'static str> {
        Some("deferred-proxy")
    }

    fn session_carries_linking(&self, initialized: &Value) -> bool {
        appends(initialized)
    }

    fn rewrite(&self) -> Option<Box<dyn Rewrite>> {
        Some(Box::new(Reports::new(Arc::clone(&self.catalog))))
    }

    fn normalize_call(&self, call: ToolCall) -> ToolCall {
        normalize::call(call)
    }

    fn failure_code(&self, error: &AcpError) -> Option<(&'static str, bool)> {
        storage::storage_full(error).then_some((storage::CODE, false))
    }

    fn inactivity_timeout(&self) -> Option<Duration> {
        // Antigravity can leave a prompt open without updates.
        Some(Duration::from_secs(15 * 60))
    }

    fn reply_verify_grace(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    async fn watch_prompt(
        &self,
        native: &str,
        turn: Option<&dyn OutcomeCheck>,
    ) -> Option<Arc<dyn OutcomeCheck>> {
        let profile = self.instance.profile.clone();
        let native = native.to_owned();
        let turn = turn.and_then(|turn| turn.as_any().downcast_ref::<Watch>());
        let turn = turn.map(|turn| Arc::clone(&turn.log));
        let read = move || outcome::watch(&profile, &native, turn.as_deref());
        let log = tokio::task::spawn_blocking(read).await.ok()?;
        Some(Arc::new(Watch { log: Arc::new(log) }))
    }

    async fn background_activity(&self, native: &str, since: i64) -> Option<BackgroundActivity> {
        let profile = self.instance.profile.clone();
        let native = native.to_owned();
        let read = move || beside::background_activity(&profile, &native, since);
        // A failed read reports none, so a silent prompt is still given up.
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    }

    async fn executed_model(&self, native: &str) -> Option<String> {
        let profile = self.instance.profile.clone();
        let native = native.to_owned();
        let read = move || beside::executed_model(&profile, &native);
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    }

    fn awaits_background_tasks(&self) -> bool {
        true
    }

    fn follows_subagents(&self) -> bool {
        true
    }

    async fn subagent_transcript(&self, query: TranscriptQuery) -> SubagentTranscript {
        let profile = self.instance.profile.clone();
        let models = self.catalog.known().models;
        let read = move || {
            let mut found = transcript::subagent_transcript(&profile, &query);
            let model = found.model.as_deref();
            found.model_selection =
                model.and_then(|model| child_selection(&query.instance, &models, model));
            found
        };
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    }

    fn subagent(&self, call: &ToolCall) -> Option<SubagentReport> {
        subagents::report(call)
    }

    fn reply_ends_with_usage(&self) -> bool {
        true
    }

    fn prompt_with_files(
        &self,
        text: &str,
        files: &[(ChatAttachment, PathBuf)],
        initialized: &Value,
    ) -> Option<Result<Vec<Value>, AcpError>> {
        let offers = &initialized["agentCapabilities"]["promptCapabilities"];
        (!files.is_empty()).then(|| prompt::build(text, files, offers))
    }

    fn failure(&self, error: &AcpError) -> Option<String> {
        if self.requires_sign_in(error) {
            self.catalog.lost_login();
            return Some(SIGN_IN.to_owned());
        }
        if storage::storage_full(error) {
            return Some(storage::MESSAGE.to_owned());
        }
        match error {
            AcpError::Spawn { detail, .. } => Some(detail.clone()),
            AcpError::LineTooLong => {
                Some("Antigravity sent a protocol line that is too large.".to_owned())
            }
            _ => None,
        }
    }

    fn requires_sign_in(&self, error: &AcpError) -> bool {
        needs_sign_in(error)
    }

    fn gemini_usage(&self) -> bool {
        true
    }
}

/// Where the catalogue of an instance is kept.
pub fn catalog_file(profile: &Path) -> PathBuf {
    profile.join("talia-catalog.json")
}

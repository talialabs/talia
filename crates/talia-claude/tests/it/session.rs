//! A session of the driver over a scripted CLI.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_agent_scope::AgentScopes;
use talia_claude::settings::Places;
use talia_claude::{ClaudeFactory, ClaudeModels, Host, Spawners};
use talia_claude_cli::fake::{Script, ScriptedSpawner, Step};
use talia_claude_cli::transport::Connection;
use talia_claude_cli::{Command, Error, SequentialIds, Spawner, StderrHandler};
use talia_kernel::{
    DriverFactory, ImportedWork, ProviderSnapshots, Reads, Sessions, SettingsReader,
};
use talia_model::*;
use talia_prims::{ManualClock, SeededRandom, Uuids};
use talia_provider::*;

use crate::encode;

pub fn read<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

/// The gate that opens when a question is shown.
pub const SHOWN: &str = "shown";
/// Opened when a turn has ended.
pub const ENDED: &str = "ended";

/// Gives each process its script once its session id is known, which every line
/// of it carries.
#[derive(Clone, Default)]
pub struct Scripts {
    pub played: ScriptedSpawner,
    waiting: Arc<Mutex<std::collections::VecDeque<Script>>>,
}

impl Scripts {
    pub fn push(&self, script: Script) {
        self.waiting.lock().unwrap().push_back(script);
    }
}

pub fn session_id(command: &Command) -> String {
    let after = |flag| command.args.iter().find_map(|arg| arg.strip_prefix(flag));
    // A copy of a resumed session has an id of its own.
    let id = after("--session-id=").or_else(|| after("--resume="));
    id.unwrap().to_owned()
}

impl Spawner for Scripts {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let mut script = self.waiting.lock().unwrap().pop_front().unwrap();
        let session = session_id(command);
        // What commands print is there from the start.
        let cwd = command.cwd.as_ref().map(|cwd| cwd.display().to_string());
        let root = talia_claude::tail::root(&command.env, cwd.as_deref(), false);
        let home = command.env.get(std::ffi::OsStr::new("HOME"));
        script.steps.retain(|step| {
            let Step::Send(line) = step else { return true };
            // `/compact` writes the summary to the transcript of the copy.
            if let Some(rows) = line["rows"].as_array() {
                let home = Path::new(home.unwrap());
                add_rows(home, cwd.as_deref().unwrap(), &session, rows);
                return false;
            }
            let Some(output) = line["output"].as_str() else {
                return true;
            };
            let folder = root.join("-work").join(&session).join("tasks");
            std::fs::create_dir_all(&folder).unwrap();
            let name = format!("{}.output", line["task"].as_str().unwrap());
            std::fs::write(folder.join(name), output).unwrap();
            false
        });
        for step in &mut script.steps {
            if let Step::Send(line) = step
                && !line["type"].as_str().unwrap().starts_with("control_")
                // A line may name another session, as after `/clear`.
                && line.get("session_id").is_none()
            {
                line["session_id"] = json!(session);
            }
        }
        self.played.push(script);
        self.played.spawn(command, stderr)
    }
}

/// Where Claude Code keeps the transcripts of `cwd`.
fn project(home: &Path, cwd: &str) -> PathBuf {
    let name = cwd.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    home.join(".claude/projects").join(name)
}

fn add_rows(home: &Path, cwd: &str, session: &str, rows: &[Value]) {
    use std::io::Write;
    let file = project(home, cwd).join(format!("{session}.jsonl"));
    let mut file = std::fs::File::options().append(true).open(file).unwrap();
    for row in rows {
        let mut row = row.clone();
        row["sessionId"] = json!(session);
        writeln!(file, "{row}").unwrap();
    }
}

/// What a test wants of its session; the defaults are the web app's.
pub struct Setup {
    pub config: Value,
    pub environment: BTreeMap<String, String>,
    pub selection: Value,
    pub policy: Value,
    pub title: String,
    /// The thread's MCP session, as `turns.mjs` writes it.
    pub mcp: Option<Value>,
    pub imported: Option<Arc<dyn ImportedWork>>,
    /// The server's `promptSuggestionsEnabled`.
    pub suggestions: bool,
    /// The server's `backgroundCompactionEnabled`.
    pub background_compaction: bool,
    /// The server's models; `None` for those of the build.
    pub models: Option<Arc<ClaudeModels>>,
    pub scopes: AgentScopes,
    /// What the server stores, for what the session looks up there.
    pub reads: Option<Arc<dyn Reads>>,
    /// Who says when a CLI may start.
    pub sessions: Option<Arc<dyn Sessions>>,
    /// The provider list.
    pub snapshots: Option<Arc<dyn ProviderSnapshots>>,
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        self.0.clone()
    }
}

fn settings(suggestions: bool, background_compaction: bool) -> Arc<dyn SettingsReader> {
    let value = json!({
        "promptSuggestionsEnabled": suggestions,
        "backgroundCompactionEnabled": background_compaction,
    });
    Arc::new(Settings(Arc::new(serde_json::from_value(value).unwrap())))
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            config: json!({}),
            environment: BTreeMap::new(),
            selection: json!({"model": "claude-sonnet-4-6"}),
            policy: json!({"runtimeMode": "full-access", "interactionMode": "default"}),
            title: "A thread".to_owned(),
            mcp: None,
            imported: None,
            suggestions: false,
            background_compaction: false,
            models: None,
            scopes: AgentScopes::default(),
            reads: None,
            sessions: None,
            snapshots: None,
        }
    }
}

fn mcp_session(config: &Value) -> McpSession {
    let text = |key: &str| config[key].as_str().unwrap().to_owned();
    let tools = &config["tools"];
    let names = |key: &str| tools.get(key).map_or(Vec::new(), |it| read(it.clone()));
    McpSession {
        thread_id: read(json!("thread-1")),
        instance_id: read(json!("claudeAgent")),
        credential_id: text("providerSessionId"),
        endpoint: text("endpoint"),
        authorization: Secret::new(text("authorizationHeader")),
        capabilities: config["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| match name.as_str().unwrap() {
                "preview" => McpCapability::Preview,
                "device" => McpCapability::Device,
                "background-wait" => McpCapability::BackgroundWait,
                other => panic!("{other}"),
            })
            .collect(),
        subagent: false,
        project: None,
        // As a server says without the `home_widgets` flag, which the recordings are of.
        missing_tools: ["t3_widget_set"].into(),
        tools: McpTools {
            servers: tools["servers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|server| McpServer {
                    name: read(server["name"].clone()),
                    transport: read(server["transport"].clone()),
                })
                .collect(),
            disabled_skills: names("disabledSkills"),
            disabled_agent_servers: names("disabledAgentMcpServers"),
        },
    }
}

pub struct Session {
    pub dir: PathBuf,
    pub clock: ManualClock,
    pub scripts: Scripts,
    pub runtime: Arc<dyn SessionRuntime>,
    pub thread: ProviderThread,
    pub events: Vec<Value>,
    pub mcp: Arc<McpSessions>,
    pub adapter: Arc<dyn ProviderAdapter>,
    incoming: ReportedEvents,
    setup: Setup,
    turns: i64,
    steers: i64,
    /// Events of the sessions before a restart.
    before: Vec<Value>,
    offers: Option<tokio::sync::mpsc::UnboundedReceiver<ContinuationRequest>>,
}

pub fn selection(part: &Value) -> ModelSelection {
    let mut whole = part.clone();
    whole["instanceId"] = json!("claudeAgent");
    read(whole)
}

fn policy(dir: &Path, base: &Value, part: &Value) -> RuntimePolicy {
    let field = |key: &str| part.get(key).unwrap_or(&base[key]).clone();
    let workspace = field("workspace");
    RuntimePolicy {
        runtime_mode: read(field("runtimeMode")),
        interaction_mode: read(field("interactionMode")),
        // `cwd` names another folder than `work`, or none.
        cwd: match part.get("cwd").or_else(|| base.get("cwd")) {
            Some(Value::Null) => None,
            named => Some(dir.join(named.and_then(Value::as_str).unwrap_or("work"))),
        }
        .map(|cwd| cwd.display().to_string()),
        approval_policy: Some(field("approvalPolicy")).filter(|it| !it.is_null()),
        sandbox_policy: Some(field("sandboxPolicy")).filter(|it| !it.is_null()),
        max_runtime_mode: None,
        workspace: workspace.as_object().map(|workspace| Workspace {
            folders: workspace["folders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|folder| WorkspaceFolder {
                    name: read(folder["name"].clone()),
                    path: read(folder["path"].clone()),
                    is_git_repository: folder["isGitRepository"] == true,
                })
                .collect(),
            extra_roots: read(workspace["extraRoots"].clone()),
            nested_roots: Vec::new(),
        }),
        environment: BTreeMap::new(),
    }
}

/// Fails instead of hanging when an answer never comes.
pub async fn soon<T>(what: &str, future: impl Future<Output = T>) -> T {
    match tokio::time::timeout(Duration::from_secs(20), future).await {
        Ok(value) => value,
        Err(_) => panic!("{what} did not happen"),
    }
}

impl Session {
    pub async fn open(dir: &Path, setup: Setup, scripts: Scripts) -> Self {
        Self::with(dir, setup, scripts, None).await
    }

    /// With `spawners` in place of the scripts.
    pub async fn with(
        dir: &Path,
        setup: Setup,
        scripts: Scripts,
        spawners: Option<Spawners>,
    ) -> Self {
        for name in ["home", "work", "attachments"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        let clock = ManualClock::at(1_790_000_000_000);
        let random = Arc::new(SeededRandom::from_text("claude session"));
        let mcp = Arc::new(McpSessions::default());
        let continuations = Arc::new(Continuations::default());
        let requests = continuations.requests().unwrap();
        let mut process_env = talia_claude_cli::Env::new();
        process_env.insert("HOME".into(), dir.join("home").into());
        for (name, value) in &setup.environment {
            process_env.insert(name.into(), value.into());
        }
        let host = Host {
            env: talia_kernel::Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(Uuids::new(random.clone(), Arc::new(clock.clone()))),
            },
            random,
            ids: Arc::new(SequentialIds::default()),
            process_env,
            places: Places {
                home: dir.join("home"),
                managed: dir.join("managed"),
            },
            attachments_dir: dir.join("attachments"),
            mcp: Arc::clone(&mcp),
            continuations,
            imported: setup.imported.clone(),
            rate_limits: None,
            snapshots: setup.snapshots.clone(),
            settings: Some(settings(setup.suggestions, setup.background_compaction)),
            scopes: setup.scopes.clone(),
            reads: setup.reads.clone(),
            sessions: setup.sessions.clone(),
            models: (setup.models.clone()).unwrap_or_else(|| Arc::new(ClaudeModels::bundled())),
            spawners: spawners.unwrap_or_else(|| {
                let scripts = scripts.clone();
                Arc::new(move |_| Arc::new(scripts.clone()))
            }),
        };
        if let Some(session) = &setup.mcp {
            mcp.set(mcp_session(session));
        }
        let mut config = setup.config.clone();
        if config.get("binaryPath").is_none() {
            config["binaryPath"] = json!("/bin/claude");
        }
        let adapter = ClaudeFactory::new(host)
            .adapter(&read(json!("claudeAgent")), &json!({"config": config}))
            .unwrap();
        let mut session = Self::on(dir, setup, scripts, clock, adapter, mcp, None)
            .await
            .unwrap();
        session.offers = Some(requests);
        session
    }

    /// The next request for a turn that takes what Claude says by itself.
    pub async fn request(&mut self) -> ContinuationRequest {
        let offers = self.offers.as_mut().unwrap();
        soon("a request", offers.recv()).await.unwrap()
    }

    pub async fn offer(&mut self) -> Value {
        let request = self.request().await;
        assert_eq!(request.thread_id.as_str(), "thread-1");
        assert_eq!(request.provider_thread_id, self.thread.id);
        json!({"detail": request.detail, "notification": request.notification})
    }

    /// Waits until the CLI has the answer to a question of its own.
    pub async fn answered(&self) {
        let played = &self.scripts.played;
        soon("the answer to the question", async {
            let answer = |line: &String| line.contains(r#""type":"control_response""#);
            while !played.lines().iter().any(answer) {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    pub fn set_mcp(&self, session: &Value) {
        self.mcp.set(mcp_session(session));
    }

    pub fn native_thread(&self) -> String {
        let native = self.thread.native_thread_ref.as_ref().unwrap();
        native.native_id.as_ref().unwrap().as_str().to_owned()
    }

    /// Opens the thread again, as after a restart of the server, with the
    /// transcript Claude Code left, if any.
    pub async fn restart(mut self, transcript: Option<&[Value]>) -> Result<Self, AdapterError> {
        self.runtime.close().await;
        self.rest().await;
        if let Some(rows) = transcript {
            self.write_transcript(rows);
        }
        let (scripts, thread) = (self.scripts, Some(self.thread));
        let mut next = Self::on(
            &self.dir,
            self.setup,
            scripts,
            self.clock,
            self.adapter,
            self.mcp,
            thread,
        )
        .await?;
        next.offers = self.offers;
        next.turns = self.turns;
        next.steers = self.steers;
        next.before = self.before;
        next.before.append(&mut self.events);
        Ok(next)
    }

    pub fn transcripts(&self) -> PathBuf {
        let work = self.dir.join("work").display().to_string();
        project(&self.dir.join("home"), &work)
    }

    /// Saves the conversation as Claude Code does.
    pub fn write_transcript(&self, rows: &[Value]) {
        let native = self.native_thread();
        let folder = self.transcripts();
        std::fs::create_dir_all(&folder).unwrap();
        let rows = rows.iter().map(|row| {
            let mut row = row.clone();
            row["sessionId"] = json!(native);
            format!("{row}\n")
        });
        let text = rows.collect::<String>();
        let text = text.replace("<dir>", &self.dir.display().to_string());
        std::fs::write(folder.join(format!("{native}.jsonl")), text).unwrap();
    }

    /// Every event since the thread was first opened.
    pub fn all_events(&self) -> Vec<&Value> {
        self.before.iter().chain(&self.events).collect()
    }

    fn turns(&self) -> Vec<ProviderTurn> {
        let mut latest: indexmap::IndexMap<String, ProviderTurn> = indexmap::IndexMap::new();
        for event in self.before.iter().chain(&self.events) {
            let turn = &event["providerTurn"];
            if let Some(id) = turn["id"].as_str() {
                latest.insert(id.to_owned(), read(turn.clone()));
            }
        }
        latest.into_values().collect()
    }

    /// Copies the conversation for another thread and goes on with the copy.
    pub async fn fork(&mut self, options: &Value) -> Result<(), AdapterError> {
        if let Some(rows) = options["transcript"].as_array() {
            self.write_transcript(rows);
        }
        let mut turns = self.turns();
        for ordinal in options["unnamed"].as_array().into_iter().flatten() {
            let mut turns = turns.iter_mut();
            let turn = turns.find(|turn| json!(turn.ordinal) == *ordinal);
            turn.unwrap().native_turn_ref = None;
        }
        let mut source = json!(self.thread);
        if let Some(head) = options.get("head") {
            source["nativeConversationHeadRef"] =
                json!({ "driver": "claudeAgent", "nativeId": head, "strength": "weak" });
        }
        if let Some(budget) = options.get("budget") {
            source["nativeMetadata"]["claudeAttachmentBudget"] = budget.clone();
        }
        let of = options.get("of").map(|of| {
            let turn = turns.iter().find(|turn| json!(turn.ordinal) == *of);
            turn.map_or_else(|| read(json!("provider-turn:none")), |turn| turn.id.clone())
        });
        let input = ForkThread {
            source: read(source),
            source_turns: if of.is_some() { turns } else { Vec::new() },
            turn: of,
            message: options
                .get("message")
                .map(|part| self.message_of_turn(part)),
            target_thread: read(json!("thread-2")),
            owner_node: None,
            model_selection: None,
            runtime_policy: None,
        };
        self.thread = soon("the copy", self.runtime.fork_thread(input)).await?;
        Ok(())
    }

    /// How many messages the transcript of the thread has.
    pub fn messages_written(&self) -> usize {
        let file = format!("{}.jsonl", self.native_thread());
        let text = std::fs::read_to_string(self.transcripts().join(file)).unwrap();
        let rows = text.lines().map(|row| serde_json::from_str(row).unwrap());
        rows.filter(|row: &Value| row["type"] == "user" || row["type"] == "assistant")
            .count()
    }

    fn message_of_turn(&self, part: &Value) -> Message {
        let mut whole = json!({
            "id": "message-of-turn", "threadId": "thread-1", "runId": null, "nodeId": null,
            "createdBy": "user", "creationSource": "web", "streaming": false,
            "createdAt": self.thread.created_at, "updatedAt": self.thread.created_at,
        });
        for (key, value) in part.as_object().unwrap() {
            whole[key] = value.clone();
        }
        read(whole)
    }

    /// Goes back to the turn `to`, or to the start.
    pub async fn roll_back(&mut self, options: &Value) -> Result<(), AdapterError> {
        if let Some(rows) = options["transcript"].as_array() {
            self.write_transcript(rows);
        }
        let turns = self.turns();
        let to = options["to"].as_u64().unwrap();
        let checkpoint = read(json!(format!("checkpoint-{to}")));
        let target = if to == 0 {
            RollbackTarget::ThreadStart { checkpoint }
        } else {
            let mut turn = turns
                .iter()
                .find(|turn| turn.ordinal == to)
                .unwrap()
                .clone();
            if let Some(thread) = options.get("ofThread") {
                turn.provider_thread_id = read(thread.clone());
            }
            let message = options.get("message");
            let message = message.map(|part| Box::new(self.message_of_turn(part)));
            RollbackTarget::Turn {
                checkpoint,
                run_ordinal: to as i64,
                turn: Box::new(turn),
                message,
            }
        };
        let mut thread = json!(self.thread);
        if let Some(head) = options.get("forkHead") {
            thread["nativeMetadata"]["forkHeadMessageId"] = head.clone();
        }
        let input = RollbackThread {
            provider_thread: read(thread),
            target,
            turns,
        };
        let snapshot = soon("the way back", self.runtime.rollback_thread(input)).await?;
        self.thread = snapshot.provider_thread;
        Ok(())
    }

    async fn on(
        dir: &Path,
        setup: Setup,
        scripts: Scripts,
        clock: ManualClock,
        adapter: Arc<dyn ProviderAdapter>,
        mcp: Arc<McpSessions>,
        resumed: Option<ProviderThread>,
    ) -> Result<Self, AdapterError> {
        let input = OpenSession {
            thread_id: read(json!("thread-1")),
            provider_session_id: read(json!("session-1")),
            model_selection: selection(&setup.selection),
            runtime_policy: policy(dir, &setup.policy, &json!({})),
            allow_prompt_suggestions: false,
            background_compaction: false,
            resume_from: None,
            initial_native_thread_id: None,
            item_identity_v2: false,
        };
        let opened = adapter.open_session(input.clone()).await.unwrap();
        let thread = match resumed {
            None => opened.runtime.ensure_thread(EnsureThread {
                thread_id: input.thread_id,
                title: Some(setup.title.clone()),
                model_selection: input.model_selection,
                runtime_policy: input.runtime_policy,
                provider_session_id: Some(input.provider_session_id),
                existing: None,
                force_new: false,
            }),
            Some(thread) => opened.runtime.resume_thread(ResumeThread {
                provider_thread: thread,
                thread_id: Some(input.thread_id),
                model_selection: Some(input.model_selection),
                runtime_policy: Some(input.runtime_policy),
                imported_native_session: false,
                restart_continuation_run: None,
            }),
        };
        let thread = soon("the thread", thread).await?;
        Ok(Self {
            dir: dir.to_owned(),
            clock,
            scripts,
            runtime: opened.runtime,
            thread,
            events: Vec::new(),
            mcp,
            adapter,
            incoming: opened.events,
            setup,
            turns: 0,
            steers: 0,
            before: Vec::new(),
            offers: None,
        })
    }

    /// The next turn: `text` and the parts that differ from the setup.
    pub fn turn(&mut self, options: &Value) -> StartTurn {
        self.turns += 1;
        let ordinal = self.turns;
        let wakes = options["wakes"] == true;
        let part = |key: &str| options.get(key).cloned().unwrap_or(Value::Null);
        let selection = match options.get("selection") {
            Some(other) => selection(other),
            None => selection(&self.setup.selection),
        };
        let policy = policy(&self.dir, &self.setup.policy, &part("policy"));
        let app_thread: Thread = read(json!({
            "id": "thread-1", "createdBy": "user", "creationSource": "web",
            "projectId": "project-1", "title": self.setup.title,
            "providerInstanceId": "claudeAgent", "modelSelection": selection,
            "runtimeMode": policy.runtime_mode, "interactionMode": policy.interaction_mode,
            "branch": null, "worktreePath": policy.cwd,
            "activeProviderThreadId": self.thread.id,
            "lineage": {
                "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread-1",
            },
            "forkedFrom": null, "createdAt": self.thread.created_at,
            "updatedAt": self.thread.created_at, "archivedAt": null, "settledOverride": null,
            "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
        }));
        let id = |kind: &str| json!(format!("{kind}-{ordinal}"));
        StartTurn {
            thread_id: app_thread.id.clone(),
            app_thread,
            run_id: read(id("run")),
            run_ordinal: ordinal,
            native_thread_has_turns: options["nativeThreadHasTurns"].as_bool(),
            provider_turn_ordinal: ordinal,
            restart_continuation_of: None,
            resume: options["resume"] == true,
            attempt_id: read(id("attempt")),
            root_node_id: read(id("node")),
            provider_thread: self.thread.clone(),
            message: TurnMessage {
                message_id: read(id("message")),
                text: read(options["text"].clone()),
                attachments: options
                    .get("attachments")
                    .map_or(Vec::new(), |it| read(it.clone())),
                created_by: match options["createdBy"].as_str() {
                    Some(who) => who.into(),
                    None if wakes => "agent".into(),
                    None => "user".into(),
                },
                creation_source: match options["creationSource"].as_str() {
                    Some(source) => source.into(),
                    None if wakes => "provider".into(),
                    None => "web".into(),
                },
                scheduled_task_id: None,
                sender_thread_id: None,
                carried_steers: Vec::new(),
            },
            inline_context_length: { options["inlineContextLength"].as_u64() }
                .map(|length| usize::try_from(length).unwrap()),
            model_selection: selection,
            runtime_policy: policy,
            app_context: options["appContext"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|note| AppContext {
                    key: read(note["key"].clone()),
                    text: read(note["text"].clone()),
                    updated_at: None,
                })
                .collect(),
            agent_feedback: options["agentFeedback"].as_str().map(str::to_owned),
        }
    }

    pub async fn start(&mut self, options: &Value) {
        self.try_start(options).await.unwrap();
    }

    pub async fn try_start(&mut self, options: &Value) -> Result<(), AdapterError> {
        let turn = self.turn(options);
        match options["compact"] == true {
            true => soon("the compaction", self.runtime.compact_thread(turn)).await,
            false => soon("the start of a turn", self.runtime.start_turn(turn)).await,
        }
    }

    /// The last turn that an event was about.
    fn last_turn(&self) -> ProviderTurnId {
        let turns = self.events.iter().rev();
        let id = turns
            .map(|event| &event["providerTurn"]["id"])
            .find(|id| id.is_string());
        read(id.unwrap().clone())
    }

    pub async fn steer(&mut self, options: &Value) -> Result<(), AdapterError> {
        self.steers += 1;
        let ordinal = self.turns;
        let id = self.last_turn();
        // The parts that a turn has too.
        let like = self.turn(options);
        self.turns = ordinal;
        let input = SteerTurn {
            thread_id: like.thread_id,
            run_id: read(json!(format!("run-{ordinal}"))),
            provider_thread: self.thread.clone(),
            provider_turn_id: id,
            message: TurnMessage {
                message_id: read(json!(format!("steer-{}", self.steers))),
                ..like.message
            },
            model_selection: options.get("selection").map(selection),
            app_context: like.app_context,
            requeued_if_unread: options["requeuedIfUnread"] == true,
        };
        soon("the steer", self.runtime.steer_turn(input)).await
    }

    /// Interrupts [`Self::last_turn`].
    pub async fn interrupt(&mut self, restart: bool) -> Result<(), AdapterError> {
        let input = InterruptTurn {
            provider_thread: self.thread.clone(),
            provider_turn_id: self.last_turn(),
            request_runtime_restart: restart,
        };
        soon("the interrupt", self.runtime.interrupt_turn(input)).await
    }

    /// Answers the last question.
    pub async fn respond(&mut self, answer: &Value) -> Result<(), AdapterError> {
        let mut requests = self.events.iter().rev();
        let id = requests
            .find_map(|event| event["runtimeRequest"]["id"].as_str())
            .unwrap();
        let part = |key: &str| answer.get(key).cloned();
        let input = RequestResponse {
            request_id: read(json!(id)),
            decision: part("decision").map(read),
            feedback: part("feedback").map(read),
            answers: part("answers"),
        };
        soon("the answer", self.runtime.respond_to_request(input)).await
    }

    /// Reads events until `wanted` is one of them, and returns it.
    pub async fn until(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let event = self.next().await;
            if wanted(&event) {
                return event;
            }
        }
    }

    async fn next(&mut self) -> Value {
        let event = self.incoming.recv();
        let Ok(event) = tokio::time::timeout(Duration::from_secs(20), event).await else {
            panic!("no event comes after {:#?}", summaries(&self.events));
        };
        let event = event.expect("the stream goes on").unwrap();
        if let AdapterEvent::ThreadUpdated { thread, .. } = &event {
            self.thread = (**thread).clone();
        }
        let event = encode::event(&event);
        if event["type"] == "turn.terminal" {
            self.scripts.played.gates.open(ENDED);
        }
        if summary(&event) == "runtime_request.updated pending" {
            self.scripts.played.gates.open(SHOWN);
        }
        self.events.push(event.clone());
        event
    }

    /// Reads on until there are `count` events after the first `from`, or
    /// enough time has passed for the test to say what is missing.
    pub async fn settle(&mut self, from: usize, count: usize) {
        let all = async {
            while summaries(&self.events[from..]).len() < count {
                self.next().await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), all).await;
    }

    pub async fn terminal(&mut self) -> Value {
        self.until(|event| event["type"] == "turn.terminal").await
    }

    /// What is left in the stream of a closed session.
    pub async fn rest(&mut self) {
        while let Some(event) = soon("the end of the events", self.incoming.recv()).await {
            self.events.push(encode::event(&event.unwrap()));
        }
    }
}

/// An event in few words, as `turns.mjs` writes it.
pub fn summary(event: &Value) -> String {
    let fields = event.as_object().unwrap();
    // The records have a status of their own; upstream has them last.
    let part = fields.values().find(|value| value["status"].is_string());
    let part = part.unwrap_or(&Value::Null);
    let own = event["type"] == "turn.terminal" || event["type"] == "steer.updated";
    let status = if own {
        &event["status"]
    } else {
        &part["status"]
    };
    let words = [
        &event["type"],
        &part["type"],
        &event["messageId"],
        status,
        &event["providerSession"]["startupPhase"],
    ];
    let mut words: Vec<&str> = words.into_iter().filter_map(Value::as_str).collect();
    let failure = &event["failure"];
    let failure = failure.is_object().then(|| {
        let [class, message] = ["class", "message"].map(|key| failure[key].as_str().unwrap());
        format!("({class}) {message}")
    });
    words.extend(failure.as_deref());
    if event["atPromptStart"] == true {
        words.push("at the start of an answer");
    }
    words.extend(event["chunk"].as_str());
    if event["type"] == "prompt_suggestion.updated" {
        words.extend(event["text"].as_str());
    }
    if own && event["promptDropped"] == true {
        words.push("prompt dropped");
    }
    words.join(" ")
}

pub fn summaries(events: &[Value]) -> Vec<String> {
    let all: Vec<String> = events.iter().map(summary).collect();
    let replaced = |at: usize| {
        let next = all.get(at + 1);
        all[at].ends_with(" launch") && next.is_some_and(|next| next.ends_with(" resume"))
    };
    (0..all.len())
        .filter(|at| !replaced(*at))
        .map(|at| all[at].clone())
        .collect()
}

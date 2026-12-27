//! The thread tools over the threads upstream was recorded on
//! (`tests/upstream/TaliaMcpThreads.test.ts`), with the real log and engine.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use futures_util::stream::BoxStream;
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::{ClientSession, Feature, Need, Registry, RpcError};
use talia_auth::{Connection, LinkSessions, SessionCheck, TicketUse};
use talia_cmd_delegation::CmdDelegation;
use talia_contracts::OrchestrationProjectShell;
use talia_fold::Fold;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    AgentCaller, AgentLaunch, AgentLaunchError, AgentToolFailure, AppImport, AppImportLook,
    AppImported, AttachmentTexts, Cause, Dispatcher, Env, EventSink, IssueActions, LinkedCall,
    LinkedEnvironment, LinkedEnvironments, PolicyResolver, PrivateNames, ProviderSnapshot,
    ProviderSnapshots, ScheduledTaskRan, ScheduledTaskTools, ScratchFolders, ServerLaunch,
    ServerLaunches, SignalDelivery, ThreadImport, ThreadMoves, WorkflowFilter, WorkflowRefusal,
    WorkflowRuns, WorktreeRestore, Write, cause,
};
use talia_log::LogFeature;
use talia_model::{
    ChatAttachment, Event, ModelSelection, ProjectId, ProviderInstanceId, Thread, ThreadId,
};
use talia_provider::RuntimePolicy;
use talia_reads::ReadsFeature;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::{Options, StateDir, Store};

use crate::linked::Links;
use crate::support::{World, fixture, told};

/// Where the made-up projects are.
struct Projects(String);

#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        let project = |id: &str| {
            let at = "2026-01-01T00:00:00.000Z";
            serde_json::from_value(json!({
                "id": id, "title": id, "workspaceRoot": self.0, "repositoryIdentity": null,
                "defaultModelSelection": null, "scripts": [], "createdAt": at, "updatedAt": at,
            }))
            .expect("a project")
        };
        Ok(["project:one", "project:two", "project:scratch"]
            .map(project)
            .to_vec())
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::empty())
    }
}

/// The No project project, noted among the launches as upstream's recorder
/// notes it.
struct Scratch(Arc<Launches>);

#[async_trait]
impl ScratchFolders for Scratch {
    async fn is_scratch_project(&self, project_id: &ProjectId) -> bool {
        project_id.as_str() == "project:scratch"
    }

    async fn ensure_scratch(&self) -> Result<ProjectId, Cause> {
        self.0.0.lock().unwrap().push(json!(["scratch"]));
        Ok(ProjectId::new("project:scratch").unwrap())
    }

    async fn folder_for_thread(
        &self,
        _: &ProjectId,
        _: &ThreadId,
        _: &str,
    ) -> Result<Option<String>, Cause> {
        unreachable!("the launch is faked")
    }
}

/// A thread's folder, which queueing a message asks for.
struct Folders;

#[async_trait]
impl PolicyResolver for Folders {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        _include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: Some("/work".to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

/// What the recorded provider list says.
struct Providers(Vec<ProviderSnapshot>);

#[async_trait]
impl ProviderSnapshots for Providers {
    fn current(&self) -> Vec<ProviderSnapshot> {
        self.0.clone()
    }

    async fn refresh(&self, _instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        self.0.clone()
    }
}

/// Keeps what a launch was asked for, as upstream's recorder does, and answers
/// as its launch service did.
#[derive(Default)]
struct Launches(Mutex<Vec<Value>>);

#[async_trait]
impl ServerLaunches for Launches {
    async fn launch_for_server(&self, _launch: ServerLaunch) -> Result<ThreadId, String> {
        Err("no server launches".to_owned())
    }

    async fn launch_for_agent(&self, launch: AgentLaunch) -> Result<Value, AgentLaunchError> {
        let generated = launch.input.generate_title.flatten() == Some(true);
        let mut input = json!(launch.input);
        if let Some(review) = launch.review_pull_request {
            input["reviewPullRequest"] = review;
        }
        // What the launch crate adds for an agent.
        if !generated {
            input["titleRenamed"] = json!(true);
        }
        input["createdBy"] = json!("agent");
        if !input["initialMessage"].is_null() {
            // A caller outside a thread sends as none.
            if let Some(sender) = &launch.sender_thread_id {
                input["initialMessage"]["senderThreadId"] = json!(sender);
            }
            if let Some(schema) = &launch.output_schema {
                input["initialMessage"]["outputSchema"] = schema.clone();
            }
        }
        let message = &input["initialMessage"]["messageId"];
        let runs = match message.is_null() {
            true => json!([]),
            false => {
                json!([{ "id": "run:launched", "userMessageId": message, "status": "preparing" }])
            }
        };
        let result = json!({
            "threadId": input["threadId"],
            "projection": {
                "thread": {
                    "id": input["threadId"],
                    "title": input["title"],
                    "projectId": input["projectId"],
                    "modelSelection": input["modelSelection"],
                },
                "runs": runs,
            },
            "resumed": false,
        });
        self.0.lock().unwrap().push(input);
        Ok(result)
    }

    async fn registered_worktree(&self, _root: &str, path: &str) -> Option<String> {
        (path == "/work").then(|| path.to_owned())
    }

    async fn default_worktree_base(&self, _root: &str) -> Option<String> {
        Some("origin/main".to_owned())
    }
}

/// Answers as the recorder's `Workflows` did, and keeps what it was asked
/// beside the launches, as the recorder does.
struct Workflows {
    held: Value,
    asked: Arc<Launches>,
}

impl Workflows {
    /// None in a recording without workflows.
    fn list(&self, what: &str) -> Vec<Value> {
        self.held[what].as_array().cloned().unwrap_or_default()
    }

    fn ask(&self, what: Value) {
        self.asked.0.lock().unwrap().push(what);
    }
}

#[async_trait]
impl WorkflowRuns for Workflows {
    async fn runs(&self, filter: WorkflowFilter) -> Result<Vec<Value>, WorkflowRefusal> {
        let mut asked = serde_json::Map::new();
        for (key, value) in [
            ("status", json!(filter.status)),
            ("tag", json!(filter.tag)),
            ("subject", json!(filter.subject)),
            ("before", json!(filter.before)),
            ("limit", json!(filter.limit)),
        ] {
            if !value.is_null() {
                asked.insert(key.to_owned(), value);
            }
        }
        self.ask(json!(["list", asked]));
        let limit = filter.limit.map_or(usize::MAX, |limit| limit as usize);
        let runs = self.list("runs").into_iter();
        Ok(runs.take(limit).collect())
    }

    async fn run(&self, run_id: &str) -> Result<Value, WorkflowRefusal> {
        self.ask(json!(["get", run_id]));
        if run_id == "wf:none" {
            let problem = format!("Workflow run {run_id} was not found.");
            return Err(WorkflowRefusal::Refused(problem));
        }
        let mut detail = self.held["detail"].clone();
        detail["run"]["runId"] = json!(run_id);
        detail["run"]["title"] = json!(format!("Nightly {run_id}"));
        Ok(detail)
    }

    async fn questions(&self) -> Result<Vec<Value>, WorkflowRefusal> {
        self.ask(json!(["questions"]));
        Ok(self.list("questions"))
    }

    async fn hooks(&self) -> Result<Vec<Value>, WorkflowRefusal> {
        self.ask(json!(["hooks"]));
        Ok(self.list("hooks"))
    }

    async fn start(&self, name: &str, input: Value, key: &str) -> Result<String, WorkflowRefusal> {
        self.ask(json!(["start", name, input, key]));
        match name {
            "nobody" => Err(WorkflowRefusal::Refused(
                "Nothing is called nobody.".to_owned(),
            )),
            _ => Ok("wf:started".to_owned()),
        }
    }

    async fn resume(&self, run_id: &str) -> Result<(), WorkflowRefusal> {
        self.ask(json!(["resume", run_id]));
        Ok(())
    }

    async fn cancel(&self, run_id: &str, reason: Option<String>) -> Result<(), WorkflowRefusal> {
        self.ask(json!(["cancel", run_id, reason]));
        Ok(())
    }

    async fn signal(
        &self,
        address: Value,
        value: Value,
        id: &str,
        answered_by: Option<String>,
    ) -> Result<SignalDelivery, WorkflowRefusal> {
        // An id the server made is not one a recording can hold.
        let made = id.starts_with("v4-");
        let id = if made { "<new>" } else { id };
        self.ask(json!(["signal", address, value, id, answered_by]));
        Ok(if address.get("channel").is_some() {
            SignalDelivery::Buffered
        } else if address["wait"] == "again" {
            SignalDelivery::AlreadyDelivered
        } else {
            SignalDelivery::Delivered
        })
    }

    async fn withdraw(
        &self,
        run_id: &str,
        wait: &str,
        by: &str,
        reason: Option<String>,
    ) -> Result<bool, WorkflowRefusal> {
        self.ask(json!(["withdraw", run_id, wait, by, reason]));
        if run_id == "wf:none" {
            let problem = format!("Workflow run {run_id} was not found.");
            return Err(WorkflowRefusal::Refused(problem));
        }
        Ok(wait != "shut")
    }

    async fn stored(&self, prefix: &str) -> Result<Vec<Value>, WorkflowRefusal> {
        self.ask(json!(["stored", prefix]));
        Ok(vec![json!({ "key": format!("{prefix}a"), "value": 1 })])
    }

    async fn store(&self, key: &str, value: Option<Value>) -> Result<(), WorkflowRefusal> {
        self.ask(json!(["store", key, value]));
        Ok(())
    }
}

/// The id a launch with a request id gets.
fn launch_id(namespace: &str, key: &str) -> String {
    let pair = talia_json::stringify(&json!([namespace, key]));
    let digest = Sha256::digest(pair.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("mcp:launch:{hex}")
}

/// The shell feature serves clients as well; none connects here.
pub(crate) struct NoClients;

#[async_trait]
impl SessionCheck for NoClients {
    async fn authenticate(&self, _: &Parts) -> Result<ClientSession, Response> {
        unreachable!("no client connects here")
    }
    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(StatusCode::FORBIDDEN.into_response())
        }
    }

    async fn authenticate_upgrade(
        &self,
        _: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        unreachable!("no client connects here")
    }
    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        unreachable!("no client connects here")
    }
    async fn connected(&self, _: &ClientSession) -> Connection {
        unreachable!("no client connects here")
    }
}

/// The ids of the files whose text was asked for.
#[derive(Default)]
struct Texts(Mutex<Vec<String>>);

#[async_trait]
impl AttachmentTexts for Texts {
    async fn prepare(&self, attachments: &[ChatAttachment]) {
        let ids = attachments.iter().filter_map(|file| match file {
            ChatAttachment::ChatFileAttachment(file) => Some(file.id.to_string()),
            _ => None,
        });
        self.0.lock().unwrap().extend(ids);
    }
}

struct Stack {
    /// What a recording's workflows hold.
    workflows: Value,
    store: Arc<Store>,
    providers: Arc<Providers>,
    launches: Arc<Launches>,
    links: Arc<Links>,
    workspaces: Arc<Workspaces>,
    texts: Arc<Texts>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
    dispatcher: Mutex<Option<Need<dyn Dispatcher>>>,
    /// The server also signs MCP servers in.
    signing: bool,
    /// The widget features are there, with this list of flags.
    widgets: Option<Option<String>>,
    project_root: String,
    /// A linked environment, when the test has one.
    there: Option<Arc<There>>,
    /// Threads can be moved here.
    imports: bool,
    /// The tools of issues and schedules are there too.
    offers: bool,
    /// The home of another app that can be imported from.
    other_app: Option<PathBuf>,
}

/// An import that only leaves a file behind.
struct OtherApp(PathBuf);

#[async_trait]
impl AppImport for OtherApp {
    fn usual(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
    async fn look(&self, home: &Path, _: &str) -> Result<AppImportLook, Cause> {
        Ok(AppImportLook {
            home: home.to_owned(),
            report: format!("{} has 2 threads.", home.display()),
            question: "Bring 2 threads?".to_owned(),
            refused: None,
            keys: None,
        })
    }
    async fn bring(
        &self,
        home: &Path,
        _: &str,
        _: Option<&[String]>,
    ) -> Result<AppImported, Cause> {
        fs::write(home.join("brought"), "").map_err(cause)?;
        Ok(AppImported {
            report: "2 threads came.".to_owned(),
            is_complete: true,
        })
    }
}

/// What `talia-report-names` lists.
struct Known;

#[async_trait]
impl PrivateNames for Known {
    async fn names(&self) -> Result<Vec<String>, Cause> {
        Ok(["project:one", "project:two", "/work"]
            .map(str::to_owned)
            .to_vec())
    }
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(Arc::new(Projects(self.project_root.clone())));
        if let Some(there) = &self.there {
            app.provides::<dyn LinkedEnvironments>(Arc::clone(there) as _);
        }
        app.provides::<dyn PolicyResolver>(Arc::new(Folders));
        app.provides::<dyn LinkSessions>(self.links.clone());
        if self.imports {
            app.provides::<dyn ThreadMoves>(Arc::new(Moves));
        }
        if self.offers {
            app.provides::<dyn IssueActions>(Arc::new(Unreached));
            app.provides::<dyn ScheduledTaskTools>(Arc::new(Unreached));
        }
        if let Some(home) = &self.other_app {
            app.provides::<dyn AppImport>(Arc::new(OtherApp(home.clone())));
        }
        app.provides::<dyn PrivateNames>(Arc::new(Known));
        app.provides::<dyn ScratchFolders>(Arc::new(Scratch(Arc::clone(&self.launches))));
        app.provides::<dyn WorktreeRestore>(self.workspaces.clone());
        app.provides::<dyn AttachmentTexts>(self.texts.clone());
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        talia_cmd_message::CmdMessage.register(app);
        talia_cmd_thread::CmdThread.register(app);
        // What plans a change of model.
        talia_cmd_fork::CmdFork.register(app);
        app.provides::<dyn ProviderSnapshots>(Arc::clone(&self.providers) as _);
        app.provides::<dyn ServerLaunches>(Arc::clone(&self.launches) as _);
        app.provides::<dyn WorkflowRuns>(Arc::new(Workflows {
            held: self.workflows.clone(),
            asked: Arc::clone(&self.launches),
        }));
        CmdDelegation.register(app);
        talia_cmd_control::CmdControl.register(app);
        // The tool itself is tested as upstream has it: see `listings`.
        talia_feedback::FeedbackFeature { offered: true }.register(app);
        talia_themes::ThemesFeature.register(app);
        talia_search::SearchFeature.register(app);
        // Who reads the members of a thread group.
        app.provides::<dyn SessionCheck>(Arc::new(NoClients));
        talia_shell::ShellFeature.register(app);
        // Who stops a workflow for an agent.
        talia_claude::ClaudeFeature.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
        *self.dispatcher.lock().unwrap() = Some(app.needs());
        if self.signing {
            talia_mcp::McpSignInFeature::default().register(app);
        }
        if let Some(flags) = &self.widgets {
            talia_widgets::WidgetsFeature.register(app);
            talia_mcp::WidgetToolsFeature::new(flags.as_deref()).register(app);
        }
    }
}

/// Upstream's calls made again over the threads it was recorded on.
struct Replay {
    recorded: Value,
    stack: Stack,
    world: World,
    sink: Need<dyn EventSink>,
    _directory: tempfile::TempDir,
}

/// A server that holds the threads of a recording.
pub struct Stage {
    pub recorded: Value,
    pub world: World,
    stack: Stack,
    sink: Need<dyn EventSink>,
    directory: tempfile::TempDir,
}

impl Stage {
    pub fn state_dir(&self) -> &std::path::Path {
        self.directory.path()
    }
}

pub async fn stage(name: &str, settings: Value) -> Stage {
    staged(name, settings, false).await
}

/// [`stage`] on a server that takes the threads another one moves here.
pub async fn importing_stage(name: &str, settings: Value) -> Stage {
    let mut recorded = fixture(name);
    recorded["imports"] = json!(true);
    staged_from(recorded, settings, false, None).await
}

/// [`importing_stage`] on a server that has the issue and schedule tools too.
pub async fn offering_stage(name: &str, settings: Value) -> Stage {
    let mut recorded = fixture(name);
    recorded["imports"] = json!(true);
    recorded["offers"] = json!(true);
    staged_from(recorded, settings, false, None).await
}

/// Services behind tools that are only refused here.
struct Unreached;

#[async_trait]
impl IssueActions for Unreached {
    async fn issues(&self, method: &str, _: Value) -> Result<Value, Value> {
        unreachable!("{method} of a caller who may not")
    }
}

#[async_trait]
impl ScheduledTaskTools for Unreached {
    async fn list_tasks(&self) -> Result<Vec<Value>, String> {
        unreachable!("no task is asked about")
    }
    async fn save_task(&self, _: Value) -> Result<Value, String> {
        unreachable!("no task is saved")
    }
    async fn delete_task(&self, _: &str) -> Result<(), String> {
        unreachable!("no task is deleted")
    }
    async fn run_task_now(&self, _: &str) -> Result<ScheduledTaskRan, String> {
        unreachable!("no task is run")
    }
}

/// Takes every import; nothing else is asked of it.
struct Moves;

#[async_trait]
impl ThreadMoves for Moves {
    async fn propose(
        &self,
        _: &ThreadId,
        _: &ProviderInstanceId,
        _: &Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        unreachable!("nobody proposes a move here")
    }
    async fn import(&self, _: ThreadImport) -> Result<Value, AgentToolFailure> {
        Ok(json!({}))
    }
    async fn prepare_upload(&self, _: &str, _: &Value) -> Result<Value, AgentToolFailure> {
        unreachable!("nothing is uploaded here")
    }
    async fn discard_upload(&self, _: &str, _: &str) -> Result<(), AgentToolFailure> {
        unreachable!("nothing is uploaded here")
    }
}

/// [`stage`] on a server that signs MCP servers in too.
pub async fn signing_stage(name: &str, settings: Value) -> Stage {
    staged(name, settings, true).await
}

impl Stage {
    pub fn dispatcher(&self) -> Arc<dyn Dispatcher> {
        let dispatcher = self.stack.dispatcher.lock().unwrap();
        Arc::clone(dispatcher.as_ref().unwrap().get())
    }

    /// As the engine records it.
    pub async fn record(&self, event: Value) {
        let write = Write {
            events: vec![serde_json::from_value(event).unwrap()],
            ..Write::default()
        };
        self.sink.get().write(write).await.unwrap();
    }

    /// The cards of a thread that ask for a sign-in.
    pub async fn sign_in_cards(&self, thread: &str) -> Vec<Value> {
        let thread = thread.to_owned();
        let read = self.stack.store.read(move |conn| {
            let sql = "SELECT payload_json FROM orchestration_v2_projection_turn_items \
                 WHERE thread_id = ?1 AND payload_json LIKE '%\"mcpSignIn\"%'";
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([thread], |row| row.get::<_, String>(0))?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
        });
        let cards = read.await.unwrap();
        let cards = cards.iter().map(|card| serde_json::from_str(card).unwrap());
        cards.collect()
    }

    /// The stored events of a thread's sign-in cards, how many of them name a
    /// command, and the receipts such a command would have.
    pub async fn sign_in_writes(&self, thread: &str) -> (i64, i64, i64) {
        let thread = thread.to_owned();
        let read = self.stack.store.read(move |conn| {
            let sql = "SELECT count(*), count(command_id), \
                   (SELECT count(*) FROM orchestration_command_receipts \
                    WHERE command_id LIKE 'command:mcp-gateway:%') \
                 FROM orchestration_events \
                 WHERE stream_id = ?1 AND payload_json LIKE '%\"mcpSignIn\"%'";
            let row = conn.query_row(sql, [thread], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            Ok::<_, talia_store::Error>(row)
        });
        read.await.unwrap()
    }
}

/// [`stage`] over a recording the test has changed.
pub async fn stage_of(recorded: Value, settings: Value) -> Stage {
    staged_from(recorded, settings, false, None).await
}

async fn staged(name: &str, settings: Value, signing: bool) -> Stage {
    staged_from(fixture(name), settings, signing, None).await
}

async fn staged_from(
    recorded: Value,
    settings: Value,
    signing: bool,
    there: Option<Arc<There>>,
) -> Stage {
    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    // Files that wait for a send.
    for upload in recorded["uploads"].as_array().into_iter().flatten() {
        let folder = directory.path().join("attachments");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(upload["file"].as_str().unwrap());
        fs::write(file, upload["text"].as_str().unwrap()).unwrap();
    }
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let providers = serde_json::from_value(recorded["providers"].clone()).unwrap();
    let stack = Stack {
        providers: Arc::new(Providers(providers)),
        launches: Arc::default(),
        links: Arc::default(),
        workflows: recorded["workflows"].clone(),
        workspaces: Arc::default(),
        texts: Arc::default(),
        store: Arc::new(store.await.unwrap()),
        sink: Mutex::default(),
        dispatcher: Mutex::default(),
        signing,
        // The recording made with the flag on is the one that says how the flag is read;
        // a test may give it another list.
        widgets: recorded["flags"].is_array().then(|| {
            let other = recorded.get("flagList").map(|list| list.as_str());
            other.unwrap_or(Some("home_widgets")).map(str::to_owned)
        }),
        project_root: recorded["projectRoot"]
            .as_str()
            .unwrap_or("/work")
            .to_owned(),
        there,
        imports: recorded["imports"] == true,
        offers: recorded["offers"] == true,
        other_app: (recorded["otherApp"] == true).then(|| directory.path().to_owned()),
    };
    let world = World::stored(directory.path(), &stack);
    world.set(settings);
    // The instances the recorder had more adapters for than Codex's.
    let adapters = recorded["adapters"].clone();
    let adapters: Option<Vec<String>> = serde_json::from_value(adapters).unwrap();
    world
        .adapters
        .lock()
        .unwrap()
        .extend(adapters.into_iter().flatten());
    let off: Option<Vec<String>> = serde_json::from_value(recorded["off"].clone()).unwrap();
    world.off.lock().unwrap().extend(off.into_iter().flatten());
    // The seeded threads are of the start of 2026; what the calls make is later.
    let february = Duration::from_millis(1_769_904_000_000);
    world.clock.advance(february).await;
    let sink = stack.sink.lock().unwrap().take().unwrap();
    for event in recorded["seed"].as_array().unwrap() {
        let event: Event = serde_json::from_value(event.clone()).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }
    for project in recorded["projects"].as_array().unwrap() {
        let statement = project.as_str().unwrap().to_owned();
        let write = stack.store.write(move |tx| {
            tx.execute_batch(&statement)?;
            Ok::<_, talia_store::Error>(())
        });
        write.await.unwrap();
    }
    Stage {
        recorded,
        world,
        stack,
        sink,
        directory,
    }
}

/// Time passes for a call that waits for a run that goes on.
async fn passing_time<T>(world: &World, asked: impl Future<Output = T>) -> T {
    let done = AtomicBool::new(false);
    let time = async {
        while !done.load(Ordering::SeqCst) {
            if world.clock.sleepers() > 0 {
                world.clock.advance(Duration::from_millis(1)).await;
            }
            tokio::task::yield_now().await;
        }
    };
    let asked = async {
        let answer = asked.await;
        done.store(true, Ordering::SeqCst);
        answer
    };
    tokio::join!(asked, time).0
}

/// The workspaces of the threads. All are there until `gone` is set.
#[derive(Default)]
pub struct Workspaces {
    pub gone: AtomicBool,
    pub asked: AtomicUsize,
}

#[async_trait]
impl WorktreeRestore for Workspaces {
    async fn removed(&self, _thread: &Thread) -> Option<String> {
        None
    }

    async fn restore(&self, _thread: &Thread) -> Result<(), Cause> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        match self.gone.load(Ordering::SeqCst) {
            true => Err(cause(
                "Could not recreate the worktree for branch 'b' at /w.",
            )),
            false => Ok(()),
        }
    }

    async fn set_up(&self, _thread: &Thread) -> Result<bool, Cause> {
        Ok(false)
    }
}

impl Stage {
    pub fn workspaces(&self) -> &Workspaces {
        &self.stack.workspaces
    }

    pub fn links(&self) -> &Links {
        &self.stack.links
    }

    pub async fn passing_time<T>(&self, asked: impl Future<Output = T>) -> T {
        passing_time(&self.world, asked).await
    }
}

async fn replay(name: &str, settings: Value) -> Replay {
    let Stage {
        recorded,
        world,
        stack,
        sink,
        directory,
    } = stage(name, settings).await;
    let caller = recorded["caller"].as_str().unwrap_or("t-running");
    let (session, _lease) = world.sign_in(caller).await;
    let namespace = session.credential_id.clone();

    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        // Threads made one after another are listed in that order.
        world.clock.advance(Duration::from_secs(1)).await;
        let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
        // A recording of a client outside a thread names its token.
        let authorization = match recorded["client"].as_str() {
            Some(client) => format!("Bearer {client}"),
            None => session.authorization.reveal().to_owned(),
        };
        let asked = world.ask_as(&authorization, "tools/call", params);
        let answer = passing_time(&world, asked).await;
        // The caller's part of the ids is its own on each side.
        let key = call["arguments"]["clientRequestId"].as_str();
        let ours = |text: String| {
            let text = match key {
                Some(key) => text.replace(
                    &launch_id(&namespace, key),
                    &launch_id("namespace-talia", key),
                ),
                None => text,
            };
            let text = match recorded["themesDir"].as_str() {
                Some(upstream) => {
                    let themes = directory.path().join("themes");
                    text.replace(themes.to_str().unwrap(), upstream)
                }
                None => text,
            };
            let encoded = talia_prims::js::encode_uri_component(&namespace).unwrap();
            text.replace(&encoded, "namespace-talia")
                .replace(&namespace, "namespace-talia")
        };
        let seen = ours(talia_json::stringify(&said(&answer)));
        let seen: Value = serde_json::from_str(&seen).unwrap();
        let launched: Vec<Value> = stack.launches.0.lock().unwrap().drain(..).collect();
        let launched: Value =
            serde_json::from_str(&ours(talia_json::stringify(&json!(launched)))).unwrap();
        let asked_of_upstream = match &call["launched"] {
            Value::Null => json!([]),
            launched => launched.clone(),
        };
        if launched != asked_of_upstream {
            wrong.push(format!(
                "{} launches:\n  talia    {launched}\n  upstream {asked_of_upstream}",
                call["label"]
            ));
        }
        let mut expected = said(call);
        let client = recorded["client"].as_str();
        if client.is_some_and(|client| client.starts_with("client-")) {
            as_on_the_web(&mut expected);
        }
        if client.is_none() {
            expected = told(&expected);
        }
        let (seen, expected) = (each_side_its_own(seen), each_side_its_own(expected));
        // A digest over the caller's part of the ids, which each side has its own.
        let (seen, expected) = (without_digest(seen), without_digest(expected));
        if seen != expected {
            wrong.push(format!(
                "{}:\n  talia    {seen}\n  upstream {expected}",
                call["label"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Replay {
        recorded,
        stack,
        world,
        sink,
        _directory: directory,
    }
}

#[tokio::test]
async fn groups_and_created_threads_are_upstreams() {
    let _log =
        tracing::subscriber::set_default(tracing_subscriber::fmt().with_test_writer().finish());
    let _log =
        tracing::subscriber::set_default(tracing_subscriber::fmt().with_test_writer().finish());
    let settings = json!({
        "threadGroupsEnabled": true,
        "projectSettingsOverrides": { "project:one": { "newWorktreesStartFromOrigin": false } },
    });
    replay("wire/thread-groups.json", settings).await;
}

/// The log then has the receipt of a call but not that a run began. Upstream
/// sends the prompts again.
#[tokio::test]
async fn threads_asked_for_again_when_their_events_are_pruned_run_once() {
    let settings = json!({ "threadGroupsEnabled": true });
    let stage = stage("wire/thread-groups.json", settings).await;
    let (session, _lease) = stage.world.sign_in("t-running").await;
    let ask = async || {
        let params = json!({ "name": "create_threads", "arguments": {
            "threads": [{ "prompt": "Fix the build." }, { "prompt": "Read the notes." }],
            "clientRequestId": "late",
        } });
        let asked = stage.world.ask(&session, "tools/call", params);
        let answer = stage.passing_time(asked).await;
        let made = answer["result"]["structuredContent"]["threads"].clone();
        let made: Vec<Value> = serde_json::from_value(made).unwrap();
        let run_of = |thread: &Value| (thread["threadId"].clone(), thread["runId"].clone());
        made.iter().map(run_of).collect::<Vec<_>>()
    };
    let count = async |table: &'static str, thread: &'static str, only: &'static str| {
        let read = stage.stack.store.read(move |conn| {
            let sql =
                format!("SELECT count(*) FROM {table} WHERE {thread} LIKE '%:late:%' AND {only}");
            Ok::<_, talia_store::Error>(conn.query_row(&sql, [], |row| row.get::<_, i64>(0))?)
        });
        read.await.unwrap()
    };
    let made = ask().await;
    assert_eq!(made.len(), 2);
    assert!(made.iter().all(|(_, run)| run.is_string()), "{made:?}");

    let env = Env {
        clock: Arc::new(stage.world.clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    };
    let log = talia_log::Log::new((*stage.stack.store).clone(), env);
    log.prune().await.unwrap();
    // The agent works on, or its token would run out.
    for _hour in 0..25 {
        stage.world.clock.advance(Duration::from_secs(3600)).await;
        assert!(stage.world.takes(&session).await);
    }
    log.prune().await.unwrap();
    let begun = "event_type = 'run.created'";
    assert_eq!(count("orchestration_events", "stream_id", begun).await, 0);

    assert_eq!(ask().await, made);
    assert_eq!(
        count("orchestration_v2_projection_runs", "thread_id", "1").await,
        2
    );
    assert_eq!(count("orchestration_events", "stream_id", begun).await, 0);
}

#[tokio::test]
async fn a_new_thread_passes_over_an_account_that_is_used_up() {
    // What a client outside a thread starts in the projects `one`, `two` and
    // `scratch`, while `claudeAgent`, the server's default, has nothing left.
    let cases = [
        // The fallback takes it, but not over a project's own default with
        // room, nor where the project has the fallback's provider off.
        (
            "wire/thread-starts.json",
            ["codex", "claude_work", "claudeAgent"],
        ),
        // Nor when the fallback is used up too. A project's default that is
        // hidden, or on a provider it has off, counts as none.
        ("wire/thread-starts-shut.json", ["claudeAgent"; 3]),
    ];
    for (name, on) in cases {
        let recorded = fixture(name);
        let calls = recorded["calls"].as_array().unwrap().iter();
        let started = calls.map(|call| &call["launched"][0]["modelSelection"]["instanceId"]);
        assert_eq!(started.collect::<Vec<_>>(), on, "{name}");
        replay(name, recorded["settings"].clone()).await;
    }
}

#[tokio::test]
async fn a_wait_on_the_callers_own_task_says_what_upstream_says() {
    replay("wire/thread-waits.json", json!({})).await;
}

#[tokio::test]
async fn what_stands_before_another_provider_is_upstreams() {
    for name in ["narrow", "refusals"] {
        replay(&format!("wire/configure-{name}.json"), json!({})).await;
    }
}

#[tokio::test]
async fn a_thread_that_reviews_a_pull_request_is_started_as_upstream_does() {
    replay("wire/launch-review.json", json!({})).await;
}

#[tokio::test]
async fn the_queue_tool_answers_as_upstreams_does() {
    replay("wire/thread-queue.json", json!({})).await;
}

#[tokio::test]
async fn the_workflow_tool_answers_as_upstreams_does() {
    for name in ["tools", "auto", "read-only", "linked", "linked-narrow"] {
        replay(&format!("wire/workflow-{name}.json"), json!({})).await;
    }
}

#[tokio::test]
async fn results_under_a_schema_are_upstreams() {
    for name in ["tools", "owed", "forgotten", "not-asked"] {
        replay(&format!("wire/output-{name}.json"), json!({})).await;
    }
}

#[tokio::test]
async fn the_agents_other_tools_answer_as_upstreams_do() {
    replay("wire/agent-tools.json", json!({})).await;
}

#[tokio::test]
async fn lists_reads_sends_waits_and_launches_are_upstreams() {
    let Replay {
        recorded,
        stack,
        world,
        sink,
        _directory,
    } = replay("wire/thread-tools.json", json!({})).await;

    // The settle the agent asked for above waits for its turn to end.
    let settled = async || {
        let read = stack.store.read(|conn| {
            let sql = "SELECT json_extract(payload_json, '$.settledOverride') \
                 FROM orchestration_v2_projection_threads WHERE thread_id = 't-running'";
            let found = conn.query_row(sql, [], |row| row.get::<_, Option<String>>(0))?;
            Ok::<_, talia_store::Error>(found)
        });
        read.await.unwrap().as_deref() == Some("settled")
    };
    assert!(!settled().await, "it settled while its turn ran");
    let seeded = recorded["seed"].as_array().unwrap().iter();
    let mut ended = seeded
        .clone()
        .find(|event| event["type"] == "run.created" && event["threadId"] == "t-running")
        .expect("the run")
        .clone();
    ended["id"] = json!("event:the-turn-ends");
    ended["type"] = json!("run.updated");
    ended["payload"]["status"] = json!("completed");
    ended["payload"]["completedAt"] = json!("2026-01-01T01:00:00.000Z");
    let write = Write {
        events: vec![serde_json::from_value(ended).unwrap()],
        ..Write::default()
    };
    sink.get().write(write).await.unwrap();
    let mut looked = 0;
    while !settled().await {
        looked += 1;
        assert!(looked < 1000, "the thread was never settled");
        world.clock.advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
    }
}

/// What the settle an agent asked for makes of its thread, when a wake
/// follows the turn and `written` says whether a person wrote into the wake.
async fn settled_after_a_wake(written: bool) -> Option<String> {
    let stage = stage("wire/thread-tools.json", json!({})).await;
    let clock = &stage.world.clock;
    let (session, _lease) = stage.world.sign_in("t-running").await;
    let before = clock.sleepers();
    let params = json!({ "name": "t3_thread_organize", "arguments": { "action": "settle" } });
    let asked = stage.world.ask(&session, "tools/call", params);
    let answer = stage.passing_time(asked).await;
    let waits = &answer["result"]["structuredContent"]["settlesWhenTurnEnds"];
    assert_eq!(waits, &json!(true), "{answer}");
    clock.advance(Duration::from_secs(1)).await;
    assert!(clock.sleepers() > before, "nothing waits for the turn");

    let at = "2026-01-01T01:00:00.000Z";
    let event = |id: &str, kind: &str, payload: &Value| {
        json!({
            "id": format!("event:{id}"),
            "threadId": "t-running",
            "occurredAt": at,
            "type": kind,
            "payload": payload,
        })
    };
    let seeded = stage.recorded["seed"].as_array().unwrap().iter();
    let mut first = { seeded.clone() }
        .find(|event| event["type"] == "run.created" && event["threadId"] == "t-running")
        .expect("the run")["payload"]
        .clone();
    first["status"] = json!("completed");
    first["completedAt"] = json!(at);
    let mut second = first.clone();
    second["id"] = json!("run:t-running:2");
    second["ordinal"] = json!(2);
    second["userMessageId"] = json!("message:wake");
    second["rootNodeId"] = Value::Null;
    second["activeAttemptId"] = Value::Null;
    let wake = json!({
        "createdBy": "user",
        "creationSource": "web",
        "id": "message:wake",
        "threadId": "t-running",
        "runId": "run:t-running:2",
        "nodeId": null,
        "role": "user",
        "text": "The build is done.",
        "attachments": [],
        "streaming": false,
        "createdAt": at,
        "updatedAt": at,
        "notification": {
            "source": { "kind": "monitor" },
            "outcome": "updated",
            "summary": "The build is done.",
        },
    });
    let mut events = vec![event("wake", "message.updated", &wake)];
    if written {
        let mut message = wake.clone();
        message["id"] = json!("message:written");
        message["text"] = json!("One more thing.");
        message.as_object_mut().unwrap().remove("notification");
        events.push(event("written", "message.updated", &message));
    }
    events.push(event("second", "run.created", &second));
    events.push(event("first-ends", "run.updated", &first));
    let write = Write {
        events: { events.into_iter() }
            .map(|event| serde_json::from_value(event).unwrap())
            .collect(),
        ..Write::default()
    };
    stage.sink.get().write(write).await.unwrap();

    let settled = async || {
        let read = stage.stack.store.read(|conn| {
            let sql = "SELECT json_extract(payload_json, '$.settledOverride') \
                 FROM orchestration_v2_projection_threads WHERE thread_id = 't-running'";
            let found = conn.query_row(sql, [], |row| row.get::<_, Option<String>>(0))?;
            Ok::<_, talia_store::Error>(found)
        });
        read.await.unwrap()
    };
    // The wait is over once its timer is gone. It reads the store on another
    // thread, so each round waits for the store too.
    let mut looked = 0;
    while clock.sleepers() > before {
        looked += 1;
        assert!(looked < 1000, "it still waits for the turn");
        clock.advance(Duration::from_secs(1)).await;
        settled().await;
    }
    settled().await
}

/// Upstream's `settleAfterRun` was run on both and does the same.
#[tokio::test]
async fn a_thread_a_person_wrote_in_after_the_turn_is_not_settled() {
    let alone = settled_after_a_wake(false).await;
    assert_eq!(alone.as_deref(), Some("settled"), "after a wake alone");
    assert_eq!(settled_after_a_wake(true).await, None);
}

#[tokio::test]
async fn a_send_to_a_thread_whose_workspace_cannot_come_back_is_refused() {
    let stage = stage("wire/thread-tools.json", json!({})).await;
    let (session, _lease) = stage.world.sign_in("t-running").await;
    let send = async |message: &str, key: &str| {
        let arguments = json!({ "threadId": "t-idle", "message": message, "clientRequestId": key });
        let params = json!({ "name": "t3_thread_send", "arguments": arguments });
        let asked = stage.world.ask(&session, "tools/call", params);
        stage.passing_time(asked).await["result"].clone()
    };
    let workspaces = stage.workspaces();

    workspaces.gone.store(true, Ordering::SeqCst);
    let refused = send("Go.", "gone").await;
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let said = refused["content"][0]["text"].as_str().unwrap();
    assert!(said.contains("thread_not_sendable"), "{said}");
    assert!(
        said.contains(
            "Couldn't recreate the missing workspace of thread t-idle, so the message was not sent. Could not recreate the worktree for branch"
        ),
        "{said}"
    );

    // Nothing was stored under the refused send: the same key starts the turn.
    workspaces.gone.store(false, Ordering::SeqCst);
    let sent = send("Go.", "gone").await;
    let said = sent["content"][0]["text"].as_str().unwrap();
    assert!(said.contains(r#""delivery":"started""#), "{said}");

    // A replay keeps its answer, and compacting needs no workspace.
    workspaces.gone.store(true, Ordering::SeqCst);
    let again = send("Go.", "gone").await;
    assert_eq!(again["isError"], json!(false), "{again}");
    let asked = workspaces.asked.load(Ordering::SeqCst);
    send("/compact", "compact").await;
    assert_eq!(workspaces.asked.load(Ordering::SeqCst), asked);
}

/// Leaves out what each side makes up: the ids of new groups and the times of
/// what the calls made (the seeded ones are of the first hour of 2026).
/// Upstream's own test makes a client outside without the address its server
/// gives one (`hostedAppUrl`), so its recording has the links of an agent. The
/// server gives such a client web links; `links.rs` compares their form.
fn as_on_the_web(value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    for (key, value) in fields {
        let inner = value.as_str().filter(|_| key == "link");
        let path = inner.and_then(|link| link.split_once("](t3-thread://v2/")?.1.strip_suffix(')'));
        if let Some((environment, thread)) = path.and_then(|path| path.split_once('/')) {
            let thread = talia_prims::js::encode_uri_component(thread).unwrap();
            *value = json!(format!("http://localhost/threads/{environment}/{thread}"));
        } else {
            as_on_the_web(value);
        }
    }
}

fn each_side_its_own(value: Value) -> Value {
    static GROUP: LazyLock<Regex> = LazyLock::new(|| {
        // A UUID, or what the test's source of random ids writes in its place.
        Regex::new(r"^([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|v[47]-\d+)$")
            .unwrap()
    });
    static TIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$").unwrap());
    match value {
        Value::String(text) if GROUP.is_match(&text) => json!("a new id"),
        Value::String(text) if TIME.is_match(&text) && !text.starts_with("2026-01-01T0") => {
            json!("a time")
        }
        Value::Array(mut items) => {
            // Rows written within one millisecond on one side come out in
            // either order; what was recorded apart keeps its order elsewhere.
            if items.iter().all(|item| item.get("updatedAt").is_some()) {
                items.sort_by_key(|item| item["threadId"].to_string());
            }
            items.into_iter().map(each_side_its_own).collect()
        }
        Value::Object(fields) => Value::Object(
            { fields.into_iter() }
                .map(|(key, value)| (key, each_side_its_own(value)))
                .collect(),
        ),
        value => value,
    }
}

/// What the agent reads: the refusal of the call, or the text of its result and
/// whether it failed.
fn said(answer: &Value) -> Value {
    if !answer["error"].is_null() {
        return answer["error"].clone();
    }
    let text = answer["result"]["content"][0]["text"].as_str();
    let mut text: Option<Value> =
        text.map(|text| serde_json::from_str(text).unwrap_or_else(|_| json!(text)));
    // When a title was changed or asked for is each side's own clock.
    if let Some(text) = text.as_mut() {
        for path in ["/updatedAt", "/titleRegeneration/startedAt"] {
            if text.get("action").is_some()
                && let Some(at) = text.pointer_mut(path)
            {
                *at = json!("a time");
            }
        }
    }
    if let Some(sequence) = text.as_mut().and_then(|text| text.get_mut("sequence")) {
        *sequence = json!("a sequence");
    }
    json!({ "isError": answer["result"]["isError"], "text": text })
}

/// An agent's Stop goes no further than its own modes: a helper its user raised
/// above them, and what that one delegated, goes on, and the caller is told.
#[tokio::test]
async fn a_stop_leaves_helpers_above_the_caller_and_names_them() {
    let replayed = replay("wire/stop-rights.json", json!({})).await;
    let written = replayed.stack.store.read(|conn| {
        let sql = "SELECT DISTINCT stream_id FROM orchestration_events \
             WHERE command_id LIKE 'command:mcp:%' ORDER BY 1";
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
    });
    // Nothing was written to a thread above the caller's modes, nor below one.
    assert_eq!(written.await.unwrap(), ["t-crew", "t-crew-fine"]);
}

/// Calls to stop `t-crew`, which its user raises while the call is on its way:
/// after `reads` reads of the store, with the thread's lock held until then.
async fn raised_on_the_way(stop: bool, reads: u32) -> Value {
    let stage = stage("wire/stop-rights.json", json!({})).await;
    let (session, _lease) = stage.world.sign_in("t-boss").await;
    let seed = stage.recorded["seed"].as_array().unwrap();
    let created = seed.iter().find(|event| event["payload"]["id"] == "t-crew");
    let mut raised = created.unwrap().clone();
    raised["id"] = json!("event:raised");
    raised["type"] = json!("thread.runtime-mode-updated");
    raised["payload"]["runtimeMode"] = json!("full-access");
    let thread = ThreadId::new("t-crew").unwrap();
    let lock = stage.dispatcher().lock_thread(&thread).await;
    let arguments = json!({ "threadId": "t-crew", "stop": stop });
    let params = json!({ "name": "t3_thread_interrupt", "arguments": arguments });
    let asked = stage.world.ask(&session, "tools/call", params);
    let meanwhile = async {
        for _ in 0..reads {
            let read = stage.stack.store.read(|_| Ok::<_, talia_store::Error>(()));
            read.await.unwrap();
        }
        stage.record(raised).await;
        drop(lock);
    };
    let (answer, ()) = tokio::join!(passing_time(&stage.world, asked), meanwhile);
    said(&answer)["text"].clone()
}

/// A person raises the thread while an agent's call to stop it is on its way:
/// the check under its lock refuses, and the caller is told why.
#[tokio::test]
async fn a_stop_of_a_thread_raised_on_its_way_says_why() {
    let why = "Thread t-crew now runs in full-access/plan mode, above this caller's.";
    let changed = format!("{why} Its user changed it while this call ran.");
    for (stop, told) in [(true, why), (false, changed.as_str())] {
        let mut reads = 200;
        let answer = loop {
            let answer = raised_on_the_way(stop, reads).await;
            // The first check's words: the call had not passed it yet.
            let message = answer["message"].as_str().unwrap_or_default();
            if !message.contains("limit") || reads > 100_000 {
                break answer;
            }
            reads *= 4;
        };
        let expected = json!({
            "_tag": "OrchestratorMcpFailure",
            "code": "runtime_mode_escalation_denied",
            "message": told,
        });
        assert_eq!(answer, expected, "stop: {stop}");
    }
}

#[tokio::test]
async fn force_stop_answers_as_upstreams_does() {
    replay("wire/force-stop.json", json!({})).await;
    replay("wire/force-stop-agent.json", json!({})).await;
}

#[tokio::test]
async fn feedback_is_answered_as_upstream_answers_it() {
    let auto = json!({ "agentFeedback": { "mode": "auto" } });
    replay("wire/feedback-tools.json", auto).await;
    replay("wire/feedback-on-request.json", json!({})).await;
}

#[tokio::test]
async fn a_provider_is_switched_and_a_scratch_thread_started_as_upstream_does() {
    replay("wire/configure-tools.json", json!({})).await;
}

#[tokio::test]
async fn the_theme_tools_answer_as_upstreams_do() {
    replay("wire/theme-tools.json", json!({})).await;
}

#[tokio::test]
async fn the_attachment_send_answers_as_upstreams_does() {
    replay("wire/attachment-tools.json", json!({})).await;
}

/// The answer with the digests of keyed attachment messages blanked.
fn without_digest(value: Value) -> Value {
    const START: &str = "message:mcp:attachments:";
    let mut text = talia_json::stringify(&value);
    let mut from = 0;
    while let Some(at) = text[from..].find(START) {
        let digest = from + at + START.len();
        let end = digest + 64;
        if text
            .get(digest..end)
            .is_some_and(|it| it.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            text.replace_range(digest..end, "digest");
        }
        from = digest;
    }
    serde_json::from_str(&text).unwrap()
}

/// A linked environment that starts one thread and takes what it is asked.
#[derive(Default)]
struct There(Mutex<Vec<(String, Value)>>);

#[async_trait]
impl LinkedEnvironments for There {
    async fn call(&self, call: LinkedCall) -> Result<Value, AgentToolFailure> {
        let asked = Value::Object(call.arguments);
        self.0.lock().unwrap().push((call.tool.clone(), asked));
        Ok(match call.tool.as_str() {
            "t3_thread_launch" => json!({
                "threadId": "thread:there", "link": null, "projectId": "p",
                "modelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
                "runId": null, "status": null,
            }),
            _ => json!({}),
        })
    }

    async fn list(&self) -> Result<Vec<Value>, AgentToolFailure> {
        Ok(Vec::new())
    }

    async fn find(&self, _: &str) -> Result<Option<LinkedEnvironment>, AgentToolFailure> {
        Ok(None)
    }

    async fn waits_by_run(&self, _: &str) -> Result<bool, AgentToolFailure> {
        Ok(true)
    }

    async fn unlink(&self, _: &str) -> Result<Value, AgentToolFailure> {
        Ok(json!({}))
    }

    async fn ask_for_link(
        &self,
        _: &AgentCaller,
        _: serde_json::Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        Ok(json!({}))
    }
}

#[tokio::test]
async fn a_thread_launched_there_joins_the_callers_group_once() {
    let there = Arc::new(There::default());
    let settings = json!({ "threadGroupsEnabled": true });
    let recorded = fixture("wire/thread-groups.json");
    let stage = staged_from(recorded, settings, false, Some(Arc::clone(&there))).await;
    let (session, _lease) = stage.world.sign_in("t-running").await;
    let arguments = json!({ "environmentId": "env-there", "projectId": "p", "title": "New" });
    let params = json!({ "name": "t3_thread_launch", "arguments": arguments });
    // Again, as a retry would: the thread there keeps the group it has since.
    for _ in 0..2 {
        let asked =
            stage
                .world
                .ask_as(session.authorization.reveal(), "tools/call", params.clone());
        let answer = stage.passing_time(asked).await;
        assert!(answer["error"].is_null(), "{answer}");
    }
    let calls = there.0.lock().unwrap().clone();
    let tools: Vec<&str> = calls.iter().map(|(tool, _)| tool.as_str()).collect();
    assert_eq!(
        tools,
        ["t3_thread_launch", "t3_thread_group", "t3_thread_launch"]
    );
    assert_eq!(calls[1].1["threadId"], "thread:there");
    assert_eq!(calls[1].1["action"], "group");
    assert!(calls[1].1["group"]["id"].is_string(), "{}", calls[1].1);
}

/// What a link that names neither workspace nor model is started with, where
/// the project's `t3.json` asks for a worktree and the default model's account
/// is used up.
#[tokio::test]
async fn a_links_launch_follows_t3_json_and_the_fallback_model() {
    let project = tempfile::tempdir().unwrap();
    let file = r#"{ "defaultThreadEnvMode": "worktree" }"#;
    fs::write(project.path().join("t3.json"), file).unwrap();
    let mut recorded = fixture("wire/linked-callers.json");
    recorded["projectRoot"] = json!(project.path());
    let mut other = recorded["providers"][0].clone();
    other["instanceId"] = json!("claudeAgent");
    other["driver"] = json!("claudeAgent");
    recorded["providers"][0]["usageLimits"] = json!({
        "checkedAt": "2026-01-01T00:00:00.000Z",
        "windows": [{ "id": "primary", "kind": "other", "label": "primary", "usedPercent": 100 }],
    });
    recorded["providers"].as_array_mut().unwrap().push(other);
    let settings = json!({
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
        "fallbackModelSelection": { "instanceId": "claudeAgent", "model": "gpt-5.4" },
    });
    let stage = staged_from(recorded, settings, false, None).await;
    let arguments = json!({ "projectId": "project:one", "title": "New" });
    let params = json!({ "name": "t3_thread_launch", "arguments": arguments });
    let asked = stage
        .world
        .ask_as("Bearer link-full-access", "tools/call", params);
    let answer = stage.passing_time(asked).await;
    let launched = stage.stack.launches.0.lock().unwrap().clone();
    assert_eq!(launched.len(), 1, "{answer}");
    assert_eq!(
        launched[0]["modelSelection"]["instanceId"], "claudeAgent",
        "{}",
        launched[0]
    );
    assert_eq!(launched[0]["workspaceStrategy"]["type"], "worktree");
}

/// Upstream's claim makes the text of a document that has none
/// (`claimPendingAttachments`), so an agent's message gets it too.
#[tokio::test]
async fn the_files_of_an_agents_message_get_their_text() {
    let stage = stage("wire/attachment-tools.json", json!({})).await;
    let (session, _lease) = stage.world.sign_in("t-running").await;
    let calls = stage.recorded["calls"].as_array().unwrap();
    let call = calls
        .iter()
        .find(|call| call["tool"] == "t3_thread_send_attachments")
        .unwrap();
    let params = json!({ "name": call["tool"], "arguments": call["arguments"] });
    let asked = stage.world.ask(&session, "tools/call", params);
    let answer = stage.passing_time(asked).await;
    assert_ne!(answer["result"]["isError"], true, "{answer}");
    let asked = stage.stack.texts.0.lock().unwrap().clone();
    assert!(
        matches!(&asked[..], [id] if id.starts_with("t-done-")),
        "{asked:?}"
    );
}

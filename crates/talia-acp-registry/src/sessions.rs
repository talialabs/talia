//! The sessions an agent keeps of its own, which a person lists, imports and
//! deletes on the settings page (`AcpRegistrySessions.ts`, the management part
//! of `probe.ts`, and `sessionPages.ts`).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

mod providers;

use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_acp::error::{AUTH_REQUIRED, AcpError, METHOD_NOT_FOUND};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime};
use talia_acp::wire::Later;
use talia_app::{Need, Registry as App, RpcError, RpcRequest, ServerOptions, Want};
use talia_claude_cli::{Command, Spawner, process_env};
use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_contracts::ServerProvidersItemNativeSessions as Native;
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_contracts_rpc::{
    AcpRegistryDeleteSessionInput, AcpRegistryImportSessionInput, AcpRegistryListSessionsInput,
};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    DispatchOptions, Dispatcher, Env, NativeHistory, ProjectFolders, ProviderSnapshots, Reads,
    SecretReader, Sessions as Running, SettingsReader, ThreadShells, native_history_pending,
    resolve_instance,
};
use talia_model::{
    ClientCommand, ProjectId, ProviderDriverKind, ProviderInstanceId, ThreadId, derive,
};
use talia_prims::js::{trim, utf16_len};
use talia_prims::{Clock, clock, ids};
use talia_store::Store;

use crate::agents::Shared;
use crate::configuration::{bounded, opaque};
use crate::feature::Caches;
use crate::flavor::DRIVER;
use crate::launch;
use crate::refusal::Refusal;
use crate::settings::{Instance, Source};
use crate::url_auth::UrlAuth;

/// `MANAGEMENT_TIMEOUT`
const TIMEOUT: Duration = Duration::from_secs(60);
const LONGEST_CURSOR: usize = 65_536;
/// A longer cursor is sent in a field that older apps do not check.
const SHORT_CURSOR: usize = 2_048;
/// As many as one answer carries.
const PAGE: usize = 256;
const CONTINUATIONS: usize = 16;
const CONTINUATION_MS: i64 = 10 * 60_000;

/// One page of an agent's sessions.
#[derive(Clone)]
struct Listed {
    sessions: Vec<Map<String, Value>>,
    next: Option<String>,
    can_load: bool,
    can_resume: bool,
    can_delete: bool,
}

/// What one answer of the agent had beyond its first page.
struct Continuation {
    token: String,
    instance: ProviderInstanceId,
    cwd: String,
    listed: Listed,
    expires: i64,
}

/// Agents may answer with more sessions than one answer of talia carries. The
/// rest is kept from that same answer behind a cursor of talia's, so that a
/// list that changes in between neither repeats nor hides a session.
#[derive(Default)]
struct Pages(Vec<Continuation>);

impl Pages {
    /// The page behind a cursor of ours. Any other cursor is the agent's.
    fn stored(
        &self,
        instance: &ProviderInstanceId,
        cwd: &str,
        cursor: &str,
        now: i64,
    ) -> Result<Option<Listed>, Refusal> {
        let ours = self
            .0
            .iter()
            .find(|it| it.token == cursor && it.instance == *instance);
        match ours {
            None => Ok(None),
            Some(it) if it.cwd != cwd || it.expires <= now => Err(Refusal::bare(
                Reason::ProbeFailed,
                "The ACP session list expired. List sessions again.",
            )),
            Some(it) => Ok(Some(it.listed.clone())),
        }
    }

    /// The first page of an answer, keeping the rest behind `token`.
    fn split(
        &mut self,
        instance: &ProviderInstanceId,
        cwd: &str,
        mut listed: Listed,
        token: String,
        now: i64,
    ) -> Listed {
        if listed.sessions.len() <= PAGE {
            return listed;
        }
        let rest = listed.sessions.split_off(PAGE);
        self.0.retain(|it| it.expires > now);
        let held = self.0.iter().filter(|it| it.instance == *instance).count();
        for _ in CONTINUATIONS - 1..held {
            if let Some(oldest) = self.0.iter().position(|it| it.instance == *instance) {
                self.0.remove(oldest);
            }
        }
        self.0.push(Continuation {
            token: token.clone(),
            instance: instance.clone(),
            cwd: cwd.to_owned(),
            listed: Listed {
                sessions: rest,
                ..listed.clone()
            },
            expires: now + CONTINUATION_MS,
        });
        listed.next = Some(token);
        listed
    }

    fn forget(&mut self, instance: &ProviderInstanceId, session: &str) {
        for held in self.0.iter_mut().filter(|it| it.instance == *instance) {
            let sessions = &mut held.listed.sessions;
            sessions.retain(|it| it.get("sessionId").and_then(Value::as_str) != Some(session));
        }
    }
}

/// A session of the list, unless it lacks what the app needs of it.
fn session(listed: &Value) -> Option<Map<String, Value>> {
    let path = |value: &Value| {
        let path = value.as_str()?;
        (utf16_len(path) <= 4_096 && !trim(path).is_empty()).then(|| path.to_owned())
    };
    let text = |value: &Value, most| {
        let text = bounded(value.as_str().unwrap_or(""), most);
        (!text.is_empty()).then_some(text)
    };
    let id = opaque(listed["sessionId"].as_str()?, 1_024)?;
    let cwd = path(&listed["cwd"])?;
    let others = listed["additionalDirectories"].as_array();
    let others: Vec<String> = others
        .into_iter()
        .flatten()
        .filter_map(path)
        .take(32)
        .collect();
    let Value::Object(session) = json!({
        "sessionId": id,
        "cwd": cwd,
        "additionalDirectories": others,
        "title": text(&listed["title"], 1_024),
        "updatedAt": text(&listed["updatedAt"], 128),
        "importedThreadId": null,
    }) else {
        return None;
    };
    Some(session)
}

#[derive(Clone, Copy)]
enum Operation {
    List,
    Delete,
    ProvidersList,
    /// Setting a provider and disabling one.
    ProvidersSet,
}

/// `managementFailure`
fn failure(operation: Operation, error: &AcpError) -> Refusal {
    let cause = |refusal: Refusal| {
        let name = match error {
            AcpError::Request { .. } => "AcpRequestError",
            AcpError::Spawn { .. } => "AcpSpawnError",
            _ => "AcpTransportError",
        };
        refusal.because(name, error.to_string())
    };
    if error.code() == Some(METHOD_NOT_FOUND) {
        return cause(match operation {
            Operation::List => Refusal::bare(
                Reason::SessionListUnsupported,
                "The ACP agent does not advertise session listing.",
            ),
            Operation::Delete => Refusal::bare(
                Reason::SessionDeleteUnsupported,
                "The ACP agent does not advertise session deletion.",
            ),
            Operation::ProvidersList | Operation::ProvidersSet => Refusal::bare(
                Reason::ProvidersUnsupported,
                "The ACP agent does not advertise provider configuration.",
            ),
        });
    }
    let detail = match error {
        AcpError::Transport { detail, .. } if !detail.is_empty() => detail.clone(),
        other => other.to_string(),
    };
    let speaks_of_sign_in =
        Regex::new(r"(?i)\b(?:authenticat(?:e|ed|es|ing|ion)|credentials?|log(?:[\s-]+)?in)\b")
            .is_ok_and(|pattern| pattern.is_match(&detail));
    cause(
        if error.code() == Some(AUTH_REQUIRED) || speaks_of_sign_in {
            Refusal::bare(
                Reason::AuthenticationFailed,
                "The ACP agent could not complete authentication.",
            )
        } else {
            match operation {
                Operation::List => Refusal::bare(
                    Reason::ProbeFailed,
                    "The ACP agent could not create a test session.",
                ),
                Operation::Delete => Refusal::bare(
                    Reason::SessionDeleteFailed,
                    "Could not delete the ACP session.",
                ),
                Operation::ProvidersList => {
                    Refusal::bare(Reason::ProvidersListFailed, "Could not list ACP providers.")
                }
                Operation::ProvidersSet => Refusal::bare(
                    Reason::ProviderConfigurationFailed,
                    "Could not update the ACP provider configuration.",
                ),
            }
        },
    )
}

/// The listener of a process that is only asked a question: it opens no session
/// and grants nothing.
pub struct Deaf;

impl Listener for Deaf {
    fn update(&self, _runtime: &Arc<Runtime>, _params: Object) -> Option<Later> {
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, _params: Object) {
        let answer = match method {
            "elicitation/create" => Ok(json!({"action": "decline"})),
            _ => Err(AcpError::request(
                METHOD_NOT_FOUND,
                format!("Method not found: {method}"),
            )),
        };
        runtime.respond(id, answer);
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

/// [`Deaf`], except that a page an agent of the registry asks a person to open
/// waits for them.
struct Managing {
    asks: Arc<UrlAuth>,
    instance: String,
    clock: Arc<dyn Clock>,
}

impl Listener for Managing {
    fn update(&self, _runtime: &Arc<Runtime>, _params: Object) -> Option<Later> {
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, params: Object) {
        if method == "elicitation/create" {
            let (instance, clock) = (&self.instance, &*self.clock);
            self.asks.answer(instance, clock, runtime, id, &params);
        } else {
            Deaf.request(runtime, id, method, params);
        }
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

/// An instance of the settings and the folder its agent is asked about.
struct Target {
    id: ProviderInstanceId,
    instance: Arc<Instance>,
    cwd: String,
    native: Option<Native>,
    /// Whether the agent lets providers be set.
    configurable: bool,
    /// The model an imported thread starts with.
    model: String,
}

pub struct Sessions {
    agents: Arc<Shared>,
    env: Need<Env>,
    settings: Need<dyn SettingsReader>,
    projects: Need<dyn ProjectFolders>,
    shells: Need<dyn ThreadShells>,
    store: Need<Store>,
    options: Need<ServerOptions>,
    snapshots: Want<dyn ProviderSnapshots>,
    secrets: Want<dyn SecretReader>,
    dispatcher: Need<dyn Dispatcher>,
    history: Want<dyn NativeHistory>,
    reads: Need<dyn Reads>,
    running: Need<dyn Running>,
    /// What the checks of the instances found.
    caches: Caches,
    /// One change to the agents' sessions at a time.
    changing: tokio::sync::Mutex<()>,
    pages: Mutex<Pages>,
}

fn unavailable(refusal: Refusal, cause: &talia_kernel::Cause) -> Refusal {
    refusal.because("Error", cause.to_string())
}

impl Sessions {
    fn pages(&self) -> std::sync::MutexGuard<'_, Pages> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.env.get().clock)
    }

    /// The project's folder, and the instance if its agent keeps sessions.
    async fn target(
        &self,
        project: &ProjectId,
        instance: &ProviderInstanceId,
    ) -> Result<Target, Refusal> {
        let cwd = self.projects.get().workspace_root(project).await;
        let cwd = cwd.map_err(|cause| {
            let refusal = Refusal::bare(
                Reason::ProjectNotFound,
                format!("Project {project} is unavailable."),
            );
            unavailable(refusal, &cause)
        })?;
        let cwd = cwd.ok_or_else(|| {
            Refusal::bare(
                Reason::ProjectNotFound,
                format!("Project {project} was not found."),
            )
        })?;
        let missing = || {
            Refusal::bare(
                Reason::InstanceNotFound,
                format!("Provider instance {instance} was not found."),
            )
        };
        let settings = self.settings.get().current();
        let entry = settings
            .provider_instances
            .get(instance)
            .ok_or_else(missing)?;
        let unsupported = || {
            Refusal::bare(
                Reason::SessionListUnsupported,
                format!("Provider instance {instance} does not expose ACP session management."),
            )
        };
        if entry.driver != DRIVER {
            return Err(unsupported());
        }
        let mut config = serde_json::to_value(entry).map_err(|_| unsupported())?;
        // An instance whose secrets cannot be read is not there to ask.
        let reader = self.secrets.get().map(Arc::as_ref);
        if !resolve_instance(reader, &mut config).await.is_empty() {
            return Err(missing());
        }
        let home = std::env::home_dir().unwrap_or_default();
        let own = Instance::read(&config, &process_env(), &home).map_err(|_| unsupported())?;
        let snapshots = self.snapshots.get().map(|it| it.current());
        let shown = snapshots
            .into_iter()
            .flatten()
            .find(|shown| shown.instance_id == *instance);
        let models = shown.as_ref().map_or(&[][..], |shown| &shown.models);
        let model = models
            .iter()
            .find(|model| json!(model)["isDefault"] == true)
            .or_else(|| models.first())
            .and_then(|model| json!(model)["slug"].as_str().map(str::to_owned));
        Ok(Target {
            id: instance.clone(),
            instance: Arc::new(own),
            cwd,
            configurable: shown
                .as_ref()
                .is_some_and(|shown| shown.configurable_providers.flatten() == Some(true)),
            native: shown.and_then(|shown| shown.native_sessions.flatten()),
            model: model.unwrap_or_else(|| "default".to_owned()),
        })
    }

    async fn command(&self, target: &Target) -> Result<Command, Refusal> {
        let instance = &target.instance;
        let cwd = Path::new(&target.cwd);
        if let Source::Registry(agent) = &instance.source {
            let agents = self.agents.agents().ok_or_else(|| {
                Refusal::new(
                    Reason::RegistryUnavailable,
                    "This server has no ACP Registry.",
                )
            })?;
            return agents.command(instance, agent, cwd, &[]).await;
        }
        let (instance, cwd) = (Arc::clone(instance), cwd.to_owned());
        let looked = tokio::task::spawn_blocking(move || {
            let reason = match instance.command_path.is_empty() {
                true => Reason::AgentNotConfigured,
                false => Reason::RunnerUnavailable,
            };
            launch::command(&instance, &cwd, &[]).map_err(|detail| Refusal::new(reason, detail))
        });
        looked
            .await
            .map_err(|error| Refusal::new(Reason::RunnerUnavailable, error.to_string()))?
    }

    /// The agent, greeted and nothing more: no session, no sign-in.
    async fn greet(&self, operation: Operation, target: &Target) -> Result<Arc<Runtime>, Refusal> {
        let command = self.command(target).await?;
        let method = &target.instance.auth_method_id;
        let launch = Launch {
            command,
            client_info: json!({"name": "t3-code-session-manager", "version": "0.0.0"}),
            client_capabilities: json!({
                "auth": {"terminal": false},
                "elicitation": {"url": {}},
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
            }),
            auth_method: (!method.is_empty()).then(|| method.clone()),
            authenticate_eagerly: false,
            prefer_resume: false,
            cwd: target.cwd.clone(),
            mcp_servers: Vec::new(),
            additional_directories: Vec::new(),
        };
        let uuids = Arc::clone(&self.env.get().uuids);
        let spawner: Arc<dyn Spawner> = Arc::new(self.agents.spawner(uuids));
        let listener = Arc::new(Managing {
            asks: Arc::clone(&self.agents.url_auth),
            instance: target.id.as_str().to_owned(),
            clock: self.clock(),
        });
        Runtime::start(&*spawner, launch, self.clock(), listener)
            .await
            .map_err(|error| failure(operation, &error))
    }

    /// Asks the agent for one thing and ends it.
    async fn ask(
        &self,
        operation: Operation,
        target: &Target,
        method: &str,
        capability: &str,
        params: Value,
    ) -> Result<(Value, Value), Refusal> {
        let clock = self.clock();
        let asked = async {
            let runtime = self.greet(operation, target).await?;
            let initialized = runtime.initialized();
            let answer = if runtime.session_can(capability) {
                runtime.request(method, params).await
            } else {
                Err(AcpError::request(
                    METHOD_NOT_FOUND,
                    format!("ACP agent does not advertise {method} support"),
                ))
            };
            runtime.kill();
            let answer = answer.map_err(|error| failure(operation, &error))?;
            Ok((answer, initialized))
        };
        clock::timeout(&*clock, TIMEOUT, asked)
            .await
            .unwrap_or_else(|| {
                Err(match operation {
                    Operation::List | Operation::ProvidersList | Operation::ProvidersSet => {
                        Refusal::bare(
                            Reason::ProbeFailed,
                            "The ACP session list request timed out.",
                        )
                    }
                    Operation::Delete => Refusal::bare(
                        Reason::SessionDeleteFailed,
                        "The ACP session delete request timed out.",
                    ),
                })
            })
    }

    async fn fetch(&self, target: &Target, cursor: Option<&str>) -> Result<Listed, Refusal> {
        let mut params = json!({"cwd": target.cwd});
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let (answer, initialized) = self
            .ask(Operation::List, target, "session/list", "list", params)
            .await?;
        // A later page is one that `nextCursor` names, also an empty name.
        let next = answer["nextCursor"].as_str().map(str::to_owned);
        if next
            .as_ref()
            .is_some_and(|it| utf16_len(it) > LONGEST_CURSOR)
        {
            return Err(Refusal::bare(
                Reason::ProbeFailed,
                "The ACP agent returned a session page cursor that is too long.",
            ));
        }
        let capabilities = &initialized["agentCapabilities"];
        let can = |name: &str| !capabilities["sessionCapabilities"][name].is_null();
        let sessions = answer["sessions"].as_array();
        Ok(Listed {
            sessions: sessions.into_iter().flatten().filter_map(session).collect(),
            next,
            can_load: capabilities["loadSession"] == true,
            can_resume: can("resume"),
            can_delete: can("delete"),
        })
    }

    /// The thread that holds each session, and whether one does; else the id
    /// an import of it would look for.
    async fn threads_of(
        &self,
        instance: &ProviderInstanceId,
        sessions: Vec<String>,
    ) -> Result<Vec<(ThreadId, bool)>, String> {
        let own = ProviderDriverKind::new(DRIVER).map_err(|error| error.to_string())?;
        let instance = instance.clone();
        let read = self.store.get().read(move |conn| {
            let mut owner = conn.prepare(
                "SELECT provider.thread_id
                 FROM orchestration_v2_projection_provider_threads AS provider
                 JOIN orchestration_v2_projection_threads AS thread
                   ON thread.thread_id = provider.thread_id
                 WHERE provider.driver = ?1 AND provider.provider_instance_id = ?2
                   AND (CASE WHEN json_valid(provider.payload_json)
                        THEN json_extract(provider.payload_json, '$.nativeThreadRef.nativeId') END) = ?3
                   AND thread.deleted_at IS NULL
                 ORDER BY thread.updated_at DESC LIMIT 1",
            )?;
            let mut threads = Vec::with_capacity(sessions.len());
            for session in &sessions {
                let mut rows = owner.query((own.as_str(), instance.as_str(), session))?;
                let found: Option<String> = match rows.next()? {
                    Some(row) => row.get(0)?,
                    None => None,
                };
                threads.push(match found.and_then(|id| ThreadId::new(id).ok()) {
                    Some(owner) => (owner, true),
                    None => {
                        let driver = Some(&instance);
                        let thread = derive::thread_from_provider_thread(&own, driver, session);
                        (thread, false)
                    }
                });
            }
            Ok::<_, talia_store::Error>(threads)
        });
        read.await.map_err(|error| error.to_string())
    }

    /// Says of each session which thread holds it already.
    async fn mark(
        &self,
        instance: &ProviderInstanceId,
        sessions: &mut [Map<String, Value>],
    ) -> Result<(), Refusal> {
        let unmarked = |error: String| {
            Refusal::bare(
                Reason::SessionImportFailed,
                "Could not inspect existing imported ACP sessions.",
            )
            .because("Error", error)
        };
        let ids = sessions.iter();
        let ids = ids.filter_map(|it| it.get("sessionId")?.as_str().map(str::to_owned));
        let threads = self.threads_of(instance, ids.collect()).await;
        let threads = threads.map_err(unmarked)?;
        let threads: Vec<ThreadId> = threads.into_iter().map(|(thread, _)| thread).collect();
        let shells = self.shells.get().thread_shells(&threads).await;
        let shells = shells.map_err(|error| unmarked(error.to_string()))?;
        for (session, thread) in sessions.iter_mut().zip(threads) {
            let Some(shell) = shells.iter().find(|shell| shell.id == thread) else {
                continue;
            };
            session.insert("importedThreadId".to_owned(), json!(thread));
            let shell = json!(shell);
            if shell["historyOrigin"] != "v1_import" && shell["latestRunId"].is_null() {
                session.insert("nativeHistoryPending".to_owned(), json!(true));
            }
        }
        Ok(())
    }

    /// `server.listAcpRegistrySessions`
    pub async fn list(&self, input: AcpRegistryListSessionsInput) -> Result<Value, Refusal> {
        let target = self.target(&input.project_id, &input.instance_id).await?;
        // Only a checked agent says that it lists, so that a read never installs
        // or first starts one.
        if !target.native.as_ref().is_some_and(|it| it.can_list) {
            return Err(Refusal::bare(
                Reason::SessionListUnsupported,
                "The ACP agent does not advertise session listing.",
            ));
        }
        let cursor = input.cursor.as_deref();
        let now = self.env.get().clock.now_millis();
        let stored = match cursor {
            Some(cursor) => self.pages().stored(&target.id, &target.cwd, cursor, now)?,
            None => None,
        };
        let listed = match stored {
            Some(listed) => listed,
            None => self.fetch(&target, cursor).await?,
        };
        let token = format!("t3-sessions-{}", self.env.get().uuids.v4());
        let now = self.env.get().clock.now_millis();
        let mut listed = self
            .pages()
            .split(&target.id, &target.cwd, listed, token, now);
        self.mark(&target.id, &mut listed.sessions).await?;
        let long = listed
            .next
            .as_ref()
            .filter(|it| utf16_len(it) > SHORT_CURSOR)
            .cloned();
        let short = listed.next.filter(|_| long.is_none());
        let mut answer = json!({"sessions": listed.sessions, "nextCursor": short});
        if let Some(long) = long {
            answer["longNextCursor"] = json!(long);
        }
        answer["canLoad"] = json!(listed.can_load);
        answer["canResume"] = json!(listed.can_resume);
        answer["canDelete"] = json!(listed.can_delete);
        Ok(answer)
    }

    /// Fills a thread that is bound to a session with what was said in it.
    async fn copy_history(&self, thread: &ThreadId, cwd: &str) -> Result<(), Refusal> {
        let copied = match self.history.get() {
            Some(history) => history.import_native_history(thread, cwd).await,
            None => Err(talia_kernel::cause("This server copies no histories.")),
        };
        copied.map(|_| ()).map_err(|cause| {
            Refusal::bare(
                Reason::SessionImportFailed,
                "Could not import the ACP session history.",
            )
            .about(thread.as_str())
            .because("Error", cause.to_string())
        })
    }

    /// A new thread in the project's folder, bound to the session.
    async fn bind(
        &self,
        input: &AcpRegistryImportSessionInput,
        target: &Target,
    ) -> Result<ThreadId, String> {
        let env = self.env.get();
        let thread = ids::thread(None, Some(input.project_id.as_str()), &env.uuids.v4());
        let thread = ThreadId::new(thread).map_err(|error| error.to_string())?;
        let mut settings = GitSettings::new(std::env::vars_os().collect());
        settings.ceiling = Some(self.options.get().base_dir.clone());
        let git = GitDriver::new(settings, Arc::clone(&env.uuids));
        let branch = git.current_branch(Path::new(&target.cwd)).await;
        let mut metadata = json!({"itemIdentityVersion": 2});
        for (name, value) in [("title", &input.title), ("updatedAt", &input.updated_at)] {
            if let Some(value) = value {
                metadata[name] = json!(value);
            }
        }
        let title = input.title.as_ref().and_then(Option::as_ref);
        let command = json!({
            "type": "thread.create",
            "createdBy": "user",
            "creationSource": "web",
            "commandId": env.uuids.v4(),
            "threadId": thread,
            "projectId": input.project_id,
            "title": title.map_or("Imported ACP session", |title| title.as_str()),
            "modelSelection": {"instanceId": target.id, "model": target.model},
            "runtimeMode": "approval-required",
            "interactionMode": "default",
            "branch": branch.unwrap_or(None),
            "worktreePath": null,
            "importedNativeThread": {
                "ref": {
                    "driver": DRIVER,
                    "nativeId": input.session_id,
                    "strength": "strong",
                },
                "metadata": metadata,
            },
        });
        let command: ClientCommand =
            serde_json::from_value(command).map_err(|error| error.to_string())?;
        self.dispatcher
            .get()
            .dispatch(command.into(), DispatchOptions::default())
            .await
            .map_err(|error| error.to_string())?;
        Ok(thread)
    }

    /// `server.importAcpRegistrySession`
    pub async fn import(&self, input: AcpRegistryImportSessionInput) -> Result<Value, Refusal> {
        let _changing = self.changing.lock().await;
        let target = self.target(&input.project_id, &input.instance_id).await?;
        let opens = target.native.as_ref();
        if !opens.is_some_and(|it| it.can_load || it.can_resume) {
            return Err(Refusal::bare(
                Reason::SessionResumeUnsupported,
                "The ACP agent cannot load or resume native sessions.",
            ));
        }
        let session = input.session_id.as_str();
        let uninspected = |error: String| {
            Refusal::bare(
                Reason::SessionImportFailed,
                "Could not inspect the imported ACP session mapping.",
            )
            .because("Error", error)
        };
        let done = |thread: &ThreadId, imported: bool| {
            Ok(json!({"threadId": thread, "imported": imported}))
        };
        let found = self.threads_of(&target.id, vec![session.to_owned()]).await;
        let found = found.map_err(uninspected)?.pop();
        let (thread, owned) =
            found.ok_or_else(|| uninspected("No thread was looked up.".to_owned()))?;
        let shells = self
            .shells
            .get()
            .thread_shells(std::slice::from_ref(&thread))
            .await;
        let shells = shells.map_err(|error| uninspected(error.to_string()))?;
        if let Some(shell) = shells.first() {
            // An id of our making says nothing of another project's thread.
            if !owned && shell.project_id != input.project_id {
                return done(&thread, false);
            }
            let origin = shell.history_origin.flatten();
            if !native_history_pending(origin, shell.latest_run_id.is_some()) {
                return done(&thread, false);
            }
            self.copy_history(&thread, &target.cwd).await?;
            return done(&thread, true);
        }
        let thread = match self.bind(&input, &target).await {
            Ok(thread) => thread,
            Err(error) => {
                let raced = self.threads_of(&target.id, vec![session.to_owned()]).await;
                if let Some((owner, true)) = raced.map_err(uninspected)?.pop() {
                    return done(&owner, false);
                }
                return Err(Refusal::bare(
                    Reason::SessionImportFailed,
                    "Could not create a T3 thread for the ACP session.",
                )
                .because("Error", error));
            }
        };
        // The thread stays without history, so that the next import repairs it.
        self.copy_history(&thread, &target.cwd).await?;
        done(&thread, true)
    }

    /// `server.deleteAcpRegistrySession`
    pub async fn delete(&self, input: AcpRegistryDeleteSessionInput) -> Result<Value, Refusal> {
        let _changing = self.changing.lock().await;
        let target = self.target(&input.project_id, &input.instance_id).await?;
        let deletes = target.native.as_ref();
        if !deletes.is_some_and(|it| it.can_delete.flatten() == Some(true)) {
            return Err(Refusal::bare(
                Reason::SessionDeleteUnsupported,
                "The ACP agent does not advertise session deletion.",
            ));
        }
        let session = input.session_id.as_str();
        let uninspected = |error: String| {
            Refusal::bare(
                Reason::SessionDeleteFailed,
                "Could not inspect the imported ACP session mapping.",
            )
            .because("Error", error)
        };
        let threads = self.threads_of(&target.id, vec![session.to_owned()]).await;
        let threads = threads.map_err(uninspected)?;
        let threads: Vec<ThreadId> = threads.into_iter().map(|(thread, _)| thread).collect();
        let shells = self.shells.get().thread_shells(&threads).await;
        if !shells
            .map_err(|error| uninspected(error.to_string()))?
            .is_empty()
        {
            return Err(Refusal::bare(
                Reason::SessionDeleteFailed,
                "Delete the imported T3 thread before deleting its native ACP session.",
            ));
        }
        let params = json!({"sessionId": session});
        self.ask(
            Operation::Delete,
            &target,
            "session/delete",
            "delete",
            params,
        )
        .await?;
        self.pages().forget(&target.id, session);
        Ok(json!({"deleted": true}))
    }
}

fn read<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload)
        .map_err(|_| RpcError::Die("The request could not be read.".to_owned()))
}

pub(crate) fn register(app: &mut App, agents: &Arc<Shared>, caches: &Caches) {
    let sessions = Arc::new(Sessions {
        agents: Arc::clone(agents),
        env: app.needs::<Env>(),
        settings: app.needs::<dyn SettingsReader>(),
        projects: app.needs::<dyn ProjectFolders>(),
        shells: app.needs::<dyn ThreadShells>(),
        store: app.needs::<Store>(),
        options: app.needs::<ServerOptions>(),
        snapshots: app.wants::<dyn ProviderSnapshots>(),
        secrets: app.wants::<dyn SecretReader>(),
        dispatcher: app.needs::<dyn Dispatcher>(),
        history: app.wants::<dyn NativeHistory>(),
        reads: app.needs::<dyn Reads>(),
        running: app.needs::<dyn Running>(),
        caches: Arc::clone(caches),
        changing: tokio::sync::Mutex::default(),
        pages: Mutex::default(),
    });
    let own = Arc::clone(&sessions);
    app.unary(
        "server.listAcpRegistryProviders",
        move |request: RpcRequest| {
            let own = Arc::clone(&own);
            async move {
                let input = read(request.payload)?;
                let listed = own.list_providers(input).await;
                listed.map_err(|refusal| RpcError::Fail(refusal.wire()))
            }
        },
    );
    let own = Arc::clone(&sessions);
    app.unary(
        "server.setAcpRegistryProvider",
        move |request: RpcRequest| {
            let own = Arc::clone(&own);
            async move {
                let input = read(request.payload)?;
                let set = own.set_provider(input).await;
                set.map_err(|refusal| RpcError::Fail(refusal.wire()))
            }
        },
    );
    let own = Arc::clone(&sessions);
    app.unary(
        "server.disableAcpRegistryProvider",
        move |request: RpcRequest| {
            let own = Arc::clone(&own);
            async move {
                let input = read(request.payload)?;
                let disabled = own.disable_provider(input).await;
                disabled.map_err(|refusal| RpcError::Fail(refusal.wire()))
            }
        },
    );
    let own = Arc::clone(&sessions);
    app.unary(
        "server.importAcpRegistrySession",
        move |request: RpcRequest| {
            let own = Arc::clone(&own);
            async move {
                let input = read(request.payload)?;
                let imported = own.import(input).await;
                imported.map_err(|refusal| RpcError::Fail(refusal.wire()))
            }
        },
    );
    let own = Arc::clone(&sessions);
    app.unary(
        "server.listAcpRegistrySessions",
        move |request: RpcRequest| {
            let own = Arc::clone(&own);
            async move {
                let input = read(request.payload)?;
                let listed = own.list(input).await;
                listed.map_err(|refusal| RpcError::Fail(refusal.wire()))
            }
        },
    );
    app.unary(
        "server.deleteAcpRegistrySession",
        move |request: RpcRequest| {
            let own = Arc::clone(&sessions);
            async move {
                let input = read(request.payload)?;
                let deleted = own.delete(input).await;
                deleted.map_err(|refusal| RpcError::Fail(refusal.wire()))
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(id: &str) -> ProviderInstanceId {
        ProviderInstanceId::new(id).expect("an id")
    }

    fn listed(count: usize) -> Listed {
        let sessions = (1..=count)
            .filter_map(|number| {
                session(&json!({"sessionId": format!("native-{number}"), "cwd": "/work"}))
            })
            .collect();
        Listed {
            sessions,
            next: Some("older".to_owned()),
            can_load: true,
            can_resume: false,
            can_delete: true,
        }
    }

    fn ids(listed: &Listed) -> Vec<&str> {
        let sessions = listed.sessions.iter();
        sessions
            .filter_map(|it| it.get("sessionId")?.as_str())
            .collect()
    }

    #[test]
    fn a_long_answer_is_carried_in_pages_without_losing_a_session() {
        let (mut pages, own) = (Pages::default(), instance("one"));
        let first = pages.split(&own, "/work", listed(258), "ours".to_owned(), 0);
        assert_eq!(first.sessions.len(), 256);
        assert_eq!(first.next.as_deref(), Some("ours"));
        pages.forget(&own, "native-257");
        let rest = pages.stored(&own, "/work", "ours", 1).expect("held");
        let rest = rest.expect("a page");
        assert_eq!(ids(&rest), ["native-258"]);
        // The agent's own cursor comes after what was kept.
        assert_eq!(rest.next.as_deref(), Some("older"));
        let other = pages.stored(&instance("two"), "/work", "ours", 1);
        assert!(other.expect("an agent's cursor").is_none());
        assert!(pages.stored(&own, "/else", "ours", 1).is_err());
        assert!(
            pages
                .stored(&own, "/work", "ours", CONTINUATION_MS)
                .is_err()
        );
    }

    #[test]
    fn only_the_newest_kept_answers_of_an_instance_stay() {
        let (mut pages, one, two) = (Pages::default(), instance("one"), instance("two"));
        pages.split(&two, "/work", listed(257), "other".to_owned(), 0);
        for number in 0..=CONTINUATIONS {
            pages.split(&one, "/work", listed(257), format!("ours-{number}"), 0);
        }
        let held = |token: &str| pages.stored(&one, "/work", token, 1).expect("held");
        assert!(held("ours-0").is_none());
        assert!(held("ours-1").is_some());
        assert!(
            pages
                .stored(&two, "/work", "other", 1)
                .expect("held")
                .is_some()
        );
    }

    #[test]
    fn a_session_without_a_usable_id_or_folder_is_left_out() {
        assert!(session(&json!({"sessionId": " padded", "cwd": "/work"})).is_none());
        assert!(session(&json!({"sessionId": "kept", "cwd": "  "})).is_none());
        let kept = session(&json!({
            "sessionId": "kept",
            "cwd": "/work",
            "title": "  A title  ",
            "updatedAt": "",
            "additionalDirectories": ["/more", " "],
        }));
        assert_eq!(
            Value::Object(kept.expect("kept")),
            json!({
                "sessionId": "kept",
                "cwd": "/work",
                "additionalDirectories": ["/more"],
                "title": "A title",
                "updatedAt": null,
                "importedThreadId": null,
            })
        );
    }

    #[test]
    fn what_the_agent_says_no_to_is_told_in_upstreams_words() {
        let unknown = AcpError::request(METHOD_NOT_FOUND, "Method not found");
        let refusal = failure(Operation::Delete, &unknown);
        assert_eq!(refusal.wire()["reason"], "session_delete_unsupported");
        let signed_out = AcpError::request(AUTH_REQUIRED, "Authentication required");
        let refusal = failure(Operation::List, &signed_out);
        assert_eq!(refusal.wire()["reason"], "authentication_failed");
        let broken = AcpError::request(-32603, "disk full");
        let refusal = failure(Operation::Delete, &broken).wire();
        assert_eq!(refusal["message"], "Could not delete the ACP session.");
        assert_eq!(refusal["cause"]["name"], "AcpRequestError");
    }
}

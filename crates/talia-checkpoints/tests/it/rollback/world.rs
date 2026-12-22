//! What a recorded answer started from, and the services around a rollback.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::Want;
use talia_checkpoints::RollbackServices;
use talia_contracts::stored;
use talia_kernel::testing::{Call, FakeReads, FakeSession};
use talia_kernel::{
    Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher, FolderUser, KeyedLocks,
    PolicyAboveCeiling, PolicyResolver, ProjectFolders, ReadError, Reads, RecordFilter,
    ReleaseReason, SessionError, Sessions, ThreadGuard, ThreadRepositories, ThreadRepository,
    ThreadShells, ThreadTaskFolder, TurnHold,
};
use talia_model::*;
use talia_prims::UuidSource;
use talia_provider::*;

use crate::support::{Stored, records};

pub fn parse<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value:#}"))
}

/// The answer of a case, with `/workspace` where the test wants it.
pub fn answer(kind: &str, name: &str, workspace: &str) -> Value {
    let path = format!(
        "{}/tests/upstream/rollback/expected/{kind}/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text.replace("/workspace", workspace)).unwrap()
}

/// Every answer there is; a case without a test would go unnoticed.
pub fn names(kind: &str) -> Vec<String> {
    let folder = format!(
        "{}/tests/upstream/rollback/expected/{kind}",
        env!("CARGO_MANIFEST_DIR")
    );
    let files = std::fs::read_dir(folder).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names
        .map(|name| name.strip_suffix(".json").unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// Hands out the event ids upstream drew, in its order.
pub struct Drawn(Mutex<VecDeque<String>>);

impl Drawn {
    pub fn by(events: &Value) -> Self {
        let ids = events.as_array().into_iter().flatten().map(|event| {
            let id = event["id"].as_str().unwrap();
            id.strip_prefix("event:").unwrap().to_owned()
        });
        Self(Mutex::new(ids.collect()))
    }
}

impl UuidSource for Drawn {
    fn v4(&self) -> String {
        // Names of git's temporary index files.
        "unused-by-upstream".to_owned()
    }
    fn v7(&self) -> String {
        let next = self.0.lock().unwrap().pop_front();
        next.unwrap_or_else(|| "one more than upstream drew".to_owned())
    }
}

/// The threads of an answer. Who uses which folder is what upstream's three
/// reads answered; that `talia-reads` gives the same is shown there.
#[derive(Clone)]
pub struct Threads {
    pub all: Arc<Mutex<HashMap<ThreadId, ThreadRecords>>>,
    pub users: Option<Vec<FolderUser>>,
}

/// The result of upstream's read `method`.
fn result<'a>(answer: &'a Value, method: &str) -> Option<&'a Value> {
    let reads = answer["reads"].as_array()?;
    let read = reads.iter().find(|read| read["method"] == method)?;
    Some(&read["result"])
}

impl Threads {
    pub fn of(answer: &Value) -> Self {
        let before = answer["before"]["threads"].as_object().unwrap();
        let all = before
            .iter()
            .map(|(id, thread)| (parse(&json!(id)), records(thread)));
        let folders = |method: &str, thread: &Value| -> Vec<String> {
            let threads = result(answer, method).unwrap().as_array().unwrap();
            let rows = threads.iter().filter(|entry| entry[0] == *thread);
            let rows = rows.flat_map(|entry| entry[1].as_array().unwrap());
            rows.map(|row| row["cwd"].as_str().unwrap().to_owned())
                .collect()
        };
        let users = result(answer, "getRestoreIsolationThreads").map(|found| {
            let threads = found["threads"].as_array().unwrap().iter();
            let users = threads.map(|thread| FolderUser {
                thread_id: parse(&thread["id"]),
                project_id: parse(&thread["projectId"]),
                worktree_path: parse(&thread["worktreePath"]),
                parent_thread_id: parse(&thread["lineage"]["parentThreadId"]),
                is_subagent: thread["lineage"]["relationshipToParent"] == "subagent",
                other_folders: [
                    folders("getCheckpointScopeCwds", &thread["id"]),
                    folders("getLiveSessionCwds", &thread["id"]),
                ]
                .concat(),
            });
            users.collect()
        });
        Self {
            all: Arc::new(Mutex::new(all.collect())),
            users,
        }
    }

    pub fn change(&self, change: impl FnOnce(&mut ThreadRecords)) {
        let mut all = self.all.lock().unwrap();
        change(all.get_mut("thread:t").unwrap());
    }

    pub fn main(&self) -> ThreadRecords {
        self.all.lock().unwrap()["thread:t"].clone()
    }

    fn stored(&self, thread_id: &ThreadId) -> Result<Stored, ReadError> {
        let found = self.all.lock().unwrap().get(thread_id).cloned();
        let found = found.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
        Ok(Stored(Arc::new(Mutex::new(found))))
    }
}

#[async_trait]
impl Reads for Threads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let threads = self.all.lock().unwrap().clone();
        FakeReads { threads }.find_thread(thread_id).await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let stored = self.stored(thread_id)?;
        stored.thread_records(thread_id, fields, filter).await
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        panic!("a rollback reads no single item")
    }

    async fn folder_users(&self) -> Result<Vec<FolderUser>, ReadError> {
        let users = self.users.clone();
        Ok(users.expect("upstream did not look for other threads"))
    }
}

struct Shells(Vec<ThreadShell>);

#[async_trait]
impl ThreadShells for Shells {
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        let mut asked = ids.to_vec();
        asked.sort();
        let mut known: Vec<_> = self.0.iter().map(|shell| shell.id.clone()).collect();
        known.sort();
        assert_eq!(asked, known, "the peers upstream asked for");
        Ok(self.0.clone())
    }
}

struct Projects(String);

#[async_trait]
impl ProjectFolders for Projects {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok((project_id.as_str() == "project:p").then(|| self.0.clone()))
    }
}

/// A row of `task_folders`.
struct TaskFolder(Value);

#[async_trait]
impl ThreadRepositories for TaskFolder {
    async fn of_thread(
        &self,
        _: &ProjectId,
        _: Option<&str>,
    ) -> Result<Vec<ThreadRepository>, Cause> {
        panic!("a decision reads only what is recorded")
    }

    async fn task_folder(&self, worktree_path: &str) -> Result<Option<ThreadTaskFolder>, Cause> {
        assert_eq!(self.0["project_path"], worktree_path);
        let repositories = self.0["repositories_json"].as_str().unwrap();
        let repositories: Vec<Value> = serde_json::from_str(repositories).unwrap();
        let worktrees = repositories.iter().map(|it| parse(&it["worktreePath"]));
        Ok(Some(ThreadTaskFolder {
            project_is_worktree: self.0["project_is_worktree"] == 1,
            worktrees: worktrees.collect(),
        }))
    }
}

struct Adapter {
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
    capabilities: ProviderCapabilities,
}

#[async_trait]
impl ProviderAdapter for Adapter {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    async fn capabilities(&self) -> Result<ProviderCapabilities, AdapterError> {
        Ok(self.capabilities.clone())
    }
    async fn plan_selection_transition(
        &self,
        _current: &ModelSelection,
        _target: &ModelSelection,
        _session: &ProviderCapabilities,
    ) -> Result<SelectionTransition, AdapterError> {
        panic!("a rollback changes no model")
    }
    async fn open_session(&self, _input: OpenSession) -> Result<OpenAdapterSession, AdapterError> {
        panic!("a rollback asks the sessions")
    }
}

struct Catalog(HashMap<ProviderInstanceId, Arc<Adapter>>);

#[async_trait]
impl AdapterCatalog for Catalog {
    async fn get(&self, instance: &ProviderInstanceId) -> Option<Arc<dyn ProviderAdapter>> {
        let found = self.0.get(instance).cloned();
        found.map(|adapter| adapter as Arc<dyn ProviderAdapter>)
    }
    async fn list(&self) -> Vec<ProviderInstanceId> {
        self.0.keys().cloned().collect()
    }
}

/// The thread's own modes, unless the organisation forbids them.
struct Policy(Option<String>);

#[async_trait]
impl PolicyResolver for Policy {
    async fn resolve(
        &self,
        thread: &Thread,
        _selection: &ModelSelection,
        include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause> {
        assert!(include_workspace);
        if let Some(message) = &self.0 {
            return Err(Arc::new(PolicyAboveCeiling(message.clone())));
        }
        Ok(RuntimePolicy {
            runtime_mode: thread.runtime_mode,
            interaction_mode: thread.interaction_mode,
            cwd: thread.worktree_path.as_ref().map(ToString::to_string),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        })
    }
}

/// Why the session does not open, if it does not.
type OnOpen = Box<dyn Fn() -> Option<SessionError> + Send + Sync>;

/// One agent, whose conversation can go back.
pub struct Agent {
    /// Before the rollback.
    pub record: ProviderSession,
    pub thread: ProviderThread,
    pub session: Arc<FakeSession>,
    pub opened: Mutex<Vec<OpenSession>>,
    pub on_open: OnOpen,
}

impl Agent {
    /// A rollback leaves the record of its conversation as it is.
    pub fn new(record: ProviderSession, thread: ProviderThread) -> Self {
        let (session, _events, _receive) = FakeSession::new(record.clone(), thread.clone());
        Self {
            record,
            thread,
            session: Arc::new(session),
            opened: Mutex::default(),
            on_open: Box::new(|| None),
        }
    }

    /// What it was asked, as `StubAdapter` writes it down.
    pub fn calls(&self) -> Vec<Value> {
        let calls = self.session.calls().into_iter().map(|call| {
            let Call::RollbackThread(asked) = call else {
                panic!("not a rollback: {call:?}");
            };
            let opened = self.opened.lock().unwrap().last().unwrap().clone();
            let target = match asked.target {
                RollbackTarget::ThreadStart { checkpoint } => {
                    json!({ "type": "thread_start", "checkpointId": checkpoint, "appRunOrdinal": 0 })
                }
                RollbackTarget::Turn {
                    checkpoint,
                    run_ordinal,
                    turn,
                    message,
                } => {
                    let mut target = json!({
                        "type": "provider_turn",
                        "checkpointId": checkpoint,
                        "appRunOrdinal": run_ordinal,
                        "providerTurn": stored::to_value(&*turn).unwrap(),
                    });
                    if let Some(message) = message {
                        target["message"] = stored::to_value(&*message).unwrap();
                    }
                    target
                }
            };
            json!({
                "call": "rollbackThread",
                "instanceId": opened.model_selection.instance_id,
                "driver": asked.provider_thread.driver,
                "threadId": opened.thread_id,
                "providerThreadId": asked.provider_thread.id,
                "target": target,
                "turnCount": asked.turns.len(),
            })
        });
        calls.collect()
    }
}

#[async_trait]
impl Sessions for Agent {
    async fn open(&self, input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        self.opened.lock().unwrap().push(input);
        match (self.on_open)() {
            Some(error) => Err(error),
            None => Ok(self.session.clone()),
        }
    }
    async fn get(&self, _id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        panic!("a rollback opens its session")
    }
    async fn release(
        &self,
        _id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a rollback releases no session")
    }
    async fn detach(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _detail: Option<String>,
    ) -> Result<(), SessionError> {
        panic!("a rollback detaches no session")
    }
    async fn hold_for_turn(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_id: &ProviderThreadId,
        _run_ordinal: u64,
    ) -> TurnHold {
        TurnHold(None)
    }
    async fn turn_events(
        &self,
        _id: &ProviderSessionId,
        _provider_thread_ids: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        panic!("a rollback follows no turn")
    }
    async fn shutdown(&self) {}
}

type Meanwhile = Box<dyn FnOnce(&Threads) + Send>;

/// The lock, and the commands it was given. The first to take the lock finds
/// `meanwhile` already done.
pub struct Commands {
    locks: KeyedLocks<ThreadId>,
    threads: Threads,
    pub meanwhile: Mutex<Option<Meanwhile>>,
    pub sent: Mutex<Vec<Command>>,
}

impl Commands {
    pub fn new(threads: Threads) -> Self {
        Self {
            locks: KeyedLocks::default(),
            threads,
            meanwhile: Mutex::default(),
            sent: Mutex::default(),
        }
    }
}

#[async_trait]
impl Dispatcher for Commands {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        self.sent.lock().unwrap().push(command);
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        let guard = self.locks.thread(thread_id.clone()).await;
        if let Some(change) = self.meanwhile.lock().unwrap().take() {
            change(&self.threads);
        }
        guard
    }
}

/// The services around an answer. `forbidden`: what the organisation says to
/// the thread's modes.
pub fn services(
    answer: &Value,
    workspace: &str,
    agent: Option<Arc<Agent>>,
    forbidden: Option<String>,
) -> RollbackServices {
    let configured = answer["providers"].as_object().unwrap().iter();
    let adapters = configured.map(|(instance, config)| {
        let instance: ProviderInstanceId = parse(&json!(instance));
        let driver = config.get("driver").cloned();
        let adapter = Adapter {
            driver: parse(&driver.unwrap_or_else(|| json!(instance))),
            capabilities: parse(&config["capabilities"]),
            instance: instance.clone(),
        };
        (instance, Arc::new(adapter))
    });
    let peers = result(answer, "getRestoreIsolationThreads").map(|found| parse(&found["peers"]));
    RollbackServices {
        adapters: Want::ready(Arc::new(Catalog(adapters.collect())) as _),
        sessions: agent.map_or_else(Want::absent, |agent| Want::ready(agent as _)),
        policy: Want::ready(Arc::new(Policy(forbidden)) as _),
        projects: Want::ready(Arc::new(Projects(workspace.to_owned())) as _),
        shells: Want::ready(Arc::new(Shells(peers.unwrap_or_default())) as _),
        imported: Want::absent(),
        repositories: match answer["before"]["tables"]["task_folders"].as_array() {
            Some(rows) => Want::ready(Arc::new(TaskFolder(rows[0].clone())) as _),
            None => Want::absent(),
        },
        leases: Want::absent(),
        worktrees: Want::absent(),
    }
}

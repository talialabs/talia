//! A folder as `tests/upstream/record.mjs` makes one, and the services of the
//! effect around it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{Need, RpcError, RpcRequest, Want};
use talia_checkpoints::{
    CaptureEffect, Checkpoints, Diffs, RefreshPorts, Refreshes, Services, SharedCheckpoints,
};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::testing::{CountingUuids, FakeReads, FakeSink, id};
use talia_kernel::{
    DelegationHooks, DispatchError, DispatchOptions, Dispatched, Dispatcher, EffectError,
    EffectHandler, EffectRequest, Env, KeyedLocks, PendingEffect, ReadError, Reads, RecordFilter,
    ThreadGuard,
};
use talia_model::*;
use talia_prims::ManualClock;
use tokio_util::sync::CancellationToken;

/// The request of a rewind that no server recorded.
pub const UNDO: &str = "command:undo";

const GITCONFIG: &str =
    "[user]\nname = Test\nemail = test@example.com\n[init]\ndefaultBranch = main\n";

/// A temporary directory with a home and the folder `repo`.
pub struct Place {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
}

impl Place {
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("talia-checkpoints-")
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("home")).unwrap();
        std::fs::write(root.join("home/.gitconfig"), GITCONFIG).unwrap();
        std::fs::create_dir(root.join("repo")).unwrap();
        Self { _dir: dir, root }
    }

    /// A repository with one commit.
    pub fn with_commit() -> Self {
        let place = Self::new();
        place.sh(
            "repo",
            "git init -q . && echo one > a.txt && git add -A && git commit -qm base",
        );
        place
    }

    pub fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// Nothing of the user's, and fixed dates.
    pub fn environment(&self) -> BTreeMap<OsString, OsString> {
        let set = [
            ("PATH", std::env::var_os("PATH").unwrap()),
            ("HOME", self.root.join("home").into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_AUTHOR_DATE", "1700000000 +0000".into()),
            ("GIT_COMMITTER_DATE", "1700000000 +0000".into()),
        ];
        set.map(|(name, value)| (name.into(), value)).into()
    }

    fn shell(&self, cwd: &Path, script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]).current_dir(cwd).env_clear();
        command.envs(self.environment()).stdin(Stdio::null());
        command
    }

    /// Drops the marks of undos that are done, if the folder is a repository.
    pub fn drop_marks(&self, folder: &Path) {
        let script = "git for-each-ref --format='delete %(refname)' | grep -- -done- \\
            | git update-ref --stdin 2>/dev/null || true";
        if folder.is_dir() {
            self.sh(folder.to_str().unwrap(), script);
        }
    }

    pub fn sh(&self, folder: &str, script: &str) {
        let script = format!("set -e\n{script}");
        let mut command = self.shell(&self.root.join(folder), &script);
        let done = command.output().unwrap();
        assert!(
            done.status.success(),
            "{script}\n{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    /// What is in the folder and its repository; `None` without the folder.
    pub fn files(&self, cwd: &Path) -> Option<String> {
        if !cwd.exists() {
            return None;
        }
        let script = include_str!("../../../talia-git/tests/upstream/snapshot.sh");
        let mut command = self.shell(cwd, script);
        let output = command.stderr(Stdio::null()).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        Some(text.replace(self.root.to_str().unwrap(), "$ROOT"))
    }

    /// `git` replaces the program, for a git that misbehaves.
    pub fn checkpoints(&self, env: &Env, git: Option<PathBuf>) -> Checkpoints {
        let mut settings = GitSettings::new(self.environment());
        settings.ceiling = Some(self.root.join("state"));
        if let Some(git) = git {
            settings.program = git;
        }
        Checkpoints::new(
            GitDriver::new(settings, Arc::clone(&env.uuids)).with_clock(Arc::clone(&env.clock)),
            env.clone(),
        )
    }
}

/// An `Env` and its clock.
pub fn env() -> (Env, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::at(0));
    let env = Env {
        clock: clock.clone(),
        uuids: Arc::new(CountingUuids::default()),
    };
    (env, clock)
}

fn list<T: DeserializeOwned>(records: &Value, name: &str) -> Vec<T> {
    let found = records.get(name).cloned().unwrap_or(Value::Array(vec![]));
    serde_json::from_value(found).unwrap()
}

/// The records of a thread as upstream's projection gives them.
pub fn records(json: &Value) -> ThreadRecords {
    let thread = serde_json::from_value(json["thread"].clone()).unwrap();
    ThreadRecords {
        runs: list(json, "runs"),
        attempts: list(json, "attempts"),
        nodes: list(json, "nodes"),
        subagents: list(json, "subagents"),
        provider_sessions: list(json, "providerSessions"),
        provider_threads: list(json, "providerThreads"),
        provider_turns: list(json, "providerTurns"),
        messages: list(json, "messages"),
        plans: list(json, "plans"),
        turn_items: list(json, "turnItems"),
        checkpoint_scopes: list(json, "checkpointScopes"),
        checkpoints: list(json, "checkpoints"),
        context_handoffs: list(json, "contextHandoffs"),
        ..ThreadRecords::of(thread)
    }
}

/// [`FakeReads`] with the filters the effects use.
#[derive(Clone)]
pub struct Stored(pub Arc<Mutex<ThreadRecords>>);

fn json(value: &impl serde::Serialize, field: &str) -> Value {
    serde_json::to_value(value).unwrap()[field].clone()
}

#[async_trait]
impl Reads for Stored {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let all = self.0.lock().unwrap().clone();
        FakeReads::with(all).find_thread(thread_id).await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let all = self.0.lock().unwrap().clone();
        let reads = FakeReads::with(all);
        let mut found = reads
            .thread_records(thread_id, fields, RecordFilter::default())
            .await?;
        let known = RecordFilter {
            run_ids: filter.run_ids.clone(),
            node_ids: filter.node_ids.clone(),
            message_ids: filter.message_ids.clone(),
            subagent_ids: filter.subagent_ids.clone(),
            provider_thread_ids: filter.provider_thread_ids.clone(),
            checkpoint_ids: filter.checkpoint_ids.clone(),
            turn_item_types: filter.turn_item_types.clone(),
            turn_item_statuses: filter.turn_item_statuses.clone(),
            turn_item_run_ids: filter.turn_item_run_ids.clone(),
            ..RecordFilter::default()
        };
        assert_eq!(known, filter, "a filter these tests do not know");
        if let Some(ids) = &filter.message_ids {
            found.messages.retain(|it| ids.contains(&it.id));
        }
        if let Some(ids) = &filter.subagent_ids {
            found.subagents.retain(|it| ids.contains(&it.id));
        }
        if let Some(ids) = &filter.run_ids {
            found.runs.retain(|run| ids.contains(&run.id));
        }
        if let Some(ids) = &filter.node_ids {
            found.nodes.retain(|node| ids.contains(&node.id));
        }
        if let Some(ids) = &filter.provider_thread_ids {
            found.provider_threads.retain(|it| ids.contains(&it.id));
        }
        if let Some(ids) = &filter.checkpoint_ids {
            found.checkpoints.retain(|it| ids.contains(&it.id));
        }
        let text = |item: &TurnItem, field| json(item, field).as_str().unwrap().to_owned();
        if let Some(types) = &filter.turn_item_types {
            found
                .turn_items
                .retain(|item| types.contains(&&*text(item, "type")));
        }
        if let Some(statuses) = &filter.turn_item_statuses {
            found
                .turn_items
                .retain(|item| statuses.contains(&&*text(item, "status")));
        }
        if let Some(runs) = &filter.turn_item_run_ids {
            let runs = serde_json::to_value(runs).unwrap();
            let runs = runs.as_array().unwrap();
            found
                .turn_items
                .retain(|item| runs.contains(&json(item, "runId")));
        }
        Ok(found)
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let all = self.0.lock().unwrap().clone();
        FakeReads::with(all).turn_item(thread_id, item_id).await
    }
}

type Change = Box<dyn FnOnce(&mut ThreadRecords) + Send>;

/// Only the lock. The first to take it finds `before` already committed.
struct Locks {
    locks: KeyedLocks<ThreadId>,
    stored: Stored,
    before: Mutex<Option<Change>>,
}

#[async_trait]
impl Dispatcher for Locks {
    async fn dispatch(
        &self,
        _command: talia_model::Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        unreachable!("a capture dispatches no command")
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        let guard = self.locks.thread(thread_id.clone()).await;
        if let Some(change) = self.before.lock().unwrap().take() {
            change(&mut self.stored.0.lock().unwrap());
        }
        guard
    }
}

/// The effect with everything it needs.
pub struct Server {
    pub env: Env,
    pub checkpoints: Checkpoints,
    pub stored: Stored,
    pub sink: FakeSink,
    pub delegation: Want<dyn DelegationHooks>,
    pub refreshes: Refreshes,
    /// Committed by another command while git works.
    pub meanwhile: Option<Change>,
    pub cancel: CancellationToken,
}

impl Server {
    pub fn new(env: Env, checkpoints: Checkpoints, records: ThreadRecords) -> Self {
        Self {
            env,
            checkpoints,
            stored: Stored(Arc::new(Mutex::new(records))),
            sink: FakeSink::default(),
            delegation: Want::absent(),
            refreshes: Refreshes::new(RefreshPorts::default()),
            meanwhile: None,
            cancel: CancellationToken::new(),
        }
    }

    /// `getTurnDiff`, or `getFullThreadDiff` without a `fromTurnCount`.
    pub async fn diff(&self, input: Value) -> Result<Value, RpcError> {
        let shared = Arc::new(SharedCheckpoints::from(self.checkpoints.clone()));
        let diffs = Diffs::new(Need::ready(Arc::new(self.stored.clone()) as _), shared);
        if input.get("fromTurnCount").is_some() {
            let method = "orchestration.getTurnDiff";
            diffs.turns(RpcRequest::local(method, input)).await
        } else {
            let method = "orchestration.getFullThreadDiff";
            diffs.thread(RpcRequest::local(method, input)).await
        }
    }

    pub async fn capture(&mut self, run: &str, scope: &str) -> Result<(), EffectError> {
        let services = Services {
            env: Need::ready(Arc::new(self.env.clone())),
            reads: Need::ready(Arc::new(self.stored.clone()) as _),
            sink: Need::ready(Arc::new(self.sink.clone()) as _),
            dispatcher: Need::ready(Arc::new(Locks {
                locks: KeyedLocks::default(),
                stored: self.stored.clone(),
                before: Mutex::new(self.meanwhile.take()),
            }) as _),
            delegation: self.delegation.clone(),
            refreshes: self.refreshes.clone(),
        };
        let shared = Arc::new(SharedCheckpoints::from(self.checkpoints.clone()));
        let thread_id = self.stored.0.lock().unwrap().thread.id.clone();
        let effect = PendingEffect {
            id: format!("effect:checkpoint.capture:{run}"),
            command_id: id("command:test"),
            thread_id,
            request: EffectRequest::CheckpointCapture {
                run_id: id(run),
                scope_id: id(scope),
            },
            available_at: None,
        };
        CaptureEffect::new(services, shared)
            .execute(&effect, true, self.cancel.clone())
            .await
    }
}

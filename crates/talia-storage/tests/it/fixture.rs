//! A server with the cleanup and the real git part behind it, over a temporary
//! folder. Threads are rows with the thread as clients see it.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::future::BoxFuture;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{
    App, Feature, Need, Registry, RpcRequest, RpcSink, ServerOptions, SinkClosed, assemble,
};
use talia_git::checkpoint_ref;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    BranchHead, BranchPullRequest, BranchPullRequests, Cause, DispatchError, DispatchOptions,
    Dispatched, Dispatcher, Env, ImportedWork, KeyedLocks, Reactor, ReactorList, ReleaseReason,
    SessionError, Sessions, SettingsReader, TerminalActivity, ThreadGuard, ThreadShells, TurnHold,
    cause,
};
use talia_model::{ProviderSessionId, ProviderThreadId, ServerSettings, ThreadId, ThreadShell};
use talia_prims::clock::Sleep;
use talia_prims::{Clock, SystemClock};
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};
use talia_storage::StorageFeature;
use talia_store::{Options, Query as _, StateDir, Store};
use talia_vcs::VcsFeature;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::snapshots::Locks;

pub const DAY: i64 = 86_400_000;
const HOUR: Duration = Duration::from_secs(3600);
const SECONDS: Duration = Duration::from_secs(2);

/// Can be put ahead. An hour and a few seconds pass when told to, other long
/// waits never end.
pub struct Time {
    real: SystemClock,
    ahead: AtomicI64,
    pub hour: Notify,
    pub seconds: Notify,
}

struct Ticks(Arc<Time>);

impl Clock for Ticks {
    fn now_millis(&self) -> i64 {
        self.0.real.now_millis() + self.0.ahead.load(Ordering::Relaxed)
    }

    fn monotonic(&self) -> Duration {
        self.0.real.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        let time = Arc::clone(&self.0);
        match duration {
            HOUR => Box::pin(async move { time.hour.notified().await }),
            SECONDS => Box::pin(async move { time.seconds.notified().await }),
            long if long > Duration::from_secs(1) => Box::pin(std::future::pending()),
            _ => Box::pin(tokio::task::yield_now()),
        }
    }
}

struct Settings(watch::Sender<Arc<ServerSettings>>, Watched);

/// What a test does as soon as the cleanup holds a thread's lock, which is
/// between its look at the thread's log and the removal.
pub type OnLock = Box<dyn FnOnce() -> BoxFuture<'static, ()> + Send>;

/// Called each time the settings are read.
pub type OnRead = Box<dyn FnMut() + Send>;

#[derive(Clone, Default)]
struct Watched {
    lock: Arc<Mutex<Option<OnLock>>>,
    read: Arc<Mutex<Option<OnRead>>>,
}

struct Hooked(Locks, Watched);

#[async_trait]
impl Dispatcher for Hooked {
    async fn dispatch(
        &self,
        command: talia_model::Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        self.0.dispatch(command, options).await
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        let held = self.0.lock_thread(thread_id).await;
        let hook = self.1.lock.lock().expect("lock").take();
        if let Some(hook) = hook {
            hook().await;
        }
        held
    }
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        if let Some(read) = self.1.read.lock().expect("lock").as_mut() {
            read();
        }
        Arc::clone(&self.0.borrow())
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        let changes = self.0.subscribe();
        let next = |mut changes: watch::Receiver<_>| async move {
            changes.changed().await.ok()?;
            Some(((), changes))
        };
        futures_util::stream::unfold(changes, next).boxed()
    }
}

struct Shells(Store);

#[async_trait]
impl ThreadShells for Shells {
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        let mut found = Vec::new();
        for id in ids {
            let id = id.to_string();
            let read = self.0.read(move |conn| {
                let sql = "SELECT payload_json FROM orchestration_v2_projection_threads
                           WHERE thread_id = ?1 AND deleted_at IS NULL";
                let mut statement = conn.prepare(sql)?;
                let rows = statement.query_map([id], |row| row.get::<_, String>(0))?;
                Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
            });
            for payload in read.await.map_err(cause)? {
                found.push(serde_json::from_str(&payload).map_err(cause)?);
            }
        }
        Ok(found)
    }
}

/// Threads whose terminals run something, each with how often it is asked
/// before that starts.
#[derive(Default)]
pub struct Terminals {
    threads: Mutex<HashMap<String, u32>>,
    /// Where terminals are open that run nothing.
    pub idle: Mutex<Vec<PathBuf>>,
}

impl Terminals {
    pub fn run(&self, thread: &str, after: u32) {
        let mut threads = self.threads.lock().expect("lock");
        threads.insert(thread.to_owned(), after);
    }

    pub fn end(&self) {
        self.threads.lock().expect("lock").clear();
    }
}

struct Terminal(Arc<Terminals>);

#[async_trait]
impl TerminalActivity for Terminal {
    async fn has_active_subprocess(&self, thread: &ThreadId) -> bool {
        let mut threads = self.0.threads.lock().expect("lock");
        match threads.get_mut(thread.as_str()) {
            None => false,
            Some(0) => true,
            Some(left) => {
                *left -= 1;
                false
            }
        }
    }

    async fn is_open_in(&self, folders: &[PathBuf]) -> bool {
        let idle = self.0.idle.lock().expect("lock");
        let is_in = |place: &PathBuf| folders.iter().any(|folder| place.starts_with(folder));
        idle.iter().any(is_in)
    }
}

/// What the forge knows of branches: `{state, baseRef, headSha}`.
#[derive(Default)]
pub struct Forge(pub Mutex<HashMap<String, Value>>);

struct PullRequests(Arc<Forge>);

#[async_trait]
impl BranchPullRequests for PullRequests {
    /// As `talia-pull-requests` does, which has its own tests.
    async fn branch_pull_request(&self, head: BranchHead<'_>, _: bool) -> BranchPullRequest {
        let known = self.0.0.lock().expect("lock").get(head.branch).cloned();
        let Some(pr) = known else {
            return BranchPullRequest::default();
        };
        let args = ["-C", head.cwd, "rev-parse", "HEAD"];
        let here = Command::new("git").args(args).output().expect("git");
        let here = String::from_utf8_lossy(&here.stdout);
        let sha = pr["headSha"].as_str().unwrap_or_default().to_owned();
        BranchPullRequest {
            shipped: pr["state"] == "merged"
                && pr["baseRef"].as_str() == head.default_branch
                && here.trim() == sha,
            head_sha: Some(sha),
            pr: Some(pr),
            failed: false,
            failure: None,
        }
    }

    fn forget(&self, _: &str) {}
}

/// The session `live` runs, the others are only stored.
struct Agents;

#[async_trait]
impl Sessions for Agents {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!("no session is opened")
    }

    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        unreachable!("asking for a session is a use of it")
    }

    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!("no session is ended")
    }

    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!("no session is ended")
    }

    async fn is_live(&self, id: &ProviderSessionId) -> bool {
        id.as_str() == "live"
    }

    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        TurnHold(None)
    }

    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!("no turn runs")
    }

    async fn shutdown(&self) {}
}

/// Folders that another server has too, and threads named so.
struct Imported(PathBuf);

impl ImportedWork for Imported {
    fn has_thread(&self, thread: &ThreadId) -> bool {
        thread.as_str().starts_with("imported")
    }

    fn has_native_session(&self, _: &str) -> bool {
        false
    }

    fn has_folder(&self, folder: &Path) -> bool {
        folder.starts_with(&self.0)
    }
}

struct Around {
    store: Store,
    options: ServerOptions,
    settings: Mutex<Option<Settings>>,
    watched: Watched,
    locks: Arc<KeyedLocks<ThreadId>>,
    time: Arc<Time>,
    terminals: Arc<Terminals>,
    forge: Arc<Forge>,
    reactors: OnceLock<Need<ReactorList>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<ServerOptions>(Arc::new(self.options.clone()));
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(Ticks(Arc::clone(&self.time))),
            uuids: Arc::new(CountingUuids::default()),
        }));
        if let Some(settings) = self.settings.lock().expect("lock").take() {
            app.provides::<dyn SettingsReader>(Arc::new(settings));
        }
        app.provides::<dyn ThreadShells>(Arc::new(Shells(self.store.clone())));
        app.provides::<dyn TerminalActivity>(Arc::new(Terminal(Arc::clone(&self.terminals))));
        app.provides::<dyn Sessions>(Arc::new(Agents));
        app.provides::<dyn BranchPullRequests>(Arc::new(PullRequests(Arc::clone(&self.forge))));
        let locks = Locks(Arc::clone(&self.locks));
        app.provides::<dyn Dispatcher>(Arc::new(Hooked(locks, self.watched.clone())));
        let other = self.options.cwd.join("other");
        app.provides::<dyn ImportedWork>(Arc::new(Imported(other)));
        let _ = self.reactors.set({
            app.slot::<ReactorList>();
            app.needs::<ReactorList>()
        });
    }
}

pub struct Server {
    _directory: tempfile::TempDir,
    pub root: PathBuf,
    pub base: PathBuf,
    pub home: PathBuf,
    pub state: PathBuf,
    pub store: Store,
    pub app: Arc<App>,
    pub time: Arc<Time>,
    pub terminals: Arc<Terminals>,
    pub forge: Arc<Forge>,
    settings: watch::Sender<Arc<ServerSettings>>,
    watched: Watched,
    /// The threads' locks that the cleanup takes.
    pub locks: Arc<KeyedLocks<ThreadId>>,
    pub reactors: Vec<Arc<dyn Reactor>>,
    environment: HashMap<OsString, OsString>,
}

/// The settings with these for the cleanup.
pub fn rules(storage: Value) -> Value {
    json!({ "storageCleanup": storage })
}

impl Server {
    /// A project `repo` in `$ROOT/repo`.
    pub async fn new(settings: Value) -> Result<Self> {
        Self::with(settings, false).await
    }

    pub async fn with(settings: Value, dry_run: bool) -> Result<Self> {
        Self::over(settings, dry_run, |_| Ok(())).await
    }

    /// [`Self::with`], over what `prepare` puts into the state folder.
    pub async fn over(
        settings: Value,
        dry_run: bool,
        prepare: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let top = directory.path().canonicalize()?;
        let [root, base, home] = ["root", "base", "home"].map(|name| top.join(name));
        let state = base.join("userdata");
        for folder in [&root, &base, &home, &state] {
            std::fs::create_dir(folder)?;
        }
        // No program runs but those that a test puts here.
        let proc = top.join("proc");
        std::fs::create_dir_all(proc.join("self"))?;
        std::os::unix::fs::symlink("/", proc.join("self/cwd"))?;
        let config = home.join(".gitconfig");
        std::fs::write(
            &config,
            "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n",
        )?;
        let mut environment: HashMap<OsString, OsString> =
            [("GIT_CONFIG_NOSYSTEM", "1"), ("LANG", "C.UTF-8")]
                .map(|(name, value)| (name.into(), value.into()))
                .into();
        environment.insert("HOME".into(), home.clone().into());
        environment.insert("GIT_CONFIG_GLOBAL".into(), config.into());
        if let Some(path) = std::env::var_os("PATH") {
            environment.insert("PATH".into(), path);
        }
        prepare(&state)?;
        let store = Store::open(Options::new(StateDir::new(&state))).await?;
        let settings = watch::Sender::new(Arc::new(serde_json::from_value(settings)?));
        let time = Arc::new(Time {
            real: SystemClock::new(),
            ahead: AtomicI64::new(0),
            hour: Notify::new(),
            seconds: Notify::new(),
        });
        let watched = Watched::default();
        let around = Around {
            store: store.clone(),
            options: ServerOptions {
                host: None,
                port: 0,
                base_dir: base.clone(),
                state_dir: state.clone(),
                cwd: root.clone(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            settings: Mutex::new(Some(Settings(settings.clone(), watched.clone()))),
            watched: watched.clone(),
            locks: Arc::default(),
            time: Arc::clone(&time),
            terminals: Arc::default(),
            forge: Arc::default(),
            reactors: OnceLock::new(),
        };
        let git = VcsFeature::new(environment.clone()).with_processes(proc);
        let app = assemble(&[&around, &git, &StorageFeature { dry_run }])?;
        let reactors = around
            .reactors
            .get()
            .context("no reactors")?
            .get()
            .0
            .clone();
        let server = Self {
            _directory: directory,
            root,
            base,
            home,
            state,
            store,
            app: Arc::new(app),
            time,
            terminals: around.terminals,
            forge: around.forge,
            settings,
            watched,
            locks: Arc::clone(&around.locks),
            reactors,
            environment,
        };
        server.sh(
            "git init -q repo; cd repo; echo a > a; git add a; git commit -q -m one; \
             mkdir -p $BASE/worktrees/repo",
        )?;
        server
            .sql(
                "INSERT INTO projection_projects
                   (project_id, title, workspace_root, scripts_json, tracked_folders_json,
                    created_at, updated_at)
                 VALUES ('repo', 'repo', ?1, '[]', '[]', 'x', 'x')",
                &server.root.join("repo").to_string_lossy(),
            )
            .await?;
        Ok(server)
    }

    pub async fn sql(&self, sql: &str, value: &str) -> Result<()> {
        let (sql, value) = (sql.to_owned(), value.to_owned());
        let made = self.store.write(move |tx| tx.run(&sql, [value]));
        made.await
            .map_err(|error: talia_store::Error| error.into())
            .map(drop)
    }

    pub fn on_lock(&self, hook: OnLock) {
        *self.watched.lock.lock().expect("lock") = Some(hook);
    }

    pub fn on_read(&self) -> Arc<Mutex<Option<OnRead>>> {
        Arc::clone(&self.watched.read)
    }

    pub fn settings(&self) -> watch::Sender<Arc<ServerSettings>> {
        self.settings.clone()
    }

    pub fn set(&self, settings: Value) -> Result<()> {
        self.settings
            .send_replace(Arc::new(serde_json::from_value(settings)?));
        Ok(())
    }

    pub fn pass(&self, days: i64) {
        self.time.ahead.fetch_add(days * DAY, Ordering::Relaxed);
    }

    pub fn iso(&self, days_ago: i64) -> String {
        let now = Ticks(Arc::clone(&self.time)).now_millis() - days_ago * DAY;
        talia_prims::DateTimeUtc::from_millis(now)
            .expect("a date")
            .format_iso()
    }

    /// Where the worktree of that name is.
    pub fn at(&self, name: &str) -> PathBuf {
        self.base.join("worktrees/repo").join(name)
    }

    /// A finished thread, last used that many days ago, with a worktree of its
    /// own. `own` replaces fields of the thread.
    pub async fn thread(&self, id: &str, days_ago: i64, own: Value) -> Result<()> {
        let path = self.at(id);
        if own.get("worktreePath").is_none() {
            let path = path.to_string_lossy();
            self.sh(&format!("cd repo; git worktree add -q -b {id} {path}"))?;
        }
        let at = self.iso(days_ago);
        let mut shell = json!({
            "createdBy": "user", "creationSource": "web", "id": id, "projectId": "repo",
            "title": format!("Thread {id}"), "providerInstanceId": "claudeAgent",
            "modelSelection": { "instanceId": "claudeAgent", "model": "claude-haiku-4-5" },
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": id, "worktreePath": path,
            "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id },
            "forkedFrom": null, "activeProviderThreadId": null, "latestRunId": "run",
            "latestRunRequestedAt": at, "latestRunStartedAt": at, "latestRunCompletedAt": at,
            "activeRunId": null, "status": "completed", "pendingRuntimeRequest": null,
            "latestVisibleMessage": null, "latestUserMessageAt": at,
            "hasActionableProposedPlan": false, "itemCount": 0, "visibleItemCount": 0,
            "createdAt": at, "updatedAt": at, "archivedAt": null, "settledOverride": null,
            "settledAt": null, "snoozedUntil": null, "snoozedAt": null, "lastVisitedAt": null,
        });
        for (name, value) in own.as_object().into_iter().flatten() {
            shell[name] = value.clone();
        }
        let _: ThreadShell = serde_json::from_value(shell.clone())?;
        self.sql(
            "INSERT INTO orchestration_v2_projection_threads
               (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode,
                created_at, updated_at, payload_json)
             SELECT json_extract(?1, '$.id'), json_extract(?1, '$.projectId'), 'x', 'claudeAgent',
               'full-access', 'default', json_extract(?1, '$.createdAt'), 'x', ?1",
            &shell.to_string(),
        )
        .await
    }

    /// An undo snapshot of the thread, under the name this server gives and,
    /// for an imported one, also under the other server's.
    pub async fn snapshot(&self, thread: &str) -> Result<Vec<String>> {
        let scope = format!("scope:{thread}");
        let names = [
            checkpoint_ref(&scope, 0),
            checkpoint_ref(&format!("{scope}:imported"), 0),
        ];
        for name in &names {
            self.sh(&format!("git -C repo update-ref {name} HEAD"))?;
        }
        let payload = json!({ "cwd": self.at(thread) }).to_string();
        let made = self.store.write({
            let (thread, scope) = (thread.to_owned(), scope.clone());
            move |tx| {
                tx.run(
                    "INSERT INTO orchestration_v2_projection_checkpoint_scopes
                       (scope_id, thread_id, node_id, kind, ordinal_within_parent,
                        advances_app_run_count, created_at, payload_json)
                     VALUES (?2, ?1, 'node', 'root_run', 0, 1, 'x', ?3)",
                    [thread.clone(), scope.clone(), payload],
                )?;
                tx.run(
                    "INSERT INTO orchestration_v2_projection_checkpoints
                       (checkpoint_id, thread_id, scope_id, node_id, ordinal_within_scope, status,
                        captured_at, payload_json)
                     VALUES ('c:' || ?1, ?1, ?2, 'node', 0, 'ready', 'x', '{}')",
                    [thread, scope],
                )
            }
        });
        made.await
            .map_err(|error: talia_store::Error| anyhow::Error::from(error))?;
        Ok(names.into())
    }

    /// The refs in the repository and the scopes that have rows.
    pub async fn snapshots(&self) -> Result<(Vec<String>, Vec<String>)> {
        let args = [
            "-C",
            "repo",
            "for-each-ref",
            "--format=%(refname)",
            "refs/t3",
        ];
        let refs = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .output()?;
        let refs = String::from_utf8(refs.stdout)?;
        let read = self.store.read(|conn| {
            let mut statement = conn.prepare(
                "SELECT scope_id FROM orchestration_v2_projection_checkpoint_scopes ORDER BY 1",
            )?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<String>, _>>()?)
        });
        Ok((refs.lines().map(str::to_owned).collect(), read.await?))
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        let sql =
            "UPDATE orchestration_v2_projection_threads SET deleted_at = 'x' WHERE thread_id = ?1";
        self.sql(sql, id).await
    }

    pub fn is_there(&self, name: &str) -> bool {
        self.at(name).join("a").exists()
    }

    pub fn sh(&self, line: &str) -> Result<()> {
        self.output(line).map(drop)
    }

    pub fn output(&self, line: &str) -> Result<String> {
        let output = Command::new("/bin/bash")
            .args(["-euc", line])
            .current_dir(&self.root)
            .env_clear()
            .envs(&self.environment)
            .env("BASE", &self.base)
            .env("STATE", &self.state)
            .output()?;
        let said = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success(), "{line}: {said}");
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// "Delete now".
    pub async fn run(&self) -> Result<Value> {
        let request = RpcRequest::local("server.runStorageCleanup", json!({}));
        let report = self.app.rpc.call(request).await;
        report.map_err(|error| anyhow::anyhow!("{error:?}"))
    }

    /// The outcome and reason per thread or, without one, per path. Of a task in
    /// several repositories each checkout below the thread's folder has its own.
    pub async fn outcomes(&self) -> Result<HashMap<String, String>> {
        let report = self.run().await?;
        let entries = report["entries"].as_array().context("no entries")?;
        let said = |entry: &Value| {
            let named = ["threadId", "path", "kind"].map(|key| entry[key].as_str());
            let mut name = named
                .into_iter()
                .flatten()
                .next()
                .unwrap_or_default()
                .to_owned();
            if let (Some(_), Some(path)) = (named[0], named[1])
                && path.ends_with("/api")
            {
                name.push_str("/api");
            }
            let [outcome, reason] =
                ["outcome", "reason"].map(|key| entry[key].as_str().unwrap_or_default());
            (name, format!("{outcome}: {reason}"))
        };
        let names: HashSet<_> = entries.iter().map(|entry| said(entry).0).collect();
        ensure!(
            names.len() == entries.len(),
            "two entries for one: {report}"
        );
        Ok(entries.iter().map(said).collect())
    }

    pub async fn start(&self) -> Result<()> {
        for (_, _, hook) in &self.app.start {
            hook(CancellationToken::new())
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        for (_, hook) in &self.app.stop {
            hook().await.map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        Ok(())
    }

    /// The reports as a client follows them.
    pub fn reports(&self) -> Reports {
        let (items, seen) = watch::channel(Vec::new());
        let request = RpcRequest::local("server.getStorageCleanupReport", json!({}));
        let left = request.cancelled.clone();
        let app = Arc::clone(&self.app);
        tokio::spawn(async move { app.rpc.stream(request, &mut Items(items)).await });
        Reports {
            seen,
            _left: left.drop_guard(),
        }
    }
}

struct Items(watch::Sender<Vec<Value>>);

#[async_trait]
impl RpcSink for Items {
    async fn send(&mut self, mut items: Vec<Value>) -> Result<(), SinkClosed> {
        self.0.send_modify(|all| all.append(&mut items));
        Ok(())
    }
}

pub struct Reports {
    seen: watch::Receiver<Vec<Value>>,
    _left: tokio_util::sync::DropGuard,
}

impl Reports {
    /// Waits until so many were sent, and returns the last of them.
    pub async fn nth(&mut self, count: usize) -> Result<Value> {
        let seen = self.seen.wait_for(|all| all.len() >= count);
        let seen = tokio::time::timeout(Duration::from_secs(30), seen).await;
        Ok(seen.context("no such report")??[count - 1].clone())
    }
}

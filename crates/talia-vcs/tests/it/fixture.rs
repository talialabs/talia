//! A server with this crate's feature over a temporary folder, with the
//! environment that `upstream/record.sh` gives upstream's server.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use talia_app::{
    App, Feature, Registry, RpcError, RpcRequest, RpcSink, ServerOptions, SinkClosed, Want,
    assemble,
};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    BranchHead, BranchPullRequest, BranchPullRequests, Env, FolderLeases, ImportedWork,
    SettingsReader, ThreadFolders, ThreadRepositories, ThreadWorktrees, WorktreeCleanup,
    WorktreeLaunches, WorktreeRestore,
};
use talia_model::ThreadId;
use talia_prims::clock::Sleep;
use talia_prims::{Clock, SystemClock};
use talia_store::{Options, Query, StateDir, Store};
use talia_vcs::VcsFeature;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// What happens in the next pause between tries.
type Meanwhile = Arc<Mutex<Option<BoxFuture<'static, ()>>>>;

/// Pauses between tries end at once, and long waits (the next poll, a limit on
/// a command) never do.
struct Impatient(SystemClock, Meanwhile);

impl Clock for Impatient {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration > Duration::from_secs(1) {
            return Box::pin(std::future::pending());
        }
        if let Some(meanwhile) = self.1.lock().expect("lock").take() {
            return Box::pin(meanwhile);
        }
        Box::pin(tokio::task::yield_now())
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

/// As if the worktree `shared` had been imported from another server, whose home
/// is `other`, and every one called so among this server's own.
struct Shared(PathBuf);

impl ImportedWork for Shared {
    fn has_thread(&self, _: &ThreadId) -> bool {
        false
    }

    fn has_native_session(&self, _: &str) -> bool {
        false
    }

    fn has_folder(&self, folder: &Path) -> bool {
        self.0 == folder || folder.ends_with("worktrees/repo/shared")
    }

    fn home(&self) -> Option<PathBuf> {
        Some(self.0.with_file_name("other"))
    }
}

/// Branches below `merged/` have a pull request that was merged as it is. For
/// those below `unread/` the forge does not answer, and what was seen last says
/// the same.
struct PullRequests;

#[async_trait]
impl BranchPullRequests for PullRequests {
    async fn branch_pull_request(&self, head: BranchHead<'_>, _: bool) -> BranchPullRequest {
        let unread = head.branch.starts_with("unread/");
        BranchPullRequest {
            pr: unread.then(|| json!({ "state": "merged" })),
            shipped: unread || head.branch.starts_with("merged/"),
            head_sha: None,
            failed: unread,
        }
    }

    fn forget(&self, _: &str) {}
}

struct Around {
    store: Store,
    options: ServerOptions,
    settings: Arc<ServerSettings>,
    meanwhile: Meanwhile,
    restores: OnceLock<Want<dyn WorktreeRestore>>,
    cleanups: OnceLock<Want<dyn WorktreeCleanup>>,
    folders: OnceLock<Want<dyn ThreadFolders>>,
    repositories: OnceLock<Want<dyn ThreadRepositories>>,
    launches: OnceLock<Want<dyn WorktreeLaunches>>,
    handoffs: OnceLock<Want<dyn ThreadWorktrees>>,
    leases: OnceLock<Want<dyn FolderLeases>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<ServerOptions>(Arc::new(self.options.clone()));
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(Impatient(SystemClock::new(), Arc::clone(&self.meanwhile))),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn SettingsReader>(Arc::new(Settings(Arc::clone(&self.settings))));
        let shared = Shared(self.options.cwd.join("shared"));
        app.provides::<dyn ImportedWork>(Arc::new(shared));
        app.provides::<dyn BranchPullRequests>(Arc::new(PullRequests));
        let _ = self.restores.set(app.wants());
        let _ = self.cleanups.set(app.wants());
        let _ = self.folders.set(app.wants());
        let _ = self.repositories.set(app.wants());
        let _ = self.launches.set(app.wants());
        let _ = self.handoffs.set(app.wants());
        let _ = self.leases.set(app.wants());
    }
}

pub struct Server {
    /// Removed with the server.
    _directory: tempfile::TempDir,
    /// The folder that stands for `$ROOT`.
    pub root: String,
    /// For `$BASE`.
    pub base: String,
    pub home: PathBuf,
    pub meanwhile: Meanwhile,
    pub store: Store,
    pub restores: Arc<dyn WorktreeRestore>,
    pub cleanup: Arc<dyn WorktreeCleanup>,
    pub folders: Arc<dyn ThreadFolders>,
    pub repositories: Arc<dyn ThreadRepositories>,
    pub launches: Arc<dyn WorktreeLaunches>,
    pub handoffs: Arc<dyn ThreadWorktrees>,
    pub leases: Arc<dyn FolderLeases>,
    pub app: Arc<App>,
    environment: HashMap<OsString, OsString>,
}

impl Server {
    pub async fn new(settings: Value) -> Result<Self> {
        Self::with(settings, &[]).await
    }

    pub async fn with(settings: Value, variables: &[(&str, &str)]) -> Result<Self> {
        Self::beside(settings, variables, &[]).await
    }

    /// [`Self::with`], next to features of the test's own.
    pub async fn beside(
        settings: Value,
        variables: &[(&str, &str)],
        others: &[&dyn Feature],
    ) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let top = directory.path().canonicalize()?;
        let [root, base, home, state] =
            ["case", "base", "home", "state"].map(|name| top.join(name));
        for folder in [&root, &base, &home, &state] {
            std::fs::create_dir(folder)?;
        }
        let config = home.join(".gitconfig");
        std::fs::write(
            &config,
            "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n",
        )?;
        const DATE: &str = "2026-01-01T00:00:00Z";
        let mut environment: HashMap<OsString, OsString> = [
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_DATE", DATE),
            ("GIT_COMMITTER_DATE", DATE),
            ("LANG", "C.UTF-8"),
            ("TZ", "UTC"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .into();
        environment.insert("HOME".into(), home.clone().into());
        environment.insert("GIT_CONFIG_GLOBAL".into(), config.into());
        if let Some(path) = std::env::var_os("PATH") {
            environment.insert("PATH".into(), path);
        }
        let variables = variables.iter();
        environment.extend(variables.map(|(name, value)| (name.into(), value.into())));
        let store = Store::open(Options::new(StateDir::new(&state))).await?;
        let meanwhile = Meanwhile::default();
        let around = Around {
            store: store.clone(),
            options: ServerOptions {
                host: None,
                port: 0,
                base_dir: base.clone(),
                state_dir: state,
                cwd: root.clone(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            settings: Arc::new(serde_json::from_value(settings)?),
            meanwhile: Arc::clone(&meanwhile),
            restores: OnceLock::new(),
            cleanups: OnceLock::new(),
            folders: OnceLock::new(),
            repositories: OnceLock::new(),
            launches: OnceLock::new(),
            handoffs: OnceLock::new(),
            leases: OnceLock::new(),
        };
        let vcs = VcsFeature::new(environment.clone());
        let mut features: Vec<&dyn Feature> = vec![&around, &vcs];
        features.extend(others);
        let app = assemble(&features)?;
        let restores = around.restores.get().and_then(|it| it.get().cloned());
        let cleanup = around.cleanups.get().and_then(|it| it.get().cloned());
        let folders = around.folders.get().and_then(|it| it.get().cloned());
        let repositories = around.repositories.get().and_then(|it| it.get().cloned());
        let launches = around.launches.get().and_then(|it| it.get().cloned());
        let handoffs = around.handoffs.get().and_then(|it| it.get().cloned());
        let leases = around.leases.get().and_then(|it| it.get().cloned());
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        Ok(Self {
            _directory: directory,
            root: text(root),
            base: text(base),
            home,
            meanwhile,
            store,
            restores: restores.context("nothing restores worktrees")?,
            cleanup: cleanup.context("nothing cleans worktrees up")?,
            folders: folders.context("nothing knows the threads' folders")?,
            repositories: repositories.context("nothing knows the threads' repositories")?,
            launches: launches.context("nothing makes a launch's worktree")?,
            handoffs: handoffs.context("nothing moves a thread into a worktree")?,
            leases: leases.context("nothing keeps the users of a folder apart")?,
            app: Arc::new(app),
            environment,
        })
    }

    /// Runs what the server does once it is up, until the test ends.
    pub async fn start(&self) -> Result<()> {
        for (_, name, hook) in &self.app.start {
            let started = hook(CancellationToken::new()).await;
            started.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
        }
        Ok(())
    }

    /// A project in `$ROOT/<folder>`, titled by its id.
    pub async fn project(&self, id: &str, folder: &str, tracked: &Value) -> Result<()> {
        let (id, tracked) = (id.to_owned(), tracked.to_string());
        let root = format!("{}/{folder}", self.root);
        let made = self.store.write(move |tx| {
            tx.run(
                "INSERT INTO projection_projects
                   (project_id, title, workspace_root, scripts_json, tracked_folders_json,
                    created_at, updated_at)
                 VALUES (?1, ?1, ?2, '[]', ?3, 'x', 'x')",
                [id, root, tracked],
            )
        });
        made.await
            .map_err(|error: talia_store::Error| error.into())
            .map(drop)
    }

    /// A thread with one run, titled by its id.
    pub async fn thread(
        &self,
        id: &str,
        project: &str,
        worktree: Option<&str>,
        run: &str,
    ) -> Result<()> {
        add_thread(&self.store, id, project, worktree, run).await
    }

    /// Something done in a terminal.
    pub fn sh(&self, line: &str) -> Result<()> {
        self.output(line).map(drop)
    }

    /// What it printed.
    pub fn output(&self, line: &str) -> Result<String> {
        let output = Command::new("/bin/bash")
            .args(["-euc", line])
            .current_dir(&self.root)
            .env_clear()
            .envs(&self.environment)
            .output()?;
        let said = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success(), "{line}: {said}");
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The exit of a call as it goes over the wire, from a client that may
    /// run commands here.
    pub async fn call(&self, method: &str, payload: Value) -> Value {
        self.call_as(&["orchestration:operate"], method, payload)
            .await
    }

    /// [`Self::call`] by a session with these scopes.
    pub async fn call_as(&self, scopes: &[&str], method: &str, payload: Value) -> Value {
        let mut request = RpcRequest::local(method, payload);
        let session = Arc::make_mut(&mut request.session);
        session.scopes = scopes.iter().map(|scope| (*scope).to_owned()).collect();
        match self.app.rpc.call(request).await {
            Ok(value) => json!({ "_tag": "Success", "value": value }),
            Err(RpcError::Fail(error)) => {
                json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })
            }
            Err(error) => json!({ "_tag": "Failure", "cause": format!("{error:?}") }),
        }
    }

    pub fn subscribe(&self, method: &str, payload: Value) -> Subscription {
        let (items, seen) = watch::channel(Vec::new());
        let request = RpcRequest::local(method, payload);
        let left = request.cancelled.clone();
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            let mut sink = Items(items);
            let ended = app.rpc.stream(request, &mut sink).await;
            if let Err(error) = ended {
                sink.0.send_modify(|items| {
                    items.push(json!({ "_tag": "Failure", "cause": format!("{error:?}") }));
                });
            }
        });
        Subscription { seen, left }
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

/// Ends with the test's handle.
pub struct Subscription {
    pub seen: watch::Receiver<Vec<Value>>,
    left: CancellationToken,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.left.cancel();
    }
}

pub async fn add_thread(
    store: &Store,
    id: &str,
    project: &str,
    worktree: Option<&str>,
    run: &str,
) -> Result<()> {
    let payload = json!({ "title": id, "projectId": project, "worktreePath": worktree });
    let [id, project, run] = [id, project, run].map(str::to_owned);
    let made = store.write(move |tx| {
        tx.run(
            "INSERT INTO orchestration_v2_projection_threads
               (thread_id, project_id, title, default_provider, runtime_mode,
                interaction_mode, created_at, updated_at, payload_json)
             VALUES (?1, ?2, ?1, 'claudeAgent', 'full-access', 'default', 'x', 'x', ?3)",
            [&id, &project, &payload.to_string()],
        )?;
        tx.run(
            "INSERT INTO orchestration_v2_projection_runs
               (run_id, thread_id, ordinal, provider, status, requested_at, payload_json)
             VALUES (?1 || ':run', ?1, 1, 'claudeAgent', ?2, 'x', '{}')",
            [id, run],
        )
    });
    made.await
        .map_err(|error: talia_store::Error| error.into())
        .map(drop)
}

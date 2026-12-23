//! A server with this crate's feature over a temporary folder, with the
//! environment that `upstream/record.sh` gives upstream's server.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use serde_json::{Map, Value, json};
use talia_app::{
    App, ClientSession, Feature, Registry, RpcError, RpcRequest, RpcSink, ServerOptions, assemble,
};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_contracts::ServerSettings;
use talia_git_actions::GitActionsFeature;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, ModelQuestion, SettingsReader, SourceControlModel};
use talia_prims::SystemClock;
use talia_pull_requests::{Http, PullRequestsFeature, Tools};
use talia_reads::ReadsFeature;
use talia_store::{Options, Query, StateDir, Store};
use talia_vcs::VcsFeature;

use crate::github::{self, GitHub};

struct Settings(Mutex<Arc<ServerSettings>>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Around {
    store: Store,
    options: ServerOptions,
    settings: Arc<Settings>,
    /// Where the model below notes what it is asked, when there is one.
    model: Option<PathBuf>,
}

/// The model as `record.mjs` scripts `claude`: it notes each question in
/// `asked` and answers from `answer`, or with `Parity <name>` for each field.
struct Scripted(PathBuf);

#[async_trait]
impl SourceControlModel for Scripted {
    /// The recordings' writer is the scripted `claude`.
    fn claude_writes(&self, _: Option<&str>) -> bool {
        true
    }

    async fn ask(&self, question: ModelQuestion) -> Result<Value, String> {
        let asked = format!("{}\n{}\n---\n", question.schema, question.prompt);
        let text = |error: std::io::Error| error.to_string();
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.0.join("asked"));
        file.and_then(|mut file| file.write_all(asked.as_bytes()))
            .map_err(text)?;
        if let Ok(answer) = std::fs::read_to_string(self.0.join("answer")) {
            return serde_json::from_str(&answer).map_err(|error| error.to_string());
        }
        let schema: Value =
            serde_json::from_str(question.schema).map_err(|error| error.to_string())?;
        let fields = schema["properties"].as_object().into_iter().flatten();
        Ok(fields
            .map(|(name, _)| (name.clone(), json!(format!("Parity {name}"))))
            .collect::<Map<_, _>>()
            .into())
    }
}

/// The pull requests' routes want one; no client connects here.
struct NoClients;

#[async_trait]
impl SessionCheck for NoClients {
    async fn authenticate(&self, _: &Parts) -> Result<ClientSession, Response> {
        panic!("no client connects here")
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
        panic!("no client connects here")
    }
    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        panic!("no client connects here")
    }
    async fn connected(&self, _: &ClientSession) -> Connection {
        panic!("no client connects here")
    }
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<dyn SessionCheck>(Arc::new(NoClients));
        app.provides::<ServerOptions>(Arc::new(self.options.clone()));
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(SystemClock::new()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn SettingsReader>(Arc::clone(&self.settings) as Arc<dyn SettingsReader>);
        if let Some(root) = &self.model {
            app.provides::<dyn SourceControlModel>(Arc::new(Scripted(root.clone())));
        }
    }
}

pub struct Server {
    /// Removed with the server.
    _directory: tempfile::TempDir,
    /// The folder that stands for `$ROOT`.
    pub root: String,
    /// For `$BASE`.
    pub base: String,
    pub store: Store,
    app: App,
    settings: Arc<Settings>,
    environment: HashMap<OsString, OsString>,
    /// Serves while the server lives.
    _github: GitHub,
}

impl Server {
    pub async fn new() -> Result<Self> {
        Self::with(&[]).await
    }

    /// With `others` beside this crate's feature.
    pub async fn with(others: &[&dyn Feature]) -> Result<Self> {
        Self::build(others, false, false, false).await
    }

    /// As the recordings have it, with the scripted model, and `gh` signed in
    /// to a GitHub of our own when the case has one.
    /// `vcs` adds what looks after checkouts, for the cases that need worktrees.
    pub async fn scripted(has_gh: bool, vcs: bool) -> Result<Self> {
        Self::build(&[], true, has_gh, vcs).await
    }

    /// The same, signed in to a GitHub of our own, with `others` beside it.
    pub async fn with_github(others: &[&dyn Feature]) -> Result<Self> {
        Self::build(others, true, true, false).await
    }

    /// The same as `with_github`, with `variables` in the environment too.
    pub async fn with_environment(
        others: &[&dyn Feature],
        variables: &[(&str, &str)],
    ) -> Result<Self> {
        Self::build_with(others, true, true, false, variables, None).await
    }

    /// The same as `with_github` with checkouts, and `GitCafe` answered by
    /// `http` with the token `tools` give.
    pub async fn with_hosted(
        others: &[&dyn Feature],
        http: Arc<dyn Http>,
        tools: Arc<dyn Tools>,
    ) -> Result<Self> {
        let hosted = Some((http, tools));
        Self::build_with(others, true, true, false, &[], hosted).await
    }

    async fn build(others: &[&dyn Feature], model: bool, has_gh: bool, vcs: bool) -> Result<Self> {
        Self::build_with(others, model, has_gh, vcs, &[], None).await
    }

    async fn build_with(
        others: &[&dyn Feature],
        model: bool,
        has_gh: bool,
        vcs: bool,
        variables: &[(&str, &str)],
        hosted: Option<(Arc<dyn Http>, Arc<dyn Tools>)>,
    ) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let top = directory.path().canonicalize()?;
        let [root, base, home, project, scratch] =
            ["case", "base", "home", "project", "tmp"].map(|name| top.join(name));
        let state = base.join("userdata");
        for folder in [&root, &base, &home, &project, &scratch, &state] {
            std::fs::create_dir(folder)?;
        }
        let config = home.join(".gitconfig");
        std::fs::write(
            &config,
            "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n\
             [commit]\n\tgpgsign = false\n",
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
        environment.insert("HOME".into(), home.into());
        environment.insert("GIT_CONFIG_GLOBAL".into(), config.into());
        environment.insert("TMPDIR".into(), scratch.into());
        // As `record.sh`'s sandbox has it: no `gh` of the machine running this,
        // and no `ssh` that leaves it. Nothing else of its `PATH` either.
        let bin = top.join("bin");
        std::fs::create_dir(&bin)?;
        github::write_no_ssh(&bin)?;
        if has_gh {
            github::write_gh(&bin, &root)?;
        }
        link_tools(&bin)?;
        environment.insert("PATH".into(), bin.into());
        for (name, value) in variables {
            environment.insert(name.into(), value.into());
        }
        let github = GitHub::serve(root.clone()).await?;
        let store = Store::open(Options::new(StateDir::new(&state))).await?;
        let defaults: ServerSettings = serde_json::from_value(json!({}))?;
        let settings = Arc::new(Settings(Mutex::new(Arc::new(defaults))));
        let around = Around {
            store: store.clone(),
            options: ServerOptions {
                host: None,
                port: 0,
                base_dir: base.clone(),
                state_dir: state,
                cwd: project,
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            settings: Arc::clone(&settings),
            model: model.then(|| root.clone()),
        };
        let actions = GitActionsFeature::new(environment.clone());
        let mut requests =
            PullRequestsFeature::new(environment.clone()).with_endpoints(github.endpoints());
        if let Some((http, tools)) = hosted {
            requests = requests.with_hosted_stand(http, tools);
        }
        let mut features: Vec<&dyn Feature> = vec![&around, &actions, &ReadsFeature, &requests];
        features.extend(others);
        let checkouts = VcsFeature::new(environment.clone());
        if vcs {
            features.push(&checkouts);
        }
        let app = assemble(&features)?;
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        Ok(Self {
            settings,
            _directory: directory,
            root: text(root),
            base: text(base),
            store,
            app,
            environment,
            _github: github,
        })
    }

    /// `server.updateSettings` with whole values.
    pub fn set(&self, patch: &Value) -> Result<()> {
        let mut settings = self
            .settings
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut whole = serde_json::to_value(&**settings)?;
        if let (Some(whole), Value::Object(patch)) = (whole.as_object_mut(), patch.clone()) {
            whole.extend(patch);
        }
        *settings = Arc::new(serde_json::from_value(whole)?);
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

    /// An idle thread, titled by its id.
    pub async fn thread(&self, id: &str, project: &str, worktree: Option<&str>) -> Result<()> {
        let model = json!({ "instanceId": "claudeAgent", "model": "claude-haiku-4-5" });
        let lineage = json!({
            "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id,
        });
        let at = "2026-01-01T00:00:00.000Z";
        let payload = json!({
            "createdBy": "user", "creationSource": "web", "id": id, "projectId": project,
            "title": id, "providerInstanceId": "claudeAgent", "modelSelection": model,
            "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
            "worktreePath": worktree, "activeProviderThreadId": null, "lineage": lineage,
            "forkedFrom": null, "createdAt": at, "updatedAt": at, "archivedAt": null,
            "settledOverride": null, "settledAt": null, "deletedAt": null,
        });
        let [id, project] = [id, project].map(str::to_owned);
        let made = self.store.write(move |tx| {
            tx.run(
                "INSERT INTO orchestration_v2_projection_threads
                   (thread_id, project_id, title, default_provider, runtime_mode,
                    interaction_mode, created_at, updated_at, payload_json)
                 VALUES (?1, ?2, ?1, 'claudeAgent', 'full-access', 'default', 'x', 'x', ?3)",
                [id, project, payload.to_string()],
            )
        });
        made.await
            .map_err(|error: talia_store::Error| error.into())
            .map(drop)
    }

    /// Something done in a terminal; what it printed.
    pub fn sh(&self, line: &str) -> Result<String> {
        // The cases are a Linux machine's: their `sed` is GNU's.
        let line = if cfg!(target_os = "macos") {
            &line.replace("sed -i ", "sed -i '' ")
        } else {
            line
        };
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

    /// The exit of a call as it goes over the wire.
    pub async fn call(&self, method: &str, payload: Value) -> Value {
        exit(self.app.rpc.call(RpcRequest::local(method, payload)).await)
    }

    /// What `git.runStackedAction` streams, and how it ends.
    pub async fn run(&self, payload: Value) -> Value {
        let mut items: Vec<Value> = Vec::new();
        let ended = self.stream(payload, &mut items).await;
        json!({ "items": items, "exit": exit(ended.map(|()| Value::Null)) })
    }

    pub async fn stream(&self, payload: Value, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let request = RpcRequest::local("git.runStackedAction", payload);
        self.app.rpc.stream(request, sink).await
    }
}

/// What git, the cases and their hooks run.
const TOOLS: &[&str] = &[
    "basename", "bash", "cat", "chmod", "cp", "dirname", "echo", "env", "false", "find", "git",
    "grep", "head", "ln", "ls", "mkdir", "mkfifo", "mv", "paste", "patch", "printf", "rm", "sed",
    "seq", "sh", "sleep", "sort", "stat", "tail", "test", "touch", "tr", "true", "wc", "xargs",
];

/// Puts the system's `TOOLS` in `bin`, so that no other program of the machine
/// is found: one has a signed-out `gh` beside git, another has none.
fn link_tools(bin: &Path) -> Result<()> {
    for tool in TOOLS {
        let found = ["/usr/bin", "/bin"]
            .map(|folder| Path::new(folder).join(tool))
            .into_iter()
            .find(|path| path.exists())
            .with_context(|| format!("no {tool} on this machine"))?;
        std::os::unix::fs::symlink(found, bin.join(tool))?;
    }
    Ok(())
}

fn exit(result: Result<Value, RpcError>) -> Value {
    match result {
        Ok(value) => json!({ "_tag": "Success", "value": value }),
        Err(RpcError::Fail(error)) => {
            json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })
        }
        Err(error) => json!({ "_tag": "Failure", "cause": format!("{error:?}") }),
    }
}

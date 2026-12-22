//! A server with this crate's feature over a temporary folder, with the
//! environment that `upstream/record.sh` gives upstream's server.

use std::collections::HashMap;
use std::ffi::OsString;
use std::process::Command;
use std::sync::Arc;

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcError, RpcRequest, RpcSink, ServerOptions, assemble};
use talia_contracts::ServerSettings;
use talia_git_actions::GitActionsFeature;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, SettingsReader};
use talia_prims::SystemClock;
use talia_store::{Options, Query, StateDir, Store};

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

struct Around {
    store: Store,
    options: ServerOptions,
    settings: Arc<ServerSettings>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<ServerOptions>(Arc::new(self.options.clone()));
        app.provides::<Env>(Arc::new(Env {
            clock: Arc::new(SystemClock::new()),
            uuids: Arc::new(CountingUuids::default()),
        }));
        app.provides::<dyn SettingsReader>(Arc::new(Settings(Arc::clone(&self.settings))));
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
    environment: HashMap<OsString, OsString>,
}

impl Server {
    pub async fn new() -> Result<Self> {
        Self::with(&[]).await
    }

    /// With `others` beside this crate's feature.
    pub async fn with(others: &[&dyn Feature]) -> Result<Self> {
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
        // As `record.sh`'s sandbox has it: no `gh` of the person running this.
        environment.insert("PATH".into(), "/usr/bin:/bin".into());
        let store = Store::open(Options::new(StateDir::new(&state))).await?;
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
            settings: Arc::new(serde_json::from_value(json!({}))?),
        };
        let actions = GitActionsFeature::new(environment.clone());
        let mut features: Vec<&dyn Feature> = vec![&around, &actions];
        features.extend(others);
        let app = assemble(&features)?;
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        Ok(Self {
            _directory: directory,
            root: text(root),
            base: text(base),
            store,
            app,
            environment,
        })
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
    pub async fn thread(&self, id: &str, project: &str, worktree: &str) -> Result<()> {
        let payload = json!({ "title": id, "projectId": project, "worktreePath": worktree });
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

fn exit(result: Result<Value, RpcError>) -> Value {
    match result {
        Ok(value) => json!({ "_tag": "Success", "value": value }),
        Err(RpcError::Fail(error)) => {
            json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })
        }
        Err(error) => json!({ "_tag": "Failure", "cause": format!("{error:?}") }),
    }
}

//! Whose names are listed, and that a list nobody gives is no empty one.
//! Every name here is made up.
#![allow(clippy::unwrap_used)]

use std::process::Command;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Map, Value, json};
use talia_app::{Environment, HookError, Need, ServerOptions, Want};
use talia_contracts::{OrchestrationProjectShell, ProviderInstanceId};
use talia_kernel::{
    AgentCaller, AgentToolFailure, Cause, LinkedCall, LinkedEnvironment, LinkedEnvironments,
    PrivateNames as _, ProviderSnapshot, ProviderSnapshots,
};
use talia_report_names::Names;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::{Error, Options, StateDir, Store};

struct Here;

#[async_trait]
impl ProjectShells for Here {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        let at = "2026-01-01T00:00:00.000Z";
        let project = json!({
            "id": "p", "title": "Rocket Launchpad", "workspaceRoot": "/srv/acme/rocket",
            "repositoryIdentity": {
                "canonicalKey": "github.com/hooli/rocket", "owner": "hooli", "name": "rocket",
                "locator": {
                    "source": "git-remote", "remoteName": "origin",
                    "remoteUrl": "git@github.com:hooli/rocket.git",
                },
            },
            "defaultModelSelection": null, "scripts": [], "createdAt": at, "updatedAt": at,
        });
        Ok(vec![serde_json::from_value(project).unwrap()])
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(futures_util::stream::empty())
    }
}

#[async_trait]
impl ProviderSnapshots for Here {
    fn current(&self) -> Vec<ProviderSnapshot> {
        let row = json!({
            "instanceId": "claude-fogg", "driver": "claudeAgent", "displayName": "Fogg at work",
            "enabled": true, "installed": true, "version": null, "status": "ready",
            "auth": { "status": "authenticated", "email": "fogg@globex.example" },
            "checkedAt": "2026-01-01T00:00:00.000Z", "models": [],
        });
        vec![serde_json::from_value(row).unwrap()]
    }

    async fn refresh(&self, _instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        self.current()
    }
}

#[async_trait]
impl Environment for Here {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(json!({ "environmentId": "e", "label": "workhorse" }))
    }
}

fn no<T>() -> Result<T, AgentToolFailure> {
    Err(AgentToolFailure {
        code: "orchestration_error",
        message: "the links cannot be read".to_owned(),
    })
}

/// The links, or that they cannot be read.
struct Links(bool);

#[async_trait]
impl LinkedEnvironments for Links {
    async fn call(&self, _: LinkedCall) -> Result<Value, AgentToolFailure> {
        no()
    }

    async fn list(&self) -> Result<Vec<Value>, AgentToolFailure> {
        match self.0 {
            true => Ok(vec![json!({ "label": "attic" })]),
            false => no(),
        }
    }

    async fn find(&self, _: &str) -> Result<Option<LinkedEnvironment>, AgentToolFailure> {
        no()
    }

    async fn waits_by_run(&self, _: &str) -> Result<bool, AgentToolFailure> {
        no()
    }

    async fn unlink(&self, _: &str) -> Result<Value, AgentToolFailure> {
        no()
    }

    async fn ask_for_link(
        &self,
        _: &AgentCaller,
        _: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        no()
    }
}

/// A server with two threads, one of them deleted, and a git that knows its user.
async fn server() -> (tempfile::TempDir, Names) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_owned();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Phileas Fogg"],
        &["config", "user.email", "phil@hooli.example"],
    ] {
        let ran = Command::new("git").args(args).current_dir(&path).status();
        assert!(ran.unwrap().success());
    }
    let store = Store::open(Options::new(StateDir::new(&path)))
        .await
        .unwrap();
    let written = store.write(|tx| -> Result<(), Error> {
        for (id, title, deleted, payload) in [
            (
                "one",
                "The invoices of March",
                None,
                json!({ "branch": "feat/secret-engine" }),
            ),
            (
                "two",
                "Passepartout",
                Some("x"),
                json!({ "worktreePath": "/srv/wt/balloon" }),
            ),
            ("three", "Test", None, json!({ "branch": null })),
            ("four", "New thread", None, json!({})),
            ("report-box:5", "Report of a grey button", None, json!({})),
        ] {
            tx.execute(
                "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, \
                 default_provider, runtime_mode, interaction_mode, created_at, updated_at, \
                 deleted_at, payload_json) \
                 VALUES (?1, 'p', ?2, 'codex', 'full-access', 'default', 'x', 'x', ?3, ?4)",
                (id, title, deleted, payload.to_string()),
            )?;
        }
        tx.execute(
            "INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json, \
             created_at, updated_at, deleted_at) \
             VALUES ('gone', 'Nautilus', '/srv/nemo/engine-room', '[]', 'x', 'x', 'x')",
            (),
        )?;
        Ok(())
    });
    written.await.unwrap();
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: path.clone(),
        state_dir: path.clone(),
        cwd: path,
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    let names = Names {
        options: Need::ready(Arc::new(options)),
        store: Need::ready(Arc::new(store)),
        environment: Need::ready(Arc::new(Here)),
        projects: Want::ready(Arc::new(Here)),
        providers: Want::ready(Arc::new(Here)),
        linked: Want::ready(Arc::new(Links(true))),
    };
    (directory, names)
}

#[tokio::test]
async fn every_name_that_says_whose_it_is_is_listed() {
    let (_directory, names) = server().await;
    let names = names.names().await.unwrap();
    for name in [
        "Rocket Launchpad",
        "/srv/acme/rocket",
        "hooli/rocket",
        "hooli",
        "claude-fogg",
        "Fogg at work",
        "fogg@globex.example",
        "workhorse",
        "attic",
        "The invoices of March",
        "feat/secret-engine",
        // Of a thread that was deleted.
        "Passepartout",
        "/srv/wt/balloon",
        // A project that was deleted.
        "Nautilus",
        "/srv/nemo/engine-room",
        "Phileas Fogg",
        "Phileas",
        "phil@hooli.example",
        "phil",
    ] {
        assert!(names.iter().any(|it| it == name), "{name}: {names:?}");
    }
    // These would hold back every report that says "test" or "new thread".
    for title in ["Test", "New thread"] {
        assert!(!names.iter().any(|it| it == title), "{title}");
    }
}

#[tokio::test]
async fn a_list_that_is_missing_is_no_empty_one() {
    let (_directory, mut names) = server().await;
    names.linked = Want::ready(Arc::new(Links(false)));
    assert!(names.names().await.is_err());
    names.linked = Want::absent();
    assert!(names.names().await.is_err());
    names.linked = Want::ready(Arc::new(Links(true)));
    assert!(names.names().await.is_ok());
    names.providers = Want::absent();
    assert!(names.names().await.is_err());
    names.providers = Want::ready(Arc::new(Here));
    names.projects = Want::absent();
    assert!(names.names().await.is_err());
}

//! A worktree is read again by the providers once its setup script has written
//! into it (`rescanWorkspace`). The launch's half of that is scenario
//! `74-setup-skills`.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use futures_util::StreamExt as _;
use futures_util::stream::{self, BoxStream};
use serde_json::json;
use talia_app::{Feature, Registry};
use talia_kernel::testing::FakeReads;
use talia_kernel::{
    Cause, MayWrite, ProviderSnapshot, ProviderSnapshots, Reads, ScriptShell, ScriptTerminal,
    ScriptTerminals, ShellEvent,
};
use talia_model::{ProviderInstanceId, ThreadRecords};
use talia_store::Query as _;

use crate::fixture::Server;
use crate::restore::thread_at;

/// The folders the providers were told to read again.
#[derive(Clone, Default)]
struct Read(Arc<Mutex<Vec<String>>>);

impl Read {
    fn folders(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ProviderSnapshots for Read {
    fn current(&self) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    async fn refresh(&self, _: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    fn rescan_workspace(&self, cwd: &str) {
        let mut folders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        folders.push(cwd.to_owned());
    }
}

/// Terminals whose shell is over as soon as it opens.
struct Over;

#[async_trait]
impl ScriptTerminals for Over {
    async fn open(&self, _: ScriptTerminal) -> Result<Option<ScriptShell>, Cause> {
        let shell = "/bin/sh".to_owned();
        Ok(Some(ScriptShell { pid: 1, shell }))
    }

    fn watch(&self, _: &str, _: &str) -> BoxStream<'static, ShellEvent> {
        let exited = ShellEvent::Exited {
            code: Some(1),
            signal: None,
        };
        stream::iter([exited]).boxed()
    }

    async fn write(
        &self,
        _: &str,
        _: &str,
        _: String,
        _: Option<i32>,
        _: Option<MayWrite>,
    ) -> Result<bool, Cause> {
        Ok(false)
    }

    async fn close(&self, _: &str, _: &str, _: Option<i32>) -> Result<(), Cause> {
        Ok(())
    }

    async fn delete(&self, _: &str, _: &str) -> Result<(), Cause> {
        Ok(())
    }

    async fn close_idle(&self, _: &str, _: &str, _: Option<i32>) {}
}

impl Feature for Read {
    fn name(&self) -> &'static str {
        "read"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ProviderSnapshots>(Arc::new(self.clone()));
        app.provides::<dyn ScriptTerminals>(Arc::new(Over));
        // Who may run a project's commands is read from the thread.
        if let Ok(thread) = thread_at("project", Some("one"), "/anywhere") {
            let reads = FakeReads::with(ThreadRecords::of(thread));
            app.provides::<dyn Reads>(Arc::new(reads));
        }
    }
}

/// Restores a worktree of a project with a setup script and runs the script:
/// what the set up answered, what was read again and the worktree.
async fn set_up(held: bool) -> Result<(Result<bool, String>, Read, String)> {
    let read = Read::default();
    let server = Server::beside(json!({}), &[], &[&read]).await?;
    server.sh(
        "git init -q repo; git -C repo commit -q --allow-empty -m one; git -C repo branch one",
    )?;
    server.project("project", "repo", &json!([])).await?;
    let script = json!([{
        "id": "setup", "name": "Setup", "command": "true", "icon": "configure",
        "runOnWorktreeCreate": true, "async": !held,
    }]);
    let written = server.store.write(move |tx| {
        tx.run(
            "UPDATE projection_projects SET scripts_json = ?1",
            [script.to_string()],
        )
    });
    written
        .await
        .map_err(|error: talia_store::Error| anyhow!("{error}"))?;

    let worktree = format!("{}/other/worktrees/repo/one", server.root);
    let thread = thread_at("project", Some("one"), &worktree)?;
    let restored = server.restores.restore(&thread).await;
    restored.map_err(|error| anyhow!("{error}"))?;
    let answered = server.restores.set_up(&thread).await;
    // A script the agent does not wait for ends by itself.
    tokio::time::timeout(Duration::from_secs(60), async {
        while read.folders().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok((answered.map_err(|error| error.to_string()), read, worktree))
}

#[tokio::test]
async fn a_restored_worktree_is_read_again_after_a_script_the_agent_waits_for() -> Result<()> {
    let (answered, read, worktree) = set_up(true).await?;
    // It failed, and may have written before that.
    assert!(answered.is_err(), "{answered:?}");
    assert_eq!(read.folders(), [worktree]);
    Ok(())
}

#[tokio::test]
async fn a_restored_worktree_is_read_again_after_a_script_beside_the_agent() -> Result<()> {
    let (answered, read, worktree) = set_up(false).await?;
    assert_eq!(answered, Ok(true));
    assert_eq!(read.folders(), [worktree]);
    Ok(())
}

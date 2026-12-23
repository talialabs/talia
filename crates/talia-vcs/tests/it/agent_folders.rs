//! The worktrees agents ask for in a folder of more repositories than a
//! worktree gets by default: nobody can name them there, so they take all.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry};
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, ReadError, Reads, RecordFilter,
    ThreadGuard, WantedWorktree, WorktreeHandoff,
};
use talia_model::{
    Command, ProjectId, RecordField, Thread, ThreadId, ThreadRecords, TurnItem, TurnItemId,
};

use crate::fixture::Server;
use crate::task_losses::{CHECK_OUT, lay_out_for, repository};

/// Threads of the project `p` in full access, until `demoted`, and an
/// orchestrator that takes or refuses the command that moves one.
#[derive(Clone, Default)]
pub(crate) struct Agent {
    refuses: Arc<AtomicBool>,
    pub demoted: Arc<AtomicBool>,
    /// The thread has no row.
    pub missing: Arc<AtomicBool>,
}

#[async_trait]
impl Reads for Agent {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        if self.missing.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let now = "2026-01-01T00:00:00.000Z";
        let mode = match self.demoted.load(Ordering::Relaxed) {
            true => "approval-required",
            false => "full-access",
        };
        let thread = json!({
            "createdBy": "user", "creationSource": "web", "id": thread_id, "projectId": "p",
            "title": "Task", "providerInstanceId": "claudeAgent",
            "modelSelection": { "instanceId": "claudeAgent", "model": "claude-opus-5-5" },
            "runtimeMode": mode, "interactionMode": "default", "branch": null,
            "worktreePath": null, "activeProviderThreadId": null, "pullRequests": [],
            "lineage": {
                "parentThreadId": null, "relationshipToParent": null, "rootThreadId": thread_id,
            },
            "forkedFrom": null, "createdAt": now, "updatedAt": now, "archivedAt": null,
            "deletedAt": null,
        });
        Ok(Some(
            serde_json::from_value(thread).expect("a thread record"),
        ))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        _fields: &[RecordField],
        _filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        Err(ReadError::NotFound(thread_id.clone()))
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }
}

#[async_trait]
impl Dispatcher for Agent {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        if self.refuses.load(Ordering::Relaxed) {
            return Err(DispatchError::failed(&command, talia_kernel::cause("no")));
        }
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        unreachable!("nothing locks a thread here")
    }
}

impl Feature for Agent {
    fn name(&self) -> &'static str {
        "agent"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn Reads>(Arc::new(self.clone()));
        app.provides::<dyn Dispatcher>(Arc::new(self.clone()));
    }
}

/// A plain folder `$ROOT/p` with `count` repositories, and its project.
async fn folder_of(server: &Server, count: usize) -> Result<Vec<String>> {
    server.sh(&format!(
        "for n in $(seq 1 {count}); do git init -q p/r$n; \
         git -C p/r$n commit -q --allow-empty -m one; done"
    ))?;
    server.project("p", "p", &json!([])).await?;
    let mut paths: Vec<String> = (1..=count)
        .map(|n| format!("{}/p/r{n}", server.root))
        .collect();
    paths.sort();
    Ok(paths)
}

fn project() -> ProjectId {
    talia_kernel::testing::id("p")
}

fn handoff() -> WorktreeHandoff {
    WorktreeHandoff {
        thread_id: talia_kernel::testing::id("thread:agent"),
        command_id: "command:handoff".to_owned(),
        message_id: "message:handoff".to_owned(),
        branch: "wanted".to_owned(),
        base_ref: None,
        start_from_origin: None,
        run_setup_script: false,
        continuation_prompt: None,
        resume_run_id: None,
    }
}

#[tokio::test]
async fn a_delegated_task_names_every_repository_only_past_eight() -> Result<()> {
    let server = Server::new(json!({})).await?;
    let eight = folder_of(&server, 8).await?;
    let named = server.launches.child_repositories(&project(), None).await?;
    assert_eq!(named, None, "{eight:?} are taken by default");

    server.sh("git init -q p/r9; git -C p/r9 commit -q --allow-empty -m one")?;
    let named = server.launches.child_repositories(&project(), None).await?;
    let mut named = named.context("nine are named")?;
    named.sort();
    let mut nine = eight;
    nine.push(format!("{}/p/r9", server.root));
    nine.sort();
    assert_eq!(named, nine);

    // With them named, the worktree the child is prepared with is not refused.
    let wanted = WantedWorktree {
        base_ref: "HEAD".to_owned(),
        repositories: Some(named),
        discovered_optional: true,
        ..WantedWorktree::default()
    };
    server.launches.check(&project(), &wanted).await?;
    Ok(())
}

#[tokio::test]
async fn a_handoff_takes_every_repository_and_takes_back_what_it_cannot_use() -> Result<()> {
    let agent = Agent::default();
    let server = Server::beside(json!({}), &[], &[&agent]).await?;
    folder_of(&server, 9).await?;

    agent.refuses.store(true, Ordering::Relaxed);
    let refused = server.handoffs.handoff(handoff()).await;
    let refused = refused.err().context("the thread did not move")?;
    assert_eq!(refused.code, "operation_failed", "{}", refused.message);
    let left = server.output("git -C p/r9 worktree list; git -C p/r9 branch --list wanted")?;
    assert_eq!(left.lines().count(), 1, "{left}");

    agent.refuses.store(false, Ordering::Relaxed);
    let moved: Value = server.handoffs.handoff(handoff()).await?;
    assert_eq!(moved["branch"], "wanted");
    assert_eq!(moved["baseRef"], "HEAD");
    let worktree = moved["worktreePath"].as_str().context("a folder")?;
    for n in 1..=9 {
        let checkout = Path::new(worktree).join(format!("r{n}/.git"));
        assert!(checkout.is_file(), "{}", checkout.display());
    }
    Ok(())
}

#[tokio::test]
async fn a_launch_checks_out_a_repository_the_project_ignores() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q shop; echo /inventory-api/ > shop/.gitignore; : > shop/README.md; \
         git -C shop add --all; git -C shop commit -q -m one",
    )?;
    server.project("p", "shop", &json!([])).await?;
    // Made after the project, as a scenario does.
    server.sh("git init -q shop/inventory-api; \
         git -C shop/inventory-api commit -q --allow-empty -m one")?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        start_from_origin: true,
        ..WantedWorktree::default()
    };
    server.launches.check(&project(), &wanted).await?;
    let thread = talia_kernel::testing::id("thread:agent");
    let attempt = server.launches.begin(&thread, &project(), wanted);
    let made = attempt.create().await.map_err(anyhow::Error::msg)?;
    let checkout = Path::new(&made.path).join("inventory-api/.git");
    assert!(checkout.is_file(), "{}", checkout.display());
    Ok(())
}

#[tokio::test]
async fn a_handoff_that_is_taken_back_gets_the_projects_remove_command() -> Result<()> {
    let agent = Agent::default();
    let server = Server::beside(json!({}), &[], &[&agent]).await?;
    repository(&server, "shop")?;
    repository(&server, "shop/api")?;
    server.project("p", "shop", &json!([])).await?;
    let folder = format!("{}/shop", server.root);
    let commands = [("create", CHECK_OUT), ("remove", "true")];
    lay_out_for(&server, "p", &folder, &commands).await?;

    agent.refuses.store(true, Ordering::Relaxed);
    let refused = server.handoffs.handoff(handoff()).await;
    refused.err().context("the thread did not move")?;
    let ran = std::fs::read_to_string(Path::new(&server.root).join("ran"))?;
    assert_eq!(ran, "create\nremove\n");
    Ok(())
}

/// Makes the next checkout of `repository` say on the returned pipe that it is
/// there, and then take a while.
fn slow_checkout(server: &Server, repository: &str) -> Result<std::path::PathBuf> {
    let root = &server.root;
    server.sh(&format!(
        "mkfifo at; printf '#!/bin/sh\\necho > {root}/at\\nexec sleep 5\\n' \
         > {repository}/.git/hooks/post-checkout; chmod +x {repository}/.git/hooks/post-checkout"
    ))?;
    Ok(Path::new(root).join("at"))
}

/// Stop ends the agent's turn and drops its call: the move stops, and takes back
/// what it made, a single worktree as well as a task folder.
#[tokio::test]
async fn a_dropped_handoff_leaves_no_worktree_and_no_branch() -> Result<()> {
    for repositories in [1, 2] {
        let agent = Agent::default();
        let server = Server::beside(json!({}), &[], &[&agent]).await?;
        let hooked = if repositories == 1 {
            repository(&server, "shop")?;
            server.project("p", "shop", &json!([])).await?;
            "shop"
        } else {
            folder_of(&server, repositories).await?;
            "p/r1"
        };
        let pipe = slow_checkout(&server, hooked)?;
        let handoffs = Arc::clone(&server.handoffs);
        let call = tokio::spawn(async move { handoffs.handoff(handoff()).await });
        tokio::task::spawn_blocking(move || std::fs::read(pipe)).await??;
        call.abort();
        assert!(call.await.is_err_and(|end| end.is_cancelled()));

        // Refused until the dropped move has ended. The name is none for git.
        let mut probe = handoff();
        probe.branch = "no..name".to_owned();
        loop {
            let refused = server.handoffs.handoff(probe.clone()).await;
            match refused.err().context("no branch")?.code {
                "handoff_in_progress" => tokio::task::yield_now().await,
                _ => break,
            }
        }
        let left = server.output(&format!(
            "git -C {hooked} worktree list; git -C {hooked} branch --list wanted"
        ))?;
        assert_eq!(left.lines().count(), 1, "{repositories}: {left}");
    }
    Ok(())
}

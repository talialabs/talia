//! A branch made or switched in a worktree reaches the worktree's threads:
//! the commands of `upstream/branch-sync.json`, as upstream sends them.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry};
use talia_kernel::{DispatchError, DispatchOptions, Dispatched, Dispatcher, ThreadGuard};
use talia_model::{Command, ThreadId};
use talia_store::Query;

use crate::fixture::Server;

/// Keeps the commands the server sends and answers each, except those for a
/// thread called `rejected`.
#[derive(Clone, Default)]
struct Commands(Arc<Mutex<Vec<Value>>>);

#[async_trait]
impl Dispatcher for Commands {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(client) = &command else {
            panic!("not a client command");
        };
        let sent = json!(client);
        let rejected = sent["threadId"] == "rejected";
        self.0.lock().expect("lock").push(sent);
        if rejected {
            return Err(DispatchError::failed(
                &command,
                talia_kernel::cause("moved"),
            ));
        }
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        unreachable!("following a branch takes no lock")
    }
}

impl Feature for Commands {
    fn name(&self) -> &'static str {
        "commands"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn Dispatcher>(Arc::new(self.clone()));
    }
}

/// Only a failing test waits this long.
const PATIENCE: Duration = Duration::from_secs(30);

async fn sent(dispatched: &Commands, count: usize) -> Result<Vec<Value>> {
    let waited = async {
        loop {
            {
                let commands = dispatched.0.lock().expect("lock");
                if commands.len() >= count {
                    return commands.clone();
                }
            }
            tokio::task::yield_now().await;
        }
    };
    let commands = tokio::time::timeout(PATIENCE, waited).await;
    commands.with_context(|| {
        let commands = dispatched.0.lock().expect("lock");
        format!("expected {count} commands, got {commands:#?}")
    })
}

#[tokio::test]
async fn the_threads_of_a_worktree_follow_its_branch() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let input: Value =
        serde_json::from_str(&std::fs::read_to_string(folder.join("branch-sync.json"))?)?;
    let dispatched = Commands::default();
    let server = Server::beside(json!({}), &[], &[&dispatched]).await?;
    server.sh(
        "git init -q repo; cd repo; git commit -q --allow-empty -m first; \
         git worktree add -q -b start ../wt; git worktree add -q -b aside ../other",
    )?;
    let root = &server.root;
    for (link, target) in input["links"].as_object().context("links")? {
        let target = target.as_str().context("a link's target")?;
        std::os::unix::fs::symlink(format!("{root}/{target}"), format!("{root}/{link}"))?;
    }
    server.project("p", "repo", &json!([])).await?;
    for thread in input["threads"].as_array().context("threads")? {
        let worktree = thread["worktree"]
            .as_str()
            .map(|name| format!("{root}/{name}"));
        let payload = json!({
            "worktreePath": worktree,
            "branch": thread["branch"],
        });
        let text = |key: &str| thread[key].as_str().map(str::to_owned);
        let row = (
            text("id").context("an id")?,
            payload.to_string(),
            text("updatedAt"),
            text("archivedAt"),
            text("deletedAt"),
        );
        server
            .store
            .write(move |tx| {
                tx.run(
                    "INSERT INTO orchestration_v2_projection_threads
                       (thread_id, project_id, title, default_provider, runtime_mode,
                        interaction_mode, created_at, updated_at, archived_at, deleted_at,
                        payload_json)
                     VALUES (?1, 'p', ?1, 'claudeAgent', 'full-access', 'default', 'x', ?3, ?4,
                             ?5, ?2)",
                    [Some(row.0), Some(row.1), row.2, row.3, row.4],
                )
            })
            .await
            .map_err(|error: talia_store::Error| anyhow::Error::from(error))?;
    }
    server.start().await?;

    let expected: Vec<Vec<Value>> = serde_json::from_str(
        &std::fs::read_to_string(folder.join("branch-sync.expected.json"))?.replace("$ROOT", root),
    )?;
    let steps = input["steps"].as_array().context("steps")?;
    ensure!(steps.len() == expected.len(), "record it again");
    let mut before = 0;
    for (step, mut expected) in steps.iter().zip(expected) {
        match step.as_str() {
            Some(branch) => server.sh(&format!("git -C wt switch -q -C {branch}"))?,
            None => server.sh("git -C wt switch -q --detach")?,
        }
        let refreshed = server
            .call("vcs.refreshStatus", json!({ "cwd": format!("{root}/wt") }))
            .await;
        ensure!(refreshed["_tag"] == "Success", "{refreshed}");
        if expected.is_empty() {
            continue;
        }
        let commands = sent(&dispatched, before + expected.len()).await?;
        let mut commands = commands[before..].to_vec();
        before += commands.len();
        for command in &mut commands {
            let id = command
                .as_object_mut()
                .context("a command")?
                .remove("commandId");
            ensure!(id.is_some(), "a command has an id");
        }
        ensure!(
            commands == expected,
            "after {step}: {commands:#?}\nexpected {expected:#?}"
        );
        // As the threads would be after those commands.
        for command in &mut expected {
            if command["threadId"] == "rejected" {
                continue;
            }
            let id = command["threadId"].as_str().context("an id")?.to_owned();
            let branch = command["branch"].as_str().context("a branch")?.to_owned();
            server
                .store
                .write(move |tx| {
                    tx.run(
                        "UPDATE orchestration_v2_projection_threads
                         SET payload_json = json_set(payload_json, '$.branch', ?2)
                         WHERE thread_id = ?1",
                        [id, branch],
                    )
                })
                .await
                .map_err(|error: talia_store::Error| anyhow::Error::from(error))?;
        }
    }
    ensure!(
        dispatched.0.lock().expect("lock").len() == before,
        "a command too many"
    );
    Ok(())
}

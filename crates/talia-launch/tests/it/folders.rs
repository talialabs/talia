//! What a launch knows of a project with several repositories: a retry takes
//! the repositories the first attempt would have taken, and a rename reaches
//! the threads in every checkout of a task folder.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{
    Cause, DispatchOptions, MadeWorktree, RunPreparations as _, ServerLaunch, ServerLaunches as _,
    WantedWorktree, WorkspaceHold, WorktreeAttempt, WorktreeEnd, WorktreeLaunches, WorktreeRefusal,
    cause,
};
use talia_launch::names::{BranchNames, NameRequest};
use talia_model::*;
use talia_store::Query as _;

use crate::late::{Fakes, Server, launch};
use crate::world::{lock, parse};

/// A task folder at `/task` with a repository at `/task/web`, of which no
/// checkout can be made.
#[derive(Default)]
struct Worktrees {
    /// Whether each attempt was to take every repository.
    uncapped: Mutex<Vec<bool>>,
}

struct Unmade;

#[async_trait]
impl WorktreeAttempt for Unmade {
    fn cancel(&self) {}
    fn is_cancelled(&self) -> bool {
        false
    }
    async fn cancelled(&self) {
        std::future::pending().await
    }
    fn branch_renamed(&self, _branch: &str) {}
    async fn create(&self) -> Result<MadeWorktree, Cause> {
        Err(cause("no network"))
    }
    async fn run_setup_script(&self) -> Result<(), Cause> {
        Ok(())
    }
    fn starting_agent(&self) {}
    fn agent_started(&self) {}
    async fn setup_script_ended(&self) {}
    async fn finish(&self, _end: WorktreeEnd<'_>) {}
    async fn discard(&self) -> bool {
        true
    }
}

#[async_trait]
impl WorktreeLaunches for Worktrees {
    async fn is_plain_folder(&self, _project_id: &ProjectId) -> bool {
        false
    }
    async fn check(
        &self,
        _project_id: &ProjectId,
        _wanted: &WantedWorktree,
    ) -> Result<(), WorktreeRefusal> {
        Ok(())
    }
    async fn base_of_child(
        &self,
        _project_id: &ProjectId,
        _worktree: Option<&str>,
        _branch: Option<&str>,
    ) -> Result<String, WorktreeRefusal> {
        Ok("main".to_owned())
    }
    fn hold(&self, _thread_id: &ThreadId) -> WorkspaceHold {
        WorkspaceHold(None)
    }
    fn fail(&self, _thread_id: &ThreadId, _detail: &str) {}
    fn begin(
        &self,
        _thread_id: &ThreadId,
        _project_id: &ProjectId,
        wanted: WantedWorktree,
    ) -> Arc<dyn WorktreeAttempt> {
        lock(&self.uncapped).push(wanted.uncapped);
        Arc::new(Unmade)
    }
    async fn run_setup_script(
        &self,
        _thread_id: &ThreadId,
        _project_id: &ProjectId,
        _worktree_path: &str,
        _asked_by: Option<ThreadId>,
    ) -> Result<(), Cause> {
        Ok(())
    }
    async fn rename_branch(
        &self,
        _worktree_path: &str,
        _branch: &str,
        wanted: &str,
    ) -> Result<String, Cause> {
        Ok(wanted.to_owned())
    }
    async fn checkouts_renamed_with(&self, worktree_path: &str) -> Vec<String> {
        match worktree_path {
            "/task" => vec!["/task/web".to_owned()],
            _ => Vec::new(),
        }
    }
}

/// The model that names every branch `renamed`.
struct Names;

#[async_trait]
impl BranchNames for Names {
    async fn name(&self, _request: NameRequest) -> Result<String, Cause> {
        Ok("renamed".to_owned())
    }
}

#[tokio::test]
async fn a_retry_of_a_scheduled_run_takes_every_repository_too() {
    let worktrees = Arc::new(Worktrees::default());
    let server = Server::with(Fakes {
        worktrees: Some(worktrees.clone()),
        names: None,
    })
    .await;
    let mut asked = launch("command:1", json!({ "text": "Hello", "attachments": [] }));
    asked["workspaceStrategy"] = json!({ "type": "worktree", "baseRef": "main" });
    let scheduled = ServerLaunch {
        input: parse(&asked),
        created_by: parse(&json!("system")),
        scheduled_task_id: "task:nightly".to_owned(),
    };
    server.launcher.launch_for_server(scheduled).await.unwrap();
    server.launcher.settled().await;

    let read = server.store.read(|conn| {
        let sql = "SELECT run_id FROM orchestration_v2_projection_runs";
        Ok::<_, talia_store::Error>(conn.query_row(sql, [], |row| row.get::<_, String>(0))?)
    });
    let run = read.await.unwrap();
    let retry: Value = json!({
        "type": "prepared-run.retry",
        "commandId": "command:retry",
        "threadId": "thread:web",
        "runId": run,
    });
    let command = Command::Client(parse(&retry));
    let dispatched = server
        .dispatcher
        .get()
        .dispatch(command, DispatchOptions::default());
    dispatched.await.unwrap();
    let (command, thread, run) = (
        CommandId::new("command:retry").unwrap(),
        ThreadId::new("thread:web").unwrap(),
        RunId::new(run).unwrap(),
    );
    server.launcher.prepare_run(&command, &thread, &run).await;
    server.launcher.settled().await;

    assert_eq!(*lock(&worktrees.uncapped), [true, true]);
}

#[tokio::test]
async fn a_rename_in_a_task_folder_reaches_the_threads_of_its_repositories() {
    let server = Server::with(Fakes {
        worktrees: Some(Arc::new(Worktrees::default())),
        names: Some(Arc::new(Names)),
    })
    .await;
    let temporary = "t3/1a2b3c4d";
    // Each in the folder or in a place of its own, on the same branch; the
    // last one's message is what the branch is named from.
    for (thread, path, message) in [
        ("thread:in-web", "/task/web", Value::Null),
        ("thread:elsewhere", "/elsewhere", Value::Null),
        (
            "thread:folder",
            "/task",
            json!({ "text": "Hello", "attachments": [] }),
        ),
    ] {
        let mut asked = launch(&format!("command:{thread}"), message);
        asked["threadId"] = json!(thread);
        asked["workspaceStrategy"] =
            json!({ "type": "existing_worktree", "worktreePath": path, "branch": temporary });
        server.launch(&asked).await;
    }

    let read = server.store.read(|conn| {
        let sql = "SELECT group_concat(thread_id || ' ' || branch, ', ') FROM (SELECT thread_id, \
                   json_extract(payload_json, '$.branch') AS branch \
                   FROM orchestration_v2_projection_threads ORDER BY thread_id)";
        Ok::<_, talia_store::Error>(conn.query_row(sql, [], |row| row.get::<_, String>(0))?)
    });
    assert_eq!(
        read.await.unwrap(),
        "thread:elsewhere t3/1a2b3c4d, thread:folder renamed, thread:in-web renamed"
    );
}

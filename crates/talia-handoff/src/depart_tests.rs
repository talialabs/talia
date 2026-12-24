//! A refusal of the other machine that cannot be written down here.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Environment, HookError, Need, ServerOptions, Want};
use talia_kernel::testing::{FakeSink, env, id};
use talia_kernel::{
    AgentCaller, AgentToolFailure, Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher,
    EventSink, LinkedCall, LinkedEnvironment, LinkedEnvironments, PendingUploads, ProjectFolders,
    ReadError, Reads, RecordFilter, ScratchFolders, ThreadGuard, ThreadShells, WorktreeRestore,
    cause,
};
use talia_model::{
    Command, InternalCommand, ProjectId, RecordField, Thread, ThreadId, ThreadRecords, ThreadShell,
    TurnItem, TurnItemId,
};
use talia_store::{StateDir, Store};
use tokio_util::sync::CancellationToken;

use crate::git::PackRequest;
use crate::service::{Moves, Services, locked};

/// The one thread here, the machine it moves to, and the rest of this server.
struct Here {
    thread: Mutex<Thread>,
    root: String,
    /// The next write of a failed move does not get through.
    full: AtomicBool,
    accepts: AtomicBool,
    /// What the other machine was asked.
    asked: Mutex<Vec<String>>,
}

impl Here {
    fn handoff(&self) -> Value {
        json!(&*locked(&self.thread))["handoff"].clone()
    }

    fn depart(&self, handoff_id: &str) {
        let departing = json!({
            "state": "departing", "handoffId": handoff_id,
            "environmentId": "there", "label": "There", "projectId": null,
        });
        let departing = serde_json::from_value(departing).unwrap();
        locked(&self.thread).handoff = Some(Some(departing));
    }

    fn count(&self, what: &str) -> usize {
        let asked = locked(&self.asked);
        asked.iter().filter(|it| *it == what).count()
    }
}

#[async_trait]
impl Reads for Here {
    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(Some(locked(&self.thread).clone()))
    }

    async fn thread_records(
        &self,
        _: &ThreadId,
        _: &[RecordField],
        _: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        Ok(ThreadRecords::of(locked(&self.thread).clone()))
    }

    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }
}

#[async_trait]
impl Dispatcher for Here {
    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        panic!("no lock is taken");
    }

    async fn dispatch(
        &self,
        command: Command,
        _: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Internal(command) = command else {
            panic!("only the move is written");
        };
        let command_id = command.command_id().clone();
        let InternalCommand::ThreadHandoffUpdate { handoff, .. } = *command else {
            panic!("only the move is written");
        };
        let failed = json!(handoff)["state"] == "failed";
        if failed && self.full.swap(false, Ordering::SeqCst) {
            return Err(DispatchError::Dispatch {
                command_id,
                command_type: "thread.handoff.update",
                cause: Some(cause("database or disk is full".to_owned())),
            });
        }
        locked(&self.thread).handoff = Some(handoff.map(|it| *it));
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed: false,
        })
    }
}

#[async_trait]
impl LinkedEnvironments for Here {
    async fn call(&self, call: LinkedCall) -> Result<Value, AgentToolFailure> {
        locked(&self.asked).push(call.tool.clone());
        let refused = |code, message: String| Err(AgentToolFailure { code, message });
        match call.tool.as_str() {
            "t3_attachment_prepare_upload" => {
                Ok(json!({ "attachmentId": "upload", "relativeUrl": "/upload" }))
            }
            "t3_thread_import" if self.accepts.load(Ordering::SeqCst) => {
                Ok(json!({ "threadId": "there", "created": true }))
            }
            "t3_thread_import" => refused("invalid_request", "No room there.".to_owned()),
            _ => {
                let id = call.arguments["threadId"].as_str().unwrap();
                let message = format!("Thread {id} is no longer available.");
                refused("thread_not_found", message)
            }
        }
    }

    async fn list(&self) -> Result<Vec<Value>, AgentToolFailure> {
        Ok(Vec::new())
    }

    async fn find(&self, _: &str) -> Result<Option<LinkedEnvironment>, AgentToolFailure> {
        Ok(None)
    }

    async fn waits_by_run(&self, _: &str) -> Result<bool, AgentToolFailure> {
        Ok(true)
    }

    async fn unlink(&self, _: &str) -> Result<Value, AgentToolFailure> {
        Ok(Value::Null)
    }

    async fn upload(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: Vec<u8>,
    ) -> Result<(u16, String), AgentToolFailure> {
        locked(&self.asked).push("upload".to_owned());
        Ok((204, String::new()))
    }

    async fn ask_for_link(
        &self,
        _: &AgentCaller,
        _: serde_json::Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        Ok(Value::Null)
    }
}

#[async_trait]
impl Environment for Here {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(json!({ "environmentId": "here" }))
    }
}

#[async_trait]
impl ProjectFolders for Here {
    async fn workspace_root(&self, _: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some(self.root.clone()))
    }
}

#[async_trait]
impl ScratchFolders for Here {
    async fn is_scratch_project(&self, _: &ProjectId) -> bool {
        true
    }

    async fn ensure_scratch(&self) -> Result<ProjectId, Cause> {
        Ok(id("project"))
    }

    async fn folder_for_thread(
        &self,
        _: &ProjectId,
        _: &ThreadId,
        _: &str,
    ) -> Result<Option<String>, Cause> {
        Ok(None)
    }
}

#[async_trait]
impl ThreadShells for Here {
    async fn thread_shells(&self, _: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl PendingUploads for Here {
    async fn create_url(&self, _: &Value) -> Result<Value, Cause> {
        Ok(Value::Null)
    }

    fn is_pending(&self, _: &str) -> bool {
        false
    }

    async fn path(&self, _: &str) -> Option<std::path::PathBuf> {
        None
    }

    async fn delete(&self, _: &str) {}
}

fn thread(worktree: &str) -> Thread {
    let thread = json!({
        "createdBy": "user", "creationSource": "web", "id": "thread", "projectId": "project",
        "title": "A thread", "providerInstanceId": "codex",
        "modelSelection": { "instanceId": "codex", "model": "a-model" },
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": worktree, "activeProviderThreadId": null,
        "lineage": {
            "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread",
        },
        "forkedFrom": null, "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z", "archivedAt": null, "deletedAt": null,
    });
    serde_json::from_value(thread).unwrap()
}

/// The machine with its one thread, in `folder`.
fn here(folder: &str) -> Here {
    let root = Path::new(folder).parent().unwrap();
    Here {
        thread: Mutex::new(thread(folder)),
        root: root.to_str().unwrap().to_owned(),
        full: AtomicBool::new(false),
        accepts: AtomicBool::new(false),
        asked: Mutex::default(),
    }
}

/// The rest of this server, which is `here` wherever it can be.
async fn services(home: &Path, here: &Arc<Here>) -> Services {
    let state = home.join("state");
    let store = Store::open(talia_store::Options::new(StateDir::new(&state)));
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: home.to_owned(),
        state_dir: state,
        cwd: home.to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    Services {
        options: Need::ready(Arc::new(options)),
        env: Need::ready(Arc::new(env())),
        store: Need::ready(Arc::new(store.await.unwrap())),
        environment: Need::ready(here.clone()),
        reads: Need::ready(here.clone()),
        shells: Need::ready(here.clone()),
        dispatcher: Need::ready(here.clone()),
        sink: Need::<dyn EventSink>::ready(Arc::new(FakeSink::default())),
        projects: Need::ready(here.clone()),
        uploads: Need::ready(here.clone()),
        scratch: Want::ready(here.clone()),
        settings: Want::absent(),
        linked: Want::ready(here.clone()),
        restores: Want::absent(),
        imported: Want::absent(),
    }
}

#[tokio::test]
async fn a_failure_that_cannot_be_written_is_written_by_the_sweep() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("scratch");
    let folder = root.join("thread");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note"), "note").unwrap();
    let here = Arc::new(Here {
        full: AtomicBool::new(true),
        ..here(folder.to_str().unwrap())
    });
    let moves = Moves::new(services(home.path(), &here).await);
    let id: ThreadId = id("thread");

    here.depart("first");
    let error = moves.depart(&id).await.unwrap_err();
    assert!(error.message.contains("handoff"), "{}", error.message);
    assert_eq!(here.handoff()["state"], "departing");
    assert!(locked(&moves.recovering).contains_key(&id));

    tokio::time::pause();
    let stop = CancellationToken::new();
    let sweep = tokio::spawn(moves.clone().follow(stop.clone()));
    for _ in 0..1_000_000 {
        if locked(&moves.recovering).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    stop.cancel();
    sweep.await.unwrap();
    tokio::time::resume();
    assert_eq!(here.handoff()["state"], "failed");
    assert!(locked(&moves.recovering).is_empty());
    // Nothing was sent to the other machine a second time.
    assert_eq!(here.count("t3_attachment_prepare_upload"), 1);
    assert_eq!(here.count("upload"), 1);
    assert_eq!(here.count("t3_thread_import"), 1);

    here.accepts.store(true, Ordering::SeqCst);
    here.depart("second");
    moves.depart(&id).await.unwrap();
    assert_eq!(here.handoff()["state"], "departed");
}

/// Restores that are still making every worktree asked about.
struct Making;

const STILL: &str = "This worktree is still being made. Try again when it is done.";

#[async_trait]
impl WorktreeRestore for Making {
    async fn removed(&self, _: &Thread) -> Option<String> {
        None
    }

    async fn restore(&self, _: &Thread) -> Result<(), Cause> {
        Ok(())
    }

    async fn unfinished(&self, _: &Path) -> Option<String> {
        Some(STILL.to_owned())
    }

    async fn set_up(&self, _: &Thread) -> Result<bool, Cause> {
        Ok(false)
    }

    async fn scan_directory(&self, cwd: &str) -> String {
        cwd.to_owned()
    }
}

/// A thread moved while its worktree is made again here is told what the
/// restores say, which wait for that and name no command meanwhile.
#[tokio::test]
async fn a_worktree_the_restores_are_making_is_not_packed() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("worktree");
    for args in [
        &["init", "--quiet"][..],
        &["commit", "--quiet", "--allow-empty", "-m", "one"],
    ] {
        std::fs::create_dir_all(&folder).unwrap();
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(&folder)
            .env("HOME", home.path())
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@localhost")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@localhost")
            .status()
            .unwrap();
        assert!(done.success());
    }
    let cwd = folder.to_str().unwrap();
    let here = Arc::new(here(cwd));
    let mut services = services(home.path(), &here).await;
    services.restores = Want::ready(Arc::new(Making));
    let moved = thread(cwd);
    let request = PackRequest {
        thread: &moved,
        cwd,
        handoff_id: "first",
        confirming: true,
        extras: Vec::new(),
    };
    let refused = Moves::new(services).pack(request).await;
    assert_eq!(refused.err().expect("it is not refused").message, STILL);
}

//! A refusal of the other machine that cannot be written down here.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Environment, HookError, Need, ServerOptions, Want};
use talia_kernel::testing::{FakeSink, env, id};
use talia_kernel::{
    AgentCaller, AgentToolFailure, Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher,
    EventSink, LinkedCall, LinkedEnvironment, LinkedEnvironments, PendingUploads, ProjectFolders,
    ReadError, Reads, RecordFilter, ScratchFolders, ThreadGuard, ThreadShells, cause,
};
use talia_model::{
    Command, InternalCommand, ProjectId, RecordField, Thread, ThreadId, ThreadRecords, ThreadShell,
    TurnItem, TurnItemId,
};
use talia_store::{StateDir, Store};
use tokio_util::sync::CancellationToken;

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

    async fn turn_item(
        &self,
        _: &ThreadId,
        _: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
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

#[tokio::test]
async fn a_failure_that_cannot_be_written_is_written_by_the_sweep() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("scratch");
    let folder = root.join("thread");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note"), "note").unwrap();
    let here = Arc::new(Here {
        thread: Mutex::new(thread(folder.to_str().unwrap())),
        root: root.to_str().unwrap().to_owned(),
        full: AtomicBool::new(true),
        accepts: AtomicBool::new(false),
        asked: Mutex::default(),
    });
    let state = home.path().join("state");
    let store = Store::open(talia_store::Options::new(StateDir::new(&state)));
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: home.path().to_owned(),
        state_dir: state,
        cwd: home.path().to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    let moves = Moves::new(Services {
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
    });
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

//! An update of the program and the start of a CLI, as upstream's "opens each
//! turn's Claude process inside the installation gate": the start waits for the
//! update, and the update for the start alone, not for the turn.

use std::any::Any;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use talia_claude_cli::fake::Script;
use talia_claude_cli::transport::Connection;
use talia_claude_cli::{Command, Error, Spawner, StderrHandler};
use talia_kernel::{ReleaseReason, SessionError, Sessions, TurnHold};
use talia_model::{ProviderInstanceId, ProviderSessionId, ProviderThreadId, ThreadId};
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};
use tokio::sync::Notify;

use crate::session::{Scripts, Session, Setup, soon};

type Log = Arc<Mutex<Vec<String>>>;

fn note(log: &Log, what: impl Into<String>) {
    log.lock().unwrap().push(what.into());
}

/// An update that is under way until `over`.
#[derive(Default)]
struct Updating {
    log: Log,
    asked: Notify,
    over: Notify,
}

struct Entered(Log);

impl Drop for Entered {
    fn drop(&mut self) {
        note(&self.0, "leaves");
    }
}

#[async_trait]
impl Sessions for Updating {
    async fn enter_instance(&self, id: &ProviderInstanceId) -> Box<dyn Any + Send + Sync> {
        note(&self.log, format!("asks for {id}"));
        self.asked.notify_one();
        self.over.notified().await;
        note(&self.log, "enters");
        Box::new(Entered(Arc::clone(&self.log)))
    }
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!()
    }
    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        unreachable!()
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        unreachable!()
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

struct Noted(Scripts, Log);

impl Spawner for Noted {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        note(&self.1, "starts the CLI");
        self.0.spawn(command, stderr)
    }
}

#[tokio::test]
async fn a_cli_starts_after_an_update_and_its_turn_keeps_none_waiting() {
    let temp = tempfile::tempdir().unwrap();
    let updating = Arc::new(Updating::default());
    let log = Arc::clone(&updating.log);
    let setup = Setup {
        sessions: Some(updating.clone()),
        ..Setup::default()
    };
    let scripts = Scripts::default();
    let mut script = Script::new().initialize();
    for _ in 0..2 {
        script = script
            .expect_user()
            .send(json!({"type": "system", "subtype": "init", "uuid": "i"}))
            .send(
                json!({"type": "result", "subtype": "success", "is_error": false,
                "uuid": "r", "result": ""}),
            );
    }
    scripts.push(script);
    let noted = Arc::new(Noted(scripts.clone(), Arc::clone(&log)));
    let spawners: talia_claude::Spawners = Arc::new(move |_| noted.clone());
    let mut session = Session::with(temp.path(), setup, scripts, Some(spawners)).await;

    let turn = session.turn(&json!({"text": "Hello"}));
    let runtime = Arc::clone(&session.runtime);
    let started = tokio::spawn(async move { runtime.start_turn(turn).await });
    soon("the question for the program", updating.asked.notified()).await;
    tokio::task::yield_now().await;
    assert_eq!(*log.lock().unwrap(), ["asks for claudeAgent"]);
    updating.over.notify_one();
    soon("the start of a turn", started).await.unwrap().unwrap();
    let whole = ["asks for claudeAgent", "enters", "starts the CLI", "leaves"];
    assert_eq!(*log.lock().unwrap(), whole);
    assert_eq!(session.terminal().await["status"], "completed");

    // The next turn goes to the CLI that is there, whatever is updated meanwhile.
    session.start(&json!({"text": "Go on"})).await;
    assert_eq!(session.terminal().await["status"], "completed");
    assert_eq!(*log.lock().unwrap(), whole);
}

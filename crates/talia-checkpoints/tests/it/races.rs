//! What another command does while git works, cancellation, and a git that is
//! too slow.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry, ServerOptions, Want, assemble};
use talia_checkpoints::{Checkpoints, CheckpointsFeature};
use talia_contracts::stored;
use talia_kernel::testing::{FakeReads, FakeSink, id};
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, Decide, DelegationHooks, DispatchError, Dispatcher,
    EffectTable, Env, EventSink, MissedEnd, Reads,
};
use talia_model::*;

use crate::support::{Place, Server, env, records};

pub const SCOPE: &str = "checkpoint-scope:thread:thread%3At:name:root";

/// The records after the first run of a case ended, in this place's folder.
pub fn after_the_run(place: &Place) -> ThreadRecords {
    let case = include_str!("../upstream/expected/no_changes.json");
    let case = case.replace("$ROOT", place.root.to_str().unwrap());
    let case: Value = serde_json::from_str(&case).unwrap();
    records(&case["answers"][1]["records"])
}

pub fn server(place: &Place) -> Server {
    let (env, _) = env();
    let checkpoints = place.checkpoints(&env, None);
    Server::new(env, checkpoints, after_the_run(place))
}

fn written(server: &Server) -> Vec<Value> {
    let events = server.sink.events();
    let events = events.iter();
    events
        .map(|event| stored::to_value(&event.event).unwrap())
        .collect()
}

#[tokio::test]
async fn a_new_attempt_or_a_deleted_run_leaves_nothing_to_write() {
    let place = Place::with_commit();
    let changes: [fn(&mut ThreadRecords); 3] = [
        |records| records.runs[0].active_attempt_id = Some(id("attempt:other")),
        |records| records.runs.clear(),
        |records| records.runs[0].status = RunStatus::RolledBack,
    ];
    for change in changes {
        let mut server = server(&place);
        server.meanwhile = Some(Box::new(change));
        server.capture("run:1", SCOPE).await.unwrap();
        assert!(server.sink.commits().is_empty());
    }
}

/// The row of the run is built from what is stored at the end, not from what
/// the capture loaded.
#[tokio::test]
async fn what_changed_in_the_run_meanwhile_is_kept() {
    let place = Place::with_commit();
    let mut server = server(&place);
    server.meanwhile = Some(Box::new(|records| {
        records.runs[0].status = RunStatus::Interrupted;
        records.runs[0].context_handoff_id = Some(id("handoff:1"));
    }));
    server.capture("run:1", SCOPE).await.unwrap();
    let events = written(&server);
    let run = events
        .iter()
        .find(|event| event["type"] == "run.updated")
        .unwrap();
    assert_eq!(run["payload"]["status"], "interrupted");
    assert_eq!(run["payload"]["contextHandoffId"], "handoff:1");
    assert_eq!(run["payload"].get("delegatedCompletion"), None);
    assert!(events.iter().all(|event| event["type"] != "node.updated"));
}

#[tokio::test]
async fn a_cancelled_capture_writes_nothing_and_can_run_again() {
    let place = Place::with_commit();
    let mut server = server(&place);
    server.cancel.cancel();
    let _ = server.capture("run:1", SCOPE).await;
    assert!(server.sink.commits().is_empty());

    server.cancel = tokio_util::sync::CancellationToken::new();
    // Cancelled when git is done and the capture waits for the thread.
    let cancel = server.cancel.clone();
    server.meanwhile = Some(Box::new(move |_| cancel.cancel()));
    server.capture("run:1", SCOPE).await.unwrap();
    assert!(server.sink.commits().is_empty());

    server.cancel = tokio_util::sync::CancellationToken::new();
    server.capture("run:1", SCOPE).await.unwrap();
    let events = written(&server);
    let statuses: Vec<_> = events
        .iter()
        .filter(|event| event["type"] == "checkpoint.captured")
        .map(|event| event["payload"]["status"].clone())
        .collect();
    assert_eq!(statuses, [json!("missing"), json!("ready")]);
}

/// A git whose snapshots never end, while the file `slow` exists.
fn slow_git(place: &Place) -> PathBuf {
    let path = place.root.join("slow-git");
    let slow = place.root.join("slow");
    std::fs::write(&slow, "").unwrap();
    let script = format!(
        "#!/bin/sh\nif [ -e {} ]; then case \" $* \" in *\" add \"*) exec sleep 600;; esac; fi\nexec git \"$@\"\n",
        slow.display()
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

pub fn baseline(place: &Place, ordinal: u64) -> BaselineInput {
    let scope = after_the_run(place).checkpoint_scopes.remove(0);
    BaselineInput {
        scope,
        ordinal_within_scope: ordinal,
        source_ordinal_within_scope: None,
        project_id: id("project:p"),
        worktree_path: None,
    }
}

#[tokio::test]
async fn a_turn_waits_five_seconds_for_its_baseline_and_twice_at_most() {
    let place = Place::with_commit();
    let (env, clock) = env();
    let checkpoints = place.checkpoints(&env, Some(slow_git(&place)));
    let start = |checkpoints: Checkpoints| {
        let input = baseline(&place, 0);
        tokio::spawn(async move { checkpoints.capture_baseline(input).await })
    };
    for _ in 0..2 {
        let turn = start(checkpoints.clone());
        // Two sleeps can be waited for in turn: of the lookup's copy and of the
        // snapshot. Here there is nothing to copy.
        while clock.sleepers() == 0 {
            tokio::task::yield_now().await;
        }
        clock.advance(Duration::from_millis(4_999)).await;
        assert!(!turn.is_finished());
        clock.advance(Duration::from_millis(1)).await;
        let error: Cause = turn.await.unwrap().unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("Failed to capture checkpoint baseline 0 for scope {SCOPE}.")
        );
    }
    // The third turn starts at once and without a baseline.
    start(checkpoints.clone()).await.unwrap().unwrap();
    assert_eq!(clock.sleepers(), 0);
    assert_eq!(
        checkpoints.captures_so_far(place.repo().to_str().unwrap()),
        2
    );

    // A capture that succeeds makes the next turn try again.
    std::fs::remove_file(place.root.join("slow")).unwrap();
    let mut server = Server::new(env, checkpoints.clone(), after_the_run(&place));
    server.capture("run:1", SCOPE).await.unwrap();
    start(checkpoints.clone()).await.unwrap().unwrap();
    let files = place.files(&place.repo()).unwrap();
    assert!(files.contains("/ordinal/0 "), "{files}");
}

#[derive(Default)]
struct Parent(Mutex<Vec<(ThreadId, RunId)>>);

#[async_trait]
impl DelegationHooks for Parent {
    async fn child_run_ended(&self, child: &ThreadId, run: &Run) -> Result<(), DispatchError> {
        unreachable!("the queue tells of {child} {}", run.id)
    }
    async fn recover(
        &self,
        thread_id: &ThreadId,
        missed: MissedEnd<'_>,
    ) -> Result<(), DispatchError> {
        let MissedEnd::Run(run_id) = missed else {
            panic!("{missed:?}")
        };
        let mut told = self.0.lock().unwrap();
        told.push((thread_id.clone(), run_id.clone()));
        Ok(())
    }
    async fn parent_stopped(
        &self,
        _cx: &mut Decide<'_>,
        _command: &Command,
    ) -> Result<(), DispatchError> {
        unreachable!()
    }
}

#[tokio::test]
async fn a_delegated_task_is_recovered_even_when_the_capture_was_done_before() {
    let place = Place::with_commit();
    let mut server = server(&place);
    let parent = Arc::new(Parent::default());
    server.delegation = Want::ready(parent.clone() as _);
    server.capture("run:1", SCOPE).await.unwrap();
    // The run may be a wake, whose thread has no parent.
    assert_eq!(std::mem::take(&mut *parent.0.lock().unwrap()).len(), 1);
    {
        let mut records = server.stored.0.lock().unwrap();
        records.runs[0].checkpoint_id = Some(id("checkpoint:done"));
    }
    server.capture("run:1", SCOPE).await.unwrap();
    assert_eq!(server.sink.commits().len(), 1);
    assert_eq!(
        *parent.0.lock().unwrap(),
        [(id("thread:t"), id::<RunId>("run:1"))]
    );
}

struct NoCommands;

#[async_trait]
impl Dispatcher for NoCommands {
    async fn dispatch(
        &self,
        _command: Command,
        _options: talia_kernel::DispatchOptions,
    ) -> Result<talia_kernel::Dispatched, DispatchError> {
        unreachable!()
    }
    async fn lock_thread(&self, _thread_id: &ThreadId) -> talia_kernel::ThreadGuard {
        unreachable!()
    }
}

/// The rest of a server.
struct Rest {
    options: ServerOptions,
    scopes: Mutex<Option<Need<dyn CheckpointScopes>>>,
    effects: Mutex<Option<Need<EffectTable>>>,
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "rest"
    }
    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.options.clone()));
        app.provides::<Env>(Arc::new(env().0));
        app.provides::<dyn Reads>(Arc::new(FakeReads::default()));
        app.provides::<dyn EventSink>(Arc::new(FakeSink::default()));
        app.provides::<dyn Dispatcher>(Arc::new(NoCommands));
        *self.scopes.lock().unwrap() = Some(app.needs());
        *self.effects.lock().unwrap() = Some(app.needs());
    }
}

/// The feature brings the scopes and the effect, and works without the one
/// service it only wants.
#[tokio::test]
async fn the_feature_provides_the_scopes_and_the_effect() {
    let place = Place::with_commit();
    let rest = Rest {
        options: ServerOptions {
            host: None,
            port: 0,
            base_dir: place.root.join("state"),
            state_dir: place.root.join("state/userdata"),
            cwd: place.repo(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        scopes: Mutex::default(),
        effects: Mutex::default(),
    };
    assemble(&[&CheckpointsFeature, &rest]).unwrap();
    let effects = rest.effects.lock().unwrap().take().unwrap();
    assert!(effects.get().get("checkpoint.capture").is_some());
    let scopes = rest.scopes.lock().unwrap().take().unwrap();
    scopes
        .get()
        .capture_baseline(baseline(&place, 0))
        .await
        .unwrap();
    assert!(place.files(&place.repo()).unwrap().contains("/ordinal/0 "));
}

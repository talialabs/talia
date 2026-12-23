//! When the server compacts a copy of a working session and when it drops it,
//! against what upstream's service did with the same events and the same agent
//! (`tests/upstream/background.mjs`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Need;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    Env, Reactor, ReadError, Reads, RecordFilter, ReleaseReason, SessionError, Sessions,
    SettingsReader, TurnHold,
};
use talia_model::*;
use talia_prims::ManualClock;
use talia_provider::*;
use talia_settlement::{BackgroundCompaction, BackgroundServices};
use tokio::sync::oneshot;

use crate::support::{Settings, lock};

const FIXTURE: &str = include_str!("../fixtures/background.json");

/// One case's thread and its agent, as they are now.
struct World {
    records: Mutex<Value>,
    /// What the session says it can do.
    session: Mutex<Value>,
    /// How its compaction ends: `ok`, `none`, `fail` or `wait`.
    prepare: String,
    /// What was asked of the session since the last step.
    asked: Mutex<Vec<String>>,
    gets: Mutex<u64>,
    copies: Mutex<u64>,
    waiting: Mutex<Vec<oneshot::Sender<String>>>,
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("upstream's record")
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(Some(thread(thread_id)))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        _filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let all = lock(&self.records).clone();
        let mut records = ThreadRecords::of(thread(thread_id));
        for field in fields {
            match field {
                RecordField::Runs => records.runs = parse(&all["runs"]),
                RecordField::Attempts => records.attempts = parse(&all["attempts"]),
                RecordField::ProviderThreads => {
                    records.provider_threads = parse(&all["providerThreads"]);
                }
                _ => {}
            }
        }
        Ok(records)
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }
}

/// The service reads no field of the thread itself.
fn thread(id: &ThreadId) -> Thread {
    parse(&json!({
        "createdBy": "user",
        "creationSource": "web",
        "id": id,
        "projectId": "project:background",
        "title": "Working thread",
        "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-haiku-4-5" },
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "branch": null,
        "worktreePath": null,
        "activeProviderThreadId": "provider-thread:1",
        "lineage": { "rootThreadId": id, "parentThreadId": null, "relationshipToParent": null },
        "forkedFrom": null,
        "createdAt": "2026-06-10T12:00:00.000Z",
        "updatedAt": "2026-06-10T12:00:00.000Z",
        "archivedAt": null,
        "deletedAt": null,
    }))
}

struct Copier {
    world: Arc<World>,
    instance: ProviderInstanceId,
    driver: ProviderDriverKind,
}

/// Says so when the server gives up on a compaction that still runs.
struct Running<'a> {
    world: &'a World,
    ended: bool,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if !self.ended {
            lock(&self.world.asked).push("cancelled".to_owned());
        }
    }
}

#[async_trait]
impl SessionRuntime for Copier {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.instance
    }
    fn driver(&self) -> &ProviderDriverKind {
        &self.driver
    }
    fn provider_session(&self) -> &ProviderSession {
        unreachable!("the service only compacts")
    }
    fn prepares_compaction(&self) -> bool {
        lock(&self.world.session)["prepares"] == true
    }
    fn compaction_requires_unpinned_head(&self) -> bool {
        lock(&self.world.session)["unpinned"] == true
    }
    async fn compaction_threshold(&self, _native_thread_id: &str) -> Option<u64> {
        lock(&self.world.session)["threshold"].as_u64()
    }
    async fn prepare_compaction(
        &self,
        thread: &ProviderThread,
        _selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        lock(&self.world.asked).push("prepare".to_owned());
        let mut outcome = self.world.prepare.clone();
        if outcome == "wait" {
            let (finish, finished) = oneshot::channel();
            lock(&self.world.waiting).push(finish);
            let mut running = Running {
                world: &self.world,
                ended: false,
            };
            outcome = finished.await.unwrap_or_default();
            running.ended = true;
        }
        match outcome.as_str() {
            "fail" => Err(self.unsupported("compacting")),
            "none" => Ok(None),
            _ => {
                let mut copies = lock(&self.world.copies);
                *copies += 1;
                let native = thread.native_thread_ref.as_ref();
                let native = native.and_then(|native| native.native_id.as_ref());
                Ok(Some(PreparedCompaction {
                    native_thread_id: format!("copy:{copies}"),
                    source_native_thread_id: native.map(ToString::to_string).unwrap_or_default(),
                    cut_point: "cut".to_owned(),
                    after_token_count: Some(8_000),
                    tokens_at_cut: None,
                }))
            }
        }
    }
    async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        let copy = &prepared.native_thread_id;
        lock(&self.world.asked).push(format!("discard {copy}"));
    }

    async fn ensure_thread(&self, _: EnsureThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("ensure"))
    }
    async fn resume_thread(&self, _: ResumeThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("resume"))
    }
    async fn start_turn(&self, _: StartTurn) -> Result<(), AdapterError> {
        Err(self.unsupported("start"))
    }
    async fn steer_turn(&self, _: SteerTurn) -> Result<(), AdapterError> {
        Err(self.unsupported("steer"))
    }
    async fn interrupt_turn(&self, _: InterruptTurn) -> Result<(), AdapterError> {
        Err(self.unsupported("interrupt"))
    }
    async fn respond_to_request(&self, _: RequestResponse) -> Result<(), AdapterError> {
        Err(self.unsupported("respond"))
    }
    async fn read_thread_snapshot(
        &self,
        _: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        Err(self.unsupported("snapshot"))
    }
    async fn rollback_thread(&self, _: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        Err(self.unsupported("rollback"))
    }
    async fn fork_thread(&self, _: ForkThread) -> Result<ProviderThread, AdapterError> {
        Err(self.unsupported("fork"))
    }
    async fn close(&self) {}
}

struct Live(Arc<World>);

#[async_trait]
impl Sessions for Live {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!("the service opens no session")
    }
    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        *lock(&self.0.gets) += 1;
        Some(Arc::new(Copier {
            world: Arc::clone(&self.0),
            instance: ProviderInstanceId::new("claudeAgent").expect("an id"),
            driver: ProviderDriverKind::new("claudeAgent").expect("an id"),
        }))
    }
    async fn release(
        &self,
        _: &ProviderSessionId,
        _: ReleaseReason,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        Ok(())
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        Ok(())
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        unreachable!("the service runs no turn")
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!("the service runs no turn")
    }
    async fn shutdown(&self) {}
}

struct Server {
    world: Arc<World>,
    settings: Arc<Settings>,
    compactions: Arc<BackgroundCompactions>,
    service: BackgroundCompaction,
    clock: ManualClock,
}

fn server(fixture: &Value, case: &Value) -> Result<Server> {
    let clock = ManualClock::at(0);
    let world = Arc::new(World {
        records: Mutex::new(fixture["records"].clone()),
        session: Mutex::new(case["session"].clone()),
        prepare: case["prepare"].as_str().context("how")?.to_owned(),
        asked: Mutex::default(),
        gets: Mutex::default(),
        copies: Mutex::default(),
        waiting: Mutex::default(),
    });
    let env = Env {
        clock: Arc::new(clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    };
    let on = json!({ "backgroundCompactionEnabled": case["settings"] });
    let settings = Arc::new(Settings::new(&on)?);
    let reader: Arc<dyn SettingsReader> = settings.clone();
    let compactions = Arc::new(BackgroundCompactions::default());
    let services = BackgroundServices {
        env: Need::ready(Arc::new(env)),
        reads: Need::ready(world.clone()),
        sessions: Need::ready(Arc::new(Live(Arc::clone(&world)))),
        settings: Need::ready(reader),
    };
    let service = BackgroundCompaction::new(services, Arc::clone(&compactions));
    service.start();
    Ok(Server {
        world,
        settings,
        compactions,
        service,
        clock,
    })
}

impl Server {
    async fn settle(&self) {
        for _ in 0..4 {
            self.clock.advance(Duration::ZERO).await;
        }
    }

    async fn step(&self, number: usize, step: &Value) -> Result<()> {
        if !step["event"].is_null() {
            let event = &step["event"];
            let kind = event["type"].as_str().context("a type")?;
            let body = EventBody::from_json(kind, event["payload"].clone());
            let body = body.context("a known type")??;
            let at = Timestamp::from_epoch_millis(0).context("a time")?;
            let mut draft = EventDraft::new(parse(&event["threadId"]), at, body);
            draft.run_id = parse(&event["runId"]);
            let stored = StoredEvent {
                sequence: number as i64 + 1,
                command_id: None,
                event: draft.with_id(EventId::new(format!("event:{number}"))?),
            };
            if self.service.wants(&stored) {
                let handled = self.service.handle(&stored).await;
                handled.map_err(|error| anyhow::anyhow!(error))?;
            }
        } else if !step["records"].is_null() {
            *lock(&self.world.records) = step["records"].clone();
        } else if !step["session"].is_null() {
            *lock(&self.world.session) = step["session"].clone();
        } else if !step["settings"].is_null() {
            let on = json!({ "backgroundCompactionEnabled": step["settings"] });
            self.settings.update(&on)?;
        } else {
            let outcome = step["finish"].as_str().context("a step")?;
            let waiting = lock(&self.world.waiting).pop();
            if let Some(waiting) = waiting {
                // A compaction that was given up on hears nothing.
                let _ = waiting.send(outcome.to_owned());
            }
        }
        self.settle().await;
        Ok(())
    }

    fn observed(&self) -> Result<Value> {
        let thread = ProviderThreadId::new("provider-thread:1")?;
        let mut asked = std::mem::take(&mut *lock(&self.world.asked));
        asked.sort();
        let ready = self.compactions.ready(&thread);
        Ok(json!({
            "asked": asked,
            "gets": *lock(&self.world.gets),
            "held": self.compactions.has(&thread),
            "ready": ready.map(|copy| copy.prepared.native_thread_id),
        }))
    }
}

#[tokio::test]
async fn it_prepares_and_drops_copies_as_upstream_does() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let cases = fixture["cases"].as_array().context("cases")?;
    assert!(cases.len() > 35);
    let mut wrong = Vec::new();
    for case in cases {
        let name = case["name"].as_str().context("a name")?;
        let server = server(&fixture, case)?;
        server.settle().await;
        let steps = case["steps"].as_array().context("steps")?;
        for (number, step) in steps.iter().enumerate() {
            server.step(number, step).await?;
            let observed = server.observed()?;
            let expected = &case["observed"][number];
            if observed != *expected {
                wrong.push(format!(
                    "{name} step {number}: {observed} and not {expected}"
                ));
                break;
            }
        }
        server.service.stop().await;
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn a_stop_removes_ready_copies_and_gives_up_on_the_others() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let cases = fixture["cases"].as_array().context("cases")?;
    let case = |name: &str| {
        let found = cases.iter().find(|case| case["name"] == name);
        found.context("the case")
    };
    for (name, after_stop) in [
        ("near-the-point", "discard copy:1"),
        ("finishes-later", "cancelled"),
    ] {
        let case = case(name)?;
        let server = server(&fixture, case)?;
        server.settle().await;
        server.step(0, &case["steps"][0]).await?;
        server.observed()?;
        let stopped = tokio::time::timeout(Duration::from_secs(10), server.service.stop());
        stopped.await.context("the service stops")?;
        server.settle().await;
        let observed = server.observed()?;
        assert_eq!(observed["asked"], json!([after_stop]), "{name}");
        assert_eq!(observed["held"], false, "{name}");
    }
    Ok(())
}

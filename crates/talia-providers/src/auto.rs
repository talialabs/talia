//! What updating agents by themselves needs of the server: whether the settings
//! ask for it, and whether anything works, here or on the machine. Every server
//! also tells the machine when it works, whether or not it updates anything.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use talia_app::{Phase, Registry, Want};
use talia_kernel::{Env, EventFilter, EventSink, Reads, Subscription};
use talia_maintenance::{Gate, Unasked, machine_has_work, publish_work, run_unasked};
use talia_model::EventBody;
use talia_prims::Clock;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::maintain::Updates;
use crate::rpc::Source;

/// How long after a failed reading of the log it is read again.
const AGAIN: Duration = Duration::from_secs(5);

struct Open {
    settings: Settings,
    reads: Arc<dyn Reads>,
    temporary: PathBuf,
    clock: Arc<dyn Clock>,
}

#[async_trait]
impl Gate for Open {
    async fn open(&self) -> bool {
        let settings = (self.settings)();
        settings.auto_update_providers
            && settings.enable_provider_update_checks
            // What cannot be read counts as work.
            && matches!(self.reads.has_provider_work().await, Ok(false))
            && !machine_has_work(&self.temporary, &*self.clock)
    }
}

/// Says whether there is work, now and whenever an event may have changed that.
async fn watch_work(
    reads: Arc<dyn Reads>,
    sink: Arc<dyn EventSink>,
    clock: Arc<dyn Clock>,
    says: watch::Sender<bool>,
) {
    // False when it could not be read, which counts as work until it can.
    let look = async || match reads.has_provider_work().await {
        Ok(work) => {
            says.send_replace(work);
            true
        }
        Err(error) => {
            tracing::warn!(%error, "could not read whether agents work");
            says.send_replace(true);
            false
        }
    };
    loop {
        // The cursor before the reading, so that a change between the two is
        // replayed and not missed.
        match sink.latest_sequence(None).await {
            Ok(after_sequence) => {
                let mut read = look().await;
                let mut events = sink.subscribe(Subscription {
                    after_sequence,
                    filter: EventFilter::Lifecycle,
                    ..Subscription::default()
                });
                while read && let Some(Ok(stored)) = events.next().await {
                    if matches!(
                        stored.event.body,
                        EventBody::RunCreated(_)
                            | EventBody::RunUpdated(_)
                            | EventBody::ProviderThreadUpdated(_)
                            | EventBody::ThreadDeleted(_)
                    ) {
                        read = look().await;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not follow the work of agents");
                says.send_replace(true);
            }
        }
        clock.sleep(AGAIN).await;
    }
}

pub(crate) fn register(
    app: &mut Registry,
    providers: Source,
    updates: Arc<Updates>,
    settings: Settings,
) {
    let env = app.needs::<Env>();
    let reads: Want<dyn Reads> = app.wants::<dyn Reads>();
    let sink = app.wants::<dyn EventSink>();
    app.on_start(Phase::Background, move |stop: CancellationToken| {
        let providers = providers();
        let (clock, uuids) = {
            let env = env.get();
            (Arc::clone(&env.clock), Arc::clone(&env.uuids))
        };
        let (reads, sink) = (reads.get().cloned(), sink.get().cloned());
        let maintenance = providers.maintenance();
        let (updates, settings) = (Arc::clone(&updates), Arc::clone(&settings));
        async move {
            let (Some(reads), Some(sink), Some(maintenance)) = (reads, sink, maintenance) else {
                return Ok(());
            };
            let temporary = providers.temporary();
            let gate = Open {
                settings,
                reads: Arc::clone(&reads),
                temporary: temporary.clone(),
                clock: Arc::clone(&clock),
            };
            let fleet = Unasked {
                runner: Arc::clone(updates.runner(maintenance, providers)),
                gate: Arc::new(gate),
            };
            let (says, work) = watch::channel(false);
            let watched = watch_work(reads, sink, Arc::clone(&clock), says);
            let published = publish_work(temporary, Arc::clone(&clock), uuids, work);
            // Dropped when the server stops, which takes the lease away.
            tokio::spawn(stop.clone().run_until_cancelled_owned(async move {
                tokio::join!(watched, published);
            }));
            // On its own, so that a fault in a sweep does not take the lease.
            tokio::spawn(stop.run_until_cancelled_owned(async move {
                run_unasked(&fleet, clock).await;
            }));
            Ok(())
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::json;
    use talia_contracts::ServerSettings;
    use talia_kernel::testing::{FakeSink, id};
    use talia_kernel::{Guard, ReadError, RecordFilter, Write};
    use talia_model::{Event, EventDraft, EventId, Thread, ThreadId, TurnItem, TurnItemId};
    use talia_model::{RecordField, ThreadRecords};
    use talia_prims::ManualClock;

    use super::*;

    /// Only the one question; `None` when it cannot be read.
    #[derive(Default)]
    struct Answer(Mutex<Option<bool>>);

    #[async_trait]
    impl Reads for Answer {
        async fn has_provider_work(&self) -> Result<bool, ReadError> {
            let work = *self.0.lock().unwrap();
            work.ok_or(ReadError::NotBuilt("has_provider_work"))
        }

        async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
            Ok(None)
        }

        async fn thread_records(
            &self,
            _: &ThreadId,
            _: &[RecordField],
            _: RecordFilter,
        ) -> Result<ThreadRecords, ReadError> {
            Err(ReadError::NotBuilt("thread_records"))
        }

        async fn turn_item(
            &self,
            _: &ThreadId,
            _: &TurnItemId,
        ) -> Result<Option<TurnItem>, ReadError> {
            Ok(None)
        }
    }

    #[tokio::test]
    async fn it_may_update_only_when_asked_to_and_nothing_works() {
        let temporary = tempfile::tempdir().unwrap();
        let reads = Arc::new(Answer(Mutex::new(Some(false))));
        let auto = Arc::new(AtomicBool::new(false));
        let checks = Arc::new(AtomicBool::new(true));
        let settings: Settings = {
            let (auto, checks) = (auto.clone(), checks.clone());
            Arc::new(move || {
                let mut settings: ServerSettings = serde_json::from_value(json!({})).unwrap();
                settings.auto_update_providers = auto.load(Ordering::Relaxed);
                settings.enable_provider_update_checks = checks.load(Ordering::Relaxed);
                Arc::new(settings)
            })
        };
        let gate = Open {
            settings,
            reads: reads.clone(),
            temporary: temporary.path().to_owned(),
            clock: Arc::new(ManualClock::at(0)),
        };
        assert!(!gate.open().await);
        auto.store(true, Ordering::Relaxed);
        assert!(gate.open().await);
        checks.store(false, Ordering::Relaxed);
        assert!(!gate.open().await);
        checks.store(true, Ordering::Relaxed);
        for work in [Some(true), None] {
            *reads.0.lock().unwrap() = work;
            assert!(!gate.open().await);
        }
        *reads.0.lock().unwrap() = Some(false);
        let lease = temporary.path().join("t3code-provider-updates/work-a.lock");
        std::fs::create_dir_all(lease).unwrap();
        assert!(!gate.open().await);
    }

    #[tokio::test]
    async fn an_event_about_work_has_it_read_again() {
        let reads = Arc::new(Answer(Mutex::new(Some(false))));
        let sink = Arc::new(FakeSink::default());
        let (says, mut work) = watch::channel(true);
        let watched = tokio::spawn(watch_work(
            reads.clone(),
            sink.clone(),
            Arc::new(ManualClock::at(0)),
            says,
        ));
        work.wait_for(|work| !*work).await.unwrap();
        *reads.0.lock().unwrap() = Some(true);
        let thread: Thread = serde_json::from_value(json!({
            "createdBy": "user", "creationSource": "web", "id": "t", "projectId": "p",
            "title": "T", "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": null, "activeProviderThreadId": null,
            "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "t" },
            "forkedFrom": null,
            "createdAt": "1970-01-01T00:00:00.000Z", "updatedAt": "1970-01-01T00:00:00.000Z",
            "archivedAt": null, "settledOverride": null, "settledAt": null,
            "lastVisitedAt": null, "deletedAt": null,
        }))
        .unwrap();
        let at = thread.created_at;
        let event = Event {
            id: id::<EventId>("e"),
            draft: EventDraft::new(id("t"), at, EventBody::ThreadDeleted(Box::new(thread))),
        };
        let written = Write {
            events: vec![event],
            guard: Guard::default(),
            ..Write::default()
        };
        sink.write(written).await.unwrap();
        work.wait_for(|work| *work).await.unwrap();
        watched.abort();
    }

    /// A reading that fails counts as work until a later one succeeds.
    #[tokio::test]
    async fn a_failed_reading_says_work_and_is_tried_again() {
        let reads = Arc::new(Answer(Mutex::new(None)));
        let clock = ManualClock::at(0);
        let (says, mut work) = watch::channel(false);
        let watched = tokio::spawn(watch_work(
            reads.clone(),
            Arc::new(FakeSink::default()),
            Arc::new(clock.clone()),
            says,
        ));
        work.wait_for(|work| *work).await.unwrap();
        *reads.0.lock().unwrap() = Some(false);
        clock.advance(AGAIN).await;
        work.wait_for(|work| !*work).await.unwrap();
        watched.abort();
    }
}

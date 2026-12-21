//! The engine over the real log and its database, whose writer is a thread of
//! its own: what the fakes of the other tests assume must hold there too.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use talia_app::{Feature, Need, Registry};
use talia_engine::EngineFeature;
use talia_kernel::testing::{FakeReads, UpsertOverlay, env};
use talia_kernel::*;
use talia_log::LogFeature;
use talia_model::*;
use talia_prims::{SystemClock, timeout};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::support::{archive, command, handler, thread};

struct Rest {
    store: Arc<Store>,
    seen: mpsc::UnboundedSender<String>,
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "test"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(self.store.clone());
        // Real time, but nothing here waits for it unless something is broken.
        app.provides(Arc::new(Env {
            clock: Arc::new(SystemClock::new()),
            ..env()
        }));
        app.provides::<dyn Reads>(Arc::new(FakeReads::default()));
        app.provides::<dyn Overlay>(Arc::new(UpsertOverlay));
        // Creates the thread and asks for a title.
        app.command(
            "thread.archive",
            handler(|cx, command| {
                let thread_id = command.thread_id().clone();
                let created = thread(thread_id.as_str(), json!({}));
                cx.emit(EventDraft::new(
                    thread_id.clone(),
                    cx.now(),
                    EventBody::ThreadCreated(Box::new(created)),
                ));
                cx.plan.effects.push(PendingEffect {
                    id: format!("effect:{}", command.command_id()),
                    command_id: command.command_id().clone(),
                    thread_id,
                    request: EffectRequest::TitleGenerate {
                        kind: TitleKind::Regenerate,
                    },
                    available_at: None,
                });
                Box::pin(async { Ok(()) })
            }),
        );
        app.command("thread.visit", handler(|_, _| Box::pin(async { Ok(()) })));
        // Cancels the title.
        app.command(
            "thread.stop",
            handler(|cx, command| {
                let thread_id = command.thread_id().clone();
                let stopped = thread(thread_id.as_str(), json!({ "title": "stopped" }));
                cx.emit(EventDraft::new(
                    thread_id,
                    cx.now(),
                    EventBody::ThreadMetadataUpdated(Box::new(stopped)),
                ));
                cx.plan.cancel_effects = Some(CancelEffects {
                    thread_ids: Vec::new(),
                    kinds: vec!["thread-title.generate"],
                    reason: "stopped".into(),
                });
                Box::pin(async { Ok(()) })
            }),
        );
        app.effect("thread-title.generate", Arc::new(Title(self.seen.clone())));
        app.reactor(Arc::new(Sees(self.seen.clone())));
    }
}

/// Works at once. On the thread `stuck` it waits for its end.
struct Title(mpsc::UnboundedSender<String>);

#[async_trait]
impl EffectHandler for Title {
    async fn execute(
        &self,
        effect: &PendingEffect,
        will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let _ = self
            .0
            .send(format!("title {} {will_retry}", effect.thread_id));
        if effect.thread_id.as_str() == "stuck" {
            cancelled.cancelled().await;
            let _ = self.0.send("title cancelled".into());
        }
        Ok(())
    }
}

struct Sees(mpsc::UnboundedSender<String>);

#[async_trait]
impl Reactor for Sees {
    fn name(&self) -> &'static str {
        "sees"
    }
    fn wants(&self, _: &StoredEvent) -> bool {
        true
    }
    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let _ = self.0.send(format!("event {}", event.sequence));
        Ok(())
    }
}

/// The next `count` things that happen, sorted: the lanes and the reactors are
/// not in step.
async fn next(seen: &mut mpsc::UnboundedReceiver<String>, count: usize) -> Vec<String> {
    let mut all = Vec::new();
    for _ in 0..count {
        let one = timeout(&SystemClock::new(), Duration::from_secs(10), seen.recv()).await;
        all.push(one.unwrap_or_else(|| panic!("only {all:?}")).expect("open"));
    }
    all.sort();
    all
}

type Probed = (Need<dyn Dispatcher>, Need<dyn Outbox>);
struct Probe(Mutex<Option<Probed>>);

impl Feature for Probe {
    fn name(&self) -> &'static str {
        "probe"
    }
    fn register(&self, app: &mut Registry) {
        *self.0.lock().expect("probe") = Some((app.needs(), app.needs()));
    }
}

#[tokio::test]
async fn a_command_runs_through_the_database_and_its_effect_follows() {
    let directory = TempDir::new().expect("a directory");
    let options = Options::new(StateDir::new(directory.path()));
    let store = Arc::new(Store::open(options).await.expect("opens"));
    let (send, mut seen) = mpsc::unbounded_channel();
    let rest = Rest { store, seen: send };
    let probe = Probe(Mutex::default());
    let app = talia_app::assemble(&[&LogFeature, &EngineFeature, &rest, &probe]);
    let app = app.expect("the features fit");
    let (dispatcher, outbox) = probe.0.lock().expect("probe").take().expect("registered");
    let stop = CancellationToken::new();
    for (_, _, hook) in &app.start {
        hook(stop.clone()).await.expect("starts");
    }
    let dispatch = async |command: Command| {
        let options = DispatchOptions::default();
        dispatcher.get().dispatch(command, options).await
    };

    let first = dispatch(archive("c1", "t")).await.expect("accepted");
    assert_eq!((first.sequence, first.events.len()), (1, 1));
    assert_eq!(next(&mut seen, 2).await, ["event 1", "title t true"]);
    let again = dispatch(archive("c1", "t")).await.expect("replayed");
    assert!(again.replayed);
    assert_eq!(again.events, first.events);

    // One that changes nothing has a receipt.
    let visit = command(json!({
        "type": "thread.visit", "commandId": "c2", "threadId": "t",
        "visitedAt": "1970-01-01T00:00:00.000Z",
    }));
    let visited = dispatch(visit.clone()).await.expect("accepted");
    assert_eq!((visited.sequence, visited.replayed), (1, false));
    assert!(dispatch(visit).await.expect("replayed").replayed);

    // A refusal is stored.
    let unpin = command(json!({ "type": "thread.unpin", "commandId": "c3", "threadId": "t" }));
    dispatch(unpin.clone()).await.expect_err("not built");
    let refused = dispatch(unpin).await.expect_err("stored");
    assert!(matches!(refused, DispatchError::PreviouslyRejected { .. }));

    // A command stops a running effect.
    dispatch(archive("c4", "stuck")).await.expect("accepted");
    assert_eq!(next(&mut seen, 2).await, ["event 2", "title stuck true"]);
    let stopping = command(json!({
        "type": "thread.stop", "commandId": "c5", "threadId": "stuck",
    }));
    dispatch(stopping).await.expect("accepted");
    assert_eq!(next(&mut seen, 2).await, ["event 3", "title cancelled"]);

    for (_, hook) in &app.stop {
        hook().await.expect("stops");
    }
    stop.cancel();
    // Everything was settled.
    let left = outbox.get().reconcile_after_process_loss().await;
    assert_eq!(left.expect("reads"), (0, 0));
}

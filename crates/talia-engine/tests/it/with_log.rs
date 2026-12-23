//! The engine over the real log and its database, whose writer is a thread of
//! its own: what the fakes of the other tests assume must hold there too.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use talia_app::{App, Feature, Need, Registry};
use talia_engine::{EngineFeature, text};
use talia_kernel::testing::{FakeReads, UpsertOverlay, env};
use talia_kernel::*;
use talia_log::LogFeature;
use talia_model::*;
use talia_prims::{SystemClock, timeout};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::support::{Setup, archive, handler, may_change_nothing, simple, thread};

struct Rest {
    store: Arc<Store>,
    setup: Setup,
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
        (self.setup)(app);
    }
}

fn title_commands(app: &mut Registry, seen: &mpsc::UnboundedSender<String>) {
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
    app.effect("thread-title.generate", Arc::new(Title(seen.clone())));
    app.reactor(Arc::new(Sees(seen.clone())));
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

struct Server {
    app: App,
    dispatcher: Arc<dyn Dispatcher>,
    outbox: Arc<dyn Outbox>,
    stop: CancellationToken,
    store: Arc<Store>,
    _directory: TempDir,
}

impl Server {
    async fn start(setup: Setup) -> Self {
        let directory = TempDir::new().expect("a directory");
        let options = Options::new(StateDir::new(directory.path()));
        let store = Arc::new(Store::open(options).await.expect("opens"));
        let probe = Probe(Mutex::default());
        let rest = Rest {
            store: store.clone(),
            setup,
        };
        let app = talia_app::assemble(&[&LogFeature, &EngineFeature, &rest, &probe]);
        let app = app.expect("the features fit");
        let (dispatcher, outbox) = probe.0.lock().expect("probe").take().expect("registered");
        let stop = CancellationToken::new();
        for (_, _, hook) in &app.start {
            hook(stop.clone()).await.expect("starts");
        }
        Self {
            app,
            dispatcher: dispatcher.get().clone(),
            outbox: outbox.get().clone(),
            stop,
            store,
            _directory: directory,
        }
    }

    async fn dispatch(&self, command: Command) -> Result<Dispatched, DispatchError> {
        let options = DispatchOptions::default();
        self.dispatcher.dispatch(command, options).await
    }

    async fn stop(&self) {
        for (_, hook) in &self.app.stop {
            hook().await.expect("stops");
        }
        self.stop.cancel();
    }
}

#[tokio::test]
async fn a_command_runs_through_the_database_and_its_effect_follows() {
    let (send, mut seen) = mpsc::unbounded_channel();
    let server = Server::start(Box::new(move |app| title_commands(app, &send))).await;

    let first = server.dispatch(archive("c1", "t")).await.expect("accepted");
    assert_eq!((first.sequence, first.events.len()), (1, 1));
    assert_eq!(next(&mut seen, 2).await, ["event 1", "title t true"]);
    let again = server.dispatch(archive("c1", "t")).await.expect("replayed");
    assert!(again.replayed);
    assert_eq!(again.events, first.events);

    // A refusal is stored.
    let unpin = simple("thread.unpin", "c3", "t");
    server.dispatch(unpin.clone()).await.expect_err("not built");
    let refused = server.dispatch(unpin).await.expect_err("stored");
    assert!(matches!(refused, DispatchError::PreviouslyRejected { .. }));

    // A command stops a running effect.
    let archived = server.dispatch(archive("c4", "stuck")).await;
    archived.expect("accepted");
    assert_eq!(next(&mut seen, 2).await, ["event 2", "title stuck true"]);
    let stopped = server.dispatch(simple("thread.stop", "c5", "stuck")).await;
    stopped.expect("accepted");
    assert_eq!(next(&mut seen, 2).await, ["event 3", "title cancelled"]);

    server.stop().await;
    // Everything was settled.
    let left = server.outbox.reconcile_after_process_loss().await;
    assert_eq!(left.expect("reads"), (0, 0));
}

#[tokio::test]
async fn a_command_that_may_change_nothing_is_stored() {
    let server = Server::start(Box::new(|app| {
        for command in may_change_nothing() {
            let silent = handler(|_, _| Box::pin(async { Ok(()) }));
            app.command(command.kind(), silent);
        }
    }))
    .await;
    for command in may_change_nothing() {
        for replayed in [false, true] {
            let done = server.dispatch(command.clone()).await;
            let done = done.unwrap_or_else(|error| panic!("{}: {error:?}", command.kind()));
            assert_eq!((done.sequence, done.replayed), (0, replayed));
            assert!(done.events.is_empty());
        }
    }
    server.stop().await;
}

/// A real refusal: the database may not grow, which SQLite calls full.
#[tokio::test]
async fn a_full_database_is_told_as_upstream_tells_it() {
    let server = Server::start(Box::new(|app| {
        app.command(
            "thread.archive",
            handler(|cx, command| {
                let thread_id = command.thread_id().clone();
                let title = "x".repeat(4 << 20);
                let created = thread(thread_id.as_str(), json!({ "title": title }));
                cx.emit(EventDraft::new(
                    thread_id,
                    cx.now(),
                    EventBody::ThreadCreated(Box::new(created)),
                ));
                Box::pin(async { Ok(()) })
            }),
        );
    }))
    .await;
    // Not below what it has: it cannot take a page more.
    let limit = server.store.exclusive(|conn| {
        conn.query_row("PRAGMA max_page_count = 1", [], |row| row.get::<_, i64>(0))
            .map_err(talia_store::Error::from)
    });
    assert!(limit.await.expect("limited") > 1);

    let error = server.dispatch(archive("c1", "t")).await.expect_err("full");
    let full = "The T3 Code server could not save this change because its database or disk is \
                full (SQLITE_FULL). Free space on the machine running the server, then retry. If \
                space is available, check the server logs for a database size limit.";
    let sent = text::wire(&talia_kernel::testing::id("c1"), "thread.archive", &error);
    assert_eq!(
        (sent["message"].as_str(), sent["detail"].as_str()),
        (Some(full), Some(full))
    );
    server.stop().await;
}

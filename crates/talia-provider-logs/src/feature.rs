//! Upstream's `layerProviderEventLoggers` (`server.ts`): the store of the
//! state folder, the sink the adapters record through, and what the server
//! itself made of it, which upstream's stream `orchestration` is for.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::{FutureExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{Feature, HookError, Phase, Registry, ServerOptions};
use talia_kernel::{Env, EventFilter, EventSink, EventStream, Subscription};
use talia_prims::clock::timeout;
use talia_provider::NativeSink;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::native::Sink;
use crate::record::Stream;
use crate::store::{Limits, Store};

/// How long a start and a stop wait for a disk that does not answer.
const PATIENCE: Duration = Duration::from_secs(5);

type Follower = Arc<Mutex<Option<(CancellationToken, JoinHandle<()>)>>>;

/// Provides [`NativeSink`]. Register it before the sessions: the stop hooks run
/// in reverse, so the log closes after the agents have.
pub struct ProviderLogsFeature;

impl Feature for ProviderLogsFeature {
    fn name(&self) -> &'static str {
        "provider-logs"
    }

    fn register(&self, app: &mut Registry) {
        let sink = Sink::default();
        app.provides::<dyn NativeSink>(Arc::new(sink.clone()));
        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let events = app.wants::<dyn EventSink>();
        let follower = Follower::default();

        let (opening, following) = (sink.clone(), Arc::clone(&follower));
        app.on_start(Phase::Configure, move |_| {
            let (sink, follower) = (opening.clone(), Arc::clone(&following));
            let path = options.get().state_dir.join("logs/provider/events.log");
            let clock = Arc::clone(&env.get().clock);
            let events = events.get().cloned();
            async move {
                let waited = Arc::clone(&clock);
                // On a task of its own, so that it finishes later if need be.
                let open = tokio::spawn(async move {
                    match Store::open(&path, Limits::default(), clock).await {
                        Ok(store) => {
                            store.hide(&environment(std::env::vars_os()));
                            sink.attach(store);
                        }
                        Err(error) => {
                            tracing::warn!(%error, "there is no provider event log");
                        }
                    }
                    sink
                });
                let Some(Ok(sink)) = timeout(&*waited, PATIENCE, open).await else {
                    tracing::warn!("the provider event log takes long to open");
                    return Ok(());
                };
                if let (Some(events), Some(store)) = (events, sink.store()) {
                    let after = events.latest_sequence(None).await?;
                    let stream = subscribe(&*events, after);
                    let finish = CancellationToken::new();
                    let task = tokio::spawn(follow(stream, store.clone(), finish.clone()));
                    *follower.lock().unwrap_or_else(PoisonError::into_inner) = Some((finish, task));
                }
                Ok::<_, HookError>(())
            }
        });

        let env = app.needs::<Env>();
        app.on_stop(move || {
            let (sink, follower) = (sink.clone(), Arc::clone(&follower));
            let clock = Arc::clone(&env.get().clock);
            async move {
                let follower = follower
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                let closing = async {
                    if let Some((finish, task)) = follower {
                        finish.cancel();
                        let _ = task.await;
                    }
                    if let Some(store) = sink.store() {
                        store.close().await;
                    }
                };
                if timeout(&*clock, PATIENCE, closing).await.is_none() {
                    tracing::warn!("the provider event log was not written out");
                }
                Ok(())
            }
        });
    }
}

/// The server's own environment, which its agents get, as [`Store::hide`]
/// reads variables.
fn environment(variables: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> Value {
    let variables = variables
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)));
    let variables: serde_json::Map<_, _> = variables
        .map(|(name, value)| (name, value.into()))
        .collect();
    json!({ "env": variables })
}

fn subscribe(events: &dyn EventSink, after_sequence: i64) -> EventStream {
    events.subscribe(Subscription {
        thread_id: None,
        after_sequence,
        through_sequence: None,
        kind: None,
        // A message is in its turn item too, and is written once that way.
        filter: EventFilter::WithTurnItems,
        bounded: true,
    })
}

/// Records each committed event in its thread's file, until `finish` and then
/// what has already arrived.
async fn follow(mut events: EventStream, store: Store, finish: CancellationToken) {
    let mut finishing = false;
    loop {
        let next = if finishing {
            events.next().now_or_never().flatten()
        } else {
            tokio::select! {
                biased;
                () = finish.cancelled() => {
                    finishing = true;
                    continue;
                }
                next = events.next() => next,
            }
        };
        match next {
            Some(Ok(stored)) => match serde_json::to_value(&stored.event) {
                Ok(event) => {
                    let thread = stored.event.thread_id.as_str();
                    store.write(Stream::Orchestration, Some(thread), &event);
                }
                Err(error) => tracing::warn!(%error, "an event could not be recorded"),
            },
            Some(Err(error)) => {
                tracing::warn!(%error, "the provider event log lost the server's events");
                return;
            }
            None => return,
        }
    }
}

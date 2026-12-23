//! Upstream's `layerProviderEventLoggers` (`server.ts`): the store of the
//! state folder, the sink the adapters record through, and what the server
//! itself made of it, which upstream's stream `orchestration` is for.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::{FutureExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{Feature, HookError, Phase, Registry, ServerOptions};
use talia_kernel::{Env, EventFilter, EventSink, EventStream, Subscription};
use talia_prims::Clock;
use talia_prims::clock::timeout;
use talia_provider::NativeSink;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::native::Sink;
use crate::record::Stream;
use crate::store::{Limits, Store};

/// How long a start and a stop wait for a disk that does not answer.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long the follower waits when its subscription brought nothing.
const RETRY_AFTER: Duration = Duration::from_secs(1);

type Follower = Arc<Mutex<Option<JoinHandle<()>>>>;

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
        let finish = CancellationToken::new();

        let (opening, following) = (sink.clone(), Arc::clone(&follower));
        let stopping = finish.clone();
        app.on_start(Phase::Configure, move |_| {
            let (sink, follower) = (opening.clone(), Arc::clone(&following));
            let finish = stopping.clone();
            let path = options.get().state_dir.join("logs/provider/events.log");
            let clock = Arc::clone(&env.get().clock);
            let events = events.get().cloned();
            async move {
                // From here on, however long the store takes.
                let events = match events {
                    Some(events) => Some((events.latest_sequence(None).await?, events)),
                    None => None,
                };
                let waited = Arc::clone(&clock);
                // On a task of its own, so that it finishes later if need be.
                let open = tokio::spawn(async move {
                    let store = Store::open(&path, Limits::default(), Arc::clone(&clock));
                    let store = match store.await {
                        Ok(store) => store,
                        Err(error) => {
                            tracing::warn!(%error, "there is no provider event log");
                            return;
                        }
                    };
                    store.hide(&environment(std::env::vars_os()));
                    sink.attach(store.clone());
                    if let Some((after, events)) = events {
                        let subscribed = move |after| subscribe(&*events, after);
                        let task = tokio::spawn(follow(subscribed, after, store, finish, clock));
                        *follower.lock().unwrap_or_else(PoisonError::into_inner) = Some(task);
                    }
                });
                if timeout(&*waited, PATIENCE, open).await.is_none() {
                    tracing::warn!("the provider event log takes long to open");
                }
                Ok::<_, HookError>(())
            }
        });

        let env = app.needs::<Env>();
        app.on_stop(move || {
            let (sink, follower) = (sink.clone(), Arc::clone(&follower));
            let finish = finish.clone();
            let clock = Arc::clone(&env.get().clock);
            async move {
                let follower = follower
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                finish.cancel();
                let closing = async {
                    if let Some(task) = follower {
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
async fn follow(
    subscribed: impl Fn(i64) -> EventStream,
    mut after: i64,
    store: Store,
    finish: CancellationToken,
    clock: Arc<dyn Clock>,
) {
    let mut events = subscribed(after);
    let mut finishing = false;
    // Whether the last subscription brought anything.
    let mut heard = false;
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
            Some(Ok(stored)) => {
                after = stored.sequence;
                heard = true;
                match serde_json::to_value(&stored.event) {
                    Ok(event) => {
                        let thread = stored.event.thread_id.as_str();
                        store.write(Stream::Orchestration, Some(thread), &event);
                    }
                    Err(error) => tracing::warn!(%error, "an event could not be recorded"),
                }
            }
            // One that fell behind, above all: it goes on where it broke off.
            Some(Err(error)) => {
                tracing::warn!(%error, after, "the provider event log lost the server's events");
                if finishing {
                    return;
                }
                if !heard {
                    tokio::select! {
                        () = finish.cancelled() => return,
                        () = clock.sleep(RETRY_AFTER) => {}
                    }
                }
                heard = false;
                events = subscribed(after);
            }
            None => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use futures_util::stream;
    use talia_kernel::SinkError;
    use talia_model::StoredEvent;
    use talia_prims::ManualClock;

    use super::*;

    fn stored(sequence: i64) -> Arc<StoredEvent> {
        let event = json!({
            "id": format!("event-{sequence}"),
            "threadId": "one",
            "occurredAt": "2030-01-01T00:00:00.000Z",
            "type": "run.output-submitted",
            "runId": "run",
            "payload": { "runId": "run", "output": { "value": sequence, "submittedAt": "x" } },
        });
        Arc::new(StoredEvent {
            sequence,
            command_id: None,
            event: serde_json::from_value(event).unwrap(),
        })
    }

    /// A subscription that overflows is taken up again where it broke off.
    #[tokio::test]
    async fn the_follower_goes_on_after_it_lost_the_events() {
        let folder = tempfile::tempdir().unwrap();
        let clock: Arc<dyn Clock> = Arc::new(ManualClock::at(1_900_000_000_000));
        let path = folder.path().join("events.log");
        let store = Store::open(&path, Limits::default(), Arc::clone(&clock))
            .await
            .unwrap();
        let subscribed = |after| {
            let lost = || SinkError::Stream {
                thread_id: None,
                cause: None,
            };
            let events = match after {
                0 => vec![Ok(stored(1)), Err(lost())],
                1 => vec![Ok(stored(2))],
                _ => Vec::new(),
            };
            stream::iter(events).boxed()
        };
        let finish = CancellationToken::new();
        follow(subscribed, 0, store.clone(), finish, clock).await;
        store.close().await;
        let content = fs::read_to_string(folder.path().join("events.one.log")).unwrap();
        assert_eq!(content.lines().count(), 2, "{content}");
    }
}

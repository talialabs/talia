//! Runs for an agent that goes on by itself (`ProviderContinuationService.ts`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Need;
use talia_contracts::stored;
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::*;
use talia_provider::{ContinuationDelivery, ContinuationRequest, Continuations};
use talia_session_effects::{ContinuationService, Services};

use crate::world::{Scenario, World, read, recording};

/// Accepts every message and answers with its run.
#[derive(Default)]
struct Accepts(Mutex<Vec<Value>>);

impl Accepts {
    async fn commands(&self, count: usize) -> Vec<Value> {
        for _ in 0..1000 {
            let sent = self.0.lock().expect("the lock").clone();
            if sent.len() >= count {
                return sent;
            }
            tokio::task::yield_now().await;
        }
        panic!(
            "no {count} commands: {:?}",
            self.0.lock().expect("the lock")
        );
    }
}

fn run(message_id: &Value, status: &str, started_at: Value) -> EventBody {
    let run = json!({
        "id": "run:2", "threadId": "thread:1", "ordinal": 2, "providerInstanceId": "claude-1",
        "modelSelection": { "instanceId": "claude-1", "model": "claude-test" },
        "providerThreadId": "provider-thread:main", "userMessageId": message_id,
        "rootNodeId": "node:root:2", "activeAttemptId": "run-attempt:2:1", "status": status,
        "requestedAt": "2026-01-02T03:04:00.000Z", "startedAt": started_at, "completedAt": null,
        "checkpointId": null, "contextHandoffId": null,
    });
    let run = Box::new(read(&run));
    match status {
        "queued" => EventBody::RunCreated(run),
        _ => EventBody::RunUpdated(run),
    }
}

fn stored_event(body: EventBody) -> Arc<StoredEvent> {
    let now = Timestamp::from_epoch_millis(0).expect("as recorded");
    Arc::new(StoredEvent {
        sequence: 1,
        command_id: None,
        event: EventDraft::new(id("thread:1"), now, body).with_id(id("event:1")),
    })
}

#[async_trait]
impl Dispatcher for Accepts {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(command) = command else {
            unreachable!("only messages are sent")
        };
        let sent = stored::to_value(&command).expect("as recorded");
        let events = vec![stored_event(run(&sent["messageId"], "queued", Value::Null))];
        self.0.lock().expect("the lock").push(sent);
        Ok(Dispatched {
            sequence: 1,
            events,
            replayed: false,
        })
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        unreachable!("a message takes its own lock")
    }
}

struct Started {
    service: Arc<ContinuationService>,
    requests: Arc<Continuations>,
    retired: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Started {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Started {
    fn new(services: Services) -> Self {
        let requests = Arc::new(Continuations::default());
        let service = Arc::new(ContinuationService::new(services, Arc::clone(&requests)));
        Self {
            task: tokio::spawn(Arc::clone(&service).run()),
            service,
            requests,
            retired: Arc::default(),
        }
    }

    fn offer(&self, detail: Option<&str>, notification: Option<Value>) {
        self.offer_as(detail, notification, true);
    }

    /// `current` says whether the request still stands.
    fn offer_as(&self, detail: Option<&str>, notification: Option<Value>, current: bool) {
        let retired = Arc::clone(&self.retired);
        self.requests.offer(ContinuationRequest {
            delivery: ContinuationDelivery::Buffered,
            thread_id: id("thread:1"),
            provider_thread_id: id("provider-thread:main"),
            driver: id("claudeAgent"),
            detail: detail.map(str::to_owned),
            notification: notification.map(|it| Box::new(read(&it))),
            current: Arc::new(move || current),
            retire: Arc::new(move || {
                retired.fetch_add(1, Ordering::SeqCst);
            }),
        });
    }

    async fn retired(&self, count: usize) {
        for _ in 0..1000 {
            if self.retired.load(Ordering::SeqCst) == count {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("retired {} times", self.retired.load(Ordering::SeqCst));
    }

    /// The run of this message changed.
    async fn updated(&self, message_id: &Value, status: &str, started_at: Value) {
        let event = stored_event(run(message_id, status, started_at));
        if self.service.wants(&event) {
            self.service.handle(&event).await.expect("as recorded");
        }
    }
}

fn world(thread: Value, change: impl FnOnce(&mut Scenario)) -> Arc<World> {
    let recording = recording();
    let mut whole = recording.thread;
    for (key, value) in thread.as_object().expect("as recorded") {
        whole[key] = value.clone();
    }
    let mut scenario = recording.scenarios.into_iter().next().expect("as recorded");
    change(&mut scenario);
    World::new(&whole, scenario)
}

#[tokio::test]
async fn a_request_that_no_longer_stands_gets_no_run() {
    let accepts = Arc::new(Accepts::default());
    let started = Started::new(Services {
        dispatcher: Need::ready(accepts.clone()),
        ..world(json!({}), |_| {}).services()
    });
    // The user stopped the work between the request and its turn.
    started.offer_as(Some("It is built"), None, false);
    started.retired(1).await;
    started.offer(Some("It is done"), None);
    let sent = accepts.commands(1).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], "It is done");
}

#[tokio::test]
async fn an_agent_that_goes_on_gets_a_run() {
    let accepts = Arc::new(Accepts::default());
    let started = Started::new(Services {
        dispatcher: Need::ready(accepts.clone()),
        ..world(json!({}), |_| {}).services()
    });
    let notification = json!({
        "source": { "kind": "monitor" }, "outcome": "completed", "summary": "Monitor finished",
    });
    started.offer(Some("It is built"), Some(notification.clone()));
    started.offer(None, None);
    let sent = accepts.commands(2).await;
    let message_id = sent[0]["messageId"].as_str().unwrap();
    assert!(message_id.starts_with("message:thread:thread%3A1:ordinal:1:"));
    let expected = json!({
        "type": "message.dispatch",
        "commandId": format!("provider-continuation:{message_id}"),
        "threadId": "thread:1",
        "messageId": message_id,
        "text": "It is built",
        "notification": notification,
        "attachments": [],
        "dispatchMode": { "type": "queue_after_active" },
        "createdBy": "agent",
        "creationSource": "provider",
    });
    assert_eq!(sent[0], expected);
    assert_eq!(sent[1]["text"], "Background task completed.");
    let unknown = json!({
        "source": { "kind": "background_task" },
        "outcome": "updated",
        "summary": "Background activity updated",
    });
    assert_eq!(sent[1]["notification"], unknown);

    // The first run starts, the second is cancelled while it waits.
    let (first, second) = (&sent[0]["messageId"], &sent[1]["messageId"]);
    let at = json!("2026-01-02T03:05:00.000Z");
    started.updated(first, "running", at.clone()).await;
    started.updated(first, "completed", at).await;
    started.retired(0).await;
    started.updated(second, "cancelled", Value::Null).await;
    started.updated(second, "cancelled", Value::Null).await;
    started.retired(1).await;
}

#[tokio::test]
async fn a_request_without_a_run_is_retired() {
    let away = json!({ "archivedAt": "2026-01-02T03:05:00.000Z" });
    let worlds = [
        world(away, |_| {}),
        world(json!({}), |scenario| scenario.disabled = true),
        world(json!({}), |scenario| scenario.dispatch_fails = true),
    ];
    for world in worlds {
        let started = Started::new(world.services());
        started.offer(None, None);
        started.retired(1).await;
    }
}

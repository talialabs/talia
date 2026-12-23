//! The sync of linked pull requests over a host and threads of our own, with
//! the real decisions, against what upstream asked its host and told its
//! threads (`record.sh sync`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_fold::{MemoryOverlay, PullRequestKey};
use talia_kernel::testing::{CountingUuids, FakeReads, UpsertOverlay};
use talia_kernel::{
    CommandHandler, CommandTable, Decide, DispatchError, DispatchOptions, Dispatched, Dispatcher,
    Env, KeyedLocks, Overlay, Reads, ThreadGuard,
};
use talia_model::{Command, EventBody, Thread, ThreadId, ThreadRecords};
use talia_prims::ManualClock;
use talia_pull_requests::{
    LinkedThreads, PullRequestCommands, ReadFailure, Reason, SyncHost, Syncer,
};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

const NOW: i64 = 1_700_000_000_000;

fn recorded() -> Vec<Value> {
    serde_json::from_str(include_str!("../upstream/expected/sync.json")).unwrap()
}

/// The host, and the engine of threads that are all one server's.
struct World {
    answers: Mutex<Value>,
    reads: Mutex<Vec<String>>,
    commands: Mutex<Vec<Value>>,
    refuse: Mutex<u64>,
    threads: Mutex<BTreeMap<String, ThreadRecords>>,
    env: Env,
    clock: ManualClock,
    events: UnboundedSender<(ThreadId, EventBody)>,
}

fn failure(error: &Value, operation: &'static str) -> ReadFailure {
    let (reason, detail) = match error.as_str() {
        None => (Reason::RateLimited(error["retryAt"].as_i64()), "wait"),
        Some("not-found") => (Reason::NotFound, "not found"),
        Some("down") => (Reason::Failed, "down"),
        Some("cli-unauthenticated") => (Reason::Unauthenticated, "signed out"),
        Some(_) => (Reason::Unsupported, "unsupported"),
    };
    ReadFailure {
        reason,
        detail: detail.to_owned(),
        operation,
    }
}

impl World {
    fn read(&self, what: &str, reference: &Value) -> Value {
        let text = |name: &str| reference[name].as_str().unwrap().to_owned();
        let (host, repository) = (text("host"), text("repository"));
        self.reads.lock().unwrap().push(format!(
            "{what} {} {host}/{repository}#{}",
            text("projectId"),
            reference["number"]
        ));
        self.answers.lock().unwrap()[reference["number"].to_string()].clone()
    }

    async fn run(&self, command: Command) -> Result<(), DispatchError> {
        let id = command.thread_id().clone();
        let records = self.threads.lock().unwrap()[id.as_str()].clone();
        let reads: Arc<dyn Reads> = Arc::new(FakeReads::with(records));
        let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
        let lock = KeyedLocks::default().thread(id.clone()).await;
        let table = CommandTable::default();
        let mut cx = Decide::new(&lock, &self.env, &reads, &overlay, &table);
        let commands = PullRequestCommands::new(Want::absent(), Want::absent());
        commands.decide(&mut cx, &command).await?;
        let events = cx.plan.events;
        let mut threads = self.threads.lock().unwrap();
        MemoryOverlay.apply(threads.get_mut(id.as_str()).unwrap(), &events);
        for event in events {
            let _ = self.events.send((id.clone(), event.body.clone()));
        }
        Ok(())
    }

    fn thread(&self, id: &str) -> Thread {
        self.threads.lock().unwrap()[id].thread.clone()
    }

    fn put(&self, thread: Thread) {
        let id = thread.id.to_string();
        self.threads
            .lock()
            .unwrap()
            .insert(id, ThreadRecords::of(thread));
    }
}

#[async_trait]
impl SyncHost for World {
    async fn summary(&self, reference: &Value) -> Result<Value, ReadFailure> {
        let said = self.read("summary", reference);
        if !said["error"].is_null() {
            return Err(failure(&said["error"], "summary"));
        }
        let mut summary = said["summary"].clone();
        if summary["url"].is_null() {
            let text = |name: &str| reference[name].as_str().unwrap();
            let (host, repository) = (text("host"), text("repository"));
            let number = &reference["number"];
            summary["url"] = json!(format!("https://{host}/{repository}/pull/{number}"));
        }
        Ok(summary)
    }

    async fn stack(&self, reference: &Value) -> Result<Value, ReadFailure> {
        let said = self.read("stack", reference);
        match &said["stackError"] {
            Value::Null => Ok(said["stack"].clone()),
            error => Err(failure(error, "stack")),
        }
    }

    async fn invalidate(&self, reference: &Value) {
        self.read("invalidate", reference);
    }

    async fn batches(&self, _reference: &Value) -> bool {
        true
    }
}

#[async_trait]
impl LinkedThreads for World {
    async fn linked(&self, only: Option<&ThreadId>) -> Vec<Thread> {
        let threads = self.threads.lock().unwrap();
        let mut linked: Vec<Thread> = threads
            .values()
            .map(|records| records.thread.clone())
            .filter(|thread| only.is_none_or(|only| *only == thread.id))
            .collect();
        linked.sort_by_key(|thread| (thread.updated_at, thread.id.to_string()));
        linked
    }
}

#[async_trait]
impl Dispatcher for World {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(client) = &command else {
            panic!("an internal command: {command:?}");
        };
        let mut told = serde_json::to_value(client).unwrap();
        let id = told.as_object_mut().unwrap().remove("commandId").unwrap();
        assert!(id.as_str().unwrap().starts_with("server:pr-"), "{id}");
        let refused = {
            let mut refuse = self.refuse.lock().unwrap();
            let refused = *refuse > 0;
            *refuse = refuse.saturating_sub(1);
            refused
        };
        if refused {
            told["refused"] = json!(true);
        }
        self.commands.lock().unwrap().push(told);
        if refused {
            return Err(DispatchError::Projection {
                thread_id: command.thread_id().clone(),
                cause: None,
            });
        }
        self.run(command).await?;
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        KeyedLocks::default().thread(thread_id.clone()).await
    }
}

/// Lets what was asked for come to an end.
async fn calm(syncer: &Arc<Syncer>, events: &mut UnboundedReceiver<(ThreadId, EventBody)>) {
    loop {
        syncer.drain().await;
        let Ok((id, body)) = events.try_recv() else {
            return;
        };
        syncer.follow(&id, &body).await;
        while let Ok((id, body)) = events.try_recv() {
            syncer.follow(&id, &body).await;
        }
    }
}

/// A summary against upstream's: what the sync and the thread read of it.
/// Upstream's says who wrote it and for whom; ours says a little more.
pub fn same_summary(ours: &Value, theirs: &Value) {
    if theirs["error"].is_object() {
        for name in ["reason", "detail", "operation"] {
            assert_eq!(ours["error"][name], theirs["error"][name], "{name}: {ours}");
        }
        return;
    }
    let unread = ["observedAt", "projectId", "repository", "headSha"];
    for (name, theirs) in theirs["ok"].as_object().unwrap() {
        if !unread.contains(&name.as_str()) {
            assert_eq!(ours["ok"].get(name), Some(theirs), "{name}: {ours}");
        }
    }
}

fn key(number: u64) -> PullRequestKey {
    PullRequestKey {
        host: "github.com".to_owned(),
        repository: "acme/app".to_owned(),
        number,
    }
}

fn typed(thread: &Value) -> Thread {
    serde_json::from_value(thread.clone()).unwrap()
}

/// One step of a case as the events it is.
fn event_of(world: &World, step: &Value) -> (ThreadId, EventBody) {
    let named = step["thread"].as_str().or(step["settle"].as_str());
    let named = named.or(step["create"]["id"].as_str()).unwrap();
    let id = ThreadId::try_from(named.to_owned()).unwrap();
    let body = if let Some(number) = step["link"].as_u64() {
        let mut thread = serde_json::to_value(world.thread(named)).unwrap();
        let links = thread["pullRequests"].as_array_mut().unwrap();
        if !links.iter().any(|link| link["number"] == number) {
            links.push(json!({
                "host": "github.com", "repository": "acme/app", "number": number,
                "url": format!("https://github.com/acme/app/pull/{number}"),
                "source": "manual", "linkedAt": "2023-11-14T12:13:20.000Z",
                "snapshot": null, "stack": null,
            }));
        }
        world.put(typed(&thread));
        EventBody::ThreadPullRequestSynced(Box::new(typed(&thread)))
    } else if step["create"].is_object() {
        world.put(typed(&step["create"]));
        EventBody::ThreadCreated(Box::new(typed(&step["create"])))
    } else if let Some(input) = step["command"].as_str() {
        let at = "2023-11-14T22:13:20.000Z";
        let item = json!({
            "id": step["id"], "threadId": id, "runId": null, "nodeId": null,
            "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
            "parentItemId": null, "ordinal": 1, "status": step["status"], "title": null,
            "startedAt": at, "completedAt": at, "updatedAt": at,
            "type": "command_execution", "input": input,
        });
        EventBody::TurnItemUpdated(Box::new(serde_json::from_value(item).unwrap()))
    } else if step["run"].is_string() {
        let at = "2023-11-14T22:13:20.000Z";
        let run = json!({
            "id": "run-1", "threadId": id, "ordinal": 1, "providerInstanceId": "claude",
            "modelSelection": { "instanceId": "claude", "model": "a-model" },
            "providerThreadId": null, "userMessageId": "message-1", "rootNodeId": null,
            "activeAttemptId": null, "status": step["run"], "requestedAt": at,
            "startedAt": at, "completedAt": null, "checkpointId": null, "contextHandoffId": null,
        });
        EventBody::RunUpdated(Box::new(serde_json::from_value(run).unwrap()))
    } else {
        let mut thread = serde_json::to_value(world.thread(named)).unwrap();
        thread["settledOverride"] = json!("settled");
        thread["settledAt"] = json!("2023-11-14T22:20:00.000Z");
        world.put(typed(&thread));
        EventBody::ThreadSettled(Box::new(typed(&thread)))
    };
    (id, body)
}

async fn play(case: &Value) -> Vec<Value> {
    let clock = ManualClock::at(NOW);
    let (sender, mut events) = mpsc::unbounded_channel();
    let world = Arc::new(World {
        answers: Mutex::new(case["host"].clone()),
        reads: Mutex::default(),
        commands: Mutex::default(),
        refuse: Mutex::new(case["refuse"].as_u64().unwrap_or(0)),
        threads: Mutex::default(),
        env: Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        },
        clock,
        events: sender,
    });
    for thread in case["threads"].as_array().unwrap() {
        world.put(typed(thread));
    }
    let syncer = Arc::new(Syncer::new(
        world.clone(),
        world.clone(),
        world.clone(),
        world.env.clone(),
        CancellationToken::new(),
    ));
    let mut log = Vec::new();
    let mut note = |step: i64, minute: u64| {
        let mut reads = std::mem::take(&mut *world.reads.lock().unwrap());
        let commands = std::mem::take(&mut *world.commands.lock().unwrap());
        if !reads.is_empty() || !commands.is_empty() {
            reads.sort();
            log.push(
                json!({ "step": step, "minute": minute, "reads": reads, "commands": commands }),
            );
        }
    };
    syncer.sweep().await;
    calm(&syncer, &mut events).await;
    note(-1, 0);
    let mut minute = 0;
    for (at, step) in (0..).zip(case["steps"].as_array().unwrap()) {
        if let Some(answers) = step["host"].as_object() {
            let mut host = world.answers.lock().unwrap();
            for (number, answer) in answers {
                host[number] = answer.clone();
            }
        } else if let Some(minutes) = step["minutes"].as_u64() {
            for _ in 0..minutes {
                minute += 1;
                world.clock.advance(Duration::from_secs(60)).await;
                syncer.sweep().await;
                calm(&syncer, &mut events).await;
                note(at, minute);
            }
        } else if let Some(numbers) = step["request"].as_array() {
            syncer.request(numbers.iter().map(|number| key(number.as_u64().unwrap())));
        } else if step["requestUrl"].is_object() {
            let text = |name: &str| step["requestUrl"][name].as_str().unwrap().to_owned();
            syncer.request([PullRequestKey {
                host: text("host"),
                repository: text("repository"),
                number: step["requestUrl"]["number"].as_u64().unwrap(),
            }]);
        } else if let Some(gone) = step["drop"].as_str() {
            world.threads.lock().unwrap().remove(gone);
        } else {
            let (id, body) = event_of(&world, step);
            syncer.follow(&id, &body).await;
        }
        calm(&syncer, &mut events).await;
        note(at, minute);
    }
    log
}

/// What the contract does not keep is no difference: null for absent.
fn plain(value: &Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| (name.clone(), plain(value)))
            .collect(),
        Value::Array(items) => items.iter().map(plain).collect(),
        other => other.clone(),
    }
}

#[tokio::test]
async fn pull_requests_are_read_and_threads_told_as_upstream_does() {
    for case in recorded() {
        let ours = play(&case).await;
        let theirs = case["log"].as_array().unwrap();
        for (at, theirs) in theirs.iter().enumerate() {
            let ours = ours.get(at).map(plain).unwrap_or_default();
            let name = &case["name"];
            assert_eq!(
                serde_json::to_string_pretty(&ours).unwrap(),
                serde_json::to_string_pretty(&plain(theirs)).unwrap(),
                "{name}, entry {at}"
            );
        }
        assert_eq!(ours.len(), theirs.len(), "{}: {ours:#?}", case["name"]);
    }
}

/// A server that starts again knows nothing of what it read, and goes on.
#[tokio::test]
async fn a_merge_while_the_server_was_down_is_seen_at_its_start() {
    let cases = recorded();
    let case = cases
        .iter()
        .find(|case| {
            case["name"]
                .as_str()
                .unwrap()
                .starts_with("a merge is seen")
        })
        .unwrap();
    let mut case = case.clone();
    case["host"]["1"] = case["steps"][1]["host"]["1"].clone();
    case["steps"] = json!([]);
    let log = play(&case).await;
    let told = &log[0]["commands"][0];
    assert_eq!(told["type"], "thread.pull-request-link.sync");
    assert_eq!(told["snapshot"]["state"], "merged");
}

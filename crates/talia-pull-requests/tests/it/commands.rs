//! What an ended shell command tells its thread, against upstream's commands
//! for the same inputs (`record.sh commands`).

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, KeyedLocks, ThreadGuard,
};
use talia_model::{Command, EventBody, Thread, ThreadId};
use talia_prims::ManualClock;
use talia_pull_requests::{LinkedThreads, ReadFailure, SyncHost, Syncer};
use tokio_util::sync::CancellationToken;

/// Any thread with a linked pull request.
static THREAD: LazyLock<Value> = LazyLock::new(|| {
    let sync = include_str!("../upstream/expected/sync.json");
    let sync: Value = serde_json::from_str(sync).unwrap();
    sync[0]["threads"][0].clone()
});

#[derive(Default)]
struct World(Mutex<Vec<Value>>);

#[async_trait]
impl SyncHost for World {
    async fn summary(&self, reference: &Value) -> Result<Value, ReadFailure> {
        panic!("a command read {reference}");
    }

    async fn stack(&self, reference: &Value) -> Result<Value, ReadFailure> {
        panic!("a command read {reference}");
    }

    async fn invalidate(&self, _reference: &Value) {}

    async fn batches(&self, _reference: &Value) -> bool {
        true
    }
}

#[async_trait]
impl LinkedThreads for World {
    async fn linked(&self, only: Option<&ThreadId>) -> Vec<Thread> {
        let id = only.unwrap().as_str();
        if id == "none" {
            return Vec::new();
        }
        let mut thread = THREAD.clone();
        thread["id"] = json!(id);
        if id == "watching" {
            thread["pullRequests"][0]["watch"] = json!({
                "startedAt": "2023-11-14T22:13:20.000Z", "headSha": null, "failedChecks": [], "passed": false,
                "remarksThrough": "", "remarkIds": [], "conflicting": false, "wakes": 0,
            });
        }
        vec![serde_json::from_value(thread).unwrap()]
    }
}

#[async_trait]
impl Dispatcher for World {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let told = match &command {
            Command::Client(command) => serde_json::to_value(command),
            Command::Internal(command) => serde_json::to_value(command),
            other => panic!("{other:?}"),
        };
        self.0.lock().unwrap().push(told.unwrap());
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

impl World {
    async fn told(
        self: &Arc<Self>,
        syncer: &Arc<Syncer>,
        thread: &str,
        status: &str,
        input: &str,
        output: &Value,
    ) -> Vec<Value> {
        let at = "2023-11-14T22:13:20.000Z";
        let mut item = json!({
            "id": "item-1", "threadId": thread, "runId": null, "nodeId": null,
            "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
            "parentItemId": null, "ordinal": 1, "status": status, "title": null,
            "startedAt": at, "completedAt": at, "updatedAt": at,
            "type": "command_execution", "input": input,
        });
        if !output.is_null() {
            item["output"] = output.clone();
        }
        let id = ThreadId::try_from(thread.to_owned()).unwrap();
        let body = EventBody::TurnItemUpdated(Box::new(serde_json::from_value(item).unwrap()));
        syncer.follow(&id, &body).await;
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[tokio::test]
async fn an_ended_command_links_what_it_created_and_reopens_checks_as_upstreams_does() {
    let recorded: Value =
        serde_json::from_str(include_str!("../upstream/expected/commands.json")).unwrap();
    let world = Arc::new(World::default());
    let syncer = Arc::new(Syncer::new(
        world.clone(),
        world.clone(),
        world.clone(),
        Env {
            clock: Arc::new(ManualClock::at(1_700_000_000_000)),
            uuids: Arc::new(CountingUuids::default()),
        },
        CancellationToken::new(),
    ));
    for case in recorded["whole"].as_array().unwrap() {
        let text = |name: &str| case[name].as_str().unwrap();
        let (thread, status) = (text("threadId"), text("status"));
        let told = world
            .told(&syncer, thread, status, text("input"), &case["output"])
            .await;
        assert_eq!(json!(told), case["sent"], "{thread} {status}");
    }
    let mut differ = Vec::new();
    for case in recorded["read"].as_array().unwrap() {
        let input = case[0].as_str().unwrap();
        let told = world
            .told(&syncer, "watching", "completed", input, &case[1])
            .await;
        let links: Vec<Value> = told
            .iter()
            .filter(|told| told["type"] == "thread.pull-request.link")
            .map(|told| {
                json!([
                    told["host"],
                    told["repository"],
                    told["number"],
                    told["url"]
                ])
            })
            .collect();
        let pushes = told.len() > links.len();
        if json!(links) != case[2] || json!(pushes) != case[3] {
            differ.push(format!("{case} but we have {links:?} {pushes}"));
        }
    }
    let count = differ.len();
    differ.truncate(10);
    assert!(count == 0, "{count} differ:\n{}", differ.join("\n"));
}

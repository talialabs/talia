//! Delegated tasks wait for a launch slot.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use talia_app::Want;
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::{ProjectId, RunAttemptId};
use talia_turn_start::{StartTurnEffect, Starter};
use talia_vcs::Leases;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::world::{Scenario, World};

/// Admits a task for every permit in `open`, and notes what is asked of it.
struct Slots {
    world: Arc<World>,
    open: Arc<Semaphore>,
    /// What `valid` answers, then always yes.
    valid: Mutex<VecDeque<bool>>,
    not_ours: bool,
}

struct Place(Arc<Slots>);

impl Slots {
    async fn wait(&self) {
        self.open.acquire().await.unwrap().forget();
    }
}

#[async_trait]
impl DelegateLaunches for Handle {
    async fn acquire(&self, launch: DelegatedLaunch) -> Result<Box<dyn Admission>, LaunchError> {
        let slots = &self.0;
        let asked = json!({
            "instance": launch.instance,
            "model": launch.model,
            "parent": launch.parent,
            "attempt": launch.attempt,
            "checkout": launch.checkout,
        });
        slots.world.call("acquire", asked);
        if slots.not_ours {
            return Err(LaunchError::NotOurs);
        }
        let place = Place(Arc::clone(slots));
        (launch.slot.release)();
        slots.wait().await;
        Ok(Box::new(place))
    }
    async fn accepted(&self, _: &RunAttemptId) {}
    async fn finish(&self, _: &RunAttemptId, _: bool) {}
    async fn observe(&self, _: LimitReport<'_>) {}
    async fn restore(&self, _: StoredLimit) {}
    async fn quota_blocks(&self) -> Vec<QuotaBlock> {
        Vec::new()
    }
}

struct Handle(Arc<Slots>);

#[async_trait]
impl Admission for Place {
    async fn valid(&self) -> bool {
        self.0.world.call("valid", json!({}));
        self.0.valid.lock().unwrap().pop_front().unwrap_or(true)
    }
    async fn retry(&self) -> Result<(), LaunchError> {
        self.0.world.call("retry", json!({}));
        self.0.wait().await;
        Ok(())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.world.call("leave", json!({}));
    }
}

/// Where the threads of these cases work.
const TREE: &str = "/work/tree";

/// The leases of the server, for a start in [`TREE`].
#[derive(Default)]
struct Folders(Leases);

#[async_trait]
impl FolderLeases for Folders {
    async fn undo(&self, _: &str, _: bool) -> FolderLease {
        unreachable!()
    }
    async fn start_turn(&self, _: &ProjectId, _: Option<&str>) -> Result<FolderLease, Cause> {
        Ok(self.0.start_turn(TREE, &[TREE.to_owned()]).await)
    }
    async fn open_terminal(&self, _: &str) -> FolderLease {
        unreachable!()
    }
}

struct Case {
    world: Arc<World>,
    folders: Arc<Folders>,
    open: Arc<Semaphore>,
    handler: StartTurnEffect,
    released: Arc<Semaphore>,
}

/// The second run of a thread, asked for by `by`.
fn case(delegated: bool, by: &str, valid: &[bool], not_ours: bool) -> Case {
    let text = include_str!("../upstream/recorded/context-second-turn.json");
    let mut scenario = Scenario::read(text);
    if delegated {
        let thread = &mut scenario.records["thread"];
        thread["delegatedFrom"] =
            json!({"environmentId": "there", "threadId": "thread:lead", "title": "Lead"});
        thread["worktreePath"] = json!("/work/./tree/");
    }
    scenario.records["messages"][1]["createdBy"] = json!(by);
    let world = World::new(scenario);
    let open = Arc::new(Semaphore::new(0));
    let slots = Arc::new(Slots {
        world: Arc::clone(&world),
        open: Arc::clone(&open),
        valid: Mutex::new(valid.iter().copied().collect()),
        not_ours,
    });
    let mut services = world.services();
    services.launches = Want::ready(Arc::new(Handle(slots)));
    let folders = Arc::new(Folders::default());
    services.leases = Want::ready(folders.clone());
    Case {
        handler: StartTurnEffect::new(Arc::new(Starter::new(services))),
        world,
        folders,
        open,
        released: Arc::new(Semaphore::new(0)),
    }
}

impl Case {
    async fn run(&self, cancelled: CancellationToken) -> Result<(), EffectError> {
        let effect = PendingEffect {
            id: "effect:1".into(),
            command_id: id("command:1"),
            thread_id: self.world.thread_id(),
            request: EffectRequest::TurnStart {
                run_id: self.world.scenario.run_id.clone(),
            },
            available_at: None,
        };
        let released = Arc::clone(&self.released);
        let slot = LaunchSlot {
            capacity: 19,
            release: Arc::new(move || released.add_permits(1)),
            resend: None,
        };
        self.handler
            .execute_in_slot(&effect, false, cancelled, slot)
            .await
    }
}

const STARTS: [&str; 4] = ["forkBaseline", "open", "resumeThread", "startTurn"];

#[tokio::test]
async fn a_task_starts_once_it_is_admitted() {
    let case = case(true, "agent", &[], false);
    let released = Arc::clone(&case.released);
    let watch = async {
        released.acquire().await.unwrap().forget();
        assert_eq!(case.world.called(), ["acquire"]);
        assert!(case.world.writes().is_empty());
        case.open.add_permits(1);
    };
    let (started, ()) = tokio::join!(case.run(CancellationToken::new()), watch);
    started.unwrap();
    let mut expected = vec!["acquire", "valid"];
    expected.extend(STARTS);
    expected.push("leave");
    assert_eq!(case.world.called(), expected);
    assert_eq!(
        case.world.calls()[0],
        json!({
            "call": "acquire",
            "instance": "claude-1",
            "model": "claude-test",
            "parent": "thread:lead",
            "attempt": "run-attempt:2:1",
            "checkout": "/work/tree",
        })
    );
}

#[tokio::test]
async fn a_task_whose_slot_is_gone_waits_again() {
    let case = case(true, "agent", &[false, false, false], false);
    case.open.add_permits(4);
    case.run(CancellationToken::new()).await.unwrap();
    let mut expected = vec!["acquire"];
    for _ in 0..3 {
        expected.extend(["valid", "retry"]);
    }
    expected.push("valid");
    expected.extend(STARTS);
    expected.push("leave");
    assert_eq!(case.world.called(), expected);
}

/// It can wait for hours, and others need the folder meanwhile.
#[tokio::test]
async fn a_task_that_waits_for_a_slot_leaves_its_folder_to_others() {
    let case = case(true, "agent", &[false], false);
    let others = async {
        for waits in ["acquire", "retry"] {
            while case.world.called().last().map(String::as_str) != Some(waits) {
                tokio::task::yield_now().await;
            }
            let undo = case.folders.0.undo(TREE, true);
            let limit = std::time::Duration::from_secs(20);
            let undo = tokio::time::timeout(limit, undo).await;
            drop(undo.unwrap_or_else(|_| panic!("it holds the folder in {waits}")));
            case.open.add_permits(1);
        }
    };
    let (started, ()) = tokio::join!(case.run(CancellationToken::new()), others);
    started.unwrap();
    let mut expected = vec!["acquire", "valid", "retry", "valid"];
    expected.extend(STARTS);
    expected.push("leave");
    assert_eq!(case.world.called(), expected);
}

#[tokio::test]
async fn a_stop_takes_a_waiting_task_out_of_the_queue() {
    let case = case(true, "agent", &[], false);
    let cancelled = CancellationToken::new();
    let stop = cancelled.clone();
    let released = Arc::clone(&case.released);
    let watch = async move {
        released.acquire().await.unwrap().forget();
        stop.cancel();
    };
    let (ended, ()) = tokio::join!(case.run(cancelled), watch);
    ended.unwrap();
    assert_eq!(case.world.called(), ["acquire", "leave"]);
    assert!(case.world.writes().is_empty());
}

#[tokio::test]
async fn an_effect_that_somebody_else_has_is_left_to_them() {
    let case = case(true, "agent", &[], true);
    case.run(CancellationToken::new()).await.unwrap();
    assert_eq!(case.world.called(), ["acquire"]);
}

#[tokio::test]
async fn what_a_person_asks_for_never_waits() {
    for (delegated, by) in [(true, "user"), (false, "agent"), (false, "user")] {
        let case = case(delegated, by, &[], false);
        case.run(CancellationToken::new()).await.unwrap();
        assert_eq!(case.world.called(), STARTS, "{delegated} {by}");
    }
}

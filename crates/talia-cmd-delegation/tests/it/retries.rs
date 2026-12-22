//! A result that could not be stored, offered or sent is tried again, and comes
//! once.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_app::{Need, Want};
use talia_cmd_delegation::Delegation;
use talia_kernel::DelegationHooks;
use talia_model::*;
use talia_prims::Clock;

use crate::callers::Settings;
use crate::compare::{of_wake, report, same_events, task_of};
use crate::faults::{FailingDispatcher, FailingReads, FailingSink, Failures};
use crate::world::{World, answer};

const CASE: &str = "complete-parent-ended";

#[derive(Default)]
struct Faults {
    writes: Failures,
    reads: Failures,
    dispatches: Failures,
    /// The first read after a write fails.
    after_write: bool,
}

struct Told {
    world: World,
    answer: Value,
    delegation: Delegation,
    child: Run,
    from: i64,
    theirs: Vec<Value>,
}

impl Told {
    /// The child's run has ended. Its parent hears of it `early` before the time
    /// of the answer, from a server that meets these failures.
    async fn of(faults: Faults, early: Duration, off: bool) -> Self {
        let answer = answer(CASE);
        let world = World::of(&answer).await;
        let mut services = world.services.own.clone();
        services.sink = Need::ready(Arc::new(FailingSink {
            sink: services.sink,
            writes: faults.writes,
            then: faults.after_write.then(|| faults.reads.clone()),
        }));
        services.reads = Need::ready(Arc::new(FailingReads {
            reads: services.reads,
            failures: faults.reads,
        }));
        services.dispatcher = Need::ready(Arc::new(FailingDispatcher {
            dispatcher: services.dispatcher,
            dispatches: faults.dispatches,
        }));
        if off {
            services.settings = Want::ready(Arc::new(Settings::off(&answer)));
        }
        let delegation = Delegation::new(services);
        tokio::spawn(delegation.clone().send_offers());
        let (child, theirs) = report(&world, &answer, 2).await;
        let now = world.clock.now_millis();
        let early = i64::try_from(early.as_millis()).unwrap();
        world.clock.set_millis(now - early).await;
        let from = world.last_sequence().await;
        delegation
            .child_run_ended(&child.thread_id, &child)
            .await
            .unwrap();
        Self {
            world,
            answer,
            delegation,
            child,
            from,
            theirs,
        }
    }

    async fn events(&self) -> Vec<Value> {
        self.world.quiet().await;
        self.world.events_after(self.from).await
    }

    /// Lets a wait for the next try go on. On a busy machine the wait can begin
    /// after everything else went quiet, and would then start from the new time.
    async fn advance(&self, millis: u64) {
        let waits = async {
            while self.world.clock.sleepers() == 0 {
                tokio::task::yield_now().await;
            }
        };
        let waits = tokio::time::timeout(Duration::from_secs(20), waits).await;
        waits.expect("something waits for its next try");
        self.pass(millis).await;
    }

    async fn pass(&self, millis: u64) {
        self.world.quiet().await;
        let millis = Duration::from_millis(millis);
        self.world.clock.advance(millis).await;
    }

    async fn all(&self) -> Vec<Value> {
        self.world.wait_for(self.from, self.theirs.len()).await;
        self.events().await
    }

    /// Everything has come, once, also when the end is told again.
    async fn is_complete(&self) {
        let told = self
            .delegation
            .child_run_ended(&self.child.thread_id, &self.child);
        told.await.unwrap();
        self.pass(60_000).await;
        let types = |rows: &[Value]| -> Vec<Value> {
            rows.iter().map(|row| row["event_type"].clone()).collect()
        };
        assert_eq!(types(&self.all().await), types(&self.theirs));
    }
}

#[tokio::test]
async fn the_result_is_stored_at_the_second_try() {
    let faults = Faults::default();
    faults.writes.next(1);
    let told = Told::of(faults, Duration::from_secs(1), false).await;
    assert_eq!(told.events().await, Vec::<Value>::new());
    told.advance(1000).await;
    same_events(&told.answer, &told.all().await, &told.theirs);
    told.is_complete().await;
}

#[tokio::test]
async fn the_result_is_stored_after_several_tries() {
    let faults = Faults::default();
    faults.writes.next(4);
    // After one second, then one, two and four more.
    let told = Told::of(faults, Duration::from_secs(8), false).await;
    for millis in [1000, 1000, 2000, 3999] {
        told.advance(millis).await;
        assert_eq!(told.events().await, Vec::<Value>::new());
    }
    told.advance(1).await;
    same_events(&told.answer, &told.all().await, &told.theirs);
    told.is_complete().await;
}

/// The result is stored, but the wake was not offered.
#[tokio::test]
async fn the_wake_is_offered_at_the_second_try() {
    let faults = Faults {
        after_write: true,
        ..Faults::default()
    };
    let told = Told::of(faults, Duration::ZERO, false).await;
    let stored = told.events().await;
    assert!(stored.iter().any(|row| task_of(row).is_some()));
    assert!(!stored.iter().any(of_wake));
    told.advance(1000).await;
    told.is_complete().await;
}

#[tokio::test]
async fn the_wake_is_sent_after_several_tries() {
    let faults = Faults::default();
    faults.dispatches.next(3);
    let told = Told::of(faults, Duration::ZERO, false).await;
    for millis in [100, 200, 399] {
        told.advance(millis).await;
        assert!(!told.events().await.iter().any(of_wake));
    }
    told.advance(1).await;
    told.is_complete().await;
}

/// The parent's agent was switched off meanwhile: nobody will read the result.
#[tokio::test]
async fn no_wake_goes_to_an_agent_that_is_switched_off() {
    let told = Told::of(Faults::default(), Duration::ZERO, true).await;
    told.world.wait_for(told.from, 8).await;
    let events = told.events().await;
    assert!(
        !events
            .iter()
            .any(|row| row["event_type"] == "message.updated")
    );
    let task = events.iter().rev().find_map(task_of).unwrap();
    assert_eq!(task["status"], "completed");
    assert_eq!(task["completionDelivery"]["state"], "disposed");
}

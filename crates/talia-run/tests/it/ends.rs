//! Whoever starts a run ends it, on every path. These tests try to break that:
//! every call the crate makes into the rest of the server panics, fails or
//! hangs, each at every place it is made.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::json;
use talia_provider::failure::HANDOFF_BUDGET;

use crate::upstream::{Play, log_from, stop_of};
use crate::world::{Hazard, Hazards, Prompt};

/// Longer than every wait in the crate together.
const LONG: u64 = 10 * 60 * 1000;

const SCRIPTS: [&str; 16] = [
    "text",
    "text-streamed",
    "text-with-a-picture",
    "limit-behind-a-hub",
    "tool-in-background",
    "subagent",
    "approval",
    "interrupt",
    "interrupt-with-children",
    "failure-broken-thread",
    "refused-prompt",
    "refused-late",
    "died",
    "died-before-the-turn",
    "died-after-the-end",
    "stream-ended",
];

/// Plays a script to its end and checks that the run has exactly one.
async fn ends(script: &str, hazards: Hazards, what: &str) -> Play {
    let mut play = Play::begin(script, hazards).await;
    play.steps().await;
    play.world.pass(LONG).await;
    let world = &play.world;
    let what = format!("{script}, {what}");
    assert_ne!(
        world.status(),
        "running",
        "{what}: the run was left running"
    );
    assert_eq!(world.ends(), 1, "{what}: the run did not end once");
    assert!(play.caller.is_finished(), "{what}: the caller still waits");
    assert_eq!(world.held(), 0, "{what}: the session is still held");
    play
}

#[tokio::test]
async fn a_run_ends_whatever_goes_wrong() {
    // The panics are planned; their messages would hide a real one.
    std::panic::set_hook(Box::new(|info| {
        let text = info.payload().downcast_ref::<String>();
        if !text.is_some_and(|text| text.starts_with("a planned panic")) {
            eprintln!("{info}");
        }
    }));
    let mut reached = BTreeSet::new();
    for script in SCRIPTS {
        let calm = ends(script, Arc::new(|_, _| None), "undisturbed").await;
        for (name, count) in calm.world.calls() {
            reached.insert(name);
            for at in 0..count {
                for hazard in [Hazard::Panic, Hazard::Fail] {
                    // Once, some times in a row, and for good. A store that
                    // never recovers cannot take the end of a run.
                    let forever = if name == "write" { 12 } else { usize::MAX };
                    for times in [1, 3, forever] {
                        let until = at.saturating_add(times);
                        let hazards: Hazards = Arc::new(move |called, index| {
                            (called == name && (at..until).contains(&index)).then_some(hazard)
                        });
                        let what = format!("{hazard:?} in {name} from call {at}, {times} times");
                        ends(script, hazards, &what).await;
                    }
                }
            }
        }
    }
    // A name that no script reaches is not tested.
    let expected = [
        "baseline",
        "find_thread",
        "has_background_work",
        "hold",
        "hub",
        "interrupt_reason",
        "interrupt_turn",
        "lock_thread",
        "picture sizes",
        "reserve",
        "settings",
        "should_finalize",
        "should_start",
        "start_turn",
        "thread_records",
        "turn_events",
        "unsettled",
        "workspace_moved",
        "write",
    ];
    for name in expected {
        assert!(
            reached.contains(name),
            "no script calls {name}: {reached:?}"
        );
    }
}

/// The caller can go away while the agent has not answered yet.
#[tokio::test]
async fn a_run_outlives_its_caller() {
    let mut play = Play::begin("refused-late", Arc::new(|_, _| None)).await;
    play.caller.abort();
    play.steps().await;
    assert_eq!(play.world.status(), "failed");
    assert_eq!(play.world.ends(), 1);
}

/// A Stop while the agent is still starting: the caller goes away, and the
/// agent must not get the prompt when it is ready at last.
#[tokio::test]
async fn a_run_that_was_stopped_gives_up_its_start() {
    let mut play = Play::begin("refused-late", Arc::new(|_, _| None)).await;
    play.world.pass(1).await;
    assert_eq!(play.world.held(), 1);
    play.world.store(&stop_of("stopped-before-the-turn"));
    play.caller.abort();
    play.world.pass(1).await;
    assert_eq!(play.world.held(), 0, "it still waits for the agent");
    assert_eq!(play.world.ends(), 0, "whoever stopped it has ended it");
    play.steps().await;
}

/// The agent began the turn, but the caller went away before the run had read of
/// it or heard that the prompt was taken. The turn is stored and stopped as
/// upstream's, or it would refuse every later one of the thread.
#[tokio::test]
async fn a_turn_that_began_as_its_run_was_stopped_is_stopped_too() {
    let name = "stopped-before-the-turn";
    let mut play = Play::begin_with(name, Arc::new(|_, _| None), Prompt::Held).await;
    play.world.pass(1000).await;
    play.world.store(&stop_of(name));
    play.caller.abort();
    play.world.pass(0).await;
    play.world.take_log();
    play.steps_from(2).await;
    assert_eq!(play.world.take_log(), log_from(name, 2));
    assert_eq!(play.world.status(), "interrupted");
}

/// A stopping server writes nothing more: the recovery at the next start
/// settles the run. The sessions close after this crate has let go of them.
#[tokio::test]
async fn a_stopping_server_leaves_the_run_to_the_recovery() {
    for script in ["refused-late", "tool-in-background"] {
        let play = Play::begin(script, Arc::new(|_, _| None)).await;
        for (_, stop) in &play.app.stop {
            stop().await.unwrap();
        }
        play.world.pass(LONG).await;
        assert_eq!(play.world.status(), "running", "{script}");
        assert_eq!(play.world.held(), 0, "{script}");
        assert!(play.caller.is_finished(), "{script}");
        let started = json!({ "started": script != "refused-late" });
        assert!(play.world.take_log().contains(&started), "{script}");
    }
}

/// Retrying such a start never helps, so the person is told what does.
#[tokio::test]
async fn a_start_with_no_room_for_the_history_says_so() {
    let play = Play::begin_with("refused-late", Arc::new(|_, _| None), Prompt::TooLong).await;
    play.world.pass(LONG).await;
    assert_eq!(play.world.status(), "failed");
    assert_eq!(play.world.failures(), [HANDOFF_BUDGET]);
}

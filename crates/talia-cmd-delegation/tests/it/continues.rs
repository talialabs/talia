//! The server goes on with a turn that its stop cut off (`talia-recovery`), and the
//! parent of a delegated task hears of the end once.

use std::sync::atomic::Ordering;

use talia_kernel::EffectHandler;

use crate::compare::{continuation_matches, pending};
use crate::world::{World, answer};

macro_rules! continued {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            continuation_matches($case).await;
        }
    )*};
}

continued! {
    parent: "continue-parent",
    child: "continue-child",
    background: "continue-background",
    turn_and_background: "continue-turn-and-background",
    again: "continue-again",
    looping: "continue-loop",
    child_looping: "continue-child-loop",
    overtaken: "continue-overtaken",
    stopped_child: "continue-stopped-child",
    one_of_three: "continue-one-of-three",
}

/// The events that follow when the thread came from another server.
async fn imported(case: &str, native_session: bool) -> Vec<String> {
    let answer = answer(case);
    let world = World::of(&answer).await;
    let shared = &world.shared;
    shared.thread.store(true, Ordering::Relaxed);
    let ordering = Ordering::Relaxed;
    shared.native_session.store(native_session, ordering);
    let effect = pending(&answer, "provider-runtime.continue");
    let from = world.last_sequence().await;
    let carry_on = &world.services.carry_on;
    let done = carry_on.execute(&effect, false, Default::default()).await;
    done.unwrap();
    let events = world.events_after(from).await;
    let kind = |event: &serde_json::Value| event["event_type"].as_str().unwrap().to_owned();
    events.iter().map(kind).collect()
}

/// The other server may still run the turn.
#[tokio::test]
async fn a_turn_of_the_server_that_was_imported_from_is_left_to_it() {
    assert_eq!(
        imported("continue-parent", true).await,
        Vec::<String>::new()
    );
}

/// This server has given the thread an agent session of its own since.
#[tokio::test]
async fn an_imported_thread_with_its_own_session_goes_on() {
    let events = imported("continue-parent", false).await;
    assert!(events.contains(&"run.created".to_owned()), "{events:?}");
}

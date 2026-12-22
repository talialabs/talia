//! A child asks a question.

use serde_json::Value;
use talia_cmd_delegation::Questions;
use talia_kernel::Reactor;
use talia_model::ClientCommand;

use crate::compare::{rows, same_effects, same_events, stored};
use crate::world::{World, answer};

/// Has the reactor hear one stored event, or sends the case's command, and checks
/// that this stores what upstream stored, once, however often it hears it.
async fn matches(name: &str) {
    let answer = answer(name);
    let world = World::of(&answer).await;
    let from = world.last_sequence().await;
    let questions = Questions::new(world.services.reactor.clone());
    if let Some(heard) = rows(&answer["heard"]).first() {
        let heard = stored(heard);
        for _ in 0..2 {
            assert!(questions.wants(&heard), "{name}");
            questions.handle(&heard).await.unwrap();
        }
    } else {
        let command: ClientCommand =
            serde_json::from_value(answer["watch"][0]["dispatch"].clone()).unwrap();
        world.dispatch(command.into()).await.unwrap();
    }
    world.wait_for(from, rows(&answer["events"]).len()).await;
    world.quiet().await;
    same_events(
        &answer,
        &world.events_after(from).await,
        rows(&answer["events"]),
    );
    let known = rows(&answer["before"]["tables"]["orchestration_v2_effect_outbox"]).len();
    let mine = format!(
        "SELECT * FROM orchestration_v2_effect_outbox ORDER BY rowid LIMIT -1 OFFSET {known}"
    );
    let mine: Vec<Value> = world.rows(&mine).await;
    same_effects(&answer, &mine, rows(&answer["effects"]));
}

macro_rules! questions {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            matches($case).await;
        }
    )*};
}

questions! {
    parent_ended: "question-parent-ended",
    parent_waits: "question-parent-waits",
    always: "question-always",
    parent_works: "question-parent-works",
    parent_starts: "question-parent-starts",
    message: "question-message",
    twice: "question-twice",
    archived: "question-archived",
    parent_ends: "question-parent-ends",
    closed: "question-closed",
    task_ends: "question-task-ends",
    stale_in_queue: "question-stale-in-queue",
}

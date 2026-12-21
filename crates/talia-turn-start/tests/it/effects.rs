//! The outbox effects around a start.

use std::sync::Arc;
use std::time::Duration;

use talia_app::assemble;
use talia_contracts::OrchestrationV2ProviderTurnStatus as TurnStatus;
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::*;
use talia_turn_start::{RestartTurn, StartTurnEffect, Starter, TurnStartFeature};
use tokio_util::sync::CancellationToken;

use crate::world::{Scenario, World};

/// The second run waits while the first one's turn still runs.
fn world(live: bool) -> Arc<World> {
    let text = include_str!("../upstream/recorded/abandoned-turn.json");
    let mut scenario = Scenario::read(text);
    scenario.live = live;
    World::new(scenario)
}

fn effect(world: &World, request: EffectRequest) -> PendingEffect {
    PendingEffect {
        id: "effect:1".into(),
        command_id: id("command:1"),
        thread_id: world.thread_id(),
        request,
        available_at: None,
    }
}

fn restart(world: &World, transition: Option<SessionTransition>) -> PendingEffect {
    let request = EffectRequest::TurnRestart {
        provider_session_id: id("provider-session:claude-1"),
        provider_thread_id: id("provider-thread:main"),
        provider_turn_id: id("provider-turn:claudeAgent:native-turn-1"),
        interrupted_attempt_id: id("run-attempt:1:1"),
        run_id: world.scenario.run_id.clone(),
        session_transition: transition,
    };
    effect(world, request)
}

fn handler(world: &Arc<World>) -> Arc<RestartTurn> {
    let services = world.services();
    let starter = Arc::new(Starter::new(services.clone()));
    Arc::new(RestartTurn::new(services, starter))
}

/// The agent confirms that its turn ended.
fn end_turn(world: &World) {
    let mut turn = world.records.lock().unwrap().provider_turns[0].clone();
    turn.status = TurnStatus::Interrupted;
    let body = EventBody::ProviderTurnUpdated(Box::new(turn));
    let draft = EventDraft::new(
        world.thread_id(),
        world.records.lock().unwrap().thread.created_at,
        body,
    );
    world.apply(&[draft.with_id(id("event:ended"))]);
}

async fn until_interrupted(world: &World) {
    while !world.called().contains(&"interruptTurn".to_owned()) || world.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_restart_waits_for_the_old_turn_and_leaves_its_session() {
    let world = world(true);
    let handler = handler(&world);
    let effect = restart(&world, Some(SessionTransition::Detach));
    let running = tokio::spawn(async move {
        let cancelled = CancellationToken::new();
        handler.execute(&effect, false, cancelled).await
    });
    until_interrupted(&world).await;
    assert_eq!(world.called(), ["interruptTurn"]);
    end_turn(&world);
    running.await.unwrap().unwrap();
    let calls = world.called();
    let expected = [
        "interruptTurn",
        "detach",
        "forkBaseline",
        "open",
        "resumeThread",
        "startTurn",
    ];
    assert_eq!(calls, expected);
    assert_eq!(world.calls()[0]["requestRuntimeRestart"], false);
}

#[tokio::test]
async fn a_turn_that_does_not_end_keeps_the_next_one_from_starting() {
    let world = world(true);
    let handler = handler(&world);
    let effect = restart(&world, None);
    let running = tokio::spawn(async move {
        let cancelled = CancellationToken::new();
        handler.execute(&effect, false, cancelled).await
    });
    until_interrupted(&world).await;
    world.clock.advance(Duration::from_secs(2)).await;
    let error = running.await.unwrap().unwrap_err();
    assert!(error.retry);
    let cause = error.cause.unwrap().to_string();
    assert!(
        cause.ends_with("did not terminalize before restart."),
        "{cause}"
    );
    assert_eq!(world.called(), ["interruptTurn"]);
    assert_eq!(world.writes().len(), 0);
}

#[tokio::test]
async fn a_restart_without_a_live_session_just_starts() {
    let world = world(false);
    let effect = restart(&world, None);
    let cancelled = CancellationToken::new();
    handler(&world)
        .execute(&effect, false, cancelled)
        .await
        .unwrap();
    assert_eq!(world.called().last().unwrap(), "startTurn");
}

#[tokio::test]
async fn a_restart_of_a_moved_thread_is_refused() {
    let world = world(true);
    world.records.lock().unwrap().provider_threads[0].provider_session_id =
        Some(id("provider-session:other"));
    let effect = restart(&world, None);
    let cancelled = CancellationToken::new();
    let error = handler(&world)
        .execute(&effect, false, cancelled)
        .await
        .unwrap_err();
    assert_eq!(
        error.cause.unwrap().to_string(),
        "The recorded provider execution target is no longer valid."
    );
    assert_eq!(world.called(), [""; 0]);

    // The command stored the replacement before its effect ran.
    let replaced = SessionTransition::Replace {
        replacement_provider_session_id: id("provider-session:other"),
    };
    end_turn(&world);
    let effect = restart(&world, Some(replaced));
    let cancelled = CancellationToken::new();
    handler(&world)
        .execute(&effect, false, cancelled)
        .await
        .unwrap();
    assert_eq!(world.called()[..2], ["detach", "forkBaseline"]);
}

#[tokio::test]
async fn a_cancelled_start_does_nothing() {
    let world = world(false);
    let run_id = world.scenario.run_id.clone();
    let handler = StartTurnEffect::new(Arc::new(Starter::new(world.services())));
    let effect = effect(&world, EffectRequest::TurnStart { run_id });
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    handler.execute(&effect, false, cancelled).await.unwrap();
    assert_eq!(world.called(), [""; 0]);
    handler
        .execute(&effect, false, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(world.called().last().unwrap(), "startTurn");
}

#[test]
fn the_feature_names_what_it_needs() {
    let problems = assemble(&[&TurnStartFeature]).unwrap_err().0;
    assert_eq!(problems.len(), 6);
}

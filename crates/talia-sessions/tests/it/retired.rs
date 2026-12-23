//! A change of an instance's settings while its processes run.

use serde_json::{Value, json};
use talia_kernel::Sessions;
use talia_provider::*;
use tokio_util::sync::CancellationToken;

use crate::support::*;

const S: &str = "session:1";
const P1: &str = "provider-thread:1";

fn entry(binary: &str, more: Value) -> Value {
    let mut entry = json!({"driver": "codex", "config": {"binaryPath": binary}});
    let entry_map = entry.as_object_mut().unwrap();
    entry_map.extend(more.as_object().unwrap().clone());
    entry
}

fn with_models() -> Value {
    json!({"driver": "codex", "config": {"binaryPath": "old", "customModels": ["mine"]}})
}

fn configure(world: &World, settings: Value) {
    world.behave(|behaviour| behaviour.settings = Some(settings));
}

/// A session with a turn that runs.
async fn working(world: &World) -> AdapterEvents {
    configure(world, entry("old", json!({})));
    let session = world.open("thread:1", S).await;
    let events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    events
}

async fn live(world: &World) -> bool {
    world.manager.is_live(&id(S)).await
}

#[tokio::test]
async fn a_new_program_ends_the_process_and_the_turn_in_it() {
    let world = World::new();
    configure(&world, entry("old", json!({})));
    let session = world.open("thread:1", S).await;
    let mut events = world.events(S).await;
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    configure(&world, entry("new", json!({})));
    world.manager.release_reconfigured().await;
    let Some(Err(AdapterError::EventStream { cause, .. })) = events.recv().await else {
        panic!("the run was not told");
    };
    assert_eq!(
        cause.unwrap().to_string(),
        "Provider instance codex was reconfigured."
    );
    assert!(!live(&world).await);
    assert_eq!(world.agent(0).closes(), 1);
    // The turn is not said to have stopped: the next one asks a new process.
    let stopped = session.interrupt_turn(InterruptTurn {
        provider_thread: provider_thread(P1, "thread:1", S),
        provider_turn_id: id("provider-turn:1"),
        request_runtime_restart: true,
    });
    assert!(matches!(stopped.await, Err(AdapterError::Interrupt { .. })));
}

#[tokio::test]
async fn an_idle_process_ends_at_once() {
    let world = World::new();
    configure(&world, entry("old", json!({})));
    world.open("thread:1", S).await;
    configure(&world, entry("old", json!({"enabled": false})));
    world.manager.release_reconfigured().await;
    assert!(!live(&world).await);
}

#[tokio::test]
async fn a_name_and_a_colour_leave_it() {
    let world = World::new();
    working(&world).await;
    let shown = json!({"displayName": "Work", "accentColor": "#123456"});
    configure(&world, entry("old", shown));
    world.manager.release_reconfigured().await;
    world.settle().await;
    assert!(live(&world).await);
}

#[tokio::test]
async fn new_custom_models_let_the_turn_finish() {
    let world = World::new();
    let mut events = working(&world).await;
    configure(&world, with_models());
    world.manager.release_reconfigured().await;
    world.settle().await;
    assert!(live(&world).await);
    // A message sent meanwhile steers the turn that runs.
    world.open("thread:1", S).await;
    assert_eq!(world.agents(), 1);

    world.agent(0).emit(terminal(P1, 1)).await;
    assert_eq!(events.recv().await.unwrap().unwrap(), terminal(P1, 1));
    world.settle().await;
    assert!(!live(&world).await);
    assert_eq!(world.agent(0).closes(), 1);
}

#[tokio::test]
async fn the_next_turn_after_a_change_gets_a_new_process() {
    for changed in [entry("new", json!({})), with_models()] {
        let world = World::new();
        configure(&world, entry("old", json!({})));
        world.open("thread:1", S).await;
        configure(&world, changed);
        // Sent before anybody has looked at the settings.
        world.open("thread:1", S).await;
        assert_eq!(world.agents(), 2);
        assert_eq!(world.agent(0).closes(), 1);
        assert!(live(&world).await);
    }
}

#[tokio::test]
async fn a_change_while_a_process_starts_ends_it() {
    let world = World::new();
    let gate = CancellationToken::new();
    configure(&world, entry("old", json!({})));
    world.behave(|behaviour| behaviour.open_gate = Some(gate.clone()));
    let change = async {
        world.settle().await;
        configure(&world, entry("new", json!({})));
        world.manager.release_reconfigured().await;
        gate.cancel();
    };
    tokio::join!(world.open("thread:1", S), change);
    assert!(!live(&world).await);
    assert_eq!(world.agent(0).closes(), 1);
}

#[tokio::test]
async fn a_new_program_ends_a_process_that_waited_for_its_turn() {
    let world = World::new();
    working(&world).await;
    configure(&world, with_models());
    world.manager.release_reconfigured().await;
    assert!(live(&world).await);
    configure(&world, entry("new", json!({})));
    world.manager.release_reconfigured().await;
    assert!(!live(&world).await);
}

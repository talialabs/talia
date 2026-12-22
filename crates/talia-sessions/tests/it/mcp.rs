//! The credentials for the server's MCP endpoint live as long as the process
//! that holds them.

use std::time::Duration;

use talia_kernel::{ReleaseReason, Sessions};
use tokio_util::sync::CancellationToken;

use crate::support::*;

const S: &str = "session:1";
const P1: &str = "provider-thread:1";
const P2: &str = "provider-thread:2";

#[tokio::test]
async fn a_credential_ends_with_the_process() {
    let world = World::new();
    world.open("thread:1", S).await;
    world.open("thread:1", S).await;
    assert_eq!(world.credentials.take(), ["1 for thread:1 on codex"]);
    world.open("thread:2", S).await;
    assert_eq!(world.credentials.take(), ["2 for thread:2 on codex"]);

    // Only once the process is gone: it may still call.
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.close_gate = Some(gate.clone()));
    let manager = world.manager.clone();
    let release = tokio::spawn(async move {
        let why = ReleaseReason::ManualShutdown;
        manager.release(&id(S), why, None).await
    });
    world.settle().await;
    assert!(world.credentials.take().is_empty());
    gate.cancel();
    release.await.unwrap().unwrap();
    let mut revoked = world.credentials.take();
    revoked.sort();
    assert_eq!(revoked, ["1 revoked", "2 revoked"]);
}

#[tokio::test]
async fn an_open_that_fails_gives_its_credential_back() {
    let world = World::new();
    let gate = CancellationToken::new();
    world.behave(|behaviour| behaviour.open_gate = Some(gate));
    let manager = world.manager.clone();
    let open = tokio::spawn(async move { manager.open(opening("thread:1", S)).await.is_ok() });
    world.settle().await;
    assert_eq!(world.credentials.take(), ["1 for thread:1 on codex"]);
    open.abort();
    world.settle().await;
    assert_eq!(world.credentials.take(), ["1 revoked"]);
}

#[tokio::test]
async fn a_long_turn_keeps_its_credential_valid() {
    let world = World::new();
    let session = world.open("thread:1", S).await;
    world.credentials.take();
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    assert_eq!(world.credentials.take(), ["touch thread:1"]);
    world.settle().await;
    let hour = Duration::from_secs(60 * 60);
    for _ in 0..2 {
        world.clock.advance(hour).await;
        assert_eq!(world.credentials.take(), ["touch thread:1"]);
    }
    world.agent(0).emit(terminal(P1, 1)).await;
    world.settle().await;
    world.clock.advance(hour).await;
    // The process ended as idle, and nobody kept the credential.
    assert_eq!(world.credentials.take(), ["1 revoked"]);
}

#[tokio::test]
async fn a_thread_that_is_detached_ends_its_routes() {
    let world = World::new();
    world.open("thread:1", S).await;
    world.open("thread:2", S).await;
    world.credentials.take();
    let manager = &world.manager;
    let thread = id("thread:2");
    manager.detach(&id(S), &thread, None).await.unwrap();
    // The credential stays with the process.
    assert_eq!(world.credentials.take(), ["2 routes ended"]);
    // A detach of a thread that has left touches nothing.
    manager.detach(&id(S), &thread, None).await.unwrap();
    assert!(world.credentials.take().is_empty());
}

#[tokio::test]
async fn a_thread_detached_while_its_credential_was_made_ends_its_routes() {
    let world = World::new();
    world.open("thread:1", S).await;
    world.credentials.take();
    let gate = CancellationToken::new();
    *world.credentials.held.lock().unwrap() = Some(gate.clone());
    let manager = world.manager.clone();
    let open = tokio::spawn(async move { manager.open(opening("thread:2", S)).await.is_ok() });
    world.settle().await;
    let manager = &world.manager;
    manager.detach(&id(S), &id("thread:2"), None).await.unwrap();
    assert_eq!(world.credentials.take(), ["2 for thread:2 on codex"]);
    gate.cancel();
    assert!(open.await.unwrap());
    assert_eq!(world.credentials.take(), ["2 routes ended"]);
}

#[tokio::test]
async fn an_idle_thread_that_leaves_ends_its_routes() {
    let world = World::new();
    world.behave(|behaviour| behaviour.features.unload_thread = true);
    let session = world.open("thread:1", S).await;
    world.open("thread:2", S).await;
    session.start_turn(turn("thread:2", P2, 1)).await.unwrap();
    session.start_turn(turn("thread:1", P1, 1)).await.unwrap();
    world.agent(0).emit(terminal(P1, 1)).await;
    world.settle().await;
    world.credentials.take();
    world.clock.advance(Duration::from_secs(2 * 60)).await;
    let happened = world.credentials.take();
    assert!(
        happened.contains(&"1 routes ended".to_owned()),
        "{happened:?}"
    );
}

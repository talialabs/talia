//! A copy that was compacted beside the session, when the start is dropped.

use std::sync::Arc;

use tokio::sync::Semaphore;

use crate::world::{Scenario, World};

/// Starts the run of a recording, drops the start while the first write is
/// stored but not answered, as a server that stops does, and lets it answer.
async fn dropped_in_the_write(recording: &str) -> Arc<World> {
    let world = World::new(Scenario::read(recording));
    let answers = Arc::new(Semaphore::new(0));
    *world.answers.lock().unwrap() = Some(Arc::clone(&answers));
    let start = tokio::spawn({
        let world = Arc::clone(&world);
        async move { world.play().await }
    });
    while world.writes().is_empty() {
        tokio::task::yield_now().await;
    }
    start.abort();
    assert!(start.await.unwrap_err().is_cancelled());
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    answers.add_permits(1);
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    world
}

#[tokio::test]
async fn a_copy_the_thread_is_on_outlives_a_start_that_is_dropped() {
    for recording in [
        include_str!("../upstream/recorded/copy-due.json"),
        include_str!("../upstream/recorded/copy-command.json"),
    ] {
        let world = dropped_in_the_write(recording).await;
        let writes = world.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0]["committed"], true);
        let thread = world.records.lock().unwrap().provider_threads[0].clone();
        let native = serde_json::to_value(&thread).unwrap();
        assert_eq!(native["nativeThreadRef"]["nativeId"], "native-compacted");
        let called = world.called();
        assert!(called.contains(&"applyPreparedCompaction".to_owned()));
        assert!(!called.contains(&"discardPreparedCompaction".to_owned()));
    }
}

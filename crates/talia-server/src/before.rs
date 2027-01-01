//! The server before this one, where it has just ended.
//!
//! A server that stops takes its record (`server-runtime.json`) away first and lets go of its data
//! a moment later, once the database is closed. Whoever starts it again sees only the record: in
//! that moment, longer on a busy machine, the new server was told that one is already running. It
//! waits instead, as long as the data is held and no record names a server that runs. T3 Code's
//! server gives up after a quarter of a second.

use std::time::Duration;

use talia_prims::Clock;
use talia_store::{StateDir, is_owner_lock_held};

use crate::runtime_state;

const LOOK: Duration = Duration::from_millis(50);
/// Whoever holds the data for longer does not end: a server that starts, or a command at work.
const PATIENCE: Duration = Duration::from_secs(10);

/// Waits until the data is free, or is surely somebody else's.
pub(crate) async fn let_go(clock: &dyn Clock, state: &StateDir) {
    let began = clock.monotonic();
    let mut told = false;
    while clock.monotonic().saturating_sub(began) < PATIENCE && is_ending(state).await {
        if !told {
            tracing::info!("waiting until the server before this one has let go of the data");
            told = true;
        }
        clock.sleep(LOOK).await;
    }
}

/// In doubt it is not: what is wrong with the data is then said by who opens it.
async fn is_ending(state: &StateDir) -> bool {
    let state = state.clone();
    let look = move || {
        !runtime_state::is_anothers(state.path()) && is_owner_lock_held(&state).unwrap_or(false)
    };
    tokio::task::spawn_blocking(look).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use talia_prims::{DateTimeUtc, ManualClock, SystemClock};
    use talia_store::OwnerLock;

    use super::*;

    /// How long it waits, while `each` is told of every look.
    async fn waits(state: &StateDir, mut each: impl FnMut()) -> Duration {
        let clock = ManualClock::default();
        let (timer, of): (Arc<dyn Clock>, _) = (Arc::new(clock.clone()), state.clone());
        let waiting = tokio::spawn(async move { let_go(&*timer, &of).await });
        while !waiting.is_finished() {
            if clock.sleepers() > 0 {
                each();
                clock.advance(LOOK).await;
            }
            tokio::task::yield_now().await;
        }
        waiting.await.unwrap();
        clock.monotonic()
    }

    #[tokio::test]
    async fn the_data_is_waited_for_until_it_is_free_and_not_for_ever() {
        let home = tempfile::tempdir().unwrap();
        let state = StateDir::new(home.path());
        assert_eq!(waits(&state, || ()).await, Duration::ZERO);

        let mut lock = Some(OwnerLock::acquire(&state).unwrap());
        assert_eq!(waits(&state, || ()).await, PATIENCE);

        let mut looks = 0;
        let waited = waits(&state, || {
            looks += 1;
            if looks == 3 {
                drop(lock.take());
            }
        });
        assert_eq!(waited.await, LOOK * 3);
    }

    /// Who finds a server that is there is told so at once.
    #[tokio::test]
    async fn a_server_with_a_record_is_not_waited_for() {
        let home = tempfile::tempdir().unwrap();
        let state = StateDir::new(home.path());
        let _lock = OwnerLock::acquire(&state).unwrap();
        let says = |text: String| {
            std::fs::write(home.path().join("server-runtime.json"), text).unwrap();
        };
        let mut other = tokio::process::Command::new("sleep");
        let mut other = other.arg("600").kill_on_drop(true).spawn().unwrap();
        let pid = other.id().unwrap();
        let now = DateTimeUtc::now(&SystemClock::new()).format_iso();
        says(format!(r#"{{"pid":{pid},"startedAt":"{now}"}}"#));
        assert_eq!(waits(&state, || ()).await, Duration::ZERO);

        // Left by one that crashed: its number is another program's by now, or nobody's.
        says(format!(
            r#"{{"pid":{pid},"startedAt":"2020-01-01T00:00:00.000Z"}}"#
        ));
        assert_eq!(waits(&state, || ()).await, PATIENCE);
        says(format!(r#"{{"pid":{pid},"startedAt":"{now}"}}"#));
        other.kill().await.unwrap();
        assert_eq!(waits(&state, || ()).await, PATIENCE);
        says("{}".to_owned());
        assert_eq!(waits(&state, || ()).await, PATIENCE);
    }
}

//! What the server does for the database at an interval.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use talia_prims::Clock;
use talia_store::{OWNER_WATCH_INTERVAL, RECLAIM_INTERVAL, Store};
use tokio_util::sync::CancellationToken;

/// Runs `work` every `interval` until it returns false (then this is true) or
/// `stop` is cancelled.
async fn every<Fut: Future<Output = bool>>(
    clock: Arc<dyn Clock>,
    interval: Duration,
    stop: CancellationToken,
    work: impl Fn() -> Fut,
) -> bool {
    loop {
        tokio::select! {
            () = stop.cancelled() => return false,
            () = clock.sleep(interval) => {}
        }
        if !work().await {
            return true;
        }
    }
}

/// Gives free pages back to the file system.
pub async fn reclaim(store: Store, clock: Arc<dyn Clock>, stop: CancellationToken) {
    every(clock, RECLAIM_INTERVAL, stop, || async {
        if let Err(error) = store.reclaim_free_pages().await {
            tracing::warn!(%error, "could not return free database pages");
        }
        true
    })
    .await;
}

/// Returns true once another server could take the database.
pub async fn ownership_lost(store: Store, clock: Arc<dyn Clock>, stop: CancellationToken) -> bool {
    every(clock, OWNER_WATCH_INTERVAL, stop, || async {
        let store = store.clone();
        // It looks at a file, which waits when the volume does.
        tokio::task::spawn_blocking(move || store.owns_database())
            .await
            .unwrap_or(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use talia_prims::ManualClock;

    use super::*;

    #[tokio::test]
    async fn work_repeats_until_it_says_no_or_is_stopped() {
        let clock = ManualClock::default();
        let count = Arc::new(AtomicU32::new(0));
        let run = |limit: u32, stop: &CancellationToken| {
            let (count, stop) = (Arc::clone(&count), stop.clone());
            let clock: Arc<dyn Clock> = Arc::new(clock.clone());
            tokio::spawn(async move {
                every(clock, Duration::from_secs(5), stop, || async {
                    count.fetch_add(1, Ordering::Relaxed) + 1 < limit
                })
                .await
            })
        };
        let lost = run(2, &CancellationToken::new());
        clock.advance(Duration::from_secs(9)).await;
        assert_eq!(count.load(Ordering::Relaxed), 1);
        clock.advance(Duration::from_secs(1)).await;
        assert!(lost.await.unwrap());

        let stop = CancellationToken::new();
        let stopped = run(u32::MAX, &stop);
        stop.cancel();
        assert!(!stopped.await.unwrap());
    }
}

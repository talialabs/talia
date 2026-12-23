//! A desktop app that started this server may die without stopping it: the
//! server then ends by itself, or it would keep the data's lock and block the
//! app's next one. Upstream: `launcherWatch.ts`.

use std::time::Duration;

use talia_prims::Clock;

const POLL: Duration = Duration::from_secs(2);
/// The app's own grace before it kills; one that is gone cannot.
pub const GRACE: Duration = Duration::from_secs(5);

/// Completes when the parent is no longer `launcher`, the one at start. Never
/// for a server that init started.
pub async fn gone(clock: &dyn Clock, launcher: u32, parent: impl Fn() -> u32) {
    if launcher <= 1 {
        return std::future::pending().await;
    }
    while parent() == launcher {
        clock.sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use talia_prims::ManualClock;

    use super::*;

    #[tokio::test]
    async fn the_server_learns_that_its_parent_is_gone() {
        let clock = Arc::new(ManualClock::default());
        let parent = Arc::new(AtomicU32::new(40));
        let watch = tokio::spawn({
            let (clock, parent) = (Arc::clone(&clock), Arc::clone(&parent));
            async move { gone(&*clock, 40, move || parent.load(Ordering::Relaxed)).await }
        });
        clock.advance(10 * POLL).await;
        assert!(!watch.is_finished());
        // Taken in by another.
        parent.store(1, Ordering::Relaxed);
        clock.advance(POLL).await;
        watch.await.unwrap();
    }

    #[tokio::test]
    async fn a_server_of_init_is_not_watched() {
        let clock = ManualClock::default();
        for launcher in [0, 1] {
            let watch = gone(&clock, launcher, || 7);
            let waited = tokio::select! {
                biased;
                () = watch => false,
                () = std::future::ready(()) => true,
            };
            assert!(waited);
        }
    }
}

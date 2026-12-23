//! A desktop app that started this server may die without stopping it: the
//! server then ends by itself, or it would keep the data's lock and block the
//! app's next one. Upstream: `launcherWatch.ts`.

use std::process::Command;
use std::time::Duration;

use talia_prims::Clock;

const POLL: Duration = Duration::from_secs(2);
/// The app's own grace before it kills; one that is gone cannot.
pub const GRACE: Duration = Duration::from_secs(5);

/// Carries the parent at a process's first start to the program's next run in
/// it: by then the app may be gone, and whoever took this one in is not it.
pub const NOTED: &str = "TALIA_LAUNCHER";

/// The parent at this process's first start: what an earlier run of it `noted`,
/// else `parent`.
pub fn at_start(noted: Option<&str>, own: u32, parent: u32) -> u32 {
    noted
        .and_then(|noted| noted.split_once(':'))
        .filter(|(by, _)| *by == own.to_string())
        .and_then(|(_, launcher)| launcher.parse().ok())
        .unwrap_or(parent)
}

/// Notes `launcher` for `again`, which takes this process's place.
pub fn hand_to(again: &mut Command, launcher: u32) {
    again.env(NOTED, format!("{}:{launcher}", std::process::id()));
}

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

    #[test]
    fn the_first_parent_is_kept_over_a_second_run() {
        assert_eq!(at_start(None, 9, 40), 40);
        assert_eq!(at_start(Some("9:40"), 9, 1), 40);
        // Another process's note, as a child of the server inherits it.
        assert_eq!(at_start(Some("8:40"), 9, 7), 7);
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

//! The windows pages open, from when Chromium makes one until it shows its
//! first page. Until then it is no tab: one that only downloads a file never
//! is, and the download is its opener's. Playwright, whose `popup` event
//! upstream takes a window from, holds it back the same way.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde_json::Value;

use crate::chrome::launch::Running;

/// How many may be waiting. One whose address answers nothing to show waits
/// until this many others have.
const MOST_WAITING: usize = 32;

/// A window that has shown no page yet.
pub(super) struct Window {
    pub(super) browser: Weak<Running>,
    /// Chromium's description of its target, with the `openerId`.
    pub(super) info: Value,
}

/// The oldest first.
#[derive(Default)]
pub(super) struct Waiting(Mutex<Vec<Window>>);

impl Waiting {
    fn lock(&self) -> MutexGuard<'_, Vec<Window>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds a new window; returns the one there is no longer room for.
    pub(super) fn hold(&self, browser: &Arc<Running>, info: Value) -> Option<Window> {
        let mut waiting = self.lock();
        waiting.push(Window {
            browser: Arc::downgrade(browser),
            info,
        });
        (waiting.len() > MOST_WAITING).then(|| waiting.remove(0))
    }

    /// Lets a window go: it shows a page, downloads or is gone.
    pub(super) fn take(&self, target: &str) -> Option<Window> {
        let mut waiting = self.lock();
        let found = waiting
            .iter()
            .position(|window| window.info["targetId"] == target)?;
        Some(waiting.remove(found))
    }
}

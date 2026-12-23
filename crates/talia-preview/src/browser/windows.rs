//! The windows pages open. One is no tab until it shows its first page or
//! begins to download a file, which is when the `popup` event that upstream
//! takes a window from fires: Playwright holds it back until one of the two.
//! A window of a download is an empty tab, and the download is its opener's.
//!
//! A window that does neither is seen by nobody, so each opener has few of
//! them, and they close with its tab.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde_json::Value;

use crate::chrome::launch::Running;

/// How many one page may have that are no tab. One whose address answers
/// nothing to show waits until its opener has opened this many others.
const MOST_UNSEEN: usize = 8;

struct Window<B> {
    browser: Weak<B>,
    target: String,
    opener: String,
    /// Chromium's description of its target, with the `openerId`.
    info: Value,
    /// Kept for who opened it once it is: its tab may still be being made.
    is_tab: bool,
}

/// A window to be closed, in its browser.
pub(super) type Closing<B> = (Weak<B>, String);

/// The oldest first.
pub(super) struct Windows<B = Running>(Mutex<Vec<Window<B>>>);

impl<B> Default for Windows<B> {
    fn default() -> Self {
        Self(Mutex::new(Vec::new()))
    }
}

impl<B> Windows<B> {
    fn lock(&self) -> MutexGuard<'_, Vec<Window<B>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds a new window; returns the one its opener has no room for.
    pub(super) fn opened(&self, browser: &Arc<B>, info: &Value) -> Option<Closing<B>> {
        let text = |name: &str| info[name].as_str().filter(|text| !text.is_empty());
        let (target, opener) = (text("targetId")?, text("openerId")?);
        let mut windows = self.lock();
        windows.push(Window {
            browser: Arc::downgrade(browser),
            target: target.to_owned(),
            opener: opener.to_owned(),
            info: info.clone(),
            is_tab: false,
        });
        let unseen = windows
            .iter()
            .filter(|window| window.opener == opener && !window.is_tab);
        if unseen.count() <= MOST_UNSEEN {
            return None;
        }
        let oldest = windows
            .iter()
            .position(|window| window.opener == opener && !window.is_tab)?;
        let oldest = windows.remove(oldest);
        Some((oldest.browser, oldest.target))
    }

    /// A waiting window is one no longer: what to make its tab from.
    pub(super) fn shows(&self, target: &str) -> Option<Value> {
        let mut windows = self.lock();
        let window = windows
            .iter_mut()
            .find(|window| window.target == target && !window.is_tab)?;
        window.is_tab = true;
        Some(window.info.clone())
    }

    pub(super) fn opener_of(&self, target: &str) -> Option<String> {
        let windows = self.lock();
        let window = windows.iter().find(|window| window.target == target)?;
        Some(window.opener.clone())
    }

    pub(super) fn gone(&self, target: &str) {
        self.lock().retain(|window| window.target != target);
    }

    /// Takes the windows of a closing tab that are no tabs themselves.
    pub(super) fn unseen_of(&self, opener: &str) -> Vec<Closing<B>> {
        let mut windows = self.lock();
        let (closing, kept) = std::mem::take(&mut *windows)
            .into_iter()
            .partition(|window| window.opener == opener && !window.is_tab);
        *windows = kept;
        let closing: Vec<Window<B>> = closing;
        closing
            .into_iter()
            .map(|window| (window.browser, window.target))
            .collect()
    }

    /// Forgets the windows of a browser that is gone.
    pub(super) fn lose(&self, browser: &Arc<B>) {
        self.lock()
            .retain(|window| window.browser.as_ptr() != Arc::as_ptr(browser));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info(target: &str, opener: &str) -> Value {
        json!({ "targetId": target, "openerId": opener })
    }

    fn targets(closing: Vec<Closing<()>>) -> Vec<String> {
        closing.into_iter().map(|(_, target)| target).collect()
    }

    #[test]
    fn a_page_has_few_windows_that_are_no_tab_and_they_close_with_it() {
        let windows = Windows::<()>::default();
        let browser = Arc::new(());
        let open = |target: &str, opener: &str| {
            windows
                .opened(&browser, &info(target, opener))
                .map(|(_, closed)| closed)
        };
        assert_eq!(open("other", "b"), None);
        for n in 0..MOST_UNSEEN {
            assert_eq!(open(&n.to_string(), "a"), None);
        }
        // One that is a tab is waiting no longer.
        assert!(windows.shows("1").is_some());
        assert!(windows.shows("1").is_none());
        assert_eq!(open("8", "a"), None);
        // The oldest that waits makes room, and only one of the same opener.
        assert_eq!(open("9", "a"), Some("0".to_owned()));
        assert_eq!(windows.opener_of("1"), Some("a".to_owned()));
        let closed = targets(windows.unseen_of("a"));
        assert_eq!(closed, ["2", "3", "4", "5", "6", "7", "8", "9"]);
        assert_eq!(windows.opener_of("1"), Some("a".to_owned()));
        assert_eq!(targets(windows.unseen_of("b")), ["other"]);
        windows.gone("1");
        assert_eq!(windows.opener_of("1"), None);
    }
}

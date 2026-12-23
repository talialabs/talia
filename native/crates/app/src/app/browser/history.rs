//! The pages the project's browser was taken to: written when the person goes somewhere, titled
//! when the page says what it is, and offered by an empty tab.

use talia_native_client::Store;
use talia_native_client::browser::history::Visit;
use talia_native_client::browser::{Tab, host};

use crate::app::Main;

impl Main {
    /// Where the open thread's pages are kept, under its project, and the server's host.
    fn history_of(&self) -> Option<(&Store, String, String)> {
        let store = self.kept_store()?;
        let project = &self.thread_row()?.project_id;
        let project = format!("{}:{project}", self.quotes.environment);
        let server = host(&self.origin).unwrap_or_default();
        let server = server.split(':').next().unwrap_or_default().to_owned();
        Some((store, project, server))
    }

    /// The pages an empty tab offers (`PreviewEmptyState`, eight of them).
    #[must_use]
    pub fn recent_pages(&self) -> Vec<Visit> {
        let Some((store, project, _)) = self.history_of() else {
            return Vec::new();
        };
        store.visits(&project).into_iter().take(8).collect()
    }

    /// The person took the browser to `url`. A history that cannot be written is no reason to
    /// stop them.
    pub(crate) fn record_visit(&self, url: &str) {
        if let Some((store, project, server)) = self.history_of() {
            let _ = store.visit(&project, url, &server);
        }
    }

    /// A page of this thread has said what it is; an Incognito one is not written down.
    pub(super) fn record_title(&self, thread: &str, tab: &Tab) {
        if tab.loading
            || tab.failure.is_some()
            || tab.title.is_empty()
            || tab.shown.profile == Some("Incognito")
            || self.thread_id() != Some(thread)
        {
            return;
        }
        if let Some((store, project, server)) = self.history_of() {
            let _ = store.title_visit(&project, &tab.url, &tab.title, &server);
        }
    }

    pub fn forget_page(&mut self, url: &str) {
        if let Some((store, project, _)) = self.history_of() {
            let _ = store.forget_visit(&project, url);
        }
    }
}

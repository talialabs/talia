//! Histories between runs of a terminal.

use super::Inner;
use super::session::{Key, Session};
use crate::error::TerminalError;
use crate::history::History;

impl Inner {
    pub(super) async fn load_history(&self, _key: &Key) -> Result<History, TerminalError> {
        let config = &self.config;
        Ok(History::new(
            config.history_line_limit,
            "",
            config.history_byte_limit,
        ))
    }

    pub(super) fn persist(&self, _session: &Session) {}

    pub(super) fn persist_now(&self, _session: &Session) {}

    pub(super) async fn flush_history(&self, _key: &Key) {}

    pub(super) async fn flush_all(&self) {}

    pub(super) async fn delete_history(&self, _key: &Key) {}

    pub(super) async fn delete_thread_history(&self, _thread_id: &str) {}
}

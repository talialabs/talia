//! What this app tells the server it is looking at (`backgroundActivityReporter.ts`), so that work
//! nobody asked for runs while somebody looks: fetching what a shown folder is ahead and behind by,
//! for one. All of it is pure: the time is given.

use std::io;

use serde_json::{Value, json};

use crate::store::Store;
use crate::time::Millis;

/// The request that says it.
pub const REPORT: &str = "server.reportClientActivity";
/// How long the server holds a report (`LEASE_TTL_MS`, the most it allows).
pub const LEASE: Millis = 120_000;
/// An unchanged report is said again after this (`REPORT_INTERVAL_MS`).
pub const EVERY: Millis = 75_000;
/// The app counts as in use for this long after the last key, pointer or wheel.
pub const RECENT: Millis = 120_000;
/// One that was not taken is tried once more after this (`RETRY_DELAY_MS`).
pub const RETRY: Millis = 2_000;

/// What a report says of this app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Presence {
    /// The window is on screen.
    pub visible: bool,
    pub focused: bool,
    /// Used within [`RECENT`].
    pub recent: bool,
    /// The folder whose branch status is shown.
    pub folder: Option<String>,
}

/// When to say it.
#[derive(Debug, Default)]
pub struct Reporter {
    sent: Option<(Presence, Millis)>,
    retry_at: Option<Millis>,
    retrying: bool,
}

impl Reporter {
    /// There is no connection: the next one hears it at once.
    pub fn disconnected(&mut self) {
        *self = Self::default();
    }

    /// What is to be said now: something that changed, or what was last said before the server
    /// lets go of it.
    pub fn due(&mut self, presence: Presence, now: Millis) -> Option<Presence> {
        let retry = self.retry_at.is_some_and(|at| at <= now);
        let stale = self
            .sent
            .as_ref()
            .is_none_or(|(said, at)| *said != presence || now - at >= EVERY);
        if !stale && !retry {
            return None;
        }
        self.retrying = retry && !stale;
        self.retry_at = None;
        self.sent = Some((presence.clone(), now));
        Some(presence)
    }

    /// The last report was not taken. A hidden window does not try again before its time.
    pub fn failed(&mut self, now: Millis) {
        let visible = self.sent.as_ref().is_some_and(|(said, _)| said.visible);
        if visible && !self.retrying {
            self.retry_at = Some(now + RETRY);
        }
    }

    /// When there is something to say even if nothing changes.
    #[must_use]
    pub fn next_due(&self) -> Option<Millis> {
        let renew = self.sent.as_ref().map(|(_, at)| at + EVERY);
        self.retry_at.into_iter().chain(renew).min()
    }
}

/// The payload of [`REPORT`].
#[must_use]
pub fn report(client: &str, presence: &Presence, now: Millis) -> Value {
    let mut scopes = vec![json!({"type": "provider-status"})];
    if let Some(folder) = &presence.folder {
        scopes.push(json!({"type": "vcs-status", "cwd": folder}));
    }
    let observed = jiff::Timestamp::from_millisecond(now).unwrap_or_default();
    json!({
        "clientId": client,
        "clientKind": "desktop-renderer",
        "visible": presence.visible,
        "focused": presence.focused,
        "recentlyInteracted": presence.recent,
        "appState": if presence.visible { "active" } else { "background" },
        "scopes": scopes,
        "ttlMs": LEASE,
        "observedAt": observed.to_string(),
    })
}

const FILE: &str = "activity-client-id";

impl Store {
    /// What this device calls itself in its reports: `fresh` the first time, then the same.
    ///
    /// # Errors
    /// When a new one cannot be written.
    pub fn activity_client(&self, fresh: impl FnOnce() -> String) -> io::Result<String> {
        let _held = self.hold_choices()?;
        let path = self.folder().join(FILE);
        if let Ok(kept) = std::fs::read_to_string(&path)
            && !kept.trim().is_empty()
        {
            return Ok(kept.trim().to_owned());
        }
        let id = fresh();
        self.put_file(FILE, id.as_bytes())?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(folder: Option<&str>) -> Presence {
        Presence {
            visible: true,
            focused: true,
            recent: true,
            folder: folder.map(str::to_owned),
        }
    }

    #[test]
    fn it_is_said_when_it_changes_and_again_before_it_runs_out() {
        let mut reporter = Reporter::default();
        let first = shown(Some("/repo"));
        assert_eq!(reporter.due(first.clone(), 0), Some(first.clone()));
        assert_eq!(reporter.due(first.clone(), 1_000), None);
        assert_eq!(reporter.next_due(), Some(EVERY));
        const { assert!(EVERY < LEASE) };
        assert_eq!(reporter.due(first.clone(), EVERY), Some(first));
        let other = shown(Some("/other"));
        assert_eq!(reporter.due(other.clone(), EVERY + 1), Some(other.clone()));
        let hidden = Presence {
            visible: false,
            focused: false,
            ..other
        };
        assert_eq!(reporter.due(hidden.clone(), EVERY + 2), Some(hidden));
    }

    #[test]
    fn a_report_that_fails_is_tried_once_more_and_a_new_connection_hears_it_at_once() {
        let mut reporter = Reporter::default();
        let said = shown(None);
        reporter.due(said.clone(), 0);
        reporter.failed(100);
        assert_eq!(reporter.next_due(), Some(100 + RETRY));
        assert_eq!(reporter.due(said.clone(), 100 + RETRY), Some(said.clone()));
        reporter.failed(100 + RETRY);
        assert_eq!(reporter.next_due(), Some(100 + RETRY + EVERY));
        reporter.disconnected();
        assert_eq!(reporter.due(said.clone(), 5_000), Some(said));
    }

    #[test]
    fn a_report_says_what_the_server_reads() {
        let value = report("client:1", &shown(Some("/repo")), 0);
        assert_eq!(
            value["scopes"][1],
            json!({"type": "vcs-status", "cwd": "/repo"})
        );
        assert_eq!(value["ttlMs"], 120_000);
        assert_eq!(value["observedAt"], "1970-01-01T00:00:00Z");
        assert_eq!(value["visible"], true);
    }

    #[test]
    fn a_device_keeps_its_name() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let first = store.activity_client(|| "client:1".into()).expect("kept");
        let second = store.activity_client(|| "client:2".into()).expect("read");
        assert_eq!((first.as_str(), second.as_str()), ("client:1", "client:1"));
    }
}

//! The local copy of the list and the last threads, and why there is no connection: what the banner
//! over the message field needs to know beside the connection itself.

use talia_native_client::View;
use talia_native_client::connection::State as Connection;
use talia_native_client::offline::{countdown, headline};
use talia_native_client::time::Millis;

use super::Main;

/// A reconnect that is quicker than this is not spoken of (`ENVIRONMENT_RECONNECT_WARNING_GRACE_MS`).
const GRACE: Millis = 2_000;

#[derive(Default)]
pub struct State {
    /// The connection as of the last look.
    seen: Option<Connection>,
    /// Since when it has been connecting or waiting without a break.
    since: Option<Millis>,
    /// When the next attempt comes.
    retry_at: Option<Millis>,
    /// Why the last attempt failed, for while the next one is under way.
    reason: Option<String>,
    /// The connection changed, and the next tick says when: to the next attempt from then.
    changed: Option<Millis>,
    now: Millis,
}

/// What the banner says.
pub struct Banner {
    pub title: String,
    /// "Trying again in 4s", while an attempt is waited for.
    pub countdown: Option<String>,
    pub headline: Option<String>,
    pub reason: Option<String>,
    /// The server has to be asked again by hand: nothing happens by itself.
    pub blocked: bool,
    /// "Pair again" is a way out.
    pub pair: bool,
    /// Nothing has failed yet, so there is nothing to hurry.
    pub first: bool,
}

impl Main {
    /// Before another view is drawn.
    pub(crate) fn connection_changes(&mut self, view: &View) {
        let offline = &mut self.offline;
        if offline.seen.as_ref() == Some(&view.connection) {
            return;
        }
        offline.seen = Some(view.connection.clone());
        offline.retry_at = None;
        offline.changed = Some(Millis::try_from(view.retry_in.as_millis()).unwrap_or(0));
        match &view.connection {
            Connection::Connected { .. } => {
                offline.since = None;
                offline.reason = None;
                offline.changed = None;
            }
            Connection::Waiting { reason, .. } => offline.reason = Some(reason.clone()),
            Connection::Connecting { .. } | Connection::Blocked { .. } => {}
        }
    }

    /// The time, for the grace and the countdown.
    pub(crate) fn offline_tick(&mut self, now: Millis) {
        let offline = &mut self.offline;
        offline.now = now;
        let Some(retry_in) = offline.changed.take() else {
            return;
        };
        match offline.seen {
            Some(Connection::Blocked { .. }) => offline.since = None,
            Some(Connection::Waiting { .. }) => {
                offline.since.get_or_insert(now);
                offline.retry_at = Some(now + retry_in);
            }
            _ => {
                offline.since.get_or_insert(now);
            }
        }
    }

    /// When the banner says something else by itself.
    pub(crate) fn offline_changes_at(&self, now: Millis) -> Option<Millis> {
        let grace = self.offline.since.map(|since| since + GRACE);
        let second = { self.offline.retry_at.filter(|at| *at > now) }
            .map(|at| now + (at - now - 1) % 1_000 + 1);
        [grace.filter(|end| *end > now), second]
            .into_iter()
            .flatten()
            .min()
    }

    #[must_use]
    pub fn connection_banner(&self) -> Option<Banner> {
        let state = &self.view.connection;
        let offline = &self.offline;
        let quick = match offline.since {
            Some(since) => offline.now - since < GRACE,
            None => offline.changed.is_some(),
        };
        let (blocked, pair, first) = match state {
            Connection::Connected { .. } => return None,
            Connection::Connecting { .. } | Connection::Waiting { .. } if quick => return None,
            Connection::Connecting { failures } => (false, false, *failures == 0),
            Connection::Waiting { .. } => (false, true, false),
            Connection::Blocked { pair_again, .. } => (true, *pair_again, false),
        };
        let host = self.environment.as_str();
        let reason = match state {
            Connection::Waiting { reason, .. } | Connection::Blocked { reason, .. } => {
                Some(reason.clone())
            }
            _ => None,
        };
        Some(Banner {
            title: if blocked {
                format!("{host} is offline")
            } else {
                format!("{host} is reconnecting")
            },
            countdown: offline.retry_at.map(|at| countdown(at - offline.now)),
            headline: headline(state, host, offline.reason.as_deref()),
            reason,
            blocked,
            pair,
            first,
        })
    }
}

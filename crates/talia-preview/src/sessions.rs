//! The tabs a thread has, and who hears about them: upstream's
//! `preview/Manager.ts`. A session is a row of state; the browser that draws a
//! server tab follows these events.

use std::sync::{Mutex, MutexGuard, PoisonError};

use talia_prims::{Clock, DateTimeUtc, UuidSource};
use tokio::sync::mpsc;

use crate::address;
use crate::model::{
    Adjustment, ColorScheme, Event, EventBody, ListResult, NavStatus, PreviewError, RevealRequest,
    Runtime, Snapshot, Viewport,
};

/// What a new tab starts with.
#[derive(Clone, Debug, Default)]
pub struct Open {
    pub thread_id: String,
    pub url: Option<String>,
    pub viewport: Option<Viewport>,
    pub profile_id: Option<String>,
    pub runtime: Option<Runtime>,
    pub color_scheme: Option<ColorScheme>,
    pub zoom_factor: Option<f64>,
    pub reveal: Option<bool>,
    /// The server's own browser is to have it, also where the app could draw it.
    pub headless: bool,
    /// The agent session that opened it and may drive it.
    pub automation_owner: Option<String>,
    pub opener_tab_id: Option<String>,
}

/// What a page says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub nav_status: NavStatus,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

struct State {
    /// In the order they were opened.
    sessions: Vec<Snapshot>,
    revision: u64,
    tabs_made: u64,
    subscribers: Vec<mpsc::UnboundedSender<Event>>,
}

pub struct Sessions {
    clock: std::sync::Arc<dyn Clock>,
    uuids: std::sync::Arc<dyn UuidSource>,
    /// Tells this server's run from the last one, whose revisions start again.
    epoch: String,
    state: Mutex<State>,
}

/// `Number.prototype.toString(36)`.
fn base36(mut number: u64) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = u32::try_from(number % 36).unwrap_or(0);
        digits.push(char::from_digit(digit, 36).unwrap_or('0'));
        number /= 36;
        if number == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

impl Sessions {
    #[must_use]
    pub fn new(clock: std::sync::Arc<dyn Clock>, uuids: std::sync::Arc<dyn UuidSource>) -> Self {
        let epoch = uuids.v4();
        Self {
            clock,
            uuids,
            epoch,
            state: Mutex::new(State {
                sessions: Vec::new(),
                revision: 0,
                tabs_made: 0,
                subscribers: Vec::new(),
            }),
        }
    }

    #[must_use]
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> String {
        DateTimeUtc::now(&*self.clock).format_iso()
    }

    /// Every event from now on.
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<Event> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.lock().subscribers.push(sender);
        receiver
    }

    /// Publishes under the lock, so events arrive in the order of the changes.
    fn publish(
        &self,
        state: &mut State,
        thread_id: &str,
        tab_id: &str,
        created_at: &str,
        body: EventBody,
    ) {
        state.revision += 1;
        let event = Event {
            thread_id: thread_id.to_owned(),
            tab_id: tab_id.to_owned(),
            created_at: created_at.to_owned(),
            server_epoch: self.epoch.clone(),
            revision: state.revision,
            body,
        };
        state
            .subscribers
            .retain(|subscriber| subscriber.send(event.clone()).is_ok());
    }

    pub fn open(&self, open: Open) -> Result<Snapshot, PreviewError> {
        self.open_with(open, |_| {})
    }

    /// Opens a session, telling `made` of it before anybody else hears.
    pub(crate) fn open_with(
        &self,
        open: Open,
        made: impl FnOnce(&Snapshot),
    ) -> Result<Snapshot, PreviewError> {
        let nav_status = match open.url.as_deref() {
            // An empty string is no address, as `input.url ?` has it.
            Some(url) if !url.is_empty() => NavStatus::Loading {
                url: address::normalize(url)?,
                title: String::new(),
            },
            _ => NavStatus::Idle,
        };
        let updated_at = self.now();
        let server = open.runtime == Some(Runtime::Server);
        let mut state = self.lock();
        state.tabs_made += 1;
        let number = base36(state.tabs_made);
        // A client that kept this id over a restart must not meet another tab.
        let tab_id = if server {
            format!("tab_{number}_{}", self.epoch)
        } else {
            format!("tab_{number}")
        };
        let snapshot = Snapshot {
            thread_id: open.thread_id,
            tab_id,
            nav_status,
            can_go_back: false,
            can_go_forward: false,
            viewport: open.viewport.unwrap_or_default(),
            color_scheme: open.color_scheme,
            zoom_factor: open.zoom_factor,
            profile_id: open.profile_id,
            runtime: open.runtime,
            headless: (server && open.headless).then_some(true),
            automation_owner: open.automation_owner.filter(|_| server),
            reveal: open.reveal,
            reveal_request: None,
            opener_tab_id: open.opener_tab_id,
            updated_at: updated_at.clone(),
        };
        state.sessions.push(snapshot.clone());
        made(&snapshot);
        self.publish(
            &mut state,
            &snapshot.thread_id,
            &snapshot.tab_id,
            &updated_at,
            EventBody::Opened {
                snapshot: Box::new(snapshot.clone()),
            },
        );
        Ok(snapshot)
    }

    /// Changes one session and publishes what `change` returns, if anything.
    fn change(
        &self,
        thread_id: &str,
        tab_id: &str,
        change: impl FnOnce(&mut Snapshot, String) -> Result<Option<EventBody>, PreviewError>,
    ) -> Result<Snapshot, PreviewError> {
        let now = self.now();
        let mut state = self.lock();
        let Some(index) = state
            .sessions
            .iter()
            .position(|s| s.thread_id == thread_id && s.tab_id == tab_id)
        else {
            return Err(PreviewError::SessionLookup {
                thread_id: thread_id.to_owned(),
                tab_id: tab_id.to_owned(),
            });
        };
        let mut next = state.sessions[index].clone();
        let body = change(&mut next, now.clone())?;
        state.sessions[index] = next.clone();
        if let Some(body) = body {
            self.publish(&mut state, thread_id, tab_id, &now, body);
        }
        Ok(next)
    }

    /// `server_controlled` is the server's own browser; a client may not report
    /// for a server tab.
    pub fn report_status(
        &self,
        thread_id: &str,
        tab_id: &str,
        status: Status,
        server_controlled: bool,
    ) -> Result<(), PreviewError> {
        self.change(thread_id, tab_id, |session, now| {
            if session.runtime == Some(Runtime::Server) && !server_controlled {
                return Err(PreviewError::ControlRequired {
                    tab_id: tab_id.to_owned(),
                });
            }
            session.nav_status = status.nav_status.clone();
            session.can_go_back = status.can_go_back;
            session.can_go_forward = status.can_go_forward;
            session.updated_at = now;
            Ok(Some(match status.nav_status {
                NavStatus::LoadFailed {
                    url,
                    title,
                    code,
                    description,
                    download,
                } => EventBody::Failed {
                    url,
                    title,
                    code,
                    description,
                    download,
                    can_go_back: status.can_go_back,
                    can_go_forward: status.can_go_forward,
                },
                _ => EventBody::Navigated {
                    snapshot: Box::new(session.clone()),
                },
            }))
        })
        .map(drop)
    }

    /// A server tab that nothing on the machine draws. It stays so.
    pub fn mark_headless(&self, thread_id: &str, tab_id: &str) -> Result<(), PreviewError> {
        self.change(thread_id, tab_id, |session, now| {
            if session.headless == Some(true) {
                return Ok(None);
            }
            session.headless = Some(true);
            session.updated_at = now;
            Ok(Some(EventBody::Resized {
                snapshot: Box::new(session.clone()),
                request: None,
            }))
        })
        .map(drop)
    }

    /// Tells of a tab once more, as it is, for an app that missed it.
    pub fn announce(&self, thread_id: &str, tab_id: &str) -> Result<(), PreviewError> {
        self.change(thread_id, tab_id, |session, _| {
            Ok(Some(EventBody::Resized {
                snapshot: Box::new(session.clone()),
                request: None,
            }))
        })
        .map(drop)
    }

    pub fn request_reveal(
        &self,
        thread_id: &str,
        tab_id: &str,
        force: bool,
    ) -> Result<(), PreviewError> {
        let id = self.uuids.v4();
        self.change(thread_id, tab_id, |session, now| {
            session.reveal = Some(true);
            session.reveal_request = Some(RevealRequest { id, force });
            session.updated_at = now;
            Ok(Some(EventBody::Navigated {
                snapshot: Box::new(session.clone()),
            }))
        })
        .map(drop)
    }

    pub fn resize(
        &self,
        thread_id: &str,
        tab_id: &str,
        viewport: Viewport,
    ) -> Result<Snapshot, PreviewError> {
        self.change(thread_id, tab_id, |session, now| {
            session.viewport = viewport;
            session.updated_at = now;
            Ok(Some(EventBody::Resized {
                snapshot: Box::new(session.clone()),
                request: None,
            }))
        })
    }

    pub fn adjust(
        &self,
        thread_id: &str,
        tab_id: &str,
        color_scheme: Option<ColorScheme>,
        zoom_factor: Option<f64>,
        request: Adjustment,
    ) -> Result<Snapshot, PreviewError> {
        self.change(thread_id, tab_id, |session, now| {
            session.color_scheme = color_scheme.or(session.color_scheme);
            session.zoom_factor = zoom_factor.or(session.zoom_factor);
            session.updated_at = now;
            Ok(Some(EventBody::Resized {
                snapshot: Box::new(session.clone()),
                request: request.some(),
            }))
        })
    }

    /// One tab of a thread, or all of them.
    pub fn close(&self, thread_id: &str, tab_id: Option<&str>) {
        let now = self.now();
        let mut state = self.lock();
        let closing = |session: &Snapshot| {
            session.thread_id == thread_id && tab_id.is_none_or(|id| session.tab_id == id)
        };
        let (closed, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.sessions)
            .into_iter()
            .partition(closing);
        state.sessions = kept;
        for session in closed {
            self.publish(
                &mut state,
                thread_id,
                &session.tab_id,
                &now,
                EventBody::Closed,
            );
        }
    }

    #[must_use]
    pub fn get(&self, thread_id: &str, tab_id: &str) -> Option<Snapshot> {
        self.lock()
            .sessions
            .iter()
            .find(|s| s.thread_id == thread_id && s.tab_id == tab_id)
            .cloned()
    }

    /// The tabs the server drives, those still opening among them.
    pub(crate) fn server_tabs(&self) -> Vec<Snapshot> {
        let state = self.lock();
        let server = |s: &&Snapshot| s.runtime == Some(Runtime::Server);
        state.sessions.iter().filter(server).cloned().collect()
    }

    #[must_use]
    pub fn list(&self, thread_id: &str) -> ListResult {
        let state = self.lock();
        let mut sessions: Vec<Snapshot> = state
            .sessions
            .iter()
            .filter(|s| s.thread_id == thread_id)
            .cloned()
            .collect();
        sessions.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
        ListResult {
            sessions,
            server_epoch: self.epoch.clone(),
            revision: state.revision,
        }
    }
}

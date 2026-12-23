//! The browser floating over a thread's chat (`previewMiniPlayerStore.ts` and
//! `agentOpenedPreviews.ts`): which tab floats, where, and what makes it come and go.
//!
//! A pane has one socket, so the player is shown while the panel shows no page of its own.

use talia_native_client::browser_float::{Composer, Edge, Frame, Room};

use super::Main;
use super::right::Surface;
use crate::look::{COLUMN, COLUMN_PAD};

/// A drag shorter than this is no drag yet (`HANDLE_TAP_SLOP_PX`).
const SLOP: f64 = 6.0;

/// A thread's floating browser: the tab, and where and how wide it was put.
#[derive(Clone, Debug, PartialEq)]
pub struct Float {
    pub tab: String,
    pub at: Option<(f64, f64)>,
    pub width: Option<f64>,
}

/// A press on the player's handle or on one of its edges.
#[derive(Clone, Copy, Debug)]
struct Grab {
    start: Frame,
    edge: Option<Edge>,
    moved: bool,
}

/// What a pane knows of its chat, for the player over it.
#[derive(Default)]
pub struct Spot {
    /// The chat's size.
    pub chat: (f32, f32),
    /// What stands at its bottom: the message field.
    pub under: f32,
    grab: Option<Grab>,
}

impl Spot {
    /// The chat as the player keeps off its message field.
    #[must_use]
    pub fn room(&self) -> Room {
        let (width, height) = self.chat;
        // The field's column, as the composer lays it out.
        let inside = (width - 2.0 * COLUMN_PAD - 8.0).max(0.0);
        let field = inside.min(COLUMN);
        let left = COLUMN_PAD + (inside - field) / 2.0;
        Room {
            width: width.into(),
            height: height.into(),
            composer: (self.under > 0.0).then(|| Composer {
                left: left.into(),
                right: (left + field).into(),
                height: self.under.into(),
            }),
        }
    }
}

impl Main {
    /// The tab that floats over the open thread's chat.
    #[must_use]
    pub fn float(&self) -> Option<&Float> {
        let float = self.floats.get(self.thread_id()?)?;
        self.browser_tab(&float.tab)?;
        Some(float)
    }

    /// The floating tab, while it is on the screen.
    #[must_use]
    pub fn floating_tab(&self) -> Option<&str> {
        if self.page().is_some() || self.shown_browser_tab().is_some() {
            return None;
        }
        self.float().map(|float| float.tab.as_str())
    }

    /// The tab whose page is on the screen, in the panel or floating.
    pub(super) fn watched_tab(&self) -> Option<&str> {
        self.shown_browser_tab().or_else(|| self.floating_tab())
    }

    /// The player's frame over the chat, once the chat has been laid out.
    #[must_use]
    pub fn float_frame(&self) -> Option<Frame> {
        let float = self.float()?;
        let room = self.page.float.room();
        (room.width > 0.0 && room.height > 0.0).then(|| room.frame(float.width, float.at))
    }

    /// Keeps the player's place when another tab takes it.
    fn float_in(&mut self, thread: String, tab: String) {
        let float = self.floats.entry(thread).or_insert_with(|| Float {
            tab: String::new(),
            at: None,
            width: None,
        });
        float.tab = tab;
    }

    /// "Float preview over chat": the tab goes over the chat, and the panel goes.
    pub fn float_browser(&mut self, tab: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.float_in(thread, tab.to_owned());
        if self.panel_tabs().is_some() {
            self.toggle_panel();
        }
        self.sync_browser();
    }

    pub fn close_float(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.floats.remove(&thread);
            self.sync_browser();
        }
    }

    /// "Open preview in right panel".
    pub fn dock_float(&mut self) {
        let Some(tab) = self.float().map(|float| float.tab.clone()) else {
            return;
        };
        self.close_float();
        self.open_surface(Surface::Browser(tab));
    }

    /// The panel was closed over a browser tab: it floats instead of going (the web app's
    /// "Auto-show floating preview", which is on unless somebody turned it off).
    pub(super) fn float_on_close(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let tabs = self.right.threads.get(&thread);
        let shown = tabs
            .filter(|tabs| !tabs.open)
            .and_then(|tabs| tabs.surfaces.get(tabs.active));
        if let Some(Surface::Browser(tab)) = shown {
            let tab = tab.clone();
            self.float_in(thread, tab);
        }
    }

    /// Somebody else, such as the agent, asks for a tab to be seen (`revealServerTabs`). `had`:
    /// the panel had its tab before.
    pub(super) fn reveal_browser(&mut self, thread: &str, tab: String, forced: bool, had: bool) {
        let open = self.right.threads.get(thread).is_some_and(|tabs| tabs.open);
        if had && forced {
            if let Some(pane) = self.pane_of(thread) {
                self.in_pane(pane, |main| main.open_surface(Surface::Browser(tab)));
            }
        } else if !had || !open {
            self.float_in(thread.to_owned(), tab);
        }
    }

    /// The player goes when the panel shows its tab, and when the tab is gone.
    pub(super) fn settle_float(&mut self) {
        let Some(thread) = self.thread_id() else {
            return;
        };
        let Some(float) = self.floats.get(thread) else {
            return;
        };
        let docked = self.shown_browser_tab() == Some(float.tab.as_str());
        let listed = self.browser_listed(thread);
        if docked || listed && self.browser_tab(&float.tab).is_none() {
            let thread = thread.to_owned();
            self.floats.remove(&thread);
        }
    }

    /// The chat was laid out.
    pub fn float_chat(&mut self, width: f32, height: f32) {
        self.page.float.chat = (width, height);
    }

    /// What stands under the conversation was laid out.
    pub fn float_under(&mut self, height: f32) {
        self.page.float.under = height;
    }

    /// The handle (`None`) or an edge was pressed.
    pub fn grab_float(&mut self, edge: Option<Edge>) {
        let start = self.float_frame();
        self.page.float.grab = start.map(|start| Grab {
            start,
            edge,
            moved: false,
        });
    }

    /// The pointer is this far from where it was pressed.
    pub fn drag_float(&mut self, dx: f32, dy: f32) {
        let by = (f64::from(dx), f64::from(dy));
        let Some(grab) = &mut self.page.float.grab else {
            return;
        };
        if !grab.moved && by.0.hypot(by.1) < SLOP {
            return;
        }
        grab.moved = true;
        let Grab { start, edge, .. } = *grab;
        // The gesture knows only the chat's edges; the message field is kept off when drawn.
        let room = Room {
            composer: None,
            ..self.page.float.room()
        };
        let (at, width) = match edge {
            None => (
                room.clamp(start.x + by.0, start.y + by.1, start.width, start.height),
                None,
            ),
            Some(edge) => {
                let made = room.resize(start, edge, by);
                ((made.x, made.y), Some(made.width))
            }
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if let Some(float) = self.floats.get_mut(&thread) {
            float.at = Some(at);
            float.width = width.or(float.width);
        }
    }

    pub fn drop_float(&mut self) {
        self.page.float.grab = None;
    }
}

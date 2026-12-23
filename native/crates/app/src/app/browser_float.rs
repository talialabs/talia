//! The browser floating over a thread's chat (`previewMiniPlayerStore.ts` and
//! `agentOpenedPreviews.ts`): which tab floats, where, and what makes it come and go.
//!
//! A pane has one socket, so the player is shown while the panel shows no page of its own.

use talia_native_client::Action;
use talia_native_client::browser_float::{Composer, Edge, Frame, Room};
use talia_native_client::browser_settings;

use super::Main;
use super::right::Surface;
use crate::look::COLUMN_PAD;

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
    /// How wide the conversation's column may be.
    pub column: f32,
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
        let field = inside.min(self.column);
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

    /// The floating tab, while it is on the screen: over the chat, and not where a pane shows it.
    #[must_use]
    pub fn floating_tab(&self) -> Option<&str> {
        if self.page().is_some() || self.held().is_some() {
            return None;
        }
        let tab = self.float()?.tab.as_str();
        let docked = |one: &Surface| matches!(one, Surface::Browser(id) if id == tab);
        (!self.shows_beside(docked)).then_some(tab)
    }

    /// Something stands beside the open thread's conversation.
    fn beside_shown(&self) -> bool {
        self.shows_beside(|one| !matches!(one, Surface::Terminal(_)))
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

    /// "Float preview over chat": the tab goes over the chat, and the panel goes. Asked for, so
    /// whatever "Auto-show floating preview" says.
    pub fn float_browser(&mut self, tab: &str) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if self.beside_shown() {
            // Before the panel's pane closes, also where it would not float by itself.
            self.hand_socket_to_chat(&thread, tab);
            self.toggle_side_tabs();
        }
        // After the panel has gone, which floats what was in front of it.
        self.float_in(thread, tab.to_owned());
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

    /// What stood beside the conversation was put away with this in front: a browser's page
    /// floats instead of going, unless "Auto-show floating preview" is off.
    pub(super) fn float_on_close(&mut self, thread: &str, surface: Option<&str>) {
        let Some(tab) = surface.and_then(|one| one.strip_prefix("browser:")) else {
            return;
        };
        let auto = browser_settings::floats_by_itself(self.device());
        if auto && !self.browser_url(thread, tab).is_empty() {
            self.float_in(thread.to_owned(), tab.to_owned());
            self.hand_socket_to_chat(thread, tab);
        }
    }

    /// The socket goes from the pane that is about to close to the conversation's: the picture
    /// stays, and so does who steers the page.
    fn hand_socket_to_chat(&mut self, thread: &str, tab: &str) {
        let pane = |wanted: &dyn Fn(&Self) -> bool| {
            { self.panes().into_iter() }.find(|id| self.with_pane(*id, wanted) == Some(true))
        };
        let from = pane(&|main| {
            let live = main.page.live.as_ref();
            live.is_some_and(|live| live.thread == thread && live.tab == tab)
        });
        let to = pane(&|main| main.held().is_none() && main.thread_id() == Some(thread));
        let (Some(from), Some(to)) = (from, to) else {
            return;
        };
        if from == to {
            return;
        }
        let Some(live) = self.in_pane(from, |main| main.page.live.take()).flatten() else {
            return;
        };
        self.in_pane(to, |main| {
            if let Some(before) = main.page.live.replace(live) {
                main.act(Action::Unwatch {
                    number: before.number(),
                });
            }
        });
    }

    /// Somebody else, such as the agent, asks for a tab to be seen (`revealServerTabs`). `had`:
    /// the thread had its tab before.
    pub(super) fn reveal_browser(&mut self, thread: &str, tab: String, forced: bool, had: bool) {
        // `revealServerTabs`: with the setting off, only what is forced comes up.
        if !forced && !browser_settings::floats_by_itself(self.device()) {
            return;
        }
        let here = |main: &Self| main.thread_id() == Some(thread);
        let open = self.of_all_panes(here).contains(&true);
        if had && forced {
            if open {
                self.reveal_tab_of(thread, &Surface::Browser(tab));
            }
            return;
        }
        let shown = |main: &Self| {
            (main.held()).is_some_and(|held| {
                held.thread == thread && !matches!(held.surface, Surface::Terminal(_))
            })
        };
        if !had || !self.of_all_panes(shown).contains(&true) {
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
        let tab = float.tab.clone();
        let docked = self.shows_beside(|one| matches!(one, Surface::Browser(id) if *id == tab));
        let listed = self.browser_listed(thread);
        if docked || listed && self.browser_tab(&float.tab).is_none() {
            let thread = thread.to_owned();
            self.floats.remove(&thread);
        }
    }

    /// The chat was laid out.
    pub fn float_chat(&mut self, width: f32, height: f32, column: f32) {
        self.page.float.chat = (width, height);
        self.page.float.column = column;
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
